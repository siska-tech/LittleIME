use core::cell::Cell;
use core::future::Future;
use core::task::{Context, Poll, Waker};

use ime_core::{Error, InputAction, InputMode, SessionState};
use ime_dict::read_at::{Media, ReadAt, ReadControl, ReadError, SliceSource, SplitSource, Window};
use ime_dict::stream::{StreamDict, StreamError};
use ime_dict::{Dict, DictError};
use ime_ja::session::{InputState, Session, StreamSession, StreamSessionError};

fn run<F: Future>(future: F) -> F::Output {
    let mut future = core::pin::pin!(future);
    let mut cx = Context::from_waker(Waker::noop());
    for _ in 0..200_000 {
        if let Poll::Ready(result) = future.as_mut().poll(&mut cx) {
            return result;
        }
    }
    panic!("future did not finish")
}

#[derive(Default)]
struct Faults {
    generation: Cell<u64>,
    short: Cell<bool>,
    wait: Cell<bool>,
    zero: Cell<bool>,
    absent: Cell<bool>,
    replace_on_read: Cell<bool>,
    aborted: Cell<usize>,
}

struct Source<'a>(&'a [u8], &'a Faults);
impl ReadAt for Source<'_> {
    fn media(&self) -> Result<Media, ReadError> {
        if self.1.absent.get() {
            return Err(ReadError::MediaChanged);
        }
        Ok(Media {
            len: self.0.len(),
            generation: self.1.generation.get(),
        })
    }

    fn poll_read(
        &mut self,
        cx: &mut Context<'_>,
        _: Media,
        at: usize,
        out: &mut [u8],
    ) -> Poll<Result<usize, ReadError>> {
        if self.1.wait.get() {
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        if self.1.zero.get() {
            out.fill(0xba);
            return Poll::Ready(Ok(0));
        }
        let n = if self.1.short.get() {
            7.min(out.len())
        } else {
            out.len()
        };
        out[..n].copy_from_slice(&self.0[at..at + n]);
        if self.1.replace_on_read.replace(false) {
            self.1.generation.set(self.1.generation.get() + 1);
        }
        Poll::Ready(Ok(n))
    }

    fn cancel_read(&mut self) {
        self.1.aborted.set(self.1.aborted.get() + 1);
    }
}

const DICT: &[u8] = include_bytes!("../../../dictionaries/ja-mini.bin");
const DEFAULT: ReadControl<'static> = ReadControl {
    deadline: None,
    cancelled: None,
};

#[test]
fn window_cancel_timeout_partial_and_unplug() {
    let bytes = [42; 400];
    let faults = Faults::default();
    let mut storage = [0; 128];
    let mut reader = Window::new(Source(&bytes, &faults), &mut storage).unwrap();
    let mut out = [0; 250];
    faults.short.set(true);
    run(reader.read_exact_at(90, &mut out, DEFAULT)).unwrap();
    assert_eq!(out, [42; 250]);
    faults.zero.set(true);
    assert_eq!(
        run(reader.read_exact_at(0, &mut out, DEFAULT)),
        Err(ReadError::Incomplete)
    );
    faults.zero.set(false);

    let cancelled = Cell::new(false);
    let check = || cancelled.get();
    let now = Cell::new(0);
    let monotonic = || now.get();
    faults.wait.set(true);
    for is_timeout in [false, true] {
        let mut pending = core::pin::pin!(reader.read_exact_at(
            0,
            &mut out,
            ReadControl {
                deadline: Some((10, &monotonic)),
                cancelled: Some(&check),
            }
        ));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(pending.as_mut().poll(&mut cx).is_pending());
        if is_timeout {
            now.set(10);
        } else {
            cancelled.set(true);
        }
        let expected = if is_timeout {
            ReadError::TimedOut
        } else {
            ReadError::Cancelled
        };
        assert_eq!(pending.as_mut().poll(&mut cx), Poll::Ready(Err(expected)));
        cancelled.set(false);
    }
    assert_eq!(faults.aborted.get(), 2);
    {
        let mut pending = core::pin::pin!(reader.read_exact_at(0, &mut out, DEFAULT));
        assert!(pending
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
    }
    assert_eq!(faults.aborted.get(), 3);
    faults.wait.set(false);
    run(reader.read_exact_at(0, &mut out, DEFAULT)).unwrap();
    assert_eq!(out, [42; 250]);
    faults.absent.set(true);
    assert_eq!(
        run(reader.read_exact_at(200, &mut out[..1], DEFAULT)),
        Err(ReadError::MediaChanged)
    );
    faults.absent.set(false);
    faults.generation.set(1);
    assert_eq!(
        run(reader.read_exact_at(200, &mut out[..1], DEFAULT)),
        Err(ReadError::MediaChanged)
    );
}

#[test]
fn split_validation_matches_slice() {
    let mut cache = [0; 11];
    let mut bytes = DICT.to_vec();
    for n in [0, 10, 47, 48, DICT.len() - 1] {
        let slice = &DICT[..n];
        assert_eq!(
            run(StreamDict::open(
                SliceSource::new(slice),
                &mut cache,
                DEFAULT
            ))
            .err(),
            Dict::open(slice).err().map(StreamError::Format)
        );
    }
    bytes[60] ^= 1;
    assert_eq!(
        run(StreamDict::open(
            SliceSource::new(&bytes),
            &mut cache,
            DEFAULT
        ))
        .err(),
        Some(StreamError::Format(DictError::CrcMismatch))
    );
    let header = ime_dict::format::Header::parse(DICT).unwrap();
    let index = header.index_off as usize;
    let pool = header.pool_off as usize;
    for (at, value) in [
        (index, 255),
        (index + 8, 0),
        (pool, 255),
        (header.pos_off as usize, 0),
    ] {
        bytes.copy_from_slice(DICT);
        bytes[at] = value;
        bytes[44..48].fill(0);
        let crc = ime_dict::crc32(&bytes);
        bytes[44..48].copy_from_slice(&crc.to_le_bytes());
        let slice = Dict::open(&bytes).expect_err("structural error");
        assert_eq!(
            run(StreamDict::open(
                SliceSource::new(&bytes),
                &mut cache,
                DEFAULT
            ))
            .err(),
            Some(StreamError::Format(slice))
        );
    }
    let pieces = [
        &DICT[..1],
        &DICT[1..45],
        &DICT[45..4097],
        &DICT[4097..],
        &[],
    ];
    let reordered = [pieces[0], pieces[1], pieces[3], pieces[2]];
    assert_eq!(
        run(StreamDict::open(
            SplitSource::new(&reordered).unwrap(),
            &mut cache,
            DEFAULT,
        ))
        .err(),
        Some(StreamError::Format(DictError::CrcMismatch)),
    );
    let mut stream = run(StreamDict::open(
        SplitSource::new(&pieces).unwrap(),
        &mut cache,
        DEFAULT,
    ))
    .unwrap();
    let slice = Dict::open(DICT).unwrap();
    let mut out = [0; 255];
    for index in 0..slice.entry_count() {
        assert_eq!(
            Some(run(stream.entry(index, DEFAULT)).unwrap()),
            slice.entry(index)
        );
        assert_eq!(
            Some(run(stream.reading(index, &mut out, DEFAULT)).unwrap()),
            slice.reading(index)
        );
        assert_eq!(
            Some(run(stream.surface(index, &mut out, DEFAULT)).unwrap()),
            slice.surface(index)
        );
    }
    for p in 0..slice.pos_count() {
        assert_eq!(
            Some(run(stream.pos_name(p, &mut out, DEFAULT)).unwrap()),
            slice.pos_name(p)
        );
    }
}

#[test]
fn replaced_media_cannot_complete_a_window() {
    let faults = Faults::default();
    let mut cache = [0; 128];
    let mut reader = Window::new(Source(DICT, &faults), &mut cache).unwrap();
    let mut out = [0; 16];
    faults.replace_on_read.set(true);
    assert_eq!(
        run(reader.read_exact_at(0, &mut out, DEFAULT)),
        Err(ReadError::MediaChanged)
    );
    assert_eq!(out, [0; 16]);
}

#[test]
fn prefix_hint_keeps_all_possible_proper_prefixes() {
    use ime_builder::{build_vec, Entry};
    use ime_dict::MAX_HITS;
    let entries = ["あ", "あお", "あおい", "あか", "あかい", "い", "いう"].map(|key| Entry {
        reading: key.to_owned(),
        surface: key.to_owned(),
        freq: 1,
        pos: String::new(),
    });
    let bytes = build_vec(&entries).unwrap();
    let slice = Dict::open(&bytes).unwrap();
    let mut cache = [0; 19];
    let mut stream = run(StreamDict::open(
        SliceSource::new(&bytes),
        &mut cache,
        DEFAULT,
    ))
    .unwrap();
    let mut slice_hits = [0; MAX_HITS];
    let mut hits = [0; MAX_HITS];
    let mut weighted = [(0, 0); MAX_HITS];
    for key in [
        "",
        "あ",
        "あおい",
        "あおく",
        "あかお",
        "あこ",
        "いく",
        "う",
        "a",
        "😀",
    ] {
        let n = slice.lookup_exact(key.as_bytes(), &mut slice_hits);
        let (count, hint) =
            run(stream.lookup_exact_with_prefix_hint(key.as_bytes(), &mut weighted, DEFAULT))
                .unwrap();
        assert_eq!(n, count);
        assert_eq!(
            run(stream.lookup_exact(key.as_bytes(), &mut hits, DEFAULT)).unwrap(),
            n
        );
        assert_eq!(hits[..n], slice_hits[..n]);
        let n = slice.lookup_prefix(key.as_bytes(), &mut slice_hits);
        assert_eq!(
            run(stream.lookup_prefix(key.as_bytes(), &mut hits, DEFAULT)).unwrap(),
            n
        );
        assert_eq!(hits[..n], slice_hits[..n]);
        for entry in &entries {
            if entry.reading.len() < key.len() && key.starts_with(&entry.reading) {
                assert!(entry.reading.len() <= hint);
            }
        }
    }
}

#[test]
fn all_windows_preserve_candidates_and_commits() {
    let slice = Dict::open(DICT).unwrap();
    let mut storage = [0; 1024];
    for (idx, text) in [
        (128, 0),
        (256, 0),
        (512, 0),
        (1024, 0),
        (64, 64),
        (128, 128),
    ] {
        let (index, rest) = storage.split_at_mut(idx);
        let pool = (text != 0).then_some(&mut rest[..text]);
        let mut reader = run(StreamDict::open_with_windows(
            SliceSource::new(DICT),
            index,
            pool,
            DEFAULT,
        ))
        .unwrap();
        for mode in [InputMode::Hiragana, InputMode::Katakana, InputMode::Direct] {
            for text in [
                "nihon",
                "にほん",
                "にほんごでは",
                "zun",
                "n",
                "かな😀",
                "新聞",
            ] {
                let mut stream = StreamSession::bind(&mut reader, InputState::<256>::new(mode));
                let mut desktop = Session::<256>::new(&slice, mode);
                for action in text.chars().map(InputAction::InsertScalar).chain([
                    InputAction::Convert,
                    InputAction::PreviousCandidate,
                    InputAction::Convert,
                ]) {
                    run(stream.handle(action, DEFAULT)).unwrap();
                    desktop.handle(action).unwrap();
                    assert_eq!(stream.pending(), desktop.pending());
                    assert_eq!(stream.candidates(), desktop.candidates());
                    assert_eq!(stream.selected(), desktop.selected());
                    for i in 0..stream.candidates().len() {
                        let mut bytes = [0; 256];
                        assert_eq!(
                            run(stream.candidate_text(i, &mut bytes, DEFAULT)).unwrap(),
                            desktop.candidate_text(i, &mut ime_core::Utf8Buf::<256>::new())
                        );
                    }
                }
                run(stream.handle(InputAction::Commit, DEFAULT)).unwrap();
                desktop.handle(InputAction::Commit).unwrap();
                assert_eq!(stream.output(), desktop.output());
                assert_eq!(stream.pending(), desktop.pending());
            }
        }
    }
}

#[test]
fn failed_session_io_and_capacity_preserve_preedit() {
    let faults = Faults::default();
    let mut cache = [0; 128];
    let mut reader = run(StreamDict::open(Source(DICT, &faults), &mut cache, DEFAULT)).unwrap();
    let mut stream = StreamSession::bind(&mut reader, InputState::<1>::new(InputMode::Hiragana));
    for c in "nihon".chars() {
        run(stream.handle(InputAction::InsertScalar(c), DEFAULT)).unwrap();
    }
    let before = stream.pending().to_owned();
    let romaji = stream.unsettled_romaji().to_vec();
    faults.zero.set(true);
    assert_eq!(
        run(stream.handle(InputAction::Convert, DEFAULT)),
        Err(StreamSessionError::Dictionary(StreamError::Read(
            ReadError::Incomplete
        )))
    );
    assert_eq!(stream.state(), SessionState::Idle);
    assert_eq!(stream.pending(), before);
    assert_eq!(stream.unsettled_romaji(), romaji);
    faults.zero.set(false);
    run(stream.handle(InputAction::Convert, DEFAULT)).unwrap();
    let before = stream.pending().to_owned();
    assert_eq!(
        run(stream.handle(InputAction::Commit, DEFAULT)),
        Err(StreamSessionError::Input(Error::OutputOverflow))
    );
    assert_eq!(stream.state(), SessionState::Selecting);
    assert_eq!(stream.output(), "");
    faults.generation.set(1);
    assert_eq!(
        run(stream.handle(InputAction::Commit, DEFAULT)),
        Err(StreamSessionError::Dictionary(StreamError::Read(
            ReadError::MediaChanged
        )))
    );
    assert_eq!(stream.state(), SessionState::Idle);
    assert_eq!(stream.pending(), before);
    assert_eq!(stream.output(), "");
}
