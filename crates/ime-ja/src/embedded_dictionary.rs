use crate::context_model::{u16_at, u32_at, ModelError, Token, RAW_CONTEXT};

const HEADER: usize = 24;
const ROW: usize = 7;
const STEP: i16 = 128;

/// Validated views of an experimental EDX1 asset. Every borrowed field
/// points into the original immutable image.
#[derive(Clone, Copy)]
pub(crate) struct Embedded<'a> {
    pub(crate) payload: &'a [u8],
    pub(crate) pool: &'a [u8],
    pub(crate) matrix: &'a [u8],
    pub(crate) contexts: u16,
}

impl<'a> Embedded<'a> {
    pub(crate) fn open(bytes: &'a [u8]) -> Result<Self, ModelError> {
        let end = bytes.len().checked_sub(4).ok_or(ModelError::Length)?;
        let crc = u32_at(bytes, end).ok_or(ModelError::Length)?;
        let payload = &bytes[..end];
        if payload.len() < HEADER || payload.get(..4) != Some(b"EDX1") {
            return Err(ModelError::Header);
        }
        if ime_dict::crc32(payload) != crc {
            return Err(ModelError::Integrity);
        }
        let rows = u16_at(payload, 4).unwrap() as usize;
        let keys = u16_at(payload, 6).unwrap() as usize;
        let surfaces = u16_at(payload, 8).unwrap() as usize;
        let contexts = u16::from(payload[10]);
        let mode = payload[11];
        let base = i32::from(u16_at(payload, 12).unwrap() as i16);
        let step = i32::from(u16_at(payload, 14).unwrap());
        if rows == 0
            || keys == 0
            || surfaces == 0
            || !(2..=64).contains(&contexts)
            || mode > 1
            || step == 0
            || base + step * 255 >= i32::from(i16::MAX)
            || u32_at(payload, 20) != Some(0)
        {
            return Err(ModelError::Header);
        }
        let pool_start = HEADER + 4 * (keys + surfaces) + rows * ROW;
        let pool_len = u32_at(payload, 16).unwrap() as usize;
        let pool_end = pool_start.checked_add(pool_len).ok_or(ModelError::Length)?;
        let pool = payload
            .get(pool_start..pool_end)
            .ok_or(ModelError::Length)?;
        let matrix = payload.get(pool_end..).ok_or(ModelError::Length)?;
        let width = usize::from(contexts);
        if mode == 0 {
            if matrix.len() != width * width {
                return Err(ModelError::Length);
            }
        } else {
            let residual = matrix.get(width * 2..).ok_or(ModelError::Length)?;
            if residual.len() % 3 != 0 {
                return Err(ModelError::Length);
            }
            let mut previous = None;
            for row in residual.chunks_exact(3) {
                let cell = u16_at(row, 0).unwrap() as usize;
                if cell >= width * width || previous.is_some_and(|prior| prior >= cell) {
                    return Err(ModelError::Context);
                }
                previous = Some(cell);
            }
            if matrix[..2 * width].contains(&128) {
                return Err(ModelError::Context);
            }
        }
        let view = Self {
            payload,
            pool,
            matrix,
            contexts,
        };
        let mut previous = None;
        for i in 0..keys {
            let reading = view.string(i).ok_or(ModelError::String)?;
            if previous.is_some_and(|prior| prior >= reading) {
                return Err(ModelError::Order);
            }
            previous = Some(reading);
        }
        for i in keys..keys + surfaces {
            view.string(i).ok_or(ModelError::String)?;
        }
        let mut previous = 0;
        for i in 0..rows {
            let row = view.record(i).ok_or(ModelError::Length)?;
            let key = u16_at(row, 0).unwrap() as usize;
            let surface = u16_at(row, 2).unwrap() as usize;
            if key >= keys
                || surface >= surfaces
                || key < previous
                || row[5] & 63 == 0
                || u16::from(row[5] & 63) >= contexts
                || ((row[5] >> 6) | (row[6] & 15) << 2) == 0
                || u16::from((row[5] >> 6) | (row[6] & 15) << 2) >= contexts
            {
                return Err(ModelError::Context);
            }
            previous = key;
        }
        Ok(view)
    }

    pub(crate) fn len(self) -> usize {
        u16_at(self.payload, 4).unwrap() as usize
    }

    fn keys(self) -> usize {
        u16_at(self.payload, 6).unwrap() as usize
    }

    fn string(self, i: usize) -> Option<&'a str> {
        let field = u32_at(self.payload, HEADER + i * 4)?;
        let offset = (field & 0x00ff_ffff) as usize;
        let len = (field >> 24) as usize;
        if len == 0 {
            return None;
        }
        core::str::from_utf8(self.pool.get(offset..offset + len)?).ok()
    }

    fn record(self, i: usize) -> Option<&'a [u8]> {
        if i >= self.len() {
            return None;
        }
        let tables = self.keys() + u16_at(self.payload, 8)? as usize;
        let at = HEADER + tables * 4 + i * ROW;
        self.payload.get(at..at + ROW)
    }

    pub(crate) fn reading(self, i: usize) -> Option<&'a str> {
        self.string(u16_at(self.record(i)?, 0)? as usize)
    }

    pub(crate) fn token(self, i: usize) -> Option<Token<'a>> {
        let row = self.record(i)?;
        let base = i32::from(u16_at(self.payload, 12)? as i16);
        let step = i32::from(u16_at(self.payload, 14)?);
        Some(Token {
            reading: self.string(u16_at(row, 0)? as usize)?,
            surface: self.string(self.keys() + u16_at(row, 2)? as usize)?,
            cost: (base + step * i32::from(row[4])) as i16,
            left: u16::from(row[5] & 63),
            right: u16::from((row[5] >> 6) | (row[6] & 15) << 2),
            flags: u16::from(row[6] >> 4),
            stable_id: i as u32,
        })
    }

    pub(crate) fn transition(self, right: u16, left: u16) -> Option<i16> {
        if right == RAW_CONTEXT || left == RAW_CONTEXT {
            return Some(0);
        }
        if right >= self.contexts || left >= self.contexts {
            return None;
        }
        let width = usize::from(self.contexts);
        let cell = usize::from(right) * width + usize::from(left);
        let value = if self.payload[11] == 0 {
            self.matrix[cell] as i8
        } else {
            let exceptions = &self.matrix[2 * width..];
            let mut lo = 0;
            let mut hi = exceptions.len() / 3;
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                let key = u16_at(exceptions, mid * 3)? as usize;
                match key.cmp(&cell) {
                    core::cmp::Ordering::Less => lo = mid + 1,
                    core::cmp::Ordering::Greater => hi = mid,
                    core::cmp::Ordering::Equal => {
                        let v = exceptions[mid * 3 + 2] as i8;
                        return (v != i8::MIN).then_some(i16::from(v) * STEP);
                    }
                }
            }
            let a = i16::from(self.matrix[usize::from(right)] as i8);
            let b = i16::from(self.matrix[width + usize::from(left)] as i8);
            (a + b).clamp(-127, 127) as i8
        };
        (value != i8::MIN).then_some(i16::from(value) * STEP)
    }
}
