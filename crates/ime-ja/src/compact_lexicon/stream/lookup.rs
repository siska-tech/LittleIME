use core::task::{Context, Poll, ready};

use super::*;

#[derive(Default)]
pub(super) struct Record {
    phase: RecordPhase,
    done: usize,
    widths: [u8; 2],
}

#[derive(Default)]
enum RecordPhase {
    #[default]
    Start,
    Header,
    Tail,
}

impl Record {
    pub(super) fn poll(
        &mut self,
        cx: &mut Context<'_>,
        window: &mut Window<'_, impl ReadAt>,
        block: &mut Range<usize>,
        out: &mut [u8; TEXT],
        prior: usize,
        control: ReadControl<'_>,
    ) -> Poll<Result<usize, Error>> {
        if block.len() < 2 {
            return Poll::Ready(Err(ModelError::String.into()));
        }
        if matches!(self.phase, RecordPhase::Start) {
            let chunk = ready!(window.poll_chunk_in(cx, block.start, true, control))?;
            if let Some(header) = chunk.get(..2) {
                self.widths.copy_from_slice(header);
                let [prefix, tail] = self.widths.map(usize::from);
                let len = Table::record_len(block, prior, prefix, tail)?;
                if let Some(bytes) = chunk.get(2..2 + tail) {
                    out[prefix..len].copy_from_slice(bytes);
                    block.start += 2 + tail;
                    return Poll::Ready(Ok(len));
                }
                self.phase = RecordPhase::Tail;
            } else {
                self.phase = RecordPhase::Header;
            }
        }
        if matches!(self.phase, RecordPhase::Header) {
            ready!(window.poll_exact_in(
                cx,
                block.start,
                &mut self.widths,
                true,
                &mut self.done,
                control
            ))?;
            self.done = 0;
            self.phase = RecordPhase::Tail;
        }
        let [prefix, tail] = self.widths.map(usize::from);
        let len = Table::record_len(block, prior, prefix, tail)?;
        ready!(window.poll_exact_in(
            cx,
            block.start + 2,
            &mut out[prefix..len],
            true,
            &mut self.done,
            control
        ))?;
        block.start += 2 + tail;
        self.done = 0;
        self.phase = RecordPhase::Start;
        Poll::Ready(Ok(len))
    }
}

#[derive(Clone, Copy)]
enum FindPhase {
    Probe,
    ProbeHead,
    Lower,
    LowerRecord,
}

pub(super) struct Find {
    phase: FindPhase,
    low: usize,
    high: usize,
    upper_extends: bool,
    block: Range<usize>,
    id: usize,
    length: usize,
    done: usize,
    directory: [u8; 6],
    record: Record,
}

impl Find {
    pub(super) fn new(table: Table) -> Self {
        Self {
            phase: FindPhase::Probe,
            low: 0,
            high: table.count.div_ceil(RESTART),
            upper_extends: false,
            block: 0..0,
            id: 0,
            length: 0,
            done: 0,
            directory: [0; 6],
            record: Record::default(),
        }
    }

    #[inline(never)]
    pub(super) fn poll(
        &mut self,
        cx: &mut Context<'_>,
        table: Table,
        window: &mut Window<'_, impl ReadAt>,
        key: &[u8],
        out: &mut [u8; TEXT],
        control: ReadControl<'_>,
    ) -> Poll<Result<(Option<usize>, bool), Error>> {
        loop {
            match self.phase {
                FindPhase::Probe if self.low == self.high => {
                    if self.low == 0 {
                        return Poll::Ready(Ok((None, self.upper_extends)));
                    }
                    self.phase = FindPhase::Lower;
                }
                FindPhase::Probe | FindPhase::Lower => {
                    let (block, next) = if matches!(self.phase, FindPhase::Probe) {
                        (self.low + (self.high - self.low) / 2, FindPhase::ProbeHead)
                    } else {
                        (self.low - 1, FindPhase::LowerRecord)
                    };
                    ready!(window.poll_exact_in(
                        cx,
                        table.directory + block * 3,
                        &mut self.directory,
                        false,
                        &mut self.done,
                        control
                    ))?;
                    self.done = 0;
                    self.block = table.decode_block(&self.directory)?;
                    self.id = block * RESTART;
                    self.length = 0;
                    self.phase = next;
                }
                FindPhase::ProbeHead | FindPhase::LowerRecord => {
                    self.length = ready!(self.record.poll(
                        cx,
                        window,
                        &mut self.block,
                        out,
                        self.length,
                        control
                    ))?;
                    let value = &out[..self.length];
                    let order = value.cmp(key);
                    if order == Ordering::Equal {
                        return Poll::Ready(Ok((Some(self.id), true)));
                    }
                    if matches!(self.phase, FindPhase::ProbeHead) {
                        let block = self.id / RESTART;
                        if order == Ordering::Less {
                            self.low = block + 1;
                        } else {
                            self.high = block;
                            self.upper_extends = value.starts_with(key);
                        }
                        self.phase = FindPhase::Probe;
                    } else {
                        if order == Ordering::Greater {
                            return Poll::Ready(Ok((None, value.starts_with(key))));
                        }
                        self.id += 1;
                        if self.id % RESTART == 0 || self.id == table.count {
                            return Poll::Ready(Ok((None, self.upper_extends)));
                        }
                    }
                }
            }
        }
    }
}
