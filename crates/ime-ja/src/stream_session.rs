//! Session adapter for positional dictionary access.

use ime_dict::format::MAX_STRING_LEN;
use ime_dict::read_at::{ReadAt, ReadControl, ReadError};
use ime_dict::stream::{StreamDict, StreamError};

use super::*;

/// An editing or dictionary failure from a streaming session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamSessionError {
    /// Editing, capacity or session-state error.
    Input(Error),
    /// Dictionary format or media error.
    Dictionary(StreamError),
}

impl From<Error> for StreamSessionError {
    fn from(value: Error) -> Self {
        Self::Input(value)
    }
}

impl From<StreamError> for StreamSessionError {
    fn from(value: StreamError) -> Self {
        Self::Dictionary(value)
    }
}

/// A fixed-capacity session bound to one validated dictionary.
///
/// Pending input and committed output can be recovered on media loss via
/// `into_input`. Candidate indices are scoped to the current binding.
pub struct StreamSession<'d, 'cache, S, const OUT: usize = DEFAULT_OUTPUT_CAP> {
    dict: &'d mut StreamDict<'cache, S>,
    input: InputState<OUT>,
}

/// Reusable service-owned working memory for conversion and commit.
pub struct StreamScratch {
    pending: Utf8Buf<INPUT_CAP>,
    bytes: [u8; MAX_STRING_LEN],
    hits: [(u16, u32); MAX_HITS],
}

impl StreamScratch {
    /// Creates an empty work area for one action at a time.
    pub const fn new() -> Self {
        Self {
            pending: Utf8Buf::new(),
            bytes: [0; MAX_STRING_LEN],
            hits: [(0, 0); MAX_HITS],
        }
    }
}

impl Default for StreamScratch {
    fn default() -> Self {
        Self::new()
    }
}

impl<S, const OUT: usize> core::ops::Deref for StreamSession<'_, '_, S, OUT> {
    type Target = InputState<OUT>;

    fn deref(&self) -> &Self::Target {
        &self.input
    }
}

impl<'d, 'cache, S: ReadAt, const OUT: usize> StreamSession<'d, 'cache, S, OUT> {
    /// Binds fixed-capacity input state to a validated reader.
    pub fn bind(dict: &'d mut StreamDict<'cache, S>, mut input: InputState<OUT>) -> Self {
        input.finish_selection();
        Self { dict, input }
    }

    /// Releases the dictionary, preserving pending and committed text.
    pub fn into_input(mut self) -> InputState<OUT> {
        self.input.finish_selection();
        self.input
    }

    /// Moves committed text into caller storage.
    pub fn drain_output_into<const M: usize>(&mut self, dst: &mut Utf8Buf<M>) -> Result<(), Error> {
        self.input.drain_output_into(dst)
    }

    fn media_result<T>(&mut self, result: Result<T, StreamError>) -> Result<T, StreamSessionError> {
        if matches!(result, Err(StreamError::Read(ReadError::MediaChanged))) {
            self.input.finish_selection();
        }
        Ok(result?)
    }

    /// Handles one action, suspending for dictionary reads when needed.
    /// Dropping a pending action leaves pending input, candidates and output
    /// available for retry. Observing media loss discards stale candidates.
    pub async fn handle(
        &mut self,
        action: InputAction,
        control: ReadControl<'_>,
    ) -> Result<(), StreamSessionError> {
        self.handle_with_scratch(action, &mut StreamScratch::new(), control)
            .await
    }

    /// Handles an action using fixed working memory supplied by the service.
    pub async fn handle_with_scratch(
        &mut self,
        action: InputAction,
        scratch: &mut StreamScratch,
        control: ReadControl<'_>,
    ) -> Result<(), StreamSessionError> {
        self.input.stats.actions = self.input.stats.actions.saturating_add(1);
        let result = match action {
            InputAction::Convert => self.convert(scratch, control).await,
            InputAction::Commit => self.commit(&mut scratch.bytes, control).await,
            InputAction::NextCandidate | InputAction::PreviousCandidate => {
                if self.mode() != InputMode::Direct {
                    let checked = self.dict.check(control);
                    self.media_result(checked)?;
                }
                self.input.edit(action).map_err(Into::into)
            }
            _ => self.input.edit(action).map_err(Into::into),
        };
        if matches!(
            result,
            Err(StreamSessionError::Input(
                Error::InputOverflow | Error::OutputOverflow
            ))
        ) {
            self.input.stats.capacity_errors = self.input.stats.capacity_errors.saturating_add(1);
        }
        result
    }

    async fn convert(
        &mut self,
        scratch: &mut StreamScratch,
        control: ReadControl<'_>,
    ) -> Result<(), StreamSessionError> {
        self.input.note_conversion();
        if self.mode() != InputMode::Direct {
            let checked = self.dict.check(control);
            self.media_result(checked)?;
        }
        if self.state() == SessionState::Selecting {
            return Ok(self.input.next_candidate()?);
        }

        let StreamScratch {
            pending,
            bytes,
            hits,
        } = scratch;
        pending.clear();
        pending.push_str(self.input.pending.as_str())?;
        let mut caret = self.input.caret;
        let mut romaji = self.input.romaji.clone();
        let mode = self.input.mode;
        InputState::<OUT>::flush_parts(mode, &mut romaji, pending, &mut caret)?;
        if pending.is_empty() {
            return Err(Error::NoPendingInput.into());
        }
        let reading = pending.as_str();
        let mut selection = Selection::new(mode, reading.len());
        while let Some(end) = selection.query {
            let result = self
                .dict
                .lookup_exact_with_scratch(&reading.as_bytes()[..end], hits, bytes, control)
                .await;
            let (count, shorter) = self.media_result(result)?;
            selection.accept(mode, reading, &mut hits[..count], shorter);
        }
        // Flush the original composer only after every read succeeded.
        self.input.flush_romaji()?;
        self.input.select(selection);
        Ok(())
    }

    async fn commit(
        &mut self,
        bytes: &mut [u8],
        control: ReadControl<'_>,
    ) -> Result<(), StreamSessionError> {
        let surface = if let Some(idx) = self.input.selected_index() {
            let result = self.dict.surface(idx, bytes, control).await;
            Some(self.media_result(result)?)
        } else {
            if self.state() == SessionState::Selecting && self.mode() != InputMode::Direct {
                let checked = self.dict.check(control);
                self.media_result(checked)?;
            }
            None
        };
        Ok(self.input.commit_with(surface)?)
    }

    /// Resolves one candidate. Dictionary and katakana text use caller
    /// scratch; a prefix candidate also returns the unconverted remainder.
    pub async fn candidate_text<'a>(
        &'a mut self,
        index: usize,
        scratch: &'a mut [u8],
        control: ReadControl<'_>,
    ) -> Result<Option<CandidateText<'a>>, StreamSessionError> {
        let Some(candidate) = self.input.candidates().get(index).copied() else {
            return Ok(None);
        };
        if self.mode() != InputMode::Direct {
            let checked = self.dict.check(control);
            self.media_result(checked)?;
        }
        let result = match candidate {
            Candidate::DictExact { idx } => {
                let result = self.dict.surface(idx, scratch, control).await;
                CandidateText::Full(self.media_result(result)?)
            }
            Candidate::DictPrefix { idx, consumed } => {
                let result = self.dict.surface(idx, scratch, control).await;
                let surface = self.media_result(result)?;
                let remainder = self
                    .pending()
                    .get(usize::from(consumed)..)
                    .ok_or(Error::InvalidState)?;
                CandidateText::Split { surface, remainder }
            }
            Candidate::RawKana | Candidate::Direct => CandidateText::Full(self.pending()),
            Candidate::Katakana => {
                let mut len = 0;
                for c in self.pending().chars().map(kana::to_katakana_char) {
                    let end = len + c.len_utf8();
                    c.encode_utf8(scratch.get_mut(len..end).ok_or(Error::BufferFullInternal)?);
                    len = end;
                }
                let text =
                    core::str::from_utf8(&scratch[..len]).map_err(|_| Error::BufferFullInternal)?;
                CandidateText::Full(text)
            }
        };
        Ok(Some(result))
    }
}
