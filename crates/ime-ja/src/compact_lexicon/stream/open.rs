//! Verification of an incoming CLX1 or CLP1 image, in two parts.
//!
//! [`Opening`] is level 1. It reads the image once, front to back: the CRC-32
//! over everything, every table that says where something is (header,
//! character map, both directories, the ends of the readings), and the order
//! of the readings. A search relies on that order and cannot see it broken:
//! a word would disappear in silence, and a sentence be cut elsewhere. Only
//! then can the dictionary be taken. The layers are independent images: the
//! main one is taken first, and the single-kanji panel when it is done too.
//!
//! [`Audit`] is level 3. It decodes every record and row, in small steps
//! between which the dictionary may be used. Until it is done, level 2 stands
//! in: a lookup checks each record and row it touches before it uses it. The
//! spellings are found by number, so their order changes no answer.

use core::task::{Context, Poll, ready};

use super::*;

#[derive(Clone, Copy)]
enum Phase {
    Signature,
    Header,
    Crc,
    Trailer,
    Common,
    Fields,
    RowPadding,
    Taken,
    KeyBlock,
    Keys,
    KeyCrossing,
    Block,
    Record,
    Rows,
    RowCrossing,
    Complete,
    Failed,
}

/// A dictionary and how far it is verified. It stays where it was made: an
/// engine with a small stack never has to move it from level to level.
pub struct Opening<'a, S: ReadAt> {
    /// Empty only after `into_dict`.
    dict: Option<StreamCompact<'a, S>>,
    audit: Audit,
}

/// The table `Phase::Fields` walks through.
#[derive(Clone, Copy)]
enum Field {
    Readings,
    Surfaces,
    Ends,
}

/// The verification cursor. It owns no window and holds its own text, so
/// lookups may run between two polls after [`StreamCompact::pause`].
struct Audit {
    phase: Phase,
    image: Range<usize>,
    panel_at: Option<usize>,
    panel: bool,
    surfaces: bool,
    /// Level 1 of the main layer is done.
    usable: bool,
    /// The next reading is the first of its block.
    first: bool,
    field: Field,
    header: [u8; 32],
    bytes: [u8; 7],
    done: usize,
    crc: u32,
    /// Bytes before this offset are in the CRC.
    crc_at: usize,
    /// Where the CRC has to be before the next phase.
    until: usize,
    next: Phase,
    index: usize,
    previous: usize,
    block: Range<usize>,
    length: usize,
    /// A table entry of which `length` bits are there.
    value: u32,
    record: Record,
    key: [u8; TEXT],
    text: [u8; TEXT],
}

impl<'a, S: ReadAt> Opening<'a, S> {
    /// Acquires the media identity and the fixed windows. No READ starts here.
    pub fn new(source: S, index: &'a mut [u8], pool: Option<&'a mut [u8]>) -> Result<Self, Error> {
        let window = Window::with_pool(source, index, pool)?;
        let len = window.media().len;
        if len < 8 {
            return Err(ModelError::Length.into());
        }
        Ok(Self {
            dict: Some(StreamCompact {
                window,
                primary: Layer::default(),
                panel: None,
                panel_usable: false,
                transitions: [EMPTY_TRANSITION; 32],
            }),
            audit: Audit {
            phase: Phase::Signature,
            image: 0..len,
            panel_at: None,
            panel: false,
            surfaces: false,
            usable: false,
            first: true,
            field: Field::Readings,
            header: [0; 32],
            bytes: [0; 7],
            done: 0,
            crc: 0,
            crc_at: 0,
            until: 0,
            next: Phase::Failed,
            index: 0,
            previous: 0,
            block: 0..0,
            length: 0,
            value: 0,
            record: Record::default(),
            key: [0; TEXT],
            text: [0; TEXT],
            },
        })
    }

    /// Resumes the verification until the next pending READ, the end of the
    /// budget, the end of level 1 or the end of level 3. An error is final.
    pub fn poll(
        &mut self,
        cx: &mut Context<'_>,
        control: ReadControl<'_>,
        budget: u32,
    ) -> Poll<Result<(), Error>> {
        match self.audit.phase {
            Phase::Complete => return Poll::Ready(Ok(())),
            Phase::Taken => self.audit.phase = self.audit.next,
            _ => {}
        }
        let dict = self.dict.as_mut().ok_or(ModelError::Header)?;
        self.audit.poll(dict, cx, control, budget)
    }

    /// The image has a dictionary header that describes its length.
    pub fn described(&self) -> bool {
        !matches!(self.audit.phase, Phase::Signature | Phase::Header | Phase::Failed)
    }

    /// Level 1 of the main layer is done: lookups are safe.
    pub fn usable(&self) -> bool {
        self.audit.usable && !matches!(self.audit.phase, Phase::Failed)
    }

    /// Level 1 of every layer is done: the panel may be asked too. Before
    /// that it answers with an error.
    pub fn panel_usable(&self) -> bool {
        self.usable() && self.dict.as_ref().is_some_and(|dict| dict.panel_usable)
    }

    /// Level 3 is done too.
    pub fn complete(&self) -> bool {
        matches!(self.audit.phase, Phase::Complete)
    }

    /// The dictionary for lookups, after level 1.
    pub fn dict(&mut self) -> Option<&mut StreamCompact<'a, S>> {
        if self.usable() { self.dict.as_mut() } else { None }
    }

    /// The dictionary at any level, to ask which medium it is on. Nothing
    /// may be looked up in it.
    pub fn unverified(&mut self) -> Option<&mut StreamCompact<'a, S>> {
        self.dict.as_mut()
    }

    /// The fully verified dictionary by itself.
    pub fn into_dict(mut self) -> Option<StreamCompact<'a, S>> {
        if self.complete() { self.dict.take() } else { None }
    }
}

impl Audit {
    /// Resumes verification. `budget` bounds the work of one call: about
    /// that many windows of data, or blocks of 16 records.
    fn poll<S: ReadAt>(
        &mut self,
        dict: &mut StreamCompact<'_, S>,
        cx: &mut Context<'_>,
        control: ReadControl<'_>,
        mut budget: u32,
    ) -> Poll<Result<(), Error>> {
        let result = self.step(dict, cx, control, &mut budget);
        if matches!(result, Poll::Ready(Err(_))) {
            self.phase = Phase::Failed;
            dict.window.cancel_pending();
        }
        result
    }

    #[inline(never)]
    fn step<S: ReadAt>(
        &mut self,
        dict: &mut StreamCompact<'_, S>,
        cx: &mut Context<'_>,
        control: ReadControl<'_>,
        budget: &mut u32,
    ) -> Poll<Result<(), Error>> {
        let layers = 1 + usize::from(dict.panel.is_some());
        let window = &mut dict.window;
        let layer = if self.panel {
            dict.panel.as_mut().ok_or(ModelError::Header)?
        } else {
            &mut dict.primary
        };
        macro_rules! exact {
            ($offset:expr, $out:expr, $text:expr) => {{
                ready!(window.poll_exact_in(cx, $offset, $out, $text, &mut self.done, control))?;
                self.done = 0;
            }};
        }
        macro_rules! spend {
            () => {{
                if *budget == 0 {
                    return Poll::Pending;
                }
                *budget -= 1;
            }};
        }
        // The data window goes into the CRC as soon as it is loaded.
        macro_rules! absorb {
            ($end:expr) => {{
                let (start, bytes) = window.loaded(true);
                let end = $end;
                if let Some(rest) = self
                    .crc_at
                    .checked_sub(start)
                    .and_then(|skip| bytes.get(skip..))
                {
                    let rest = &rest[..rest.len().min(end - self.crc_at)];
                    self.crc = crc32(self.crc, rest);
                    self.crc_at += rest.len();
                }
            }};
        }
        let mut layer = layer;
        loop {
            let table = if self.surfaces {
                layer.surfaces
            } else {
                layer.readings
            };
            match self.phase {
                Phase::Signature => {
                    exact!(0, &mut self.header[..8], false);
                    if &self.header[..4] == b"CLP1" {
                        let boundary = 8usize
                            .checked_add(u32_at(&self.header, 4).unwrap() as usize)
                            .filter(|&at| at <= self.image.end)
                            .ok_or(ModelError::Length)?;
                        self.panel_at = Some(boundary);
                        self.image = 8..boundary;
                    }
                    self.phase = Phase::Header;
                }
                Phase::Header => {
                    if self.image.len() < 36 {
                        return Poll::Ready(Err(ModelError::Length.into()));
                    }
                    exact!(self.image.start, &mut self.header, false);
                    if &self.header[..4] != b"CLX1" || u32_at(&self.header, 28) != Some(0) {
                        return Poll::Ready(Err(ModelError::Header.into()));
                    }
                    self.crc = 0xffff_ffff;
                    self.crc_at = self.image.start;
                    describe(layer, &self.header, self.image.clone())?;
                    self.phase = Phase::Common;
                }
                Phase::Crc => {
                    while self.crc_at < self.until {
                        spend!();
                        ready!(window.poll_chunk_in(cx, self.crc_at, true, control))?;
                        absorb!(self.until);
                    }
                    self.phase = self.next;
                }
                Phase::Trailer => {
                    exact!(self.image.end - 4, &mut self.bytes[..4], false);
                    if !self.crc != u32_at(&self.bytes, 0).unwrap() {
                        return Poll::Ready(Err(ModelError::Integrity.into()));
                    }
                    window.check(control)?;
                    self.surfaces = false;
                    self.index = 0;
                    self.previous = 0;
                    self.bytes = [0; 7];
                    self.usable = true;
                    self.phase = Phase::Taken;
                    if let Some(boundary) = self.panel_at.take() {
                        self.image = boundary..window.media().len;
                        layer = dict.panel.insert(Layer::default());
                        self.panel = true;
                        self.next = Phase::Header;
                    } else {
                        // Level 3 starts with the main layer.
                        self.panel = false;
                        dict.panel_usable = true;
                        self.next = Phase::Block;
                    }
                }
                Phase::Common => {
                    let common = self.image.start + self.header.len();
                    exact!(common, &mut layer.common[..layer.common_len], false);
                    super::super::validate_common(&layer.common[..layer.common_len])?;
                    self.field = Field::Readings;
                    self.until = layer.readings.directory;
                    self.next = Phase::Fields;
                    self.phase = Phase::Crc;
                }
                Phase::Fields => {
                    // Every entry of a table, as its bytes go into the CRC.
                    let (table, end, width) = match self.field {
                        Field::Readings => (layer.readings, layer.readings.data, 24),
                        Field::Surfaces => (layer.surfaces, layer.surfaces.data, 24),
                        Field::Ends => (layer.readings, layer.rows, 16),
                    };
                    while self.crc_at < end {
                        spend!();
                        let at = self.crc_at;
                        let chunk = ready!(window.poll_chunk_in(cx, at, true, control))?;
                        let (mut value, mut length, mut previous) = (self.value, self.length, self.previous);
                        for &byte in &chunk[..chunk.len().min(end - at)] {
                            value |= u32::from(byte) << length;
                            length += 8;
                            if length < width {
                                continue;
                            }
                            let next = value as usize;
                            if width == 16 {
                                Layer::check_end(next as u16, previous as u16, layer.count)?;
                            } else if next < previous || self.index == 0 && next != 0 {
                                return Poll::Ready(Err(ModelError::String.into()));
                            }
                            self.index = 1;
                            (value, length, previous) = (0, 0, next);
                        }
                        (self.value, self.length, self.previous) = (value, length, previous);
                        absorb!(end);
                    }
                    let last = match self.field {
                        Field::Ends => usize::from(layer.count),
                        _ => table.end - table.data,
                    };
                    if self.previous != last {
                        return Poll::Ready(Err(ModelError::Length.into()));
                    }
                    self.index = 0;
                    self.previous = 0;
                    self.bytes = [0; 7];
                    self.phase = Phase::Crc;
                    match self.field {
                        Field::Readings => {
                            // The records follow at once: the rest of the
                            // window belongs to them.
                            absorb!(table.end);
                            self.field = Field::Surfaces;
                            self.phase = Phase::KeyBlock;
                        }
                        Field::Surfaces => {
                            self.field = Field::Ends;
                            self.until = layer.ends;
                        }
                        Field::Ends => self.phase = Phase::RowPadding,
                    }
                }
                Phase::RowPadding => {
                    let bits = Compact::stride(layer.widths) * usize::from(layer.count);
                    if bits % 8 != 0 {
                        exact!(layer.matrix - 1, &mut self.bytes[..1], false);
                        if self.bytes[0] >> (bits % 8) != 0 {
                            return Poll::Ready(Err(ModelError::Length.into()));
                        }
                    }
                    self.until = self.image.end - 4;
                    self.next = Phase::Trailer;
                    self.phase = Phase::Crc;
                }
                Phase::Taken => return Poll::Ready(Ok(())),
                Phase::KeyBlock => {
                    if self.index == table.count {
                        self.index = 0;
                        self.previous = 0;
                        self.bytes = [0; 7];
                        self.until = layer.surfaces.directory;
                        self.next = Phase::Fields;
                        self.phase = Phase::Crc;
                        continue;
                    }
                    // Eight blocks are about one window.
                    if self.index % (8 * RESTART) == 0 {
                        spend!();
                    }
                    // The end of a block is the start of the next one.
                    exact!(
                        table.directory + (self.index / RESTART + 1) * 3,
                        &mut self.bytes[3..6],
                        false
                    );
                    self.block = table.decode_block(&self.bytes)?;
                    self.bytes.copy_within(3..6, 0);
                    self.length = (table.count - self.index).min(RESTART);
                    self.index += self.length;
                    self.phase = Phase::Keys;
                }
                Phase::Keys => {
                    // `length` records of this block are left. The first one
                    // of a block repeats nothing of the one before.
                    if self.length == 0 {
                        if !self.block.is_empty() {
                            return Poll::Ready(Err(ModelError::String.into()));
                        }
                        self.phase = Phase::KeyBlock;
                        continue;
                    }
                    let chunk =
                        ready!(window.poll_chunk_in(cx, self.block.start, true, control))?;
                    let mut rest = &chunk[..chunk.len().min(self.block.len())];
                    let whole = rest.len();
                    self.phase = Phase::KeyCrossing;
                    while let [prefix, tail, bytes @ ..] = rest {
                        let Some((tail, after)) = bytes.split_at_checked(usize::from(*tail)) else {
                            break;
                        };
                        self.previous = follow(&mut self.key, self.previous, usize::from(*prefix), tail, self.first)?;
                        layer.longest = layer.longest.max(3 * self.previous);
                        self.first = false;
                        rest = after;
                        self.length -= 1;
                        if self.length == 0 {
                            self.first = true;
                            break;
                        }
                    }
                    if whole != rest.len() {
                        self.phase = Phase::Keys;
                    }
                    self.block.start += whole - rest.len();
                    absorb!(table.end);
                }
                Phase::KeyCrossing => {
                    // One record across two windows. The first is in the CRC.
                    let prior = if self.first { 0 } else { self.previous };
                    let start = self.block.start;
                    let len = ready!(self.record.poll(
                        cx, window, &mut self.block, &mut self.text, prior, control,
                    ))?;
                    absorb!(table.end);
                    let prefix = len + 2 - (self.block.start - start);
                    self.previous =
                        follow(&mut self.key, self.previous, prefix, &self.text[prefix..len], self.first)?;
                    layer.longest = layer.longest.max(3 * self.previous);
                    self.length -= 1;
                    self.first = self.length == 0;
                    self.phase = Phase::Keys;
                }
                Phase::Block => {
                    if self.index == table.count {
                        self.index = 0;
                        self.previous = 0;
                        self.bytes = [0; 7];
                        if self.surfaces {
                            self.phase = Phase::Rows;
                        } else {
                            self.surfaces = true;
                        }
                        continue;
                    }
                    spend!();
                    // The end of a block is the start of the next one.
                    exact!(
                        table.directory + (self.index / RESTART + 1) * 3,
                        &mut self.bytes[3..6],
                        false
                    );
                    self.block = table.decode_block(&self.bytes)?;
                    self.bytes.copy_within(3..6, 0);
                    self.length = 0;
                    self.phase = Phase::Record;
                }
                Phase::Record => {
                    let len = ready!(self.record.poll(
                        cx,
                        window,
                        &mut self.block,
                        &mut self.text,
                        self.length,
                        control,
                    ))?;
                    let text = &self.text[..len];
                    if text <= &self.key[..self.previous] {
                        return Poll::Ready(Err(ModelError::String.into()));
                    }
                    let mut decoded = 0;
                    decode(
                        &layer.common[..layer.common_len],
                        text,
                        self.surfaces,
                        |c| {
                            decoded += c.len_utf8();
                            Some(())
                        },
                    )
                    .ok_or(ModelError::String)?;
                    // The search relied on this bound since level 1.
                    if !self.surfaces && decoded > layer.longest {
                        return Poll::Ready(Err(ModelError::String.into()));
                    }
                    self.key[..len].copy_from_slice(text);
                    self.previous = len;
                    self.length = len;
                    self.index += 1;
                    self.phase = if self.index % RESTART == 0 || self.index == table.count {
                        if !self.block.is_empty() {
                            return Poll::Ready(Err(ModelError::String.into()));
                        }
                        Phase::Block
                    } else {
                        Phase::Record
                    };
                }
                Phase::Rows => {
                    if self.index == usize::from(layer.count) {
                        self.index = 0;
                        self.bytes = [0; 7];
                        self.surfaces = false;
                        self.phase = Phase::Block;
                        if self.panel || layers == 1 {
                            window.check(control)?;
                            self.phase = Phase::Complete;
                        } else {
                            self.panel = true;
                            layer = dict.panel.as_mut().ok_or(ModelError::Header)?;
                        }
                        continue;
                    }
                    spend!();
                    let stride = Compact::stride(layer.widths);
                    let bit = stride * self.index;
                    let chunk =
                        ready!(window.poll_chunk_in(cx, layer.rows + bit / 8, true, control))?;
                    let mut relative = bit % 8;
                    if relative + stride > chunk.len() * 8 {
                        self.phase = Phase::RowCrossing;
                    }
                    while self.index < usize::from(layer.count)
                        && relative + stride <= chunk.len() * 8
                    {
                        let start = relative / 8;
                        let end = (relative + stride).div_ceil(8);
                        let mut raw = [0; 7];
                        raw[..end - start].copy_from_slice(&chunk[start..end]);
                        check_row(layer, &raw, relative % 8)?;
                        relative += stride;
                        self.index += 1;
                    }
                }
                Phase::RowCrossing => {
                    let stride = Compact::stride(layer.widths);
                    let bit = stride * self.index;
                    let shift = bit % 8;
                    let len = (shift + stride).div_ceil(8);
                    exact!(layer.rows + bit / 8, &mut self.bytes[..len], true);
                    self.bytes[len..].fill(0);
                    check_row(layer, &self.bytes, shift)?;
                    self.index += 1;
                    self.phase = Phase::Rows;
                }
                Phase::Complete => return Poll::Ready(Ok(())),
                Phase::Failed => return Poll::Ready(Err(ModelError::Header.into())),
            }
        }
    }
}

impl<S: ReadAt> Drop for Opening<'_, S> {
    fn drop(&mut self) {
        if let Some(dict) = &mut self.dict {
            dict.window.cancel_pending();
        }
    }
}

/// Puts the record behind the reading in `key`, which it has to follow in
/// order. They agree in `prefix` bytes, so only the rest is compared.
#[inline(never)]
fn follow(
    key: &mut [u8; TEXT],
    previous: usize,
    prefix: usize,
    tail: &[u8],
    first: bool,
) -> Result<usize, ModelError> {
    let end = prefix + tail.len();
    if prefix > previous || first && prefix != 0 || end > TEXT || tail <= &key[prefix..previous] {
        return Err(ModelError::String);
    }
    for (to, from) in key[prefix..end].iter_mut().zip(tail) {
        *to = *from;
    }
    Ok(end)
}

fn describe(
    layer: &mut Layer,
    header: &[u8; 32],
    image: Range<usize>,
) -> Result<(), ModelError> {
    let fields = super::super::Header::parse(header)?;
    let end = image.end - 4;
    let mut at = image.start + header.len();
    section(&mut at, fields.common_len, end)?;
    layer.common_len = fields.common_len;
    layer.readings = describe_table(
        section(&mut at, u32_at(header, 20).unwrap() as usize, end)?,
        fields.keys,
    )?;
    layer.surfaces = describe_table(
        section(&mut at, u32_at(header, 24).unwrap() as usize, end)?,
        fields.surfaces,
    )?;
    layer.ends = section(&mut at, 2 * fields.keys, end)?.start;
    let bits = Compact::stride(fields.widths) * usize::from(fields.count);
    layer.rows = section(&mut at, bits.div_ceil(8), end)?.start;
    if end - at != usize::from(fields.classes).pow(2) {
        return Err(ModelError::Length);
    }
    layer.matrix = at;
    layer.widths = fields.widths;
    layer.base = fields.base;
    layer.scale = fields.scale;
    layer.count = fields.count;
    layer.classes = fields.classes;
    layer.longest = 0;
    Ok(())
}

fn describe_table(range: Range<usize>, count: usize) -> Result<Table, ModelError> {
    let directory_len = 3 * (count.div_ceil(RESTART) + 1);
    if directory_len > range.len() {
        return Err(ModelError::Length);
    }
    Ok(Table {
        directory: range.start,
        data: range.start + directory_len,
        end: range.end,
        count,
    })
}

fn check_row(layer: &Layer, raw: &[u8; 7], shift: usize) -> Result<(), ModelError> {
    let (surface, row) =
        decode_row(raw, shift, layer.widths, layer.base, layer.scale).ok_or(ModelError::Length)?;
    layer.check_row(surface, row)
}

// Two four-bit steps retain IEEE CRC-32 with only 64 read-only bytes.
fn crc32(mut state: u32, bytes: &[u8]) -> u32 {
    const TABLE: [u32; 16] = [
        0x00000000, 0x1db71064, 0x3b6e20c8, 0x26d930ac, 0x76dc4190, 0x6b6b51f4, 0x4db26158,
        0x5005713c, 0xedb88320, 0xf00f9344, 0xd6d6a3e8, 0xcb61b38c, 0x9b64c2b0, 0x86d3d2d4,
        0xa00ae278, 0xbdbdf21c,
    ];
    // Loading and testing the end once in four bytes saves a third.
    let (words, rest) = bytes.as_chunks::<4>();
    macro_rules! steps {
        ($($n:literal)*) => { $({ let _ = $n; state = (state >> 4) ^ TABLE[(state & 15) as usize]; })* };
    }
    for word in words {
        state ^= u32::from_le_bytes(*word);
        steps!(0 1 2 3 4 5 6 7);
    }
    for &byte in rest {
        state ^= u32::from(byte);
        steps!(0 1);
    }
    state
}
