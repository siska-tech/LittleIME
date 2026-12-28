//! Unified error type. Every failure mode (including capacity exhaustion and
//! corrupt dictionaries) is an ordinary value, never a panic.

/// Dictionary-level failures. Mirrors `ime_dict::DictError` so that
/// `ime-core` stays free of dictionary dependencies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DictError {
    /// Input slice shorter than the minimum header size.
    TooShort,
    /// Magic bytes do not match.
    BadMagic,
    /// Format version not supported by this reader.
    UnsupportedVersion,
    /// Feature flags contain bits this reader cannot honor.
    UnsupportedFlags,
    /// Endianness marker mismatch.
    WrongEndianness,
    /// Declared total length does not match the provided bytes.
    BadLength,
    /// A section lies outside the data or sections overlap.
    BadSection,
    /// CRC-32 mismatch (accidental corruption; not an authenticity check).
    CrcMismatch,
    /// Entry count/offsets inconsistent or an entry index is out of range.
    BadEntry,
    /// A reading or surface is not valid UTF-8 or out of bounds.
    MalformedString,
    /// Readings are not sorted; binary search is impossible.
    Unsorted,
    /// The dictionary contains zero entries.
    Empty,
    /// An underlying read/I/O failure (adapted by readers on top of storage).
    Io,
}

/// Unified engine error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Pending (uncommitted) text exceeded its fixed capacity.
    InputOverflow,
    /// Committed output exceeded its fixed capacity; nothing was lost, the
    /// caller must drain the output buffer first.
    OutputOverflow,
    /// Candidate list capacity exhausted (internal).
    CandidateOverflow,
    /// Internal fixed buffer exhausted (cannot happen by construction;
    /// fails closed instead of panicking if it ever did).
    BufferFullInternal,
    /// The action is not valid in the current state (e.g. NextCandidate while
    /// Idle).
    InvalidState,
    /// No pending input to convert or commit.
    NoPendingInput,
    /// Conversion produced no usable candidate (should not normally occur:
    /// raw-kana fallback guarantees at least one).
    NoCandidates,
    /// The action is known but not implemented at the current phase.
    Unsupported,
    /// A dictionary error occurred.
    Dict(DictError),
}

impl From<DictError> for Error {
    fn from(e: DictError) -> Self {
        Error::Dict(e)
    }
}
