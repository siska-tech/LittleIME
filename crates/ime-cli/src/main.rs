//! `ime-cli`: native demo and measurement harness for the shared IME core.
//!
//! ```text
//! ime-cli [--dict path.bin] repl
//! ime-cli [--dict path.bin] keys "n i h o n space enter"
//! ime-cli [--dict path.bin] corpus tests/corpus/mini.tsv
//! ime-cli mem
//! ime-cli context <lex> <conn> <romaji>
//! ```
//!
//! Key tokens for `keys`: single characters, plus `space`(Convert)
//! `enter`(Commit) `esc`(Cancel) `tab`(NextCandidate) `backtab`
//! `bs`(Backspace) `del` `left` `right` `mode`(SwitchLanguage).

use ime_builder::{build_vec, Entry};
use ime_core::error::Error;
use ime_core::{InputAction, InputMode, Utf8Buf};
use ime_dict::Dict;
use ime_ja::session::{Candidate, CandidateText, Session};
use std::io::{Read, Write};

const MINI_TSV: &str = include_str!("../../../tests/fixtures/ja-mini.tsv");

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut dict_path: Option<String> = None;
    let mut rest: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dict" => {
                i += 1;
                dict_path = args.get(i).cloned();
            }
            s => rest.push(s.to_string()),
        }
        i += 1;
    }
    let cmd = rest.first().map(String::as_str).unwrap_or("repl");
    let r = match cmd {
        "mem" => mem_report(),
        "repl" => {
            let bytes = load_dict(&dict_path);
            repl(&bytes)
        }
        "keys" => {
            let bytes = load_dict(&dict_path);
            keys(&bytes, rest.get(1).map(String::as_str).unwrap_or(""))
        }
        "corpus" => {
            let bytes = load_dict(&dict_path);
            let file = rest.get(1).cloned().expect("corpus needs a file path");
            corpus(&bytes, &file)
        }
        "bench" => bench(&dict_path),
        "context" => experimental_context(&rest[1..]),
        other => {
            eprintln!("unknown command: {other}");
            std::process::exit(2);
        }
    };
    if let Err(e) = r {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn experimental_context(args: &[String]) -> Result<(), String> {
    use ime_ja::context::{
        AgendaItem, Alternative, Alternatives, Boundary, Limits, Node, Workspace,
    };
    use ime_ja::context_model::Model;
    use ime_ja::segments::{group, Segment};

    let [lexicon, matrix, romaji] = args else {
        return Err("context <lex> <conn> <romaji>".into());
    };
    let lex = std::fs::read(lexicon).map_err(|e| e.to_string())?;
    let costs = std::fs::read(matrix).map_err(|e| e.to_string())?;
    let model = Model::open(&lex, &costs).map_err(|e| format!("context model: {e:?}"))?;
    let v1 = Dict::open(include_bytes!("../../../dictionaries/ja-mini.bin"))
        .map_err(|e| format!("composer dictionary: {e:?}"))?;
    let mut editor = Session::<1024>::new(&v1, InputMode::Hiragana);
    for key in romaji.chars() {
        editor
            .handle(InputAction::InsertScalar(key))
            .map_err(|e| format!("input: {e:?}"))?;
    }
    let reading = editor
        .contextual_reading()
        .map_err(|e| format!("preedit: {e:?}"))?;
    let mut nodes = vec![Node::EMPTY; 8192];
    let mut boundaries = [Boundary::EMPTY; 257];
    let mut path = [0; 256];
    let mut workspace = Workspace::new(&mut nodes, &mut boundaries, &mut path);
    let best = workspace.convert(model, reading, Limits::HOST);
    let Ok(cost) = best.cost else {
        println!("{:?}: {}", best.cost, best.original);
        return Ok(());
    };
    let mut spans = [Segment::default(); 256];
    let count = group(&workspace, best.steps, model, reading, &mut spans)
        .map_err(|e| format!("segments: {e:?}"))?;
    let grouped = spans[..count]
        .iter()
        .map(|s| &reading[s.start..s.end])
        .collect::<Vec<_>>();
    println!(
        "reading={} cost={cost} segments={}",
        reading,
        grouped.join("｜")
    );
    let mut candidates = [Alternative::default(); 5];
    let mut agenda = vec![AgendaItem::EMPTY; 16_384];
    let mut scratch = [0; 4096];
    let mut pool = [0; 8192];
    let result = workspace.alternatives(
        model,
        reading,
        &mut Alternatives {
            agenda: &mut agenda,
            scratch: &mut scratch,
            pool: &mut pool,
            items: &mut candidates,
            work_limit: 1_000_000,
        },
    );
    for item in &candidates[..result.count] {
        println!("{}\t{}", item.cost, item.text(&pool).unwrap_or_default());
    }
    println!("alternatives: {:?}", result.stop);
    Ok(())
}

/// Returns dictionary bytes (built from the embedded fixture, or file).
fn load_dict(path: &Option<String>) -> Vec<u8> {
    match path {
        Some(p) => {
            let mut f = std::fs::File::open(p).expect("open dict");
            let mut v = Vec::new();
            f.read_to_end(&mut v).expect("read dict");
            v
        }
        None => {
            let entries = parse_embedded();
            build_vec(&entries).expect("build embedded dict")
        }
    }
}

fn parse_embedded() -> Vec<Entry> {
    ime_builder::parse_tsv(MINI_TSV).unwrap_or_else(|errs| panic!("fixture parse errors: {errs:?}"))
}

fn mem_report() -> Result<(), String> {
    use core::mem::size_of;
    println!("== compile-time sizes (bytes) ==");
    println!(
        "ime_core::InputAction          {}",
        size_of::<InputAction>()
    );
    println!(
        "ime_core::Utf8Buf<256>         {}",
        size_of::<Utf8Buf<256>>()
    );
    println!(
        "ime_core::Utf8Buf<2048>        {}",
        size_of::<Utf8Buf<2048>>()
    );
    println!("ime_dict::Dict                 {}", size_of::<Dict>());
    println!(
        "ime_ja Session<256> (Micro)    {}",
        size_of::<Session<256>>()
    );
    println!(
        "ime_ja Session<2048> (Std)     {}",
        size_of::<Session<2048>>()
    );
    println!("ime_ja Candidate               {}", size_of::<Candidate>());
    Ok(())
}

fn load<'d>(bytes: &'d [u8]) -> Dict<'d> {
    match Dict::open(bytes) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("dictionary rejected: {e:?}");
            std::process::exit(1);
        }
    }
}

fn print_state(s: &Session<2048>) {
    let mut cand_repr = String::new();
    if s.state() == ime_core::SessionState::Selecting {
        let mut scratch = Utf8Buf::<256>::new();
        for i in 0..s.candidates().len() {
            let mark = if i == s.selected() { "*" } else { " " };
            match s.candidate_text(i, &mut scratch) {
                Some(CandidateText::Full(t)) => {
                    cand_repr.push_str(&format!("{mark}{t} "));
                }
                Some(CandidateText::Split { surface, remainder }) => {
                    cand_repr.push_str(&format!("{mark}{surface}|{remainder} "));
                }
                None => cand_repr.push_str("?? "),
            }
        }
    }
    println!(
        "mode={:?} state={:?} committed=\"{}\" pending=\"{}\" caret={} {}",
        s.mode(),
        s.state(),
        s.output(),
        s.pending(),
        s.caret(),
        cand_repr
    );
}

fn token_to_action(tok: &str) -> Option<InputAction> {
    Some(match tok {
        "space" => InputAction::Convert,
        "enter" => InputAction::Commit,
        "esc" => InputAction::Cancel,
        "tab" => InputAction::NextCandidate,
        "backtab" => InputAction::PreviousCandidate,
        "bs" => InputAction::Backspace,
        "del" => InputAction::Delete,
        "left" => InputAction::MoveLeft,
        "right" => InputAction::MoveRight,
        "mode" => InputAction::SwitchLanguage,
        _ => return None,
    })
}

fn apply_token(s: &mut Session<2048>, tok: &str) {
    if let Some(a) = token_to_action(tok) {
        match s.handle(a) {
            Ok(()) => {}
            Err(Error::Unsupported) => println!("  (action not implemented)"),
            Err(e) => println!("  (rejected: {e:?})"),
        }
    } else {
        for c in tok.chars() {
            if let Err(e) = s.handle(InputAction::InsertScalar(c)) {
                println!("  (rejected: {e:?})");
            }
        }
    }
}

fn keys(bytes: &[u8], input: &str) -> Result<(), String> {
    let dict = load(bytes);
    let mut s: Session<2048> = Session::new(&dict, InputMode::Hiragana);
    println!("start");
    print_state(&s);
    for tok in input.split_whitespace() {
        apply_token(&mut s, tok);
        print_state(&s);
    }
    Ok(())
}

fn repl(bytes: &[u8]) -> Result<(), String> {
    let dict = load(bytes);
    let mut s: Session<2048> = Session::new(&dict, InputMode::Hiragana);
    println!("LittleIME demo ({} entries)", dict.entry_count());
    println!("tokens: chars | space=convert enter=commit esc=cancel tab=next bs=delete left/right=caret mode=switch");
    let stdin = std::io::stdin();
    let mut line = String::new();
    loop {
        print!("[ime]> ");
        std::io::stdout().flush().map_err(|e| e.to_string())?;
        line.clear();
        let n = stdin.read_line(&mut line).map_err(|e| e.to_string())?;
        if n == 0 {
            println!();
            return Ok(());
        }
        let t = line.trim();
        if t == "quit" || t == "exit" {
            return Ok(());
        }
        if t == "stats" {
            println!("{:?}", s.stats());
            continue;
        }
        for tok in t.split_whitespace() {
            apply_token(&mut s, tok);
        }
        print_state(&s);
    }
}

/// Latency microbenchmarks (host, release build).
/// Single process, no warm-up control: compare runs on one machine only.
fn bench(dict_path: &Option<String>) -> Result<(), String> {
    use core::hint::black_box;
    use std::time::Instant;

    let bytes = load_dict(dict_path);
    let n_entries = {
        let d = Dict::open(&bytes).map_err(|e| format!("{e:?}"))?;
        d.entry_count()
    };

    // 1. Full validated open (CRC + O(n) structural scan).
    let iters = 500;
    let t = Instant::now();
    for _ in 0..iters {
        let d = Dict::open(black_box(&bytes)).map_err(|e| format!("{e:?}"))?;
        black_box(d.entry_count());
    }
    println!(
        "Dict::open(validated)  {:.1} us/op   ({n_entries} entries, {} B)",
        t.elapsed().as_micros() as f64 / iters as f64,
        bytes.len()
    );

    let dict = Dict::open(&bytes).map_err(|e| format!("{e:?}"))?;

    // 2. Exact lookup over every reading in the dictionary.
    //    Distribution note: per-op `Instant::now()` overhead (~30-60 ns on
    //    this host) forms a measurement floor; fast lookups measure slightly
    //    high. Shape (p50..max) is still meaningful.
    let readings: Vec<&str> = (0..n_entries).map(|i| dict.reading(i).unwrap()).collect();
    let mut hits = [0u32; ime_dict::MAX_HITS];
    let reps = if readings.len() > 50_000 { 5 } else { 50 };
    let mut samples: Vec<u128> = Vec::with_capacity(readings.len());
    let t = Instant::now();
    let mut found = 0usize;
    for rep in 0..reps {
        for r in &readings {
            let t0 = Instant::now();
            found += dict.lookup_exact(black_box(r.as_bytes()), &mut hits);
            if rep == 0 {
                samples.push(t0.elapsed().as_nanos());
            }
        }
    }
    let ops = reps * readings.len();
    samples.sort_unstable();
    let pct = |p: f64| samples[((samples.len() as f64) * p) as usize];
    println!(
        "lookup_exact           {:.2} us/op   ({ops} ops, {found} hits, {:?})",
        t.elapsed().as_micros() as f64 / ops as f64,
        std::hint::black_box(found % 7)
    );
    println!(
        "  per-op ns: p50={} p90={} p99={} max={}",
        pct(0.50),
        pct(0.90),
        pct(0.99),
        samples[samples.len() - 1]
    );

    // 3. Prefix lookup (scans the run; used by the session converter).
    let prefixes: Vec<&str> = readings.iter().map(|r| &r[..r.len().min(3)]).collect();
    let t = Instant::now();
    for _ in 0..50 {
        for p in &prefixes {
            black_box(dict.lookup_prefix(black_box(p.as_bytes()), &mut hits));
        }
    }
    let pops = 50 * prefixes.len();
    println!(
        "lookup_prefix          {:.2} us/op   ({pops} ops)",
        t.elapsed().as_micros() as f64 / pops as f64
    );

    // 4. End-to-end typing: InsertScalar through Session<256> (Micro budget).
    let sample = "nihonnoakeshiwakyoufukudesu";
    let t = Instant::now();
    let mut out_len = 0usize;
    for _ in 0..20_000 {
        let mut s: Session<256> = Session::new(&dict, InputMode::Hiragana);
        for c in sample.chars() {
            s.handle(InputAction::InsertScalar(c)).unwrap();
        }
        out_len += s.pending().len();
        s.handle(InputAction::Commit).unwrap();
        out_len += s.output().len();
    }
    println!(
        "type 26 keys + commit  {:.2} us/op   (20k rounds, Micro session, {:?})",
        t.elapsed().as_micros() as f64 / 20_000.0,
        std::hint::black_box(out_len % 7)
    );
    Ok(())
}

/// Corpus format: `romaji<TAB>expected[<TAB>category]`; an empty `expected`
/// marks an unknown-word case (pass = engine returns no dictionary
/// candidate; kana fallback is allowed and desirable: zero input loss).
/// Reports Top-1/3/5, rank histogram, candidate diversity, keystroke
/// efficiency, unknown-word graceful rate, and per-category breakdown.
fn corpus(bytes: &[u8], path: &str) -> Result<(), String> {
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Cat {
        known: usize,
        top: [usize; 5],   // cumulative top-k hits
        rank: [usize; 5],  // first-hit rank histogram
        dict_cands: usize, // sum of dictionary-sourced candidates
        keys: usize,       // romaji keystrokes (known cases)
        chars: usize,      // expected-surface characters
        unknown: usize,
        unknown_ok: usize, // no dictionary candidate produced
    }

    let dict = load(bytes);
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut cats: BTreeMap<String, Cat> = BTreeMap::new();

    for (lineno, l) in text.lines().enumerate() {
        let l = l.trim_end_matches('\r');
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let mut cols = l.split('\t');
        let romaji = cols.next().unwrap_or("").trim();
        let expected = cols.next().unwrap_or("").trim();
        let catname = cols.next().unwrap_or("-").trim();
        if romaji.is_empty() {
            return Err(format!("line {}: empty romaji", lineno + 1));
        }
        let mut s: Session<1024> = Session::new(&dict, InputMode::Hiragana);
        for c in romaji.chars() {
            let _ = s.handle(InputAction::InsertScalar(c));
        }
        let conv_ok = s.handle(InputAction::Convert).is_ok();
        let dict_cands = if conv_ok {
            s.candidates()
                .iter()
                .filter(|c| matches!(c, Candidate::DictExact { .. }))
                .count()
        } else {
            0
        };
        let mut texts: Vec<String> = Vec::new();
        if conv_ok {
            let mut scratch = Utf8Buf::<256>::new();
            for i in 0..s.candidates().len().min(5) {
                let t = match s.candidate_text(i, &mut scratch) {
                    Some(CandidateText::Full(t)) => t.to_string(),
                    Some(CandidateText::Split { surface, .. }) => surface.to_string(),
                    None => continue,
                };
                texts.push(t);
            }
        }
        let c = cats.entry(catname.to_string()).or_default();
        if expected.is_empty() {
            // Unknown-word case: graceful = no dictionary candidate claimed.
            c.unknown += 1;
            if dict_cands == 0 {
                c.unknown_ok += 1;
            } else {
                println!("UNKNOWN-HALLUC {romaji} -> {}", texts.join(", "));
            }
            continue;
        }
        c.known += 1;
        c.dict_cands += dict_cands;
        c.keys += romaji.chars().count();
        c.chars += expected.chars().count();
        let rank = texts.iter().position(|t| t == expected);
        if let Some(r) = rank {
            c.rank[r] += 1;
            for total in c.top.iter_mut().skip(r) {
                *total += 1;
            }
        }
        if rank != Some(0) {
            println!(
                "MISS(top1) {romaji} -> {} expected {expected}",
                if texts.is_empty() {
                    "(no candidates)".to_string()
                } else {
                    texts.join(", ")
                }
            );
        }
    }
    if cats.is_empty() {
        return Err("corpus is empty".into());
    }

    let pct = |a: usize, b: usize| 100.0 * a as f64 / b.max(1) as f64;
    let mut t = Cat::default();
    for c in cats.values() {
        t.known += c.known;
        for k in 0..5 {
            t.top[k] += c.top[k];
            t.rank[k] += c.rank[k];
        }
        t.dict_cands += c.dict_cands;
        t.keys += c.keys;
        t.chars += c.chars;
        t.unknown += c.unknown;
        t.unknown_ok += c.unknown_ok;
    }
    println!(
        "== corpus {}: {} known + {} unknown = {} cases ==",
        path,
        t.known,
        t.unknown,
        t.known + t.unknown
    );
    println!(
        "Top-1 {:.1}%  Top-3 {:.1}%  Top-5 {:.1}%",
        pct(t.top[0], t.known),
        pct(t.top[2], t.known),
        pct(t.top[4], t.known)
    );
    println!(
        "first-hit rank histogram: r1={} r2={} r3={} r4={} r5={} miss={}",
        t.rank[0],
        t.rank[1],
        t.rank[2],
        t.rank[3],
        t.rank[4],
        t.known - t.top[4]
    );
    println!(
        "candidate diversity: {:.2} dict candidates/known-case; keystrokes: {:.2} per expected char",
        t.dict_cands as f64 / t.known.max(1) as f64,
        t.keys as f64 / t.chars.max(1) as f64,
    );
    println!(
        "unknown-word graceful (no dict candidate claimed): {}/{} ({:.1}%)",
        t.unknown_ok,
        t.unknown,
        pct(t.unknown_ok, t.unknown)
    );
    println!("category            known    top1    top3    top5  avg-dict");
    for (name, c) in &cats {
        if c.known > 0 {
            println!(
                "{name:<18} {:>6}  {:>5.1}%  {:>5.1}%  {:>5.1}%  {:>7.2}",
                c.known,
                pct(c.top[0], c.known),
                pct(c.top[2], c.known),
                pct(c.top[4], c.known),
                c.dict_cands as f64 / c.known as f64,
            );
        }
        if c.unknown > 0 {
            println!(
                "{name:<18} (unknown) graceful {:.1}% of {}",
                pct(c.unknown_ok, c.unknown),
                c.unknown
            );
        }
    }
    Ok(())
}
