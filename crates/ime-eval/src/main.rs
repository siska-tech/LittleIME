//! `ime-eval` CLI: run the independent conversion-quality corpus against a
//! built LIDC dictionary and emit a Markdown report.
//!
//! ```text
//! ime-eval --dict <dictionary.bin> --corpus <ja-eval.tsv> --report <out.md>
//! ```
//!
//! The corpus is evaluation input only: never tune the engine against it,
//! never edit its expected answers to make the engine pass.

use ime_builder::sha256::sha256_hex;
use ime_eval::{evaluate, parse_corpus, to_markdown};
use std::io::Read;
use std::path::Path;

fn read_file(p: &Path) -> Result<Vec<u8>, String> {
    let mut f = std::fs::File::open(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let mut v = Vec::new();
    f.read_to_end(&mut v)
        .map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(v)
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let get = |flag: &str| -> Option<String> {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let dict_path = get("--dict").ok_or("--dict <bin> required")?;
    let corpus_path = get("--corpus").ok_or("--corpus <tsv> required")?;
    let report_path = get("--report").ok_or("--report <md> required")?;

    let dict_bytes = read_file(Path::new(&dict_path))?;
    let dict = ime_dict::Dict::open(&dict_bytes).map_err(|e| format!("dict: {e:?}"))?;
    let corpus_raw = read_file(Path::new(&corpus_path))?;
    let corpus_text =
        std::str::from_utf8(&corpus_raw).map_err(|e| format!("corpus: invalid UTF-8: {e}"))?;
    let cases = parse_corpus(corpus_text)
        .map_err(|errs| format!("corpus: {} error(s), first: {}", errs.len(), errs[0]))?;

    let result = evaluate(&dict, &cases);
    let meta = vec![
        format!(
            "- dictionary: `{dict_path}` ({} entries, sha256 `{}`)",
            dict.entry_count(),
            sha256_hex(&dict_bytes)
        ),
        format!(
            "- corpus: `{corpus_path}` ({} cases, sha256 `{}`)",
            cases.len(),
            sha256_hex(&corpus_raw)
        ),
    ];
    let md = to_markdown(&result, &meta);
    std::fs::write(&report_path, md).map_err(|e| e.to_string())?;

    let o = &result.overall;
    let pct = |a: usize, b: usize| 100.0 * a as f64 / b.max(1) as f64;
    println!(
        "known={} no_exact={} covered={} top1_all={:.1}% top3_all={:.1}% top5_all={:.1}% mrr5_all={:?} mrr5_covered={:?} cer_all={:?} unknown={}/{} graceful",
        o.known,
        o.unsupported,
        o.supported,
        pct(o.all.hits(1), o.known),
        pct(o.all.hits(3), o.known),
        pct(o.all.hits(5), o.known),
        o.all.mrr(o.known),
        o.covered.mrr(o.supported),
        o.all.cer(),
        o.unknown_ok,
        o.unknown,
    );
    println!("report -> {report_path}");
    Ok(())
}
