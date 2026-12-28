//! LIDC format constants and header layout (v1).
//!
//! All integers are **little-endian** with explicit widths. No struct is ever
//! written by transmuting Rust layout; the builder assembles bytes field by
//! field and this crate parses field by field.
//!
//! ```text
//! offset  size  field
//! 0x00    4     magic      b"LIDC"
//! 0x04    2     version    u16 (=1)
//! 0x06    2     endian     u16 = 0x4C45 ("LE" read as LE bytes 'L','E')
//! 0x08    4     flags      u32 (must be 0 in v1)
//! 0x0C    4     total_len  u32 (exact file length)
//! 0x10    4     dict_id    u32 (content identity, see docs)
//! 0x14    4     entry_count u32
//! 0x18    4     index_off  u32   entry array (entry_count * 16 bytes)
//! 0x1C    4     pool_off   u32   string pool (readings + surfaces + pos names)
//! 0x20    4     pool_len   u32
//! 0x24    4     pos_off    u32   POS table: u16 count + count * 8-byte records
//! 0x28    4     reserved   u32 (0)
//! 0x2C    4     crc32      u32   CRC-32/ISO-HDLC over the whole file with this
//!                                field's 4 bytes treated as zero
//! 0x30    = HEADER_LEN (48 bytes)
//! ```
//!
//! Entry (16 bytes) — all offsets are relative to `pool_off`:
//!
//! ```text
//! 0  u32 reading_off
//! 4  u32 surface_off
//! 8  u8  reading_len   (1..=255)
//! 9  u8  surface_len   (1..=255)
//! 10 u16 freq         (0..=65535, higher = more common)
//! 12 u16 pos          (index into POS table)
//! 14 u8  flags        (bit0 RESERVED_SURFACE, others reserved)
//! 15 u8  reserved     (0)
//! ```
//!
//! POS record (8 bytes): `name_off u32`, `name_len u16`, `reserved u16`.
//!
//! Entries are sorted by reading bytes (ascending, byte-lexicographic);
//! ties keep the builder's deterministic secondary sort (freq desc, then
//! surface bytes asc). Readings/surfaces are UTF-8 and individually stored in
//! the pool (front coding is an experiment behind `flags`).

use ime_core::error::DictError;

/// Magic bytes.
pub const MAGIC: [u8; 4] = *b"LIDC";
/// Format version supported by this reader.
pub const FORMAT_VERSION: u16 = 1;
/// Expected endianness marker.
pub const ENDIAN_MARKER: u16 = 0x4C45; // 'L','E'

/// Byte length of the fixed header.
pub const HEADER_LEN: usize = 0x30;
/// Byte length of one index entry.
pub const ENTRY_LEN: usize = 16;
/// Byte length of one POS record.
pub const POS_RECORD_LEN: usize = 8;

/// Maximum byte length of a single reading or surface (u8 fields).
pub const MAX_STRING_LEN: usize = 255;
/// Maximum number of entries (keeps u32 offsets and budgets honest).
pub const MAX_ENTRIES: u32 = 4_000_000;

// Header field offsets.
/// offset of `version`
pub const OFF_VERSION: usize = 0x04;
/// offset of `endian`
pub const OFF_ENDIAN: usize = 0x06;
/// offset of `flags`
pub const OFF_FLAGS: usize = 0x08;
/// offset of `total_len`
pub const OFF_TOTAL_LEN: usize = 0x0C;
/// offset of `dict_id`
pub const OFF_DICT_ID: usize = 0x10;
/// offset of `entry_count`
pub const OFF_ENTRY_COUNT: usize = 0x14;
/// offset of `index_off`
pub const OFF_INDEX_OFF: usize = 0x18;
/// offset of `pool_off`
pub const OFF_POOL_OFF: usize = 0x1C;
/// offset of `pool_len`
pub const OFF_POOL_LEN: usize = 0x20;
/// offset of `pos_off`
pub const OFF_POS_OFF: usize = 0x24;
/// offset of the CRC field
pub const OFF_CRC: usize = 0x2C;

fn u16le(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn u32le(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Parsed, unvalidated header view. `Dict::open` performs validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// Format version.
    pub version: u16,
    /// Feature flags (must be 0 in v1).
    pub flags: u32,
    /// Exact total file length.
    pub total_len: u32,
    /// Dictionary identity hash.
    pub dict_id: u32,
    /// Number of index entries.
    pub entry_count: u32,
    /// Start of the entry array.
    pub index_off: u32,
    /// Start of the string pool.
    pub pool_off: u32,
    /// String pool length.
    pub pool_len: u32,
    /// Start of the POS table.
    pub pos_off: u32,
    /// Stored CRC (field value; coverage excludes these 4 bytes).
    pub crc: u32,
}

impl Header {
    pub(crate) fn validate_length(&self, total: usize) -> Result<(), DictError> {
        if self.total_len as usize != total {
            return Err(DictError::BadLength);
        }
        if self.entry_count == 0 {
            return Err(DictError::Empty);
        }
        if self.entry_count > MAX_ENTRIES {
            return Err(DictError::BadEntry);
        }
        Ok(())
    }

    pub(crate) fn validate_sections(&self) -> Result<usize, DictError> {
        let index_end = u64::from(self.index_off) + u64::from(self.entry_count) * ENTRY_LEN as u64;
        let pool_end = u64::from(self.pool_off) + u64::from(self.pool_len);
        if self.index_off < HEADER_LEN as u32
            || index_end > u64::from(self.pool_off)
            || pool_end > u64::from(self.pos_off)
            || u64::from(self.pos_off) + 2 > u64::from(self.total_len)
        {
            return Err(DictError::BadSection);
        }
        Ok(pool_end as usize)
    }

    pub(crate) fn validate_pos_count(&self, count: u16) -> Result<(), DictError> {
        let end = u64::from(self.pos_off) + 2 + u64::from(count) * POS_RECORD_LEN as u64;
        if count == 0 || end > u64::from(self.total_len) {
            return Err(DictError::BadSection);
        }
        Ok(())
    }

    /// Parses the fixed header. Checks size, magic, version, endianness.
    pub fn parse(data: &[u8]) -> Result<Self, DictError> {
        if data.len() < HEADER_LEN {
            return Err(DictError::TooShort);
        }
        if data[0..4] != MAGIC {
            return Err(DictError::BadMagic);
        }
        let version = u16le(data, OFF_VERSION);
        if version != FORMAT_VERSION {
            return Err(DictError::UnsupportedVersion);
        }
        if u16le(data, OFF_ENDIAN) != ENDIAN_MARKER {
            return Err(DictError::WrongEndianness);
        }
        let flags = u32le(data, OFF_FLAGS);
        if flags != 0 {
            // Fail closed on any flag (e.g. compression) this reader lacks.
            return Err(DictError::UnsupportedFlags);
        }
        Ok(Self {
            version,
            flags,
            total_len: u32le(data, OFF_TOTAL_LEN),
            dict_id: u32le(data, OFF_DICT_ID),
            entry_count: u32le(data, OFF_ENTRY_COUNT),
            index_off: u32le(data, OFF_INDEX_OFF),
            pool_off: u32le(data, OFF_POOL_OFF),
            pool_len: u32le(data, OFF_POOL_LEN),
            pos_off: u32le(data, OFF_POS_OFF),
            crc: u32le(data, OFF_CRC),
        })
    }
}

/// Writes a header into `out[..HEADER_LEN]` (caller-provided, zero-padded
/// reserved fields). Used by the builder and by corruption tests.
pub fn build_header_bytes(out: &mut [u8; HEADER_LEN], h: &Header) {
    out.fill(0);
    out[0..4].copy_from_slice(&MAGIC);
    out[OFF_VERSION..OFF_VERSION + 2].copy_from_slice(&h.version.to_le_bytes());
    out[OFF_ENDIAN..OFF_ENDIAN + 2].copy_from_slice(&ENDIAN_MARKER.to_le_bytes());
    out[OFF_FLAGS..OFF_FLAGS + 4].copy_from_slice(&h.flags.to_le_bytes());
    out[OFF_TOTAL_LEN..OFF_TOTAL_LEN + 4].copy_from_slice(&h.total_len.to_le_bytes());
    out[OFF_DICT_ID..OFF_DICT_ID + 4].copy_from_slice(&h.dict_id.to_le_bytes());
    out[OFF_ENTRY_COUNT..OFF_ENTRY_COUNT + 4].copy_from_slice(&h.entry_count.to_le_bytes());
    out[OFF_INDEX_OFF..OFF_INDEX_OFF + 4].copy_from_slice(&h.index_off.to_le_bytes());
    out[OFF_POOL_OFF..OFF_POOL_OFF + 4].copy_from_slice(&h.pool_off.to_le_bytes());
    out[OFF_POOL_LEN..OFF_POOL_LEN + 4].copy_from_slice(&h.pool_len.to_le_bytes());
    out[OFF_POS_OFF..OFF_POS_OFF + 4].copy_from_slice(&h.pos_off.to_le_bytes());
    out[OFF_CRC..OFF_CRC + 4].copy_from_slice(&h.crc.to_le_bytes());
}

/// Serializes one 16-byte entry.
#[allow(clippy::too_many_arguments)] // byte-layout serializer: params mirror the wire fields
pub fn build_entry_bytes(
    out: &mut [u8; ENTRY_LEN],
    reading_off: u32,
    surface_off: u32,
    reading_len: u8,
    surface_len: u8,
    freq: u16,
    pos: u16,
    flags: u8,
) {
    out.fill(0);
    out[0..4].copy_from_slice(&reading_off.to_le_bytes());
    out[4..8].copy_from_slice(&surface_off.to_le_bytes());
    out[8] = reading_len;
    out[9] = surface_len;
    out[10..12].copy_from_slice(&freq.to_le_bytes());
    out[12..14].copy_from_slice(&pos.to_le_bytes());
    out[14] = flags;
}
