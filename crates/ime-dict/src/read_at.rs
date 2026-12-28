//! Positional media reads and caller-owned cache windows.

use core::future::poll_fn;
use core::task::{Context, Poll};

/// Identity and length of the current immutable byte image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Media {
    /// Exact byte length.
    pub len: usize,
    /// Changes on replacement, modification or remount. Never reuse a generation
    /// while a reader of this source can still exist.
    pub generation: u64,
}

/// Failure of a positional read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadError {
    /// Transport or storage error.
    Io,
    /// The requested range is beyond the end of the image.
    OutOfBounds,
    /// The backend returned zero progress or an invalid byte count.
    Incomplete,
    /// The byte image was withdrawn or replaced.
    MediaChanged,
    /// The operation was explicitly cancelled.
    Cancelled,
    /// The operation reached its deadline.
    TimedOut,
    /// A supplied cache or destination is too small.
    Capacity,
}

/// One outstanding positional request, suitable for a synchronous XIP image
/// or for a VFS that completes through an interrupt, event or scheduler step.
pub trait ReadAt {
    /// Current media identity. Return `MediaChanged` when withdrawn.
    fn media(&self) -> Result<Media, ReadError>;

    /// Start or poll a read. `Ready(Ok(n))` initializes the first `n` bytes
    /// and ends this request. Partial positive progress is allowed. On
    /// `Pending`, arrange for another poll and retain only backend-owned
    /// request state. A later poll supplies the same offset, generation and
    /// length, but the destination address may differ.
    fn poll_read(
        &mut self,
        cx: &mut Context<'_>,
        media: Media,
        offset: usize,
        out: &mut [u8],
    ) -> Poll<Result<usize, ReadError>>;

    /// Invalidate the outstanding request. A late completion must be discarded.
    fn cancel_read(&mut self);
}

/// An immutable byte image. The same backend accepts ordinary slices and
/// Flash XIP slices. The board owns mapping, address validation and
/// coordination with flash erase/program operations for the borrow duration.
#[derive(Debug, Clone, Copy)]
pub struct SliceSource<'a>(&'a [u8]);

impl<'a> SliceSource<'a> {
    /// Wraps an existing slice, including a linker-mapped XIP asset.
    pub const fn new(bytes: &'a [u8]) -> Self {
        Self(bytes)
    }
}

impl ReadAt for SliceSource<'_> {
    fn media(&self) -> Result<Media, ReadError> {
        Ok(Media {
            len: self.0.len(),
            generation: 0,
        })
    }

    fn poll_read(
        &mut self,
        _: &mut Context<'_>,
        media: Media,
        offset: usize,
        out: &mut [u8],
    ) -> Poll<Result<usize, ReadError>> {
        if self.media()? != media {
            return Poll::Ready(Err(ReadError::MediaChanged));
        }
        let bytes = offset
            .checked_add(out.len())
            .and_then(|end| self.0.get(offset..end))
            .ok_or(ReadError::OutOfBounds)?;
        out.copy_from_slice(bytes);
        Poll::Ready(Ok(out.len()))
    }

    fn cancel_read(&mut self) {}
}

/// An immutable LIDC image stored in consecutive pieces, such as separate
/// Flash XIP sections. Logical offsets and CRC coverage span every piece.
#[derive(Debug, Clone, Copy)]
pub struct SplitSource<'a> {
    pieces: &'a [&'a [u8]],
    media: Media,
}

impl<'a> SplitSource<'a> {
    /// Concatenates the supplied pieces logically in their given order.
    pub fn new(pieces: &'a [&'a [u8]]) -> Result<Self, ReadError> {
        let len = pieces.iter().try_fold(0usize, |total, piece| {
            total.checked_add(piece.len()).ok_or(ReadError::OutOfBounds)
        })?;
        Ok(Self {
            pieces,
            media: Media { len, generation: 0 },
        })
    }
}

impl ReadAt for SplitSource<'_> {
    fn media(&self) -> Result<Media, ReadError> {
        Ok(self.media)
    }

    fn poll_read(
        &mut self,
        _: &mut Context<'_>,
        media: Media,
        mut offset: usize,
        out: &mut [u8],
    ) -> Poll<Result<usize, ReadError>> {
        if media != self.media {
            return Poll::Ready(Err(ReadError::MediaChanged));
        }
        if offset
            .checked_add(out.len())
            .is_none_or(|end| end > media.len)
        {
            return Poll::Ready(Err(ReadError::OutOfBounds));
        }
        for piece in self.pieces {
            if offset < piece.len() {
                let n = out.len().min(piece.len() - offset);
                out[..n].copy_from_slice(&piece[offset..offset + n]);
                return Poll::Ready(Ok(n));
            }
            offset -= piece.len();
        }
        Poll::Ready(Ok(0))
    }

    fn cancel_read(&mut self) {}
}

/// An operation's optional clock deadline and external cancellation signal.
/// The runtime must repoll a pending operation on deadline or cancellation.
#[derive(Clone, Copy, Default)]
pub struct ReadControl<'a> {
    /// Absolute deadline paired with a monotonic clock in the same units.
    pub deadline: Option<(u64, &'a dyn Fn() -> u64)>,
    /// Returns true once the operation is cancelled.
    pub cancelled: Option<&'a dyn Fn() -> bool>,
}

impl ReadControl<'_> {
    /// Checks cancellation first, followed by the deadline.
    pub fn check(self) -> Result<(), ReadError> {
        if self.cancelled.is_some_and(|check| check()) {
            return Err(ReadError::Cancelled);
        }
        if self.deadline.is_some_and(|(limit, now)| now() >= limit) {
            return Err(ReadError::TimedOut);
        }
        Ok(())
    }
}

struct Fill {
    start: usize,
    done: usize,
    text: bool,
}

struct Request<'w, 'a, S: ReadAt>(&'w mut Window<'a, S>);

impl<S: ReadAt> Drop for Request<'_, '_, S> {
    fn drop(&mut self) {
        self.0.cancel_pending();
    }
}

/// Positioned reads through aligned, caller-owned windows. Metadata and
/// storage are bounded independently of media size.
pub struct Window<'a, S> {
    source: S,
    media: Media,
    index: Cache<'a>,
    pool: Option<Cache<'a>>,
    stale: bool,
    pending: Option<Fill>,
    #[cfg(feature = "window-metrics")]
    metrics: WindowMetrics,
}

/// Logical chunk requests by access type. Transport reads and bytes are
/// counted by the storage backend, since one fill may take several requests.
#[cfg(feature = "window-metrics")]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct WindowMetrics {
    /// Cached index chunks served.
    pub index_hits: u32,
    /// Index chunks requiring a fill.
    pub index_misses: u32,
    /// Cached text chunks served.
    pub text_hits: u32,
    /// Text chunks requiring a fill.
    pub text_misses: u32,
}

struct Cache<'a> {
    bytes: &'a mut [u8],
    start: usize,
    valid: usize,
}

impl<'a> Cache<'a> {
    fn new(bytes: &'a mut [u8]) -> Result<Self, ReadError> {
        if bytes.is_empty() {
            return Err(ReadError::Capacity);
        }
        Ok(Self {
            bytes,
            start: 0,
            valid: 0,
        })
    }
}

impl<'a, S: ReadAt> Window<'a, S> {
    /// Pins the source generation for the life of this reader.
    pub fn new(source: S, bytes: &'a mut [u8]) -> Result<Self, ReadError> {
        Self::with_pool(source, bytes, None)
    }

    /// Pins a generation with optional independent storage for text reads.
    pub fn with_pool(
        source: S,
        bytes: &'a mut [u8],
        pool: Option<&'a mut [u8]>,
    ) -> Result<Self, ReadError> {
        let index = Cache::new(bytes)?;
        let pool = pool.map(Cache::new).transpose()?;
        let media = source.media()?;
        Ok(Self {
            source,
            media,
            index,
            pool,
            stale: false,
            pending: None,
            #[cfg(feature = "window-metrics")]
            metrics: WindowMetrics::default(),
        })
    }

    /// The byte image pinned by this reader.
    pub const fn media(&self) -> Media {
        self.media
    }

    /// Takes and resets the current logical window counters.
    #[cfg(feature = "window-metrics")]
    pub fn take_metrics(&mut self) -> WindowMetrics {
        core::mem::take(&mut self.metrics)
    }

    /// Checks an operation and invalidates cached bytes on generation loss.
    pub fn check(&mut self, control: ReadControl<'_>) -> Result<(), ReadError> {
        if self.stale {
            return Err(ReadError::MediaChanged);
        }
        match self.source.media() {
            Ok(media) if media == self.media => control.check(),
            Ok(_) | Err(ReadError::MediaChanged) => {
                self.stale = true;
                self.index.valid = 0;
                if let Some(pool) = &mut self.pool {
                    pool.valid = 0;
                }
                Err(ReadError::MediaChanged)
            }
            Err(error) => Err(error),
        }
    }

    /// Returns the remainder of the aligned index window starting at offset.
    pub async fn chunk(
        &mut self,
        offset: usize,
        control: ReadControl<'_>,
    ) -> Result<&[u8], ReadError> {
        self.chunk_in(offset, false, control).await
    }

    /// Returns the remainder of the aligned window for the requested access type.
    pub async fn chunk_in(
        &mut self,
        offset: usize,
        text: bool,
        control: ReadControl<'_>,
    ) -> Result<&[u8], ReadError> {
        {
            let request = Request(self);
            poll_fn(|cx| request.0.poll_access(cx, offset, text, control)).await?;
        }
        let cache = self.cache(text);
        Ok(&cache.bytes[offset - cache.start..cache.valid])
    }

    /// The bytes a window holds now, with their offset. Empty while it is
    /// being filled and once the image was found withdrawn.
    pub fn loaded(&self, text: bool) -> (usize, &[u8]) {
        let cache = self.cache(text);
        (cache.start, &cache.bytes[..cache.valid])
    }

    fn cache(&self, text: bool) -> &Cache<'a> {
        if text {
            self.pool.as_ref().unwrap_or(&self.index)
        } else {
            &self.index
        }
    }

    #[inline(always)]
    fn record_access(&mut self, _text: bool, _miss: bool) {
        #[cfg(feature = "window-metrics")]
        {
            let count = match (_text, _miss) {
                (false, false) => &mut self.metrics.index_hits,
                (false, true) => &mut self.metrics.index_misses,
                (true, false) => &mut self.metrics.text_hits,
                (true, true) => &mut self.metrics.text_misses,
            };
            *count = count.saturating_add(1);
        }
    }

    fn poll_access(
        &mut self,
        cx: &mut Context<'_>,
        offset: usize,
        text: bool,
        control: ReadControl<'_>,
    ) -> Poll<Result<(), ReadError>> {
        self.check(control)?;
        if offset >= self.media.len {
            return Poll::Ready(Err(ReadError::OutOfBounds));
        }
        let cache = self.cache(text);
        let miss = offset < cache.start || offset - cache.start >= cache.valid;
        if !miss && self.pending.is_some() {
            return Poll::Ready(Err(ReadError::Io));
        }
        if self.pending.is_none() {
            self.record_access(text, miss);
        }
        if miss {
            self.poll_fill(cx, offset, text, control)
        } else {
            Poll::Ready(Ok(()))
        }
    }

    /// Polls one window access. After Pending, use the same offset and text
    /// flag on the next poll, or explicitly cancel the outstanding request.
    pub fn poll_chunk_in(
        &mut self,
        cx: &mut Context<'_>,
        offset: usize,
        text: bool,
        control: ReadControl<'_>,
    ) -> Poll<Result<&[u8], ReadError>> {
        match self.poll_access(cx, offset, text, control) {
            Poll::Ready(Ok(())) => {
                let cache = self.cache(text);
                Poll::Ready(Ok(&cache.bytes[offset - cache.start..cache.valid]))
            }
            Poll::Ready(Err(error)) => {
                self.cancel_pending();
                Poll::Ready(Err(error))
            }
            Poll::Pending => Poll::Pending,
        }
    }

    #[inline(never)]
    fn poll_fill(
        &mut self,
        cx: &mut Context<'_>,
        offset: usize,
        text: bool,
        control: ReadControl<'_>,
    ) -> Poll<Result<(), ReadError>> {
        let cache = match self.pool.as_mut() {
            Some(pool) if text => pool,
            _ => &mut self.index,
        };
        let start = offset - offset % cache.bytes.len();
        let count = cache.bytes.len().min(self.media.len - start);
        cache.valid = 0;
        let mut done = match &self.pending {
            Some(fill) => {
                if fill.start != start || fill.text != text {
                    return Poll::Ready(Err(ReadError::Io));
                }
                fill.done
            }
            None => 0,
        };
        while done < count {
            control.check()?;
            self.stale |= !same_media(self.source.media(), self.media)?;
            if self.stale {
                return Poll::Ready(Err(ReadError::MediaChanged));
            }
            let result =
                self.source
                    .poll_read(cx, self.media, start + done, &mut cache.bytes[done..count]);
            match result {
                Poll::Pending => {
                    self.pending = Some(Fill { start, done, text });
                    return Poll::Pending;
                }
                Poll::Ready(result) => {
                    self.pending = None;
                    match result {
                        Ok(n) if (1..=count - done).contains(&n) => done += n,
                        Ok(_) => return Poll::Ready(Err(ReadError::Incomplete)),
                        Err(error) => {
                            self.stale |= error == ReadError::MediaChanged;
                            return Poll::Ready(Err(error));
                        }
                    }
                }
            }
        }
        self.stale |= !same_media(self.source.media(), self.media)?;
        if self.stale {
            return Poll::Ready(Err(ReadError::MediaChanged));
        }
        control.check()?;
        cache.start = start;
        cache.valid = count;
        Poll::Ready(Ok(()))
    }

    /// Cancels an in-flight manual window access without publishing its bytes.
    pub fn cancel_pending(&mut self) {
        if self.pending.take().is_some() {
            self.source.cancel_read();
        }
    }

    /// Drives a fixed-state reader and cancels its transport READ if dropped.
    pub async fn access<T>(
        &mut self,
        mut poll: impl FnMut(&mut Self, &mut Context<'_>) -> Poll<T>,
    ) -> T {
        let request = Request(self);
        poll_fn(|cx| poll(request.0, cx)).await
    }

    /// Fills `out` from an absolute offset, crossing windows as needed.
    /// On error the destination may contain a prefix and must be discarded.
    /// A partially filled cache window is never exposed or reused.
    pub async fn read_exact_at(
        &mut self,
        offset: usize,
        out: &mut [u8],
        control: ReadControl<'_>,
    ) -> Result<(), ReadError> {
        self.read_exact_in(offset, out, false, control).await
    }

    /// Fills a destination using the text window when requested and configured.
    pub async fn read_exact_in(
        &mut self,
        offset: usize,
        out: &mut [u8],
        text: bool,
        control: ReadControl<'_>,
    ) -> Result<(), ReadError> {
        let request = Request(self);
        let mut done = 0;
        poll_fn(|cx| {
            request
                .0
                .poll_exact_in(cx, offset, out, text, &mut done, control)
        })
        .await
    }

    /// Polls an exact read. Initialize progress to zero and preserve it,
    /// the request parameters and the destination contents while pending.
    /// Reset progress before starting another exact read.
    pub fn poll_exact_in(
        &mut self,
        cx: &mut Context<'_>,
        offset: usize,
        out: &mut [u8],
        text: bool,
        done: &mut usize,
        control: ReadControl<'_>,
    ) -> Poll<Result<(), ReadError>> {
        if *done > out.len()
            || offset
                .checked_add(out.len())
                .is_none_or(|end| end > self.media.len)
        {
            let checked = self.check(control);
            self.cancel_pending();
            checked?;
            return Poll::Ready(Err(ReadError::OutOfBounds));
        }
        while *done < out.len() {
            let at = offset + *done;
            let chunk = core::task::ready!(self.poll_chunk_in(cx, at, text, control))?;
            let n = chunk.len().min(out.len() - *done);
            out[*done..*done + n].copy_from_slice(&chunk[..n]);
            *done += n;
        }
        Poll::Ready(self.check(control))
    }
}

fn same_media(result: Result<Media, ReadError>, pinned: Media) -> Result<bool, ReadError> {
    match result {
        Ok(current) => Ok(current == pinned),
        Err(ReadError::MediaChanged) => Ok(false),
        Err(error) => Err(error),
    }
}
