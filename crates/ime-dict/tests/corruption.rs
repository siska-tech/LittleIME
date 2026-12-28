//! Fail-closed robustness: corrupted or truncated dictionaries must be
//! rejected with a specific `DictError`, and must never panic.

use ime_builder::{build_vec, file_crc, parse_tsv};
use ime_core::error::DictError;
use ime_dict::Dict;

/// Small but structurally complete fixture (multiple readings, POS entries).
const TSV: &str = "\
ねこ\t猫\t100\t名詞
ねこ\t子猫\t50\t名詞
ねこだまし\t騙し\t10\t名詞
ほかる\t春\t5\t名詞
ほし\t星\t80\t名詞
ほし\t乾\t20\t動詞
ほん\t本\t200\t名詞
ほん\t冊\t30\t接尾辞
ほんとう\t本当\t120\t名詞
";

/// Build a valid dictionary with a finalized CRC.
fn good_dict() -> Vec<u8> {
    let mut bytes = build_vec(&parse_tsv(TSV).unwrap()).unwrap();
    let crc = file_crc(&bytes);
    bytes[0x2C..0x30].copy_from_slice(&crc.to_le_bytes());
    // Sanity: baseline really is accepted.
    Dict::open(&bytes).expect("baseline must open");
    bytes
}

/// Tamper with a byte/field and re-stamp the CRC so structural validation
/// (not just the integrity gate) is what rejects the file.
fn tamper_and_restamp(bytes: &mut [u8]) {
    let crc = file_crc(bytes);
    bytes[0x2C..0x30].fill(0);
    bytes[0x2C..0x30].copy_from_slice(&crc.to_le_bytes());
}

#[test]
fn unmodified_opens_and_lookups_work() {
    let bytes = good_dict();
    let d = Dict::open(&bytes).unwrap();
    let mut hits = [0u32; ime_dict::MAX_HITS];
    assert!(d.lookup_exact("ねこ".as_bytes(), &mut hits) > 0);
    assert!(d.lookup_prefix("ほ".as_bytes(), &mut hits) > 0);
}

#[test]
fn header_field_corruption_without_restamp_is_crc_or_specific() {
    // Without re-stamping CRC, *any* byte change must be rejected.
    let base = good_dict();
    for off in [
        0x00usize, 0x04, 0x06, 0x08, 0x0C, 0x10, 0x14, 0x18, 0x1C, 0x20, 0x24,
    ] {
        let mut b = base.clone();
        b[off] ^= 0xFF;
        assert!(Dict::open(&b).is_err(), "offset {off:#X} must be rejected");
    }
}

#[test]
fn truncated_opens_reject_all_prefixes() {
    let base = good_dict();
    for len in 0..base.len() {
        let r = Dict::open(&base[..len]); // must not panic
        assert!(r.is_err(), "prefix len {len} must be rejected");
    }
    // Over-long buffer is also rejected (total_len must match exactly).
    let mut longer = base.clone();
    longer.push(0);
    assert!(matches!(Dict::open(&longer), Err(DictError::BadLength)));
}

#[test]
fn structural_tampering_after_restamp_is_rejected() {
    let base = good_dict();

    // version != 1
    let mut b = base.clone();
    b[0x04] = 2;
    tamper_and_restamp(&mut b);
    assert!(matches!(Dict::open(&b), Err(DictError::UnsupportedVersion)));

    // flags != 0 (fail closed on unknown features)
    let mut b = base.clone();
    b[0x08] = 1;
    tamper_and_restamp(&mut b);
    assert!(matches!(Dict::open(&b), Err(DictError::UnsupportedFlags)));

    // entry_count = 0
    let mut b = base.clone();
    b[0x14..0x18].copy_from_slice(&0u32.to_le_bytes());
    tamper_and_restamp(&mut b);
    assert!(matches!(Dict::open(&b), Err(DictError::Empty)));

    // entry_count absurdly large
    let mut b = base.clone();
    b[0x14..0x18].copy_from_slice(&u32::MAX.to_le_bytes());
    tamper_and_restamp(&mut b);
    assert!(Dict::open(&b).is_err());

    // index_off pointing past the end of file
    let mut b = base.clone();
    b[0x18..0x1C].copy_from_slice(&((base.len() as u32) + 16).to_le_bytes());
    tamper_and_restamp(&mut b);
    assert!(matches!(Dict::open(&b), Err(DictError::BadSection)));

    // pool_len extending past total_len
    let mut b = base.clone();
    b[0x20..0x24].copy_from_slice(&(base.len() as u32).to_le_bytes());
    tamper_and_restamp(&mut b);
    assert!(matches!(Dict::open(&b), Err(DictError::BadSection)));

    // first entry: reading_len = 0
    let mut b = base.clone();
    let n = u32::from_le_bytes([base[0x14], base[0x15], base[0x16], base[0x17]]) as usize;
    let idx = u32::from_le_bytes([base[0x18], base[0x19], base[0x1A], base[0x1B]]) as usize;
    assert!(n > 0);
    b[idx + 8] = 0;
    tamper_and_restamp(&mut b);
    assert!(matches!(Dict::open(&b), Err(DictError::BadEntry)));

    // first entry: reading range outside the pool
    let mut b = base.clone();
    b[idx..idx + 4].copy_from_slice(&((base.len() as u32) + 1024).to_le_bytes());
    tamper_and_restamp(&mut b);
    assert!(Dict::open(&b).is_err());

    // Swap entry 0 with the first entry whose reading *content* differs.
    // (The builder stores duplicate readings at distinct pool offsets, so
    // comparing offsets alone is not enough.)
    let mut b = base.clone();
    let gd = Dict::open(&base).unwrap();
    let e0 = &base[idx..idx + 16];
    let r0 = gd.reading(0).unwrap();
    let mut j = 1;
    while j < n && gd.reading(j as u32) == Some(r0) {
        j += 1;
    }
    if j < n {
        let ej = &base[idx + j * 16..idx + j * 16 + 16];
        b[idx..idx + 16].copy_from_slice(ej);
        b[idx + j * 16..idx + j * 16 + 16].copy_from_slice(e0);
        tamper_and_restamp(&mut b);
        assert!(
            Dict::open(&b).is_err(),
            "unsorted readings must be rejected"
        );
    } else {
        panic!("fixture must contain at least two distinct readings");
    }

    // a byte inside the pool that breaks UTF-8 (invalid continuation 0xFE)
    let pool = u32::from_le_bytes([base[0x1C], base[0x1D], base[0x1E], base[0x1F]]) as usize;
    let mut b = base.clone();
    b[pool + 1] = 0xFE;
    tamper_and_restamp(&mut b);
    assert!(matches!(
        Dict::open(&b),
        Err(DictError::MalformedString) | Err(DictError::BadEntry)
    ));
}

/// Deterministic LCG; mutates a random byte, restamps the CRC, and requires
/// the reader to either reject the file or accept a file on which every
/// accessor and lookup runs without panicking and without out-of-bounds reads.
#[test]
fn fuzz_single_byte_mutations_never_panic() {
    let base = good_dict();
    let mut state: u32 = 0x1234_5678;
    let mut next = move || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        state
    };
    let mut rejected = 0usize;
    let mut accepted = 0usize;
    // 100k mutations (runtime stays < a few seconds).
    for _ in 0..100_000 {
        let mut b = base.clone();
        let pos = (next() as usize) % b.len();
        b[pos] ^= (next() & 0xFF) as u8 | 1; // guarantee a flip
                                             // Sometimes restamp (structural path), sometimes not (CRC path).
        if next() & 1 == 0 {
            tamper_and_restamp(&mut b);
        }
        match Dict::open(&b) {
            Err(_) => rejected += 1,
            Ok(d) => {
                accepted += 1;
                // Accepted files must be totally safe to exercise.
                let mut hits = [0u32; ime_dict::MAX_HITS];
                for i in 0..d.entry_count().min(64) {
                    if let Some(e) = d.entry(i) {
                        let _ = d.surface(e.index);
                        let _ = d.reading(e.index);
                        let _ = d.pos_name(e.pos);
                    }
                }
                for probe in [
                    b"".as_slice(),
                    b"\xe3".as_slice(),
                    "\u{307b}".as_bytes(),
                    "\u{307b}\u{3057}".as_bytes(),
                    "\u{3093}".as_bytes(),
                    [0xF0, 0x9F, 0x98, 0x80].as_slice(), // emoji prefix
                    [0xFF, 0xFE].as_slice(),             // invalid UTF-8
                ] {
                    let _ = d.lookup_exact(probe, &mut hits);
                    let _ = d.lookup_prefix(probe, &mut hits);
                }
            }
        }
    }
    assert!(rejected > 0, "at least some mutations must be rejected");
    eprintln!("fuzz: {rejected} rejected, {accepted} accepted-and-safe");
}
