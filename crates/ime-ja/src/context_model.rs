//! Validates the experimental contextual model within the shared core.

use core::str;

use crate::compact_connection::Connection;
#[cfg(feature = "embedded-dictionary")]
use crate::embedded_dictionary::Embedded;
use crate::sparse_connection::Sparse;

/// Experimental full-fidelity runtime data. Its little-endian encoding is a
/// correctness control independent of the supported LIDC reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelError {
    /// Magic or version mismatch.
    Header,
    /// Inconsistent length or overflowing offset.
    Length,
    /// Invalid string pool span or UTF-8.
    String,
    /// Entries do not follow the canonical sort order.
    Order,
    /// Incompatible context IDs or dimensions.
    Context,
    /// CRC integrity mismatch.
    Integrity,
}

const RECORD: usize = 24;
const SHORT_RECORD: usize = 17;
const HEADER: usize = 20;
const MAX_LEXICON_BYTES: usize = 64 * 1024 * 1024;
const MAX_CONNECTION_BYTES: usize = 32 * 1024 * 1024;
/// Synthetic passthrough context, outside the lexical namespace.
pub const RAW_CONTEXT: u16 = u16::MAX;
/// Unavailable transition in the experimental signed matrix.
pub const IMPOSSIBLE: i16 = i16::MAX;
/// Endpoints are reserved context zero in both the model and the fixture.
pub const BOUNDARY: u16 = 0;

pub(crate) fn u16_at(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(offset..)?.get(..2)?.try_into().ok()?,
    ))
}

pub(crate) fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..)?.get(..4)?.try_into().ok()?,
    ))
}

/// Validated lexical token. The stable ID is scoped to its source namespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token<'a> {
    /// Original dictionary reading.
    pub reading: &'a str,
    /// Original dictionary surface.
    pub surface: &'a str,
    /// Signed lexical cost.
    pub cost: i16,
    /// Left transition ID.
    pub left: u16,
    /// Right transition ID.
    pub right: u16,
    /// Experimental segment flags.
    pub flags: u16,
    /// Row identity within the pinned source namespace.
    pub stable_id: u32,
}

/// Validated lexicon and connection model, referenced without allocation.
#[derive(Clone, Copy)]
pub struct Model<'a> {
    records: &'a [u8],
    pool: &'a [u8],
    costs: Costs<'a>,
    contexts: u16,
    max_reading: u16,
    compact_lexicon: bool,
}

#[derive(Clone, Copy)]
enum Costs<'a> {
    Dense(&'a [u8]),
    Compact(Connection<'a>),
    Sparse(Sparse<'a>),
    #[cfg(feature = "embedded-dictionary")]
    Embedded(Embedded<'a>),
}

impl<'a> Model<'a> {
    /// Validate the complete experimental lexicon and matrix.
    pub fn open(lex: &'a [u8], matrix: &'a [u8]) -> Result<Self, ModelError> {
        if lex.len() > MAX_LEXICON_BYTES || matrix.len() > MAX_CONNECTION_BYTES {
            return Err(ModelError::Length);
        }
        let (lex, _) = checked_payload(lex)?;
        let (matrix, binding) = checked_payload(matrix)?;
        let compact_lexicon = match lex.get(..4) {
            Some(b"LEX1") => false,
            Some(b"LXP1") => true,
            _ => return Err(ModelError::Header),
        };
        let contexts = u16_at(lex, 12).ok_or(ModelError::Header)?;
        if !(2..RAW_CONTEXT).contains(&contexts)
            || u16_at(lex, 14) != Some(0)
            || u32_at(lex, 16) != Some(binding)
        {
            return Err(ModelError::Context);
        }
        let costs = match matrix.get(..4) {
            Some(b"CON1") => Self::dense_costs(matrix, contexts)?,
            Some(b"CBK1") => Costs::Compact(Connection::open(matrix, contexts)?),
            Some(b"CSM1") => Costs::Sparse(Sparse::open(matrix, contexts)?),
            _ => return Err(ModelError::Header),
        };
        if compact_lexicon && contexts > 4096 {
            return Err(ModelError::Context);
        }
        Self::open_lexicon(lex, costs, contexts, compact_lexicon)
    }

    /// Opens an experimental single-image EDX1 model directly in immutable storage.
    #[cfg(feature = "embedded-dictionary")]
    pub fn open_embedded(image: &'a [u8]) -> Result<Self, ModelError> {
        if image.len() > MAX_LEXICON_BYTES {
            return Err(ModelError::Length);
        }
        let view = Embedded::open(image)?;
        let mut maximum = 0;
        for i in 0..view.len() {
            let reading = view.reading(i).ok_or(ModelError::String)?;
            maximum = maximum.max(reading.len());
        }
        Ok(Self {
            records: &[],
            pool: &[],
            costs: Costs::Embedded(view),
            contexts: view.contexts,
            max_reading: maximum as u16,
            compact_lexicon: false,
        })
    }

    fn dense_costs(matrix: &'a [u8], contexts: u16) -> Result<Costs<'a>, ModelError> {
        if u16_at(matrix, 4) != Some(contexts) || u16_at(matrix, 6) != Some(0) {
            return Err(ModelError::Context);
        }
        let width = usize::from(contexts);
        let matrix_size = width
            .checked_mul(width)
            .and_then(|n| n.checked_mul(2))
            .and_then(|n| n.checked_add(8))
            .ok_or(ModelError::Length)?;
        if matrix.len() != matrix_size {
            return Err(ModelError::Length);
        }
        Ok(Costs::Dense(&matrix[8..]))
    }

    fn open_lexicon(
        lex: &'a [u8],
        costs: Costs<'a>,
        contexts: u16,
        compact_lexicon: bool,
    ) -> Result<Self, ModelError> {
        let entries = u32_at(lex, 4).ok_or(ModelError::Header)? as usize;
        let pool_len = u32_at(lex, 8).ok_or(ModelError::Header)? as usize;
        let pool_offset = entries
            .checked_mul(if compact_lexicon {
                SHORT_RECORD
            } else {
                RECORD
            })
            .and_then(|n| n.checked_add(HEADER))
            .ok_or(ModelError::Length)?;
        if pool_offset.checked_add(pool_len) != Some(lex.len()) {
            return Err(ModelError::Length);
        }
        let mut model = Self {
            records: &lex[HEADER..pool_offset],
            pool: &lex[pool_offset..],
            costs,
            contexts,
            max_reading: 0,
            compact_lexicon,
        };
        let mut previous = None;
        for id in 0..entries {
            let token = model.token(id as u32).ok_or(ModelError::String)?;
            if token.reading.is_empty()
                || token.surface.is_empty()
                || token.reading.len() > 256
                || token.surface.len() > 1024
            {
                return Err(ModelError::String);
            }
            if !(1..contexts).contains(&token.left) || !(1..contexts).contains(&token.right) {
                return Err(ModelError::Context);
            }
            let supported = match costs {
                Costs::Dense(_) => true,
                Costs::Compact(connection) => connection.supports(token.right, token.left),
                Costs::Sparse(connection) => connection.supports(token.right, token.left),
                #[cfg(feature = "embedded-dictionary")]
                Costs::Embedded(_) => return Err(ModelError::Header),
            };
            if !supported {
                return Err(ModelError::Context);
            }
            let key = (token.reading, token.stable_id);
            if previous.is_some_and(|p| p >= key) {
                return Err(ModelError::Order);
            }
            previous = Some(key);
            model.max_reading = model.max_reading.max(token.reading.len() as u16);
        }
        Ok(model)
    }

    /// Number of lexical analyses in the model.
    pub fn len(&self) -> usize {
        #[cfg(feature = "embedded-dictionary")]
        if let Costs::Embedded(view) = self.costs {
            return view.len();
        }
        self.records.len() / self.record_size()
    }

    /// Whether the lexicon contains no entries.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Longest dictionary reading in bytes.
    pub fn max_reading(&self) -> usize {
        usize::from(self.max_reading)
    }

    fn record_size(&self) -> usize {
        if self.compact_lexicon {
            SHORT_RECORD
        } else {
            RECORD
        }
    }

    fn record(&self, id: u32) -> Option<&'a [u8]> {
        let size = self.record_size();
        self.records
            .get((id as usize).checked_mul(size)?..)?
            .get(..size)
    }

    fn string(&self, offset: u32, len: u16) -> Option<&'a str> {
        str::from_utf8(self.pool.get(offset as usize..)?.get(..usize::from(len))?).ok()
    }

    fn short_string(&self, row: &[u8], field: usize) -> Option<&'a str> {
        let value = u32_at(row, field)?;
        let offset = value & 0x00ff_ffff;
        let length = (value >> 24) as u16;
        if length == 255 {
            let length = u16_at(self.pool, offset as usize)?;
            if length < 255 {
                return None;
            }
            self.string(offset + 2, length)
        } else {
            self.string(offset, length)
        }
    }

    fn reading(&self, row: &[u8]) -> Option<&'a str> {
        if self.compact_lexicon {
            self.short_string(row, 0)
        } else {
            self.string(u32_at(row, 0)?, u16_at(row, 8)?)
        }
    }

    /// Read an analysis by its profile-local index.
    pub fn token(&self, id: u32) -> Option<Token<'a>> {
        #[cfg(feature = "embedded-dictionary")]
        if let Costs::Embedded(view) = self.costs {
            return view.token(id as usize);
        }
        let row = self.record(id)?;
        if self.compact_lexicon {
            let contexts = u32_at(row, 10)?;
            let packed_id = u32_at(row, 13)? >> 8;
            return Some(Token {
                reading: self.reading(row)?,
                surface: self.short_string(row, 4)?,
                cost: u16_at(row, 8)? as i16,
                left: (contexts & 0xfff) as u16,
                right: ((contexts >> 12) & 0xfff) as u16,
                flags: (contexts >> 24) as u16,
                stable_id: ((packed_id & 0xf0_0000) << 4) | (packed_id & 0x0f_ffff),
            });
        }
        Some(Token {
            reading: self.reading(row)?,
            surface: self.string(u32_at(row, 4)?, u16_at(row, 10)?)?,
            cost: u16_at(row, 12)? as i16,
            left: u16_at(row, 14)?,
            right: u16_at(row, 16)?,
            flags: u16_at(row, 18)?,
            stable_id: u32_at(row, 20)?,
        })
    }

    /// Enumerate every analysis of an exact key, in canonical source order.
    /// Runtime search applies its own work budget before inspecting tokens.
    pub fn exact<'b>(&'b self, key: &'b str) -> impl Iterator<Item = Token<'a>> + 'b {
        (self.lower_bound(key)..self.len())
            .map_while(move |i| self.token(i as u32).filter(|t| t.reading == key))
    }

    /// Binary lower-bound search. Fewer than 33 comparisons for u32 rows.
    pub(crate) fn lower_bound(&self, reading: &str) -> usize {
        let mut lo = 0;
        let mut hi = self.len();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let key = self.reading_at(mid);
            if key.is_some_and(|key| key < reading) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }

    pub(crate) fn reading_at(&self, index: usize) -> Option<&'a str> {
        #[cfg(feature = "embedded-dictionary")]
        if let Costs::Embedded(view) = self.costs {
            return view.reading(index);
        }
        self.record(index as u32).and_then(|row| self.reading(row))
    }

    /// Connection cost from predecessor right ID to successor left ID.
    pub fn transition(&self, right: u16, left: u16) -> Option<i16> {
        #[cfg(feature = "embedded-dictionary")]
        if let Costs::Embedded(view) = self.costs {
            return view.transition(right, left);
        }
        if let Costs::Sparse(connection) = self.costs {
            if right == RAW_CONTEXT || left == RAW_CONTEXT {
                return connection.supports(right, left).then_some(0);
            }
            return connection.transition(right, left);
        }
        if let Costs::Compact(connection) = self.costs {
            if right == RAW_CONTEXT || left == RAW_CONTEXT {
                return connection.supports(right, left).then_some(0);
            }
            return connection.transition(right, left);
        }
        if right == RAW_CONTEXT || left == RAW_CONTEXT {
            return Some(0);
        }
        if right >= self.contexts || left >= self.contexts {
            return None;
        }
        let position = usize::from(right) * usize::from(self.contexts) + usize::from(left);
        let Costs::Dense(costs) = self.costs else {
            return None;
        };
        let value = u16_at(costs, position.checked_mul(2)?)? as i16;
        (value != IMPOSSIBLE).then_some(value)
    }
}

fn checked_payload(bytes: &[u8]) -> Result<(&[u8], u32), ModelError> {
    let end = bytes.len().checked_sub(4).ok_or(ModelError::Length)?;
    let crc = u32_at(bytes, end).ok_or(ModelError::Length)?;
    let payload = &bytes[..end];
    if ime_dict::crc32(payload) != crc {
        return Err(ModelError::Integrity);
    }
    Ok((payload, crc))
}
