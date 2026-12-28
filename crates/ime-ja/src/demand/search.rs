//! The same ranking and traceback run with immediate or resumable dictionary reads.
use super::*;
use crate::compact_lexicon::access::{direct, SliceAccess};
#[cfg(feature = "compact-stream")]
use crate::compact_lexicon::{
    access::{suspended, StreamAccess},
    stream::ConversionError,
};

macro_rules! search {
    ($io:ident, $access:ident, $error:ty, $word:ident, $right:ident, $best:ident, $offer:ident, $solve:ident, $render:ident, $render_pair:ident, $render_grouped:ident $(, $async:ident)?) => {
        impl Workspace<'_> {
                $($async)? fn $word(model: &mut impl $access, id: u32) -> Result<Analysis, $error> {
                    if id == RAW {
                        Ok(Analysis {
                            left: RAW_CONTEXT,
                            right: RAW_CONTEXT,
                            cost: model.raw_cost(),
                            flags: 0,
                        })
                    } else {
                        Ok($io!(model.analysis(id))?.ok_or(Degraded::Unreachable)?)
                    }
                }

                $($async)? fn $right(&self, model: &mut impl $access, id: u16) -> Result<u16, $error> {
                    if id == 0 {
                        Ok(self.edges.before)
                    } else {
                        Ok($io!(Self::$word(model, self.states[usize::from(id)].id()))?.right)
                    }
                }

                $($async)? fn $best(
                    &mut self,
                    model: &mut impl $access,
                    mut from: u16,
                    left: u16,
                    word_cost: i16,
                    limits: Limits,
                ) -> Result<Option<(i32, u16)>, $error> {
                    let mut winner = None;
                    while from != NONE {
                        if self.counters.relaxations >= limits.relaxations {
                            return Err(Degraded::Relaxations.into());
                        }
                        self.counters.relaxations += 1;
                        self.counters.charge(limits)?;
                        let state = self.states[usize::from(from)];
                        let right = $io!(self.$right(model, from))?;
                        if let Some(connection) = $io!(model.transition(right, left))? {
                            let cost = state
                                .cost
                                .checked_add(i32::from(connection))
                                .and_then(|value| value.checked_add(i32::from(word_cost)))
                                .ok_or(Degraded::Work)?;
                            let rank = (cost, self.tie_key(state), from);
                            if winner.is_none_or(|old| rank < old) {
                                winner = Some(rank);
                            }
                        }
                        from = state.next;
                    }
                    Ok(winner.map(|(cost, _, index)| (cost, index)))
                }

                $($async)? fn $offer(
                    &mut self,
                    model: &mut impl $access,
                    (begin, end, token): (usize, usize, u32),
                    policy: Policy,
                    limits: Limits,
                ) -> Result<(), $error> {
                    if token > RAW {
                        return Err(Degraded::Input.into());
                    }
                    let meta = $io!(Self::$word(model, token))?;
                    let Some((cost, prev)) = $io!(self.$best(
                        model,
                        self.boundaries[begin].head,
                        meta.left,
                        meta.cost,
                        limits,
                    ))?
                    else {
                        return Ok(());
                    };
                    let head = self.boundaries[end].head;
                    let mut candidate = State {
                        key: token | (end as u32) << 22,
                        cost,
                        prev,
                        next: head,
                    };
                    if policy != Policy::Full {
                        let mut index = head;
                        while index != NONE {
                            self.counters.charge(limits)?;
                            let existing = self.states[usize::from(index)];
                            if $io!(self.$right(model, index))? == meta.right {
                                if (candidate.cost, self.tie_key(candidate))
                                    < (existing.cost, self.tie_key(existing))
                                {
                                    candidate.next = existing.next;
                                    // This ending position has not been used as a predecessor
                                    // yet. Every forward arc advances by at least one scalar.
                                    self.states[usize::from(index)] = candidate;
                                }
                                return Ok(());
                            }
                            index = existing.next;
                        }
                    }
                    if policy == Policy::Reclaim && self.free == NONE && self.count >= self.states.len() {
                        self.reclaim(begin, model.max_reading(), limits)?;
                    }
                    if self.free != NONE {
                        let index = self.free;
                        self.free = self.states[usize::from(index)].next;
                        self.states[usize::from(index)] = candidate;
                        self.boundaries[end].head = index;
                        return Ok(());
                    }
                    if self.count >= usize::from(NONE) {
                        return Err(Degraded::Nodes.into());
                    }
                    *self.states.get_mut(self.count).ok_or(Degraded::Nodes)? = candidate;
                    self.boundaries[end].head = self.count as u16;
                    self.count += 1;
                    self.counters.states = self.count;
                    Ok(())
                }

                /// Runs exact Viterbi in topological order. A capacity or work error
                /// invalidates the result. The caller still owns the original input.
                pub(super) $($async)? fn $solve(
                    &mut self,
                    model: &mut impl $access,
                    reading: &str,
                    scratch: &mut Scratch,
                    edges: Edges,
                    policy: Policy,
                    limits: Limits,
                ) -> Result<i32, $error> {
                    self.solved = false;
                    model.check()?;
                    self.count = 0;
                    self.free = NONE;
                    self.depth = 0;
                    self.scalars = 0;
                    self.counters = Counters::default();
                    self.edges = edges;
                    if reading.len() > MAX_BYTES
                        || edges.split.is_some_and(|b| {
                            b == 0
                                || usize::from(b) >= reading.len()
                                || !reading.is_char_boundary(usize::from(b))
                        })
                    {
                        return Err(Degraded::Input.into());
                    }
                    *self.states.first_mut().ok_or(Degraded::Nodes)? = State::EMPTY;
                    *self.boundaries.first_mut().ok_or(Degraded::Input)? = Boundary { byte: 0, head: 0 };
                    for (at, c) in reading.char_indices() {
                        self.counters.charge(limits)?;
                        self.scalars += 1;
                        if self.scalars > limits.scalars.min(MAX_SCALARS) {
                            return Err(Degraded::Input.into());
                        }
                        *self
                            .boundaries
                            .get_mut(self.scalars)
                            .ok_or(Degraded::Input)? = Boundary {
                            byte: (at + c.len_utf8()) as u16,
                            head: NONE,
                        };
                    }
                    self.count = 1;
                    self.counters.states = 1;
                    for begin in 0..self.scalars {
                        if self.boundaries[begin].head == NONE {
                            continue;
                        }
                        $io!(self.$offer(model, (begin, begin + 1, RAW), policy, limits))?;
                        let first = self.boundaries[begin].byte;
                        for end in begin + 1..=self.scalars {
                            self.counters.charge(limits)?;
                            let last = self.boundaries[end].byte;
                            if usize::from(last - first) > model.max_reading()
                                || edges
                                    .split
                                    .is_some_and(|split| first < split && split < last)
                            {
                                break;
                            }
                            let (matches, longer) =
                                $io!(model.prefix_ids(&reading[usize::from(first)..usize::from(last)], scratch))?;
                            for id in matches {
                                if self.counters.tokens >= limits.tokens {
                                    return Err(Degraded::Tokens.into());
                                }
                                self.counters.tokens += 1;
                                self.counters.charge(limits)?;
                                $io!(self.$offer(model, (begin, end, id), policy, limits))?;
                            }
                            if !longer {
                                break;
                            }
                        }
                    }
                    let (cost, mut id) = $io!(self.$best(
                            model,
                            self.boundaries[self.scalars].head,
                            edges.after,
                            0,
                            limits,
                        ))?
                        .ok_or(Degraded::Unreachable)?;
                    while id != 0 {
                        *self.path.get_mut(self.depth).ok_or(Degraded::Result)? = id;
                        self.depth += 1;
                        id = self.states[usize::from(id)].prev;
                    }
                    self.path[..self.depth].reverse();
                    model.check()?;
                    self.solved = true;
                    Ok(cost)
                }

                /// Renders the completed route and captures segment checkpoints.
                /// The same reading and model used by solve must be supplied.
                /// Destination storage can be partially written on capacity failure.
                pub(super) $($async)? fn $render(
                    &self,
                    model: &mut impl $access,
                    reading: &str,
                    scratch: &mut Scratch,
                    out: &mut [u8],
                    checkpoints: &mut [Checkpoint],
                ) -> Result<(usize, usize), $error> {
                    $io!(self.$render_grouped::<false>(model, reading, scratch, out, checkpoints))
                }

                /// Renders exactly two spans from a search with a forced internal boundary.
                /// Analysis boundaries within each span stay internal.
                pub(super) $($async)? fn $render_pair(
                    &self,
                    model: &mut impl $access,
                    reading: &str,
                    scratch: &mut Scratch,
                    out: &mut [u8],
                    checkpoints: &mut [Checkpoint; 2],
                ) -> Result<usize, $error> {
                    if self.edges.split.is_none() {
                        return Err(Degraded::Input.into());
                    }
                    let (bytes, count) =
                        $io!(self.$render_grouped::<true>(model, reading, scratch, out, checkpoints))?;
                    if count == 2 {
                        Ok(bytes)
                    } else {
                        Err(Degraded::Unreachable.into())
                    }
                }

                $($async)? fn $render_grouped<const PAIR: bool>(
                    &self,
                    model: &mut impl $access,
                    reading: &str,
                    scratch: &mut Scratch,
                    out: &mut [u8],
                    checkpoints: &mut [Checkpoint],
                ) -> Result<(usize, usize), $error> {
                    model.check()?;
                    if !self.solved || usize::from(self.boundaries[self.scalars].byte) != reading.len() {
                        return Err(Degraded::Unreachable.into());
                    }
                    let mut used = 0;
                    let mut count = 0;
                    let mut previous_raw = false;
                    for &id in &self.path[..self.depth] {
                        let state = self.states[usize::from(id)];
                        let start = self.boundaries[self.states[usize::from(state.prev)].end()].byte;
                        let end = self.boundaries[state.end()].byte;
                        let token = state.id();
                        let raw = token == RAW;
                        let meta = $io!(Self::$word(model, token))?;
                        let at = used;
                        used += if raw {
                            let bytes = reading
                                .get(usize::from(start)..usize::from(end))
                                .ok_or(Degraded::Input)?
                                .as_bytes();
                            out.get_mut(at..at + bytes.len())
                                .ok_or(Degraded::Result)?
                                .copy_from_slice(bytes);
                            bytes.len()
                        } else {
                            $io!(model.surface(token, scratch, out.get_mut(at..).ok_or(Degraded::Result)?))?
                                .ok_or(Degraded::Result)?
                        };
                        let output_end = u16::try_from(used).map_err(|_| Degraded::Result)?;
                        if count > 0
                            && self.edges.split != Some(start)
                            && (PAIR || meta.flags & ATTACH_LEFT != 0 || raw && previous_raw)
                        {
                            let segment: &mut Checkpoint = &mut checkpoints[count - 1];
                            segment.right = meta.right;
                            segment.end = end;
                            segment.output_end = output_end;
                        } else {
                            *checkpoints.get_mut(count).ok_or(Degraded::Result)? = Checkpoint {
                                end,
                                left: meta.left,
                                right: meta.right,
                                output_end,
                            };
                            count += 1;
                        }
                        previous_raw = raw;
                    }
                    model.check()?;
                    Ok((used, count))
                }
        }
    };
}

search!(
    direct,
    SliceAccess,
    Degraded,
    word_slice,
    right_slice,
    best_slice,
    offer_slice,
    solve_slice,
    render_slice,
    render_pair_slice,
    render_grouped_slice
);
#[cfg(feature = "compact-stream")]
search!(
    suspended,
    StreamAccess,
    ConversionError,
    word_stream_access,
    right_stream_access,
    best_stream_access,
    offer_stream_access,
    solve_stream_access,
    render_stream_access,
    render_pair_stream_access,
    render_grouped_stream_access,
    async
);
