//! Bounded rule candidates. Recognition never changes the ordinary best path.

const DIGITS: &[(&str, u8)] = &[
    ("ぜろ", 0),
    ("れい", 0),
    ("いち", 1),
    ("に", 2),
    ("さん", 3),
    ("し", 4),
    ("よん", 4),
    ("ご", 5),
    ("ろく", 6),
    ("なな", 7),
    ("しち", 7),
    ("はち", 8),
    ("きゅう", 9),
    ("く", 9),
];
const SMALL: &[(&str, u16)] = &[
    ("千", 1000),
    ("百", 100),
    ("十", 10),
    ("さんぜん", 3000),
    ("はっせん", 8000),
    ("せん", 1000),
    ("さんびゃく", 300),
    ("ろっぴゃく", 600),
    ("はっぴゃく", 800),
    ("ひゃく", 100),
    ("じゅう", 10),
];
const LARGE: &[(&str, &str, u64)] = &[
    ("ちょう", "兆", 1_000_000_000_000),
    ("おく", "億", 100_000_000),
    ("まん", "万", 10_000),
];
const ASSIMILATE: u8 = 1;
const WHOLE_ONLY: u8 = 2;
const COUNTER: u8 = ASSIMILATE | WHOLE_ONLY;
const UNITS: &[(&str, &str, u8)] = &[
    ("へいほうめーとる", "m²", 0),
    ("みりめーとる", "mm", 0),
    ("せんちめーとる", "cm", 0),
    ("きろめーとる", "km", 0),
    ("めーとる", "m", 0),
    ("みりぐらむ", "mg", 0),
    ("きろぐらむ", "kg", 0),
    ("ぐらむ", "g", 0),
    ("みりりっとる", "mL", 0),
    ("りっとる", "L", 0),
    ("ぱーせんと", "%", 0),
    ("せっし", "℃", 0),
    ("ど", "度", 0),
    ("えん", "円", 0),
    ("どる", "ドル", 0),
    ("にん", "人", WHOLE_ONLY),
    ("こ", "個", COUNTER),
    ("ほん", "本", COUNTER),
    ("ぼん", "本", COUNTER),
    ("ぽん", "本", COUNTER),
    ("まい", "枚", 0),
    ("だい", "台", 0),
    ("かい", "回", COUNTER),
    ("さつ", "冊", COUNTER),
    ("ひき", "匹", COUNTER),
    ("びき", "匹", COUNTER),
    ("ぴき", "匹", COUNTER),
    ("はい", "杯", COUNTER),
    ("ばい", "杯", COUNTER),
    ("ぱい", "杯", COUNTER),
    ("さい", "歳", COUNTER),
    ("ふん", "分", ASSIMILATE),
    ("ぷん", "分", ASSIMILATE),
    ("びょう", "秒", 0),
    ("かげつ", "か月", COUNTER),
];
const KANJI: [&str; 10] = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];

#[derive(Clone, Copy)]
struct Decimal {
    whole: u64,
    fraction: u32,
    width: u8,
    negative: bool,
}

#[derive(Clone, Copy)]
enum Rule {
    Number(Decimal, &'static str),
    Date(Option<u64>, u64, u64),
    Time(&'static str, u64, Option<u64>),
}

/// Text style for the same recognized value.
#[derive(Clone, Copy)]
pub enum Style {
    /// ASCII digits with a readable unit label.
    Arabic,
    /// Japanese place-value digits, compacted for dates and clocks.
    Kanji,
}

/// Recognized numeric input. It holds only the parsed fields.
#[derive(Clone, Copy)]
pub struct Number(Rule);

// All markers are nonempty UTF-8 literals. A match in valid UTF-8 starts
// and ends at scalar boundaries. parse() bounds the size of the text.
#[inline(never)]
fn split<'a>(text: &'a str, marker: &str) -> Option<(&'a str, &'a str)> {
    let index = text
        .as_bytes()
        .windows(marker.len())
        .position(|part| part == marker.as_bytes())?;
    Some((&text[..index], &text[index + marker.len()..]))
}

fn digit(text: &str) -> Option<(u64, &str)> {
    DIGITS
        .iter()
        .filter_map(|(key, n)| text.strip_prefix(key).map(|rest| (u64::from(*n), rest)))
        .max_by_key(|(_, rest)| text.len() - rest.len())
}

fn printed_digit(c: char) -> Option<u64> {
    if let Some(n) = c.to_digit(10) {
        return Some(u64::from(n));
    }
    if ('０'..='９').contains(&c) {
        return Some(u64::from(c as u32 - '０' as u32));
    }
    KANJI
        .iter()
        .position(|k| k.starts_with(c))
        .map(|n| n as u64)
}

fn ascii_number(text: &str) -> Option<u64> {
    if text.is_empty() {
        return None;
    }
    text.chars().try_fold(0u64, |sum, c| {
        sum.checked_mul(10)?.checked_add(printed_digit(c)?)
    })
}

fn small(mut text: &str) -> Option<u64> {
    let mut sum = 0u64;
    let mut ceiling = 10_000;
    while !text.is_empty() {
        let direct = SMALL
            .iter()
            .find_map(|(k, n)| text.strip_prefix(k).map(|tail| (u64::from(*n), tail)));
        let part = match direct {
            Some(part) => part,
            None => {
                let (n, tail) = if let Some((first, rest)) =
                    text.chars().next().map(|c| (c, &text[c.len_utf8()..]))
                {
                    printed_digit(first)
                        .map(|n| (n, rest))
                        .or_else(|| digit(text))?
                } else {
                    return None;
                };
                if tail.is_empty() {
                    return sum.checked_add(n);
                }
                if n == 0 {
                    return None;
                }
                let (p, rest) = SMALL
                    .iter()
                    .filter(|(_, value)| matches!(value, 10 | 100 | 1000))
                    .find_map(|(k, value)| {
                        tail.strip_prefix(k).map(|rest| (u64::from(*value), rest))
                    })?;
                (p * n, rest)
            }
        };
        let place = if part.0 >= 1000 {
            1000
        } else if part.0 >= 100 {
            100
        } else {
            10
        };
        if place >= ceiling {
            return None;
        }
        ceiling = place;
        sum += part.0;
        text = part.1;
    }
    (sum > 0).then_some(sum)
}

fn integer(mut text: &str) -> Option<u64> {
    if let Some(value) = ascii_number(text) {
        return Some(value);
    }
    let mut sum = 0u64;
    for (key, glyph, scale) in LARGE {
        if let Some((head, tail)) = split(text, key).or_else(|| split(text, glyph)) {
            let n = small(head)?;
            if n == 0 {
                return None;
            }
            sum = sum.checked_add(n.checked_mul(*scale)?)?;
            text = tail;
        }
    }
    if text.is_empty() {
        (sum != 0).then_some(sum)
    } else {
        sum.checked_add(small(text)?)
    }
}

fn decimal(text: &str) -> Option<Decimal> {
    let sign = text.strip_prefix("まいなす").or_else(|| {
        let first = text.chars().next()?;
        matches!(first, '-' | '−' | '－').then(|| &text[first.len_utf8()..])
    });
    let number = sign.unwrap_or(text);
    let punctuation = || {
        let (at, c) = number
            .char_indices()
            .find(|&(_, c)| matches!(c, '.' | '．'))?;
        Some((&number[..at], &number[at + c.len_utf8()..]))
    };
    let (whole, tail) = split(number, "てん")
        .or_else(punctuation)
        .map_or((number, None), |(a, b)| (a, Some(b)));
    let mut value = Decimal {
        whole: integer(whole)?,
        fraction: 0,
        width: 0,
        negative: sign.is_some(),
    };
    if let Some(mut tail) = tail {
        if tail.is_empty() {
            return None;
        }
        while !tail.is_empty() {
            let c = tail.chars().next()?;
            let (n, rest) = if let Some(n) = printed_digit(c) {
                (n, &tail[c.len_utf8()..])
            } else {
                digit(tail)?
            };
            if value.width == 6 {
                return None;
            }
            value.width += 1;
            value.fraction = value.fraction * 10 + n as u32;
            tail = rest;
        }
    }
    Some(value)
}

fn day(text: &str) -> Option<u64> {
    const DAYS: &[(&str, u8)] = &[
        ("ついたち", 1),
        ("ふつか", 2),
        ("みっか", 3),
        ("よっか", 4),
        ("いつか", 5),
        ("むいか", 6),
        ("なのか", 7),
        ("ようか", 8),
        ("ここのか", 9),
        ("とおか", 10),
        ("はつか", 20),
    ];
    DAYS.iter()
        .find_map(|(s, n)| (*s == text).then_some(u64::from(*n)))
        .or_else(|| text.strip_suffix("にち").and_then(integer))
        .or_else(|| {
            text.strip_suffix("よっか")
                .and_then(integer)
                .and_then(|n| n.checked_add(4))
        })
}

fn date(text: &str) -> Option<Rule> {
    let (year, month, day) = if let Some((year, tail)) = split(text, "/") {
        let (month, day) = split(tail, "/")?;
        (
            Some(ascii_number(year)?),
            ascii_number(month)?,
            ascii_number(day)?,
        )
    } else {
        let (year, tail) = match split(text, "ねん") {
            Some((year, tail)) => (Some(integer(year)?), tail),
            None => (None, text),
        };
        let (month, date) = split(tail, "がつ")?;
        (year, integer(month)?, day(date)?)
    };
    let year = match year {
        Some(n @ 1..=9999) => Some(n as u32),
        Some(_) => return None,
        None => None,
    };
    let leap = year.is_none_or(|n| n % 4 == 0 && (n % 100 != 0 || n % 400 == 0));
    let max = match month {
        2 => 28 + u64::from(leap),
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return None,
    };
    (day > 0 && day <= max).then_some(Rule::Date(year.map(u64::from), month, day))
}

fn assimilated(text: &str) -> Option<u64> {
    integer(text).or_else(|| {
        for (key, last) in [
            ("いっ", 1),
            ("ろっ", 6),
            ("はっ", 8),
            ("じゅっ", 10),
            ("じっ", 10),
        ] {
            if let Some(base) = text.strip_suffix(key) {
                return if base.is_empty() {
                    Some(last)
                } else if last == 10 {
                    let n = integer(base)?;
                    let digit = u64::from(div10(n).1);
                    (digit != 0).then_some(())?;
                    n.checked_sub(digit)?.checked_add(digit * 10)
                } else {
                    integer(base)?.checked_add(last)
                };
            }
        }
        None
    })
}

fn clock(text: &str) -> Option<Rule> {
    let (period, text) = if let Some(tail) = text.strip_prefix("ごぜん") {
        ("午前", tail)
    } else if let Some(tail) = text.strip_prefix("ごご") {
        ("午後", tail)
    } else {
        ("", text)
    };
    let (hour, minute) = if let Some((h, m)) = split(text, ":") {
        (ascii_number(h)?, Some(ascii_number(m)?))
    } else {
        let (h, m) = split(text, "じ")?;
        // The first じ can belong to じゅう. Choose the terminal hour marker.
        let (h, m) = if m.starts_with('ゅ') {
            let marker = h.len() + "じ".len() + split(m, "じ")?.0.len();
            (&text[..marker], &text[marker + "じ".len()..])
        } else {
            (h, m)
        };
        let minute = match m {
            "" => None,
            "はん" => Some(30),
            _ => Some(assimilated(
                m.strip_suffix("ふん").or_else(|| m.strip_suffix("ぷん"))?,
            )?),
        };
        (integer(h)?, minute)
    };
    (hour <= if period.is_empty() { 23 } else { 12 } && minute.is_none_or(|n| n < 60))
        .then_some(Rule::Time(period, hour, minute))
}

impl Number {
    /// Recognizes one complete span. There is no prefix consumption.
    #[inline(never)]
    pub fn parse(reading: &str) -> Option<Self> {
        if reading.len() > 128 {
            return None;
        }
        if let Some(rule) = date(reading).or_else(|| clock(reading)) {
            return Some(Self(rule));
        }
        if let Some(head) = reading
            .strip_prefix("せっし")
            .and_then(|s| s.strip_suffix("ど"))
        {
            return Some(Self(Rule::Number(decimal(head)?, "℃")));
        }
        if let Some(head) = reading.strip_suffix("わり") {
            let whole = integer(head)?.checked_mul(10)?;
            if whole <= 100 {
                return Some(Self(Rule::Number(
                    Decimal {
                        whole,
                        fraction: 0,
                        width: 0,
                        negative: false,
                    },
                    "%",
                )));
            }
        }
        for (phrase, n) in [("ひとり", 1), ("ふたり", 2)] {
            if reading == phrase {
                return Some(Self(Rule::Number(
                    Decimal {
                        whole: n,
                        fraction: 0,
                        width: 0,
                        negative: false,
                    },
                    "人",
                )));
            }
        }
        for (key, unit, mode) in UNITS {
            if let Some(head) = reading.strip_suffix(key) {
                let mut value = decimal(head);
                if value.is_none() && mode & ASSIMILATE != 0 {
                    value = assimilated(head).map(|whole| Decimal {
                        whole,
                        fraction: 0,
                        width: 0,
                        negative: false,
                    });
                }
                if let Some(value) = value {
                    if mode & WHOLE_ONLY != 0 && (value.negative || value.width != 0) {
                        return None;
                    }
                    return Some(Self(Rule::Number(value, unit)));
                }
            }
        }
        decimal(reading).map(|number| Self(Rule::Number(number, "")))
    }

    /// Renders one form into bounded caller storage.
    #[inline(never)]
    pub fn render<'a>(&self, style: Style, destination: &'a mut [u8]) -> Option<&'a str> {
        let mut out = Writer {
            destination,
            length: 0,
        };
        match self.0 {
            Rule::Number(value, unit) => {
                if value.negative {
                    out.put("-")?;
                }
                out.integer(value.whole, style)?;
                if value.width != 0 {
                    out.put(match style {
                        Style::Arabic => ".",
                        Style::Kanji => "点",
                    })?;
                    out.decimal_digits(u64::from(value.fraction), value.width, style)?;
                }
                out.put(unit)?;
            }
            Rule::Date(year, month, day) => {
                if let Some(year) = year {
                    out.integer(year, style)?;
                    out.put("年")?;
                }
                out.integer(month, style)?;
                out.put("月")?;
                out.integer(day, style)?;
                out.put("日")?;
            }
            Rule::Time(period, hour, minute) => {
                out.put(period)?;
                out.integer(hour, style)?;
                out.put("時")?;
                if let Some(minute) = minute {
                    out.integer(minute, style)?;
                    out.put("分")?;
                }
            }
        }
        core::str::from_utf8(&out.destination[..out.length]).ok()
    }
}

struct Writer<'a> {
    destination: &'a mut [u8],
    length: usize,
}

// Each long-division limb fits into a u32 including the previous remainder.
// The common path never calls a 64-bit division helper on Thumb.
#[inline(never)]
fn div10(n: u64) -> (u64, u8) {
    if let Ok(n) = u32::try_from(n) {
        return (u64::from(n / 10), (n % 10) as u8);
    }
    let mut quotient = 0;
    let mut carry = 0;
    for shift in [48, 32, 16, 0] {
        let limb = (carry << 16) | u32::from((n >> shift) as u16);
        quotient = (quotient << 16) | u64::from(limb / 10);
        carry = limb % 10;
    }
    (quotient, carry as u8)
}

impl Writer<'_> {
    fn put(&mut self, text: &str) -> Option<()> {
        self.destination
            .get_mut(self.length..self.length + text.len())?
            .copy_from_slice(text.as_bytes());
        self.length += text.len();
        Some(())
    }
    fn digit(&mut self, digit: usize, style: Style) -> Option<()> {
        match style {
            Style::Arabic => {
                *self.destination.get_mut(self.length)? = b'0' + digit as u8;
                self.length += 1;
                Some(())
            }
            Style::Kanji => self.put(KANJI[digit]),
        }
    }
    fn decimal_digits(&mut self, mut n: u64, width: u8, style: Style) -> Option<()> {
        let mut reverse = [0; 20];
        let mut length = 0;
        while n != 0 || length < usize::from(width) {
            let (quotient, remainder) = div10(n);
            reverse[length] = remainder;
            length += 1;
            n = quotient;
        }
        for &digit in reverse[..length].iter().rev() {
            self.digit(usize::from(digit), style)?;
        }
        Some(())
    }
    fn integer(&mut self, mut n: u64, style: Style) -> Option<()> {
        if n == 0 || matches!(style, Style::Arabic) {
            return self.decimal_digits(n, 1, style);
        }
        let mut groups = [[0; 4]; 5];
        for group in &mut groups {
            for digit in group {
                (n, *digit) = div10(n);
            }
        }
        for (group, suffix) in groups.iter().zip(["", "万", "億", "兆", "京"]).rev() {
            if *group != [0; 4] {
                for (&digit, unit) in group.iter().zip(["", "十", "百", "千"]).rev() {
                    if digit != 0 {
                        if digit != 1 || unit.is_empty() {
                            self.digit(usize::from(digit), style)?;
                        }
                        self.put(unit)?;
                    }
                }
                self.put(suffix)?;
            }
        }
        Some(())
    }
}
