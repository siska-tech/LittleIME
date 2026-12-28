//! # ime-builder
//!
//! Host-side (`std`) reproducible dictionary builder for the LIDC format.
//! Dependency direction is strictly host -> core; the runtime core never
//! depends on this crate.
//!
//! Determinism contract (tested):
//! - Entries are canonicalized by sorting `(reading asc, freq desc,
//!   surface asc)`.
//! - No timestamps or environment data enter `dictionary.bin`.
//! - The same input bytes always produce the same output bytes.
//!
//! TSV input format (UTF-8, one entry per line):
//!
//! ```text
//! # comment lines start with '#'
//! 読み<TAB>表記[<TAB>freq 0..=65535][<TAB>品詞]
//! ```

pub mod ingest;
pub mod prototype;
pub mod sha256;
pub mod sources;

use ime_dict::format::{
    build_entry_bytes, build_header_bytes, Header, ENTRY_LEN, FORMAT_VERSION, HEADER_LEN,
    MAX_ENTRIES, MAX_STRING_LEN,
};
use ime_dict::{crc32, Dict, DictError};

/// Default POS label for entries without an explicit one.
pub const POS_DEFAULT: &str = "語彙";

/// One lexical entry under construction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Reading (kana).
    pub reading: String,
    /// Surface form.
    pub surface: String,
    /// Usage weight; higher = more common.
    pub freq: u16,
    /// POS label.
    pub pos: String,
}

/// Build statistics (also written to `dictionary.stats.json`).
#[derive(Debug, Clone, Default)]
pub struct Stats {
    /// Total output size in bytes.
    pub total_bytes: usize,
    /// Header size.
    pub header_bytes: usize,
    /// Index array size.
    pub index_bytes: usize,
    /// String pool size.
    pub pool_bytes: usize,
    /// POS table size.
    pub pos_bytes: usize,
    /// Number of entries.
    pub entry_count: usize,
    /// Distinct readings.
    pub unique_reading_count: usize,
    /// Distinct surfaces.
    pub unique_surface_count: usize,
    /// Computed dictionary identity.
    pub dict_id: u32,
}

/// Builder errors with line-level detail where applicable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildError {
    /// Input line N is malformed (`line`, `reason`).
    BadLine {
        /// 1-based line number.
        line: usize,
        /// Human-readable reason.
        reason: String,
    },
    /// A duplicate `(reading, surface)` pair exists.
    Duplicate {
        /// 1-based line number.
        line: usize,
    },
    /// Too many entries.
    TooManyEntries,
    /// The assembled dictionary failed reader validation.
    ReaderRejected(DictError),
}

/// Parses TSV source text into entries (source order preserved; sorting is
/// done by [`build_vec`]).
pub fn parse_tsv(text: &str) -> Result<Vec<Entry>, Vec<BuildError>> {
    let mut out = Vec::new();
    let mut errors = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = i + 1;
        let l = raw.trim_end_matches(['\r']);
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let mut cols = l.split('\t');
        let (reading, surface) = match (cols.next(), cols.next()) {
            (Some(r), Some(s)) => (r.trim(), s.trim()),
            _ => {
                errors.push(BuildError::BadLine {
                    line,
                    reason: "need at least reading<TAB>surface".into(),
                });
                continue;
            }
        };
        let freq = match cols.next() {
            None | Some("") => 100,
            Some(f) => match f.trim().parse::<u16>() {
                Ok(v) => v,
                Err(_) => {
                    errors.push(BuildError::BadLine {
                        line,
                        reason: format!("bad freq: {f}"),
                    });
                    continue;
                }
            },
        };
        let pos = match cols.next() {
            None | Some("") => POS_DEFAULT.to_string(),
            Some(p) => p.trim().to_string(),
        };
        if reading.is_empty() || surface.is_empty() {
            errors.push(BuildError::BadLine {
                line,
                reason: "empty reading or surface".into(),
            });
            continue;
        }
        // v1 dictionaries must use kana readings (hiragana + long mark).
        // Katakana-only entries carry a hiragana reading and a katakana
        // surface. Numeric readings arrive with dynamic conversion
        // and will relax this check explicitly.
        if !reading
            .chars()
            .all(|c| matches!(c as u32, 0x3041..=0x3096 | 0x30FC))
        {
            errors.push(BuildError::BadLine {
                line,
                reason: format!("reading must be hiragana: {reading}"),
            });
            continue;
        }
        if reading.len() > MAX_STRING_LEN || surface.len() > MAX_STRING_LEN {
            errors.push(BuildError::BadLine {
                line,
                reason: format!("reading/surface must be <= {MAX_STRING_LEN} bytes"),
            });
            continue;
        }
        if cols.next().is_some() {
            errors.push(BuildError::BadLine {
                line,
                reason: "too many columns".into(),
            });
            continue;
        }
        out.push(Entry {
            reading: reading.into(),
            surface: surface.into(),
            freq,
            pos,
        });
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors)
    }
}

/// Canonical sort: reading asc, freq desc, surface asc. Total order over
/// distinct entries; guarantees reproducible output and deterministic
/// reader-side tie behavior. Exposed crate-internal for deterministic
/// capping in `sources::prepare`.
pub(crate) fn canonical_sort(entries: &mut [Entry]) {
    entries.sort_by(|a, b| {
        a.reading
            .as_bytes()
            .cmp(b.reading.as_bytes())
            .then(b.freq.cmp(&a.freq))
            .then(a.surface.as_bytes().cmp(b.surface.as_bytes()))
    });
}

/// Builds LIDC dictionary bytes.
pub fn build_vec(entries: &[Entry]) -> Result<Vec<u8>, BuildError> {
    if entries.is_empty() {
        return Err(BuildError::TooManyEntries); // empty dictionary rejected by reader anyway
    }
    if entries.len() > MAX_ENTRIES as usize {
        return Err(BuildError::TooManyEntries);
    }
    let mut sorted = entries.to_vec();
    // Detect duplicates before sorting ties together.
    {
        let mut keys: Vec<(&str, &str)> = sorted
            .iter()
            .map(|e| (e.reading.as_str(), e.surface.as_str()))
            .collect();
        keys.sort_unstable();
        for w in keys.windows(2) {
            if w[0] == w[1] {
                return Err(BuildError::Duplicate { line: 0 });
            }
        }
    }
    canonical_sort(&mut sorted);

    // POS table: distinct labels, first-appearance order in canonical entry
    // order (deterministic).
    let mut pos_list: Vec<&str> = Vec::new();
    for e in &sorted {
        if !pos_list.contains(&e.pos.as_str()) {
            pos_list.push(&e.pos);
        }
    }
    if pos_list.is_empty() {
        pos_list.push(POS_DEFAULT);
    }

    // String pool: readings and surfaces in entry order, then POS names.
    let mut pool: Vec<u8> = Vec::new();
    let mut reading_off: Vec<u32> = Vec::with_capacity(sorted.len());
    let mut surface_off: Vec<u32> = Vec::with_capacity(sorted.len());
    for e in &sorted {
        reading_off.push(pool.len() as u32);
        pool.extend_from_slice(e.reading.as_bytes());
        surface_off.push(pool.len() as u32);
        pool.extend_from_slice(e.surface.as_bytes());
    }
    let mut pos_name_off: Vec<(u32, u16)> = Vec::with_capacity(pos_list.len());
    for p in &pos_list {
        pos_name_off.push((pool.len() as u32, p.len() as u16));
        pool.extend_from_slice(p.as_bytes());
    }

    let index_off = HEADER_LEN as u32;
    let pool_off = index_off as usize + sorted.len() * ENTRY_LEN;
    // Pad pos table start to 4-byte alignment (friendlier to DMA-fetched
    // reads later; reader itself does not require it).
    let pos_off = (pool_off + pool.len() + 3) & !3;

    // Entry array.
    let mut index: Vec<u8> = Vec::with_capacity(sorted.len() * ENTRY_LEN);
    for (i, e) in sorted.iter().enumerate() {
        let pos_id = pos_list.iter().position(|p| *p == e.pos).unwrap_or(0) as u16;
        let mut raw = [0u8; ENTRY_LEN];
        build_entry_bytes(
            &mut raw,
            reading_off[i],
            surface_off[i],
            e.reading.len() as u8,
            e.surface.len() as u8,
            e.freq,
            pos_id,
            0,
        );
        index.extend_from_slice(&raw);
    }

    // POS table bytes.
    let mut pos_table: Vec<u8> = Vec::new();
    pos_table.extend_from_slice(&(pos_list.len() as u16).to_le_bytes());
    for (off, len) in &pos_name_off {
        pos_table.extend_from_slice(&off.to_le_bytes());
        pos_table.extend_from_slice(&len.to_le_bytes());
        pos_table.extend_from_slice(&0u16.to_le_bytes());
    }

    let pad = pos_off - (pool_off + pool.len());
    let total = pos_off + pos_table.len();

    // dict_id: CRC over the semantic payload (index + pool + POS table).
    let mut combined: Vec<u8> = Vec::with_capacity(index.len() + pool.len() + pos_table.len());
    combined.extend_from_slice(&index);
    combined.extend_from_slice(&pool);
    combined.extend_from_slice(&pos_table);
    let dict_id = crc32(&combined);

    let header = Header {
        version: FORMAT_VERSION,
        flags: 0,
        total_len: total as u32,
        dict_id,
        entry_count: sorted.len() as u32,
        index_off,
        pool_off: pool_off as u32,
        pool_len: pool.len() as u32,
        pos_off: pos_off as u32,
        crc: 0,
    };
    let mut hdr_bytes = [0u8; HEADER_LEN];
    build_header_bytes(&mut hdr_bytes, &header);

    let mut out: Vec<u8> = Vec::with_capacity(total);
    out.extend_from_slice(&hdr_bytes);
    out.extend_from_slice(&index);
    out.extend_from_slice(&pool);
    out.extend(std::iter::repeat_n(0u8, pad));
    out.extend_from_slice(&pos_table);

    // CRC with the field treated as zero.
    let crc = file_crc(&out);
    out[ime_dict::format::OFF_CRC..ime_dict::format::OFF_CRC + 4]
        .copy_from_slice(&crc.to_le_bytes());

    // Fail closed: the reader must accept what we wrote.
    Dict::open(&out).map_err(BuildError::ReaderRejected)?;

    Ok(out)
}

/// CRC over the whole file with the 4 CRC-field bytes treated as zero
/// (mirrors the reader definition).
pub fn file_crc(bytes: &[u8]) -> u32 {
    let mut v = bytes.to_vec();
    v[ime_dict::format::OFF_CRC..ime_dict::format::OFF_CRC + 4].fill(0);
    crc32(&v)
}

/// Computes statistics for a built dictionary from the entries and bytes.
pub fn compute_stats(entries: &[Entry], bytes: &[u8]) -> Stats {
    let dict = Dict::open(bytes).expect("build_vec output must be openable");
    let mut rs: Vec<&str> = entries.iter().map(|e| e.reading.as_str()).collect();
    rs.sort_unstable();
    rs.dedup();
    let mut ss: Vec<&str> = entries.iter().map(|e| e.surface.as_str()).collect();
    ss.sort_unstable();
    ss.dedup();
    Stats {
        total_bytes: bytes.len(),
        header_bytes: HEADER_LEN,
        index_bytes: dict.index_bytes(),
        pool_bytes: dict.pool_bytes(),
        pos_bytes: dict.pos_bytes(),
        entry_count: entries.len(),
        unique_reading_count: rs.len(),
        unique_surface_count: ss.len(),
        dict_id: dict.dict_id(),
    }
}

/// JSON string escaping (minimal, for manifests).
pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries() -> Vec<Entry> {
        parse_tsv("にほん\t日本\t900\nにほん\t二本\t300\nねこ\t猫\t800\t名詞").unwrap()
    }

    #[test]
    fn roundtrip_and_lookup() {
        let e = entries();
        let bytes = build_vec(&e).unwrap();
        let d = Dict::open(&bytes).unwrap();
        assert_eq!(d.entry_count(), 3);
        let mut hits = [0u32; ime_dict::MAX_HITS];
        let n = d.lookup_exact("にほん".as_bytes(), &mut hits);
        assert_eq!(n, 2);
        // Canonical order keeps freq desc at equal reading.
        assert_eq!(d.surface(hits[0]).unwrap(), "日本");
        assert_eq!(d.surface(hits[1]).unwrap(), "二本");
        assert_eq!(d.surface(0).unwrap(), "日本"); // first canonical entry (にほん/900)
    }

    #[test]
    fn deterministic_bytes() {
        let e = entries();
        let a = build_vec(&e).unwrap();
        let b = build_vec(&e).unwrap();
        assert_eq!(a, b);
        // Input order must not matter.
        let mut e2 = e.clone();
        e2.swap(0, 2);
        let c = build_vec(&e2).unwrap();
        assert_eq!(a, c);
    }

    #[test]
    fn rejects_duplicates_and_bad_freq() {
        let dup = "ねこ\t猫\nねこ\t猫";
        assert!(build_vec(&parse_tsv(dup).unwrap())
            .is_err_and(|e| e == BuildError::Duplicate { line: 0 }));
        let errs = parse_tsv("よむ\t読む\tnotanumber").unwrap_err();
        assert!(matches!(errs[0], BuildError::BadLine { line: 1, .. }));
        let errs = parse_tsv("abc\t漢字").unwrap_err();
        assert!(matches!(errs[0], BuildError::BadLine { line: 1, .. }));
    }

    #[test]
    fn reading_ordering_is_bytewise() {
        // "にほん"(E3 81 AB..) vs "ねこ"(E3 81 8D..): に(U+306B) < ね(U+306D)
        let e = entries();
        let bytes = build_vec(&e).unwrap();
        let d = Dict::open(&bytes).unwrap();
        assert_eq!(d.reading(0).unwrap(), "にほん");
        assert_eq!(d.reading(2).unwrap(), "ねこ");
    }
}
