#![cfg(feature = "compact-stream")]

use std::{
    cell::Cell,
    fs::File,
    future::Future,
    io::{Read, Seek, SeekFrom},
    pin::pin,
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};

use ime_dict::read_at::{Media, ReadAt, ReadControl, ReadError, SliceSource};
use ime_ja::{
    compact_lexicon::{
        KanjiLayers, Lexicon, Scratch,
        stream::{Error, StreamCompact},
    },
    context::Limits,
    context_model::ModelError,
    demand::{Boundary, Checkpoint, Edges, Policy, State, Workspace},
    hybrid::{Catalog, Query},
    session::InputState,
};

fn ready<T>(future: impl Future<Output = T>) -> T {
    match pin!(future)
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("unexpected pending operation on immediate backend"),
    }
}

fn table(prefix: char, count: u16, tail: &str) -> Vec<u8> {
    let count = usize::from(count);
    let mut directory = Vec::new();
    let mut records = Vec::new();
    for id in 0..count {
        if id % 16 == 0 {
            directory.extend_from_slice(&(records.len() as u32).to_le_bytes()[..3]);
        }
        let value = format!("{prefix}{id:05}{tail}");
        records.extend_from_slice(&[0, (2 * value.len()) as u8]);
        for byte in value.bytes() {
            records.extend_from_slice(&[0xff, byte]);
        }
    }
    directory.extend_from_slice(&(records.len() as u32).to_le_bytes()[..3]);
    directory.extend(records);
    directory
}

fn layer(count: u16, tail: &str) -> Vec<u8> {
    let keys = table('r', count, "");
    let surfaces = table('s', count, tail);
    let mut image = b"CLX1".to_vec();
    image.extend(count.to_le_bytes().repeat(3));
    image.extend_from_slice(&[2, 0, 0, 0, 1, 0, 16, 1, 1, 4]);
    image.extend_from_slice(&(keys.len() as u32).to_le_bytes());
    image.extend_from_slice(&(surfaces.len() as u32).to_le_bytes());
    image.extend_from_slice(&[0; 4]);
    image.extend(keys);
    image.extend(surfaces);
    for end in 1..=count {
        image.extend_from_slice(&end.to_le_bytes());
    }
    // 23 bits per analysis: surface index, left = right = 1, cost and flags = 0.
    let mut rows = vec![0; (usize::from(count) * 23).div_ceil(8)];
    for id in 0..usize::from(count) {
        let bit = id * 23;
        let value = (id as u32 | (3 << 16)) << (bit % 8);
        for (i, byte) in value.to_le_bytes().into_iter().enumerate() {
            if let Some(target) = rows.get_mut(bit / 8 + i) {
                *target |= byte;
            }
        }
    }
    image.extend(rows);
    image.extend_from_slice(&[0; 4]);
    image.extend(ime_dict::crc32(&image).to_le_bytes());
    image
}

fn pack(primary: &[u8], panel: &[u8]) -> Vec<u8> {
    let mut image = b"CLP1".to_vec();
    image.extend((primary.len() as u32).to_le_bytes());
    image.extend_from_slice(primary);
    image.extend_from_slice(panel);
    image
}

#[test]
fn offsets_above_fixed_xip_extent() {
    for (count, min) in [(4_500, 512 * 1024), (9_000, 1024 * 1024)] {
        let tail = "x".repeat(60);
        let bytes = pack(&layer(count, &tail), &layer(1, ""));
        assert!(bytes.len() >= min, "{}", bytes.len());
        let mut scratch = Scratch::new();
        let slice = KanjiLayers::open(&bytes, &mut scratch).unwrap();
        let mut index = [0; 256];
        let mut text = [0; 256];
        let control = ReadControl::default();
        let mut stream = ready(StreamCompact::open(
            SliceSource::new(&bytes),
            &mut index,
            Some(&mut text),
            &mut scratch,
            control,
        ))
        .unwrap();
        assert_eq!(stream.analyses(), count);
        let mut a = [0; 192];
        let mut b = [0; 192];
        for id in [0, 15, 16, count / 2, count - 1].map(u32::from) {
            let reading = format!("r{id:05}");
            let expected = slice.primary.prefix_ids(&reading, &mut scratch);
            assert_eq!(expected.0, id..id + 1);
            assert_eq!(
                ready(stream.prefix_ids(&reading, &mut scratch, control)).unwrap(),
                expected
            );
            assert_eq!(
                ready(stream.analysis(id, control)).unwrap(),
                slice.primary.analysis(id)
            );
            let n = slice.primary.surface(id, &mut scratch, &mut a).unwrap();
            let m = ready(stream.surface(id, &mut scratch, &mut b, control))
                .unwrap()
                .unwrap();
            assert_eq!(&a[..n], &b[..m]);
        }
    }
}

fn check_format(bytes: &[u8], expected: ModelError) {
    let mut index = [0; 13];
    let mut text = [0; 7];
    let mut scratch = Scratch::new();
    assert_eq!(KanjiLayers::open(bytes, &mut scratch).err(), Some(expected));
    assert_eq!(
        ready(StreamCompact::open(
            SliceSource::new(bytes),
            &mut index,
            Some(&mut text),
            &mut scratch,
            ReadControl::default(),
        ))
        .err(),
        Some(Error::Format(expected)),
    );
}

#[test]
fn checks_both_crcs_and_structure_even_with_valid_crc() {
    let primary = layer(32, "sample");
    let panel = layer(3, "");
    let mut bytes = pack(&primary, &panel);
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    check_format(&bytes, ModelError::Integrity);
    bytes[last] ^= 1;
    bytes[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    check_format(&bytes, ModelError::Length);
    let mut altered = primary;
    let row_ends = 32 + table('r', 32, "").len() + table('s', 32, "sample").len();
    altered[row_ends] = 0;
    let end = altered.len() - 4;
    let crc = ime_dict::crc32(&altered[..end]);
    altered[end..].copy_from_slice(&crc.to_le_bytes());
    check_format(&pack(&altered, &panel), ModelError::Order);
}

#[derive(Default)]
struct Signals {
    generation: Cell<u64>,
    pending: Cell<bool>,
    cancels: Cell<usize>,
    fail: Cell<bool>,
}

struct Controlled<'a> {
    bytes: &'a [u8],
    signals: &'a Signals,
}

impl ReadAt for Controlled<'_> {
    fn media(&self) -> Result<Media, ReadError> {
        let generation = self.signals.generation.get();
        if generation == 0 {
            return Err(ReadError::MediaChanged);
        }
        Ok(Media {
            len: self.bytes.len(),
            generation,
        })
    }

    fn poll_read(
        &mut self,
        cx: &mut Context<'_>,
        media: Media,
        offset: usize,
        out: &mut [u8],
    ) -> Poll<Result<usize, ReadError>> {
        if self.signals.pending.get() {
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        if self.signals.fail.get() {
            return Poll::Ready(Err(ReadError::Io));
        }
        SliceSource::new(self.bytes).poll_read(
            cx,
            Media {
                generation: 0,
                ..media
            },
            offset,
            out,
        )
    }

    fn cancel_read(&mut self) {
        self.signals.cancels.set(self.signals.cancels.get() + 1);
    }
}

#[test]
fn read_suspends_cancels_and_never_reuses_an_old_generation() {
    let image = pack(&layer(128, "sample"), &layer(3, ""));
    let signals = Signals::default();
    signals.generation.set(1);
    let mut index = [0; 32];
    let mut text = [0; 32];
    let mut scratch = Scratch::new();
    let control = ReadControl::default();
    let cancelled = Cell::new(false);
    let time = Cell::new(0);
    let cancel = || cancelled.get();
    let now = || time.get();
    let bounded = ReadControl {
        cancelled: Some(&cancel),
        deadline: Some((5, &now)),
    };
    let mut dict = ready(StreamCompact::open(
        Controlled {
            bytes: &image,
            signals: &signals,
        },
        &mut index,
        Some(&mut text),
        &mut scratch,
        control,
    ))
    .unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    signals.pending.set(true);
    {
        let mut request = pin!(dict.prefix_ids("r00040", &mut scratch, bounded));
        assert!(request.as_mut().poll(&mut cx).is_pending());
        cancelled.set(true);
        assert_eq!(
            request.as_mut().poll(&mut cx),
            Poll::Ready(Err(Error::Read(ReadError::Cancelled)))
        );
    }
    cancelled.set(false);
    {
        let mut request = pin!(dict.prefix_ids("r00040", &mut scratch, bounded));
        assert!(request.as_mut().poll(&mut cx).is_pending());
        time.set(5);
        assert_eq!(
            request.as_mut().poll(&mut cx),
            Poll::Ready(Err(Error::Read(ReadError::TimedOut)))
        );
    }
    {
        let mut request = pin!(dict.prefix_ids("r00040", &mut scratch, control));
        assert!(request.as_mut().poll(&mut cx).is_pending());
    }
    assert_eq!(signals.cancels.get(), 3);
    signals.pending.set(false);
    signals.fail.set(true);
    assert_eq!(
        ready(dict.prefix_ids("r00040", &mut scratch, control)),
        Err(Error::Read(ReadError::Io))
    );
    signals.fail.set(false);
    assert_eq!(
        ready(dict.prefix_ids("r00040", &mut scratch, control))
            .unwrap()
            .0,
        40..41
    );

    signals.pending.set(true);
    {
        let mut request = pin!(dict.prefix_ids("r00002", &mut scratch, control));
        assert!(request.as_mut().poll(&mut cx).is_pending());
        signals.generation.set(2);
        signals.pending.set(false);
        assert_eq!(
            request.as_mut().poll(&mut cx),
            Poll::Ready(Err(Error::Read(ReadError::MediaChanged)))
        );
    }
    assert_eq!(signals.cancels.get(), 4);
    assert_eq!(
        dict.check(control),
        Err(Error::Read(ReadError::MediaChanged))
    );
    drop(dict);
    let fresh = ready(StreamCompact::open(
        Controlled {
            bytes: &image,
            signals: &signals,
        },
        &mut index,
        Some(&mut text),
        &mut scratch,
        control,
    ))
    .unwrap();
    assert_eq!(fresh.media().generation, 2);
}

#[derive(Clone, Copy, Default, Debug)]
struct Io {
    reads: usize,
    seeks: usize,
    bytes: usize,
    wait: Duration,
}

struct HostFile<'a> {
    file: File,
    size: usize,
    pos: usize,
    counters: &'a Cell<Io>,
}

impl ReadAt for HostFile<'_> {
    fn media(&self) -> Result<Media, ReadError> {
        Ok(Media {
            len: self.size,
            generation: 1,
        })
    }

    fn poll_read(
        &mut self,
        _: &mut Context<'_>,
        _media: Media,
        offset: usize,
        out: &mut [u8],
    ) -> Poll<Result<usize, ReadError>> {
        let start = Instant::now();
        let mut stats = self.counters.get();
        if self.pos != offset {
            self.file
                .seek(SeekFrom::Start(offset as u64))
                .map_err(|_| ReadError::Io)?;
            stats.seeks += 1;
        }
        let count = out.len().min(512);
        let transferred = self
            .file
            .read(&mut out[..count])
            .map_err(|_| ReadError::Io)?;
        self.pos = offset + transferred;
        stats.reads += 1;
        stats.bytes += transferred;
        stats.wait = stats.wait.max(start.elapsed());
        self.counters.set(stats);
        Poll::Ready(Ok(transferred))
    }

    fn cancel_read(&mut self) {}
}

fn compare_catalog(
    stream: &mut StreamCompact<'_, impl ReadAt>,
    query: Query<'_, impl Lexicon>,
    scratch: &mut Scratch,
    totals: &mut [usize; 2],
) -> Option<String> {
    let request = Query {
        model: (),
        reading: query.reading,
        contextual: query.contextual,
        edges: query.edges,
    };
    let mut a = Catalog::new();
    let mut b = Catalog::new();
    let (mut x, mut y) = ([0; 112], [0; 112]);
    let control = ReadControl::default();
    a.build(query, scratch, &mut x, &mut y);
    ready(b.build_stream::<true>(stream, request, scratch, &mut x, &mut y, control)).unwrap();
    assert_eq!(
        (a.len(), a.limited),
        (b.len(), b.limited),
        "{}",
        query.reading
    );
    totals[0] += a.len();
    let mut selected = None;
    for index in 0..a.len() {
        let expected = a.render(index, query, scratch, &mut x).unwrap();
        let candidate =
            ready(b.render_stream::<true>(stream, index, request, scratch, &mut y, control))
                .unwrap();
        assert_eq!(candidate, Some(expected), "{} at {index}", query.reading);
        assert_eq!(a.family(index), b.family(index));
        if a.family(index) == Some(ime_ja::hybrid::Family::Rule) {
            totals[1] += 1;
        }
        if index == 1 {
            selected = candidate.map(str::to_owned);
        }
    }
    selected
}

const READINGS: &[&str] = &[
    "にほんご",
    "きょう",
    "あした",
    "けんきゅう",
    "かんじ",
    "とうきょう",
    "がっこう",
    "ひこうき",
    "いちにち",
    "きょうはいいてんきです",
    "わたしはとうきょうへいきます",
    "きょうはあさからはれていますがゆうがたにはあめがふるそうです",
    "300円",
    "11時20分",
    "-5℃",
    "18446744073709551615",
];

#[test]
#[ignore = "Set LITTLEIME_CLP1 to the local frozen balanced asset"]
fn frozen_clp1_qualification() {
    let path = std::env::var_os("LITTLEIME_CLP1").expect("LITTLEIME_CLP1");
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(bytes.len(), 262_106);
    let mut scratch = Scratch::new();
    let slice = KanjiLayers::open(&bytes, &mut scratch).unwrap();
    let control = ReadControl::default();
    for cache in [512, 1024, 2048, 4096, 8192] {
        let counters = Cell::new(Io::default());
        let file = HostFile {
            file: File::open(&path).unwrap(),
            size: bytes.len(),
            pos: 0,
            counters: &counters,
        };
        let (mut index, mut text) = (vec![0; cache / 2], vec![0; cache / 2]);
        let now = Instant::now();
        let future = StreamCompact::open(file, &mut index, Some(&mut text), &mut scratch, control);
        let open_future = std::mem::size_of_val(&future);
        let mut stream = ready(future).unwrap();
        let open_time = now.elapsed();
        let open_io = counters.take();
        #[cfg(feature = "compact-stream-metrics")]
        let open_window = stream.take_metrics();
        let mut latency = Duration::ZERO;
        let mut totals = [0; 2];
        let mut partial_commits = 0;
        let mut resizes = 0;
        let mut solve_future = 0;
        let mut render_future = 0;
        let mut catalog_future = 0;
        for &reading in READINGS {
            let (mut states, mut boundaries, mut path) =
                ([State::EMPTY; 218], [Boundary::EMPTY; 97], [0; 96]);
            let mut work = Workspace::new(&mut states, &mut boundaries, &mut path);
            let (mut a, mut b) = ([0; 112], [0; 112]);
            let (mut x, mut y) = ([Checkpoint::default(); 96], [Checkpoint::default(); 96]);
            let score = work
                .solve(
                    slice.primary,
                    reading,
                    &mut scratch,
                    Edges::WHOLE,
                    Policy::Reclaim,
                    Limits::HOST,
                )
                .unwrap();
            let (len, count) = work
                .render(slice.primary, reading, &mut scratch, &mut a, &mut x)
                .unwrap();
            let now = Instant::now();
            let future = work.solve_stream(
                &mut stream,
                reading,
                &mut scratch,
                Edges::WHOLE,
                Policy::Reclaim,
                Limits::HOST,
                control,
            );
            solve_future = std::mem::size_of_val(&future);
            assert_eq!(ready(future).unwrap(), score, "{reading}");
            let future =
                work.render_stream(&mut stream, reading, &mut scratch, &mut b, &mut y, control);
            render_future = std::mem::size_of_val(&future);
            assert_eq!(ready(future).unwrap(), (len, count));
            latency = latency.max(now.elapsed());
            assert_eq!(
                (&a[..len], &x[..count]),
                (&b[..len], &y[..count]),
                "{reading}"
            );

            let contextual = std::str::from_utf8(&a[..len]).unwrap();
            let query = Query {
                model: slice.primary,
                reading,
                contextual,
                edges: Edges::WHOLE,
            };
            let selected = compare_catalog(&mut stream, query, &mut scratch, &mut totals);
            let mut catalog = Catalog::new();
            let request = Query {
                model: (),
                reading,
                contextual,
                edges: Edges::WHOLE,
            };
            let (mut tmp, mut cmp) = ([0; 112], [0; 112]);
            catalog_future = std::mem::size_of_val(&catalog.build_stream::<true>(
                &mut stream,
                request,
                &mut scratch,
                &mut tmp,
                &mut cmp,
                control,
            ));
            let mut input = InputState::<256>::new(ime_core::InputMode::Hiragana);
            for c in reading.chars() {
                input.insert_literal_scalar(c).unwrap();
            }
            stream.check(control).unwrap();
            let committed = selected.as_deref().unwrap_or(contextual);
            input
                .commit_contextual(reading, reading.len(), committed)
                .unwrap();
            assert_eq!(input.output(), committed);
            assert!(input.pending().is_empty());

            if count > 1 {
                for segment in 0..count {
                    let (span, edges) =
                        Checkpoint::select(reading, &x[..count], segment..segment + 1, None)
                            .unwrap();
                    let from = segment
                        .checked_sub(1)
                        .map_or(0, |i| x[i].output_end as usize);
                    let end = x[segment].output_end as usize;
                    let query = Query {
                        model: slice.primary,
                        reading: span,
                        contextual: &contextual[from..end],
                        edges,
                    };
                    let alternative =
                        compare_catalog(&mut stream, query, &mut scratch, &mut totals);
                    if segment == 0 {
                        let mut input = InputState::<256>::new(ime_core::InputMode::Hiragana);
                        for c in reading.chars() {
                            input.insert_literal_scalar(c).unwrap();
                        }
                        stream.check(control).unwrap();
                        let committed = alternative.as_deref().unwrap_or(query.contextual);
                        input
                            .commit_contextual(reading, usize::from(x[0].end), committed)
                            .unwrap();
                        assert_eq!(input.output(), committed);
                        assert_eq!(input.pending(), &reading[usize::from(x[0].end)..]);
                        partial_commits += 1;
                    }
                }
                let split = usize::from(x[0].end);
                let wider = reading[split..usize::from(x[1].end)]
                    .chars()
                    .next()
                    .unwrap()
                    .len_utf8()
                    + split;
                let narrower = reading[..split].char_indices().next_back().unwrap().0;
                for at in [wider, narrower] {
                    let Some((span, edges)) =
                        Checkpoint::select(reading, &x[..count], 0..2, Some(at as u16))
                    else {
                        continue;
                    };
                    let a_score = work
                        .solve(
                            slice.primary,
                            span,
                            &mut scratch,
                            edges,
                            Policy::Reclaim,
                            Limits::HOST,
                        )
                        .unwrap();
                    let (mut ap, mut bp) = ([Checkpoint::default(); 2], [Checkpoint::default(); 2]);
                    let na = work
                        .render_pair(slice.primary, span, &mut scratch, &mut a, &mut ap)
                        .unwrap();
                    assert_eq!(
                        ready(work.solve_stream(
                            &mut stream,
                            span,
                            &mut scratch,
                            edges,
                            Policy::Reclaim,
                            Limits::HOST,
                            control
                        ))
                        .unwrap(),
                        a_score
                    );
                    let nb = ready(work.render_pair_stream(
                        &mut stream,
                        span,
                        &mut scratch,
                        &mut b,
                        &mut bp,
                        control,
                    ))
                    .unwrap();
                    assert_eq!((&a[..na], ap), (&b[..nb], bp));
                    resizes += 1;
                }
            }
        }
        let mut panel = 0;
        let (mut a, mut b) = ([0; 16], [0; 16]);
        for reading in ["こう", "しょう", "にち", "き", "あ", "ないぱねる"] {
            for i in 0.. {
                let expected = slice.candidate(reading, i, &mut scratch, &mut a);
                let actual =
                    ready(stream.candidate(reading, i, &mut scratch, &mut b, control)).unwrap();
                assert_eq!(expected, actual);
                if actual.is_none() {
                    break;
                }
                panel += 1;
            }
        }
        assert!(panel > 0 && partial_commits > 0 && resizes > 0 && totals[1] > 0);
        println!(
            "cache={cache} open_us={} open_io={open_io:?} operation_io={:?} max_solve_render_us={} candidates={} rules={} partial={partial_commits} resizes={resizes} panel={panel} reader={} open_future={open_future} solve_future={solve_future} render_future={render_future} catalog_future={catalog_future}",
            open_time.as_micros(),
            counters.get(),
            latency.as_micros(),
            totals[0],
            totals[1],
            std::mem::size_of_val(&stream),
        );
        #[cfg(feature = "compact-stream-metrics")]
        println!(
            "  open={open_window:?} operations={:?}",
            stream.take_metrics()
        );
    }
}

#[test]
#[ignore = "Set LITTLEIME_CLP1 and LITTLEIME_CORPORA to local assets"]
fn frozen_corpus_paths() {
    let Some(paths) = std::env::var_os("LITTLEIME_CORPORA") else {
        return;
    };
    let bytes = std::fs::read(std::env::var_os("LITTLEIME_CLP1").unwrap()).unwrap();
    let mut scratch = Scratch::new();
    let slice = KanjiLayers::open(&bytes, &mut scratch).unwrap();
    let control = ReadControl::default();
    let (mut index, mut pool) = ([0; 512], [0; 512]);
    let mut stream = ready(StreamCompact::open(
        SliceSource::new(&bytes),
        &mut index,
        Some(&mut pool),
        &mut scratch,
        control,
    ))
    .unwrap();
    let (mut states, mut boundaries, mut path) =
        (vec![State::EMPTY; 218], [Boundary::EMPTY; 257], [0; 256]);
    let mut work = Workspace::new(&mut states, &mut boundaries, &mut path);
    let (mut a, mut b) = ([0; 1024], [0; 1024]);
    let (mut x, mut y) = ([Checkpoint::default(); 256], [Checkpoint::default(); 256]);
    for path in std::env::split_paths(&paths) {
        let data = std::fs::read_to_string(&path).unwrap();
        let (mut cases, mut rendered) = (0, 0);
        let mut totals = [0; 2];
        for (line, row) in data.lines().enumerate() {
            if row.starts_with('#') || row.trim().is_empty() {
                continue;
            }
            let reading = row.split_once('\t').unwrap().0;
            cases += 1;
            let direct = work.solve(
                slice.primary,
                reading,
                &mut scratch,
                Edges::WHOLE,
                Policy::Reclaim,
                Limits::HOST,
            );
            let direct_result = direct.map(|score| {
                (
                    score,
                    work.render(slice.primary, reading, &mut scratch, &mut a, &mut x)
                        .unwrap(),
                )
            });
            let streamed = ready(work.solve_stream(
                &mut stream,
                reading,
                &mut scratch,
                Edges::WHOLE,
                Policy::Reclaim,
                Limits::HOST,
                control,
            ));
            let streamed_result = streamed.map(|score| {
                (
                    score,
                    ready(work.render_stream(
                        &mut stream,
                        reading,
                        &mut scratch,
                        &mut b,
                        &mut y,
                        control,
                    ))
                    .unwrap(),
                )
            });
            assert_eq!(
                streamed_result,
                direct_result.map_err(Into::into),
                "{}:{}",
                path.display(),
                line + 1
            );
            if let Ok((_, (len, count))) = direct_result {
                rendered += 1;
                assert_eq!(
                    (&a[..len], &x[..count]),
                    (&b[..len], &y[..count]),
                    "{}:{}",
                    path.display(),
                    line + 1
                );
                compare_catalog(
                    &mut stream,
                    Query {
                        model: slice.primary,
                        reading,
                        contextual: std::str::from_utf8(&a[..len]).unwrap(),
                        edges: Edges::WHOLE,
                    },
                    &mut scratch,
                    &mut totals,
                );
            }
        }
        assert!(cases > 0 && rendered > 0, "{}", path.display());
        println!(
            "{}: cases={cases} rendered={rendered} candidates={} rules={}",
            path.display(),
            totals[0],
            totals[1]
        );
    }
}
