//! A CLP1 image with a correct CRC-32 and a broken structure must be refused,
//! and refused exactly when the whole-slice reader refuses it. The streaming
//! reader checks structure before the CRC is known, so any bytes at all must
//! be safe to walk: no panic, no endless loop, no read outside the image.
#![cfg(feature = "compact-stream")]

use std::cell::Cell;
use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use ime_dict::read_at::{Media, ReadAt, ReadControl, ReadError};
use ime_ja::compact_lexicon::{
    KanjiLayers, Scratch,
    stream::{Error, Opening, StreamCompact},
};

struct Random(u64);
impl Random {
    fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % below as u64) as usize
    }
}

/// Pending now and then, and short reads, as the SD worker gives them.
struct Card<'a> {
    bytes: &'a [u8],
    random: Random,
    rough: bool,
    sectors: &'a Cell<usize>,
}

impl ReadAt for Card<'_> {
    fn media(&self) -> Result<Media, ReadError> {
        Ok(Media { len: self.bytes.len(), generation: 1 })
    }
    fn poll_read(&mut self, _: &mut Context<'_>, _: Media, offset: usize, out: &mut [u8]) -> Poll<Result<usize, ReadError>> {
        assert!(offset + out.len() <= self.bytes.len(), "a read outside the image");
        if self.rough && self.random.next(4) == 0 {
            return Poll::Pending;
        }
        let n = if self.rough { 1 + self.random.next(out.len()) } else { out.len() };
        out[..n].copy_from_slice(&self.bytes[offset..offset + n]);
        self.sectors.set(self.sectors.get() + 1);
        Poll::Ready(Ok(n))
    }
    fn cancel_read(&mut self) {}
}

fn open(bytes: &[u8], window: usize, rough: bool, seed: u64) -> (Result<usize, Error>, usize) {
    let sectors = Cell::new(0);
    let (mut index, mut pool, mut scratch) = (vec![0; window], vec![0; window], Scratch::new());
    let source = Card { bytes, random: Random(seed | 1), rough, sectors: &sectors };
    let result = {
        let mut future = pin!(StreamCompact::open(source, &mut index, Some(&mut pool), &mut scratch, ReadControl::default()));
        let mut cx = Context::from_waker(Waker::noop());
        let mut polls = 0usize;
        loop {
            if let Poll::Ready(result) = future.as_mut().poll(&mut cx) {
                break result.map(|dict| dict.max_reading());
            }
            polls += 1;
            assert!(polls < 64 * bytes.len() + 1000, "no progress");
        }
    };
    (result, sectors.get())
}

fn repair(bytes: &mut [u8]) {
    let boundary = 8 + u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    for (from, to) in [(8, boundary), (boundary, bytes.len())] {
        let crc = ime_dict::crc32(&bytes[from..to - 4]);
        bytes[to - 4..to].copy_from_slice(&crc.to_le_bytes());
    }
}

fn image() -> Vec<u8> {
    std::fs::read(std::env::var_os("LITTLEIME_CLP1").expect("LITTLEIME_CLP1")).unwrap()
}

/// Offsets where the parts of a layer begin, from its header.
fn parts(bytes: &[u8], start: usize) -> Vec<(&'static str, usize, usize)> {
    let u16_at = |at: usize| usize::from(u16::from_le_bytes([bytes[start + at], bytes[start + at + 1]]));
    let u32_at = |at: usize| u32::from_le_bytes(bytes[start + at..start + at + 4].try_into().unwrap()) as usize;
    let (count, keys, surfaces, classes) = (u16_at(4), u16_at(6), u16_at(8), usize::from(bytes[start + 10]));
    let (common, readings, spellings) = (2 * usize::from(bytes[start + 11]), u32_at(20), u32_at(24));
    let stride: usize = bytes[start + 16..start + 20].iter().map(|&w| usize::from(w)).sum();
    let mut at = start;
    let mut out = Vec::new();
    let mut part = |name, len| { out.push((name, at, at + len)); at += len };
    let directory = |n: usize| 3 * (n.div_ceil(16) + 1);
    part("header", 32);
    part("common", common);
    part("reading directory", directory(keys));
    part("readings", readings - directory(keys));
    part("surface directory", directory(surfaces));
    part("surfaces", spellings - directory(surfaces));
    part("ends", 2 * keys);
    part("rows", (stride * count).div_ceil(8));
    part("matrix", classes * classes);
    out
}

#[test]
#[ignore = "Set LITTLEIME_CLP1 to the local frozen balanced asset"]
fn one_pass_reads_each_sector_about_once() {
    let bytes = image();
    let (result, sectors) = open(&bytes, 512, false, 1);
    let longest = result.unwrap();
    println!("{sectors} window fills for {} sectors, longest reading {longest} B", bytes.len().div_ceil(512));
    {
        // Level 1 alone reads the image once.
        let sectors = Cell::new(0);
        let (mut index, mut pool) = (vec![0; 512], vec![0; 512]);
        level_one(Card { bytes: &bytes, random: Random(1), rough: false, sectors: &sectors }, &mut index, &mut pool).unwrap();
        println!("{} window fills for level 1", sectors.get());
        assert!(sectors.get() <= bytes.len().div_ceil(512) + 16, "{}", sectors.get());
    }
    for (window, seed) in [(512, 3), (256, 5), (512, 7), (1024, 9), (37, 11)] {
        assert_eq!(open(&bytes, window, true, seed).0, Ok(longest));
    }
}

#[test]
#[ignore = "Set LITTLEIME_CLP1 to the local frozen balanced asset"]
fn any_change_without_a_new_crc_is_refused() {
    let mut bytes = image();
    let mut random = Random(0x1e55_0001);
    for _ in 0..300 {
        let (at, bit) = (random.next(bytes.len()), 1 << random.next(8));
        bytes[at] ^= bit;
        assert!(open(&bytes, 512, false, 1).0.is_err(), "bit {bit:#x} of byte {at}");
        bytes[at] ^= bit;
    }
}

#[test]
#[ignore = "Set LITTLEIME_CLP1 to the local frozen balanced asset"]
fn a_broken_structure_with_a_good_crc_is_refused_like_the_slice_reader_does() {
    let good = image();
    let boundary = 8 + u32::from_le_bytes(good[4..8].try_into().unwrap()) as usize;
    let all: Vec<_> = parts(&good, 8).into_iter().chain(parts(&good, boundary)).collect();
    std::thread::scope(|scope| {
        for shard in 0..6 {
            let (good, all) = (&good, &all);
            scope.spawn(move || {
                let mut random = Random(0x5eed + shard * 7919);
                let mut scratch = Scratch::new();
                let (mut refused, mut kept) = (vec![0; all.len()], vec![0; all.len()]);
                for round in 0..40 {
                    for (i, &(name, from, to)) in all.iter().enumerate() {
                        let mut bytes = good.clone();
                        for _ in 0..1 + random.next(3) {
                            let at = from + random.next(to - from);
                            bytes[at] = match random.next(4) { 0 => 0, 1 => 0xff, 2 => bytes[at] ^ 1 << random.next(8), _ => random.next(256) as u8 };
                        }
                        repair(&mut bytes);
                        let slice = KanjiLayers::open(&bytes, &mut scratch).is_ok();
                        let (stream, _) = open(&bytes, 512, round % 8 == 0, round as u64 + 1);
                        assert_eq!(stream.is_ok(), slice, "{name}, shard {shard}, round {round}: {stream:?}");
                        if slice { kept[i] += 1 } else { refused[i] += 1 }
                    }
                }
                if shard == 0 {
                    for (i, (name, ..)) in all.iter().enumerate() { println!("{name}: refused {}, valid {}", refused[i], kept[i]); }
                }
            });
        }
    });
}

/// What a lookup can see of one reading: ids, rows, spellings, panel.
type Seen = (Vec<(u32, String)>, Option<String>);

fn ask(dict: &mut StreamCompact<Card>, reading: &str, scratch: &mut Scratch) -> Result<Seen, Error> {
    let control = ReadControl::default();
    let mut text = [0; 512];
    let (ids, _) = wait(dict.prefix_ids(reading, scratch, control))?;
    assert!(ids.end <= u32::from(dict.analyses()), "an id outside the dictionary");
    let mut found = Vec::new();
    for id in ids.take(64) {
        wait(dict.analysis(id, control))?.expect("id in range");
        if let Some(len) = wait(dict.surface(id, scratch, &mut text, control))? {
            found.push((id, std::str::from_utf8(&text[..len]).expect("UTF-8").to_owned()));
        }
    }
    let panel = wait(dict.candidate(reading, 0, scratch, &mut text, control))?.map(|(text, _)| text.to_owned());
    Ok((found, panel))
}

fn wait<T>(future: impl Future<Output = T>) -> T {
    let mut future = pin!(future);
    let mut cx = Context::from_waker(Waker::noop());
    for _ in 0..1_000_000 {
        if let Poll::Ready(result) = future.as_mut().poll(&mut cx) {
            return result;
        }
    }
    panic!("no end")
}

/// Level 1 of the main layer only: the panel answers with an error.
fn main_layer<'a, 'b>(source: Card<'a>, index: &'b mut [u8], pool: &'b mut [u8]) -> Result<Opening<'b, Card<'a>>, Error> {
    let mut opening = Opening::new(source, index, Some(pool))?;
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        assert!(opening.dict().is_none(), "published before level 1 was done");
        if let Poll::Ready(result) = opening.poll(&mut cx, ReadControl::default(), 8) {
            result?;
            assert!(opening.usable() && !opening.panel_usable() && !opening.complete());
            return Ok(opening);
        }
    }
}

/// Level 1 of every layer.
fn level_one<'a, 'b>(source: Card<'a>, index: &'b mut [u8], pool: &'b mut [u8]) -> Result<Opening<'b, Card<'a>>, Error> {
    let mut opening = main_layer(source, index, pool)?;
    let mut cx = Context::from_waker(Waker::noop());
    let (mut scratch, mut text) = (Scratch::new(), [0; 512]);
    loop {
        let asked = wait(opening.dict().unwrap().candidate("こう", 0, &mut scratch, &mut text, ReadControl::default())).is_err();
        assert!(asked, "the panel was published before its level 1 was done");
        opening.dict().unwrap().pause();
        if let Poll::Ready(result) = opening.poll(&mut cx, ReadControl::default(), 8) {
            result?;
            assert!(opening.panel_usable() && !opening.complete());
            return Ok(opening);
        }
    }
}

/// Lookups in the main layer while the panel goes through level 1 disturb
/// neither, on any schedule. A broken panel is refused all the same.
#[test]
#[ignore = "Set LITTLEIME_CLP1 to the local frozen balanced asset"]
fn the_main_layer_is_used_while_the_panel_is_verified() {
    let good = image();
    let boundary = 8 + u32::from_le_bytes(good[4..8].try_into().unwrap()) as usize;
    let mut scratch = Scratch::new();
    let sectors = Cell::new(0);
    let (mut index, mut pool) = (vec![0; 512], vec![0; 512]);
    let source = Card { bytes: &good, random: Random(5), rough: false, sectors: &sectors };
    let mut full = wait(StreamCompact::open(source, &mut index, Some(&mut pool), &mut scratch, ReadControl::default())).unwrap();
    let words = |dict: &mut StreamCompact<Card>, reading: &str, scratch: &mut Scratch| {
        let mut text = [0; 512];
        let (ids, longer) = wait(dict.prefix_ids(reading, scratch, ReadControl::default())).unwrap();
        let found: Vec<_> = ids.map(|id| {
            let n = wait(dict.surface(id, scratch, &mut text, ReadControl::default())).unwrap().unwrap();
            text[..n].to_vec()
        }).collect();
        (found, longer)
    };
    let expected: Vec<_> = READINGS.iter().map(|r| words(&mut full, r, &mut scratch)).collect();
    let mut random = Random(0x9a4e1);
    let (mut refused, mut asked) = (0, 0);
    for round in 0..120 {
        let mut bytes = good.clone();
        let broken = round % 2 == 1;
        if broken {
            let at = boundary + random.next(bytes.len() - boundary);
            bytes[at] ^= 1 << random.next(8);
        }
        let source = Card { bytes: &bytes, random: Random(round + 1), rough: round % 3 == 0, sectors: &sectors };
        let (mut index, mut pool) = (vec![0; 512], vec![0; 512]);
        let mut opening = main_layer(source, &mut index, &mut pool).unwrap();
        let mut cx = Context::from_waker(Waker::noop());
        let result = loop {
            if random.next(6) == 0 {
                let i = random.next(READINGS.len());
                let dict = opening.dict().unwrap();
                dict.pause();
                assert_eq!(words(dict, READINGS[i], &mut scratch), expected[i]);
                asked += 1;
            }
            if let Poll::Ready(result) = opening.poll(&mut cx, ReadControl::default(), 1 + random.next(4) as u32) {
                break result;
            }
        };
        assert_eq!(result.is_err(), broken, "round {round}");
        assert_eq!(opening.dict().is_none(), broken);
        refused += usize::from(broken);
    }
    println!("{asked} lookups in between, {refused} broken panels refused");
}

const READINGS: [&str; 12] = ["にほんご", "こう", "さくら", "がっこう", "かいしゃ", "てんき", "あ", "ん", "わたし", "とうきょう", "べんきょう", "ない"];

/// Level 2: with a correct CRC and any broken record or row, a lookup before
/// the audit is done stays in bounds, ends, and gives an answer or an error.
/// The audit then refuses exactly what the slice reader refuses.
#[test]
#[ignore = "Set LITTLEIME_CLP1 to the local frozen balanced asset"]
fn lookups_before_the_audit_are_safe_on_any_dictionary_that_passes_level_one() {
    let good = image();
    let boundary = 8 + u32::from_le_bytes(good[4..8].try_into().unwrap()) as usize;
    let all: Vec<_> = parts(&good, 8).into_iter().chain(parts(&good, boundary)).collect();
    let totals = std::sync::Mutex::new([0usize; 5]);
    std::thread::scope(|scope| {
        for shard in 0..6 {
            let (good, all, totals) = (&good, &all, &totals);
            scope.spawn(move || {
                let mut random = Random(0xa0d1 + shard * 104729);
                let mut scratch = Scratch::new();
                let sectors = Cell::new(0);
                let mut count = [0; 5];
                for round in 0..30 {
                    for &(name, from, to) in all {
                        let mut bytes = good.clone();
                        // Many hits, so that the readings asked for meet some.
                        for _ in 0..1 + random.next(1 + (to - from) / 64) {
                            let at = from + random.next(to - from);
                            bytes[at] = match random.next(4) { 0 => 0, 1 => 0xff, 2 => bytes[at] ^ 1 << random.next(8), _ => random.next(256) as u8 };
                        }
                        repair(&mut bytes);
                        let slice = KanjiLayers::open(&bytes, &mut scratch).is_ok();
                        let source = Card { bytes: &bytes, random: Random(round + 1), rough: round % 8 == 0, sectors: &sectors };
                        let (mut index, mut pool) = (vec![0; 512], vec![0; 512]);
                        let Ok(mut opening) = level_one(source, &mut index, &mut pool) else {
                            assert!(!slice, "{name}: level 1 refused a valid dictionary");
                            count[0] += 1;
                            continue;
                        };
                        for reading in READINGS {
                            count[1 + usize::from(ask(opening.dict().unwrap(), reading, &mut scratch).is_err())] += 1;
                        }
                        let mut cx = Context::from_waker(Waker::noop());
                        let verdict = loop {
                            if let Poll::Ready(result) = opening.poll(&mut cx, ReadControl::default(), 64) {
                                break result;
                            }
                        };
                        assert_eq!(verdict.is_ok(), slice, "{name}, shard {shard}, round {round}: {verdict:?}");
                        count[3 + usize::from(!slice)] += 1;
                    }
                }
                let mut totals = totals.lock().unwrap();
                for (total, n) in totals.iter_mut().zip(count) { *total += n }
            });
        }
    });
    let [first, answers, errors, valid, later] = totals.into_inner().unwrap();
    println!("refused by level 1: {first}; by the audit: {later}; valid: {valid}; lookups in between: {answers} answered, {errors} refused");
    assert!(later > 100 && errors > 100);
}

/// Lookups between the steps of the audit neither disturb it nor differ from
/// lookups in a fully verified dictionary.
#[test]
#[ignore = "Set LITTLEIME_CLP1 to the local frozen balanced asset"]
fn lookups_and_audit_take_turns() {
    let bytes = image();
    let sectors = Cell::new(0);
    let card = |rough| Card { bytes: &bytes, random: Random(77), rough, sectors: &sectors };
    let mut scratch = Scratch::new();
    let (mut index, mut pool) = (vec![0; 512], vec![0; 512]);
    let mut full = wait(StreamCompact::open(card(false), &mut index, Some(&mut pool), &mut scratch, ReadControl::default())).unwrap();
    let expected: Vec<_> = READINGS.iter().map(|r| ask(&mut full, r, &mut scratch).unwrap()).collect();
    assert!(expected.iter().filter(|(found, _)| !found.is_empty()).count() > 8);
    let longest = full.max_reading();
    drop(full);
    for rough in [false, true] {
        let (mut index, mut pool) = (vec![0; 512], vec![0; 512]);
        let mut opening = level_one(card(rough), &mut index, &mut pool).unwrap();
        let mut cx = Context::from_waker(Waker::noop());
        let mut steps = 0;
        while opening.poll(&mut cx, ReadControl::default(), 4).map(Result::unwrap).is_pending() {
            steps += 1;
            if steps % 37 == 0 {
                let dict = opening.dict().unwrap();
                dict.pause();
                let i = steps / 37 % READINGS.len();
                assert_eq!(ask(dict, READINGS[i], &mut scratch).unwrap(), expected[i]);
            }
        }
        assert!(opening.complete());
        assert_eq!(opening.dict().unwrap().max_reading(), longest);
        println!("rough {rough}: {steps} steps");
    }
}

/// Every key of a table by reading it from the front, with nothing taken for
/// granted about its order: what a search that needs no order would find.
fn keys_from_the_front(bytes: &[u8], start: usize) -> Option<Vec<Vec<u8>>> {
    let all = parts(bytes, start);
    let (directory, data) = (all[2].1, all[3].1..all[3].2);
    let count = usize::from(u16::from_le_bytes([bytes[start + 6], bytes[start + 7]]));
    let at = |i: usize| u32::from_le_bytes([bytes[directory + 3 * i], bytes[directory + 3 * i + 1], bytes[directory + 3 * i + 2], 0]) as usize;
    let mut keys = Vec::with_capacity(count);
    for block in 0..count.div_ceil(16) {
        let mut rest = bytes[data.clone()].get(at(block)..at(block + 1))?;
        let mut key: Vec<u8> = Vec::new();
        for _ in 0..16.min(count - block * 16) {
            let (prefix, tail) = (usize::from(*rest.first()?), usize::from(*rest.get(1)?));
            if prefix > key.len() || tail == 0 || prefix + tail > 192 { return None }
            key.truncate(prefix);
            key.extend_from_slice(rest.get(2..2 + tail)?);
            rest = &rest[2 + tail..];
            keys.push(key.clone());
        }
    }
    Some(keys)
}

/// The order of the readings is what a lookup relies on and cannot see. A
/// dictionary with a good CRC and records out of order must not make a word
/// or a longer word disappear in silence.
#[test]
#[ignore = "Set LITTLEIME_CLP1 to the local frozen balanced asset"]
fn a_word_never_disappears_in_silence() {
    let good = image();
    let mut scratch = Scratch::new();
    let slice = KanjiLayers::open(&good, &mut scratch).unwrap();
    let keys = keys_from_the_front(&good, 8).unwrap();
    let names: Vec<String> = (0..slice.primary.groups()).map(|i| {
        let mut out = [0; 256];
        let n = slice.primary.group(i, &mut scratch, &mut out).unwrap().0;
        String::from_utf8(out[..n].to_vec()).unwrap()
    }).collect();
    let all = parts(&good, 8);
    let (directory, from, to) = (all[2].1, all[3].1, all[3].2);
    let totals = std::sync::Mutex::new([0usize; 7]);
    std::thread::scope(|scope| {
        for shard in 0..8u64 {
            let (good, keys, names, totals) = (&good, &keys, &names, &totals);
            scope.spawn(move || {
                let mut random = Random(0x0bde + shard * 65537);
                let mut scratch = Scratch::new();
                let sectors = Cell::new(0);
                let mut count = [0; 7];
                for round in 0..250 {
                    let mut bytes = good.clone();
                    match round % 3 {
                        // One or a few bytes of the records.
                        0 => for _ in 0..1 + random.next(4) {
                            let at = from + random.next(to - from);
                            bytes[at] = random.next(256) as u8;
                        },
                        // Two blocks of the same length change places.
                        1 => {
                            let at = |i: usize| u32::from_le_bytes([good[directory + 3 * i], good[directory + 3 * i + 1], good[directory + 3 * i + 2], 0]) as usize;
                            let blocks = keys.len() / 16;
                            let a = random.next(blocks);
                            let len = at(a + 1) - at(a);
                            let Some(b) = (0..blocks).map(|i| (a + 1 + i) % blocks).find(|&b| b != a && at(b + 1) - at(b) == len) else { continue };
                            for i in 0..len { bytes.swap(from + at(a) + i, from + at(b) + i) }
                        }
                        // The tail of one record becomes another of its length.
                        _ => {
                            let at = |i: usize| u32::from_le_bytes([good[directory + 3 * i], good[directory + 3 * i + 1], good[directory + 3 * i + 2], 0]) as usize;
                            let start = from + at(random.next(keys.len() / 16));
                            let tail = usize::from(good[start + 1]);
                            for i in 0..tail { bytes[start + 2 + i] = 1 + random.next(0x56) as u8 }
                        }
                    }
                    repair(&mut bytes);
                    let source = Card { bytes: &bytes, random: Random(round as u64 + 1), rough: false, sectors: &sectors };
                    let (mut index, mut pool) = (vec![0; 512], vec![0; 512]);
                    let Ok(mut opening) = level_one(source, &mut index, &mut pool) else { count[0] += 1; continue };
                    count[1] += 1;
                    let Some(now) = keys_from_the_front(&bytes, 8) else { count[2] += 1; continue };
                    let dict = opening.dict().unwrap();
                    for _ in 0..400 {
                        let i = random.next(names.len());
                        // Near the damage as well as anywhere.
                        let truth = now.iter().position(|key| *key == keys[i]);
                        let longer = now.iter().any(|key| key.len() > keys[i].len() && key.starts_with(&keys[i]));
                        match wait(dict.prefix_ids(&names[i], &mut scratch, ReadControl::default())) {
                            Err(_) => count[3] += 1,
                            Ok((ids, extends)) => {
                                count[4] += 1;
                                if truth.is_some() && ids.is_empty() { count[5] += 1 }
                                else if truth.is_none() && longer && !extends { count[6] += 1 }
                            }
                        }
                    }
                }
                for (total, n) in totals.lock().unwrap().iter_mut().zip(count) { *total += n }
            });
        }
    });
    let [refused, passed, broken, errors, answers, hidden, cut] = totals.into_inner().unwrap();
    println!("level 1 refused {refused}, passed {passed} ({broken} with a record that cannot be read); lookups: {answers} answered, {errors} refused; {hidden} words and {cut} longer words disappeared");
    assert_eq!((hidden, cut), (0, 0));
}
