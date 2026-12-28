//! # ime-dict
//!
//! `no_std` / `no_alloc`, zero-copy reader for the **LIDC** binary
//! dictionary format (see `docs/DICTIONARY_FORMAT.md`).
//!
//! Design rules:
//! - All integers are little-endian with explicit widths; the reader works on
//!   unaligned byte slices (Flash XIP, WASM linear memory, file read).
//! - Rust memory layout is never persisted.
//! - Validation is fail-closed: any inconsistency yields `DictError`, never a
//!   panic. Per-access accessors re-check bounds even after `open()`.
//! - Use `Dict` for a borrowed slice or `StreamDict` for positioned reads
//!   through a bounded window.

#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod crc;
mod dict;
pub mod format;
pub mod read_at;
pub mod stream;

pub use crc::{crc32, crc32_with_init};
pub use dict::{Dict, Entry, MAX_HITS};
pub use ime_core::error::DictError;
