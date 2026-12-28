//! Fixed-memory 1-best conversion and on-demand segment alternatives.

use crate::compact_lexicon::{access::Slice, Analysis, Lexicon, Scratch};
#[cfg(feature = "compact-stream")]
use crate::compact_lexicon::{
    access::Stream,
    stream::{ConversionError, StreamCompact},
};
#[cfg(feature = "compact-stream")]
use ime_dict::read_at::{ReadAt, ReadControl};

mod search;
use crate::context::{Degraded, Limits, MAX_BYTES, MAX_SCALARS};
use crate::context_model::{BOUNDARY, RAW_CONTEXT};
use crate::segments::ATTACH_LEFT;

const NONE: u16 = u16::MAX;
const RAW: u32 = (1 << 22) - 1;
const MARK: u32 = 1 << 31;
const _: () = assert!(MAX_SCALARS < 1 << 9);
/// Lexical penalty for the raw-scalar arc used by the contextual search.
pub const RAW_COST: i16 = 20_000;

#[derive(Clone, Copy)]
#[repr(C)]
/// One 12-byte state, with an index to its retained predecessor.
pub struct State {
    key: u32,
    cost: i32,
    prev: u16,
    next: u16,
}
const _: [(); 12] = [(); core::mem::size_of::<State>()];

impl State {
    /// Empty caller-owned slot.
    pub const EMPTY: Self = Self {
        key: RAW,
        cost: 0,
        prev: NONE,
        next: NONE,
    };

    fn end(self) -> usize {
        ((self.key & !MARK) >> 22) as usize
    }
    fn id(self) -> u32 {
        self.key & RAW
    }
}

/// Reading boundary head and UTF-8 byte offset.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Boundary {
    byte: u16,
    head: u16,
}

impl Boundary {
    /// Empty caller-owned slot.
    pub const EMPTY: Self = Self {
        byte: 0,
        head: NONE,
    };
}

/// Choice between the reference lattice and equivalent-state reduction.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// Keep every reachable incoming arc.
    Full,
    /// Keep the best state per ending position and right context. Exact for 1-best.
    Dominance,
    /// Exact dominance with an in-place reachability sweep when storage fills.
    Reclaim,
}

/// External contexts and an optional forced internal reading-byte boundary.
#[derive(Clone, Copy)]
pub struct Edges {
    /// Right context of the frozen prefix.
    pub before: u16,
    /// Left context of the frozen suffix.
    pub after: u16,
    /// Byte offset that every path must visit.
    pub split: Option<u16>,
}

impl Edges {
    /// Whole input with BOS and EOS.
    pub const WHOLE: Self = Self {
        before: BOUNDARY,
        after: BOUNDARY,
        split: None,
    };
}

/// Bounded work charged by the search.
#[derive(Clone, Copy, Debug, Default)]
pub struct Counters {
    /// Stored states.
    pub states: usize,
    /// Lexical arcs inspected.
    pub tokens: usize,
    /// Checked predecessor transitions.
    pub relaxations: usize,
    /// Search and merging charges.
    pub work: usize,
    /// Number of abandoned states released by reachability sweeps.
    pub released: usize,
}

impl Counters {
    fn charge(&mut self, limits: Limits) -> Result<(), Degraded> {
        if self.work >= limits.work {
            return Err(Degraded::Work);
        }
        self.work += 1;
        Ok(())
    }
}

/// Stable byte positions and outside contexts of a displayed segment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Checkpoint {
    /// Reading end.
    pub end: u16,
    /// Left context of the segment's first arc.
    pub left: u16,
    /// Right context of the segment's last arc.
    pub right: u16,
    /// Output end.
    pub output_end: u16,
}

impl Checkpoint {
    /// Reading start at the previous checkpoint, or zero for the first segment.
    pub fn start(checkpoints: &[Self], index: usize) -> u16 {
        index
            .checked_sub(1)
            .and_then(|i| checkpoints.get(i))
            .map_or(0, |c| c.end)
    }

    /// Selects a contiguous checkpoint range and freezes the two adjacent
    /// contexts. A split is supplied in whole-reading byte coordinates.
    pub fn select<'r>(
        reading: &'r str,
        checkpoints: &[Self],
        selected: core::ops::Range<usize>,
        split: Option<u16>,
    ) -> Option<(&'r str, Edges)> {
        let segment = checkpoints.get(selected.clone())?;
        let first = Self::start(checkpoints, selected.start);
        let last = segment.last()?.end;
        if first >= last || segment.windows(2).any(|pair| pair[0].end >= pair[1].end) {
            return None;
        }
        let split = match split {
            Some(at) if at > first && at < last && reading.is_char_boundary(usize::from(at)) => {
                Some(at - first)
            }
            Some(_) => return None,
            None => None,
        };
        let before = selected
            .start
            .checked_sub(1)
            .and_then(|i| checkpoints.get(i))
            .map_or(BOUNDARY, |seg| seg.right);
        let after = checkpoints
            .get(selected.end)
            .map_or(BOUNDARY, |seg| seg.left);
        Some((
            reading.get(usize::from(first)..usize::from(last))?,
            Edges {
                before,
                after,
                split,
            },
        ))
    }
}

/// Fixed caller-owned workspace, reusable for whole or constrained local search.
pub struct Workspace<'a> {
    states: &'a mut [State],
    boundaries: &'a mut [Boundary],
    path: &'a mut [u16],
    count: usize,
    free: u16,
    depth: usize,
    scalars: usize,
    edges: Edges,
    solved: bool,
    counters: Counters,
}

impl<'a> Workspace<'a> {
    /// Borrows fixed state, boundary and traceback areas.
    pub fn new(
        states: &'a mut [State],
        boundaries: &'a mut [Boundary],
        path: &'a mut [u16],
    ) -> Self {
        Self {
            states,
            boundaries,
            path,
            count: 0,
            free: NONE,
            depth: 0,
            scalars: 0,
            edges: Edges::WHOLE,
            solved: false,
            counters: Counters::default(),
        }
    }

    /// Counters of the most recently attempted search.
    pub const fn counters(&self) -> Counters {
        self.counters
    }

    fn tie_key(&self, state: State) -> (bool, usize, u32) {
        let begin = if state.prev == NONE {
            0
        } else {
            self.states[usize::from(state.prev)].end()
        };
        (state.id() != RAW, begin, state.id())
    }

    fn reclaim(&mut self, begin: usize, longest: usize, limits: Limits) -> Result<(), Degraded> {
        // Preserve every vertex still usable as a predecessor. Also keep the
        // final crossing window used by the append-only common-prefix query.
        let end = usize::from(self.boundaries[self.scalars].byte);
        let append_from = end.saturating_sub(longest.saturating_sub(1));
        let keep = self.boundaries[..begin].partition_point(|b| usize::from(b.byte) < append_from);
        self.states[0].key |= MARK;
        for boundary in &self.boundaries[keep..=self.scalars] {
            let mut root = boundary.head;
            while root != NONE {
                self.counters.charge(limits)?;
                let mut id = root;
                root = self.states[usize::from(root)].next;
                while id != NONE {
                    let state = &mut self.states[usize::from(id)];
                    if state.key & MARK != 0 {
                        break;
                    }
                    self.counters.charge(limits)?;
                    state.key |= MARK;
                    id = state.prev;
                }
            }
        }
        for boundary in &mut self.boundaries[..keep] {
            boundary.head = NONE;
        }
        for (i, state) in self.states[..self.count].iter_mut().enumerate() {
            self.counters.charge(limits)?;
            if state.key & MARK != 0 {
                state.key &= !MARK;
            } else {
                state.next = self.free;
                self.free = i as u16;
                self.counters.released += 1;
            }
        }
        Ok(())
    }

    /// Runs exact Viterbi in topological order. A capacity or work error
    /// invalidates the result. The caller still owns the original input.
    pub fn solve(
        &mut self,
        model: impl Lexicon,
        reading: &str,
        scratch: &mut Scratch,
        edges: Edges,
        policy: Policy,
        limits: Limits,
    ) -> Result<i32, Degraded> {
        self.solve_slice(&mut Slice(model), reading, scratch, edges, policy, limits)
    }

    /// Resumes exact Viterbi after each positional read. Dropping the future
    /// leaves no completed path. Retry with the original input and workspace.
    #[cfg(feature = "compact-stream")]
    pub async fn solve_stream(
        &mut self,
        dict: &mut StreamCompact<'_, impl ReadAt>,
        reading: &str,
        scratch: &mut Scratch,
        edges: Edges,
        policy: Policy,
        limits: Limits,
        control: ReadControl<'_>,
    ) -> Result<i32, ConversionError> {
        self.solve_stream_access(
            &mut Stream { dict, control },
            reading,
            scratch,
            edges,
            policy,
            limits,
        )
        .await
    }

    /// Reports how many leading reading bytes all states reachable by a
    /// future crossing token share. This never commits text or frees states.
    /// The maximum token length bounds which ending positions can cross.
    pub fn common_prefix(&self, model: impl Lexicon, mut work: usize) -> Result<u16, Degraded> {
        if !self.solved {
            return Err(Degraded::Unreachable);
        }
        let end = usize::from(self.boundaries[self.scalars].byte);
        let earliest = end.saturating_sub(model.max_reading().saturating_sub(1));
        let mut shared = self.depth;
        for &boundary in &self.boundaries[..=self.scalars] {
            if usize::from(boundary.byte) < earliest {
                continue;
            }
            let mut cursor = boundary.head;
            while cursor != NONE && shared != 0 {
                let mut node = cursor;
                while node != 0 && !self.path[..shared].contains(&node) {
                    work = work.checked_sub(shared).ok_or(Degraded::Work)?;
                    node = self.states[usize::from(node)].prev;
                }
                work = work.checked_sub(shared).ok_or(Degraded::Work)?;
                shared = if node == 0 {
                    0
                } else {
                    self.path[..shared]
                        .iter()
                        .position(|&id| id == node)
                        .ok_or(Degraded::Unreachable)?
                        + 1
                };
                cursor = self.states[usize::from(cursor)].next;
            }
        }
        Ok(if shared == 0 {
            0
        } else {
            self.boundaries[self.states[usize::from(self.path[shared - 1])].end()].byte
        })
    }

    /// Renders the completed route and captures segment checkpoints.
    /// The same reading and model used by solve must be supplied.
    /// Destination storage can be partially written on capacity failure.
    pub fn render(
        &self,
        model: impl Lexicon,
        reading: &str,
        scratch: &mut Scratch,
        out: &mut [u8],
        checkpoints: &mut [Checkpoint],
    ) -> Result<(usize, usize), Degraded> {
        self.render_slice(&mut Slice(model), reading, scratch, out, checkpoints)
    }

    /// Renders exactly two spans from a search with a forced internal boundary.
    pub fn render_pair(
        &self,
        model: impl Lexicon,
        reading: &str,
        scratch: &mut Scratch,
        out: &mut [u8],
        checkpoints: &mut [Checkpoint; 2],
    ) -> Result<usize, Degraded> {
        self.render_pair_slice(&mut Slice(model), reading, scratch, out, checkpoints)
    }

    /// Decodes the completed route into unpublished caller storage. Discard
    /// that storage on error or if the future is dropped before completion.
    #[cfg(feature = "compact-stream")]
    pub async fn render_stream(
        &self,
        dict: &mut StreamCompact<'_, impl ReadAt>,
        reading: &str,
        scratch: &mut Scratch,
        out: &mut [u8],
        checkpoints: &mut [Checkpoint],
        control: ReadControl<'_>,
    ) -> Result<(usize, usize), ConversionError> {
        self.render_stream_access(
            &mut Stream { dict, control },
            reading,
            scratch,
            out,
            checkpoints,
        )
        .await
    }

    /// Renders two spans after a streamed search with a forced boundary.
    #[cfg(feature = "compact-stream")]
    pub async fn render_pair_stream(
        &self,
        dict: &mut StreamCompact<'_, impl ReadAt>,
        reading: &str,
        scratch: &mut Scratch,
        out: &mut [u8],
        checkpoints: &mut [Checkpoint; 2],
        control: ReadControl<'_>,
    ) -> Result<usize, ConversionError> {
        self.render_pair_stream_access(
            &mut Stream { dict, control },
            reading,
            scratch,
            out,
            checkpoints,
        )
        .await
    }
}

/// Ranked local surface and its cost including frozen adjacent contexts.
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct Candidate {
    offset: u16,
    len: u16,
    /// Contextual cost.
    pub score: i32,
}

impl Candidate {
    /// Empty caller-owned slot.
    pub const EMPTY: Self = Self {
        offset: 0,
        len: 0,
        score: 0,
    };

    /// UTF-8 result from the local result arena.
    pub fn text(self, pool: &[u8]) -> Option<&str> {
        core::str::from_utf8(
            pool.get(usize::from(self.offset)..usize::from(self.offset) + usize::from(self.len))?,
        )
        .ok()
    }
}

/// Caller storage for on-demand candidates.
pub struct Candidates<'a> {
    /// Scratch to render one candidate.
    pub work: &'a mut [u8],
    /// Retained distinct text.
    pub pool: &'a mut [u8],
    /// Candidate records in rank order.
    pub items: &'a mut [Candidate],
}

impl Candidates<'_> {
    fn save(
        &mut self,
        count: usize,
        used: &mut usize,
        n: usize,
        score: i32,
    ) -> Result<(), Degraded> {
        let offset = u16::try_from(*used).map_err(|_| Degraded::Result)?;
        let len = u16::try_from(n).map_err(|_| Degraded::Result)?;
        let end = used.checked_add(n).ok_or(Degraded::Result)?;
        self.pool
            .get_mut(*used..end)
            .ok_or(Degraded::Result)?
            .copy_from_slice(&self.work[..n]);
        self.items[count] = Candidate { offset, len, score };
        *used = end;
        Ok(())
    }
}

/// Status of the candidate enumeration.
#[derive(Clone, Copy, Debug)]
pub struct CandidateResult {
    /// Successfully published ranked entries.
    pub count: usize,
    /// True if additional entries could not be inspected or stored.
    pub limited: bool,
}

impl Workspace<'_> {
    /// Computes the exact local winner with frozen external contexts, then
    /// ranks distinct single-analysis alternatives with those same contexts.
    /// Multi-analysis runners-up are outside this shortlist.
    pub fn local_candidates(
        &mut self,
        model: impl Lexicon,
        reading: &str,
        scratch: &mut Scratch,
        edges: Edges,
        storage: &mut Candidates<'_>,
        limits: Limits,
    ) -> Result<CandidateResult, Degraded> {
        if storage.items.is_empty() {
            return Ok(CandidateResult {
                count: 0,
                limited: true,
            });
        }
        let score = self.solve(model, reading, scratch, edges, Policy::Dominance, limits)?;
        let mut len = 0;
        for &id in &self.path[..self.depth] {
            let state = self.states[usize::from(id)];
            let token = state.id();
            let start = self.boundaries[self.states[usize::from(state.prev)].end()].byte;
            let end = self.boundaries[state.end()].byte;
            len += if token == RAW {
                let text = &reading.as_bytes()[usize::from(start)..usize::from(end)];
                storage
                    .work
                    .get_mut(len..len + text.len())
                    .ok_or(Degraded::Result)?
                    .copy_from_slice(text);
                text.len()
            } else {
                model
                    .surface(
                        token,
                        scratch,
                        storage.work.get_mut(len..).ok_or(Degraded::Result)?,
                    )
                    .ok_or(Degraded::Result)?
            };
        }
        if len > limits.result_bytes {
            return Err(Degraded::Result);
        }
        let mut used = 0;
        storage.save(0, &mut used, len, score)?;
        let mut count = 1;
        if edges.split.is_some() {
            return Ok(CandidateResult {
                count,
                limited: false,
            });
        }
        let ids = model.exact_ids(reading, scratch);
        let mut previous = None;
        let mut inspected = 0;
        while count < storage.items.len() {
            let mut best = None;
            for id in ids.clone() {
                if inspected >= limits.tokens || self.counters.charge(limits).is_err() {
                    return Ok(CandidateResult {
                        count,
                        limited: true,
                    });
                }
                inspected += 1;
                let token = model.analysis(id).ok_or(Degraded::Unreachable)?;
                if let (Some(before), Some(after)) = (
                    model.transition(edges.before, token.left),
                    model.transition(token.right, edges.after),
                ) {
                    let cost = i32::from(before) + i32::from(after) + i32::from(token.cost);
                    let ranked = (cost, id);
                    if previous.is_none_or(|p| ranked > p) && best.is_none_or(|b| ranked < b) {
                        best = Some(ranked);
                    }
                }
            }
            let Some((cost, id)) = best else {
                break;
            };
            previous = best;
            let Some(n) = model.surface(id, scratch, storage.work) else {
                return Ok(CandidateResult {
                    count,
                    limited: true,
                });
            };
            let text =
                core::str::from_utf8(&storage.work[..n]).map_err(|_| Degraded::Unreachable)?;
            if storage.items[..count]
                .iter()
                .any(|item| item.text(storage.pool) == Some(text))
            {
                continue;
            }
            if n > limits.result_bytes || storage.save(count, &mut used, n, cost).is_err() {
                return Ok(CandidateResult {
                    count,
                    limited: true,
                });
            }
            count += 1;
        }
        Ok(CandidateResult {
            count,
            limited: false,
        })
    }
}
