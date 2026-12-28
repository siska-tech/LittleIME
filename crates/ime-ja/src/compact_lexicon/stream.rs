//! Bounded positional access to a CLX1 dictionary or CLP1 pair.

use core::cmp::Ordering;
use core::future::poll_fn;
use core::ops::Range;

use ime_dict::read_at::{Media, ReadAt, ReadControl, ReadError, Window};

use super::{Analysis, Compact, Scratch, decode, decode_row, encode, u24, u32_at};
use super::{ModelError, RAW_CONTEXT, RESTART, TEXT};
use crate::context::Degraded;

mod lookup;
mod open;
use lookup::{Find, Record};
pub mod session;
pub use open::Opening;

/// A malformed dictionary or a failed media operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The image failed the same checks as the slice reader.
    Format(ModelError),
    /// Reading, cancellation or media generation failed.
    Read(ReadError),
}

impl From<ModelError> for Error {
    fn from(error: ModelError) -> Self {
        Self::Format(error)
    }
}

impl From<ReadError> for Error {
    fn from(error: ReadError) -> Self {
        Self::Read(error)
    }
}

/// A bounded conversion failure or a dictionary read failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConversionError {
    /// The search exceeded a limit or received invalid input.
    Search(Degraded),
    /// The dictionary operation failed.
    Dictionary(Error),
}

impl From<Degraded> for ConversionError {
    fn from(error: Degraded) -> Self {
        Self::Search(error)
    }
}

impl From<Error> for ConversionError {
    fn from(error: Error) -> Self {
        Self::Dictionary(error)
    }
}

#[derive(Clone, Copy, Default)]
struct Table {
    directory: usize,
    data: usize,
    end: usize,
    count: usize,
}

/// Checked metadata for one layer. The common character map stays resident.
struct Layer {
    common: [u8; 256],
    common_len: usize,
    readings: Table,
    surfaces: Table,
    ends: usize,
    rows: usize,
    matrix: usize,
    widths: [u8; 4],
    base: i16,
    scale: u16,
    count: u16,
    classes: u16,
    longest: usize,
}

#[derive(Clone, Copy)]
struct Transition {
    offset: u16,
    code: i8,
}

const EMPTY_TRANSITION: Transition = Transition {
    offset: u16::MAX,
    code: 0,
};

impl Default for Layer {
    fn default() -> Self {
        Self {
            common: [0; 256],
            common_len: 0,
            readings: Table::default(),
            surfaces: Table::default(),
            ends: 0,
            rows: 0,
            matrix: 0,
            widths: [0; 4],
            base: 0,
            scale: 0,
            count: 0,
            classes: 0,
            longest: 0,
        }
    }
}

/// A validated dictionary bound to an immutable media generation.
pub struct StreamCompact<'a, S> {
    window: Window<'a, S>,
    primary: Layer,
    panel: Option<Layer>,
    /// The panel is verified as far as a lookup needs, or known to be absent.
    panel_usable: bool,
    transitions: [Transition; 32],
}

impl<'a, S: ReadAt> StreamCompact<'a, S> {
    /// Checks the complete image with fixed-size windows. A pending open or
    /// lookup can be dropped to cancel its outstanding backend request.
    #[inline(never)]
    pub async fn open(
        source: S,
        index: &'a mut [u8],
        text: Option<&'a mut [u8]>,
        _scratch: &mut Scratch,
        control: ReadControl<'_>,
    ) -> Result<Self, Error> {
        let mut opening = Opening::new(source, index, text)?;
        while !opening.complete() {
            poll_fn(|cx| opening.poll(cx, control, u32::MAX)).await?;
        }
        Ok(opening.into_dict().ok_or(ModelError::Header)?)
    }

    /// Cancels a READ that the audit left pending, before a lookup.
    pub fn pause(&mut self) {
        self.window.cancel_pending();
    }

    /// Identity and length of the validated image.
    pub const fn media(&self) -> Media {
        self.window.media()
    }

    /// Takes and resets the logical index and text window counters.
    #[cfg(feature = "compact-stream-metrics")]
    pub fn take_metrics(&mut self) -> ime_dict::read_at::WindowMetrics {
        self.window.take_metrics()
    }

    /// Rechecks generation, cancellation and deadline without reading data.
    pub fn check(&mut self, control: ReadControl<'_>) -> Result<(), Error> {
        Ok(self.window.check(control)?)
    }

    /// Maximum decoded reading length in bytes in the primary layer.
    pub const fn max_reading(&self) -> usize {
        self.primary.longest
    }

    /// Number of analyses in the primary layer.
    pub const fn analyses(&self) -> u16 {
        self.primary.count
    }

    /// Finds the exact analyses and whether the prefix matches any key.
    pub async fn prefix_ids(
        &mut self,
        reading: &str,
        scratch: &mut Scratch,
        control: ReadControl<'_>,
    ) -> Result<(Range<u32>, bool), Error> {
        self.primary
            .prefix_ids(&mut self.window, reading, scratch, control)
            .await
    }

    /// Reads the costs and contexts for a primary analysis.
    pub async fn analysis(
        &mut self,
        id: u32,
        control: ReadControl<'_>,
    ) -> Result<Option<Analysis>, Error> {
        self.check(control)?;
        if id >= u32::from(self.primary.count) {
            return Ok(None);
        }
        Ok(Some(
            self.primary
                .row(&mut self.window, id as u16, control)
                .await?
                .1,
        ))
    }

    /// Decodes a primary surface, returning None for an invalid id or a
    /// destination too short to hold the spelling.
    pub async fn surface(
        &mut self,
        id: u32,
        scratch: &mut Scratch,
        destination: &mut [u8],
        control: ReadControl<'_>,
    ) -> Result<Option<usize>, Error> {
        self.primary
            .surface(&mut self.window, id, scratch, destination, control)
            .await
    }

    /// Reads a primary transition. None represents a blocked connection.
    pub async fn transition(
        &mut self,
        right: u16,
        left: u16,
        control: ReadControl<'_>,
    ) -> Result<Option<i16>, Error> {
        self.check(control)?;
        if right == RAW_CONTEXT || left == RAW_CONTEXT {
            return Ok(Some(0));
        }
        let classes = self.primary.classes;
        if right >= classes || left >= classes {
            return Ok(None);
        }
        let offset = right * classes + left;
        let slot = usize::from(offset) % self.transitions.len();
        let entry = self.transitions[slot];
        let code = if entry.offset == offset {
            entry.code
        } else {
            let at = self.primary.matrix + usize::from(offset);
            let [code] = read_index::<1, _>(&mut self.window, at, control).await?;
            let code = code as i8;
            self.transitions[slot] = Transition { offset, code };
            code
        };
        Ok((code != i8::MIN).then_some(i16::from(code) * 128))
    }

    /// Reads one panel candidate in frozen order, with the number of matches.
    pub async fn candidate<'b>(
        &mut self,
        reading: &str,
        index: usize,
        scratch: &mut Scratch,
        destination: &'b mut [u8],
        control: ReadControl<'_>,
    ) -> Result<Option<(&'b str, usize)>, Error> {
        self.check(control)?;
        if !self.panel_usable {
            return Err(ModelError::Header.into());
        }
        let Some(panel) = &self.panel else {
            return Ok(None);
        };
        let (mut ids, _) = panel
            .prefix_ids(&mut self.window, reading, scratch, control)
            .await?;
        let count = ids.len();
        let Some(token) = ids.nth(index) else {
            return Ok(None);
        };
        let Some(len) = panel
            .surface(&mut self.window, token, scratch, destination, control)
            .await?
        else {
            return Ok(None);
        };
        Ok(super::panel_text(&destination[..len]).map(|text| (text, count)))
    }
}

async fn read_index<const N: usize, S: ReadAt>(
    window: &mut Window<'_, S>,
    at: usize,
    control: ReadControl<'_>,
) -> Result<[u8; N], ReadError> {
    let mut bytes = [0; N];
    window.read_exact_at(at, &mut bytes, control).await?;
    Ok(bytes)
}

fn section(at: &mut usize, length: usize, end: usize) -> Result<Range<usize>, ModelError> {
    let start = *at;
    *at = start
        .checked_add(length)
        .filter(|&next| next <= end)
        .ok_or(ModelError::Length)?;
    Ok(start..*at)
}

impl Table {
    async fn block(
        self,
        window: &mut Window<'_, impl ReadAt>,
        block: usize,
        control: ReadControl<'_>,
    ) -> Result<Range<usize>, Error> {
        let bytes = read_index::<6, _>(window, self.directory + block * 3, control).await?;
        self.decode_block(&bytes)
    }

    fn decode_block(self, bytes: &[u8]) -> Result<Range<usize>, Error> {
        let start = u24(bytes, 0).ok_or(ModelError::Length)?;
        let end = u24(bytes, 3).ok_or(ModelError::Length)?;
        if start > end || end > self.end - self.data {
            return Err(ModelError::String.into());
        }
        Ok(self.data + start..self.data + end)
    }
    fn record_len(
        block: &Range<usize>,
        prior: usize,
        prefix: usize,
        tail: usize,
    ) -> Result<usize, ModelError> {
        let len = prefix + tail;
        if prefix > prior || tail == 0 || len > TEXT || block.len() < 2 + tail {
            return Err(ModelError::String);
        }
        Ok(len)
    }

    async fn find(
        self,
        window: &mut Window<'_, impl ReadAt>,
        key: &[u8],
        out: &mut [u8; TEXT],
        control: ReadControl<'_>,
    ) -> Result<(Option<usize>, bool), Error> {
        let mut find = Find::new(self);
        window
            .access(|window, cx| find.poll(cx, self, window, key, out, control))
            .await
    }
}
impl Layer {
    fn check_end(end: u16, previous: u16, count: u16) -> Result<u16, ModelError> {
        if end <= previous || end > count {
            return Err(ModelError::Order);
        }
        Ok(end)
    }

    fn check_row(&self, surface: usize, row: Analysis) -> Result<(), ModelError> {
        if surface >= self.surfaces.count
            || row.left == 0
            || row.right == 0
            || row.left >= self.classes
            || row.right >= self.classes
        {
            return Err(ModelError::Context);
        }
        Ok(())
    }

    async fn row(
        &self,
        window: &mut Window<'_, impl ReadAt>,
        id: u16,
        control: ReadControl<'_>,
    ) -> Result<(usize, Analysis), Error> {
        let stride = Compact::stride(self.widths);
        let bit = stride * usize::from(id);
        let shift = bit % 8;
        let mut raw = [0; 7];
        window
            .read_exact_at(
                self.rows + bit / 8,
                &mut raw[..(shift + stride).div_ceil(8)],
                control,
            )
            .await?;
        let (surface, row) = decode_row(&raw, shift, self.widths, self.base, self.scale)
            .ok_or(ModelError::Length)?;
        self.check_row(surface, row)?;
        Ok((surface, row))
    }

    async fn prefix_ids(
        &self,
        window: &mut Window<'_, impl ReadAt>,
        reading: &str,
        scratch: &mut Scratch,
        control: ReadControl<'_>,
    ) -> Result<(Range<u32>, bool), Error> {
        window.check(control)?;
        let Some(len) = encode(&self.common[..self.common_len], reading, &mut scratch.key) else {
            return Ok((0..0, false));
        };
        let (key, extends) = self
            .readings
            .find(window, &scratch.key[..len], &mut scratch.text, control)
            .await?;
        let Some(key) = key else {
            return Ok((0..0, extends));
        };
        let mut raw = [0; 4];
        let (offset, start) = if key == 0 {
            (self.ends, 2)
        } else {
            (self.ends + (key - 1) * 2, 0)
        };
        window
            .read_exact_at(offset, &mut raw[start..], control)
            .await?;
        let start = u16::from_le_bytes([raw[0], raw[1]]);
        let end = u16::from_le_bytes([raw[2], raw[3]]);
        Ok((u32::from(start)..u32::from(end), extends))
    }

    async fn surface(
        &self,
        window: &mut Window<'_, impl ReadAt>,
        id: u32,
        scratch: &mut Scratch,
        destination: &mut [u8],
        control: ReadControl<'_>,
    ) -> Result<Option<usize>, Error> {
        window.check(control)?;
        if id >= u32::from(self.count) {
            return Ok(None);
        }
        let (surface, _) = self.row(window, id as u16, control).await?;
        let mut block = self
            .surfaces
            .block(window, surface / RESTART, control)
            .await?;
        let mut len = 0;
        let mut left = surface % RESTART + 1;
        let mut record = Record::default();
        window
            .access(|window, cx| {
                while left != 0 {
                    len = core::task::ready!(record.poll(
                        cx,
                        window,
                        &mut block,
                        &mut scratch.text,
                        len,
                        control
                    ))?;
                    left -= 1;
                }
                core::task::Poll::Ready(Ok::<(), Error>(()))
            })
            .await?;
        let (mut written, mut short) = (0, false);
        let decoded = decode(
            &self.common[..self.common_len],
            &scratch.text[..len],
            true,
            |c| {
                let width = c.len_utf8();
                let Some(place) = destination.get_mut(written..written + width) else {
                    short = true;
                    return None;
                };
                c.encode_utf8(place);
                written += width;
                Some(())
            },
        );
        if decoded.is_none() && !short {
            return Err(ModelError::String.into());
        }
        Ok(decoded.map(|()| written))
    }
}
