//! Multi-source ingestion and preparation for the LIDC builder.
//!
//! Responsibilities:
//! - Parse TSV and CSV (RFC-4180 quoting) into entries.
//! - Map source POS labels onto LittleIME POS labels.
//! - Normalize MeCab-style costs (lower = better) into LIDC freq
//!   (higher = better), deterministically per source.
//! - Merge sources with deterministic duplicate resolution.
//! - Filter vocabulary with recorded, ordered exclusion reports.
//!
//! Determinism contract: given the same input bytes and config, the merged
//! output and every report are byte-identical (no timestamps, no hash-order
//! iteration anywhere).

use crate::{BuildError, Entry};

/// One configured input source.
#[derive(Debug, Clone)]
pub struct SourceSpec {
    /// Stable short name used in reports and provenance (must not contain
    /// tabs; uniqueness is enforced by the caller).
    pub name: String,
    /// File path (for provenance/manifest; content is passed separately).
    pub path: String,
    /// Input format.
    pub format: SourceFormat,
    /// Interpretation of the weight column.
    pub weight: WeightMode,
    /// Human-readable license note recorded verbatim into provenance.
    pub license_note: String,
}

/// Input file format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceFormat {
    /// `reading<TAB>surface[<TAB>weight][<TAB>pos]`
    Tsv,
    /// `reading,surface[,weight[,pos]]` with RFC-4180 double-quote quoting.
    Csv,
}

/// How the third column is interpreted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeightMode {
    /// Value is a LIDC freq, 0..=65535 (higher = more common).
    Freq,
    /// Value is a MeCab-style cost (lower = better). Converted per source:
    /// `freq = (max_cost - cost) * 65535 / max_cost` using the maximum cost
    /// observed in that source (deterministic after reading it fully).
    Cost,
}

/// A parsed line before weight normalization.
#[derive(Debug, Clone)]
pub struct RawEntry {
    /// 1-based line number in the source (for reports).
    pub line: usize,
    /// Owning source name.
    pub source: String,
    /// Kana reading.
    pub reading: String,
    /// Surface form.
    pub surface: String,
    /// Raw weight value (freq or cost, per the source's `WeightMode`).
    pub weight: i64,
    /// POS label as written in the source.
    pub pos: String,
}

/// Why a line did not reach the dictionary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RejectReason {
    /// Malformed / invalid line (same strings as `BuildError::BadLine`).
    Malformed(String),
    /// Dropped by an explicit filter (`--min-freq`, `--exclude-pos`, caps).
    Filtered(String),
    /// Duplicate `(reading, surface)`; another entry with higher priority
    /// won (`deterministic duplicate resolution`).
    Duplicate,
}

/// One line excluded from the dictionary.
#[derive(Debug, Clone)]
pub struct Exclusion {
    /// Source name.
    pub source: String,
    /// 1-based line number.
    pub line: usize,
    /// Reading (if parseable).
    pub reading: String,
    /// Surface (if parseable).
    pub surface: String,
    /// Reason.
    pub reason: RejectReason,
}

impl Exclusion {
    /// TSV report line (`source\tline\treading\tsurface\treason`).
    pub fn report_line(&self) -> String {
        let reason = match &self.reason {
            RejectReason::Malformed(s) => format!("malformed: {s}"),
            RejectReason::Filtered(s) => format!("filtered: {s}"),
            RejectReason::Duplicate => "duplicate: lower-priority (reading,surface)".to_string(),
        };
        format!(
            "{}\t{}\t{}\t{}\t{}",
            self.source, self.line, self.reading, self.surface, reason
        )
    }
}

/// Default weight when a source omits the weight column.
pub const DEFAULT_FREQ: i64 = 100;

fn validate_strings(
    source: &str,
    _line: usize,
    reading: &str,
    surface: &str,
) -> Result<(), String> {
    if reading.is_empty() || surface.is_empty() {
        return Err("empty reading or surface".into());
    }
    // v1 dictionaries must use kana readings (hiragana + long mark).
    if !reading
        .chars()
        .all(|c| matches!(c as u32, 0x3041..=0x3096 | 0x30FC))
    {
        return Err(format!("reading must be hiragana: {reading}"));
    }
    if reading.len() > ime_dict::format::MAX_STRING_LEN
        || surface.len() > ime_dict::format::MAX_STRING_LEN
    {
        return Err(format!(
            "reading/surface must be <= {} bytes",
            ime_dict::format::MAX_STRING_LEN
        ));
    }
    let _ = source;
    Ok(())
}

fn finish(
    mut entries: Vec<RawEntry>,
    mut exclusions: Vec<Exclusion>,
) -> Result<(Vec<RawEntry>, Vec<Exclusion>), Vec<Exclusion>> {
    entries.sort_by_key(|e| (e.source.clone(), e.line));
    exclusions.sort_by_key(|e| (e.source.clone(), e.line));
    if exclusions.is_empty() {
        Ok((entries, exclusions))
    } else {
        Err(exclusions)
    }
}

/// Parses one source into raw entries. On any malformed line the function
/// returns `Err(exclusions)` containing *all* malformed lines (fail-closed);
/// filter-level exclusions are added later by [`prepare`].
pub fn parse_source(
    spec: &SourceSpec,
    text: &str,
) -> Result<(Vec<RawEntry>, Vec<Exclusion>), Vec<Exclusion>> {
    let mut entries = Vec::new();
    let mut exclusions = Vec::new();
    for (i, raw_line) in text.lines().enumerate() {
        let line = i + 1;
        let l = raw_line.trim_end_matches('\r');
        if l.trim().is_empty() || l.starts_with('#') {
            continue;
        }
        // Header support: any line whose first column is literally
        // `reading` / `読み` (case-insensitive) is skipped.
        {
            let first = match spec.format {
                SourceFormat::Tsv => l.split('\t').next().unwrap_or("").trim(),
                SourceFormat::Csv => l.split(',').next().unwrap_or("").trim(),
            };
            if first.eq_ignore_ascii_case("reading") || first == "読み" {
                continue;
            }
        }
        let cols: Vec<String> = match spec.format {
            SourceFormat::Tsv => l.split('\t').map(|c| c.trim().to_string()).collect(),
            SourceFormat::Csv => match parse_csv_fields(l) {
                Some(fields) => fields,
                None => {
                    exclusions.push(Exclusion {
                        source: spec.name.clone(),
                        line,
                        reading: String::new(),
                        surface: String::new(),
                        reason: RejectReason::Malformed("unbalanced quotes".into()),
                    });
                    continue;
                }
            },
        };
        if cols.len() > 4 {
            exclusions.push(Exclusion {
                source: spec.name.clone(),
                line,
                reading: cols.first().cloned().unwrap_or_default(),
                surface: cols.get(1).cloned().unwrap_or_default(),
                reason: RejectReason::Malformed("too many columns".into()),
            });
            continue;
        }
        let (reading, surface) = if cols.len() >= 2 {
            (cols[0].clone(), cols[1].clone())
        } else {
            exclusions.push(Exclusion {
                source: spec.name.clone(),
                line,
                reading: cols.first().cloned().unwrap_or_default(),
                surface: String::new(),
                reason: RejectReason::Malformed("need at least reading, surface".into()),
            });
            continue;
        };
        let weight = match cols.get(2).map(|s| s.as_str()) {
            None | Some("") => DEFAULT_FREQ,
            Some(s) => match s.parse::<i64>() {
                Ok(v) => v,
                Err(_) => {
                    exclusions.push(Exclusion {
                        source: spec.name.clone(),
                        line,
                        reading,
                        surface,
                        reason: RejectReason::Malformed(format!("bad weight: {s}")),
                    });
                    continue;
                }
            },
        };
        let pos = match cols.get(3).map(|s| s.as_str()) {
            None | Some("") => crate::POS_DEFAULT.to_string(),
            Some(s) => s.to_string(),
        };
        if let Err(reason) = validate_strings(&spec.name, line, &reading, &surface) {
            exclusions.push(Exclusion {
                source: spec.name.clone(),
                line,
                reading,
                surface,
                reason: RejectReason::Malformed(reason),
            });
            continue;
        }
        entries.push(RawEntry {
            line,
            source: spec.name.clone(),
            reading,
            surface,
            weight,
            pos,
        });
    }
    finish(entries, exclusions)
}

/// Minimal single-record CSV field parser (quotes cannot span lines).
pub fn parse_csv_fields(line: &str) -> Option<Vec<String>> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    let mut fresh_field = true;
    while let Some(c) = chars.next() {
        match c {
            '"' if fresh_field => in_quotes = true,
            '"' if in_quotes => {
                if chars.peek() == Some(&'"') {
                    cur.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            }
            ',' if !in_quotes => {
                fields.push(std::mem::take(&mut cur));
                fresh_field = true;
                continue;
            }
            c => {
                cur.push(c);
                fresh_field = false;
            }
        }
    }
    if in_quotes {
        return None;
    }
    fields.push(cur);
    Some(fields)
}

/// Filters + weight normalization + POS mapping configuration.
#[derive(Debug, Clone, Default)]
pub struct PrepareConfig {
    /// Drop entries whose normalized freq is below this value.
    pub min_freq: Option<u16>,
    /// POS labels (post-mapping) to exclude entirely.
    pub exclude_pos: Vec<String>,
    /// Hard cap on merged entry count (deterministic: keep canonical-first).
    pub max_entries: Option<usize>,
    /// POS label mapping, applied after parsing (`source label -> lidc
    /// label`). Labels not present pass through unchanged.
    pub pos_map: Vec<(String, String)>,
}

/// Applies cost normalization (per source), POS mapping, and filters.
/// Returns merged, still-unsorted entries plus exclusions in stable order.
pub fn prepare(
    specs: &[SourceSpec],
    raw: Vec<RawEntry>,
    cfg: &PrepareConfig,
) -> (Vec<Entry>, Vec<Exclusion>) {
    // Per-source maximum cost for Cost normalization (deterministic).
    let mut max_cost: Vec<(String, i64)> = Vec::new();
    for e in &raw {
        let is_cost = specs
            .iter()
            .any(|s| s.name == e.source && s.weight == WeightMode::Cost);
        if !is_cost {
            continue;
        }
        match max_cost.iter_mut().find(|(n, _)| *n == e.source) {
            Some((_, m)) => *m = (*m).max(e.weight),
            None => max_cost.push((e.source.clone(), e.weight)),
        }
    }
    let norm_freq = |e: &RawEntry| -> u16 {
        let mode = specs.iter().find(|s| s.name == e.source).map(|s| s.weight);
        match mode {
            Some(WeightMode::Cost) => {
                let m = max_cost
                    .iter()
                    .find(|(n, _)| *n == e.source)
                    .map(|(_, m)| *m)
                    .unwrap_or(1)
                    .max(1);
                let clamped = e.weight.clamp(0, m);
                let num = (m - clamped) as u128 * 65535;
                (num / m.max(1) as u128).min(65535) as u16
            }
            _ => e.weight.clamp(0, 65535) as u16,
        }
    };
    let map_pos = |p: &str| -> String {
        cfg.pos_map
            .iter()
            .find(|(from, _)| from == p)
            .map(|(_, to)| to.clone())
            .unwrap_or_else(|| p.to_string())
    };

    let mut out = Vec::new();
    let mut exclusions = Vec::new();
    for e in raw {
        let freq = norm_freq(&e);
        let pos = map_pos(&e.pos);
        if let Some(min) = cfg.min_freq {
            if freq < min {
                exclusions.push(Exclusion {
                    source: e.source,
                    line: e.line,
                    reading: e.reading,
                    surface: e.surface,
                    reason: RejectReason::Filtered(format!("freq {freq} < min {min}")),
                });
                continue;
            }
        }
        if cfg.exclude_pos.contains(&pos) {
            exclusions.push(Exclusion {
                source: e.source,
                line: e.line,
                reading: e.reading,
                surface: e.surface,
                reason: RejectReason::Filtered(format!("pos excluded: {pos}")),
            });
            continue;
        }
        out.push(Entry {
            reading: e.reading,
            surface: e.surface,
            freq,
            pos,
        });
    }
    let (merged, dedup_exclusions) = dedup(out);
    exclusions.extend(dedup_exclusions);

    // Deterministic cap: canonical order, keep the first `max_entries`.
    let merged = if let Some(cap) = cfg.max_entries {
        if merged.len() > cap {
            let mut m = merged;
            crate::canonical_sort(&mut m);
            let dropped: Vec<Entry> = m.split_off(cap);
            for e in dropped {
                exclusions.push(Exclusion {
                    source: String::from("(merged)"),
                    line: 0,
                    reading: e.reading,
                    surface: e.surface,
                    reason: RejectReason::Filtered(format!("over max_entries {cap}")),
                });
            }
            m
        } else {
            merged
        }
    } else {
        merged
    };
    // Stable report order.
    exclusions.sort_by(|a, b| {
        (
            a.source.as_str(),
            a.line,
            a.reading.as_str(),
            a.surface.as_str(),
        )
            .cmp(&(
                b.source.as_str(),
                b.line,
                b.reading.as_str(),
                b.surface.as_str(),
            ))
    });
    (merged, exclusions)
}

/// Deterministic duplicate resolution for `(reading, surface)`:
/// keep the highest freq; ties keep the entry that appeared first in input
/// order. Winner/loser assignment never depends on hash or sort stability.
fn dedup(entries: Vec<Entry>) -> (Vec<Entry>, Vec<Exclusion>) {
    let mut idx: Vec<usize> = (0..entries.len()).collect();
    idx.sort_by(|&i, &j| {
        entries[i]
            .reading
            .as_bytes()
            .cmp(entries[j].reading.as_bytes())
            .then_with(|| {
                entries[i]
                    .surface
                    .as_bytes()
                    .cmp(entries[j].surface.as_bytes())
            })
            .then(entries[j].freq.cmp(&entries[i].freq))
            .then(i.cmp(&j))
    });
    let mut winners: Vec<Entry> = Vec::with_capacity(entries.len());
    let mut losers: Vec<Exclusion> = Vec::new();
    let mut prev: Option<(&str, &str)> = None;
    for &i in &idx {
        let key = (entries[i].reading.as_str(), entries[i].surface.as_str());
        if prev == Some(key) {
            losers.push(Exclusion {
                source: String::from("(merged)"),
                line: 0,
                reading: entries[i].reading.clone(),
                surface: entries[i].surface.clone(),
                reason: RejectReason::Duplicate,
            });
        } else {
            winners.push(entries[i].clone());
            prev = Some(key);
        }
    }
    (winners, losers)
}

/// Parses a POS mapping file (`sourceLabel<TAB>lidcLabel` per line).
pub fn parse_pos_map(text: &str) -> Result<Vec<(String, String)>, Vec<BuildError>> {
    let mut out = Vec::new();
    let mut errs = Vec::new();
    for (i, l) in text.lines().enumerate() {
        let l = l.trim_end_matches('\r');
        if l.trim().is_empty() || l.starts_with('#') {
            continue;
        }
        match l.split_once('\t') {
            Some((from, to)) => out.push((from.trim().to_string(), to.trim().to_string())),
            None => errs.push(BuildError::BadLine {
                line: i + 1,
                reason: "posmap needs sourceLabel<TAB>lidcLabel".into(),
            }),
        }
    }
    if errs.is_empty() {
        Ok(out)
    } else {
        Err(errs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str, format: SourceFormat, weight: WeightMode) -> SourceSpec {
        SourceSpec {
            name: name.into(),
            path: format!("{name}.data"),
            format,
            weight,
            license_note: "test".into(),
        }
    }

    #[test]
    fn csv_quoting_and_header() {
        let text = "reading,surface,freq,pos\nねこ,猫,5,\"名詞,副詞\"\nせい,西,10,\n";
        let (e, ex) = parse_source(&spec("s", SourceFormat::Csv, WeightMode::Freq), text).unwrap();
        assert!(ex.is_empty());
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].pos, "名詞,副詞");
        assert_eq!(e[1].pos, crate::POS_DEFAULT);
    }

    #[test]
    fn cost_normalization_deterministic() {
        let text = "ねこ\t猫\t3000\nねこ\t子猫\t9000\n";
        let (raw, _) = parse_source(&spec("m", SourceFormat::Tsv, WeightMode::Cost), text).unwrap();
        let (out, ex) = prepare(
            &[spec("m", SourceFormat::Tsv, WeightMode::Cost)],
            raw,
            &PrepareConfig::default(),
        );
        assert!(ex.is_empty());
        // cost 3000 -> higher freq than cost 9000 (max 9000).
        let cat = out.iter().find(|e| e.surface == "猫").unwrap();
        let kit = out.iter().find(|e| e.surface == "子猫").unwrap();
        assert_eq!(cat.freq, (6_000u64 * 65_535 / 9_000) as u16);
        assert_eq!(kit.freq, 0);
    }

    #[test]
    fn dedup_keeps_highest_freq() {
        let a = spec("a", SourceFormat::Tsv, WeightMode::Freq);
        let raw = vec![
            RawEntry {
                line: 1,
                source: "a".into(),
                reading: "ねこ".into(),
                surface: "猫".into(),
                weight: 100,
                pos: "名詞".into(),
            },
            RawEntry {
                line: 2,
                source: "a".into(),
                reading: "ねこ".into(),
                surface: "猫".into(),
                weight: 300,
                pos: "名詞".into(),
            },
        ];
        let (out, ex) = prepare(&[a], raw, &PrepareConfig::default());
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].freq, 300);
        assert_eq!(ex.len(), 1);
        assert_eq!(ex[0].reason, RejectReason::Duplicate);
    }

    #[test]
    fn filters_and_pos_map_reported() {
        let text = "ねこ\t猫\t10\tN\nほにゃらら\t幻\t999\tSYM\nほん\t本\t800\tN\n";
        let s = spec("s", SourceFormat::Tsv, WeightMode::Freq);
        let (raw, _) = parse_source(&s, text).unwrap();
        let cfg = PrepareConfig {
            min_freq: Some(50),
            exclude_pos: vec!["記号".into()],
            pos_map: vec![("SYM".into(), "記号".into())],
            ..Default::default()
        };
        let (out, ex) = prepare(&[s], raw, &cfg);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].surface, "本");
        assert_eq!(ex.len(), 2);
        assert!(matches!(
            ex[0].reason,
            RejectReason::Filtered(ref s) if s.contains("min")
        ));
        assert!(matches!(
            ex[1].reason,
            RejectReason::Filtered(ref s) if s.contains("pos excluded")
        ));
    }

    #[test]
    fn malformed_lines_all_reported() {
        let text = "ねこ\t猫\nonlyone\nabc\t漢字\n";
        let s = spec("s", SourceFormat::Tsv, WeightMode::Freq);
        let ex = parse_source(&s, text).unwrap_err();
        assert_eq!(ex.len(), 2);
    }
}
