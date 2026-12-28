#![cfg(feature = "compact-lexicon")]

use std::ops::Range;

use ime_core::{InputAction, InputMode};
use ime_ja::{
    compact_lexicon::{Analysis, Compact, Lexicon, Scratch},
    context::{Degraded, Limits},
    demand::{Boundary, Candidate, Candidates, Checkpoint, Edges, Policy, State, Workspace},
    session::InputState,
};

#[derive(Clone, Copy)]
struct Fixture;

const ROWS: [(&str, u16, u16, i16); 9] = [
    ("甲", 1, 1, 0),
    ("重複", 1, 1, 3),
    ("乙", 2, 2, 0),
    ("文", 1, 1, 0),
    ("語", 1, 1, 0),
    ("連結", 1, 1, 20),
    ("直結", 2, 1, 10),
    ("末", 1, 1, 0),
    ("済", 1, 1, 0),
];

impl Lexicon for Fixture {
    fn exact_ids(self, reading: &str, _: &mut Scratch) -> Range<u32> {
        match reading {
            "あ" => 0..3,
            "い" => 3..4,
            "う" => 4..5,
            "いう" => 5..7,
            "え" => 7..8,
            "お" => 8..9,
            _ => 0..0,
        }
    }

    fn analysis(self, id: u32) -> Option<Analysis> {
        let &(_, left, right, cost) = ROWS.get(id as usize)?;
        // “う” usually attaches to the previous clause.
        let flags = if id == 4 {
            ime_ja::segments::ATTACH_LEFT
        } else {
            0
        };
        Some(Analysis {
            cost,
            left,
            right,
            flags,
        })
    }

    fn surface(self, id: u32, _: &mut Scratch, out: &mut [u8]) -> Option<usize> {
        let bytes = ROWS.get(id as usize)?.0.as_bytes();
        out.get_mut(..bytes.len())?.copy_from_slice(bytes);
        Some(bytes.len())
    }

    fn transition(self, right: u16, left: u16) -> Option<i16> {
        Some(match (right, left) {
            (2, 1) | (1, 2) => 30,
            _ => 0,
        })
    }

    fn max_reading(self) -> usize {
        6
    }
}

#[test]
fn exact_dominance_local_ranking_and_forced_resize() {
    let reading = "あいうえ";
    let mut states = [State::EMPTY; 32];
    let mut boundaries = [Boundary::EMPTY; 8];
    let mut path = [0; 8];
    let mut work = Workspace::new(&mut states, &mut boundaries, &mut path);
    let mut scratch = Scratch::new();
    let mut output = [0; 64];
    let mut checkpoints = [Checkpoint::default(); 8];
    let mut reference = None;
    for policy in [Policy::Full, Policy::Dominance] {
        let score = work
            .solve(
                Fixture,
                reading,
                &mut scratch,
                Edges::WHOLE,
                policy,
                Limits::HOST,
            )
            .unwrap();
        let (bytes, count) = work
            .render(
                Fixture,
                reading,
                &mut scratch,
                &mut output,
                &mut checkpoints,
            )
            .unwrap();
        let result = (score, bytes, count, work.counters().states);
        assert_eq!(&output[..bytes], "甲文語末".as_bytes());
        assert_eq!(count, 3);
        if let Some((cost, old_bytes, old_count, old_states)) = reference {
            assert_eq!((cost, old_bytes, old_count), (score, bytes, count));
            assert!(work.counters().states < old_states);
        }
        reference = Some(result);
    }

    let (selected, edges) = Checkpoint::select(reading, &checkpoints[..3], 1..2, None).unwrap();
    assert_eq!(selected, "いう");
    let mut temporary = [0; 40];
    let mut pool = [0; 64];
    let mut items = [Candidate::default(); 5];
    let candidates = work
        .local_candidates(
            Fixture,
            selected,
            &mut scratch,
            edges,
            &mut Candidates {
                work: &mut temporary,
                pool: &mut pool,
                items: &mut items,
            },
            Limits::HOST,
        )
        .unwrap();
    assert_eq!(candidates.count, 3);
    assert_eq!(
        items[..3]
            .iter()
            .map(|item| item.text(&pool).unwrap())
            .collect::<Vec<_>>(),
        ["文語", "連結", "直結"]
    );
    assert_eq!(items[2].score, 40);
    let (selected, edges) = Checkpoint::select(reading, &checkpoints[..3], 0..2, Some(6)).unwrap();
    assert!(Checkpoint::select(reading, &checkpoints[..3], 0..2, Some(7)).is_none());
    work.solve(
        Fixture,
        selected,
        &mut scratch,
        edges,
        Policy::Dominance,
        Limits::HOST,
    )
    .unwrap();
    let (_, count) = work
        .render(
            Fixture,
            selected,
            &mut scratch,
            &mut output,
            &mut checkpoints,
        )
        .unwrap();
    assert!(checkpoints[..count].iter().any(|c| c.end == 6));
}

#[test]
fn shared_prefix_and_failed_solve_do_not_publish_stale_path() {
    let mut states = [State::EMPTY; 40];
    let mut boundaries = [Boundary::EMPTY; 8];
    let mut path = [0; 8];
    let mut scratch = Scratch::new();
    let mut work = Workspace::new(&mut states, &mut boundaries, &mut path);
    let mut checkpoints = [Checkpoint::default(); 8];
    let mut output = [0; 64];
    // One context survives at earlier positions because the fixture never emits “か”.
    work.solve(
        Fixture,
        "かかかか",
        &mut scratch,
        Edges::WHOLE,
        Policy::Dominance,
        Limits::HOST,
    )
    .unwrap();
    let safe = work.common_prefix(Fixture, 2_000).unwrap();
    assert!(safe > 0 && safe <= 9);
    work.solve(
        Fixture,
        "かかかかお",
        &mut scratch,
        Edges::WHOLE,
        Policy::Dominance,
        Limits::HOST,
    )
    .unwrap();
    let (len, _) = work
        .render(
            Fixture,
            "かかかかお",
            &mut scratch,
            &mut output,
            &mut checkpoints,
        )
        .unwrap();
    assert_eq!(&output[..len], "かかかか済".as_bytes());
    let limit = Limits {
        work: 1,
        ..Limits::HOST
    };
    assert_eq!(
        work.solve(
            Fixture,
            "あいう",
            &mut scratch,
            Edges::WHOLE,
            Policy::Dominance,
            limit
        ),
        Err(Degraded::Work)
    );
    assert_eq!(
        work.render(
            Fixture,
            "あいう",
            &mut scratch,
            &mut output,
            &mut checkpoints
        ),
        Err(Degraded::Unreachable)
    );
}

#[test]
fn fundamental_romaji_inputs_produce_expected_readings() {
    for (typed, reading) in [
        ("nihongo", "にほんご"),
        ("nihongonyuuryoku", "にほんごにゅうりょく"),
        ("kyouhaiitenkidesu", "きょうはいいてんきです"),
    ] {
        let mut input = InputState::<256>::new(InputMode::Hiragana);
        for scalar in typed.chars() {
            input.edit(InputAction::InsertScalar(scalar)).unwrap();
        }
        assert_eq!(input.contextual_reading().unwrap(), reading);
    }
}

#[test]
fn reachability_sweep_reuses_slots_without_changing_the_path() {
    let reading = "あ".repeat(20);
    let mut states = [State::EMPTY; 128];
    let mut boundaries = [Boundary::EMPTY; 21];
    let mut path = [0; 20];
    let mut scratch = Scratch::new();
    let mut checkpoints = [Checkpoint::default(); 20];
    let mut text = [0; 64];
    let mut work = Workspace::new(&mut states, &mut boundaries, &mut path);
    let expected = work
        .solve(
            Fixture,
            &reading,
            &mut scratch,
            Edges::WHOLE,
            Policy::Full,
            Limits::HOST,
        )
        .unwrap();
    let (n, _) = work
        .render(Fixture, &reading, &mut scratch, &mut text, &mut checkpoints)
        .unwrap();
    let expected_text = text[..n].to_vec();
    let expected_prefix = work.common_prefix(Fixture, 10_000).unwrap();

    let mut work = Workspace::new(&mut states[..48], &mut boundaries, &mut path);
    assert_eq!(
        work.solve(
            Fixture,
            &reading,
            &mut scratch,
            Edges::WHOLE,
            Policy::Dominance,
            Limits::HOST
        ),
        Err(Degraded::Nodes)
    );
    assert_eq!(
        work.solve(
            Fixture,
            &reading,
            &mut scratch,
            Edges::WHOLE,
            Policy::Reclaim,
            Limits::HOST
        ),
        Ok(expected)
    );
    assert!(work.counters().released > 0);
    let (n, _) = work
        .render(Fixture, &reading, &mut scratch, &mut text, &mut checkpoints)
        .unwrap();
    assert_eq!(text[..n], expected_text);
    assert!(work.common_prefix(Fixture, 10_000).unwrap() >= expected_prefix);
}

fn image() -> Vec<u8> {
    // Two readings within one restart block and a suffix-generating surface.
    let reading = [0, 0, 0, 7, 0, 0, 0, 1, 2, 1, 2, 4, 6];
    let surface = [0, 0, 0, 4, 0, 0, 0, 2, 0x60, 0xf0];
    let mut image = vec![0; 32];
    image[..4].copy_from_slice(b"CLX1");
    image[4..6].copy_from_slice(&2u16.to_le_bytes());
    image[6..8].copy_from_slice(&2u16.to_le_bytes());
    image[8..10].copy_from_slice(&1u16.to_le_bytes());
    image[10..12].copy_from_slice(&[2, 1]);
    image[14..16].copy_from_slice(&1u16.to_le_bytes());
    image[16..20].copy_from_slice(&[1; 4]);
    image[20..24].copy_from_slice(&(reading.len() as u32).to_le_bytes());
    image[24..28].copy_from_slice(&(surface.len() as u32).to_le_bytes());
    image.extend_from_slice(&('書' as u16).to_le_bytes());
    image.extend_from_slice(&reading);
    image.extend_from_slice(&surface);
    image.extend_from_slice(&[1, 0, 2, 0]);
    image.extend_from_slice(&[0xc6, 0]); // Two 5-bit left=right=1 rows.
    image.extend_from_slice(&[0; 4]);
    let checksum = ime_dict::crc32(&image);
    image.extend_from_slice(&checksum.to_le_bytes());
    image
}

#[test]
fn xip_prefix_decode_and_resealed_structural_corruption() {
    let image = image();
    let mut scratch = Scratch::new();
    let model = Compact::open(&image, &mut scratch).unwrap();
    assert_eq!(model.prefix_ids("あ", &mut scratch), (0..1, true));
    assert_eq!(model.exact_ids("あいう", &mut scratch), 1..2);
    assert_eq!(model.exact_ids("あい", &mut scratch).len(), 0);
    assert_eq!(model.exact_ids("え", &mut scratch).len(), 0);
    let mut text = [0; 16];
    let bytes = model.surface(1, &mut scratch, &mut text).unwrap();
    assert_eq!(&text[..bytes], "書た".as_bytes());
    assert!(model.surface(1, &mut scratch, &mut text[..2]).is_none());
    let end = image.len() - 4;
    for (offset, code) in [
        (34 + 9, 9),
        (34 + 13 + 8, 0),
        (34 + 13 + 10, 0),
        (end - 6, 0),
    ] {
        let mut malformed = image.clone();
        malformed[offset] = code;
        assert!(Compact::open(&malformed, &mut scratch).is_err());
        let checksum = ime_dict::crc32(&malformed[..end]);
        malformed[end..].copy_from_slice(&checksum.to_le_bytes());
        assert!(Compact::open(&malformed, &mut scratch).is_err());
    }
}

#[test]
fn extended_clx1_suffix_and_seven_bit_contexts() {
    let mut extended = image();
    extended[10] = 128;
    extended[17] = 7;
    extended[24..28].copy_from_slice(&11u32.to_le_bytes());
    extended[50] = 5; // End of the restart section's only block.
    extended[54] = 3; // Suffix byte count in the only surface record.
    extended[56] = 0xfe;
    extended.insert(57, 46); // “かった” from the attested suffix table.
    extended.truncate(62);
    let row = (127u64 << 1) | (126u64 << 8);
    let rows = row | (row << 17);
    extended.extend_from_slice(&rows.to_le_bytes()[..5]);
    extended.resize(extended.len() + 128 * 128, 0);
    let crc = ime_dict::crc32(&extended);
    extended.extend(crc.to_le_bytes());
    let mut scratch = Scratch::new();
    let model = Compact::open(&extended, &mut scratch).unwrap();
    let analysis = model.analysis(1).unwrap();
    assert_eq!((analysis.left, analysis.right), (127, 126));
    let mut text = [0; 24];
    let n = model.surface(0, &mut scratch, &mut text).unwrap();
    assert_eq!(&text[..n], "書かった".as_bytes());
    let sum = extended.len() - 4;
    extended[57] = 255;
    let crc = ime_dict::crc32(&extended[..sum]);
    extended[sum..].copy_from_slice(&crc.to_le_bytes());
    assert!(Compact::open(&extended, &mut scratch).is_err());
}

#[test]
fn validated_kanji_layer_stays_separate_from_primary() {
    use ime_ja::compact_lexicon::KanjiLayers;
    let primary = image();
    let mut single = primary.clone();
    single[24..28].copy_from_slice(&9u32.to_le_bytes());
    single[50] = 3;
    single[54] = 1;
    single.remove(56);
    let end = single.len() - 4;
    let sum = ime_dict::crc32(&single[..end]);
    single[end..].copy_from_slice(&sum.to_le_bytes());
    let mut layers = b"CLP1".to_vec();
    layers.extend((primary.len() as u32).to_le_bytes());
    layers.extend(&primary);
    layers.extend(&single);
    let mut scratch = Scratch::new();
    let pack = KanjiLayers::open(&layers, &mut scratch).unwrap();
    assert!(pack.primary.group(1, &mut scratch, &mut [0; 8]).is_none());
    let mut text = [0; 16];
    let (n, ids) = pack.primary.group(1, &mut scratch, &mut text).unwrap();
    assert_eq!((&text[..n], ids), ("あいう".as_bytes(), 1..2));
    assert_eq!(
        pack.candidate("あ", 0, &mut scratch, &mut text),
        Some(("書", 1))
    );
    assert_eq!(pack.candidate("あ", 1, &mut scratch, &mut text), None);
    let n = pack.primary.surface(0, &mut scratch, &mut text).unwrap();
    assert_eq!(&text[..n], "書た".as_bytes());
    layers[4] ^= 1;
    assert!(KanjiLayers::open(&layers, &mut scratch).is_err());
    layers[4] ^= 1;
    let end = layers.len() - 1;
    layers[end] ^= 1;
    assert!(KanjiLayers::open(&layers, &mut scratch).is_err());
}
