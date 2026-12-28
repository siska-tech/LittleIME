//! Zero-copy dictionary reader with fail-closed validation.

use crate::crc::crc32_with_init;
use crate::format::{Header, ENTRY_LEN, HEADER_LEN, POS_RECORD_LEN};
use ime_core::error::DictError;

/// Maximum hits returned by one lookup call.
pub const MAX_HITS: usize = 16;

/// A parsed index entry (offsets resolved relative to the string pool).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    /// Index into the entry array (stable identity within one dictionary).
    pub index: u32,
    /// Usage weight, higher = more common.
    pub freq: u16,
    /// Index into the POS table.
    pub pos: u16,
    /// Raw entry flags byte.
    pub flags: u8,
}

/// A validated dictionary borrowed from caller-owned bytes.
///
/// The borrow *is* the ownership discipline: a session holding candidate
/// indices from one `Dict` cannot outlive it, and swapping dictionaries
/// requires a new session (enforced by the borrow checker, not by a token).
#[derive(Debug, Clone, Copy)]
pub struct Dict<'d> {
    data: &'d [u8],
    header: Header,
    pos_count: u16,
}

/// CRC over the whole file with the 4 CRC-field bytes treated as zero.
pub(crate) fn crc_with_field_zeroed(data: &[u8]) -> u32 {
    let c1 = crc32_with_init(0xFFFF_FFFF, &data[..crate::format::OFF_CRC]);
    let c2 = crc32_with_init(c1, &[0u8; 4]);
    !crc32_with_init(c2, &data[crate::format::OFF_CRC + 4..])
}

fn in_pool(off: u32, len: u8, pool_len: u32) -> bool {
    match (off as u64).checked_add(len as u64) {
        Some(end) => end <= pool_len as u64,
        None => false,
    }
}

impl<'d> Dict<'d> {
    /// Validates `data` and returns a reader. All corruption checks are
    /// performed up-front (fail closed); accessors still bounds-check.
    pub fn open(data: &'d [u8]) -> Result<Self, DictError> {
        let header = Header::parse(data)?;
        header.validate_length(data.len())?;
        if crc_with_field_zeroed(data) != header.crc {
            return Err(DictError::CrcMismatch);
        }
        let pool_end = header.validate_sections()?;
        let n = header.entry_count as usize;
        let at = header.pos_off as usize;
        let pos_count = u16::from_le_bytes([data[at], data[at + 1]]);
        header.validate_pos_count(pos_count)?;
        for p in 0..pos_count as usize {
            let at = header.pos_off as usize + 2 + p * POS_RECORD_LEN;
            let name_off = u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
            let name_len = u16::from_le_bytes([data[at + 4], data[at + 5]]);
            let end = name_off as u64 + name_len as u64;
            if end > header.pool_len as u64 {
                return Err(DictError::BadSection);
            }
            let s = &data[header.pool_off as usize + name_off as usize..];
            if core::str::from_utf8(&s[..name_len as usize]).is_err() {
                return Err(DictError::MalformedString);
            }
        }

        // Entries: bounds, lengths, UTF-8, sortedness.
        let pool = &data[header.pool_off as usize..pool_end];
        let mut prev: Option<&[u8]> = None;
        for i in 0..n {
            let raw = match data.get(
                (header.index_off as usize + i * ENTRY_LEN)
                    ..(header.index_off as usize + i * ENTRY_LEN + ENTRY_LEN),
            ) {
                Some(r) => r,
                None => return Err(DictError::BadEntry),
            };
            let reading_off = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
            let surface_off = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
            let reading_len = raw[8];
            let surface_len = raw[9];
            let pos = u16::from_le_bytes([raw[12], raw[13]]);
            if reading_len == 0 || surface_len == 0 {
                return Err(DictError::BadEntry);
            }
            if !in_pool(reading_off, reading_len, header.pool_len)
                || !in_pool(surface_off, surface_len, header.pool_len)
            {
                return Err(DictError::BadEntry);
            }
            if pos >= pos_count {
                return Err(DictError::BadEntry);
            }
            let reading = &pool[reading_off as usize..reading_off as usize + reading_len as usize];
            let surface = &pool[surface_off as usize..surface_off as usize + surface_len as usize];
            if core::str::from_utf8(reading).is_err() || core::str::from_utf8(surface).is_err() {
                return Err(DictError::MalformedString);
            }
            if let Some(p) = prev {
                if p > reading {
                    return Err(DictError::Unsorted);
                }
            }
            prev = Some(reading);
        }

        Ok(Self {
            data,
            header,
            pos_count,
        })
    }

    /// Dictionary identity (content hash of the entry payload at build time).
    #[must_use]
    pub const fn dict_id(&self) -> u32 {
        self.header.dict_id
    }

    /// Number of lexical entries.
    #[must_use]
    pub const fn entry_count(&self) -> u32 {
        self.header.entry_count
    }

    /// Format version.
    #[must_use]
    pub const fn version(&self) -> u16 {
        self.header.version
    }

    /// Total byte size.
    #[must_use]
    pub const fn size_bytes(&self) -> usize {
        self.data.len()
    }

    /// String pool size.
    #[must_use]
    pub const fn pool_bytes(&self) -> usize {
        self.header.pool_len as usize
    }

    /// Index array size.
    #[must_use]
    pub const fn index_bytes(&self) -> usize {
        self.header.entry_count as usize * ENTRY_LEN
    }

    /// POS table size (header + records).
    #[must_use]
    pub const fn pos_bytes(&self) -> usize {
        2 + self.pos_count as usize * POS_RECORD_LEN
    }

    /// Metadata (header) size.
    #[must_use]
    pub const fn header_bytes(&self) -> usize {
        HEADER_LEN
    }

    /// Number of POS labels.
    #[must_use]
    pub const fn pos_count(&self) -> u16 {
        self.pos_count
    }

    /// POS label at table index `p`.
    #[must_use]
    pub fn pos_name(&self, p: u16) -> Option<&'d str> {
        if p >= self.pos_count {
            return None;
        }
        let at = self.header.pos_off as usize + 2 + (p as usize) * POS_RECORD_LEN;
        let d = self.data.get(at..at + 6)?;
        let name_off = u32::from_le_bytes([d[0], d[1], d[2], d[3]]) as usize;
        let name_len = u16::from_le_bytes([d[4], d[5]]) as usize;
        self.pool_slice(name_off, name_len)
            .and_then(|b| core::str::from_utf8(b).ok())
    }

    fn pool_slice(&self, off: usize, len: usize) -> Option<&'d [u8]> {
        let start = (self.header.pool_off as usize).checked_add(off)?;
        let end = start.checked_add(len)?;
        self.data.get(start..end)
    }

    /// Raw reading bytes of entry `i`.
    fn reading_bytes(&self, i: usize) -> Option<&'d [u8]> {
        if i >= self.header.entry_count as usize {
            return None;
        }
        let raw = self.data.get(
            self.header.index_off as usize + i * ENTRY_LEN
                ..self.header.index_off as usize + i * ENTRY_LEN + ENTRY_LEN,
        )?;
        let off = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize;
        let len = raw[8] as usize;
        self.pool_slice(off, len)
    }

    /// Parses entry `i`; `None` on out-of-range (never panics).
    #[must_use]
    pub fn entry(&self, i: u32) -> Option<Entry> {
        let idx = i as usize;
        if idx >= self.header.entry_count as usize {
            return None;
        }
        let base = self.header.index_off as usize + idx * ENTRY_LEN;
        let raw = self.data.get(base..base + ENTRY_LEN)?;
        Some(Entry {
            index: i,
            freq: u16::from_le_bytes([raw[10], raw[11]]),
            pos: u16::from_le_bytes([raw[12], raw[13]]),
            flags: raw[14],
        })
    }

    /// Reading of entry `i` as `&str`.
    #[must_use]
    pub fn reading(&self, i: u32) -> Option<&'d str> {
        core::str::from_utf8(self.reading_bytes(i as usize)?).ok()
    }

    /// Surface of entry `i` as `&str`.
    #[must_use]
    pub fn surface(&self, i: u32) -> Option<&'d str> {
        let base = self.header.index_off as usize + (i as usize) * ENTRY_LEN;
        let raw = self.data.get(base..base + ENTRY_LEN)?;
        let off = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]) as usize;
        let len = raw[9] as usize;
        core::str::from_utf8(self.pool_slice(off, len)?).ok()
    }

    /// First index whose reading is >= `needle` (byte lexicographic).
    fn lower_bound(&self, needle: &[u8]) -> usize {
        let mut lo = 0usize;
        let mut hi = self.header.entry_count as usize;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            // open() validated every entry, so reading_bytes is Some here.
            let r = self.reading_bytes(mid).unwrap_or(&[]);
            if r < needle {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }

    /// Collects up to `MAX_HITS` exact matches for `reading` into `out`,
    /// returning the count written. Entries keep index order (deterministic);
    /// callers rank by frequency.
    pub fn lookup_exact(&self, reading: &[u8], out: &mut [u32; MAX_HITS]) -> usize {
        let mut start = self.lower_bound(reading);
        // Skip forward past shorter readings that are prefixes: lower_bound
        // points at first >= needle, so equal readings start here directly.
        let mut n = 0usize;
        while n < MAX_HITS {
            match self.reading_bytes(start) {
                Some(r) if r == reading => {
                    out[n] = start as u32;
                    n += 1;
                    start += 1;
                }
                _ => break,
            }
        }
        n
    }

    /// Collects up to `MAX_HITS` entries whose reading starts with `prefix`.
    pub fn lookup_prefix(&self, prefix: &[u8], out: &mut [u32; MAX_HITS]) -> usize {
        let mut start = self.lower_bound(prefix);
        let mut n = 0usize;
        while n < MAX_HITS {
            match self.reading_bytes(start) {
                Some(r) if r.starts_with(prefix) => {
                    out[n] = start as u32;
                    n += 1;
                    start += 1;
                }
                _ => break,
            }
        }
        n
    }
}
