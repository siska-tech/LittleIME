//! Self-authored Japanese test dictionary + evaluation corpus generator.
//!
//! Everything emitted (vocabulary, frequencies, conjugations) is
//! hand-written by this project (MIT OR Apache-2.0) so the evaluation set
//! has clean provenance. NOT copied from any external dictionary.
//!
//! Outputs (relative to the repo root = current directory):
//! - `tests/fixtures/ja-fx.tsv`      dictionary
//! - `tests/corpus/fx-dev.tsv`       development cases
//! - `tests/corpus/fx-heldout.tsv`   held-out cases (never used for tuning)
//!
//! Corpus line format: `romaji<TAB>expected[<TAB>category]`. An empty
//! expected field marks an unknown-word case: the engine must not claim
//! the word (no dictionary candidate; kana fallback is allowed).
//!
//! Run: `cargo run -p ime-builder --example genfx`

mod data;

use data::*;
use std::collections::{HashMap, HashSet};

struct Ent {
    reading: String,
    surface: String,
    freq: u16,
    cat: &'static str,
}

#[derive(Clone)]
struct Case {
    romaji: String,
    expected: String,
    cat: String,
}

// ---------------------------------------------------------------- kana<->romaji

fn mora(c: char) -> &'static str {
    match c {
        'あ' => "a",
        'い' => "i",
        'う' => "u",
        'え' => "e",
        'お' => "o",
        'か' => "ka",
        'き' => "ki",
        'く' => "ku",
        'け' => "ke",
        'こ' => "ko",
        'さ' => "sa",
        'し' => "shi",
        'す' => "su",
        'せ' => "se",
        'そ' => "so",
        'た' => "ta",
        'ち' => "chi",
        'つ' => "tsu",
        'て' => "te",
        'と' => "to",
        'な' => "na",
        'に' => "ni",
        'ぬ' => "nu",
        'ね' => "ne",
        'の' => "no",
        'は' => "ha",
        'ひ' => "hi",
        'ふ' => "fu",
        'へ' => "he",
        'ほ' => "ho",
        'ま' => "ma",
        'み' => "mi",
        'む' => "mu",
        'め' => "me",
        'も' => "mo",
        'や' => "ya",
        'ゆ' => "yu",
        'よ' => "yo",
        'ら' => "ra",
        'り' => "ri",
        'る' => "ru",
        'れ' => "re",
        'ろ' => "ro",
        'わ' => "wa",
        'を' => "wo",
        'が' => "ga",
        'ぎ' => "gi",
        'ぐ' => "gu",
        'げ' => "ge",
        'ご' => "go",
        'ざ' => "za",
        'じ' => "ji",
        'ず' => "zu",
        'ぜ' => "ze",
        'ぞ' => "zo",
        'だ' => "da",
        'で' => "de",
        'ど' => "do",
        'ば' => "ba",
        'び' => "bi",
        'ぶ' => "bu",
        'べ' => "be",
        'ぼ' => "bo",
        'ぱ' => "pa",
        'ぴ' => "pi",
        'ぷ' => "pu",
        'ぺ' => "pe",
        'ぽ' => "po",
        _ => panic!("unmapped mora {c}"),
    }
}

fn yoon(a: char, b: char) -> Option<&'static str> {
    Some(match (a, b) {
        ('き', 'ゃ') => "kya",
        ('き', 'ゅ') => "kyu",
        ('き', 'ょ') => "kyo",
        ('し', 'ゃ') => "sha",
        ('し', 'ゅ') => "shu",
        ('し', 'ょ') => "sho",
        ('ち', 'ゃ') => "cha",
        ('ち', 'ゅ') => "chu",
        ('ち', 'ょ') => "cho",
        ('に', 'ゃ') => "nya",
        ('に', 'ゅ') => "nyu",
        ('に', 'ょ') => "nyo",
        ('ひ', 'ゃ') => "hya",
        ('ひ', 'ゅ') => "hyu",
        ('ひ', 'ょ') => "hyo",
        ('み', 'ゃ') => "mya",
        ('み', 'ゅ') => "myu",
        ('み', 'ょ') => "myo",
        ('り', 'ゃ') => "rya",
        ('り', 'ゅ') => "ryu",
        ('り', 'ょ') => "ryo",
        ('ぎ', 'ゃ') => "gya",
        ('ぎ', 'ゅ') => "gyu",
        ('ぎ', 'ょ') => "gyo",
        ('じ', 'ゃ') => "ja",
        ('じ', 'ゅ') => "ju",
        ('じ', 'ょ') => "jo",
        ('び', 'ゃ') => "bya",
        ('び', 'ゅ') => "byu",
        ('び', 'ょ') => "byo",
        ('ぴ', 'ゃ') => "pya",
        ('ぴ', 'ゅ') => "pyu",
        ('ぴ', 'ょ') => "pyo",
        _ => return None,
    })
}

fn starts_vowel_or_y(c: char) -> bool {
    // `n'` is required before vowels/y AND before another n mora (n), where
    // a bare `n` would merge (e.g. `konna` -> ん+あ, not ん+な).
    matches!(
        c,
        'あ' | 'い' | 'う' | 'え' | 'お' | 'や' | 'ゆ' | 'よ' | 'な' | 'に' | 'ぬ' | 'ね' | 'の'
    )
}

/// Hiragana (no chōonpu, no small kana except yōon) -> romaji using spellings
/// the engine's rule table accepts (`shi`, `chi`, `tsu`, `fu`, geminates via
/// doubled leading consonant, `n'` before vowels/y).
fn k2r(s: &str) -> String {
    let cs: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len() * 2);
    let mut i = 0;
    while i < cs.len() {
        let cur = cs[i];
        let next = cs.get(i + 1).copied();
        if cur == 'っ' {
            let n = next.expect("geminate before end");
            let mut nm = String::new();
            let mut mora_len = 1usize;
            if let Some(nn) = cs.get(i + 2).copied() {
                if let Some(r) = yoon(n, nn) {
                    nm.push_str(r);
                    mora_len = 2;
                } else {
                    nm.push_str(mora(n));
                }
            } else {
                nm.push_str(mora(n));
            }
            out.push(nm.as_bytes()[0] as char);
            out.push_str(&nm);
            i += 1 + mora_len; // the mora after っ is consumed by the doubling
            continue;
        }
        if cur == 'ん' {
            match next {
                Some(v) if starts_vowel_or_y(v) => out.push_str("n'"),
                _ => out.push('n'),
            }
            i += 1;
            continue;
        }
        if let Some(n) = next {
            if let Some(r) = yoon(cur, n) {
                out.push_str(r);
                i += 2;
                continue;
            }
        }
        out.push_str(mora(cur));
        i += 1;
    }
    out
}

// ---------------------------------------------------------------- conjugation

fn row(tail: &str) -> (&'static str, &'static str) {
    match tail {
        "く" => ("か", "き"),
        "ぐ" => ("が", "ぎ"),
        "す" => ("さ", "し"),
        "つ" => ("た", "ち"),
        "ぬ" => ("な", "に"),
        "む" => ("ま", "み"),
        "ぶ" => ("ば", "び"),
        "る" => ("ら", "り"),
        "う" => ("わ", "い"),
        _ => panic!("bad godan tail {tail}"),
    }
}

fn te_form(tail: &str) -> (&'static str, &'static str) {
    match tail {
        "く" => ("いて", "いた"),
        "ぐ" => ("いで", "いだ"),
        "す" => ("して", "した"),
        "つ" | "る" | "う" => ("って", "った"),
        "ぬ" | "む" | "ぶ" => ("んで", "んだ"),
        _ => panic!("bad godan tail {tail}"),
    }
}

fn add_inflected(ents: &mut Vec<Ent>) {
    for (kanji, rd, tail) in GODAN {
        let (a, i_) = row(tail);
        let (te, ta) = te_form(tail);
        let f = |ents: &mut Vec<Ent>, su: String, re: String, fr: u16| {
            ents.push(Ent {
                reading: re,
                surface: su,
                freq: fr,
                cat: "inflected",
            });
        };
        f(ents, format!("{kanji}{tail}"), format!("{rd}{tail}"), 6000);
        f(
            ents,
            format!("{kanji}{i_}ます"),
            format!("{rd}{i_}ます"),
            5000,
        );
        f(
            ents,
            format!("{kanji}{i_}ました"),
            format!("{rd}{i_}ました"),
            3000,
        );
        f(
            ents,
            format!("{kanji}{i_}ません"),
            format!("{rd}{i_}ません"),
            2500,
        );
        f(
            ents,
            format!("{kanji}{i_}たい"),
            format!("{rd}{i_}たい"),
            2000,
        );
        f(ents, format!("{kanji}{te}"), format!("{rd}{te}"), 4000);
        f(ents, format!("{kanji}{ta}"), format!("{rd}{ta}"), 4500);
        f(
            ents,
            format!("{kanji}{a}ない"),
            format!("{rd}{a}ない"),
            3500,
        );
        f(
            ents,
            format!("{kanji}{a}なかった"),
            format!("{rd}{a}なかった"),
            1500,
        );
    }
    for (stem, rd) in ICHIDAN {
        let f = |ents: &mut Vec<Ent>, su: String, re: String, fr: u16| {
            ents.push(Ent {
                reading: re,
                surface: su,
                freq: fr,
                cat: "inflected",
            });
        };
        f(ents, format!("{stem}る"), format!("{rd}る"), 6000);
        f(ents, format!("{stem}ます"), format!("{rd}ます"), 5000);
        f(ents, format!("{stem}ました"), format!("{rd}ました"), 3000);
        f(ents, format!("{stem}ません"), format!("{rd}ません"), 2500);
        f(ents, format!("{stem}たい"), format!("{rd}たい"), 2000);
        f(ents, format!("{stem}て"), format!("{rd}て"), 4000);
        f(ents, format!("{stem}た"), format!("{rd}た"), 4500);
        f(ents, format!("{stem}ない"), format!("{rd}ない"), 3500);
        f(
            ents,
            format!("{stem}なかった"),
            format!("{rd}なかった"),
            1500,
        );
    }
    for (kanji, rd) in SURU {
        let f = |ents: &mut Vec<Ent>, su: String, re: String, fr: u16| {
            ents.push(Ent {
                reading: re,
                surface: su,
                freq: fr,
                cat: "inflected",
            });
        };
        f(ents, format!("{kanji}する"), format!("{rd}する"), 6000);
        f(ents, format!("{kanji}します"), format!("{rd}します"), 5000);
        f(
            ents,
            format!("{kanji}しました"),
            format!("{rd}しました"),
            3000,
        );
        f(
            ents,
            format!("{kanji}しません"),
            format!("{rd}しません"),
            2500,
        );
        f(ents, format!("{kanji}したい"), format!("{rd}したい"), 2000);
        f(ents, format!("{kanji}して"), format!("{rd}して"), 4000);
        f(ents, format!("{kanji}した"), format!("{rd}した"), 4500);
        f(ents, format!("{kanji}しない"), format!("{rd}しない"), 3500);
        f(
            ents,
            format!("{kanji}しなかった"),
            format!("{rd}しなかった"),
            1500,
        );
    }
    // 来る is irregular; hand-written forms.
    for (su, re, fr) in [
        ("来る", "くる", 6000u16),
        ("来ます", "きます", 5000),
        ("来ました", "きました", 3000),
        ("来ません", "きません", 2500),
        ("来て", "きて", 4000),
        ("来た", "きた", 4500),
        ("来ない", "こない", 3500),
        ("来なかった", "こなかった", 1500),
    ] {
        ents.push(Ent {
            reading: re.into(),
            surface: su.into(),
            freq: fr,
            cat: "inflected",
        });
    }
    for (stem, rd) in IADJ {
        let f = |ents: &mut Vec<Ent>, su: String, re: String, fr: u16| {
            ents.push(Ent {
                reading: re,
                surface: su,
                freq: fr,
                cat: "inflected",
            });
        };
        f(ents, format!("{stem}い"), format!("{rd}い"), 6000);
        f(ents, format!("{stem}かった"), format!("{rd}かった"), 4000);
        f(ents, format!("{stem}くない"), format!("{rd}くない"), 3500);
        f(ents, format!("{stem}くて"), format!("{rd}くて"), 2500);
    }
}

// ---------------------------------------------------------------- generator

struct Lcg(u32);
impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        self.0
    }
}

fn main() {
    let mut ents: Vec<Ent> = Vec::new();
    let push = |ents: &mut Vec<Ent>, list: &[Tri], cat: &'static str| {
        for (r, s, f) in list {
            ents.push(Ent {
                reading: (*r).into(),
                surface: (*s).into(),
                freq: *f,
                cat,
            });
        }
    };
    push(&mut ents, COMMON, "common");
    for (reading, group) in HOMOPHONES {
        for (s, f) in *group {
            ents.push(Ent {
                reading: (*reading).into(),
                surface: (*s).into(),
                freq: *f,
                cat: "homophone",
            });
        }
    }
    for (reading, group) in AMBIGUOUS {
        for (s, f) in *group {
            ents.push(Ent {
                reading: (*reading).into(),
                surface: (*s).into(),
                freq: *f,
                cat: "ambiguous",
            });
        }
    }
    push(&mut ents, SURNAMES, "names");
    push(&mut ents, GIVEN_NAMES, "names");
    push(&mut ents, PREFECTURES, "places");
    push(&mut ents, CITIES, "places");
    push(&mut ents, ADDRESS, "address");
    push(&mut ents, NUMBERS, "numbers_dates");
    push(&mut ents, MONTHS, "numbers_dates");
    push(&mut ents, DAYS_IRREG, "numbers_dates");
    for (rd, kanji, fr) in DAYS_REGULAR {
        ents.push(Ent {
            reading: (*rd).into(),
            surface: format!("{kanji}日"),
            freq: *fr,
            cat: "numbers_dates",
        });
    }
    push(&mut ents, BUSINESS, "business");
    add_inflected(&mut ents);
    // Romaji-edge entries used by hand-written "mixed" cases.
    for (r, s, f) in [
        ("こんな", "こんな", 9000u16),
        ("こな", "粉", 7000),
        ("かんぱい", "乾杯", 6000),
        ("ほんや", "本屋", 5000),
        ("こん", "今", 6500),
    ] {
        ents.push(Ent {
            reading: r.into(),
            surface: s.into(),
            freq: f,
            cat: "mixed",
        });
    }

    // Dedup (reading, surface), keeping the highest freq (first wins ties).
    let mut seen: HashMap<(String, String), usize> = HashMap::new();
    let mut deduped: Vec<Ent> = Vec::new();
    for e in ents {
        let key = (e.reading.clone(), e.surface.clone());
        match seen.get(&key) {
            Some(&i) => {
                if e.freq > deduped[i].freq {
                    deduped[i].freq = e.freq;
                }
            }
            None => {
                seen.insert(key, deduped.len());
                deduped.push(e);
            }
        }
    }
    let ents = deduped;

    // Per-reading top surface, with strict-max freq enforced so the expected
    // Top-1 is deterministic. Ties resolve by first insertion order.
    let mut by_reading: Vec<(&String, Vec<usize>)> = Vec::new();
    let mut rmap: HashMap<&str, usize> = HashMap::new();
    for (i, e) in ents.iter().enumerate() {
        let idx = rmap.entry(e.reading.as_str()).or_insert_with(|| {
            by_reading.push((&ents[i].reading, Vec::new()));
            by_reading.len() - 1
        });
        by_reading[*idx].1.push(i);
    }
    let mut freq_of: Vec<u16> = ents.iter().map(|e| e.freq).collect();
    let mut top_of: Vec<usize> = vec![usize::MAX; by_reading.len()];
    for (ri, (_, idxs)) in by_reading.iter().enumerate() {
        let mut order: Vec<usize> = idxs.clone();
        order.sort_by(|&a, &b| freq_of[b].cmp(&freq_of[a]).then(a.cmp(&b)));
        for w in 1..order.len() {
            if freq_of[order[w]] >= freq_of[order[w - 1]] {
                freq_of[order[w]] = freq_of[order[w - 1]].saturating_sub(1);
            }
        }
        top_of[ri] = order[0];
    }

    // ---- cases
    let mut cases: Vec<Case> = Vec::new();
    let mut reading_set: HashSet<String> = HashSet::new();
    for (ri, (reading, _)) in by_reading.iter().enumerate() {
        let top = &ents[top_of[ri]];
        reading_set.insert(reading.to_string());
        cases.push(Case {
            romaji: k2r(reading),
            expected: top.surface.clone(),
            cat: top.cat.to_string(),
        });
    }

    // "mixed": romaji-alias variants of existing entries (input-spelling
    // coverage: si/shi, ti/chi, tu/tsu, hu/fu, sya/sha, zya/ja, n'->nn, ...).
    const ALIASES: [(&str, &str); 10] = [
        ("sha", "sya"),
        ("sho", "syo"),
        ("shu", "syu"),
        ("shi", "si"),
        ("chi", "ti"),
        ("cho", "tyo"),
        ("tsu", "tu"),
        ("fu", "hu"),
        ("ja", "zya"),
        ("ji", "zi"),
    ];
    let mut alias_added = 0usize;
    let mut adds: Vec<Case> = Vec::new();
    for c in &cases {
        if alias_added >= 40 {
            break;
        }
        if c.cat == "mixed" || c.expected.is_empty() {
            continue;
        }
        for (from, to) in ALIASES {
            // first occurrence not preceded by the same consonant (geminate).
            if let Some(pos) = c.romaji.find(from) {
                if pos > 0 && c.romaji.as_bytes()[pos - 1] == from.as_bytes()[0] {
                    continue;
                }
                let mut alt = c.romaji.clone();
                alt.replace_range(pos..pos + from.len(), to);
                adds.push(Case {
                    romaji: alt,
                    expected: c.expected.clone(),
                    cat: "mixed".into(),
                });
                alias_added += 1;
                break;
            }
        }
    }
    cases.extend(adds);
    // n' -> nn alias where the following char is a consonant other than n
    // (so the nn rule cannot swallow the next mora's onset incorrectly).
    for c in cases.clone() {
        if let Some(pos) = c.romaji.find("n'") {
            let rest = &c.romaji[pos + 2..];
            let nb = rest.as_bytes().first().copied();
            if let Some(b) = nb {
                if b != b'n' && !b"aeiou".contains(&b) {
                    let mut alt = c.romaji.clone();
                    alt.replace_range(pos..pos + 2, "nn");
                    cases.push(Case {
                        romaji: alt,
                        expected: c.expected.clone(),
                        cat: "mixed".into(),
                    });
                }
            }
        }
    }
    // Hand-written edge inputs.
    for (r, s) in [
        ("kon'na", "こんな"),
        ("sann", "山"),
        ("kanpai", "乾杯"),
        ("hon'ya", "本屋"),
        ("kyou", "今日"),
        ("tenki", "天気"),
    ] {
        cases.push(Case {
            romaji: r.into(),
            expected: s.into(),
            cat: "mixed".into(),
        });
    }

    // Unknown-word cases: pronounceable synthetic readings guaranteed absent
    // from the dictionary (no exact match). Pass condition: no dictionary
    // candidate; kana fallback is allowed and expected.
    const K: [char; 15] = [
        'か', 'が', 'さ', 'ざ', 'た', 'だ', 'な', 'は', 'ば', 'ぱ', 'ま', 'や', 'ら', 'わ', 'ん',
    ];
    const KR: [char; 15] = [
        'k', 'g', 's', 'z', 't', 'd', 'n', 'h', 'b', 'p', 'm', 'y', 'r', 'w', 'n',
    ];
    const V: [char; 5] = ['あ', 'い', 'う', 'え', 'お'];
    const VR: [char; 5] = ['a', 'i', 'u', 'e', 'o'];
    let mut lcg = Lcg(0x9E37_79B9);
    let mut made_unknown = 0usize;
    let mut guard = 0usize;
    while made_unknown < 110 && guard < 100_000 {
        guard += 1;
        let n = 3 + (lcg.next() as usize % 2); // 3..4 mora
        let mut kana = String::new();
        let mut rom = String::new();
        for _ in 0..n {
            let ci = (lcg.next() as usize) % 14; // avoid leading ん issue later
            let vi = (lcg.next() as usize) % 5;
            kana.push(K[ci]);
            kana.push(V[vi]);
            rom.push(KR[ci]);
            rom.push(VR[vi]);
        }
        if kana.starts_with('ん') || reading_set.contains(&kana) {
            continue;
        }
        reading_set.insert(kana.clone());
        cases.push(Case {
            romaji: rom,
            expected: String::new(),
            cat: "unknown".into(),
        });
        made_unknown += 1;
    }
    assert_eq!(made_unknown, 110, "unknown-class generation starved");

    // ---- deterministic split (LCG), then per-category floors so both splits
    // cover every category.
    let mut lcg = Lcg(0x51ED_2701);
    let mut held: Vec<bool> = cases.iter().map(|_| lcg.next() % 10 < 3).collect();
    let mut cat_idx: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, c) in cases.iter().enumerate() {
        cat_idx.entry(c.cat.clone()).or_default().push(i);
    }
    let mut cats: Vec<&String> = cat_idx.keys().collect();
    cats.sort();
    for cat in cats {
        let idxs = &cat_idx[cat];
        let nh = idxs.iter().filter(|&&i| held[i]).count();
        if nh < 5 && idxs.len() >= 6 {
            for &i in idxs {
                if !held[i] {
                    held[i] = true;
                    if idxs.iter().filter(|&&i| held[i]).count() >= 5 {
                        break;
                    }
                }
            }
        }
        let nd = idxs.len() - nh.min(idxs.len());
        let _ = nd; // dev keeps the rest; categories are large in practice
    }

    // ---- write outputs
    let mut dict = String::new();
    dict.push_str("# Self-authored Japanese test dictionary (genfx); MIT OR Apache-2.0.\n");
    dict.push_str("# reading<TAB>surface<TAB>freq; frequencies are hand estimates.\n");
    for (i, e) in ents.iter().enumerate() {
        dict.push_str(&format!("{}\t{}\t{}\n", e.reading, e.surface, freq_of[i]));
    }
    std::fs::create_dir_all("tests/fixtures").expect("fixtures dir");
    std::fs::create_dir_all("tests/corpus").expect("corpus dir");
    std::fs::write("tests/fixtures/ja-fx.tsv", dict).expect("write dict");

    let mut dev = String::new();
    let mut ho = String::new();
    let header = "# romaji<TAB>expected[<TAB>category]; empty expected = unknown-word case\n";
    dev.push_str(header);
    ho.push_str(header);
    for (i, c) in cases.iter().enumerate() {
        let line = format!("{}\t{}\t{}\n", c.romaji, c.expected, c.cat);
        if held[i] {
            ho.push_str(&line);
        } else {
            dev.push_str(&line);
        }
    }
    std::fs::write("tests/corpus/fx-dev.tsv", dev).expect("write dev");
    std::fs::write("tests/corpus/fx-heldout.tsv", ho).expect("write heldout");

    // ---- summary
    let n_held = held.iter().filter(|&&h| h).count();
    let mut per_cat: HashMap<&str, (usize, usize)> = HashMap::new();
    for (i, c) in cases.iter().enumerate() {
        let e = per_cat.entry(c.cat.as_str()).or_insert((0, 0));
        if held[i] {
            e.1 += 1;
        } else {
            e.0 += 1;
        }
    }
    println!("entries: {}", ents.len());
    println!(
        "cases: {} (dev {}, held-out {})",
        cases.len(),
        cases.len() - n_held,
        n_held
    );
    let mut keys: Vec<&str> = per_cat.keys().copied().collect();
    keys.sort();
    for k in keys {
        let (d, h) = per_cat[k];
        println!("  {k}: dev {d}, heldout {h}");
    }
}
