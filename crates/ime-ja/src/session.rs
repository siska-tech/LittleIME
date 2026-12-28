//! Fixed-capacity Japanese conversion session.
//!
//! `InputState` owns editing and selection state. Slice and streaming
//! sessions bind that state to a dictionary for resolving entry indices.
//!
//! State machine (normative):
//!
//! ```text
//! Idle --Convert(pending non-empty)--> Selecting
//! Selecting --Next/Prev/Convert--> Selecting (cycle)
//! Selecting --Commit--> Idle (selected surface -> output; remainder stays pending)
//! Selecting --Cancel--> Idle (pending kept, unchanged)
//! Idle      --Cancel--> Idle (pending and romaji cleared)
//! Idle      --Commit--> Idle (pending flushed to output as-is)
//! ```
//!
//! Capacity exhaustion never loses text: `push`-style operations fail with
//! `InputOverflow`/`OutputOverflow` and the session is byte-identical.

use crate::kana;
use crate::romaji::RomajiBuffer;
use ime_core::error::Error;
use ime_core::{InputAction, InputMode, SessionState, SessionStats, Utf8Buf};
use ime_dict::{Dict, MAX_HITS};

#[path = "stream_session.rs"]
mod streaming;
pub use streaming::{StreamScratch, StreamSession, StreamSessionError};
/// Maximum candidates shown for one conversion.
pub const MAX_CANDIDATES: usize = 8;
/// Pending-input capacity in bytes (Micro budget: kana are 3 B/scalar, so
/// ~85 morae; larger profiles get a larger session struct, not a heap).
pub const INPUT_CAP: usize = 256;
/// Default committed-output capacity in bytes.
pub const DEFAULT_OUTPUT_CAP: usize = 2048;

/// One entry of a candidate list. Small and `Copy`; text is resolved through
/// [`Session::candidate_text`] so nothing is duplicated per candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Candidate {
    /// Dictionary entry matching the whole reading.
    DictExact {
        /// Dictionary entry index.
        idx: u32,
    },
    /// Dictionary entry matching a prefix; `consumed` bytes of pending text
    /// are covered. On commit, the surface is committed and the remainder
    /// stays pending for another conversion.
    DictPrefix {
        /// Dictionary entry index.
        idx: u32,
        /// Byte count of the reading consumed (always a char boundary).
        consumed: u8,
    },
    /// Pending kana as-is (unknown-word fallback).
    RawKana,
    /// Pending kana converted to katakana.
    Katakana,
    /// Direct-mode literal text.
    Direct,
}

/// Resolved display text of a candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateText<'a> {
    /// Candidate renders as exactly this string.
    Full(&'a str),
    /// Prefix candidate: commit `surface`, keep `remainder` pending.
    Split {
        /// Text that would be committed.
        surface: &'a str,
        /// Text that stays pending after commit.
        remainder: &'a str,
    },
}

/// A conversion session over a borrowed dictionary.
///
/// `OUT` is the committed-output capacity in bytes; callers pick per profile
/// (Micro: 256..1024, Standard: 2048, WASM editor: larger or drained
/// incrementally).
pub struct Session<'d, const OUT: usize = DEFAULT_OUTPUT_CAP> {
    dict: &'d Dict<'d>,
    input: InputState<OUT>,
}

/// Fixed-capacity input, selection and committed text independent of storage.
pub struct InputState<const OUT: usize = DEFAULT_OUTPUT_CAP> {
    mode: InputMode,
    state: SessionState,
    pending: Utf8Buf<INPUT_CAP>,
    caret: usize,
    romaji: RomajiBuffer,
    candidates: [Candidate; MAX_CANDIDATES],
    cand_len: usize,
    selected: usize,
    output: Utf8Buf<OUT>,
    stats: SessionStats,
}

impl<'d, const OUT: usize> Session<'d, OUT> {
    /// Creates an idle session bound to `dict`.
    #[must_use]
    pub fn new(dict: &'d Dict<'d>, mode: InputMode) -> Self {
        Self {
            dict,
            input: InputState::new(mode),
        }
    }

    /// The bound dictionary.
    #[must_use]
    pub const fn dict(&self) -> &'d Dict<'d> {
        self.dict
    }

    /// Current lifecycle state.
    pub const fn state(&self) -> SessionState {
        self.input.state()
    }
    /// Current input mode.
    pub const fn mode(&self) -> InputMode {
        self.input.mode()
    }
    /// Byte offset of the caret.
    pub const fn caret(&self) -> usize {
        self.input.caret()
    }
    /// Index of the current selection.
    pub const fn selected(&self) -> usize {
        self.input.selected()
    }
    /// Collected session statistics.
    pub const fn stats(&self) -> SessionStats {
        self.input.stats()
    }
}

impl<const OUT: usize> InputState<OUT> {
    /// Creates an empty input state in the requested mode.
    #[must_use]
    pub fn new(mode: InputMode) -> Self {
        Self {
            mode,
            state: SessionState::Idle,
            pending: Utf8Buf::new(),
            caret: 0,
            romaji: RomajiBuffer::new(),
            candidates: [Candidate::RawKana; MAX_CANDIDATES],
            cand_len: 0,
            selected: 0,
            output: Utf8Buf::new(),
            stats: SessionStats::default(),
        }
    }

    /// Current lifecycle state.
    #[must_use]
    pub const fn state(&self) -> SessionState {
        self.state
    }

    /// Current input mode.
    #[must_use]
    pub const fn mode(&self) -> InputMode {
        self.mode
    }

    /// Uncommitted (pending) text: kana typed so far, or direct-mode text.
    #[must_use]
    pub fn pending(&self) -> &str {
        self.pending.as_str()
    }

    /// Unsettled ASCII romaji for a host preedit display at the current caret.
    #[must_use]
    pub fn unsettled_romaji(&self) -> &[u8] {
        self.romaji.bytes()
    }

    /// Whether edited text or unsettled romaji needs to be resolved.
    pub fn has_preedit(&self) -> bool {
        !self.pending.is_empty() || !self.romaji.is_empty()
    }

    /// Resolve the composer at the boundary of an experimental conversion.
    /// The caller can reuse this session for editing and explicit commits.
    pub fn contextual_reading(&mut self) -> Result<&str, Error> {
        self.flush_romaji()?;
        if self.pending.is_empty() {
            return Err(Error::NoPendingInput);
        }
        Ok(self.pending.as_str())
    }

    /// Commit a validated contextual candidate covering an explicit prefix.
    /// The caller supplies its immutable reading snapshot. A stale snapshot,
    /// non-boundary offset or output overflow leaves the edit intact.
    pub fn commit_contextual(
        &mut self,
        reading: &str,
        end: usize,
        surface: &str,
    ) -> Result<(), Error> {
        if !self.romaji.is_empty()
            || reading != self.pending.as_str()
            || end == 0
            || !reading.is_char_boundary(end)
            || surface.is_empty()
        {
            return Err(Error::InvalidState);
        }
        self.push_output(surface)?;
        self.pending.remove_prefix(end)?;
        self.caret = self.caret.saturating_sub(end);
        self.finish_selection();
        self.stats.commits = self.stats.commits.saturating_add(1);
        Ok(())
    }

    /// Byte offset of the caret inside [`pending`](Self::pending).
    #[must_use]
    pub const fn caret(&self) -> usize {
        self.caret
    }

    /// Committed output not yet drained by the host.
    #[must_use]
    pub fn output(&self) -> &str {
        self.output.as_str()
    }

    /// The candidate list of the current selection (empty when Idle).
    #[must_use]
    pub fn candidates(&self) -> &[Candidate] {
        &self.candidates[..self.cand_len]
    }

    /// Index of the currently selected candidate.
    #[must_use]
    pub const fn selected(&self) -> usize {
        self.selected
    }

    /// Collected statistics.
    #[must_use]
    pub const fn stats(&self) -> SessionStats {
        self.stats
    }

    /// Moves committed text into `dst` and clears the internal output buffer.
    /// Fails (losing nothing) when `dst` cannot hold it.
    pub fn drain_output_into<const M: usize>(&mut self, dst: &mut Utf8Buf<M>) -> Result<(), Error> {
        match dst.push_str(self.output.as_str()) {
            Ok(()) => {
                self.output.clear();
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// Appends to committed output with the right error semantics. On
    /// overflow nothing is appended (text is never lost, never silently
    /// auto-committed).
    fn push_output(&mut self, s: &str) -> Result<(), Error> {
        if self.output.len_bytes() + s.len() > OUT {
            return Err(Error::OutputOverflow);
        }
        self.output.push_str(s)
    }

    /// Inserts already-final kana/text at the caret, applying katakana mode.
    fn emit_str(&mut self, s: &str) -> Result<(), Error> {
        Self::insert_text(self.mode, &mut self.pending, &mut self.caret, s)
    }

    fn insert_text(
        mode: InputMode,
        pending: &mut Utf8Buf<INPUT_CAP>,
        caret: &mut usize,
        s: &str,
    ) -> Result<(), Error> {
        if mode == InputMode::Katakana {
            for c in s.chars() {
                let kc = kana::to_katakana_char(c);
                pending.insert_at(*caret, kc.encode_utf8(&mut [0u8; 4]))?;
                *caret += kc.len_utf8();
            }
            Ok(())
        } else {
            pending.insert_at(*caret, s)?;
            *caret += s.len();
            Ok(())
        }
    }

    /// Flushes the pending romaji buffer into pending text.
    ///
    /// `force_flush` may emit rule kana (which live in the static table) and
    /// literal ASCII bytes from the romaji buffer itself; to avoid aliasing
    /// `self` inside the closure, output is first copied to a local buffer
    /// (bounded: at most 3 bytes per pending byte, `MAX_ROMAJI` = 5).
    fn flush_romaji(&mut self) -> Result<(), Error> {
        Self::flush_parts(
            self.mode,
            &mut self.romaji,
            &mut self.pending,
            &mut self.caret,
        )
    }

    fn flush_parts(
        mode: InputMode,
        romaji: &mut RomajiBuffer,
        pending: &mut Utf8Buf<INPUT_CAP>,
        caret: &mut usize,
    ) -> Result<(), Error> {
        let mut local = [0u8; 32];
        let mut llen = 0usize;
        let mut lost = false;
        let mut next = romaji.clone();
        next.force_flush(|s| {
            if llen + s.len() <= local.len() {
                local[llen..llen + s.len()].copy_from_slice(s.as_bytes());
                llen += s.len();
            } else {
                lost = true;
            }
            Ok(())
        })?;
        debug_assert!(!lost, "flush buffer too small");
        if lost {
            return Err(Error::BufferFullInternal);
        }
        let s = core::str::from_utf8(&local[..llen]).unwrap_or("");
        if pending.len_bytes() + s.len() > INPUT_CAP {
            return Err(Error::InputOverflow);
        }
        Self::insert_text(mode, pending, caret, s)?;
        *romaji = next;
        Ok(())
    }

    /// Cycles to the next candidate (wraps).
    pub fn next_candidate(&mut self) -> Result<(), Error> {
        if self.state != SessionState::Selecting || self.cand_len == 0 {
            return Err(Error::InvalidState);
        }
        self.selected = (self.selected + 1) % self.cand_len;
        Ok(())
    }

    /// Cycles to the previous candidate (wraps).
    pub fn previous_candidate(&mut self) -> Result<(), Error> {
        if self.state != SessionState::Selecting || self.cand_len == 0 {
            return Err(Error::InvalidState);
        }
        self.selected = (self.selected + self.cand_len - 1) % self.cand_len;
        Ok(())
    }

    /// Commits the selected candidate (Selecting) or the pending text (Idle).
    ///
    /// `DictPrefix` commits only the matched surface; the remainder stays
    /// pending for a further conversion. On `OutputOverflow` nothing is
    /// changed and the caller must drain output first — text is never lost
    /// or silently auto-committed against the user's will.
    fn commit_with(&mut self, surface: Option<&str>) -> Result<(), Error> {
        match self.state {
            SessionState::Selecting => {
                let cand = self.candidates[self.selected];
                match cand {
                    Candidate::DictExact { .. } | Candidate::DictPrefix { .. } => {
                        let surface = surface.ok_or(Error::InvalidState)?;
                        let consumed = match cand {
                            Candidate::DictPrefix { consumed, .. } => usize::from(consumed),
                            _ => self.pending.len_bytes(),
                        };
                        if consumed > self.pending.len_bytes()
                            || !self.pending.as_str().is_char_boundary(consumed)
                        {
                            return Err(Error::InvalidState);
                        }
                        self.push_output(surface)?;
                        self.pending.remove_prefix(consumed)?;
                        self.caret = self.pending.len_bytes();
                        self.finish_selection();
                    }
                    Candidate::RawKana | Candidate::Direct | Candidate::Katakana => {
                        self.append_pending(matches!(cand, Candidate::Katakana))?;
                        self.finish_selection();
                    }
                }
                self.stats.commits = self.stats.commits.saturating_add(1);
                Ok(())
            }
            SessionState::Idle => {
                self.flush_romaji()?;
                if self.pending.is_empty() {
                    return Ok(()); // no-op, nothing pending
                }
                self.append_pending(false)?;
                self.stats.commits = self.stats.commits.saturating_add(1);
                Ok(())
            }
        }
    }

    fn append_pending(&mut self, katakana: bool) -> Result<(), Error> {
        if self.pending.len_bytes() > OUT - self.output.len_bytes() {
            return Err(Error::OutputOverflow);
        }
        let pending = self.pending.as_str();
        if katakana {
            // Hiragana-to-katakana substitution preserves each UTF-8 width.
            for c in pending.chars().map(kana::to_katakana_char) {
                self.output.push_char(c)?;
            }
        } else {
            self.output.push_str(pending)?;
        }
        self.pending.clear();
        self.caret = 0;
        Ok(())
    }

    fn note_conversion(&mut self) {
        self.stats.conversions = self.stats.conversions.saturating_add(1);
    }

    fn select(&mut self, selection: Selection) {
        self.candidates = selection.candidates;
        self.cand_len = selection.len;
        self.selected = 0;
        self.state = SessionState::Selecting;
    }

    fn selected_index(&self) -> Option<u32> {
        match self.candidates().get(self.selected)? {
            Candidate::DictExact { idx } | Candidate::DictPrefix { idx, .. } => Some(*idx),
            _ => None,
        }
    }

    pub(crate) fn finish_selection(&mut self) {
        self.state = SessionState::Idle;
        self.cand_len = 0;
        self.selected = 0;
    }

    /// Cancels: Selecting -> Idle with pending intact; Idle -> clears
    /// pending text and romaji. Never touches committed output.
    pub fn cancel(&mut self) {
        self.stats.cancels = self.stats.cancels.saturating_add(1);
        if self.state == SessionState::Selecting {
            self.finish_selection();
            return;
        }
        self.romaji.clear();
        self.pending.clear();
        self.caret = 0;
    }

    /// Backspace: while Selecting, cancel back to Idle (mainstream IME).
    /// Otherwise remove pending romaji bytes first (restoring partial
    /// romaji state), then pending scalars left of the caret.
    pub fn backspace(&mut self) -> Result<(), Error> {
        if self.state == SessionState::Selecting {
            self.cancel();
            return Ok(());
        }
        if !self.romaji.is_empty() {
            self.romaji.pop();
            return Ok(());
        }
        // Measure the scalar width before removing (Utf8Buf returns the
        // char; recompute width from it).
        let s = self.pending.as_str();
        if self.caret == 0 || self.caret > s.len() {
            return Ok(());
        }
        let prefix = &s[..self.caret];
        if let Some(c) = prefix.chars().next_back() {
            self.pending.remove_before(self.caret);
            self.caret -= c.len_utf8();
        }
        Ok(())
    }

    /// Delete-forward at the caret (caret unchanged).
    pub fn delete(&mut self) -> Result<(), Error> {
        if self.state == SessionState::Selecting {
            return Err(Error::InvalidState);
        }
        self.pending.remove_at(self.caret);
        Ok(())
    }

    /// Moves the caret left within pending text.
    pub fn move_left(&mut self) -> Result<(), Error> {
        if self.state == SessionState::Selecting {
            return Err(Error::InvalidState);
        }
        self.flush_romaji()?;
        if self.caret == 0 {
            return Ok(());
        }
        self.caret = prev_char_boundary(self.pending.as_str(), self.caret - 1);
        Ok(())
    }

    /// Moves the caret right within pending text.
    pub fn move_right(&mut self) -> Result<(), Error> {
        if self.state == SessionState::Selecting {
            return Err(Error::InvalidState);
        }
        self.flush_romaji()?;
        let len = self.pending.len_bytes();
        if self.caret >= len {
            self.caret = len;
            return Ok(());
        }
        let s = self.pending.as_str();
        let mut next = self.caret + 1;
        while next < len && !s.is_char_boundary(next) {
            next += 1;
        }
        self.caret = next;
        Ok(())
    }

    /// Cycles the input mode (Hiragana -> Katakana -> Direct). Cancels an
    /// in-progress selection and flushes pending romaji first so no partial
    /// romaji state straddles modes.
    pub fn switch_language(&mut self) -> Result<(), Error> {
        if self.state == SessionState::Selecting {
            self.cancel();
        }
        self.flush_romaji()?;
        self.mode = self.mode.next();
        Ok(())
    }

    /// Segment widening is a multi-bunsetsu feature. In this session the
    /// whole pending string converts as one segment; report cleanly.
    pub fn expand_segment(&mut self) -> Result<(), Error> {
        Err(Error::Unsupported)
    }

    /// See [`expand_segment`](Self::expand_segment).
    pub fn shrink_segment(&mut self) -> Result<(), Error> {
        Err(Error::Unsupported)
    }

    /// Applies an editing action without consulting a dictionary. Conversion
    /// and commit are handled by the bound session.
    pub fn edit(&mut self, action: InputAction) -> Result<(), Error> {
        match action {
            InputAction::InsertScalar(c) => self.insert_scalar(c),
            InputAction::Backspace => self.backspace(),
            InputAction::Delete => self.delete(),
            InputAction::MoveLeft => self.move_left(),
            InputAction::MoveRight => self.move_right(),
            InputAction::NextCandidate => self.next_candidate(),
            InputAction::PreviousCandidate => self.previous_candidate(),
            InputAction::ExpandSegment => self.expand_segment(),
            InputAction::ShrinkSegment => self.shrink_segment(),
            InputAction::Cancel => {
                self.cancel();
                Ok(())
            }
            InputAction::SwitchLanguage => self.switch_language(),
            InputAction::Convert | InputAction::Commit => Err(Error::InvalidState),
        }
    }

    /// Flushes composed romaji and inserts one scalar without interpreting it
    /// as a romaji keystroke or applying the current script to that scalar.
    pub fn insert_literal_scalar(&mut self, scalar: char) -> Result<(), Error> {
        self.insert_after_flush(scalar, InputMode::Direct)?;
        self.finish_selection();
        Ok(())
    }

    fn insert_after_flush(&mut self, scalar: char, mode: InputMode) -> Result<(), Error> {
        let previous_romaji = self.romaji.clone();
        let previous_pending = self.pending.clone();
        let previous_caret = self.caret;
        self.flush_romaji()?;
        let mut scalar_bytes = [0; 4];
        let bytes = scalar.encode_utf8(&mut scalar_bytes);
        if let Err(error) = Self::insert_text(mode, &mut self.pending, &mut self.caret, bytes) {
            self.romaji = previous_romaji;
            self.pending = previous_pending;
            self.caret = previous_caret;
            return Err(error);
        }
        Ok(())
    }

    /// Inserts one scalar: romaji letters feed the FSM in Japanese modes;
    /// anything else (kana from soft keyboards, digits, punctuation) flushes
    /// the romaji buffer and inserts directly.
    ///
    /// Soft keyboards often send typographic apostrophes (U+2018/2019);
    /// they normalize to the romaji separator `'` before feeding.
    fn insert_scalar(&mut self, c: char) -> Result<(), Error> {
        let c = match c {
            '\u{2018}' | '\u{2019}' => '\'',
            c => c,
        };
        if self.mode == InputMode::Direct {
            self.pending
                .insert_at(self.caret, c.encode_utf8(&mut [0u8; 4]))?;
            self.caret += c.len_utf8();
            return Ok(());
        }

        if crate::romaji::is_romaji_char(c) {
            let mut next = self.romaji.clone();
            let mut out = Utf8Buf::<32>::new();
            next.feed(c, |text| out.push_str(text))?;
            if self.pending.len_bytes() + out.len_bytes() > INPUT_CAP {
                return Err(Error::InputOverflow);
            }
            self.emit_str(out.as_str())?;
            self.romaji = next;
        } else {
            self.insert_after_flush(c, self.mode)?;
        }
        // An accepted key returns a selection to the editing state.
        if self.state == SessionState::Selecting {
            self.finish_selection();
        }
        Ok(())
    }
}

impl<'d, const OUT: usize> Session<'d, OUT> {
    /// Uncommitted text.
    pub fn pending(&self) -> &str {
        self.input.pending()
    }
    /// Unsettled ASCII romaji.
    pub fn unsettled_romaji(&self) -> &[u8] {
        self.input.unsettled_romaji()
    }
    /// Whether preedit needs to be resolved.
    pub fn has_preedit(&self) -> bool {
        self.input.has_preedit()
    }
    /// Committed text waiting to be drained.
    pub fn output(&self) -> &str {
        self.input.output()
    }
    /// Candidate list of the current selection.
    pub fn candidates(&self) -> &[Candidate] {
        self.input.candidates()
    }

    /// Settles pending romaji and returns the reading.
    pub fn contextual_reading(&mut self) -> Result<&str, Error> {
        self.input.contextual_reading()
    }

    /// Commits a contextual conversion result against its reading snapshot.
    pub fn commit_contextual(
        &mut self,
        reading: &str,
        end: usize,
        surface: &str,
    ) -> Result<(), Error> {
        self.input.commit_contextual(reading, end, surface)
    }

    /// Moves committed output into caller storage.
    pub fn drain_output_into<const M: usize>(&mut self, dst: &mut Utf8Buf<M>) -> Result<(), Error> {
        self.input.drain_output_into(dst)
    }

    /// Cycles forward through candidates.
    pub fn next_candidate(&mut self) -> Result<(), Error> {
        self.input.next_candidate()
    }
    /// Cycles backward through candidates.
    pub fn previous_candidate(&mut self) -> Result<(), Error> {
        self.input.previous_candidate()
    }
    /// Cancels the current conversion or pending edit.
    pub fn cancel(&mut self) {
        self.input.cancel();
    }
    /// Deletes one unit before the caret, or cancels selection.
    pub fn backspace(&mut self) -> Result<(), Error> {
        self.input.backspace()
    }
    /// Deletes the character at the caret.
    pub fn delete(&mut self) -> Result<(), Error> {
        self.input.delete()
    }
    /// Moves the caret left.
    pub fn move_left(&mut self) -> Result<(), Error> {
        self.input.move_left()
    }
    /// Moves the caret right.
    pub fn move_right(&mut self) -> Result<(), Error> {
        self.input.move_right()
    }
    /// Cycles the input mode.
    pub fn switch_language(&mut self) -> Result<(), Error> {
        self.input.switch_language()
    }
    /// Requests segment widening.
    pub fn expand_segment(&mut self) -> Result<(), Error> {
        self.input.expand_segment()
    }
    /// Requests segment narrowing.
    pub fn shrink_segment(&mut self) -> Result<(), Error> {
        self.input.shrink_segment()
    }

    /// Resolves the display text of candidate `i`.
    ///
    /// `scratch` is caller-owned (profile-sized); returns `None` when out of
    /// range or when the dictionary rejects the stored index (fails safe).
    pub fn candidate_text<'a, const N: usize>(
        &'a self,
        i: usize,
        scratch: &'a mut Utf8Buf<N>,
    ) -> Option<CandidateText<'a>>
    where
        'd: 'a,
    {
        let cand = *self.candidates().get(i)?;
        match cand {
            Candidate::DictExact { idx } => Some(CandidateText::Full(self.dict.surface(idx)?)),
            Candidate::DictPrefix { idx, consumed } => {
                let surface = self.dict.surface(idx)?;
                let rem = self.pending().get(consumed as usize..)?;
                Some(CandidateText::Split {
                    surface,
                    remainder: rem,
                })
            }
            Candidate::RawKana | Candidate::Direct => {
                scratch.clear();
                scratch.push_str(self.pending()).ok()?;
                Some(CandidateText::Full(scratch.as_str()))
            }
            Candidate::Katakana => {
                scratch.clear();
                for c in self.pending().chars() {
                    scratch.push_char(kana::to_katakana_char(c)).ok()?;
                }
                Some(CandidateText::Full(scratch.as_str()))
            }
        }
    }

    /// Starts conversion or cycles an existing selection.
    pub fn convert(&mut self) -> Result<(), Error> {
        self.input.note_conversion();
        if self.state() == SessionState::Selecting {
            return self.next_candidate();
        }
        self.input.flush_romaji()?;
        let reading = self.pending();
        if reading.is_empty() {
            return Err(Error::NoPendingInput);
        }
        let mut selection = Selection::new(self.mode(), reading.len());
        let mut hits = [(0, 0); MAX_HITS];
        let mut indices = [0; MAX_HITS];
        while let Some(end) = selection.query {
            let n = self
                .dict
                .lookup_exact(&reading.as_bytes()[..end], &mut indices);
            for (slot, &index) in hits.iter_mut().zip(&indices[..n]) {
                let entry = self
                    .dict
                    .entry(index)
                    .ok_or(ime_dict::DictError::BadEntry)?;
                *slot = (entry.freq, index);
            }
            selection.accept(self.mode(), reading, &mut hits[..n], end);
        }
        self.input.select(selection);
        Ok(())
    }

    /// Commits the candidate or pending text into the fixed output buffer.
    pub fn commit(&mut self) -> Result<(), Error> {
        let surface = self
            .input
            .selected_index()
            .map(|idx| self.dict.surface(idx).ok_or(ime_dict::DictError::BadEntry))
            .transpose()?;
        self.input.commit_with(surface)
    }

    /// Handles one semantic action. This is the only entry point adapters
    /// need; every platform (native, embedded, WASM) maps its key events to
    /// [`InputAction`] and calls this.
    pub fn handle(&mut self, action: InputAction) -> Result<(), Error> {
        self.input.stats.actions = self.input.stats.actions.saturating_add(1);
        let r = match action {
            InputAction::Convert => self.convert(),
            InputAction::Commit => self.commit(),
            action => self.input.edit(action),
        };
        if matches!(r, Err(Error::InputOverflow) | Err(Error::OutputOverflow)) {
            self.input.stats.capacity_errors = self.input.stats.capacity_errors.saturating_add(1);
        }
        r
    }
}

struct Selection {
    candidates: [Candidate; MAX_CANDIDATES],
    len: usize,
    query: Option<usize>,
}

impl Selection {
    fn new(mode: InputMode, len: usize) -> Self {
        let mut selection = Self {
            candidates: [Candidate::RawKana; MAX_CANDIDATES],
            len: 0,
            query: Some(len),
        };
        if mode == InputMode::Direct {
            selection.push(Candidate::Direct);
            selection.query = None;
        }
        selection
    }

    fn push(&mut self, candidate: Candidate) {
        if self.len < MAX_CANDIDATES {
            self.candidates[self.len] = candidate;
            self.len += 1;
        }
    }

    fn accept(&mut self, mode: InputMode, reading: &str, hits: &mut [(u16, u32)], shorter: usize) {
        let end = self.query.take().unwrap_or(0);
        if !hits.is_empty() {
            if end == reading.len() {
                sort_by_freq_desc(hits);
                for &(_, idx) in hits.iter() {
                    self.push(Candidate::DictExact { idx });
                }
            } else if let Some(&(_, idx)) = hits.iter().max() {
                self.push(Candidate::DictPrefix {
                    idx,
                    consumed: end as u8,
                });
            }
        } else if end > 0 && shorter > 0 {
            let next = prev_char_boundary(reading, (end - 1).min(shorter));
            if next != 0 {
                self.query = Some(next);
                return;
            }
        }
        if mode == InputMode::Hiragana {
            self.push(Candidate::RawKana);
            self.push(Candidate::Katakana);
        } else {
            self.push(Candidate::Katakana);
            self.push(Candidate::RawKana);
        }
    }
}

fn prev_char_boundary(s: &str, mut i: usize) -> usize {
    if i >= s.len() {
        i = s.len();
    }
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Deterministic ordering: freq descending, index ascending on ties.
fn sort_by_freq_desc(a: &mut [(u16, u32)]) {
    for i in 1..a.len() {
        let mut j = i;
        while j > 0 && (a[j - 1].0 < a[j].0 || (a[j - 1].0 == a[j].0 && a[j - 1].1 > a[j].1)) {
            a.swap(j - 1, j);
            j -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ime_core::InputAction::*;
    use std::boxed::Box;
    use std::format;
    use std::string::ToString;
    use std::vec;
    use std::vec::Vec;

    /// Builds a tiny in-memory dictionary from (reading, surface, freq).
    fn test_dict(entries: &[(&str, &str, u16)]) -> Vec<u8> {
        let list: Vec<ime_builder::Entry> = entries
            .iter()
            .map(|(r, s, f)| ime_builder::Entry {
                reading: r.to_string(),
                surface: s.to_string(),
                freq: *f,
                pos: ime_builder::POS_DEFAULT.to_string(),
            })
            .collect();
        ime_builder::build_vec(&list).expect("build")
    }

    struct Harness {
        bytes: Vec<u8>,
    }

    impl Harness {
        fn session<const OUT: usize>(&self) -> ime_dict::Dict<'static> {
            // Leaked only inside tests so lifetimes stay simple.
            let b: &'static [u8] = Box::leak(self.bytes.clone().into_boxed_slice());
            ime_dict::Dict::open(b).expect("open")
        }
    }

    fn type_str<const OUT: usize>(s: &mut Session<'_, OUT>, text: &str) -> Result<(), Error> {
        for c in text.chars() {
            s.handle(InsertScalar(c))?;
        }
        Ok(())
    }

    fn harness() -> Harness {
        Harness {
            bytes: test_dict(&[
                ("にほん", "日本", 900),
                ("にほん", "二本", 300),
                ("ご", "語", 500),
                ("にほんご", "日本語", 950),
                ("かえり", "帰り", 700),
                ("か", "我", 200),
                ("にほん", "仁坤", 100),
                ("とうきょう", "東京", 999),
            ]),
        }
    }

    #[test]
    fn romaji_to_candidate_to_commit() {
        let h = harness();
        let dict = h.session::<256>();
        let mut s: Session<256> = Session::new(&dict, InputMode::Hiragana);
        type_str(&mut s, "nihongo").unwrap();
        assert_eq!(s.pending(), "にほんご");
        assert_eq!(s.state(), SessionState::Idle);
        s.handle(Convert).unwrap();
        assert_eq!(s.state(), SessionState::Selecting);
        assert_eq!(s.candidates().len(), 3); // exact + raw + katakana
        let mut scratch = Utf8Buf::<64>::new();
        match s.candidate_text(0, &mut scratch).unwrap() {
            CandidateText::Full(t) => assert_eq!(t, "日本語"),
            _ => panic!("expected Full"),
        }
        s.handle(Commit).unwrap();
        assert_eq!(s.output(), "日本語");
        assert!(s.pending().is_empty());
        assert_eq!(s.state(), SessionState::Idle);
    }

    #[test]
    fn freq_ordering_and_cycles() {
        let h = harness();
        let dict = h.session::<256>();
        let mut s: Session<256> = Session::new(&dict, InputMode::Hiragana);
        type_str(&mut s, "nihon").unwrap();
        s.handle(Convert).unwrap();
        let mut scratch = Utf8Buf::<64>::new();
        let first = match s.candidate_text(s.selected(), &mut scratch).unwrap() {
            CandidateText::Full(t) => t.to_string(),
            _ => panic!(),
        };
        assert_eq!(first, "日本"); // freq 900 first
        let mut seen = vec![first];
        for _ in 0..5 {
            s.handle(NextCandidate).unwrap();
            let t = match s.candidate_text(s.selected(), &mut scratch).unwrap() {
                CandidateText::Full(t) => t.to_string(),
                CandidateText::Split { surface, .. } => format!("{surface}|remainder"),
            };
            seen.push(t);
        }
        // Wraps back to start after full cycle (3 candidates + 2 raw/kata).
        assert_eq!(seen[1], "二本");
        assert_eq!(seen[2], "仁坤");
        assert_eq!(seen[3], "にほん"); // raw kana fallback
        assert_eq!(seen[4], "ニホン");
        assert_eq!(seen[5], "日本"); // wrapped
    }

    #[test]
    fn prefix_candidate_keeps_remainder() {
        let h = harness();
        let dict = h.session::<256>();
        let mut s: Session<256> = Session::new(&dict, InputMode::Hiragana);
        // "nihonkago" -> にほんかご: no full match; prefix にほん hits.
        type_str(&mut s, "nihonkago").unwrap();
        s.handle(Convert).unwrap();
        let mut scratch = Utf8Buf::<64>::new();
        match s.candidate_text(0, &mut scratch).unwrap() {
            CandidateText::Split { surface, remainder } => {
                assert_eq!(surface, "日本");
                assert_eq!(remainder, "かご");
            }
            _ => panic!("expected Split"),
        }
        s.handle(Commit).unwrap();
        assert_eq!(s.output(), "日本");
        assert_eq!(s.pending(), "かご"); // remainder stays for another convert
    }

    #[test]
    fn cancel_selection_keeps_pending_then_clears() {
        let h = harness();
        let dict = h.session::<256>();
        let mut s: Session<256> = Session::new(&dict, InputMode::Hiragana);
        type_str(&mut s, "nihon").unwrap();
        s.handle(Convert).unwrap();
        s.handle(Cancel).unwrap();
        assert_eq!(s.state(), SessionState::Idle);
        assert_eq!(s.pending(), "にほん");
        s.handle(Cancel).unwrap();
        assert!(s.pending().is_empty());
    }

    #[test]
    fn backspace_restores_partial_romaji_then_kana() {
        let h = harness();
        let dict = h.session::<256>();
        let mut s: Session<256> = Session::new(&dict, InputMode::Hiragana);
        type_str(&mut s, "kak").unwrap();
        assert_eq!(s.pending(), "か"); // "k" pending in romaji buffer
        s.handle(Backspace).unwrap(); // drops pending 'k'
        assert_eq!(s.pending(), "か");
        s.handle(Backspace).unwrap(); // drops か
        assert_eq!(s.pending(), "");
        // nn -> ん, one backspace restores the n-pending? spec: pending byte
        // already consumed; backspace removes ん (documented).
        type_str(&mut s, "nn").unwrap();
        assert_eq!(s.pending(), "ん");
        s.handle(Backspace).unwrap();
        assert_eq!(s.pending(), "");
    }

    #[test]
    fn katakana_mode_and_switch_cycle() {
        let h = harness();
        let dict = h.session::<256>();
        let mut s: Session<256> = Session::new(&dict, InputMode::Hiragana);
        s.handle(SwitchLanguage).unwrap();
        assert_eq!(s.mode(), InputMode::Katakana);
        type_str(&mut s, "nihon").unwrap();
        assert_eq!(s.pending(), "ニホ"); // trailing n stays pending (spec)
        s.handle(SwitchLanguage).unwrap();
        assert_eq!(s.mode(), InputMode::Direct);
        assert_eq!(s.pending(), "ニホン"); // mode switch force-flushes romaji
        type_str(&mut s, "abc").unwrap();
        assert_eq!(s.pending(), "ニホンabc");
        s.handle(Commit).unwrap();
        assert_eq!(s.output(), "ニホンabc");
    }

    #[test]
    fn direct_mode_bypasses_kkc() {
        let h = harness();
        let dict = h.session::<256>();
        let mut s: Session<256> = Session::new(&dict, InputMode::Direct);
        type_str(&mut s, "hello").unwrap();
        s.handle(Convert).unwrap();
        assert_eq!(s.candidates().len(), 1);
        s.handle(Commit).unwrap();
        assert_eq!(s.output(), "hello");
    }

    #[test]
    fn input_overflow_never_loses_text() {
        let h = harness();
        let dict = h.session::<256>();
        let mut s: Session<8> = Session::new(&dict, InputMode::Direct);
        type_str(&mut s, "abcd").unwrap();
        // Output cap 8: committing "abcd" twice must fail the second time.
        s.handle(Commit).unwrap();
        type_str(&mut s, "efgh").unwrap();
        s.handle(Commit).unwrap();
        let r = {
            type_str(&mut s, "ijkl").unwrap();
            s.handle(Commit)
        };
        assert_eq!(r, Err(Error::OutputOverflow));
        // Nothing lost: pending still holds "ijkl", output intact.
        assert_eq!(s.pending(), "ijkl");
        assert_eq!(s.output(), "abcdefgh");
        // Drain, then commit succeeds.
        let mut dst = Utf8Buf::<16>::new();
        s.drain_output_into(&mut dst).unwrap();
        assert_eq!(dst.as_str(), "abcdefgh");
        s.handle(Commit).unwrap();
        assert_eq!(s.output(), "ijkl");
    }

    #[test]
    fn caret_movement_and_delete() {
        let h = harness();
        let dict = h.session::<256>();
        let mut s: Session<256> = Session::new(&dict, InputMode::Hiragana);
        type_str(&mut s, "ka").unwrap(); // か, caret=3
        s.handle(MoveLeft).unwrap();
        assert_eq!(s.caret(), 0);
        type_str(&mut s, "ku").unwrap(); // く inserted at front, caret after く
        assert_eq!(s.pending(), "くか");
        s.handle(Delete).unwrap(); // delete か
        assert_eq!(s.pending(), "く");
    }

    #[test]
    fn unknown_word_fallback_always_present() {
        let h = harness();
        let dict = h.session::<256>();
        let mut s: Session<256> = Session::new(&dict, InputMode::Hiragana);
        type_str(&mut s, "zyz").unwrap(); // づz? z+y -> じ pending? "zyz": zy->じ, z pending->flush z
        s.handle(Convert).unwrap();
        assert!(!s.candidates().is_empty());
        s.handle(Commit).unwrap();
        assert!(!s.output().is_empty()); // input never vanishes
    }

    #[test]
    fn segment_ops_report_unsupported() {
        let h = harness();
        let dict = h.session::<256>();
        let mut s: Session<256> = Session::new(&dict, InputMode::Hiragana);
        assert_eq!(s.handle(ExpandSegment), Err(Error::Unsupported));
        assert_eq!(s.handle(ShrinkSegment), Err(Error::Unsupported));
    }
}
