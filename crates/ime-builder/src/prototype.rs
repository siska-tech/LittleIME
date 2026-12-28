//! Storage-optimization prototypes (investigation only).
//!
//! Nothing here changes the production LIDC v1 format. Prototypes measure
//! what alternative encodings would cost in bytes and in lookup latency, so
//! a later review can decide.

use crate::Entry;

/// Naive vs deduplicated string-pool sizes for the same entry set
/// (readings + surfaces + POS labels). Deduplicated pools are *format
/// compatible* with LIDC v1: multiple entries may share pool offsets, and
/// the reader never assumes uniqueness.
pub fn pool_sizes(entries: &[Entry]) -> (usize, usize) {
    let mut naive = 0usize;
    let mut uniq: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut dedup = 0usize;
    for e in entries {
        naive += e.reading.len() + e.surface.len();
        if uniq.insert(e.reading.as_str()) {
            dedup += e.reading.len();
        }
        if uniq.insert(e.surface.as_str()) {
            dedup += e.surface.len();
        }
    }
    (naive, dedup)
}

/// Front-coded sorted reading index prototype.
///
/// Layout: `offsets: [u32; n + 1]` followed by records of
/// `[u8 shared_prefix_len][suffix bytes...]`. Every `RESET`-th record is a
/// full record (shared = 0), so decoding walks back at most `RESET - 1`
/// steps — an unbounded chain over long sorted runs would need deep
/// recursion or repeated O(run) work per probe.
#[derive(Default)]
pub struct FcIndex {
    offsets: Vec<u32>,
    blob: Vec<u8>,
}

/// Records between forced full records (skip interval).
const RESET: usize = 16;

impl FcIndex {
    /// Builds from readings in sorted order (bytewise).
    pub fn build<'a>(readings: impl Iterator<Item = &'a str>) -> Self {
        let mut offs: Vec<u32> = Vec::new();
        let mut blob: Vec<u8> = Vec::new();
        let mut prev: &[u8] = &[];
        offs.push(0);
        for (idx, r) in readings.enumerate() {
            let b = r.as_bytes();
            let mut shared = b
                .iter()
                .zip(prev.iter())
                .take_while(|(x, y)| x == y)
                .count();
            if idx % RESET == 0 {
                shared = 0;
            }
            assert!(shared <= 255, "reading <= 255 bytes");
            blob.push(shared as u8);
            blob.extend_from_slice(&b[shared..]);
            offs.push(blob.len() as u32);
            prev = b;
        }
        Self {
            offsets: offs,
            blob,
        }
    }

    /// Decodes reading `i` (allocation per call: prototype quality).
    pub fn get(&self, i: usize) -> Vec<u8> {
        self.decode(i)
    }

    /// Binary search for `key`; returns `(lower, upper)` entry range where
    /// the reading equals `key`.
    pub fn lookup(&self, key: &[u8]) -> (usize, usize) {
        let n = self.offsets.len() - 1;
        let mut buf: Vec<u8> = Vec::new();
        let cmp_at = |i: usize, buf: &mut Vec<u8>| -> core::cmp::Ordering {
            let start = self.offsets[i] as usize;
            let shared = self.blob[start] as usize;
            let end = self.offsets[i + 1] as usize;
            // Compare without full materialization: shared prefix already
            // known equal to the previous entry; still simplest to decode.
            buf.clear();
            if shared > 0 {
                // reconstruct prefix from the previous record
                let prev = self.decode(i.saturating_sub(1));
                buf.extend_from_slice(&prev[..shared.min(prev.len())]);
            }
            buf.extend_from_slice(&self.blob[start + 1..end]);
            buf.as_slice().cmp(key)
        };
        // lower bound
        let mut lo = 0usize;
        let mut hi = n;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if cmp_at(mid, &mut buf) == core::cmp::Ordering::Less {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let lower = lo;
        buf.clear();
        buf.extend_from_slice(key);
        let is_eq = |i: usize, buf: &mut Vec<u8>| cmp_at(i, buf) == core::cmp::Ordering::Equal;
        let mut hi2 = n;
        let mut lo2 = lower;
        // upper bound by binary search on <=
        while lo2 < hi2 {
            let mid = lo2 + (hi2 - lo2) / 2;
            let c = cmp_at(mid, &mut buf);
            if c == core::cmp::Ordering::Greater {
                hi2 = mid;
            } else {
                lo2 = mid + 1;
            }
        }
        let upper = lo2;
        if lower == upper {
            (0, 0)
        } else if is_eq(lower, &mut buf) {
            (lower, upper)
        } else {
            (0, 0)
        }
    }

    fn decode(&self, i: usize) -> Vec<u8> {
        // Walk back to the start of the shared-prefix chain (at most
        // RESET - 1 steps), then rebuild forward. Iterative: no recursion
        // depth risk.
        let mut chain: [(usize, usize, usize); RESET] = [(0, 0, 0); RESET];
        let mut depth = 0usize;
        let mut j = i;
        loop {
            let start = self.offsets[j] as usize;
            let shared = self.blob[start] as usize;
            let end = self.offsets[j + 1] as usize;
            chain[depth] = (shared, start, end);
            depth += 1;
            if shared == 0 || j == 0 {
                break;
            }
            j -= 1;
        }
        let mut out: Vec<u8> = Vec::new();
        for k in (0..depth).rev() {
            let (shared, start, end) = chain[k];
            out.truncate(shared.min(out.len()));
            out.extend_from_slice(&self.blob[start + 1..end]);
        }
        out
    }

    /// Total in-memory size of the structure.
    pub fn size_bytes(&self) -> usize {
        self.offsets.len() * 4 + self.blob.len()
    }
}

/// `u16` varint (LEB128) encoded length.
pub fn varint_len_u32(mut v: u32) -> usize {
    let mut n = 1;
    while v >= 0x80 {
        v >>= 7;
        n += 1;
    }
    n
}

/// Model of a "compact index" layout (measurement target §8.3/§8.4): per
/// entry `flag(0/1: same reading as previous entry)`, `varint(surface_id)`
/// and `varint(freq)`, with readings moved to a front-coded section and
/// surfaces to an id table. Surfaces in a real build would be sorted; id
/// width is bounded the same either way.
///
/// Returns modeled index bytes only (front-coded readings and the surface
/// offset table are counted separately by callers).
pub fn compact_index_model(entries: &[Entry]) -> usize {
    use std::collections::HashMap;
    let mut sid_of: HashMap<&str, u32> = HashMap::new();
    let mut prev_reading: Option<&str> = None;
    let mut total = 0usize;
    for e in entries {
        let delta = if prev_reading == Some(e.reading.as_str()) {
            0
        } else {
            1
        };
        let next_id = sid_of.len() as u32;
        let sid = *sid_of.entry(e.surface.as_str()).or_insert(next_id);
        total += varint_len_u32(delta) + varint_len_u32(sid) + varint_len_u32(e.freq as u32);
        prev_reading = Some(&e.reading);
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(r: &str, s: &str, f: u16) -> Entry {
        Entry {
            reading: r.into(),
            surface: s.into(),
            freq: f,
            pos: "語彙".into(),
        }
    }

    #[test]
    fn fc_roundtrip_and_lookup() {
        // Production keeps sorted unique readings in the index; same here.
        // NOTE: bytewise order — ね (U+306D) sorts before ほ (U+307B).
        let uniq = ["ねこ", "ねこだまし", "ほん", "ほんとう"];
        let idx = FcIndex::build(uniq.iter().copied());
        for (i, r) in uniq.iter().enumerate() {
            assert_eq!(idx.get(i), r.as_bytes());
        }
        assert_eq!(idx.lookup("ねこ".as_bytes()), (0, 1));
        assert_eq!(idx.lookup("ねこだまし".as_bytes()), (1, 2));
        assert_eq!(idx.lookup("ほ".as_bytes()), (0, 0));
        assert_eq!(idx.lookup("ほん".as_bytes()), (2, 3));
        assert_eq!(idx.lookup("も".as_bytes()), (0, 0));
        // Savings are in the blob; compare like-for-like (same offset table):
        // naive = offsets(u32) + raw bytes.
        let raw: usize = uniq.iter().map(|r| r.len()).sum();
        assert!(idx.size_bytes() < (uniq.len() + 1) * 4 + raw);
    }

    #[test]
    fn pool_dedup_savings() {
        let entries = vec![e("ねこ", "猫", 10), e("ねこ", "子猫", 5)];
        let (naive, dedup) = pool_sizes(&entries);
        assert_eq!(naive, "ねこ".len() * 2 + "猫".len() + "子猫".len());
        assert_eq!(dedup, naive - "ねこ".len());
    }

    #[test]
    fn varint_lengths() {
        assert_eq!(varint_len_u32(0), 1);
        assert_eq!(varint_len_u32(127), 1);
        assert_eq!(varint_len_u32(128), 2);
        assert_eq!(varint_len_u32(u32::MAX), 5);
    }
}
