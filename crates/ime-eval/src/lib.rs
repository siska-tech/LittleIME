//! # ime-eval
//!
//! Independent conversion-quality evaluation for LittleIME dictionaries.
//! The corpus is authored *separately
//! from the dictionary*: expected answers must never be taken from the
//! dictionary's own highest-frequency surfaces, and tuning the engine against
//! this corpus is forbidden.
//!
//! Corpus format (UTF-8 TSV, `#` comments):
//!
//! ```text
//! romaji<TAB>expected<TAB>category<TAB>provenance<TAB>kind
//! ```
//!
//! An empty `expected` marks an **unknown-word** case (graceful behaviour is
//! evaluated instead of ranking).
//!
//! Accounting rules (fixed, documented):
//! * ranking and CER use whole-input hypotheses, including kana fallbacks;
//! * exact dictionary coverage defines the conditional ranking population;
//! * missing exact coverage is a diagnostic, not proof of feature support;
//! * expected answers are never rewritten to match engine output.

use ime_core::{InputAction, InputMode, Utf8Buf};
use ime_ja::session::{Candidate, CandidateText, Session};
use std::collections::BTreeMap;

/// One corpus row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvalCase {
    /// Romaji input (typed verbatim).
    pub romaji: String,
    /// Expected surface; empty = unknown-word case.
    pub expected: String,
    /// Category label.
    pub category: String,
    /// Authoring provenance (`human` / `ai`).
    pub provenance: String,
    /// `word` or `sentence`.
    pub kind: String,
}

/// Parse the corpus; returns per-line errors when any row is malformed.
pub fn parse_corpus(text: &str) -> Result<Vec<EvalCase>, Vec<String>> {
    let mut out = Vec::new();
    let mut errs = Vec::new();
    for (i, l) in text.lines().enumerate() {
        let l = l.trim_end_matches('\r');
        if l.trim().is_empty() || l.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = l.split('\t').collect();
        if cols.len() != 5 {
            errs.push(format!("line {}: need 5 TAB-separated columns", i + 1));
            continue;
        }
        if cols[0].trim().is_empty() {
            errs.push(format!("line {}: empty romaji", i + 1));
            continue;
        }
        out.push(EvalCase {
            romaji: cols[0].trim().to_string(),
            expected: cols[1].trim().to_string(),
            category: cols[2].trim().to_string(),
            provenance: cols[3].trim().to_string(),
            kind: cols[4].trim().to_string(),
        });
    }
    if errs.is_empty() {
        Ok(out)
    } else {
        Err(errs)
    }
}

/// Outcome of feeding one romaji string to the engine.
#[derive(Debug, Clone, Default)]
pub struct Conversion {
    /// Top candidate hypotheses (max 5), preserving unrenderable positions.
    pub texts: Vec<Option<String>>,
    /// How many of *all* returned candidates are dictionary-sourced.
    pub dict_cands: usize,
    /// Number of full-reading dictionary candidates.
    pub exact_cands: usize,
    /// Engine refused the input (buffer/capacity limit).
    pub input_limit: bool,
    /// Convert action failed.
    pub convert_failed: bool,
}

/// Run the engine on one case: type every character, Convert, take top-5.
pub fn run_case(dict_bytes: &[u8], romaji: &str) -> Conversion {
    match ime_dict::Dict::open(dict_bytes) {
        Ok(d) => run_case_with(&d, romaji),
        Err(_) => Conversion::default(),
    }
}

/// [`run_case`] over an already-opened (already validated) dictionary.
/// Validation is input-independent, so evaluating a corpus must open the
/// dictionary **once**, not per case.
pub fn run_case_with<'d>(dict: &'d ime_dict::Dict<'d>, romaji: &str) -> Conversion {
    let mut s: Session<1024> = Session::new(dict, InputMode::Hiragana);
    let mut c = Conversion::default();
    for ch in romaji.chars() {
        if s.handle(InputAction::InsertScalar(ch)).is_err() {
            c.input_limit = true;
            return c;
        }
    }
    if s.handle(InputAction::Convert).is_err() {
        c.convert_failed = true;
        return c;
    }
    c.exact_cands = s
        .candidates()
        .iter()
        .filter(|cand| matches!(cand, Candidate::DictExact { .. }))
        .count();
    c.dict_cands = s
        .candidates()
        .iter()
        .filter(|cand| {
            matches!(
                cand,
                Candidate::DictExact { .. } | Candidate::DictPrefix { .. }
            )
        })
        .count();
    let mut scratch = Utf8Buf::<256>::new();
    for i in 0..s.candidates().len().min(5) {
        let t = match s.candidate_text(i, &mut scratch) {
            Some(CandidateText::Full(t)) => Some(t.to_string()),
            // A prefix commits only the surface; retain its unconverted suffix
            // when comparing the hypothesis against a whole-input reference.
            Some(CandidateText::Split { surface, remainder }) => {
                Some([surface, remainder].concat())
            }
            None => None,
        };
        c.texts.push(t);
    }
    c
}

/// Aggregated counters (all cumulative).
#[derive(Debug, Clone, Default)]
pub struct Agg {
    /// Known cases (expected non-empty).
    pub known: usize,
    /// Known cases with no full-reading dictionary candidate.
    pub unsupported: usize,
    /// Known cases with a full-reading dictionary candidate.
    pub supported: usize,
    /// Rank and error counts for all known cases.
    pub all: Scores,
    /// Rank and error counts for known cases with exact dictionary coverage.
    pub covered: Scores,
    /// Why known cases were unsupported (`reason -> count`).
    pub unsupported_reasons: BTreeMap<String, usize>,
    /// Unknown-word cases (expected empty).
    pub unknown: usize,
    /// Unknown cases with no dictionary candidate claimed (graceful).
    pub unknown_ok: usize,
    /// Romaji keystrokes over supported cases.
    pub keys: usize,
    /// Expected-surface characters over supported cases.
    pub chars: usize,
    /// Sum of dictionary candidates over supported cases.
    pub dict_cands: usize,
}

impl Agg {
    fn merge(&mut self, o: &Agg) {
        self.known += o.known;
        self.unsupported += o.unsupported;
        self.supported += o.supported;
        self.all.merge(&o.all);
        self.covered.merge(&o.covered);
        for (k, v) in &o.unsupported_reasons {
            *self.unsupported_reasons.entry(k.clone()).or_default() += v;
        }
        self.unknown += o.unknown;
        self.unknown_ok += o.unknown_ok;
        self.keys += o.keys;
        self.chars += o.chars;
        self.dict_cands += o.dict_cands;
    }
}

/// Exact rank histogram and character-level micro-average components.
#[derive(Debug, Clone, Default)]
pub struct Scores {
    ranks: [usize; 5],
    edits: usize,
    reference_chars: usize,
}

impl Scores {
    fn observe(&mut self, rank: Option<usize>, top1: &str, expected: &str) {
        if let Some(rank) = rank {
            self.ranks[rank] += 1;
        }
        let reference: Vec<_> = expected.chars().collect();
        self.edits += edit_distance(&top1.chars().collect::<Vec<_>>(), &reference);
        self.reference_chars += reference.len();
    }

    fn merge(&mut self, other: &Self) {
        for (rank, count) in self.ranks.iter_mut().zip(other.ranks) {
            *rank += count;
        }
        self.edits += other.edits;
        self.reference_chars += other.reference_chars;
    }

    /// Hits within the first `k` candidate positions.
    pub fn hits(&self, k: usize) -> usize {
        self.ranks.iter().take(k).sum()
    }

    /// MRR@5, including zero for misses, for the specified population.
    pub fn mrr(&self, population: usize) -> Option<f64> {
        (population != 0).then(|| {
            self.ranks
                .iter()
                .enumerate()
                .map(|(i, &n)| n as f64 / (i + 1) as f64)
                .sum::<f64>()
                / population as f64
        })
    }

    /// Corpus character error rate (sum of edits / sum of reference lengths).
    pub fn cer(&self) -> Option<f64> {
        (self.reference_chars != 0).then(|| self.edits as f64 / self.reference_chars as f64)
    }
}

/// One recorded miss (capped collection).
#[derive(Debug, Clone)]
pub struct Miss {
    /// Romaji input.
    pub romaji: String,
    /// Expected surface.
    pub expected: String,
    /// Engine top-1 (if any).
    pub top1: String,
    /// Category label.
    pub category: String,
    /// `ranking` or `unsupported:<reason>`.
    pub kind: String,
}

/// Full evaluation result.
#[derive(Debug, Default)]
pub struct EvalResult {
    /// Overall aggregate.
    pub overall: Agg,
    /// Per-category aggregates.
    pub by_category: BTreeMap<String, Agg>,
    /// Per-kind aggregates (word/sentence).
    pub by_kind: BTreeMap<String, Agg>,
    /// Per-provenance aggregates (human/ai).
    pub by_provenance: BTreeMap<String, Agg>,
    /// First misses (capped at 40).
    pub misses: Vec<Miss>,
    /// Unknown cases that produced exact or prefix dictionary candidates.
    pub hallucinations: usize,
    /// Unknown cases with a full-reading dictionary candidate.
    pub unknown_exact: usize,
    /// Unknown cases with only a dictionary prefix candidate.
    pub unknown_prefix: usize,
    /// Unknown cases that failed before generating candidates.
    pub unknown_refused: usize,
}

/// Classify why a known case produced no dictionary candidate.
pub fn unsupported_reason(romaji: &str, kind: &str, conv: &Conversion) -> &'static str {
    if conv.input_limit {
        "input-limit"
    } else if conv.convert_failed {
        "convert-failed"
    } else if romaji.chars().any(|c| c.is_ascii_digit()) {
        "numeric-normalization"
    } else if kind == "sentence" {
        "multi-bunsetsu-coverage"
    } else {
        "no-exact-reading-coverage"
    }
}

/// Character-level edit distance (Levenshtein), using two allocated rows.
pub fn edit_distance(a: &[char], b: &[char]) -> usize {
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur[j + 1] = (prev[j] + cost).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// Character error rate x10_000 of `hyp` against `ref` (0 if both empty).
pub fn cer_x10k(hyp: &str, ref_text: &str) -> u128 {
    let a: Vec<char> = hyp.chars().collect();
    let b: Vec<char> = ref_text.chars().collect();
    if b.is_empty() {
        return 0;
    }
    edit_distance(&a, &b) as u128 * 10_000 / b.len() as u128
}

/// Evaluate all cases against one dictionary blob.
pub fn evaluate(dict: &ime_dict::Dict<'_>, cases: &[EvalCase]) -> EvalResult {
    evaluate_with(cases, |c| run_case_with(dict, &c.romaji))
}

/// Apply the frozen scoring protocol to an alternative conversion backend.
pub fn evaluate_with(
    cases: &[EvalCase],
    mut convert: impl FnMut(&EvalCase) -> Conversion,
) -> EvalResult {
    let mut r = EvalResult::default();
    for c in cases {
        let conv = convert(c);
        let (bucket, kind_map, prov_map) = (
            r.by_category.entry(c.category.clone()).or_default(),
            r.by_kind.entry(c.kind.clone()).or_default(),
            r.by_provenance.entry(c.provenance.clone()).or_default(),
        );
        let mut one = Agg::default();
        if c.expected.is_empty() {
            one.unknown = 1;
            if conv.dict_cands != 0 {
                r.hallucinations += 1;
                r.unknown_exact += usize::from(conv.exact_cands != 0);
                r.unknown_prefix += usize::from(conv.exact_cands == 0);
            } else if !conv.input_limit && !conv.convert_failed {
                one.unknown_ok = 1;
            } else {
                r.unknown_refused += 1;
            }
        } else {
            one.known = 1;
            let rank = conv
                .texts
                .iter()
                .position(|t| t.as_deref() == Some(&c.expected));
            let top1 = conv.texts.first().and_then(Option::as_deref).unwrap_or("");
            one.all.observe(rank, top1, &c.expected);
            if conv.exact_cands == 0 {
                one.unsupported = 1;
                let reason = unsupported_reason(&c.romaji, &c.kind, &conv);
                *one.unsupported_reasons
                    .entry(reason.to_string())
                    .or_default() += 1;
                if rank.is_none() && r.misses.len() < 40 {
                    r.misses.push(Miss {
                        romaji: c.romaji.clone(),
                        expected: c.expected.clone(),
                        top1: top1.to_string(),
                        category: c.category.clone(),
                        kind: format!("unsupported:{reason}"),
                    });
                }
            } else {
                one.supported = 1;
                one.keys += c.romaji.chars().count();
                one.chars += c.expected.chars().count();
                one.dict_cands += conv.dict_cands;
                one.covered.observe(rank, top1, &c.expected);
                if rank.is_none() && r.misses.len() < 40 {
                    r.misses.push(Miss {
                        romaji: c.romaji.clone(),
                        expected: c.expected.clone(),
                        top1: top1.to_string(),
                        category: c.category.clone(),
                        kind: "ranking".into(),
                    });
                }
            }
        }
        r.overall.merge(&one);
        bucket.merge(&one);
        kind_map.merge(&one);
        prov_map.merge(&one);
    }
    r
}

fn pct(a: usize, b: usize) -> f64 {
    100.0 * a as f64 / b.max(1) as f64
}

fn metric(value: Option<f64>, percentage: bool) -> String {
    match value {
        Some(v) if percentage => format!("{:.1}%", 100.0 * v),
        Some(v) => format!("{v:.3}"),
        None => "n/a".into(),
    }
}

fn agg_row(name: &str, a: &Agg) -> String {
    let fields = |scores: &Scores, count| {
        let top = [1, 3, 5].map(|k| {
            metric(
                (count != 0).then(|| scores.hits(k) as f64 / count as f64),
                true,
            )
        });
        format!(
            "{} / {} / {} | {} | {}",
            top[0],
            top[1],
            top[2],
            metric(scores.mrr(count), false),
            metric(scores.cer(), true)
        )
    };
    format!(
        "| {name} | {} | {} | {} | {} |",
        a.known,
        a.supported,
        fields(&a.all, a.known),
        fields(&a.covered, a.supported)
    )
}

/// Markdown report body (`meta` lines go under the title).
pub fn to_markdown(r: &EvalResult, meta: &[String]) -> String {
    let mut s = String::from("# Independent conversion-quality evaluation\n\n");
    for m in meta {
        s.push_str(m);
        s.push('\n');
    }
    s.push_str(&format!(
        "\nCases: **{} known** ({} with exact coverage, {} without exact coverage) + **{} unknown** = **{}** total.\n\n",
        r.overall.known,
        r.overall.supported,
        r.overall.unsupported,
        r.overall.unknown,
        r.overall.known + r.overall.unknown
    ));
    s.push_str(&format!(
        "Exact dictionary coverage: **{:.1}%**. Keystroke efficiency: **{:.2}** romaji keys per reference character (covered). Candidate diversity: **{:.2}** dictionary candidates per covered case.\n\n",
        pct(r.overall.supported, r.overall.known),
        r.overall.keys as f64 / r.overall.chars.max(1) as f64,
        r.overall.dict_cands as f64 / r.overall.supported.max(1) as f64,
    ));
    s.push_str(&format!(
        "Unknown-word graceful rate (no dictionary candidate claimed): **{}/{} ({:.1}%)**; \
         dictionary claims: {} ({} exact, {} prefix); refused: {}.\n\n",
        r.overall.unknown_ok,
        r.overall.unknown,
        pct(r.overall.unknown_ok, r.overall.unknown),
        r.hallucinations,
        r.unknown_exact,
        r.unknown_prefix,
        r.unknown_refused,
    ));
    if !r.overall.unsupported_reasons.is_empty() {
        s.push_str("No exact dictionary candidate (diagnostic categories):\n\n");
        for (k, v) in &r.overall.unsupported_reasons {
            s.push_str(&format!("- `{k}`: {v}\n"));
        }
        s.push('\n');
    }
    s.push_str("| group | known | covered | Top-1/3/5 all | MRR@5 all | CER all | Top-1/3/5 covered | MRR@5 covered | CER covered |\n|---|---|---|---|---|---|---|---|---|\n");
    s.push_str(&agg_row("overall", &r.overall));
    s.push('\n');
    for (name, a) in &r.by_kind {
        s.push_str(&agg_row(&format!("kind:{name}"), a));
        s.push('\n');
    }
    for (name, a) in &r.by_provenance {
        s.push_str(&agg_row(&format!("prov:{name}"), a));
        s.push('\n');
    }
    for (name, a) in &r.by_category {
        s.push_str(&agg_row(name, a));
        s.push('\n');
    }
    if !r.misses.is_empty() {
        s.push_str(&format!(
            "\nFirst {} misses (of the run; full accounting above):\n\n",
            r.misses.len()
        ));
        for m in &r.misses {
            s.push_str(&format!(
                "- `{}` exp `{}` top1 `{}` [{}] {}\n",
                m.romaji, m.expected, m.top1, m.category, m.kind
            ));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ok_and_err() {
        let ok = parse_corpus("nihon\t日本\tcommon\tai\tword\n#\n\nkoyuu\t\tunknown\tai\tword\n")
            .unwrap();
        assert_eq!(ok.len(), 2);
        assert_eq!(ok[1].expected, "");
        let err = parse_corpus("bad line without tabs\n").unwrap_err();
        assert_eq!(err.len(), 1);
    }

    #[test]
    fn cer_and_edit_distance() {
        assert_eq!(edit_distance(&[], &[]), 0);
        assert_eq!(edit_distance(&['あ'], &[]), 1);
        assert_eq!(edit_distance(&['あ', 'い'], &['あ', 'う']), 1);
        assert_eq!(cer_x10k("日本", "日本"), 0);
        assert_eq!(cer_x10k("二本", "日本"), 5_000);
        assert_eq!(cer_x10k("", "日本"), 10_000);
    }

    #[test]
    fn unsupported_reason_classification() {
        let c = Conversion::default();
        assert_eq!(
            unsupported_reason("2024nen", "word", &c),
            "numeric-normalization"
        );
        assert_eq!(
            unsupported_reason("kyou ha", "sentence", &c),
            "multi-bunsetsu-coverage"
        );
        assert_eq!(
            unsupported_reason("hozaimono", "word", &c),
            "no-exact-reading-coverage"
        );
        let lim = Conversion {
            input_limit: true,
            ..Conversion::default()
        };
        assert_eq!(unsupported_reason("anything", "word", &lim), "input-limit");
    }

    #[test]
    fn evaluate_against_built_dict() {
        // Self-authored tiny dictionary (tests must not depend on third-party data).
        let entries = vec![
            ime_builder::Entry {
                reading: "ねこ".into(),
                surface: "猫".into(),
                freq: 1000,
                pos: "名詞".into(),
            },
            ime_builder::Entry {
                reading: "ねこ".into(),
                surface: "子猫".into(),
                freq: 500,
                pos: "名詞".into(),
            },
        ];
        let dict = ime_builder::build_vec(&entries).unwrap();
        let cases = parse_corpus(
            "neko\t猫\tcommon\tai\tword\n\
             neko\t子猫\tcommon\tai\tword\n\
             nezu\t鼠\tcommon\tai\tword\n\
             nyaanyan\t\tunknown\tai\tword\n",
        )
        .unwrap();
        let opened = ime_dict::Dict::open(&dict).unwrap();
        let r = evaluate(&opened, &cases);
        assert_eq!(r.overall.known, 3);
        assert_eq!(r.overall.supported, 2); // nezu -> no dict candidate
        assert_eq!(r.overall.unsupported, 1);
        assert_eq!(
            r.overall
                .unsupported_reasons
                .get("no-exact-reading-coverage"),
            Some(&1)
        );
        // Exact matches rank first (KKC order): 猫 r1, 子猫 r2.
        assert_eq!(r.overall.all.hits(1), 1);
        assert_eq!(r.overall.all.hits(2), 2); // cumulative
        assert_eq!(r.overall.all.mrr(3), Some(0.5));
        assert_eq!(r.overall.covered.mrr(2), Some(0.75));
        // CER: 猫 vs 猫 = 0; 猫 vs 子猫 = 1/2 chars = 5000.
        assert_eq!(r.overall.covered.cer(), Some(1.0 / 3.0));
        assert_eq!(r.overall.unknown, 1);
        assert_eq!(r.overall.unknown_ok, 1);
        assert_eq!(r.misses.len(), 1); // only nezu (unsupported)
        let md = to_markdown(&r, &["meta: test".into()]);
        assert!(md.contains("Top-1"));
    }

    #[test]
    fn rank_vector_merge_and_undefined_populations() {
        // Ranks 1, 3, 5, miss, miss: RR sum = 23/15. The last miss is
        // outside exact coverage. Corpus CER is (0+1+1+2+1)/(1+2+2+2+1).
        let mut left = Scores::default();
        left.observe(Some(0), "猫", "猫");
        left.observe(Some(2), "二本", "日本");
        let mut right = Scores::default();
        right.observe(Some(4), "昨日", "今日");
        right.observe(None, "", "東京");
        left.merge(&right);
        assert_eq!([left.hits(1), left.hits(3), left.hits(5)], [1, 2, 3]);
        assert!((left.mrr(4).unwrap() - 23.0 / 60.0).abs() < 1e-12);
        left.observe(None, "", "犬");
        assert!((left.mrr(5).unwrap() - 23.0 / 75.0).abs() < 1e-12);
        assert_eq!(left.cer(), Some(5.0 / 8.0));
        assert_eq!(Scores::default().mrr(0), None);
        assert_eq!(Scores::default().cer(), None);
    }

    #[test]
    fn fallback_and_prefix_cover_entire_input_for_scoring() {
        let dict = ime_builder::build_vec(&[ime_builder::Entry {
            reading: "ねこ".into(),
            surface: "猫".into(),
            freq: 1,
            pos: "名詞".into(),
        }])
        .unwrap();
        let opened = ime_dict::Dict::open(&dict).unwrap();
        let cases = parse_corpus("nekoga\t猫が\tcommon\thuman\tword\nnekoga\t猫\tcommon\thuman\tword\nnezu\tねず\tcommon\thuman\tword\nnekoga\t\tunknown\thuman\tword\n").unwrap();
        let r = evaluate(&opened, &cases);
        assert_eq!(r.overall.all.hits(1), 2);
        assert_eq!(r.overall.unsupported, 3);
        assert_eq!(r.overall.covered.mrr(0), None);
        assert_eq!(r.hallucinations, 1);
        assert_eq!(r.unknown_prefix, 1);
    }
}
