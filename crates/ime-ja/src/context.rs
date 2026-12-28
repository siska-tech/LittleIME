//! Bounded caller-owned workspace for contextual kana-to-kanji conversion.

use crate::context_model::{Model, BOUNDARY, RAW_CONTEXT};

#[path = "context_nodes.rs"]
mod nodes;
pub use nodes::{LatticeSlot, Node12, Node16, Node8};

const NONE: u16 = u16::MAX;
const RAW: u32 = u32::MAX;
const UNREACHABLE: i32 = i32::MAX;
const RAW_COST: i16 = 20_000;
/// Absolute UTF-8 byte bound for an invocation.
pub const MAX_BYTES: usize = 1024;
/// Hard bound on the number of scalar transitions in a path.
pub const MAX_SCALARS: usize = 256;

/// Compact lattice record with an index-based predecessor.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Node {
    token: u32,
    cost: i32,
    start: u16,
    end: u16,
    left: u16,
    right: u16,
    previous: u16,
    next: u16,
    word: i16,
    flags: u16,
}

const _: [(); 24] = [(); core::mem::size_of::<Node>()];

impl Node {
    /// Workspace initializer.
    pub const EMPTY: Self = Self {
        token: RAW,
        cost: UNREACHABLE,
        start: 0,
        end: 0,
        left: BOUNDARY,
        right: BOUNDARY,
        previous: NONE,
        next: NONE,
        word: 0,
        flags: 0,
    };
}

/// UTF-8 offset and linked list of nodes ending at one scalar boundary.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Boundary {
    byte: u16,
    head: u16,
}

impl Boundary {
    /// Workspace initializer.
    pub const EMPTY: Self = Self {
        byte: 0,
        head: NONE,
    };
}

/// Caller-provided capacities, independent of the workspace slice lengths.
#[derive(Clone, Copy)]
pub struct Limits {
    /// UTF-8 scalar count.
    pub scalars: usize,
    /// Optional lexical tokens inspected.
    pub tokens: usize,
    /// Context connections attempted, including rejected ones.
    pub relaxations: usize,
    /// Total deterministic operation budget.
    pub work: usize,
    /// UTF-8 bytes in a rendered hypothesis.
    pub result_bytes: usize,
}

impl Limits {
    /// General-purpose host experiment limits. Workspace lengths still apply.
    pub const HOST: Self = Self {
        scalars: MAX_SCALARS,
        tokens: 100_000,
        relaxations: 500_000,
        work: 1_500_000,
        result_bytes: 4096,
    };
}

/// An explicit reason for returning the original reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Degraded {
    /// Input bytes, scalar count or boundary storage exceeded.
    Input,
    /// Node pool exhausted.
    Nodes,
    /// Optional token enumeration budget exceeded.
    Tokens,
    /// Connection attempt budget exceeded.
    Relaxations,
    /// Combined work budget or checked cost exhausted.
    Work,
    /// Complete path or result exceeded caller capacity.
    Result,
    /// No viable connection path.
    Unreachable,
}

/// Actual work counts for a conversion.
#[derive(Debug, Default, Clone, Copy)]
pub struct Counters {
    /// Initialized node count, including endpoints.
    pub nodes: usize,
    /// Tokens examined, including the first nonmatch after a range.
    pub tokens: usize,
    /// Transition attempts.
    pub relaxations: usize,
    /// Charged units, including conservative binary-search charges.
    pub work: usize,
}

impl Counters {
    fn charge(&mut self, amount: usize, limits: Limits) -> Result<(), Degraded> {
        self.work = self
            .work
            .checked_add(amount)
            .filter(|n| *n <= limits.work)
            .ok_or(Degraded::Work)?;
        Ok(())
    }
}

/// A search result. A degraded result exposes the original reading and no path.
#[derive(Debug, Clone, Copy)]
pub struct Search<'a> {
    /// The original preedit, still owned by the caller.
    pub original: &'a str,
    /// Full path cost when search completed.
    pub cost: Result<i32, Degraded>,
    /// Number of lexical and passthrough steps in the path.
    pub steps: usize,
    /// Consumed search capacities.
    pub counters: Counters,
}

impl Search<'_> {
    /// Whether the complete best path was found.
    pub fn complete(&self) -> bool {
        self.cost.is_ok()
    }
}

/// Fixed checkpoints for attribution of host conversion latency.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchStage {
    /// The complete input lattice is available.
    Lattice,
    /// The final node has its best cumulative cost.
    BestCost,
    /// The bounded best path is ready to render.
    BestPath,
}

/// A lexical or passthrough span in a reconstructed path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece<'a> {
    /// Byte offset in the original input.
    pub start: usize,
    /// Exclusive byte offset in the original input.
    pub end: usize,
    /// Candidate text. Passthrough borrows the original span.
    pub surface: &'a str,
    /// Stable source ID for a dictionary analysis.
    pub stable_id: Option<u32>,
    /// Left context.
    pub left: u16,
    /// Right context.
    pub right: u16,
    /// Model grammar flags.
    pub flags: u16,
}

#[derive(Clone, Copy)]
struct Context {
    left: u16,
    right: u16,
    boundary: Option<usize>,
    raw_cost: i16,
}

/// Lattice and best path. A result borrows the caller's original input.
pub struct Workspace<'w, N = Node> {
    nodes: &'w mut [N],
    boundaries: &'w mut [Boundary],
    path: &'w mut [u16],
    count: usize,
    depth: usize,
    eos: u16,
    result_size: usize,
    endpoints: Context,
}

impl<'w, N: LatticeSlot> Workspace<'w, N> {
    /// Borrow typed storage. Stale contents are ignored on each conversion.
    pub fn new(nodes: &'w mut [N], boundaries: &'w mut [Boundary], path: &'w mut [u16]) -> Self {
        Self {
            nodes,
            boundaries,
            path,
            count: 0,
            depth: 0,
            eos: NONE,
            result_size: 0,
            endpoints: Context {
                left: BOUNDARY,
                right: BOUNDARY,
                boundary: None,
                raw_cost: RAW_COST,
            },
        }
    }

    /// Convert a complete reading using the model's BOS/EOS contexts.
    pub fn convert<'a>(
        &mut self,
        model: Model<'_>,
        reading: &'a str,
        limits: Limits,
    ) -> Search<'a> {
        self.convert_between(model, reading, limits, BOUNDARY, BOUNDARY)
    }

    /// Observe deterministic checkpoints and optionally vary the passthrough cost.
    pub fn convert_observed<'a>(
        &mut self,
        model: Model<'_>,
        reading: &'a str,
        limits: Limits,
        raw_cost: Option<i16>,
        mut observe: impl FnMut(SearchStage),
    ) -> Search<'a> {
        self.convert_range(
            model,
            reading,
            limits,
            Context {
                left: BOUNDARY,
                right: BOUNDARY,
                boundary: None,
                raw_cost: raw_cost.unwrap_or(RAW_COST),
            },
            &mut observe,
        )
    }

    /// Recompute an editable range between two fixed neighboring contexts.
    pub fn convert_between<'a>(
        &mut self,
        model: Model<'_>,
        reading: &'a str,
        limits: Limits,
        previous_right: u16,
        next_left: u16,
    ) -> Search<'a> {
        self.convert_range(
            model,
            reading,
            limits,
            Context {
                left: next_left,
                right: previous_right,
                boundary: None,
                raw_cost: RAW_COST,
            },
            &mut |_| {},
        )
    }

    pub(crate) fn convert_at<'a>(
        &mut self,
        model: Model<'_>,
        reading: &'a str,
        limits: Limits,
        previous_right: u16,
        next_left: u16,
        boundary: usize,
    ) -> Search<'a> {
        self.convert_range(
            model,
            reading,
            limits,
            Context {
                left: next_left,
                right: previous_right,
                boundary: Some(boundary),
                raw_cost: RAW_COST,
            },
            &mut |_| {},
        )
    }

    fn convert_range<'a>(
        &mut self,
        model: Model<'_>,
        reading: &'a str,
        limits: Limits,
        context: Context,
        observe: &mut impl FnMut(SearchStage),
    ) -> Search<'a> {
        self.count = 0;
        self.depth = 0;
        self.eos = NONE;
        self.result_size = 0;
        self.endpoints = context;
        let mut counters = Counters::default();
        let cost = self.search(model, reading, limits, &mut counters, context, observe);
        if cost.is_err() {
            self.depth = 0;
            self.eos = NONE;
        }
        Search {
            original: reading,
            cost,
            steps: self.depth,
            counters,
        }
    }

    fn reserve(
        &mut self,
        reading: &str,
        limits: Limits,
        counters: &mut Counters,
    ) -> Result<usize, Degraded> {
        if reading.len() > MAX_BYTES {
            return Err(Degraded::Input);
        }
        *self.boundaries.first_mut().ok_or(Degraded::Input)? = Boundary::EMPTY;
        let mut length = 0;
        for (byte, scalar) in reading.char_indices() {
            counters.charge(1, limits)?;
            length += 1;
            if length > limits.scalars.min(MAX_SCALARS) {
                return Err(Degraded::Input);
            }
            *self.boundaries.get_mut(length).ok_or(Degraded::Input)? = Boundary {
                byte: (byte + scalar.len_utf8()) as u16,
                ..Boundary::EMPTY
            };
        }
        if length + 2 > self.nodes.len() {
            return Err(Degraded::Nodes);
        }
        Ok(length)
    }

    fn push(&mut self, mut node: Node, counters: &mut Counters) -> Result<u16, Degraded> {
        if self.count >= usize::from(NONE) {
            return Err(Degraded::Nodes);
        }
        let slot = self.nodes.get_mut(self.count).ok_or(Degraded::Nodes)?;
        let head = &mut self.boundaries[usize::from(node.end)].head;
        node.next = *head;
        *slot = N::store(node);
        let id = self.count as u16;
        *head = id;
        self.count += 1;
        counters.nodes = self.count;
        Ok(id)
    }

    fn add_lexical(
        &mut self,
        model: Model<'_>,
        reading: &str,
        length: usize,
        search_limits: (Limits, Option<usize>),
        counters: &mut Counters,
    ) -> Result<(), Degraded> {
        let (limits, boundary) = search_limits;
        for begin in 0..length {
            let first = usize::from(self.boundaries[begin].byte);
            for end in begin + 1..=length {
                counters.charge(1, limits)?;
                let last = usize::from(self.boundaries[end].byte);
                if last - first > model.max_reading()
                    || boundary.is_some_and(|b| first < b && b < last)
                {
                    break;
                }
                let prefix = reading.get(first..last).ok_or(Degraded::Input)?;
                counters.charge(32, limits)?;
                let start = model.lower_bound(prefix);
                for index in start..model.len() {
                    if counters.tokens == limits.tokens {
                        return Err(Degraded::Tokens);
                    }
                    counters.tokens += 1;
                    counters.charge(1, limits)?;
                    let token = model.token(index as u32).ok_or(Degraded::Unreachable)?;
                    if token.reading != prefix {
                        break;
                    }
                    self.push(
                        Node {
                            token: index as u32,
                            start: begin as u16,
                            end: end as u16,
                            left: token.left,
                            right: token.right,
                            word: token.cost,
                            flags: token.flags,
                            ..Node::EMPTY
                        },
                        counters,
                    )?;
                }
            }
        }
        Ok(())
    }

    fn node(&self, id: u16, model: Model<'_>) -> Option<Node> {
        let slot = *self
            .nodes
            .get(usize::from(id))
            .filter(|_| usize::from(id) < self.count)?;
        let mut node = slot.load();
        if !N::PACKED {
            return Some(node);
        }
        if slot.endpoint() {
            node.start = node.end;
            if id == 0 {
                node.right = self.endpoints.right;
            } else {
                node.left = self.endpoints.left;
            }
        } else if node.token == RAW {
            node.start = node.end.checked_sub(1)?;
            node.right = RAW_CONTEXT;
            node.left = RAW_CONTEXT;
            node.word = self.endpoints.raw_cost;
        } else {
            let token = model.token(node.token)?;
            if !N::CACHED_CONTEXT {
                let end = self.boundaries.get(usize::from(node.end))?.byte;
                let start = end.checked_sub(u16::try_from(token.reading.len()).ok()?)?;
                node.start = self.boundaries[..usize::from(node.end)]
                    .binary_search_by_key(&start, |boundary| boundary.byte)
                    .ok()? as u16;
                node.right = token.right;
            }
            node.left = token.left;
            node.word = token.cost;
            node.flags = token.flags;
        }
        Some(node)
    }

    fn right(&self, id: u16, node: Node, model: Model<'_>) -> Option<u16> {
        if N::CACHED_CONTEXT {
            Some(node.right)
        } else if id == 0 {
            Some(self.endpoints.right)
        } else if node.token == RAW {
            Some(RAW_CONTEXT)
        } else {
            Some(model.token(node.token)?.right)
        }
    }

    fn older<E>(
        &self,
        id: u16,
        boundary: u16,
        mut charge: impl FnMut() -> Result<(), E>,
    ) -> Result<u16, E> {
        if N::LINKS {
            return Ok(self.nodes[usize::from(id)].load().next);
        }
        for i in (0..id).rev() {
            charge()?;
            let item = self.nodes[usize::from(i)];
            if item.end() == boundary && (i == 0 || !item.endpoint()) {
                return Ok(i);
            }
        }
        Ok(NONE)
    }

    fn best_previous(
        &self,
        id: u16,
        model: Model<'_>,
        limits: Limits,
        counters: &mut Counters,
    ) -> Result<(i32, u16), Degraded> {
        let target = self.node(id, model).ok_or(Degraded::Unreachable)?;
        let mut previous = self.boundaries[usize::from(target.start)].head;
        let mut best = (UNREACHABLE, NONE);
        while previous != NONE {
            let candidate = self.nodes[usize::from(previous)].load();
            if previous != id {
                if counters.relaxations == limits.relaxations {
                    return Err(Degraded::Relaxations);
                }
                counters.relaxations += 1;
                counters.charge(1, limits)?;
                if candidate.cost != UNREACHABLE {
                    let right = self
                        .right(previous, candidate, model)
                        .ok_or(Degraded::Unreachable)?;
                    if let Some(cost) = model.transition(right, target.left) {
                        let next = candidate
                            .cost
                            .checked_add(i32::from(cost))
                            .and_then(|c| c.checked_add(i32::from(target.word)))
                            .ok_or(Degraded::Work)?;
                        best = best.min((next, previous));
                    }
                }
            }
            previous = self.older(previous, target.start, || counters.charge(1, limits))?;
        }
        Ok(best)
    }

    fn relax(
        &mut self,
        id: u16,
        model: Model<'_>,
        limits: Limits,
        counters: &mut Counters,
    ) -> Result<(), Degraded> {
        let (cost, previous) = self.best_previous(id, model, limits, counters)?;
        self.nodes[usize::from(id)].solve(cost, previous);
        Ok(())
    }

    fn traceback(
        &self,
        id: u16,
        model: Model<'_>,
        limits: Limits,
        counters: &mut Counters,
    ) -> Result<u16, Degraded> {
        if N::LINKS {
            Ok(self.nodes[usize::from(id)].load().previous)
        } else {
            Ok(self.best_previous(id, model, limits, counters)?.1)
        }
    }

    fn search(
        &mut self,
        model: Model<'_>,
        reading: &str,
        limits: Limits,
        counters: &mut Counters,
        context: Context,
        observe: &mut impl FnMut(SearchStage),
    ) -> Result<i32, Degraded> {
        let length = self.reserve(reading, limits, counters)?;
        if context
            .boundary
            .is_some_and(|b| b == 0 || b >= reading.len() || !reading.is_char_boundary(b))
        {
            return Err(Degraded::Input);
        }
        self.push(
            Node {
                cost: 0,
                right: context.right,
                ..Node::EMPTY
            },
            counters,
        )?;
        for i in 0..length {
            counters.charge(1, limits)?;
            self.push(
                Node {
                    start: i as u16,
                    end: (i + 1) as u16,
                    left: RAW_CONTEXT,
                    right: RAW_CONTEXT,
                    word: context.raw_cost,
                    ..Node::EMPTY
                },
                counters,
            )?;
        }
        // EOS must not be in the ending list while evaluating its predecessors.
        let eos_slot = length + 1;
        self.nodes[eos_slot] = N::store(Node {
            start: length as u16,
            end: length as u16,
            left: context.left,
            ..Node::EMPTY
        });
        self.count += 1;
        counters.nodes = self.count;
        self.add_lexical(model, reading, length, (limits, context.boundary), counters)?;
        observe(SearchStage::Lattice);
        for end in 1..=length {
            let mut id = self.boundaries[end].head;
            while id != NONE {
                counters.charge(1, limits)?;
                self.relax(id, model, limits, counters)?;
                id = self.older(id, end as u16, || counters.charge(1, limits))?;
            }
        }
        self.relax(eos_slot as u16, model, limits, counters)?;
        let eos = self.nodes[eos_slot].load();
        if eos.cost == UNREACHABLE {
            return Err(Degraded::Unreachable);
        }
        observe(SearchStage::BestCost);
        let mut size = 0usize;
        let mut id = self.traceback(eos_slot as u16, model, limits, counters)?;
        while id != 0 {
            counters.charge(1, limits)?;
            let piece = self
                .piece_at(id, model, reading)
                .ok_or(Degraded::Unreachable)?;
            size = size
                .checked_add(piece.surface.len())
                .filter(|n| *n <= limits.result_bytes)
                .ok_or(Degraded::Result)?;
            *self.path.get_mut(self.depth).ok_or(Degraded::Result)? = id;
            self.depth += 1;
            id = self.traceback(id, model, limits, counters)?;
        }
        self.path[..self.depth].reverse();
        self.eos = eos_slot as u16;
        self.result_size = size;
        observe(SearchStage::BestPath);
        Ok(eos.cost)
    }

    fn piece_at<'a>(&self, id: u16, model: Model<'a>, reading: &'a str) -> Option<Piece<'a>> {
        let n = self.node(id, model)?;
        let start = usize::from(self.boundaries.get(usize::from(n.start))?.byte);
        let end = usize::from(self.boundaries.get(usize::from(n.end))?.byte);
        let (surface, stable_id) = if n.token == RAW {
            (reading.get(start..end)?, None)
        } else {
            let token = model.token(n.token)?;
            (token.surface, Some(token.stable_id))
        };
        Some(Piece {
            start,
            end,
            surface,
            stable_id,
            left: n.left,
            right: n.right,
            flags: n.flags,
        })
    }

    /// Read a piece of the complete best path.
    pub fn piece<'a>(&self, index: usize, model: Model<'a>, reading: &'a str) -> Option<Piece<'a>> {
        self.piece_at(*self.path.get(..self.depth)?.get(index)?, model, reading)
    }

    /// Render a complete path. Capacity failure leaves the destination unchanged.
    pub fn render<'a>(
        &self,
        model: Model<'_>,
        reading: &str,
        out: &'a mut [u8],
    ) -> Option<&'a str> {
        if self.eos == NONE {
            return None;
        }
        let size = (0..self.depth).try_fold(0usize, |len, i| {
            len.checked_add(self.piece(i, model, reading)?.surface.len())
        })?;
        let out = out.get_mut(..size)?;
        let mut pos = 0;
        for i in 0..self.depth {
            let text = self.piece(i, model, reading)?.surface.as_bytes();
            out[pos..pos + text.len()].copy_from_slice(text);
            pos += text.len();
        }
        core::str::from_utf8(out).ok()
    }
}

/// One saved suffix and its exact lower bound for backward enumeration.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct AgendaItem {
    node: u16,
    tail: u16,
    suffix: i32,
    bound: i32,
    order: u16,
    live: bool,
    children: u8,
}

impl AgendaItem {
    /// Workspace initializer.
    pub const EMPTY: Self = Self {
        node: 0,
        tail: NONE,
        suffix: 0,
        bound: 0,
        order: 0,
        live: false,
        children: 0,
    };
}

/// One deduplicated whole-input candidate in the caller's output byte pool.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Alternative {
    /// Total path cost.
    pub cost: i32,
    /// Byte offset in the result pool.
    pub offset: u32,
    /// Number of bytes in the displayed surface.
    pub len: u32,
}

impl Alternative {
    /// Resolve safely against the caller's result pool.
    pub fn text(self, pool: &[u8]) -> Option<&str> {
        core::str::from_utf8(pool.get(self.offset as usize..)?.get(..self.len as usize)?).ok()
    }
}

/// Why alternative enumeration ended before reaching its requested count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NBestStop {
    /// No other distinct candidate is reachable.
    Complete,
    /// The requested number of candidates was emitted.
    Requested,
    /// The 1-best lattice was not complete.
    NoLattice,
    /// Saved suffix or output capacity was exhausted.
    Capacity,
    /// Candidate enumeration reached its work limit.
    Work,
}

/// Explicit result and charged work of alternative enumeration.
#[derive(Debug, Clone, Copy)]
pub struct NBest {
    /// Number of complete distinct candidates written.
    pub count: usize,
    /// Exit status.
    pub stop: NBestStop,
    /// Charged loop and rendering work.
    pub work: usize,
}

/// Caller-owned output storage and limits for an alternatives request.
pub struct Alternatives<'a> {
    /// Fixed suffix agenda, including closed items that are still path links.
    pub agenda: &'a mut [AgendaItem],
    /// One rendered candidate.
    pub scratch: &'a mut [u8],
    /// Packed UTF-8 candidate surfaces.
    pub pool: &'a mut [u8],
    /// Candidate metadata. Its length is the requested count.
    pub items: &'a mut [Alternative],
    /// Independent budget for scans, transitions, rendering and comparisons.
    pub work_limit: usize,
}

impl Alternatives<'_> {
    fn save(
        &mut self,
        text_len: usize,
        cost: i32,
        count: usize,
        used: &mut usize,
    ) -> Result<(), NBestStop> {
        let len = u32::try_from(text_len).map_err(|_| NBestStop::Capacity)?;
        let offset = u32::try_from(*used).map_err(|_| NBestStop::Capacity)?;
        let end = used.checked_add(text_len).ok_or(NBestStop::Capacity)?;
        self.pool
            .get_mut(*used..end)
            .ok_or(NBestStop::Capacity)?
            .copy_from_slice(&self.scratch[..text_len]);
        self.items[count] = Alternative { cost, offset, len };
        *used = end;
        Ok(())
    }
}

fn charge_nbest(work: &mut usize, amount: usize, limit: usize) -> Result<(), NBestStop> {
    *work = work
        .checked_add(amount)
        .filter(|n| *n <= limit)
        .ok_or(NBestStop::Work)?;
    Ok(())
}

// Retire a popped suffix as soon as no saved child refers to it.
fn retire(
    agenda: &mut [AgendaItem],
    mut id: u16,
    work: &mut usize,
    limit: usize,
) -> Result<(), NBestStop> {
    while id != NONE {
        charge_nbest(work, 1, limit)?;
        let slot = &mut agenda[usize::from(id)];
        if slot.live || slot.children != 0 {
            break;
        }
        let tail = slot.tail;
        *slot = AgendaItem::EMPTY;
        if tail != NONE {
            let ancestor = &mut agenda[usize::from(tail)];
            ancestor.children = ancestor
                .children
                .checked_sub(1)
                .ok_or(NBestStop::NoLattice)?;
        }
        id = tail;
    }
    Ok(())
}

struct AgendaPolicy {
    recycle: bool,
    band: Option<i32>,
    pruned: bool,
}

impl<N: LatticeSlot> Workspace<'_, N> {
    /// Enumerate candidates by exact prefix cost plus accumulated suffix cost.
    /// The forward winner is emitted first, and equal-bound queue ties use
    /// deterministic insertion order. Only full, distinct surfaces are emitted.
    pub fn alternatives(
        &self,
        model: Model<'_>,
        reading: &str,
        storage: &mut Alternatives<'_>,
    ) -> NBest {
        self.ranked(model, reading, storage, false, None).0
    }

    /// Enumerates the same ranked distinct surfaces while recycling dead suffixes.
    /// Reference counts and insertion serials are bounded. A limit returns a
    /// ranked prefix, with the same capacity and work stop codes.
    pub fn alternatives_recycling(
        &self,
        model: Model<'_>,
        reading: &str,
        storage: &mut Alternatives<'_>,
    ) -> NBest {
        self.ranked(model, reading, storage, true, None).0
    }

    /// Approximate alternative search. Discards suffixes outside a
    /// non-negative cost band relative to the best item being expanded.
    /// The first result is still the exact Viterbi winner. The flag reports
    /// whether a branch was discarded.
    pub fn alternatives_banded(
        &self,
        model: Model<'_>,
        reading: &str,
        storage: &mut Alternatives<'_>,
        margin: i32,
    ) -> (NBest, bool) {
        self.ranked(model, reading, storage, true, Some(margin.max(0)))
    }

    fn ranked(
        &self,
        model: Model<'_>,
        reading: &str,
        storage: &mut Alternatives<'_>,
        recycle: bool,
        band: Option<i32>,
    ) -> (NBest, bool) {
        let mut policy = AgendaPolicy {
            recycle,
            band,
            pruned: false,
        };
        let mut result = NBest {
            count: 0,
            stop: NBestStop::Requested,
            work: 0,
        };
        result.stop = self
            .enumerate(model, reading, storage, &mut result, &mut policy)
            .err()
            .unwrap_or(NBestStop::Requested);
        (result, policy.pruned)
    }

    fn enumerate(
        &self,
        model: Model<'_>,
        reading: &str,
        storage: &mut Alternatives<'_>,
        result: &mut NBest,
        policy: &mut AgendaPolicy,
    ) -> Result<(), NBestStop> {
        if self.eos == NONE {
            return Err(NBestStop::NoLattice);
        }
        if storage.items.is_empty() {
            return Ok(());
        }
        charge_nbest(
            &mut result.work,
            self.depth * 2 + self.result_size.saturating_mul(2),
            storage.work_limit,
        )?;
        let first_length = self
            .render(model, reading, storage.scratch)
            .ok_or(NBestStop::Capacity)?
            .len();
        let mut used = 0;
        storage.save(
            first_length,
            self.nodes[usize::from(self.eos)].load().cost,
            0,
            &mut used,
        )?;
        result.count = 1;
        if storage.items.len() == 1 {
            return Ok(());
        }
        if policy.recycle {
            charge_nbest(&mut result.work, storage.agenda.len(), storage.work_limit)?;
            storage.agenda.fill(AgendaItem::EMPTY);
        }
        *storage.agenda.first_mut().ok_or(NBestStop::Capacity)? = AgendaItem {
            node: self.eos,
            tail: NONE,
            suffix: 0,
            bound: self.nodes[usize::from(self.eos)].load().cost,
            order: 1,
            live: true,
            children: 0,
        };
        let mut size = 1;
        let mut serial = 1u16;
        while result.count < storage.items.len() {
            charge_nbest(&mut result.work, size, storage.work_limit)?;
            let (index, _) = storage.agenda[..size]
                .iter()
                .enumerate()
                .filter(|(_, a)| a.live)
                .min_by_key(|(i, a)| {
                    (
                        a.bound,
                        if policy.recycle {
                            usize::from(a.order)
                        } else {
                            *i
                        },
                    )
                })
                .ok_or(NBestStop::Complete)?;
            let entry = storage.agenda[index];
            storage.agenda[index].live = false;
            if entry.node == 0 {
                let len = self.render_agenda(index, model, reading, storage, &mut result.work)?;
                let mut duplicate = false;
                for item in &storage.items[..result.count] {
                    charge_nbest(&mut result.work, len.saturating_add(1), storage.work_limit)?;
                    if item
                        .text(storage.pool)
                        .is_some_and(|t| t.as_bytes() == &storage.scratch[..len])
                    {
                        duplicate = true;
                        break;
                    }
                }
                if !duplicate {
                    charge_nbest(&mut result.work, len, storage.work_limit)?;
                    storage.save(len, entry.bound, result.count, &mut used)?;
                    result.count += 1;
                }
                if policy.recycle {
                    retire(
                        storage.agenda,
                        index as u16,
                        &mut result.work,
                        storage.work_limit,
                    )?;
                }
                continue;
            }
            let current = self.node(entry.node, model).ok_or(NBestStop::NoLattice)?;
            let mut id = self.boundaries[usize::from(current.start)].head;
            while id != NONE {
                charge_nbest(&mut result.work, 1, storage.work_limit)?;
                let prev = self.nodes[usize::from(id)].load();
                if prev.cost != UNREACHABLE {
                    let right = self.right(id, prev, model).ok_or(NBestStop::NoLattice)?;
                    if let Some(cost) = model.transition(right, current.left) {
                        let suffix = entry
                            .suffix
                            .checked_add(i32::from(current.word))
                            .and_then(|value| value.checked_add(i32::from(cost)))
                            .ok_or(NBestStop::Work)?;
                        let bound = prev.cost.checked_add(suffix).ok_or(NBestStop::Work)?;
                        if policy
                            .band
                            .is_some_and(|band| bound > entry.bound.saturating_add(band))
                        {
                            policy.pruned = true;
                            id = self.older(id, current.start, || {
                                charge_nbest(&mut result.work, 1, storage.work_limit)
                            })?;
                            continue;
                        }
                        let tail = u16::try_from(index)
                            .ok()
                            .filter(|i| *i != NONE)
                            .ok_or(NBestStop::Capacity)?;
                        let placement = if policy.recycle {
                            charge_nbest(&mut result.work, size, storage.work_limit)?;
                            let free = storage.agenda[..size].iter().position(|a| a.order == 0);
                            serial = serial.checked_add(1).ok_or(NBestStop::Capacity)?;
                            let parent = &mut storage.agenda[index];
                            parent.children =
                                parent.children.checked_add(1).ok_or(NBestStop::Capacity)?;
                            free.unwrap_or(size)
                        } else {
                            size
                        };
                        if placement >= usize::from(NONE) {
                            return Err(NBestStop::Capacity);
                        }
                        *storage
                            .agenda
                            .get_mut(placement)
                            .ok_or(NBestStop::Capacity)? = AgendaItem {
                            node: id,
                            tail,
                            suffix,
                            bound,
                            order: serial,
                            live: true,
                            children: 0,
                        };
                        size = size.max(placement + 1);
                    }
                }
                id = self.older(id, current.start, || {
                    charge_nbest(&mut result.work, 1, storage.work_limit)
                })?;
            }
            if policy.recycle {
                retire(
                    storage.agenda,
                    index as u16,
                    &mut result.work,
                    storage.work_limit,
                )?;
            }
        }
        Ok(())
    }

    fn render_agenda(
        &self,
        index: usize,
        model: Model<'_>,
        reading: &str,
        storage: &mut Alternatives<'_>,
        work: &mut usize,
    ) -> Result<usize, NBestStop> {
        let mut next = storage.agenda[index].tail;
        let mut pos = 0usize;
        while next != NONE {
            charge_nbest(work, 1, storage.work_limit)?;
            let entry = storage.agenda[usize::from(next)];
            if entry.node == self.eos {
                break;
            }
            let piece = self
                .piece_at(entry.node, model, reading)
                .ok_or(NBestStop::NoLattice)?;
            charge_nbest(work, piece.surface.len(), storage.work_limit)?;
            let end = pos
                .checked_add(piece.surface.len())
                .ok_or(NBestStop::Capacity)?;
            storage
                .scratch
                .get_mut(pos..end)
                .ok_or(NBestStop::Capacity)?
                .copy_from_slice(piece.surface.as_bytes());
            pos = end;
            next = entry.tail;
        }
        Ok(pos)
    }
}
