//! Experimental addressable connection blocks with no decoding workspace.

use crate::context_model::{u16_at, u32_at, ModelError, IMPOSSIBLE, RAW_CONTEXT};

const HEADER: usize = 24;
const BLOCK: usize = 16;
const ABSENT: u16 = u16::MAX;

#[derive(Clone, Copy)]
pub(crate) struct Connection<'a> {
    right: &'a [u8],
    left: &'a [u8],
    directory: &'a [u8],
    offsets: &'a [u8],
    blocks: &'a [u8],
    stride: usize,
}

impl<'a> Connection<'a> {
    pub(crate) fn open(bytes: &'a [u8], contexts: u16) -> Result<Self, ModelError> {
        let field = |offset| u16_at(bytes, offset).ok_or(ModelError::Length);
        let word = |offset| u32_at(bytes, offset).ok_or(ModelError::Length);
        let rows = field(6)?;
        let cols = field(8)?;
        if bytes.get(..4) != Some(b"CBK1")
            || field(4)? != contexts
            || rows == 0
            || cols == 0
            || rows > contexts
            || cols > contexts
            || field(10)? != 0
            || word(20)? != 0
        {
            return Err(ModelError::Context);
        }
        let unique = word(16)? as usize;
        let stride = usize::from(cols).div_ceil(BLOCK);
        let blocks = usize::from(rows) * stride;
        if unique == 0 || unique > blocks {
            return Err(ModelError::Length);
        }
        let map_len = usize::from(contexts) * 2;
        let mut tail = bytes.get(HEADER..).ok_or(ModelError::Length)?;
        let mut take = |n| {
            let (head, rest) = tail.split_at_checked(n).ok_or(ModelError::Length)?;
            tail = rest;
            Ok(head)
        };
        let right = take(map_len)?;
        let left = take(map_len)?;
        let directory = take(blocks * 4)?;
        let offsets = take((unique + 1) * 4)?;
        let model = Self {
            right,
            left,
            directory,
            offsets,
            blocks: tail,
            stride,
        };
        if u16_at(right, 0) != Some(0)
            || u16_at(left, 0) != Some(0)
            || !Self::valid_map(right, rows)
            || !Self::valid_map(left, cols)
            || u32_at(offsets, 0) != Some(0)
            || u32_at(offsets, unique * 4).map(|n| n as usize) != Some(tail.len())
        {
            return Err(ModelError::Context);
        }
        for index in 0..blocks {
            if u32_at(directory, index * 4).is_none_or(|id| id as usize >= unique) {
                return Err(ModelError::Length);
            }
        }
        for index in 0..unique {
            let block = model.block(index).ok_or(ModelError::Length)?;
            let (&width, rest) = block.split_first().ok_or(ModelError::Length)?;
            if width > 16 || rest.len() != 2 + usize::from(width) * 2 {
                return Err(ModelError::Length);
            }
            let base = u16_at(rest, 0).ok_or(ModelError::Length)? as i16;
            if (0..BLOCK).any(|slot| {
                Self::delta(&rest[2..], width, slot)
                    .is_none_or(|delta| i32::from(base) + delta > i32::from(i16::MAX))
            }) {
                return Err(ModelError::Context);
            }
        }
        Ok(model)
    }

    fn valid_map(map: &[u8], count: u16) -> bool {
        // BOS/EOS are the only contexts allowed to map to reserved position 0
        // unless a lexical context is exactly equivalent to that endpoint.
        (0..map.len())
            .step_by(2)
            .all(|i| u16_at(map, i).is_some_and(|id| id == ABSENT || id < count))
    }

    pub(crate) fn has_right(&self, id: u16) -> bool {
        Self::mapped(self.right, id).is_some()
    }

    pub(crate) fn has_left(&self, id: u16) -> bool {
        Self::mapped(self.left, id).is_some()
    }

    fn mapped(map: &[u8], id: u16) -> Option<usize> {
        let value = u16_at(map, usize::from(id) * 2)?;
        (value != ABSENT).then_some(usize::from(value))
    }

    fn block(&self, index: usize) -> Option<&'a [u8]> {
        let first = u32_at(self.offsets, index * 4)? as usize;
        let last = u32_at(self.offsets, (index + 1) * 4)? as usize;
        self.blocks.get(first..last)
    }

    fn delta(data: &[u8], width: u8, slot: usize) -> Option<i32> {
        if width == 0 {
            return Some(0);
        }
        let bit = slot * usize::from(width);
        let byte = bit / 8;
        let end = (bit + usize::from(width)).div_ceil(8);
        let mut bits = 0;
        for (i, &part) in data.get(byte..end)?.iter().enumerate() {
            bits |= u32::from(part) << (8 * i);
        }
        Some(((bits >> (bit % 8)) & ((1 << width) - 1)) as i32)
    }

    pub(crate) fn transition(&self, right: u16, left: u16) -> Option<i16> {
        let row = Self::mapped(self.right, right)?;
        let col = Self::mapped(self.left, left)?;
        let id = u32_at(self.directory, (row * self.stride + col / BLOCK) * 4)?;
        let block = self.block(id as usize)?;
        let (&width, rest) = block.split_first()?;
        let base = u16_at(rest, 0)? as i16;
        let value =
            i16::try_from(i32::from(base) + Self::delta(&rest[2..], width, col % BLOCK)?).ok()?;
        (value != IMPOSSIBLE).then_some(value)
    }

    pub(crate) fn supports(&self, right: u16, left: u16) -> bool {
        (right == RAW_CONTEXT || self.has_right(right))
            && (left == RAW_CONTEXT || self.has_left(left))
    }
}
