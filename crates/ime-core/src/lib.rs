//! # ime-core
//!
//! Language-neutral IME core. `no_std`, `no_alloc`: every buffer is
//! caller-visible and fixed-capacity. No global allocator, no panics on
//! external input, no `unsafe`.
//!
//! The crate provides:
//! - [`error`]: unified error type (all failures are ordinary values).
//! - [`buffer`]: fixed-capacity UTF-8 buffer with caret support.
//! - [`action`]: OS-neutral semantic input actions.
//!
//! Language engines (e.g. `ime-ja`) implement sessions on top of these types.
//! Host-side tools (builder, CLI, tests, WASM adapter) may use std/alloc but
//! the dependency direction is strictly host -> core, never core -> host.

#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod action;
pub mod buffer;
pub mod error;

pub use action::InputAction;
pub use buffer::Utf8Buf;
pub use error::Error;

/// Input modes shared by all language engines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputMode {
    /// Japanese, hiragana output from romaji/kana input.
    Hiragana,
    /// Japanese, katakana output from romaji/kana input.
    Katakana,
    /// Direct ASCII/latin input (English mode). No KKC.
    Direct,
}

impl InputMode {
    /// Cycle order used by `InputAction::SwitchLanguage`:
    /// Hiragana -> Katakana -> Direct -> Hiragana.
    #[must_use]
    pub fn next(self) -> Self {
        match self {
            InputMode::Hiragana => InputMode::Katakana,
            InputMode::Katakana => InputMode::Direct,
            InputMode::Direct => InputMode::Hiragana,
        }
    }
}

/// Lifecycle state of a conversion session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    /// Nothing under conversion; pending text (if any) is raw kana/direct text.
    Idle,
    /// A candidate list is being shown.
    Selecting,
}

/// Dictionary-independent conversion statistics, cheap to collect.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SessionStats {
    /// Number of accepted semantic actions.
    pub actions: u32,
    /// Number of successful conversions started.
    pub conversions: u32,
    /// Number of commits.
    pub commits: u32,
    /// Number of cancels.
    pub cancels: u32,
    /// Number of actions rejected due to capacity limits.
    pub capacity_errors: u32,
}
