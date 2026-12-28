//! OS-neutral semantic input actions.
//!
//! Key codes (USB HID, PC/AT, touch, soft keyboard) are mapped to these
//! actions by platform adapters. The core never sees raw key codes.

/// A semantic editing/conversion operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputAction {
    /// Insert one Unicode scalar (romaji letters, kana from soft keyboards,
    /// digits, punctuation...).
    InsertScalar(char),
    /// Delete the scalar to the left of the caret (also restores partial
    /// romaji state per the romaji spec).
    Backspace,
    /// Delete the scalar at the caret.
    Delete,
    /// Move caret left within pending text.
    MoveLeft,
    /// Move caret right within pending text.
    MoveRight,
    /// Start conversion / move caret to end of converted span.
    Convert,
    /// Show the next candidate.
    NextCandidate,
    /// Show the previous candidate.
    PreviousCandidate,
    /// Widen the currently converted segment to the left.
    ExpandSegment,
    /// Narrow the currently converted segment to the right.
    ShrinkSegment,
    /// Commit the selected (or pending) text to the output buffer.
    Commit,
    /// Cancel: Selecting -> Idle (keeps pending text); Idle -> clears pending.
    Cancel,
    /// Cycle input mode: Hiragana -> Katakana -> Direct -> Hiragana.
    SwitchLanguage,
}
