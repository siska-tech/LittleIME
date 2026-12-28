//! Editing state and acknowledgement boundaries for compact streamed conversion.

use ime_core::{InputAction, Utf8Buf, error::Error as InputError};
use ime_dict::read_at::{Media, ReadAt, ReadControl, ReadError};

use super::{ConversionError, Error, StreamCompact};
use crate::{
    compact_lexicon::Scratch,
    context::Limits,
    demand::{Checkpoint, Edges, Policy, Workspace},
    hybrid::{Catalog, Query},
    session::InputState,
};

/// The active view is bound to both a media generation and a display sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Display {
    /// Nonzero sequence within the session.
    pub sequence: u32,
    /// Number of candidates in an explicit catalog or panel.
    pub candidates: u8,
    /// Zero-based selection within that catalog or panel.
    pub selected: u8,
}

/// Adapter failure prior to acknowledgement or commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionError {
    /// Input or output capacity, or invalid edit action.
    Edit(InputError),
    /// No current display, invalid clause/candidate, or stale acknowledgement.
    Selection,
    /// Dictionary or conversion failure.
    Conversion(ConversionError),
}

impl From<InputError> for SessionError {
    fn from(error: InputError) -> Self {
        Self::Edit(error)
    }
}

impl From<ConversionError> for SessionError {
    fn from(error: ConversionError) -> Self {
        Self::Conversion(error)
    }
}

impl From<Error> for SessionError {
    fn from(error: Error) -> Self {
        Self::Conversion(error.into())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Clauses,
    Whole,
    Panel,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CatalogView {
    sequence: u32,
    clause: usize,
    whole: bool,
    capacity: usize,
}

/// Compact session storage; search and rendering scratch are caller-owned.
/// The service supplies its wire text and checkpoint limits as constants.
pub struct Session<const RULES: bool, const TEXT: usize, const CLAUSES: usize, const OUT: usize> {
    input: InputState<OUT>,
    baseline: Utf8Buf<TEXT>,
    visible: Utf8Buf<TEXT>,
    checkpoints: [Checkpoint; CLAUSES],
    visible_ends: [u16; CLAUSES],
    clause_count: usize,
    clause: usize,
    media: Option<Media>,
    scope: Scope,
    display: Display,
    ack: u32,
    catalog: Catalog,
    catalog_view: Option<CatalogView>,
    candidate: [u8; TEXT],
    comparison: [u8; TEXT],
    staging: [Checkpoint; CLAUSES],
}

impl<const RULES: bool, const TEXT: usize, const CLAUSES: usize, const OUT: usize>
    Session<RULES, TEXT, CLAUSES, OUT>
{
    /// Starts a fresh session with existing input. Old candidates are discarded.
    pub fn bind(mut input: InputState<OUT>) -> Self {
        input.finish_selection();
        Self {
            input,
            baseline: Utf8Buf::new(),
            visible: Utf8Buf::new(),
            checkpoints: [Checkpoint::default(); CLAUSES],
            visible_ends: [0; CLAUSES],
            clause_count: 0,
            clause: 0,
            media: None,
            scope: Scope::Clauses,
            display: Display {
                sequence: 0,
                candidates: 0,
                selected: 0,
            },
            ack: 0,
            catalog: Catalog::new(),
            catalog_view: None,
            candidate: [0; TEXT],
            comparison: [0; TEXT],
            staging: [Checkpoint::default(); CLAUSES],
        }
    }

    /// Discards the view while preserving the editor state for a new engine.
    pub fn into_input(mut self) -> InputState<OUT> {
        self.input.finish_selection();
        self.input
    }

    /// The original composition and committed output.
    pub fn input(&self) -> &InputState<OUT> {
        &self.input
    }

    /// Transfers committed output to the service's event storage.
    pub fn drain_output_into<const M: usize>(
        &mut self,
        destination: &mut Utf8Buf<M>,
    ) -> Result<(), SessionError> {
        Ok(self.input.drain_output_into(destination)?)
    }

    /// Cancels the displayed conversion while keeping the original preedit.
    pub fn discard_selection(&mut self) {
        self.media = None;
    }

    /// Number of clauses in the active conversion.
    pub fn clauses(&self) -> usize {
        self.media.map_or(0, |_| self.clause_count)
    }

    /// Selects the requested script using the input engine's existing rules.
    pub fn set_mode(&mut self, mode: ime_core::InputMode) -> Result<(), SessionError> {
        while self.input.mode() != mode {
            self.input.switch_language()?;
        }
        self.discard_selection();
        Ok(())
    }

    /// Commits the composed reading itself when there is no candidate view.
    pub fn commit_reading(
        &mut self,
        dict: &mut StreamCompact<'_, impl ReadAt>,
        control: ReadControl<'_>,
    ) -> Result<(), SessionError> {
        self.check(dict, control)?;
        if self.media.is_some() {
            return Err(SessionError::Selection);
        }
        let snapshot = Utf8Buf::<{ crate::session::INPUT_CAP }>::try_from_str(
            self.input.contextual_reading()?,
        )?;
        self.input
            .commit_contextual(snapshot.as_str(), snapshot.len_bytes(), snapshot.as_str())?;
        Ok(())
    }

    /// Handles dictionary-free editing and discards an older selection.
    pub fn edit(&mut self, action: InputAction) -> Result<(), SessionError> {
        if matches!(
            action,
            InputAction::Convert
                | InputAction::Commit
                | InputAction::NextCandidate
                | InputAction::PreviousCandidate
        ) {
            return Err(SessionError::Selection);
        }
        self.input.edit(action)?;
        self.media = None;
        Ok(())
    }

    /// Literal insertion for callers that already implement literal input.
    pub fn insert_literal(&mut self, scalar: char) -> Result<(), SessionError> {
        self.input.insert_literal_scalar(scalar)?;
        self.media = None;
        Ok(())
    }

    fn check(
        &mut self,
        dict: &mut StreamCompact<'_, impl ReadAt>,
        control: ReadControl<'_>,
    ) -> Result<(), SessionError> {
        let checked = dict.check(control);
        if self.media.is_some_and(|source| source != dict.media()) {
            self.media = None;
            return Err(Error::Read(ReadError::MediaChanged).into());
        }
        self.finish(checked.map_err(Into::into))
    }

    fn finish<T>(&mut self, result: Result<T, ConversionError>) -> Result<T, SessionError> {
        if matches!(
            result,
            Err(ConversionError::Dictionary(
                Error::Format(_)
                    | Error::Read(
                        ReadError::MediaChanged
                            | ReadError::Io
                            | ReadError::Incomplete
                            | ReadError::TimedOut
                    )
            ))
        ) {
            self.media = None;
        }
        Ok(result?)
    }

    fn require_ack(&self) -> Result<(), SessionError> {
        if self.media.is_none() || self.ack != self.display.sequence {
            return Err(SessionError::Selection);
        }
        Ok(())
    }

    fn next_sequence(&self) -> Result<u32, SessionError> {
        self.display
            .sequence
            .checked_add(1)
            .ok_or(SessionError::Selection)
    }

    /// Renders a new baseline into scratch-owned staging. No view is published
    /// until the final generation, deadline and cancellation checks pass.
    #[inline(never)]
    pub async fn convert(
        &mut self,
        dict: &mut StreamCompact<'_, impl ReadAt>,
        work: &mut Workspace<'_>,
        scratch: &mut Scratch,
        limits: Limits,
        control: ReadControl<'_>,
    ) -> Result<Display, SessionError> {
        self.check(dict, control)?;
        let sequence = self.next_sequence()?;
        let reading = self.input.contextual_reading()?;
        let result = match work
            .solve_stream(
                dict,
                reading,
                scratch,
                Edges::WHOLE,
                Policy::Reclaim,
                limits,
                control,
            )
            .await
        {
            Ok(_) => {
                work.render_stream(
                    dict,
                    reading,
                    scratch,
                    &mut self.candidate,
                    &mut self.staging,
                    control,
                )
                .await
            }
            Err(error) => Err(error),
        };
        self.check(dict, control)?;
        let (len, count) = self.finish(result)?;
        let text =
            core::str::from_utf8(&self.candidate[..len]).map_err(|_| SessionError::Selection)?;
        self.baseline = Utf8Buf::try_from_str(text)?;
        self.visible = Utf8Buf::try_from_str(text)?;
        self.checkpoints[..count].copy_from_slice(&self.staging[..count]);
        for (end, segment) in self.visible_ends.iter_mut().zip(&self.checkpoints[..count]) {
            *end = segment.output_end;
        }
        self.media = Some(dict.media());
        self.clause_count = count;
        self.clause = 0;
        self.scope = Scope::Clauses;
        self.display = Display {
            sequence,
            candidates: 0,
            selected: 0,
        };
        Ok(self.display)
    }

    /// Checks media before presenting the current event to a foreground client.
    pub fn presentation(
        &mut self,
        dict: &mut StreamCompact<'_, impl ReadAt>,
        control: ReadControl<'_>,
    ) -> Result<(Display, &str), SessionError> {
        self.check(dict, control)?;
        if self.media.is_none() {
            return Err(SessionError::Selection);
        }
        Ok((self.display, self.visible.as_str()))
    }

    /// Acknowledges only the current event on the live media generation.
    pub fn acknowledge(
        &mut self,
        dict: &mut StreamCompact<'_, impl ReadAt>,
        sequence: u32,
        control: ReadControl<'_>,
    ) -> Result<(), SessionError> {
        self.presentation(dict, control)?;
        if sequence == 0 || sequence != self.display.sequence {
            return Err(SessionError::Selection);
        }
        self.ack = sequence;
        Ok(())
    }

    /// Byte range of the active clause in the shown conversion.
    pub fn clause_range(&self) -> Option<(usize, usize)> {
        (self.media.is_some() && self.scope == Scope::Clauses && self.clause < self.clause_count)
            .then(|| self.span(self.clause, self.clause + 1))
    }

    fn span(&self, first: usize, next: usize) -> (usize, usize) {
        let from = first
            .checked_sub(1)
            .map_or(0, |n| usize::from(self.visible_ends[n]));
        (from, usize::from(self.visible_ends[next - 1]))
    }

    fn replace(&mut self, first: usize, next: usize, selected: &str) -> Result<(), SessionError> {
        let (from, end) = self.span(first, next);
        let visible = self.visible.as_str();
        let mut staged = Utf8Buf::<TEXT>::new();
        staged
            .push_str(&visible[..from])
            .map_err(InputError::from)?;
        staged.push_str(selected).map_err(InputError::from)?;
        staged.push_str(&visible[end..]).map_err(InputError::from)?;
        for offset in &mut self.visible_ends[next - 1..self.clause_count] {
            *offset = (usize::from(*offset) - end + from + selected.len()) as u16;
        }
        self.visible = staged;
        Ok(())
    }

    fn reset_clauses(&mut self) -> Result<(), SessionError> {
        self.visible = Utf8Buf::try_from_str(self.baseline.as_str())?;
        for (end, segment) in self
            .visible_ends
            .iter_mut()
            .zip(&self.checkpoints[..self.clause_count])
        {
            *end = segment.output_end;
        }
        self.scope = Scope::Clauses;
        Ok(())
    }

    /// Moves the active clause with wraparound after the current view was ACKed.
    pub fn move_clause(
        &mut self,
        dict: &mut StreamCompact<'_, impl ReadAt>,
        previous: bool,
        control: ReadControl<'_>,
    ) -> Result<Display, SessionError> {
        self.check(dict, control)?;
        self.require_ack()?;
        if self.scope == Scope::Panel || self.clause_count == 0 {
            return Err(SessionError::Selection);
        }
        let sequence = self.next_sequence()?;
        if self.scope != Scope::Clauses {
            self.reset_clauses()?;
        }
        let step = if previous { self.clause_count - 1 } else { 1 };
        self.clause = (self.clause + step) % self.clause_count;
        self.display = Display {
            sequence,
            candidates: 0,
            selected: 0,
        };
        Ok(self.display)
    }

    /// Builds and selects one fullscreen or clause candidate with the existing
    /// Hybrid order, including numeric rules when enabled. Moving to another
    /// candidate uses the same current display and candidate index contract.
    #[inline(never)]
    pub async fn select(
        &mut self,
        dict: &mut StreamCompact<'_, impl ReadAt>,
        whole: bool,
        index: u8,
        scratch: &mut Scratch,
        control: ReadControl<'_>,
    ) -> Result<Display, SessionError> {
        self.check(dict, control)?;
        self.require_ack()?;
        if self.scope == Scope::Panel {
            return Err(SessionError::Selection);
        }
        let sequence = self.next_sequence()?;
        let reading = self.input.pending();
        let first = self.clause;
        let checkpoints = &self.checkpoints[..self.clause_count];
        let (span, edges, start, end) = if whole {
            (reading, Edges::WHOLE, 0, self.baseline.len_bytes())
        } else {
            let (span, edges) = Checkpoint::select(reading, checkpoints, first..first + 1, None)
                .ok_or(SessionError::Selection)?;
            let start = first
                .checked_sub(1)
                .map_or(0, |i| usize::from(checkpoints[i].output_end));
            (
                span,
                edges,
                start,
                usize::from(checkpoints[first].output_end),
            )
        };
        let fixed = if self.scope == Scope::Clauses && !whole {
            let (from, end) = self.span(first, first + 1);
            self.visible.len_bytes() - (end - from)
        } else {
            self.baseline.len_bytes() - (end - start)
        };
        let query = Query {
            model: (),
            reading: span,
            contextual: &self.baseline.as_str()[start..end],
            edges,
        };
        let capacity = TEXT - fixed;
        // A navigation step has the same baseline and edges only while the
        // preceding selected view is current. Invalidate before a build so
        // dropping a suspended build cannot publish an incomplete catalog.
        let view = CatalogView {
            sequence: self.display.sequence,
            clause: first,
            whole,
            capacity,
        };
        let reuse = self.catalog_view.take() == Some(view);
        let built = if reuse {
            Ok(())
        } else {
            self.catalog
                .build_stream::<RULES>(
                    dict,
                    query,
                    scratch,
                    &mut self.candidate[..capacity],
                    &mut self.comparison[..capacity],
                    control,
                )
                .await
        };
        let result = match built {
            Ok(()) => self
                .catalog
                .render_stream::<RULES>(
                    dict,
                    usize::from(index),
                    query,
                    scratch,
                    &mut self.candidate[..capacity],
                    control,
                )
                .await
                .map(|text| text.map(str::len)),
            Err(error) => Err(error),
        };
        self.check(dict, control)?;
        let len = self.finish(result)?.ok_or(SessionError::Selection)?;
        let picked =
            core::str::from_utf8(&self.candidate[..len]).map_err(|_| SessionError::Selection)?;
        let picked = Utf8Buf::<TEXT>::try_from_str(picked)?;
        if whole {
            self.visible = picked;
            self.scope = Scope::Whole;
        } else {
            if self.scope != Scope::Clauses {
                self.reset_clauses()?;
            }
            self.replace(first, first + 1, picked.as_str())?;
        }
        self.catalog_view = Some(CatalogView { sequence, ..view });
        self.display = Display {
            sequence,
            candidates: self.catalog.len() as u8,
            selected: index,
        };
        Ok(self.display)
    }

    /// Selects an independent single-kanji panel candidate in frozen order.
    #[inline(never)]
    pub async fn panel(
        &mut self,
        dict: &mut StreamCompact<'_, impl ReadAt>,
        index: u8,
        scratch: &mut Scratch,
        control: ReadControl<'_>,
    ) -> Result<Display, SessionError> {
        self.check(dict, control)?;
        if self.media.is_some() {
            self.require_ack()?;
        }
        let sequence = self.next_sequence()?;
        let result = dict
            .candidate(
                self.input.pending(),
                usize::from(index),
                scratch,
                &mut self.candidate,
                control,
            )
            .await
            .map(|candidate| candidate.map(|(text, count)| (text.len(), count)));
        self.check(dict, control)?;
        let (len, count) = self
            .finish(result.map_err(Into::into))?
            .ok_or(SessionError::Selection)?;
        let count = count.min(255) as u8;
        if index >= count {
            return Err(SessionError::Selection);
        }
        let candidate =
            core::str::from_utf8(&self.candidate[..len]).map_err(|_| SessionError::Selection)?;
        self.visible = Utf8Buf::try_from_str(candidate)?;
        self.media = Some(dict.media());
        self.scope = Scope::Panel;
        self.display = Display {
            sequence,
            candidates: count,
            selected: index,
        };
        Ok(self.display)
    }

    /// Commits against an ACKed view after the last generation check. In
    /// partial mode it preserves the still-uncommitted suffix in InputState.
    pub fn commit(
        &mut self,
        dict: &mut StreamCompact<'_, impl ReadAt>,
        prefix: bool,
        control: ReadControl<'_>,
    ) -> Result<(), SessionError> {
        self.check(dict, control)?;
        self.require_ack()?;
        let (reading_end, output_end) = if prefix {
            if self.scope != Scope::Clauses || self.clause != 0 || self.clause_count < 2 {
                return Err(SessionError::Selection);
            }
            (
                usize::from(self.checkpoints[0].end),
                usize::from(self.visible_ends[0]),
            )
        } else {
            (self.input.pending().len(), self.visible.len_bytes())
        };
        let snapshot =
            Utf8Buf::<{ crate::session::INPUT_CAP }>::try_from_str(self.input.pending())?;
        self.input.commit_contextual(
            snapshot.as_str(),
            reading_end,
            &self.visible.as_str()[..output_end],
        )?;
        self.media = None;
        Ok(())
    }

    /// Changes the split between the current clause and the next one by one
    /// scalar, then re-solves the two affected spans with frozen outer contexts.
    #[inline(never)]
    pub async fn resize(
        &mut self,
        dict: &mut StreamCompact<'_, impl ReadAt>,
        wider: bool,
        work: &mut Workspace<'_>,
        scratch: &mut Scratch,
        limits: Limits,
        control: ReadControl<'_>,
    ) -> Result<Display, SessionError> {
        self.check(dict, control)?;
        self.require_ack()?;
        let first = self.clause;
        let next = first + 2;
        if self.scope != Scope::Clauses || next > self.clause_count {
            return Err(SessionError::Selection);
        }
        let sequence = self.next_sequence()?;
        let reading = self.input.pending();
        let checkpoints = &self.checkpoints[..self.clause_count];
        let start = usize::from(Checkpoint::start(checkpoints, first));
        let at = usize::from(checkpoints[first].end);
        let end = usize::from(checkpoints[first + 1].end);
        let split = if wider {
            reading[at..end].char_indices().nth(1).map(|(n, _)| at + n)
        } else {
            reading[start..at]
                .char_indices()
                .next_back()
                .map(|(n, _)| start + n)
        }
        .ok_or(SessionError::Selection)?;
        let (span, edges) =
            Checkpoint::select(reading, checkpoints, first..next, Some(split as u16))
                .ok_or(SessionError::Selection)?;
        let mut bytes = [0; TEXT];
        let mut pair = [Checkpoint::default(); 2];
        let result = match work
            .solve_stream(dict, span, scratch, edges, Policy::Reclaim, limits, control)
            .await
        {
            Ok(_) => {
                work.render_pair_stream(dict, span, scratch, &mut bytes, &mut pair, control)
                    .await
            }
            Err(error) => Err(error),
        };
        self.check(dict, control)?;
        let len = self.finish(result)?;
        let text = core::str::from_utf8(&bytes[..len]).map_err(|_| SessionError::Selection)?;
        let base = first
            .checked_sub(1)
            .map_or(0, |i| usize::from(self.checkpoints[i].output_end));
        let base_end = usize::from(self.checkpoints[first + 1].output_end);
        let visible_base = self.span(first, first + 1).0;

        let mut baseline = Utf8Buf::<TEXT>::new();
        baseline
            .push_str(&self.baseline.as_str()[..base])
            .map_err(InputError::from)?;
        baseline.push_str(text).map_err(InputError::from)?;
        baseline
            .push_str(&self.baseline.as_str()[base_end..])
            .map_err(InputError::from)?;
        self.replace(first, next, text)?;
        self.baseline = baseline;
        for later in &mut self.checkpoints[next..self.clause_count] {
            later.output_end = (usize::from(later.output_end) - base_end + base + len) as u16;
        }
        for (offset, checkpoint) in pair.into_iter().enumerate() {
            let i = first + offset;
            self.visible_ends[i] = visible_base as u16 + checkpoint.output_end;
            self.checkpoints[i] = Checkpoint {
                end: start as u16 + checkpoint.end,
                output_end: base as u16 + checkpoint.output_end,
                ..checkpoint
            };
        }
        self.display = Display {
            sequence,
            candidates: 0,
            selected: 0,
        };
        Ok(self.display)
    }
}

/// The standard 96-byte IMJP service body with one checkpoint per scalar.
pub type ImjpSession<const RULES: bool, const OUT: usize> = Session<RULES, 96, 64, OUT>;
