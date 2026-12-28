#![cfg(feature = "compact-lexicon")]

use ime_ja::{
    compact_lexicon::{Analysis, Lexicon, Scratch},
    demand::Edges,
    hybrid::{Catalog, Family, Query},
    numeric::{Number, Style},
};
use std::ops::Range;

#[test]
fn practical_rule_values_and_boundaries() {
    for (reading, expected) in [
        ("０", "0"),
        ("18446744073709551615", "18446744073709551615"),
        ("にちょうさんおくよんまんご", "2000300040005"),
        ("さんびゃくえん", "300円"),
        ("いちがつついたち", "1月1日"),
        ("にがつはつか", "2月20日"),
        ("2024/02/29", "2024年2月29日"),
        ("ごごしちじはん", "午後7時30分"),
        ("じゅういちじにじゅっぷん", "11時20分"),
        ("23:59", "23時59分"),
        ("にじゅっぷん", "20分"),
        ("せっしまいなすごど", "-5℃"),
        ("まいなすぜろてんぜろご", "-0.05"),
        ("一万二千三百四十五", "12345"),
        ("にてんななごきろぐらむ", "2.75kg"),
        ("にへいほうめーとる", "2m²"),
        ("さんわり", "30%"),
        ("25ぱーせんと", "25%"),
        ("ろっぽん", "6本"),
        ("ひとり", "1人"),
        ("いっかげつ", "1か月"),
    ] {
        let mut buffer = [0; 80];
        assert_eq!(
            Number::parse(reading).and_then(|number| number.render(Style::Arabic, &mut buffer)),
            Some(expected),
            "{reading}"
        );
    }
    let mut buffer = [0; 32];
    assert_eq!(
        Number::parse("12345")
            .unwrap()
            .render(Style::Kanji, &mut buffer),
        Some("一万二千三百四十五")
    );
    assert!(Number::parse("12345")
        .unwrap()
        .render(Style::Arabic, &mut buffer[..4])
        .is_none());
    for rejected in [
        "",
        "-",
        "18446744073709551616",
        "2023/02/29",
        "2024/04/31",
        "24:00",
        "ごごじゅうさんじ",
        "3.1234567",
        "2..0",
        "いちてん",
        "さんびゃくひゃく",
        "にてんさんこ",
        "あしたはさんびゃくえんです",
        "うりあげせん",
        "0.25.3",
        "1/2/0",
        "2.075m",
    ] {
        assert!(Number::parse(rejected).is_none(), "{rejected}");
    }

    // Exercise both sides of each division limb and the complete u64 range.
    let values = [
        0,
        9,
        10,
        65_535,
        65_536,
        u32::MAX as u64,
        u32::MAX as u64 + 1,
        9_999_999_999_999_999,
        u64::MAX,
    ];
    for value in values {
        let spelled = value.to_string();
        assert_eq!(
            Number::parse(&spelled)
                .unwrap()
                .render(Style::Arabic, &mut buffer),
            Some(spelled.as_str())
        );
    }
}

#[derive(Clone, Copy)]
struct Fixture;
impl Lexicon for Fixture {
    fn exact_ids(self, reading: &str, _: &mut Scratch) -> Range<u32> {
        if reading == "さんびゃくえん" {
            0..4
        } else {
            0..0
        }
    }
    fn analysis(self, id: u32) -> Option<Analysis> {
        (id < 4).then_some(Analysis {
            left: 1,
            right: 1,
            cost: id as i16,
            flags: 0,
        })
    }
    fn surface(self, id: u32, _: &mut Scratch, dest: &mut [u8]) -> Option<usize> {
        let text = ["三百円", "参百円", "300円", "参百円"]
            .get(id as usize)?
            .as_bytes();
        dest.get_mut(..text.len())?.copy_from_slice(text);
        Some(text.len())
    }
    fn transition(self, _: u16, _: u16) -> Option<i16> {
        Some(0)
    }
    fn max_reading(self) -> usize {
        24
    }
}

#[test]
fn hybrid_preserves_winner_and_deduplicates_by_text() {
    let mut scratch = Scratch::new();
    let mut output = [0; 96];
    let mut other = [0; 96];
    let mut catalog = Catalog::new();
    let query = Query {
        model: Fixture,
        reading: "さんびゃくえん",
        contextual: "三百円",
        edges: Edges::WHOLE,
    };
    catalog.build(query, &mut scratch, &mut output, &mut other);
    assert_eq!(catalog.family(0), Some(Family::Contextual));
    assert_eq!(
        catalog.render(0, query, &mut scratch, &mut output),
        Some("三百円")
    );
    let actual: Vec<_> = (0..catalog.len())
        .map(|i| {
            catalog
                .render(i, query, &mut scratch, &mut output)
                .unwrap()
                .to_owned()
        })
        .collect();
    for value in [
        "三百円",
        "参百円",
        "300円",
        "さんびゃくえん",
        "サンビャクエン",
    ] {
        assert_eq!(
            actual.iter().filter(|s| s.as_str() == value).count(),
            1,
            "{value}"
        );
    }
    let other_query = Query {
        reading: "ご",
        contextual: "語",
        ..query
    };
    catalog.build(other_query, &mut scratch, &mut output, &mut other);
    assert_eq!(
        catalog.render(0, other_query, &mut scratch, &mut output),
        Some("語")
    );
    assert!((1..catalog.len())
        .any(|i| catalog.render(i, other_query, &mut scratch, &mut output) == Some("5")));
}
