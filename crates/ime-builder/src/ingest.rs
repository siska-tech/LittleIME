//! Real-dictionary ingestion: Mozc `dictionary_oss` TSVs and
//! SudachiDict raw CSVs -> the normalized TSV consumed by the existing
//! deterministic build pipeline (`reading<TAB>surface<TAB>freq<TAB>pos`).
//!
//! This module is pure (no I/O): the CLI supplies file contents so every
//! transform is unit-testable on self-authored inline data.
//!
//! Weight rule (documented, rank-preserving): source costs are MeCab-style
//! (lower = better). If the accepted cost range fits `0..=65535` the mapping
//! `freq = 65535 - (cost - min_cost)` is used (injective, no ties created);
//! otherwise the proportional normalization of [`crate::sources`] applies.
//! Mozc and Sudachi costs/POS are *not* interchangeable across sources;
//! profiles are always built from a single source.

use std::collections::HashMap;

/// Longest surface/reading accepted by LIDC v1 (u8 length fields).
pub use ime_dict::format::MAX_STRING_LEN;

/// One normalized output row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Hiragana reading (validator-compatible).
    pub reading: String,
    /// Surface form.
    pub surface: String,
    /// Normalized LIDC frequency 0..=65535 (higher = more common).
    pub freq: u16,
    /// POS label (source semantics).
    pub pos: String,
}

impl Row {
    /// Normalized TSV line.
    pub fn to_tsv_line(&self) -> String {
        format!(
            "{}\t{}\t{}\t{}",
            self.reading, self.surface, self.freq, self.pos
        )
    }
}

/// Deterministic counters describing one ingestion run.
#[derive(Debug, Clone, Default)]
pub struct IngestStats {
    /// Physical data records examined (after headers/comments).
    pub rows_seen: usize,
    /// Rows that passed validation and survived dedup.
    pub accepted: usize,
    /// Rows whose reading failed kana/length validation.
    pub skipped_reading: usize,
    /// Rows whose surface was empty / too long / contained control chars.
    pub skipped_surface: usize,
    /// Structural reference rows (`#N` index form).
    pub skipped_ref: usize,
    /// Rows with an unparsable cost column.
    pub skipped_cost: usize,
    /// Rows whose POS id was unknown (Mozc only).
    pub skipped_pos: usize,
    /// `(reading, surface)` duplicates collapsed (lowest-cost copy kept).
    pub dup_collapsed: usize,
    /// Minimum accepted raw source cost (0 if none).
    pub cost_min: i64,
    /// Maximum accepted raw source cost (0 if none).
    pub cost_max: i64,
}

fn valid_hiragana(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_STRING_LEN
        && s.chars()
            .all(|c| matches!(c as u32, 0x3041..=0x3096 | 0x30FC))
}

fn valid_surface(s: &str) -> bool {
    // A surface that is empty or becomes empty/shorter when trimmed must be
    // rejected here: the downstream TSV parser trims fields, so a
    // whitespace-only surface (SudachiDict has e.g. `" "`) would fail closed
    // at build time instead of being reported in ingest stats.
    !s.is_empty()
        && s.len() <= MAX_STRING_LEN
        && !s.contains(['\t', '\r', '\n'])
        && !s.trim().is_empty()
        && s.trim() == s
}

/// Katakana -> hiragana for readings (0x30A1..=0x30FA shift by 0x60; the
/// prolonged-sound mark U+30FC is kept). Other characters pass through and
/// are rejected later by [`valid_hiragana`].
pub fn katakana_to_hiragana(s: &str) -> String {
    s.chars()
        .map(|c| {
            let cp = c as u32;
            if (0x30A1..=0x30FA).contains(&cp) {
                char::from_u32(cp - 0x60).unwrap_or(c)
            } else {
                c
            }
        })
        .collect()
}

/// Port of Sudachi's `Unescape.unescape`: resolves `\uXXXX` and `\u{...}`.
pub fn unescape(s: &str) -> String {
    if !s.contains("\\u") {
        return s.to_string();
    }
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0usize;
    'outer: while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() && (b[i + 1] == b'u' || b[i + 1] == b'U') {
            let mut j = i + 2;
            if j < b.len() && b[j] == b'{' {
                j += 1;
                let start = j;
                while j < b.len() && b[j] != b'}' {
                    if !(b[j] as char).is_ascii_hexdigit() {
                        out.push('\\');
                        i += 1;
                        continue 'outer;
                    }
                    j += 1;
                }
                if j >= b.len() {
                    out.push('\\');
                    i += 1;
                    continue 'outer;
                }
                if let Ok(cp) = u32::from_str_radix(&s[start..j], 16) {
                    if let Some(c) = char::from_u32(cp) {
                        out.push(c);
                        i = j + 1;
                        continue;
                    }
                }
                out.push('\\');
                i += 1;
                continue;
            }
            if j + 4 <= b.len() && b[j..j + 4].iter().all(u8::is_ascii_hexdigit) {
                if let Ok(cp) = u32::from_str_radix(&s[j..j + 4], 16) {
                    if let Some(c) = char::from_u32(cp) {
                        out.push(c);
                        i = j + 4;
                        continue;
                    }
                }
            }
        }
        // Copy one char (byte-wise push is safe on valid UTF-8 slices).
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

// ---------------------------------------------------------------------------
// Mozc dictionary_oss
// ---------------------------------------------------------------------------

/// Parses Mozc `id.def`: lines `<id> <POS1,POS2,...,POS7>`.
pub fn parse_mozc_id_def(text: &str) -> HashMap<u32, String> {
    let mut map = HashMap::new();
    for line in text.lines() {
        if let Some((id, pos)) = line.split_once(' ') {
            if let Ok(id) = id.trim().parse::<u32>() {
                map.insert(id, simplify_pos(pos.trim()));
            }
        }
    }
    map
}

/// Drops trailing `*` POS levels; keeps at least one level.
pub fn simplify_pos(pos: &str) -> String {
    let mut parts: Vec<&str> = pos.split(',').collect();
    while parts.len() > 1 && *parts.last().unwrap() == "*" {
        parts.pop();
    }
    parts.join(",")
}

/// One Mozc dictionary line: `key\tleft\ttright\tcost\tsurface[\tannotation]`.
/// Returns `(reading, cost, surface, left_id)`; `None` on malformed lines.
fn mozc_fields(line: &str) -> Option<(&str, i64, &str, u32)> {
    let mut cols = line.split('\t');
    let key = cols.next()?;
    let left = cols.next()?.parse::<u32>().ok()?;
    let _right = cols.next()?;
    let cost = cols.next()?.parse::<i64>().ok()?;
    let surface = cols.next()?;
    Some((key, cost, surface, left))
}

/// Ingests Mozc `dictionary_oss` files.
///
/// * `id_def`   — contents of `id.def`.
/// * `files`    — `(name, contents)` pairs; iterate in the given order
///   (the CLI sorts by file name for determinism).
/// * `pos_level` — keep only the first N POS levels (0 = keep all).
pub fn ingest_mozc(
    id_def: &str,
    files: &[(String, String)],
    pos_level: usize,
) -> (Vec<Row>, IngestStats) {
    let posmap = parse_mozc_id_def(id_def);
    let mut stats = IngestStats::default();
    // (reading, surface) -> (best_cost, pos of best-cost row)
    let mut best: HashMap<(String, String), (i64, String)> = HashMap::new();
    let mut order: Vec<(String, String)> = Vec::new();

    for (_name, text) in files {
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            stats.rows_seen += 1;
            let Some((key, cost, surface, left)) = mozc_fields(line) else {
                stats.skipped_cost += 1; // unparsable numeric/id columns
                continue;
            };
            let reading = key.trim();
            if !valid_hiragana(reading) {
                stats.skipped_reading += 1;
                continue;
            }
            if !valid_surface(surface) {
                stats.skipped_surface += 1;
                continue;
            }
            let pos = match posmap.get(&left) {
                Some(p) => {
                    if pos_level > 0 {
                        simplify_pos(&p.split(',').take(pos_level).collect::<Vec<_>>().join(","))
                    } else {
                        p.clone()
                    }
                }
                None => {
                    stats.skipped_pos += 1;
                    continue;
                }
            };
            let key2 = (reading.to_string(), surface.to_string());
            match best.get_mut(&key2) {
                Some(v) => {
                    if cost < v.0 {
                        v.0 = cost;
                        v.1 = pos;
                    }
                    stats.dup_collapsed += 1;
                }
                None => {
                    best.insert(key2.clone(), (cost, pos));
                    order.push(key2);
                }
            }
        }
    }

    let (cost_min, cost_max) = if order.is_empty() {
        (0, 0)
    } else {
        let mut mn = i64::MAX;
        let mut mx = i64::MIN;
        for k in &order {
            let c = best[k].0;
            mn = mn.min(c);
            mx = mx.max(c);
        }
        (mn, mx)
    };
    stats.cost_min = cost_min;
    stats.cost_max = cost_max;

    let mut rows = Vec::with_capacity(order.len());
    for k in order {
        let (cost, pos) = best.remove(&k).unwrap();
        rows.push(Row {
            reading: k.0,
            surface: k.1,
            freq: map_cost(cost, cost_min, cost_max),
            pos,
        });
    }
    rows.sort_by(|a, b| {
        (a.reading.as_bytes(), a.surface.as_bytes(), a.pos.as_bytes()).cmp(&(
            b.reading.as_bytes(),
            b.surface.as_bytes(),
            b.pos.as_bytes(),
        ))
    });
    stats.accepted = rows.len();
    (rows, stats)
}

// ---------------------------------------------------------------------------
// SudachiDict raw CSV
// ---------------------------------------------------------------------------

/// Streaming RFC-4180 record parser (records may span lines inside double
/// quotes). Invokes `f` per record of raw (still-escaped) fields; the whole
/// input is never duplicated into a record arena.
pub fn sudachi_csv_each(text: &str, mut f: impl FnMut(Vec<String>)) {
    let mut record: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut first_char_of_field = true;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
            first_char_of_field = false;
            continue;
        }
        match c {
            '"' if first_char_of_field => in_quotes = true,
            ',' => {
                record.push(std::mem::take(&mut field));
                first_char_of_field = true;
            }
            '\r' => {}
            '\n' => {
                record.push(std::mem::take(&mut field));
                f(std::mem::take(&mut record));
                first_char_of_field = true;
            }
            c => {
                field.push(c);
                first_char_of_field = false;
            }
        }
    }
    if !field.is_empty() || !record.is_empty() {
        record.push(field);
        f(record);
    }
}

/// Collecting wrapper around [`sudachi_csv_each`] (tests / small inputs).
pub fn sudachi_csv_records(text: &str) -> Vec<Vec<String>> {
    let mut records = Vec::new();
    sudachi_csv_each(text, |r| records.push(r));
    records
}

/// Ingests SudachiDict raw lexicon CSVs (`small_lex.csv` **and**
/// `core_lex.csv` for the core edition — upstream `build.gradle` defines
/// `core: ['small', 'core']`; `full` adds `notcore_lex.csv`). Header rows
/// (starting `IndexForm`) are required per file; dedup and cost mapping are
/// shared across all files of one run.
///
/// Column semantics (Sudachi `RawLexiconReader`):
/// * `IndexForm` — the inflected surface an IME would produce (our surface).
/// * `ReadingForm` — usually katakana; converted to hiragana here.
/// * `Cost` — MeCab-style (lower = better).
/// * Rows whose `IndexForm` starts with `#` are structural word references
///   (`WordRef` line references) and are never typeable surfaces: skipped.
pub fn ingest_sudachi(files: &[(&str, &str)]) -> (Vec<Row>, IngestStats) {
    let mut stats = IngestStats::default();
    let mut col = HashMap::<String, usize>::new();
    let mut best: HashMap<(String, String), (i64, String)> = HashMap::new();
    let mut order: Vec<(String, String)> = Vec::new();

    for (_name, text) in files {
        sudachi_csv_each(text, |rec| {
            if rec.is_empty() {
                return;
            }
            if rec[0] == "IndexForm" {
                for (i, name) in rec.iter().enumerate() {
                    col.insert(name.clone(), i);
                }
                return;
            }
            if col.is_empty() {
                return; // no header seen yet -> fail closed on this file
            }
            let get = |name: &str| -> &str {
                col.get(name)
                    .and_then(|&i| rec.get(i))
                    .map(|s| s.as_str())
                    .unwrap_or("")
            };
            stats.rows_seen += 1;
            let index_form = get("IndexForm");
            if index_form.starts_with('#') {
                stats.skipped_ref += 1;
                return;
            }
            let surface = unescape(index_form);
            if !valid_surface(&surface) {
                stats.skipped_surface += 1;
                return;
            }
            let reading_raw = get("ReadingForm");
            if reading_raw.is_empty() {
                stats.skipped_reading += 1;
                return;
            }
            let reading = katakana_to_hiragana(&unescape(reading_raw));
            if !valid_hiragana(&reading) {
                stats.skipped_reading += 1;
                return;
            }
            let cost = match get("Cost").parse::<i64>() {
                Ok(c) => c,
                Err(_) => {
                    stats.skipped_cost += 1;
                    return;
                }
            };
            let mut pos_parts: Vec<&str> = vec![
                get("POS1"),
                get("POS2"),
                get("POS3"),
                get("POS4"),
                get("POS5"),
                get("POS6"),
            ];
            while pos_parts.len() > 1 && *pos_parts.last().unwrap() == "*" {
                pos_parts.pop();
            }
            let pos = pos_parts.join(",");
            let key = (reading, surface);
            match best.get_mut(&key) {
                Some(v) => {
                    if cost < v.0 {
                        v.0 = cost;
                        v.1 = pos;
                    }
                    stats.dup_collapsed += 1;
                }
                None => {
                    best.insert(key.clone(), (cost, pos));
                    order.push(key);
                }
            }
        });
    }

    let (cost_min, cost_max) = if order.is_empty() {
        (0, 0)
    } else {
        let mut mn = i64::MAX;
        let mut mx = i64::MIN;
        for k in &order {
            let c = best[k].0;
            mn = mn.min(c);
            mx = mx.max(c);
        }
        (mn, mx)
    };
    stats.cost_min = cost_min;
    stats.cost_max = cost_max;

    let mut rows = Vec::with_capacity(order.len());
    for k in order {
        let (cost, pos) = best.remove(&k).unwrap();
        rows.push(Row {
            reading: k.0,
            surface: k.1,
            freq: map_cost(cost, cost_min, cost_max),
            pos,
        });
    }
    rows.sort_by(|a, b| {
        (a.reading.as_bytes(), a.surface.as_bytes(), a.pos.as_bytes()).cmp(&(
            b.reading.as_bytes(),
            b.surface.as_bytes(),
            b.pos.as_bytes(),
        ))
    });
    stats.accepted = rows.len();
    (rows, stats)
}

/// Rank-preserving cost -> freq mapping. Injective when the range fits.
fn map_cost(cost: i64, min: i64, max: i64) -> u16 {
    if max.saturating_sub(min) <= 65_535 {
        (65_535 - (cost - min).clamp(0, 65_535)) as u16
    } else {
        // Proportional fallback (same shape as sources::prepare).
        let m = max.max(1);
        let clamped = cost.clamp(min, max) - min;
        let num = (m - min) as u128; // span
        let v = num - clamped as u128;
        (v * 65_535 / num).min(65_535) as u16
    }
}

// ---------------------------------------------------------------------------
// Deterministic vocabulary profiles
// ---------------------------------------------------------------------------

/// Selection + homophone-distribution statistics for one profile run.
#[derive(Debug, Clone, Default)]
pub struct ProfileStats {
    /// Rows in the input corpus.
    pub input_rows: usize,
    /// Rows written.
    pub selected: usize,
    /// Unique readings in the selection.
    pub unique_readings: usize,
    /// Unique surfaces in the selection.
    pub unique_surfaces: usize,
    /// Max candidates sharing one reading.
    pub max_candidates_per_reading: usize,
    /// Mean candidates per reading (x1000 to stay integral).
    pub mean_candidates_x1000: usize,
    /// p99 candidates per reading (nearest-rank over readings).
    pub p99_candidates_per_reading: usize,
}

/// Deterministic vocabulary selection: order by `freq DESC, reading ASC,
/// surface ASC` (byte order) and keep the first `select` rows. The seed is
/// recorded for protocol compliance; selection itself has no randomness.
pub fn profile(rows: &[Row], select: usize) -> (Vec<Row>, ProfileStats) {
    let mut idx: Vec<usize> = (0..rows.len()).collect();
    idx.sort_by(|&i, &j| {
        rows[j]
            .freq
            .cmp(&rows[i].freq)
            .then_with(|| rows[i].reading.as_bytes().cmp(rows[j].reading.as_bytes()))
            .then_with(|| rows[i].surface.as_bytes().cmp(rows[j].surface.as_bytes()))
    });
    let keep = select.min(rows.len());
    let mut sel: Vec<Row> = idx[..keep].iter().map(|&i| rows[i].clone()).collect();
    sel.sort_by(|a, b| {
        (a.reading.as_bytes(), a.surface.as_bytes())
            .cmp(&(b.reading.as_bytes(), b.surface.as_bytes()))
    });

    let mut s = ProfileStats {
        input_rows: rows.len(),
        selected: sel.len(),
        ..Default::default()
    };
    if !sel.is_empty() {
        let mut readings: Vec<&str> = sel.iter().map(|r| r.reading.as_str()).collect();
        readings.sort_unstable();
        let mut surfaces: Vec<&str> = sel.iter().map(|r| r.surface.as_str()).collect();
        surfaces.sort_unstable();
        s.unique_readings = readings.len() - adjacent_dups(&readings);
        s.unique_surfaces = surfaces.len() - adjacent_dups(&surfaces);
        let mut counts: Vec<usize> = Vec::new();
        let mut run = 1usize;
        for w in readings.windows(2) {
            if w[0] == w[1] {
                run += 1;
            } else {
                counts.push(run);
                run = 1;
            }
        }
        counts.push(run);
        counts.sort_unstable();
        s.max_candidates_per_reading = *counts.last().unwrap();
        let total: usize = counts.iter().sum();
        s.mean_candidates_x1000 = total * 1_000 / s.unique_readings;
        let rank = ((counts.len() as f64 * 0.99).ceil() as usize)
            .max(1)
            .min(counts.len());
        s.p99_candidates_per_reading = counts[rank - 1];
    }
    (sel, s)
}

fn adjacent_dups(sorted: &[&str]) -> usize {
    sorted.windows(2).filter(|w| w[0] == w[1]).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows_text(rows: &[Row]) -> String {
        let mut s = String::new();
        for r in rows {
            s.push_str(&r.to_tsv_line());
            s.push('\n');
        }
        s
    }

    #[test]
    fn unescape_matches_sudachi_semantics() {
        assert_eq!(unescape("& co.\\u002c ltd."), "& co., ltd.");
        assert_eq!(unescape("a\\u3041b"), "aぁb");
        assert_eq!(unescape("a\\u{1F600}b"), "a😀b");
        // Invalid escapes pass through verbatim (regex simply does not match).
        assert_eq!(unescape("a\\uZZZZb"), "a\\uZZZZb");
        assert_eq!(unescape("plain"), "plain");
        assert_eq!(unescape("back\\slash"), "back\\slash");
    }

    #[test]
    fn katakana_shift_and_validation() {
        assert_eq!(katakana_to_hiragana("ネコ"), "ねこ");
        assert_eq!(katakana_to_hiragana("ッヶー"), "っゖー");
        assert!(!valid_hiragana("ネコ"));
        assert!(valid_hiragana("ねこー"));
        assert!(!valid_hiragana("ねこ1"));
        assert!(!valid_hiragana(""));
    }

    #[test]
    fn mozc_basic_mapping_and_pos_join() {
        let id_def =
            "0 BOS/EOS,*,*,*,*,*,*\n1920 名詞,固有名詞,一般,*,*,*,*\n1851 名詞,一般,*,*,*,*,*\n";
        // headerless TSV: key left right cost surface [annotation]
        let d0 = "ねこ\t1851\t1851\t5000\t猫\t名詞\n\
                  ねこ\t1851\t1851\t4000\t猫\t别名wins\n\
                  ねこ\t1851\t1851\t9000\t子猫\t\n\
                  あ\t1851\t1851\t0\t阿\t\n\
                  zz\t1851\t1851\t1000\t漢字\tlatin reading\n\
                  ほげ\t9999\t9999\t1000\t胡瓜\tunknown pos\n";
        let files = vec![
            ("dictionary00.txt".to_string(), d0.to_string()),
            ("dictionary01.txt".to_string(), "".to_string()),
        ];
        let (rows, st) = ingest_mozc(id_def, &files, 0);
        assert_eq!(st.rows_seen, 6);
        assert_eq!(st.skipped_reading, 1); // zz
        assert_eq!(st.skipped_pos, 1); // id 9999
        assert_eq!(st.dup_collapsed, 1); // 猫 duplicate
        assert_eq!(st.accepted, 3);
        assert_eq!(st.cost_min, 0);
        assert_eq!(st.cost_max, 9000);
        // Injective rank-preserving: cost 0 -> 65535, 4000 -> 61535, 9000 -> 56535.
        let r: HashMap<_, _> = rows.iter().map(|r| (r.surface.clone(), r)).collect();
        assert_eq!(r["阿"].freq, 65_535);
        assert_eq!(r["猫"].freq, 61_535);
        assert_eq!(r["子猫"].freq, 56_535);
        assert_eq!(r["猫"].pos, "名詞,一般");
        // Output sorted by reading/surface code points: あ(U+3042) < ねこ;
        // within ねこ: 子猫(U+5B50..) < 猫(U+732B..).
        assert_eq!(rows[0].reading, "あ");
        assert_eq!(rows[1].surface, "子猫");
        assert_eq!(rows[2].surface, "猫");
        // TSV round-trip sanity.
        assert!(rows_text(&rows).contains("\t65535\t"));
    }

    #[test]
    fn mozc_pos_level_truncation() {
        let id_def = "1851 名詞,一般,*,*,*,*,*\n1920 名詞,固有名詞,人名,姓,*,*,*\n";
        let d = "さき\t1920\t1920\t10\t先久\t\n";
        let (rows, _) = ingest_mozc(id_def, &[("d".into(), d.into())], 2);
        assert_eq!(rows[0].pos, "名詞,固有名詞");
    }

    #[test]
    fn sudachi_header_refs_multiline_and_katakana() {
        let csv = "IndexForm,LeftId,RightId,Cost,Headword,POS1,POS2,POS3,POS4,POS5,POS6,ReadingForm,NormalizedForm,DictionaryForm,SplitA,SplitB,WordStructure,SynonymGroups,ReferenceId\n\
                   #9,4785,4785,6000,,名詞,普通名詞,一般,*,*,*,#9,,,,,,005889,\n\
                   日本,3,3,100,日本,名詞,固有名詞,地名,一般,*,*,ニホン,日本,,,,,,,\n\
                   \"& co.\\u002c ltd.\",5,5,15000,& Co.,名詞,普通名詞,助動詞語,*,*,*,,\"a,b\"\n\
                   多行,7,7,200,\"line1\nline2\",名詞,普通名詞,一般,*,*,*,タコウ,,,,,,,\n\
                   読み無し,8,8,300,読み無し,名詞,一般,*,*,*,*,,,,,,,\n";
        let (rows, st) = ingest_sudachi(&[("core_lex.csv", csv)]);
        assert_eq!(st.skipped_ref, 1); // #9 row
        assert_eq!(st.skipped_reading, 2); // & co. (latin reading) + 読み無し (* not kana)
        assert_eq!(st.accepted, 2);
        let nihon = rows.iter().find(|r| r.surface == "日本").unwrap();
        assert_eq!(nihon.reading, "にほん"); // katakana -> hiragana
        assert_eq!(nihon.pos, "名詞,固有名詞,地名,一般");
        assert_eq!(nihon.freq, 65_535); // cost 100 == min
        let takou = rows.iter().find(|r| r.surface == "多行").unwrap();
        assert_eq!(takou.reading, "たこう");
        assert_eq!(takou.freq, 65_435); // 65535 - (200 - 100)
                                        // The multi-line quoted value is the *Headword*, which we never use,
                                        // so both typeable rows survive.
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn sudachi_rejects_multiline_surface() {
        let csv = "IndexForm,Cost,POS1,ReadingForm\n\"表\n面\",10,名詞,ヒョウメン\n";
        let (rows, st) = ingest_sudachi(&[("t", csv)]);
        assert!(rows.is_empty());
        assert_eq!(st.skipped_surface, 1);
    }

    #[test]
    fn rejects_whitespace_only_surface() {
        // SudachiDict small_lex contains an index form that is a single
        // space; it must be rejected at ingest, not at build time.
        let csv = "IndexForm,Cost,POS1,ReadingForm\n\" \",10,記号,スペース\n";
        let (rows, st) = ingest_sudachi(&[("t", csv)]);
        assert!(rows.is_empty());
        assert_eq!(st.skipped_surface, 1);
        // Mozc path shares the validator (reading must be hiragana, like the
        // real dictionary_oss rows that hit this bucket).
        let id_def = "1 名詞,一般,*,*,*,*,*\n";
        let d = "すぺーす\t1\t1\t10\t \n";
        let (rows, st) = ingest_mozc(id_def, &[("d".into(), d.into())], 0);
        assert!(rows.is_empty());
        assert_eq!(st.skipped_surface, 1);
    }

    #[test]
    fn profile_selection_is_deterministic_top_freq() {
        let mk = |r: &str, s: &str, f: u16| Row {
            reading: r.into(),
            surface: s.into(),
            freq: f,
            pos: "名詞".into(),
        };
        let rows = vec![
            mk("ねこ", "猫", 100),
            mk("ねこ", "ネコ", 900),
            mk("いぬ", "犬", 500),
            mk("いぬ", "吠える", 500),
            mk("とり", "鳥", 1),
        ];
        let (sel, st) = profile(&rows, 3);
        assert_eq!(sel.len(), 3);
        // freq desc: 900 ネコ, then the freq-500 いぬ pair; byte-order sort of
        // the selected surfaces puts ネ(E3) first, then 吠(E5), then 犬(E7).
        let mut surfaces: Vec<&str> = sel.iter().map(|r| r.surface.as_str()).collect();
        surfaces.sort();
        assert_eq!(surfaces, vec!["ネコ", "吠える", "犬"]);
        assert_eq!(st.input_rows, 5);
        assert_eq!(st.unique_readings, 2);
        assert_eq!(st.max_candidates_per_reading, 2);
        // Re-running yields identical bytes.
        let (sel2, _) = profile(&rows, 3);
        assert_eq!(rows_text(&sel), rows_text(&sel2));
    }

    #[test]
    fn proportional_fallback_when_range_too_wide() {
        // synthetic wide range
        assert_eq!(map_cost(0, 0, 131_070), 65_535);
        assert_eq!(map_cost(131_070, 0, 131_070), 0);
        let mid = map_cost(65_535, 0, 131_070);
        assert!((32_000..34_000).contains(&mid));
    }
}
