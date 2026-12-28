//! Bounded reader for a validated LIDC v1 byte image.

use core::cmp::Ordering;
use core::str::from_utf8;

use crate::crc::crc32_with_init;
use crate::format::{Header, ENTRY_LEN, HEADER_LEN, MAX_STRING_LEN, OFF_CRC, POS_RECORD_LEN};
use crate::read_at::{ReadAt, ReadControl, ReadError, Window};
use crate::{DictError, Entry, MAX_HITS};

/// Dictionary format or media failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamError {
    /// The image does not conform to LIDC v1.
    Format(DictError),
    /// The image could not be read.
    Read(ReadError),
}

impl From<DictError> for StreamError {
    fn from(error: DictError) -> Self {
        Self::Format(error)
    }
}

impl From<ReadError> for StreamError {
    fn from(error: ReadError) -> Self {
        Self::Read(error)
    }
}

struct Record {
    reading: (usize, usize),
    surface: (usize, usize),
    entry: Entry,
}

/// A validated dictionary over an immutable source generation.
pub struct StreamDict<'a, S> {
    window: Window<'a, S>,
    header: Header,
    pos_count: u16,
}

impl<'a, S: ReadAt> StreamDict<'a, S> {
    /// Validates the whole image in bounded pieces before allowing lookups.
    /// Validation can suspend between reads. Dropping this future abandons
    /// the open and invalidates any outstanding backend request.
    pub async fn open(
        source: S,
        cache: &'a mut [u8],
        control: ReadControl<'_>,
    ) -> Result<Self, StreamError> {
        Self::open_with_windows(source, cache, None, control).await
    }

    /// Validates with an optional separate text-pool window. It isolates
    /// sequential index accesses from random reading and surface accesses.
    pub async fn open_with_windows(
        source: S,
        index_cache: &'a mut [u8],
        pool_cache: Option<&'a mut [u8]>,
        control: ReadControl<'_>,
    ) -> Result<Self, StreamError> {
        let mut window = Window::with_pool(source, index_cache, pool_cache)?;
        let header = Self::verify_image(&mut window, control).await?;
        let mut count = [0; 2];
        window
            .read_exact_at(header.pos_off as usize, &mut count, control)
            .await?;
        let pos_count = u16::from_le_bytes(count);
        header.validate_pos_count(pos_count)?;
        let mut dict = Self {
            window,
            header,
            pos_count,
        };
        dict.validate_strings(control).await?;
        dict.check(control)?;
        Ok(dict)
    }

    async fn verify_image(
        window: &mut Window<'_, S>,
        control: ReadControl<'_>,
    ) -> Result<Header, StreamError> {
        let total = window.media().len;
        if total < HEADER_LEN {
            return Err(DictError::TooShort.into());
        }
        let mut raw = [0; HEADER_LEN];
        window.read_exact_at(0, &mut raw, control).await?;
        let header = Header::parse(&raw)?;
        header.validate_length(total)?;

        let mut crc = crc32_with_init(0xffff_ffff, &raw[..OFF_CRC]);
        crc = crc32_with_init(crc, &[0; 4]);
        let mut offset = HEADER_LEN;
        while offset < total {
            let bytes = window.chunk(offset, control).await?;
            crc = crc32_with_init(crc, bytes);
            offset += bytes.len();
        }
        if !crc != header.crc {
            return Err(DictError::CrcMismatch.into());
        }
        header.validate_sections()?;

        Ok(header)
    }

    /// Header of the validated image.
    pub const fn header(&self) -> Header {
        self.header
    }

    /// Number of POS labels.
    pub const fn pos_count(&self) -> u16 {
        self.pos_count
    }

    /// Verifies that the operation and validated media are still current.
    pub fn check(&mut self, control: ReadControl<'_>) -> Result<(), StreamError> {
        Ok(self.window.check(control)?)
    }

    async fn record(
        &mut self,
        index: u32,
        control: ReadControl<'_>,
    ) -> Result<Record, StreamError> {
        if index >= self.header.entry_count {
            return Err(DictError::BadEntry.into());
        }
        let offset = self.header.index_off as usize + index as usize * ENTRY_LEN;
        let mut raw = [0; ENTRY_LEN];
        self.window.read_exact_at(offset, &mut raw, control).await?;
        let reading = self.string_range(word(&raw[..4]), raw[8] as usize);
        let surface = self.string_range(word(&raw[4..8]), raw[9] as usize);
        let pos = u16::from_le_bytes([raw[12], raw[13]]);
        if raw[8] == 0 || raw[9] == 0 || pos >= self.pos_count {
            return Err(DictError::BadEntry.into());
        }
        Ok(Record {
            reading: reading.ok_or(DictError::BadEntry)?,
            surface: surface.ok_or(DictError::BadEntry)?,
            entry: Entry {
                index,
                pos,
                freq: u16::from_le_bytes([raw[10], raw[11]]),
                flags: raw[14],
            },
        })
    }

    fn string_range(&self, offset: u32, len: usize) -> Option<(usize, usize)> {
        if u64::from(offset) + len as u64 > u64::from(self.header.pool_len) {
            return None;
        }
        Some((self.header.pool_off as usize + offset as usize, len))
    }

    async fn pos_range(
        &mut self,
        pos: u16,
        control: ReadControl<'_>,
    ) -> Result<(usize, usize), StreamError> {
        if pos >= self.pos_count {
            return Err(DictError::BadSection.into());
        }
        let offset = self.header.pos_off as usize + 2 + usize::from(pos) * POS_RECORD_LEN;
        let mut raw = [0; 6];
        self.window.read_exact_at(offset, &mut raw, control).await?;
        let len = u16::from_le_bytes([raw[4], raw[5]]) as usize;
        Ok(self
            .string_range(word(&raw[..4]), len)
            .ok_or(DictError::BadSection)?)
    }

    async fn text<'b>(
        &mut self,
        (offset, len): (usize, usize),
        out: &'b mut [u8],
        control: ReadControl<'_>,
    ) -> Result<&'b str, StreamError> {
        let out = out.get_mut(..len).ok_or(ReadError::Capacity)?;
        self.window
            .read_exact_in(offset, out, true, control)
            .await?;
        Ok(from_utf8(out).map_err(|_| DictError::MalformedString)?)
    }

    async fn validate_strings(&mut self, control: ReadControl<'_>) -> Result<(), StreamError> {
        let mut buffers = [[0; MAX_STRING_LEN]; 2];
        let bytes = &mut buffers[0];
        for p in 0..self.pos_count {
            let (mut offset, mut remaining) = self.pos_range(p, control).await?;
            // POS names have a u16 length. Retry an incomplete trailing code
            // point with the next chunk, keeping memory bounded.
            while remaining != 0 {
                let n = remaining.min(bytes.len());
                self.window
                    .read_exact_in(offset, &mut bytes[..n], true, control)
                    .await?;
                let used = match from_utf8(&bytes[..n]) {
                    Ok(_) => n,
                    Err(error) if error.error_len().is_none() && n < remaining => {
                        error.valid_up_to()
                    }
                    Err(_) => return Err(DictError::MalformedString.into()),
                };
                offset += used;
                remaining -= used;
            }
        }

        let mut previous_len = 0;
        for index in 0..self.header.entry_count {
            let record = self.record(index, control).await?;
            let [first, second] = &mut buffers;
            let (current, previous) = if index % 2 == 0 {
                (first, second)
            } else {
                (second, first)
            };
            let reading = self
                .text(record.reading, current, control)
                .await?
                .as_bytes();
            if &previous[..previous_len] > reading {
                return Err(DictError::Unsorted.into());
            }
            previous_len = reading.len();
            self.text(record.surface, previous, control).await?;
        }
        Ok(())
    }

    /// Returns one entry's metadata.
    pub async fn entry(
        &mut self,
        index: u32,
        control: ReadControl<'_>,
    ) -> Result<Entry, StreamError> {
        Ok(self.record(index, control).await?.entry)
    }

    /// Copies a reading into caller storage. Discard scratch contents on error.
    pub async fn reading<'b>(
        &mut self,
        index: u32,
        out: &'b mut [u8],
        control: ReadControl<'_>,
    ) -> Result<&'b str, StreamError> {
        let record = self.record(index, control).await?;
        self.text(record.reading, out, control).await
    }

    /// Copies a surface into caller storage. Discard scratch contents on error.
    pub async fn surface<'b>(
        &mut self,
        index: u32,
        out: &'b mut [u8],
        control: ReadControl<'_>,
    ) -> Result<&'b str, StreamError> {
        let record = self.record(index, control).await?;
        self.text(record.surface, out, control).await
    }

    /// Copies a POS name into caller storage. Discard scratch contents on error.
    pub async fn pos_name<'b>(
        &mut self,
        pos: u16,
        out: &'b mut [u8],
        control: ReadControl<'_>,
    ) -> Result<&'b str, StreamError> {
        let range = self.pos_range(pos, control).await?;
        self.text(range, out, control).await
    }

    /// Returns up to `MAX_HITS` exact match indices in slice-reader order.
    pub async fn lookup_exact(
        &mut self,
        key: &[u8],
        out: &mut [u32; MAX_HITS],
        control: ReadControl<'_>,
    ) -> Result<usize, StreamError> {
        self.lookup_indices(key, out, false, control).await
    }

    /// Returns exact matches as (frequency, index), along with an upper
    /// bound in bytes for any matching proper prefix. The bound is useful
    /// on a miss and may lie inside a UTF-8 scalar.
    pub async fn lookup_exact_with_prefix_hint(
        &mut self,
        key: &[u8],
        out: &mut [(u16, u32); MAX_HITS],
        control: ReadControl<'_>,
    ) -> Result<(usize, usize), StreamError> {
        self.lookup(key, out, &mut [0; MAX_STRING_LEN], false, control)
            .await
    }

    /// Weighted exact matches and prefix bound, using caller-owned I/O scratch.
    pub async fn lookup_exact_with_scratch(
        &mut self,
        key: &[u8],
        out: &mut [(u16, u32); MAX_HITS],
        bytes: &mut [u8; MAX_STRING_LEN],
        control: ReadControl<'_>,
    ) -> Result<(usize, usize), StreamError> {
        self.lookup(key, out, bytes, false, control).await
    }

    /// Returns up to `MAX_HITS` prefix match indices in slice-reader order.
    pub async fn lookup_prefix(
        &mut self,
        key: &[u8],
        out: &mut [u32; MAX_HITS],
        control: ReadControl<'_>,
    ) -> Result<usize, StreamError> {
        self.lookup_indices(key, out, true, control).await
    }

    async fn lookup_indices(
        &mut self,
        key: &[u8],
        out: &mut [u32; MAX_HITS],
        prefix: bool,
        control: ReadControl<'_>,
    ) -> Result<usize, StreamError> {
        let mut hits = [(0, 0); MAX_HITS];
        let (count, _) = self
            .lookup(key, &mut hits, &mut [0; MAX_STRING_LEN], prefix, control)
            .await?;
        for (slot, &(_, index)) in out.iter_mut().zip(&hits[..count]) {
            *slot = index;
        }
        Ok(count)
    }

    async fn lookup(
        &mut self,
        key: &[u8],
        out: &mut [(u16, u32); MAX_HITS],
        bytes: &mut [u8; MAX_STRING_LEN],
        prefix: bool,
        control: ReadControl<'_>,
    ) -> Result<(usize, usize), StreamError> {
        let mut lo = 0;
        let mut hi = self.header.entry_count;
        let mut shorter = 0;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let reading = self.reading(mid, bytes, control).await?;
            match reading.as_bytes().cmp(key) {
                Ordering::Less => {
                    lo = mid + 1;
                    // The last smaller reading is the predecessor. A matching
                    // proper prefix cannot sort between it and the needle.
                    if !prefix {
                        shorter = reading
                            .bytes()
                            .zip(key)
                            .take_while(|(a, b)| a == *b)
                            .count();
                    }
                }
                _ => hi = mid,
            }
        }
        let mut n = 0;
        while n < MAX_HITS && lo < self.header.entry_count {
            let record = self.record(lo, control).await?;
            let reading = self.text(record.reading, bytes, control).await?.as_bytes();
            if !(reading == key || (prefix && reading.starts_with(key))) {
                break;
            }
            out[n] = (record.entry.freq, lo);
            n += 1;
            lo += 1;
        }
        self.check(control)?;
        Ok((n, shorter))
    }
}

fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}
