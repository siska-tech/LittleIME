//! Checked XIP reader for the experimental CLX1 lexicon.

use crate::context_model::{u16_at, u32_at, ModelError, RAW_CONTEXT};
use core::ops::Range;

const TEXT: usize = 192;
const RESTART: usize = 16;
pub(crate) mod access;
#[cfg(feature = "compact-stream")]
pub mod stream;
const ENDINGS: [&str; 18] = [
    "く", "き", "いて", "いた", "か", "け", "こう", "ぐ", "ぎ", "いで", "いだ", "が", "げ", "ごう",
    "る", "れ", "た", "て",
];
const EXTENDED_ENDINGS: [&str; 61] = [
    "かない",
    "きます",
    "けば",
    "こう",
    "がない",
    "ぎます",
    "げば",
    "ごう",
    "さない",
    "します",
    "して",
    "した",
    "せば",
    "そう",
    "たない",
    "ちます",
    "って",
    "った",
    "てば",
    "とう",
    "なない",
    "にます",
    "んで",
    "んだ",
    "ねば",
    "のう",
    "ばない",
    "びます",
    "べば",
    "ぼう",
    "まない",
    "みます",
    "めば",
    "もう",
    "らない",
    "ります",
    "れば",
    "ろう",
    "わない",
    "います",
    "えば",
    "おう",
    "ない",
    "ます",
    "よう",
    "られる",
    "かった",
    "くない",
    "くて",
    "ければ",
    "く",
    "さ",
    "しない",
    "すれば",
    "しろ",
    "せよ",
    "た",
    "ない",
    "ます",
    "れば",
    "て",
];

/// Fixed text scratch for two compressed strings.
pub struct Scratch {
    key: [u8; TEXT],
    text: [u8; TEXT],
}

impl Scratch {
    /// Empty scratch, shared by validation, lookup and rendering.
    pub const fn new() -> Self {
        Self {
            key: [0; TEXT],
            text: [0; TEXT],
        }
    }
}

impl Default for Scratch {
    fn default() -> Self {
        Self::new()
    }
}

/// Decoded analysis fields. Text stays in the image until requested.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Analysis {
    /// Lexical cost.
    pub cost: i16,
    /// Incoming context.
    pub left: u16,
    /// Outgoing context.
    pub right: u16,
    /// Grammar flags.
    pub flags: u16,
}

/// Narrow lexicon operations for the 1-best and local search.
pub trait Lexicon: Copy {
    /// Contiguous range of analyses matching the whole reading.
    fn exact_ids(self, reading: &str, scratch: &mut Scratch) -> Range<u32>;
    /// Exact matches and whether a longer key could share this prefix.
    fn prefix_ids(self, reading: &str, scratch: &mut Scratch) -> (Range<u32>, bool) {
        (self.exact_ids(reading, scratch), true)
    }
    /// Analysis by image-local ID.
    fn analysis(self, id: u32) -> Option<Analysis>;
    /// Decodes a surface into the destination and returns bytes written.
    /// On failure the destination can contain a prefix.
    fn surface(self, id: u32, scratch: &mut Scratch, dest: &mut [u8]) -> Option<usize>;
    /// Contextual transition cost.
    fn transition(self, right: u16, left: u16) -> Option<i16>;
    /// Maximum relevant UTF-8 reading length.
    fn max_reading(self) -> usize;
    /// Penalty for emitting one unconverted scalar.
    fn raw_cost(self) -> i16 {
        crate::demand::RAW_COST
    }
}

impl Lexicon for crate::context_model::Model<'_> {
    fn exact_ids(self, reading: &str, _: &mut Scratch) -> Range<u32> {
        let begin = self.lower_bound(reading);
        let mut lo = begin;
        let mut hi = self.len();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.reading_at(mid).is_some_and(|key| key <= reading) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        begin as u32..lo as u32
    }
    fn prefix_ids(self, reading: &str, scratch: &mut Scratch) -> (Range<u32>, bool) {
        let ids = self.exact_ids(reading, scratch);
        let extends = self
            .reading_at(ids.start as usize)
            .is_some_and(|key| key.starts_with(reading));
        (ids, extends)
    }

    fn analysis(self, id: u32) -> Option<Analysis> {
        let token = self.token(id)?;
        Some(Analysis {
            left: token.left,
            right: token.right,
            cost: token.cost,
            flags: token.flags,
        })
    }
    fn surface(self, id: u32, _: &mut Scratch, dest: &mut [u8]) -> Option<usize> {
        let text = self.token(id)?.surface;
        dest.get_mut(..text.len())?.copy_from_slice(text.as_bytes());
        Some(text.len())
    }
    fn transition(self, right: u16, left: u16) -> Option<i16> {
        crate::context_model::Model::transition(&self, right, left)
    }
    fn max_reading(self) -> usize {
        crate::context_model::Model::max_reading(&self)
    }
}

#[derive(Clone, Copy)]
struct Table<'a> {
    directory: &'a [u8],
    bytes: &'a [u8],
    count: usize,
}

fn u24(data: &[u8], at: usize) -> Option<usize> {
    let b = data.get(at..at + 3)?;
    Some(usize::from(b[0]) | usize::from(b[1]) << 8 | usize::from(b[2]) << 16)
}

impl<'a> Table<'a> {
    fn new(section: &'a [u8], count: usize) -> Option<Self> {
        let blocks = count.div_ceil(RESTART);
        let (directory, bytes) = section.split_at_checked(3 * (blocks + 1))?;
        if u24(directory, 0)? != 0 || u24(directory, 3 * blocks)? != bytes.len() {
            return None;
        }
        Some(Self {
            directory,
            bytes,
            count,
        })
    }

    fn block(self, i: usize) -> Option<&'a [u8]> {
        let begin = u24(self.directory, 3 * i)?;
        let end = u24(self.directory, 3 * (i + 1))?;
        self.bytes.get(begin..end)
    }

    fn next<'b>(bytes: &mut &[u8], scratch: &'b mut [u8; TEXT], prior: usize) -> Option<&'b [u8]> {
        let &[prefix, tail, ..] = *bytes else {
            return None;
        };
        let (prefix, tail) = (usize::from(prefix), usize::from(tail));
        if prefix > prior || tail == 0 {
            return None;
        }
        let end = prefix + tail;
        scratch
            .get_mut(prefix..end)?
            .copy_from_slice(bytes.get(2..2 + tail)?);
        *bytes = bytes.get(2 + tail..)?;
        scratch.get(..end)
    }

    fn get(self, id: usize, out: &mut [u8; TEXT]) -> Option<&[u8]> {
        if id >= self.count {
            return None;
        }
        let mut block = self.block(id / RESTART)?;
        let mut len = 0;
        for _ in 0..=id % RESTART {
            len = Self::next(&mut block, out, len)?.len();
        }
        Some(&out[..len])
    }

    fn find(self, key: &[u8], out: &mut [u8; TEXT]) -> Option<(Option<usize>, bool)> {
        let mut low = 0;
        let blocks = self.count.div_ceil(RESTART);
        let mut high = blocks;
        while low < high {
            let mid = low + (high - low) / 2;
            let first = Self::next(&mut self.block(mid)?, out, 0)?;
            if first <= key {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        if let Some(block_id) = low.checked_sub(1) {
            let mut block = self.block(block_id)?;
            let first = block_id * RESTART;
            let mut len = 0;
            for id in first..(first + RESTART).min(self.count) {
                let current = Self::next(&mut block, out, len)?;
                match current.cmp(key) {
                    core::cmp::Ordering::Equal => return Some((Some(id), true)),
                    core::cmp::Ordering::Greater => return Some((None, current.starts_with(key))),
                    _ => len = current.len(),
                }
            }
        }
        let extends = if low < blocks {
            Self::next(&mut self.block(low)?, out, 0)?.starts_with(key)
        } else {
            false
        };
        Some((None, extends))
    }

    fn validate(
        self,
        scratch: &mut Scratch,
        mut check: impl FnMut(&[u8]) -> Option<()>,
    ) -> Option<()> {
        let mut previous = 0;
        for block_id in 0..self.count.div_ceil(RESTART) {
            let mut block = self.block(block_id)?;
            let mut len = 0;
            let count = (self.count - block_id * RESTART).min(RESTART);
            for i in 0..count {
                let text = Self::next(&mut block, &mut scratch.text, len)?;
                if (block_id != 0 || i != 0) && text <= &scratch.key[..previous] {
                    return None;
                }
                check(text)?;
                len = text.len();
                previous = len;
                scratch.key[..len].copy_from_slice(text);
            }
            if !block.is_empty() {
                return None;
            }
        }
        Some(())
    }
}

/// Validated CLX1 image backed directly by immutable storage.
#[derive(Clone, Copy)]
pub struct Compact<'a> {
    common: &'a [u8],
    readings: Table<'a>,
    surfaces: Table<'a>,
    ends: &'a [u8],
    rows: &'a [u8],
    matrix: &'a [u8],
    widths: [u8; 4],
    base: i16,
    scale: u16,
    count: u16,
    classes: u16,
    longest: u16,
}

fn take<'a>(bytes: &mut &'a [u8], len: usize) -> Result<&'a [u8], ModelError> {
    let (head, rest) = bytes.split_at_checked(len).ok_or(ModelError::Length)?;
    *bytes = rest;
    Ok(head)
}

fn encode_code(common: &[u8], c: char) -> Option<u8> {
    match c {
        'ぁ'..='ゖ' => return Some((c as u32 - 0x3040) as u8),
        'ー' => return Some(0x57),
        _ => {}
    }
    let value = u16::try_from(c as u32).ok()?;
    let mut lo = 0;
    let mut hi = common.len() / 2;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        match u16_at(common, mid * 2)?.cmp(&value) {
            core::cmp::Ordering::Less => lo = mid + 1,
            core::cmp::Ordering::Greater => hi = mid,
            core::cmp::Ordering::Equal => return Some(0x60 + mid as u8),
        }
    }
    None
}

fn encode(common: &[u8], text: &str, out: &mut [u8; TEXT]) -> Option<usize> {
    let mut len = 0;
    for c in text.chars() {
        if let Some(code) = encode_code(common, c) {
            *out.get_mut(len)? = code;
            len += 1;
        } else {
            let mut raw = [0; 4];
            let utf8 = c.encode_utf8(&mut raw).as_bytes();
            *out.get_mut(len)? = 0xff;
            len += 1;
            out.get_mut(len..len + utf8.len())?.copy_from_slice(utf8);
            len += utf8.len();
        }
    }
    Some(len)
}

fn decode(
    common: &[u8],
    mut bytes: &[u8],
    surface: bool,
    mut emit: impl FnMut(char) -> Option<()>,
) -> Option<()> {
    while let Some((&code, rest)) = bytes.split_first() {
        bytes = rest;
        match code {
            1..=0x56 => emit(char::from_u32(u32::from(code) + 0x3040)?)?,
            0x57 => emit('ー')?,
            0x60..=0xdf => emit(char::from_u32(u32::from(u16_at(
                common,
                usize::from(code - 0x60) * 2,
            )?))?)?,
            0xe0..=0xf1 if surface && bytes.is_empty() => {
                for c in ENDINGS[usize::from(code - 0xe0)].chars() {
                    emit(c)?;
                }
            }
            0xfe if surface => {
                let &[rule] = bytes else { return None };
                for c in EXTENDED_ENDINGS.get(usize::from(rule))?.chars() {
                    emit(c)?;
                }
                bytes = &[];
            }
            0xff => {
                let width = match *bytes.first()? {
                    0..=0x7f => 1,
                    0xc2..=0xdf => 2,
                    0xe0..=0xef => 3,
                    0xf0..=0xf4 => 4,
                    _ => return None,
                };
                let (seq, rest) = bytes.split_at_checked(width)?;
                let c = core::str::from_utf8(seq).ok()?.chars().next()?;
                if encode_code(common, c).is_some() {
                    return None;
                }
                emit(c)?;
                bytes = rest;
            }
            _ => return None,
        }
    }
    Some(())
}

struct Header {
    count: u16,
    keys: usize,
    surfaces: usize,
    classes: u16,
    base: i16,
    scale: u16,
    widths: [u8; 4],
    common_len: usize,
}

impl Header {
    fn parse(header: &[u8]) -> Result<Self, ModelError> {
        let count = u16_at(header, 4).unwrap();
        let keys = usize::from(u16_at(header, 6).unwrap());
        let surfaces = usize::from(u16_at(header, 8).unwrap());
        let classes = u16::from(header[10]);
        let base = u16_at(header, 12).unwrap() as i16;
        let scale = u16_at(header, 14).unwrap();
        let widths = [header[16], header[17], header[18], header[19]];
        if count == 0
            || keys == 0
            || surfaces == 0
            || !(2..=128).contains(&classes)
            || header[11] > 128
            || scale == 0
            || widths
                .iter()
                .zip([16, 7, 8, 4])
                .any(|(&w, m)| w == 0 || w > m)
            || i32::from(base) + i32::from(scale) * ((1 << widths[2]) - 1) >= i32::from(i16::MAX)
        {
            return Err(ModelError::Header);
        }
        Ok(Self {
            count,
            keys,
            surfaces,
            classes,
            base,
            scale,
            widths,
            common_len: 2 * usize::from(header[11]),
        })
    }
}

fn validate_common(common: &[u8]) -> Result<(), ModelError> {
    let mut previous = 0;
    for pair in common.chunks_exact(2) {
        let value = u16::from_le_bytes([pair[0], pair[1]]);
        if value <= previous || !(0x4e00..=0x9fff).contains(&value) {
            return Err(ModelError::String);
        }
        previous = value;
    }
    Ok(())
}

impl<'a> Compact<'a> {
    /// Number of distinct reading groups in the checked image.
    pub fn groups(self) -> usize {
        self.readings.count
    }

    /// Number of distinct independently indexed spellings.
    pub fn surface_count(self) -> usize {
        self.surfaces.count
    }

    /// Decodes one reading into bounded caller storage and returns its analysis range.
    pub fn group(
        self,
        index: usize,
        scratch: &mut Scratch,
        destination: &mut [u8],
    ) -> Option<(usize, Range<u32>)> {
        let bytes = self.readings.get(index, &mut scratch.text)?;
        let mut written = 0;
        decode(self.common, bytes, false, |c| {
            let len = c.len_utf8();
            c.encode_utf8(destination.get_mut(written..written + len)?);
            written += len;
            Some(())
        })?;
        let first = index
            .checked_sub(1)
            .map_or(Some(0), |previous| u16_at(self.ends, 2 * previous))?;
        let end = u16_at(self.ends, 2 * index)?;
        Some((written, u32::from(first)..u32::from(end)))
    }

    /// Checks checksum, canonical strings, grouped analyses and field ranges.
    /// Validation uses only the caller's scratch.
    pub fn open(image: &'a [u8], scratch: &mut Scratch) -> Result<Self, ModelError> {
        let end = image.len().checked_sub(4).ok_or(ModelError::Length)?;
        let (mut rest, trailer) = image.split_at(end);
        let header = take(&mut rest, 32)?;
        if &header[..4] != b"CLX1" || u32_at(header, 28) != Some(0) {
            return Err(ModelError::Header);
        }
        if u32_at(trailer, 0) != Some(ime_dict::crc32(&image[..end])) {
            return Err(ModelError::Integrity);
        }
        let Header {
            count,
            keys,
            surfaces,
            classes,
            base,
            scale,
            widths,
            common_len,
        } = Header::parse(header)?;
        let common = take(&mut rest, common_len)?;
        validate_common(common)?;
        let readings = Table::new(take(&mut rest, u32_at(header, 20).unwrap() as usize)?, keys)
            .ok_or(ModelError::Length)?;
        let surface_table = Table::new(
            take(&mut rest, u32_at(header, 24).unwrap() as usize)?,
            surfaces,
        )
        .ok_or(ModelError::Length)?;
        let ends = take(&mut rest, 2 * keys)?;
        let stride = Self::stride(widths);
        let row_bits = stride * usize::from(count);
        let rows = take(&mut rest, row_bits.div_ceil(8))?;
        if rest.len() != usize::from(classes).pow(2)
            || (row_bits % 8 != 0 && rows.last().unwrap() >> (row_bits % 8) != 0)
        {
            return Err(ModelError::Length);
        }
        let mut at = 0;
        for id in 0..keys {
            let end = u16_at(ends, 2 * id).unwrap();
            if end <= at || end > count {
                return Err(ModelError::Order);
            }
            at = end;
        }
        if at != count {
            return Err(ModelError::Order);
        }
        let mut longest = 0;
        readings
            .validate(scratch, |bytes| {
                let mut len = 0;
                decode(common, bytes, false, |c| {
                    len += c.len_utf8();
                    Some(())
                })?;
                longest = longest.max(len);
                Some(())
            })
            .ok_or(ModelError::String)?;
        surface_table
            .validate(scratch, |bytes| decode(common, bytes, true, |_| Some(())))
            .ok_or(ModelError::String)?;
        let model = Self {
            common,
            readings,
            surfaces: surface_table,
            ends,
            rows,
            matrix: rest,
            widths,
            base,
            scale,
            count,
            classes,
            longest: longest as u16,
        };
        for id in 0..count {
            let (s, row) = model.row(id).ok_or(ModelError::Length)?;
            if s >= surfaces
                || row.left == 0
                || row.right == 0
                || row.left >= classes
                || row.right >= classes
            {
                return Err(ModelError::Context);
            }
        }
        Ok(model)
    }

    /// Analyses actually present in the image.
    pub const fn analyses(self) -> u16 {
        self.count
    }

    fn stride(widths: [u8; 4]) -> usize {
        usize::from(widths[0] + 2 * widths[1] + widths[2] + widths[3])
    }

    fn row(self, id: u16) -> Option<(usize, Analysis)> {
        if id >= self.count {
            return None;
        }
        decode_row(
            self.rows,
            Self::stride(self.widths) * usize::from(id),
            self.widths,
            self.base,
            self.scale,
        )
    }
}

fn decode_row(
    rows: &[u8],
    mut bit: usize,
    widths: [u8; 4],
    base: i16,
    scale: u16,
) -> Option<(usize, Analysis)> {
    let mut next = |width: u8| -> Option<u16> {
        let mut value = 0u32;
        let at = bit / 8;
        let shift = bit % 8;
        for i in 0..(shift + usize::from(width)).div_ceil(8) {
            value |= u32::from(*rows.get(at + i)?) << (8 * i);
        }
        bit += usize::from(width);
        Some(((value >> shift) & ((1 << width) - 1)) as u16)
    };
    let surface = next(widths[0])? as usize;
    let left = next(widths[1])?;
    let right = next(widths[1])?;
    let q = next(widths[2])?;
    let flags = next(widths[3])?;
    Some((
        surface,
        Analysis {
            left,
            right,
            cost: (i32::from(base) + i32::from(scale) * i32::from(q)) as i16,
            flags,
        },
    ))
}

/// Two independent, checked CLX1 images in one immutable storage extent.
/// Only the primary image is presented to the ordinary Viterbi search.
#[derive(Clone, Copy)]
pub struct KanjiLayers<'a> {
    /// Ordinary vocabulary and grammar.
    pub primary: Compact<'a>,
    /// The separately activated single-character panel.
    pub panel: Compact<'a>,
}

impl<'a> KanjiLayers<'a> {
    /// Opens the length-delimited images and checks both independent CRCs.
    pub fn open(bytes: &'a [u8], scratch: &mut Scratch) -> Result<Self, ModelError> {
        if bytes.get(..4) != Some(b"CLP1") {
            return Err(ModelError::Header);
        }
        let cut = u32_at(bytes, 4).ok_or(ModelError::Length)? as usize;
        let (primary, panel) = bytes
            .get(8..)
            .and_then(|b| b.split_at_checked(cut))
            .ok_or(ModelError::Length)?;
        Ok(Self {
            primary: Compact::open(primary, scratch)?,
            panel: Compact::open(panel, scratch)?,
        })
    }

    /// Returns one single-character candidate and the number of panel entries
    /// for this reading. Only the requested surface is decoded.
    pub fn candidate<'b>(
        self,
        reading: &str,
        index: usize,
        scratch: &mut Scratch,
        destination: &'b mut [u8],
    ) -> Option<(&'b str, usize)> {
        let matches = self.panel.exact_ids(reading, scratch);
        let count = matches.len();
        let token = matches.into_iter().nth(index)?;
        let n = self.panel.surface(token, scratch, destination)?;
        Some((panel_text(&destination[..n])?, count))
    }
}

fn panel_text(bytes: &[u8]) -> Option<&str> {
    let text = core::str::from_utf8(bytes).ok()?;
    let mut scalars = text.chars();
    let c = scalars.next()?;
    (scalars.next().is_none()
        && matches!(c, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{20000}'..='\u{323af}'))
    .then_some(text)
}

impl Lexicon for Compact<'_> {
    fn exact_ids(self, reading: &str, scratch: &mut Scratch) -> Range<u32> {
        self.prefix_ids(reading, scratch).0
    }

    fn prefix_ids(self, reading: &str, scratch: &mut Scratch) -> (Range<u32>, bool) {
        let Some(len) = encode(self.common, reading, &mut scratch.key) else {
            return (0..0, false);
        };
        let Some((key, extends)) = self.readings.find(&scratch.key[..len], &mut scratch.text)
        else {
            return (0..0, false);
        };
        let Some(key) = key else {
            return (0..0, extends);
        };
        let begin = if key == 0 {
            0
        } else {
            u16_at(self.ends, 2 * (key - 1)).unwrap()
        };
        (
            u32::from(begin)..u32::from(u16_at(self.ends, 2 * key).unwrap()),
            extends,
        )
    }

    fn analysis(self, id: u32) -> Option<Analysis> {
        Some(self.row(u16::try_from(id).ok()?)?.1)
    }
    fn surface(self, id: u32, scratch: &mut Scratch, dest: &mut [u8]) -> Option<usize> {
        let text = self
            .surfaces
            .get(self.row(u16::try_from(id).ok()?)?.0, &mut scratch.text)?;
        let mut len = 0;
        decode(self.common, text, true, |c| {
            let width = c.len_utf8();
            c.encode_utf8(dest.get_mut(len..len + width)?);
            len += width;
            Some(())
        })?;
        Some(len)
    }
    fn transition(self, right: u16, left: u16) -> Option<i16> {
        if right == RAW_CONTEXT || left == RAW_CONTEXT {
            return Some(0);
        }
        if right >= self.classes || left >= self.classes {
            return None;
        }
        let code =
            self.matrix[usize::from(right) * usize::from(self.classes) + usize::from(left)] as i8;
        (code != i8::MIN).then_some(i16::from(code) * 128)
    }
    fn max_reading(self) -> usize {
        usize::from(self.longest)
    }
}
