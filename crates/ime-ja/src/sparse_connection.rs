//! Experimental row defaults with independently addressable 64-cell groups.

use crate::context_model::{u16_at, u32_at, ModelError, IMPOSSIBLE, RAW_CONTEXT};

const GROUP: usize = 64;
const HEADER: usize = 24;

#[derive(Clone, Copy)]
pub(crate) struct Sparse<'a> {
    right: &'a [u8],
    left: &'a [u8],
    offsets: &'a [u8],
    data: &'a [u8],
    cols: usize,
    bits: u8,
}

impl<'a> Sparse<'a> {
    pub(crate) fn open(bytes: &'a [u8], contexts: u16) -> Result<Self, ModelError> {
        let rows = u16_at(bytes, 6).ok_or(ModelError::Length)?;
        let cols = u16_at(bytes, 8).ok_or(ModelError::Length)?;
        let bits = match u32_at(bytes, 16) {
            Some(0) => 16,
            Some(4) => 4,
            Some(8) => 8,
            _ => return Err(ModelError::Header),
        };
        if u16_at(bytes, 4) != Some(contexts)
            || !(1..=contexts).contains(&rows)
            || !(1..=contexts.min(4096)).contains(&cols)
            || u16_at(bytes, 10) != Some(0)
            || u32_at(bytes, 20) != Some(0)
        {
            return Err(ModelError::Context);
        }
        let mut tail = bytes.get(HEADER..).ok_or(ModelError::Length)?;
        let mut take = |n| {
            let (head, rest) = tail.split_at_checked(n).ok_or(ModelError::Length)?;
            tail = rest;
            Ok(head)
        };
        let map_len = usize::from(contexts) * 2;
        let right = take(map_len)?;
        let left = take(map_len)?;
        for (map, count) in [(right, rows), (left, cols)] {
            if u16_at(map, 0) != Some(0)
                || (0..map.len())
                    .step_by(2)
                    .any(|i| u16_at(map, i).is_none_or(|id| id != RAW_CONTEXT && id >= count))
            {
                return Err(ModelError::Context);
            }
        }
        let count = usize::from(rows);
        let offsets = take((count + 1) * 4)?;
        let model = Self {
            right,
            left,
            offsets,
            data: tail,
            cols: usize::from(cols),
            bits,
        };
        if u32_at(offsets, 0) != Some(0)
            || u32_at(offsets, count * 4).map(|n| n as usize) != Some(tail.len())
        {
            return Err(ModelError::Length);
        }
        for index in 0..count {
            model.validate_row(index)?;
        }
        Ok(model)
    }

    fn validate_row(&self, index: usize) -> Result<(), ModelError> {
        let (header, data) = self.row(index).ok_or(ModelError::Length)?;
        let groups = self.cols.div_ceil(GROUP);
        if u16_at(header, 2) != Some(0)
            || u16_at(header, 2 + groups * 2).map(usize::from) != Some(data.len())
        {
            return Err(ModelError::Length);
        }
        for index in 0..groups {
            let (chunks, masks, values) =
                Self::group(header, data, index).ok_or(ModelError::Length)?;
            let mut rank = 0;
            let mut cells = 0;
            for slot in 0..8 {
                if chunks & (1 << slot) != 0 {
                    let bits = masks[rank];
                    let available = (self.cols - index * GROUP).saturating_sub(slot * 8).min(8);
                    if bits == 0 || u16::from(bits) >= (1 << available) {
                        return Err(ModelError::Context);
                    }
                    rank += 1;
                    cells += bits.count_ones() as usize;
                }
            }
            if (cells * usize::from(self.bits)).div_ceil(8) != values.len() {
                return Err(ModelError::Length);
            }
            if self.bits == 4 && cells % 2 == 1 && values.last().is_some_and(|v| v & 0xf0 != 0) {
                return Err(ModelError::Context);
            }
        }
        Ok(())
    }

    fn row(&self, index: usize) -> Option<(&'a [u8], &'a [u8])> {
        let start = u32_at(self.offsets, index * 4)? as usize;
        let end = u32_at(self.offsets, (index + 1) * 4)? as usize;
        self.data
            .get(start..end)?
            .split_at_checked(4 + 2 * self.cols.div_ceil(GROUP))
    }

    fn group<'b>(header: &[u8], data: &'b [u8], index: usize) -> Option<(u8, &'b [u8], &'b [u8])> {
        let start = usize::from(u16_at(header, 2 + index * 2)?);
        let end = usize::from(u16_at(header, 4 + index * 2)?);
        let (&chunks, bytes) = data.get(start..end)?.split_first()?;
        let (masks, values) = bytes.split_at_checked(chunks.count_ones() as usize)?;
        Some((chunks, masks, values))
    }

    fn mapping(map: &[u8], context: u16) -> Option<usize> {
        let id = u16_at(map, usize::from(context) * 2)?;
        (id != RAW_CONTEXT).then_some(usize::from(id))
    }

    pub(crate) fn supports(&self, right: u16, left: u16) -> bool {
        (right == RAW_CONTEXT || Self::mapping(self.right, right).is_some())
            && (left == RAW_CONTEXT || Self::mapping(self.left, left).is_some())
    }

    fn cell(&self, row: usize, col: usize) -> Option<i16> {
        let (header, data) = self.row(row)?;
        let (chunks, masks, values) = Self::group(header, data, col / GROUP)?;
        let chunk = 1u8 << ((col % GROUP) / 8);
        let bit = 1u8 << (col % 8);
        let base = u16_at(header, 0)? as i16;
        if chunks & chunk == 0 {
            return Some(base);
        }
        let rank = (chunks & (chunk - 1)).count_ones() as usize;
        let mask = *masks.get(rank)?;
        if mask & bit == 0 {
            return Some(base);
        }
        let preceding: u32 = masks.get(..rank)?.iter().map(|b| b.count_ones()).sum();
        let index = (preceding + (mask & (bit - 1)).count_ones()) as usize;
        match self.bits {
            16 => Some(u16_at(values, index * 2)? as i16),
            8 => Self::scaled(*values.get(index)?, 255, 64),
            _ => Self::scaled((values.get(index / 2)? >> (4 * (index % 2))) & 15, 15, 1092),
        }
    }

    fn scaled(code: u8, reserved: u8, step: i16) -> Option<i16> {
        if code == reserved {
            Some(IMPOSSIBLE)
        } else {
            i16::from(code).checked_mul(step)
        }
    }

    pub(crate) fn transition(&self, right: u16, left: u16) -> Option<i16> {
        let row = Self::mapping(self.right, right)?;
        let col = Self::mapping(self.left, left)?;
        self.cell(row, col).filter(|&v| v != IMPOSSIBLE)
    }
}
