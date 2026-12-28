//! Fixed-capacity, always-valid UTF-8 text buffer.
//!
//! Invariant: `as_str()` is always valid UTF-8. Every mutation checks
//! capacity *before* modifying, so a failed operation leaves the buffer
//! byte-identical (no partial writes, no lost text).

use crate::Error;

/// A byte buffer of at most `N` bytes, holding only valid UTF-8.
#[derive(Clone)]
pub struct Utf8Buf<const N: usize> {
    data: [u8; N],
    len: usize,
}

impl<const N: usize> Default for Utf8Buf<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Utf8Buf<N> {
    /// Creates an empty buffer.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            data: [0; N],
            len: 0,
        }
    }

    /// Removes all bytes.
    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// Current content as `&str`. Never fails by invariant.
    #[must_use]
    pub fn as_str(&self) -> &str {
        // SAFETY-free: every write path validates UTF-8, so this is the one
        // place we need a checked view; core::str::from_utf8 is total here.
        core::str::from_utf8(&self.data[..self.len]).unwrap_or("")
    }

    /// Number of bytes currently stored.
    #[must_use]
    pub const fn len_bytes(&self) -> usize {
        self.len
    }

    /// Number of Unicode scalars currently stored (O(n)).
    #[must_use]
    pub fn scalar_count(&self) -> usize {
        self.as_str().chars().count()
    }

    /// Whether the buffer is empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Total capacity in bytes.
    #[must_use]
    pub const fn capacity_bytes(&self) -> usize {
        N
    }

    fn fits(&self, add: usize) -> bool {
        self.len.saturating_add(add) <= N
    }

    /// Appends one scalar. On overflow returns `Err` and changes nothing.
    pub fn push_char(&mut self, c: char) -> Result<(), Error> {
        self.push_str(c.encode_utf8(&mut [0u8; 4]))
    }

    /// Appends a string slice. On overflow returns `Err` and changes nothing.
    pub fn push_str(&mut self, s: &str) -> Result<(), Error> {
        if !self.fits(s.len()) {
            return Err(Error::InputOverflow);
        }
        self.data[self.len..self.len + s.len()].copy_from_slice(s.as_bytes());
        self.len += s.len();
        Ok(())
    }

    /// Inserts `s` at byte index `at`. Validates the boundary and capacity;
    /// on any error nothing changes.
    pub fn insert_at(&mut self, at: usize, s: &str) -> Result<(), Error> {
        if at > self.len || !self.as_str().is_char_boundary(at) {
            return Err(Error::InvalidState);
        }
        if !self.fits(s.len()) {
            return Err(Error::InputOverflow);
        }
        self.data.copy_within(at..self.len, at + s.len());
        self.data[at..at + s.len()].copy_from_slice(s.as_bytes());
        self.len += s.len();
        Ok(())
    }

    /// Removes the scalar immediately before byte index `at` (backspace).
    /// Returns the removed character, or `None` when `at == 0`.
    pub fn remove_before(&mut self, at: usize) -> Option<char> {
        if at == 0 || at > self.len {
            return None;
        }
        let s = self.as_str();
        let prefix = &s[..at];
        let c = prefix.chars().next_back()?;
        let start = at - c.len_utf8();
        self.data.copy_within(at..self.len, start);
        self.len -= c.len_utf8();
        Some(c)
    }

    /// Removes the scalar at byte index `at` (delete-forward).
    /// Returns the removed character, or `None` at end of buffer.
    pub fn remove_at(&mut self, at: usize) -> Option<char> {
        if at >= self.len {
            return None;
        }
        let s = self.as_str();
        if !s.is_char_boundary(at) {
            return None;
        }
        let c = s[at..].chars().next()?;
        let end = at + c.len_utf8();
        self.data.copy_within(end..self.len, at);
        self.len -= c.len_utf8();
        Some(c)
    }

    /// Byte length of the last scalar, or 0 when empty.
    #[must_use]
    pub fn last_char_len(&self) -> usize {
        self.as_str().chars().next_back().map_or(0, char::len_utf8)
    }

    /// Removes the first `n` bytes. `n` must be 0, `len`, or a char
    /// boundary; otherwise returns `Err` unchanged.
    pub fn remove_prefix(&mut self, n: usize) -> Result<(), Error> {
        if n == 0 {
            return Ok(());
        }
        if n > self.len || !self.as_str().is_char_boundary(n) {
            return Err(Error::InvalidState);
        }
        self.data.copy_within(n..self.len, 0);
        self.len -= n;
        Ok(())
    }

    /// Attempts to build a buffer from a string; fails on capacity only.
    pub fn try_from_str(s: &str) -> Result<Self, Error> {
        let mut b = Self::new();
        b.push_str(s)?;
        Ok(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_and_overflow_atomic() {
        let mut b: Utf8Buf<6> = Utf8Buf::new();
        b.push_str("かか").unwrap(); // 6 bytes
        assert!(b.push_char('き').is_err());
        assert_eq!(b.as_str(), "かか"); // unchanged
    }

    #[test]
    fn insert_at_boundary_checks() {
        let mut b: Utf8Buf<16> = Utf8Buf::try_from_str("かき").unwrap();
        assert!(b.insert_at(1, "x").is_err()); // mid-scalar
        b.insert_at(3, "く").unwrap(); // before き
        assert_eq!(b.as_str(), "かくき");
        b.insert_at(b.len_bytes(), "け").unwrap(); // append at end
        assert_eq!(b.as_str(), "かくきけ");
    }

    #[test]
    fn backspace_and_delete() {
        let mut b: Utf8Buf<16> = Utf8Buf::try_from_str("かきく").unwrap();
        assert_eq!(b.remove_before(6), Some('き'));
        assert_eq!(b.as_str(), "かく");
        assert_eq!(b.remove_at(0), Some('か'));
        assert_eq!(b.as_str(), "く");
        assert_eq!(b.remove_before(0), None);
        assert_eq!(b.remove_at(3), None);
    }
}
