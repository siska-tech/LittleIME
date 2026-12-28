//! # ime-ja
//!
//! Japanese engine on top of `ime-core`:
//! - [`romaji`]: static-table romaji -> kana transducer (no regex, no
//!   Unicode-table dependencies). Behavior specified in `docs/ROMAJI_SPEC.md`.
//! - [`kana`]: hiragana/katakana conversion.
//! - [`session`]: fixed-capacity conversion session
//!   (romaji -> kana -> dictionary lookup -> candidates -> commit/cancel).
//!
//! `no_std`, `no_alloc`, no `unsafe`, no recursion, no panics on external
//! input: every capacity failure is an `Err` and every buffer is fixed.

#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

#[cfg(test)]
extern crate std;

#[cfg(feature = "contextual")]
mod compact_connection;
#[cfg(feature = "compact-lexicon")]
pub mod compact_lexicon;
#[cfg(feature = "contextual")]
pub mod context;
#[cfg(feature = "contextual")]
pub mod context_model;
#[cfg(feature = "compact-lexicon")]
pub mod demand;
#[cfg(feature = "embedded-dictionary")]
mod embedded_dictionary;
#[cfg(feature = "compact-lexicon")]
pub mod hybrid;
pub mod kana;
#[cfg(feature = "compact-lexicon")]
pub mod numeric;
pub mod romaji;
#[cfg(feature = "contextual")]
pub mod segments;
pub mod session;
#[cfg(feature = "contextual")]
mod sparse_connection;
