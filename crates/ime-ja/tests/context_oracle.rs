#![cfg(feature = "contextual")]

use ime_ja::context::{
    AgendaItem, Alternative, Alternatives, Boundary, Degraded, Limits, NBestStop, Node, Workspace,
};
use ime_ja::context_model::{Model, IMPOSSIBLE, RAW_CONTEXT};

#[derive(Clone, Copy, Debug)]
struct Word {
    key: &'static str,
    value: &'static str,
    left: u16,
    right: u16,
    cost: i16,
    id: u32,
}

const WIDTH: usize = 4;

fn seal(bytes: &mut Vec<u8>) {
    bytes.extend(ime_dict::crc32(bytes).to_le_bytes());
}

fn fixture(words: &[Word], costs: &[i16; WIDTH * WIDTH]) -> (Vec<u8>, Vec<u8>) {
    let mut matrix = b"CON1\x04\0\0\0".to_vec();
    for value in costs {
        matrix.extend(value.to_le_bytes());
    }
    let binding = ime_dict::crc32(&matrix);
    seal(&mut matrix);
    let mut header = b"LEX1".to_vec();
    header.extend((words.len() as u32).to_le_bytes());
    header.extend(0u32.to_le_bytes());
    header.extend([4, 0, 0, 0]);
    header.extend(binding.to_le_bytes());
    let mut pool = Vec::<u8>::new();
    for w in words {
        let key = pool.len() as u32;
        pool.extend(w.key.as_bytes());
        let value = pool.len() as u32;
        pool.extend(w.value.as_bytes());
        header.extend(key.to_le_bytes());
        header.extend(value.to_le_bytes());
        header.extend((w.key.len() as u16).to_le_bytes());
        header.extend((w.value.len() as u16).to_le_bytes());
        header.extend(w.cost.to_le_bytes());
        header.extend(w.left.to_le_bytes());
        header.extend(w.right.to_le_bytes());
        header.extend(0u16.to_le_bytes());
        header.extend(w.id.to_le_bytes());
    }
    header[8..12].copy_from_slice(&(pool.len() as u32).to_le_bytes());
    header.extend(pool);
    seal(&mut header);
    (header, matrix)
}

fn compact_fixture(lex: &[u8], costs: &[i16; WIDTH * WIDTH], blocks: bool) -> (Vec<u8>, Vec<u8>) {
    let mut matrix = if blocks {
        b"CBK1".to_vec()
    } else {
        b"CSM1".to_vec()
    };
    matrix.extend([4, 0, 4, 0, 4, 0, 0, 0]);
    matrix.extend(0u32.to_le_bytes());
    matrix.extend(if blocks { 4u32 } else { 0 }.to_le_bytes());
    matrix.extend(0u32.to_le_bytes());
    for _ in 0..2 {
        for id in 0..4u16 {
            matrix.extend(id.to_le_bytes());
        }
    }
    if blocks {
        for id in 0..4u32 {
            matrix.extend(id.to_le_bytes());
        }
    }
    let stride = if blocks { 35 } else { 16 };
    for index in 0..=4u32 {
        matrix.extend((index * stride).to_le_bytes());
    }
    for row in costs.chunks_exact(WIDTH) {
        if blocks {
            matrix.push(16);
            matrix.extend(i16::MIN.to_le_bytes());
            for cell in row.iter().cycle().take(16) {
                matrix.extend(((*cell as u16) ^ 0x8000).to_le_bytes());
            }
        } else {
            matrix.extend([0, 0, 0, 0, 10, 0, 1, 15]);
            for cell in row {
                matrix.extend(cell.to_le_bytes());
            }
        }
    }
    let lex = packed_fixture(lex, &matrix);
    seal(&mut matrix);
    (lex, matrix)
}

fn packed_fixture(lex: &[u8], matrix: &[u8]) -> Vec<u8> {
    let count = u32::from_le_bytes(lex[4..8].try_into().unwrap()) as usize;
    let record_end = 20 + 24 * count;
    let mut packed = lex[..20].to_vec();
    packed[..4].copy_from_slice(b"LXP1");
    packed[16..20].copy_from_slice(&ime_dict::crc32(matrix).to_le_bytes());
    for row in lex[20..record_end].chunks_exact(24) {
        packed.extend([row[0], row[1], row[2], row[8]]);
        packed.extend([row[4], row[5], row[6], row[10]]);
        packed.extend(&row[12..14]);
        packed.extend([row[14], row[16] << 4, 0, row[18]]);
        packed.extend(&row[20..23]);
    }
    packed.extend(&lex[record_end..lex.len() - 4]);
    seal(&mut packed);
    packed
}

#[derive(Clone, Copy)]
struct Edge<'a> {
    start: usize,
    end: usize,
    w: Word,
    text: &'a str,
}

struct Oracle<'a> {
    edges: Vec<Edge<'a>>,
    costs: &'a [i16; WIDTH * WIDTH],
    end: usize,
    next: u16,
    paths: Vec<(i32, Vec<usize>, String)>,
}

impl<'a> Oracle<'a> {
    fn new(reading: &'a str, words: &[Word], costs: &'a [i16; WIDTH * WIDTH], next: u16) -> Self {
        let mut boundaries: Vec<usize> = reading.char_indices().map(|(i, _)| i).collect();
        boundaries.push(reading.len());
        let mut edges = Vec::new();
        for pair in boundaries.windows(2) {
            edges.push(Edge {
                start: pair[0],
                end: pair[1],
                w: Word {
                    key: "",
                    value: "",
                    left: RAW_CONTEXT,
                    right: RAW_CONTEXT,
                    cost: 20_000,
                    id: 0,
                },
                text: &reading[pair[0]..pair[1]],
            });
        }
        // Match every token independently of the production index.
        for &start in &boundaries {
            let mut lexical = words
                .iter()
                .filter(|w| reading[start..].starts_with(w.key))
                .collect::<Vec<_>>();
            lexical.sort_by_key(|w| (w.key.len(), w.id));
            for w in lexical {
                edges.push(Edge {
                    start,
                    end: start + w.key.len(),
                    w: *w,
                    text: w.value,
                });
            }
        }
        Self {
            edges,
            costs,
            end: reading.len(),
            next,
            paths: Vec::new(),
        }
    }

    fn connection(&self, right: u16, left: u16) -> Option<i32> {
        if [right, left].contains(&RAW_CONTEXT) {
            Some(0)
        } else {
            let value = self.costs[usize::from(right) * WIDTH + usize::from(left)];
            (value != IMPOSSIBLE).then_some(i32::from(value))
        }
    }

    // Enumerate complete paths without caching best prefixes or reusing search code.
    fn walk(&mut self, pos: usize, right: u16, total: i32, path: &mut Vec<usize>) {
        if pos == self.end {
            if let Some(last) = self.connection(right, self.next) {
                let text = path.iter().map(|&i| self.edges[i].text).collect::<String>();
                self.paths.push((total + last, path.clone(), text));
            }
            return;
        }
        for id in 0..self.edges.len() {
            let edge = self.edges[id];
            if edge.start != pos {
                continue;
            }
            if let Some(connect) = self.connection(right, edge.w.left) {
                path.push(id);
                self.walk(
                    edge.end,
                    edge.w.right,
                    total + connect + i32::from(edge.w.cost),
                    path,
                );
                path.pop();
            }
        }
    }

    fn run(mut self, previous: u16) -> Self {
        self.walk(0, previous, 0, &mut Vec::new());
        self.paths.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.iter().rev().cmp(b.1.iter().rev()))
        });
        self
    }
}

fn random(seed: &mut u64, within: u64) -> u64 {
    *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
    (*seed >> 32) % within
}

fn compare(reading: &str, words: &[Word], costs: &[i16; WIDTH * WIDTH], prev: u16, next: u16) {
    let (lex, matrix) = fixture(words, costs);
    let oracle = Oracle::new(reading, words, costs, next).run(prev);
    let blocks = compact_fixture(&lex, costs, true);
    let sparse = compact_fixture(&lex, costs, false);
    for (l, m) in [(lex, matrix), blocks, sparse] {
        let model = Model::open(&l, &m).unwrap();
        compare_model(reading, prev, next, model, &oracle);
    }
}

fn compare_model(reading: &str, prev: u16, next: u16, model: Model<'_>, oracle: &Oracle<'_>) {
    let mut nodes = [Node::EMPTY; 128];
    let mut boundaries = [Boundary::EMPTY; 16];
    let mut path = [0; 16];
    let mut ws = Workspace::new(&mut nodes, &mut boundaries, &mut path);
    let result = ws.convert_between(model, reading, Limits::HOST, prev, next);
    let expected = &oracle.paths[0];
    assert_eq!(result.cost, Ok(expected.0));
    let ids = (0..result.steps)
        .map(|i| ws.piece(i, model, reading).unwrap().stable_id)
        .collect::<Vec<_>>();
    let expected_ids = expected
        .1
        .iter()
        .map(|&i| {
            let id = oracle.edges[i].w.id;
            (id != 0).then_some(id)
        })
        .collect::<Vec<_>>();
    assert_eq!(ids, expected_ids);
    let mut scratch = [0; 128];
    assert_eq!(
        ws.render(model, reading, &mut scratch),
        Some(expected.2.as_str())
    );
    let mut agenda = [AgendaItem::EMPTY; 512];
    let mut pool = [0; 512];
    let mut items = [Alternative::default(); 5];
    let mut storage = Alternatives {
        agenda: &mut agenda,
        scratch: &mut scratch,
        pool: &mut pool,
        items: &mut items,
        work_limit: 200_000,
    };
    let initial = ws.alternatives(model, reading, &mut storage);
    let original: Vec<_> = storage.items[..initial.count]
        .iter()
        .map(|item| (item.cost, item.text(storage.pool).unwrap().to_owned()))
        .collect();
    let n = ws.alternatives_recycling(model, reading, &mut storage);
    let recycled: Vec<_> = items[..n.count]
        .iter()
        .map(|item| (item.cost, item.text(&pool).unwrap().to_owned()))
        .collect();
    assert_eq!(recycled, original, "{reading}");
    let mut distinct = std::collections::BTreeMap::new();
    for (cost, _, surface) in &oracle.paths {
        distinct.entry(surface.as_str()).or_insert(*cost);
    }
    let mut optimum = distinct.values().copied().collect::<Vec<_>>();
    optimum.sort_unstable();
    let count = optimum.len().min(items.len());
    assert_eq!(n.count, count, "{reading} {:?}", n.stop);
    let mut emitted = std::collections::BTreeSet::new();
    for (i, item) in items[..count].iter().enumerate() {
        let text = item.text(&pool).unwrap();
        assert!(emitted.insert(text));
        assert_eq!(item.cost, optimum[i]);
        assert_eq!(distinct[text], item.cost);
    }
    assert_eq!(items[0].text(&pool), Some(expected.2.as_str()));
}

#[test]
fn compact_corruption_is_rejected_with_and_without_repaired_checksums() {
    let word = Word {
        key: "あ",
        value: "亜",
        left: 1,
        right: 1,
        cost: -1,
        id: 1,
    };
    let costs = [IMPOSSIBLE; 16];
    let (lex, _) = fixture(&[word], &costs);
    for blocks in [false, true] {
        let (packed, matrix) = compact_fixture(&lex, &costs, blocks);
        for cut in 0..matrix.len() {
            assert!(Model::open(&packed, &matrix[..cut]).is_err());
        }
        for cut in 0..packed.len() {
            assert!(Model::open(&packed[..cut], &matrix).is_err());
        }
        for index in 0..matrix.len() {
            let mut malformed = matrix.clone();
            malformed[index] ^= 1;
            assert!(Model::open(&packed, &malformed).is_err());
        }
        for (offset, bad) in if blocks {
            [(24, 1), (40, 255), (60, 255), (76, 17)]
        } else {
            [(24, 1), (44, 255), (64, 255), (67, 128)]
        } {
            let mut malformed = matrix[..matrix.len() - 4].to_vec();
            malformed[offset] = bad;
            let rebound = packed_fixture(&lex, &malformed);
            seal(&mut malformed);
            assert!(
                Model::open(&rebound, &malformed).is_err(),
                "blocks={blocks} offset={offset}"
            );
        }
        let mut bad_lex = packed[..packed.len() - 4].to_vec();
        bad_lex[20..23].fill(255);
        seal(&mut bad_lex);
        assert!(Model::open(&bad_lex, &matrix).is_err());
    }
}

#[test]
fn sparse_quantized_reserved_codes_and_padding_are_checked() {
    let (lex, _) = fixture(&[], &[0; 16]);
    for (bits, reserved) in [(4, 15), (8, 255)] {
        let (_, exact) = compact_fixture(&lex, &[0; 16], false);
        let mut matrix = exact[..60].to_vec();
        matrix[16] = bits;
        for index in 1..=4 {
            matrix[40 + index * 4] = index as u8 * 9;
            matrix.extend([0, 0, 0, 0, 3, 0, 1, 2, reserved]);
        }
        let packed = packed_fixture(&lex, &matrix);
        let mut sealed = matrix.clone();
        seal(&mut sealed);
        let model = Model::open(&packed, &sealed).unwrap();
        assert_eq!(model.transition(2, 1), None);
        assert_eq!(model.transition(2, 2), Some(0));
        assert_eq!(model.transition(2, RAW_CONTEXT), Some(0));
        if bits == 4 {
            matrix[68] |= 0xf0;
            let rebound = packed_fixture(&lex, &matrix);
            seal(&mut matrix);
            assert!(Model::open(&rebound, &matrix).is_err());
        }
    }
}

#[test]
fn selecting_contextual_alternative_commits_prefix_once() {
    use ime_core::{InputAction, InputMode};
    use ime_ja::session::Session;
    let words = [
        Word {
            key: "あい",
            value: "愛",
            left: 1,
            right: 1,
            cost: 0,
            id: 1,
        },
        Word {
            key: "あい",
            value: "藍",
            left: 1,
            right: 1,
            cost: 1,
            id: 2,
        },
    ];
    let (lex, _) = fixture(&words, &[0; 16]);
    let (lex, matrix) = compact_fixture(&lex, &[0; 16], false);
    let model = Model::open(&lex, &matrix).unwrap();
    let dict = ime_dict::Dict::open(include_bytes!("../../../dictionaries/ja-mini.bin")).unwrap();
    let mut session = Session::<64>::new(&dict, InputMode::Hiragana);
    for c in "aiko".chars() {
        session.handle(InputAction::InsertScalar(c)).unwrap();
    }
    let mut nodes = [Node::EMPTY; 16];
    let mut boundary = [Boundary::EMPTY; 5];
    let mut path = [0; 5];
    let mut ws = Workspace::new(&mut nodes, &mut boundary, &mut path);
    let snapshot = session.contextual_reading().unwrap().to_owned();
    let reading = &snapshot[..6];
    assert!(ws.convert(model, reading, Limits::HOST).complete());
    let mut agenda = [AgendaItem::EMPTY; 32];
    let mut scratch = [0; 32];
    let mut pool = [0; 64];
    let mut items = [Alternative::default(); 3];
    let result = ws.alternatives(
        model,
        reading,
        &mut Alternatives {
            agenda: &mut agenda,
            scratch: &mut scratch,
            pool: &mut pool,
            items: &mut items,
            work_limit: 1000,
        },
    );
    assert_eq!(result.count, 3);
    assert_eq!(items[0].text(&pool), Some("愛"));
    let corrected = items[1].text(&pool).unwrap();
    assert_eq!(corrected, "藍");
    // Dropping the candidate selection keeps the original preedit available.
    assert_eq!(session.pending(), snapshot);
    session.commit_contextual(&snapshot, 6, corrected).unwrap();
    assert_eq!(session.output(), "藍");
    assert_eq!(session.pending(), "こ");
    assert!(session.commit_contextual(&snapshot, 6, corrected).is_err());
    assert_eq!(session.output(), "藍");
}

#[test]
fn exhaustive_random_lattices_and_nbest() {
    let values = ["甲", "乙", "甲", "丙"];
    let keys = ["あ", "あい", "い", "いあ", "猫"];
    let inputs = ["", "あ", "あい", "いあ猫", "あいあい", "いあいあ猫"];
    for seed in [1, 7, 0xaba1, 0xfa800e9] {
        let mut state = seed;
        for case in 0..256 {
            let mut costs = [0; WIDTH * WIDTH];
            for cost in &mut costs {
                let roll = random(&mut state, 9) as i16;
                *cost = if roll == 8 { IMPOSSIBLE } else { roll - 4 };
            }
            costs[0] = 0;
            let mut words = Vec::new();
            for id in 1..=9 {
                words.push(Word {
                    key: keys[random(&mut state, keys.len() as u64) as usize],
                    value: values[random(&mut state, values.len() as u64) as usize],
                    left: (1 + random(&mut state, 3)) as u16,
                    right: (1 + random(&mut state, 3)) as u16,
                    cost: random(&mut state, 9) as i16 - 4,
                    id,
                });
            }
            words.sort_by_key(|w| (w.key, w.id));
            let input = inputs[case % inputs.len()];
            let (prev, next) = if input.is_empty() {
                (0, 0)
            } else {
                (
                    random(&mut state, WIDTH as u64) as u16,
                    random(&mut state, WIDTH as u64) as u16,
                )
            };
            compare(input, &words, &costs, prev, next);
        }
    }
}

#[test]
fn rejects_corruption_and_bounds_work() {
    let words = [Word {
        key: "あ",
        value: "亜",
        left: 1,
        right: 1,
        cost: 1,
        id: 1,
    }];
    let (lex, matrix) = fixture(&words, &[0; 16]);
    for original in [&lex, &matrix] {
        for i in 0..original.len() {
            let mut corrupted = original.clone();
            corrupted[i] ^= 0x01;
            assert!(if core::ptr::eq(original, &lex) {
                Model::open(&corrupted, &matrix).is_err()
            } else {
                Model::open(&lex, &corrupted).is_err()
            });
        }
    }
    for i in 0..lex.len() {
        assert!(Model::open(&lex[..i], &matrix).is_err());
    }
    let mut malformed = lex[..lex.len() - 4].to_vec();
    malformed[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
    seal(&mut malformed);
    assert!(Model::open(&malformed, &matrix).is_err());
    let model = Model::open(&lex, &matrix).unwrap();
    let mut nodes = [Node::EMPTY; 12];
    let mut boundaries = [Boundary::EMPTY; 5];
    let mut path = [0; 5];
    let mut ws = Workspace::new(&mut nodes, &mut boundaries, &mut path);
    for (limits, reason) in [
        (
            Limits {
                scalars: 1,
                ..Limits::HOST
            },
            Degraded::Input,
        ),
        (
            Limits {
                tokens: 0,
                ..Limits::HOST
            },
            Degraded::Tokens,
        ),
        (
            Limits {
                relaxations: 0,
                ..Limits::HOST
            },
            Degraded::Relaxations,
        ),
        (
            Limits {
                work: 0,
                ..Limits::HOST
            },
            Degraded::Work,
        ),
        (
            Limits {
                result_bytes: 1,
                ..Limits::HOST
            },
            Degraded::Result,
        ),
    ] {
        let result = ws.convert(model, "あ猫", limits);
        assert_eq!(result.cost, Err(reason));
        assert_eq!(result.original, "あ猫");
        assert_eq!(ws.render(model, "あ猫", &mut [0; 16]), None);
    }
    assert!(ws.convert(model, "あ猫", Limits::HOST).complete());
    let mut pool = [0; 64];
    let mut items = [Alternative::default(); 4];
    let mut scratch = [0; 64];
    let n = ws.alternatives(
        model,
        "あ猫",
        &mut Alternatives {
            agenda: &mut [],
            scratch: &mut scratch,
            pool: &mut pool,
            items: &mut items,
            work_limit: 10_000,
        },
    );
    assert_eq!(n.stop, NBestStop::Capacity);
    assert_eq!(items[0].text(&pool), Some("亜猫"));
    let mut tiny = Workspace::new(&mut nodes[..2], &mut boundaries, &mut path);
    let result = tiny.convert(model, "あ猫", Limits::HOST);
    assert_eq!(result.cost, Err(Degraded::Nodes));
    assert_eq!(result.original, "あ猫");
}

#[test]
fn edit_boundaries_and_commit_prefix_without_losing_suffix() {
    use ime_core::{InputAction, InputMode};
    use ime_ja::segments::{resize, Resize, Segment};
    use ime_ja::session::Session;

    let words = [
        Word {
            key: "あ",
            value: "亜",
            left: 1,
            right: 1,
            cost: 1,
            id: 1,
        },
        Word {
            key: "あい",
            value: "愛",
            left: 1,
            right: 1,
            cost: -2,
            id: 2,
        },
        Word {
            key: "い",
            value: "胃",
            left: 1,
            right: 1,
            cost: 1,
            id: 3,
        },
        Word {
            key: "猫",
            value: "猫",
            left: 1,
            right: 1,
            cost: 1,
            id: 4,
        },
    ];
    let (lex, matrix) = fixture(&words, &[0; 16]);
    let model = Model::open(&lex, &matrix).unwrap();
    let mut nodes = [Node::EMPTY; 32];
    let mut boundaries = [Boundary::EMPTY; 16];
    let mut path = [0; 16];
    let mut ws = Workspace::new(&mut nodes, &mut boundaries, &mut path);
    let reading = "前あい猫後";
    let mut segments = [
        Segment {
            start: 0,
            end: 3,
            left: 2,
            right: 2,
            locked: true,
        },
        Segment {
            start: 3,
            end: 6,
            left: 1,
            right: 1,
            locked: false,
        },
        Segment {
            start: 6,
            end: 12,
            left: 1,
            right: 1,
            locked: false,
        },
        Segment {
            start: 12,
            end: 15,
            left: 3,
            right: 3,
            locked: true,
        },
    ];
    let original = segments;
    assert_eq!(
        resize(
            &mut ws,
            model,
            reading,
            &mut segments,
            0,
            Resize::Expand,
            Limits::HOST
        ),
        Err(Degraded::Input)
    );
    assert_eq!(segments, original);
    assert_eq!(
        resize(
            &mut ws,
            model,
            reading,
            &mut segments,
            1,
            Resize::Expand,
            Limits::HOST
        ),
        Ok(9)
    );
    assert_eq!(segments[0], original[0]);
    assert_eq!(segments[3], original[3]);
    assert_eq!(ws.render(model, "あい猫", &mut [0; 16]), Some("愛猫"));
    assert_eq!(
        resize(
            &mut ws,
            model,
            reading,
            &mut segments,
            1,
            Resize::Shrink,
            Limits::HOST
        ),
        Ok(6)
    );
    assert_eq!(ws.render(model, "あい猫", &mut [0; 16]), Some("亜胃猫"));

    let baseline =
        ime_dict::Dict::open(include_bytes!("../../../dictionaries/ja-mini.bin")).unwrap();
    let mut editor = Session::<9>::new(&baseline, InputMode::Hiragana);
    for c in "aiko".chars() {
        editor.handle(InputAction::InsertScalar(c)).unwrap();
    }
    assert_eq!(editor.contextual_reading().unwrap(), "あいこ");
    assert!(editor.commit_contextual("あいこ", 1, "愛").is_err());
    assert!(editor.commit_contextual("あいこ", 6, "非常に長い").is_err());
    assert_eq!(editor.pending(), "あいこ");
    editor.commit_contextual("あいこ", 6, "愛").unwrap();
    assert_eq!(editor.output(), "愛");
    assert_eq!(editor.pending(), "こ");
    assert!(editor.commit_contextual("あいこ", 6, "愛").is_err());
}

#[test]
fn packed_nodes_keep_scores_pieces_and_candidate_order() {
    use ime_ja::context::{LatticeSlot, Node12, Node16, Node8};

    fn probe<N: LatticeSlot>(
        model: Model<'_>,
        input: &str,
        empty: N,
    ) -> (i32, Vec<u32>, Vec<String>) {
        let mut nodes = [empty; 2100];
        let mut ends = [Boundary::EMPTY; 257];
        let mut path = [0; 256];
        let mut work = Workspace::new(&mut nodes, &mut ends, &mut path);
        let best = work.convert_between(model, input, Limits::HOST, 1, 2);
        let ids = (0..best.steps)
            .map(|i| work.piece(i, model, input).unwrap().stable_id.unwrap_or(0))
            .collect();
        let mut agenda = [AgendaItem::EMPTY; 2048];
        let mut scratch = [0; 1024];
        let mut pool = [0; 1024];
        let mut items = [Alternative::default(); 5];
        let both = work.alternatives(
            model,
            input,
            &mut Alternatives {
                agenda: &mut agenda,
                scratch: &mut scratch,
                pool: &mut pool,
                items: &mut items,
                work_limit: 6_000_000,
            },
        );
        let candidates = items[..both.count]
            .iter()
            .map(|item| item.text(&pool).unwrap().to_owned())
            .collect();
        (best.cost.unwrap(), ids, candidates)
    }

    let words = [
        Word {
            key: "あ",
            value: "甲",
            left: 1,
            right: 1,
            cost: -8,
            id: 1,
        },
        Word {
            key: "あ",
            value: "乙",
            left: 1,
            right: 1,
            cost: -8,
            id: 2,
        },
        Word {
            key: "あい",
            value: "丙",
            left: 2,
            right: 3,
            cost: 0,
            id: 3,
        },
        Word {
            key: "い",
            value: "丁",
            left: 3,
            right: 2,
            cost: 5,
            id: 4,
        },
    ];
    let mut costs = [0; 16];
    costs[7] = IMPOSSIBLE;
    let (lex, matrix) = fixture(&words, &costs);
    let model = Model::open(&lex, &matrix).unwrap();
    let high_boundary = "😀".repeat(256); // exercises the ninth boundary bit.
    for reading in ["", "あ", "あいあ", "あい😀い", &high_boundary] {
        let baseline = probe(model, reading, Node::EMPTY);
        assert_eq!(
            probe(model, reading, Node16::EMPTY),
            baseline,
            "{reading:?}"
        );
        assert_eq!(
            probe(model, reading, Node12::EMPTY),
            baseline,
            "{reading:?}"
        );
        assert_eq!(probe(model, reading, Node8::EMPTY), baseline, "{reading:?}");
    }
}
