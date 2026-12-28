//! Table-driven romaji -> kana transducer.
//!
//! The whole rule set is a static, flash-resident table (`&'static str`), so
//! the "FSM" is a longest-prefix matcher over that table with three explicit
//! tie-break rules. Behavior is specified in `docs/ROMAJI_SPEC.md` and
//! covered exhaustively by unit tests. No regex, no allocator, no unsafe.
//!
//! Ambiguous cases (normative):
//! - `nn` -> `ん`, `n'` -> `ん` (apostrophe commits a word-final `n`).
//! - A bare `n` stays pending while it can still extend (`na`, `ny...`).
//! - On force-flush (Convert/Commit/mode switch/direct insertion) a pending
//!   `n` becomes `ん`; unromaji-able residue passes through as typed ASCII.
//! - Doubled consonant (`tt`, `kk`, ...) before a valid onset -> `っ` + onset.
//!   `nn` is handled by the exact rule first, never as geminate.
//! - `x`/`l` prefixes produce small/variant kana (`xa`..`xo`, `xtu`, `xya`,
//!   `xwa` = `ゎ`, `xka` = `ゕ`, `xke` = `ゖ`).
//! - `-` -> `ー` (long mark).
//! - Characters outside `[a-z'-]` are not romaji: the pending buffer is
//!   flushed first, then the character is inserted literally.

/// One mapping rule. Patterns are 1..=3 bytes of `[a-z'-]`.
#[derive(Debug)]
pub struct Rule {
    /// ASCII romaji pattern.
    pub pattern: &'static str,
    /// Kana output (hiragana scalars; katakana mode is applied afterwards).
    pub kana: &'static str,
}

/// The full table. `n` alone is intentionally absent (pending marker; see
/// [`FLUSH_N`]). Sorted order is irrelevant: matching is longest-prefix.
pub const RULES: &[Rule] = &[
    // vowels
    R("a", "あ"),
    R("i", "い"),
    R("u", "う"),
    R("e", "え"),
    R("o", "お"),
    // k
    R("ka", "か"),
    R("ki", "き"),
    R("ku", "く"),
    R("ke", "け"),
    R("ko", "こ"),
    R("kya", "きゃ"),
    R("kyu", "きゅ"),
    R("kyo", "きょ"),
    // s
    R("sa", "さ"),
    R("shi", "し"),
    R("su", "す"),
    R("se", "せ"),
    R("so", "そ"),
    R("sha", "しゃ"),
    R("shu", "しゅ"),
    R("sho", "しょ"),
    R("si", "し"),
    R("syi", "しぃ"),
    R("syu", "しゅ"),
    R("sya", "しゃ"),
    R("sye", "しぇ"),
    R("syo", "しょ"),
    // t
    R("ta", "た"),
    R("chi", "ち"),
    R("tsu", "つ"),
    R("te", "て"),
    R("to", "と"),
    R("ti", "ち"),
    R("tu", "つ"),
    R("thu", "てゅ"),
    R("cha", "ちゃ"),
    R("chu", "ちゅ"),
    R("cho", "ちょ"),
    R("tya", "ちゃ"),
    R("tyu", "ちゅ"),
    R("tyo", "ちょ"),
    // n
    R("na", "な"),
    R("ni", "に"),
    R("nu", "ぬ"),
    R("ne", "ね"),
    R("no", "の"),
    R("nya", "にゃ"),
    R("nyu", "にゅ"),
    R("nyo", "にょ"),
    // h
    R("ha", "は"),
    R("hi", "ひ"),
    R("fu", "ふ"),
    R("he", "へ"),
    R("ho", "ほ"),
    R("hu", "ふ"),
    R("hya", "ひゃ"),
    R("hyu", "ひゅ"),
    R("hyo", "ひょ"),
    // m
    R("ma", "ま"),
    R("mi", "み"),
    R("mu", "む"),
    R("me", "め"),
    R("mo", "も"),
    R("mya", "みゃ"),
    R("myu", "みゅ"),
    R("myo", "みょ"),
    // y
    R("ya", "や"),
    R("yu", "ゆ"),
    R("yo", "よ"),
    // r
    R("ra", "ら"),
    R("ri", "り"),
    R("ru", "る"),
    R("re", "れ"),
    R("ro", "ろ"),
    R("rya", "りゃ"),
    R("ryu", "りゅ"),
    R("ryo", "りょ"),
    // w
    R("wa", "わ"),
    R("wo", "を"),
    // g
    R("ga", "が"),
    R("gi", "ぎ"),
    R("gu", "ぐ"),
    R("ge", "げ"),
    R("go", "ご"),
    R("gya", "ぎゃ"),
    R("gyu", "ぎゅ"),
    R("gyo", "ぎょ"),
    // z / j
    R("za", "ざ"),
    R("zi", "じ"),
    R("zu", "ず"),
    R("ze", "ぜ"),
    R("zo", "ぞ"),
    R("ja", "じゃ"),
    R("ji", "じ"),
    R("ju", "じゅ"),
    R("je", "じぇ"),
    R("jo", "じょ"),
    R("jyi", "じぃ"),
    R("jya", "じゃ"),
    R("jyu", "じゅ"),
    R("jye", "じぇ"),
    R("jyo", "じょ"),
    R("zha", "じゃ"),
    R("zhu", "じゅ"),
    R("zho", "じょ"),
    R("zya", "じゃ"),
    R("zyi", "じぃ"),
    R("zyu", "じゅ"),
    R("zyo", "じょ"),
    // d
    R("da", "だ"),
    R("di", "ぢ"),
    R("du", "づ"),
    R("de", "で"),
    R("do", "ど"),
    R("dya", "ぢゃ"),
    R("dyu", "ぢゅ"),
    R("dyo", "ぢょ"),
    // b
    R("ba", "ば"),
    R("bi", "び"),
    R("bu", "ぶ"),
    R("be", "べ"),
    R("bo", "ぼ"),
    R("bya", "びゃ"),
    R("byu", "びゅ"),
    R("byo", "びょ"),
    // p
    R("pa", "ぱ"),
    R("pi", "ぴ"),
    R("pu", "ぷ"),
    R("pe", "ぺ"),
    R("po", "ぽ"),
    R("pya", "ぴゃ"),
    R("pyu", "ぴゅ"),
    R("pyo", "ぴょ"),
    // v
    R("va", "ヴ"),
    R("vi", "ゔぃ"),
    R("vu", "ゔ"),
    R("ve", "ゔぇ"),
    R("vo", "ゔぉ"),
    // c (romaji-variety aliases; cha/chi/chu/cho already defined above)
    R("ca", "か"),
    R("ci", "ち"),
    R("cu", "く"),
    R("ce", "せ"),
    R("co", "こ"),
    R("che", "ちぇ"),
    // f
    R("fa", "ふぁ"),
    R("fi", "ふぃ"),
    R("fe", "ふぇ"),
    R("fo", "ふぉ"),
    // n-commit aliases
    R("nn", "ん"),
    R("n'", "ん"),
    // long mark
    R("-", "ー"),
    // small / variant kana via x and l prefixes
    R("xa", "ぁ"),
    R("xi", "ぃ"),
    R("xu", "ぅ"),
    R("xe", "ぇ"),
    R("xo", "ぉ"),
    R("xtu", "っ"),
    R("xtsu", "っ"),
    R("xya", "ゃ"),
    R("xyu", "ゅ"),
    R("xyo", "ょ"),
    R("xwa", "ゎ"),
    R("xka", "ゕ"),
    R("xke", "ゖ"),
    R("la", "ぁ"),
    R("li", "ぃ"),
    R("lu", "ぅ"),
    R("le", "ぇ"),
    R("lo", "ぉ"),
    R("ltu", "っ"),
    R("ltsu", "っ"),
    R("lya", "ゃ"),
    R("lyu", "ゅ"),
    R("lyo", "ょ"),
    R("lwa", "ゎ"),
    R("lka", "ゕ"),
    R("lke", "ゖ"),
];

#[allow(non_snake_case)]
const fn R(pattern: &'static str, kana: &'static str) -> Rule {
    Rule { pattern, kana }
}

/// A pending `n` flushes to this on force-flush boundaries.
pub const FLUSH_N: &str = "ん";

/// Consonants that can begin a geminate (`tt` -> `っt`). `n` is excluded:
/// `nn` is an exact rule. Letters are exactly the onsets with multi-char
/// rules in [`RULES`] that can follow `っ` in real words.
const GEMINATE_ONSETS: &[u8] = b"bcdfgjkmprstv";

/// Maximum pending romaji bytes. Longest pattern is 4 bytes (`xtsu`/`ltsu`),
/// so 5 bytes is sufficient before every prefix resolves.
pub const MAX_ROMAJI: usize = 5;

/// Whether `c` participates in romaji matching.
#[must_use]
pub fn is_romaji_char(c: char) -> bool {
    c.is_ascii_lowercase() || c == '\'' || c == '-'
}

/// Exact rule lookup for the full string (`None` for bare `n`).
#[must_use]
pub fn lookup_exact(s: &[u8]) -> Option<&'static Rule> {
    RULES.iter().find(|r| r.pattern.as_bytes() == s)
}

/// Longest rule that is a strict prefix of `s` (used at flush time).
#[must_use]
fn longest_rule_prefix(s: &[u8]) -> Option<&'static Rule> {
    let mut best: Option<&'static Rule> = None;
    for r in RULES {
        let p = r.pattern.as_bytes();
        if p.len() < s.len() && s.starts_with(p) && best.is_none_or(|b| p.len() > b.pattern.len()) {
            best = Some(r);
        }
    }
    best
}

/// Whether more romaji input could still complete a rule from `s`.
#[must_use]
pub fn can_extend(s: &[u8]) -> bool {
    if s.is_empty() {
        return true;
    }
    RULES.iter().any(|r| r.pattern.as_bytes().starts_with(s))
}

/// A pending romaji byte buffer.
#[derive(Clone, Default)]
pub struct RomajiBuffer {
    buf: [u8; MAX_ROMAJI],
    len: usize,
}

impl RomajiBuffer {
    /// Empty buffer.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            buf: [0; MAX_ROMAJI],
            len: 0,
        }
    }

    /// Current pending bytes.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    /// Whether nothing is pending.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Removes the last byte (Backspace restores partial romaji state).
    pub fn pop(&mut self) -> Option<u8> {
        if self.len == 0 {
            return None;
        }
        self.len -= 1;
        Some(self.buf[self.len])
    }

    /// Clears all pending bytes.
    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// Feeds one character, emitting kana through `emit`.
    ///
    /// `emit` failure (capacity) propagates; already-emitted output stays
    /// (the caller's pending buffer is the source of truth; the romaji
    /// buffer is at most 5 bytes and is dropped by Cancel semantics).
    pub fn feed<E: FnMut(&str) -> Result<(), ime_core::Error>>(
        &mut self,
        c: char,
        mut emit: E,
    ) -> Result<(), ime_core::Error> {
        if !is_romaji_char(c) {
            // Not romaji: flush partial romaji first, then pass through.
            self.force_flush(&mut emit)?;
            let mut tmp = [0u8; 4];
            return emit(c.encode_utf8(&mut tmp));
        }
        if self.len == MAX_ROMAJI {
            // Cannot happen with a valid table, but degrade gracefully.
            self.force_flush(&mut emit)?;
        }
        self.buf[self.len] = c as u8;
        self.len += 1;

        loop {
            if self.len == 0 {
                return Ok(());
            }
            // 1. Exact match consumes everything.
            if let Some(r) = lookup_exact(self.bytes()) {
                emit(r.kana)?;
                self.len = 0;
                return Ok(());
            }
            // 2. Still extendable: wait for more input.
            if can_extend(self.bytes()) {
                return Ok(());
            }
            // 3. Geminate: doubled consonant before a valid onset -> っ.
            let b = self.bytes();
            if b.len() >= 2 && b[0] == b[1] && b[0] != b'n' && GEMINATE_ONSETS.contains(&b[0]) {
                emit("っ")?;
                self.buf.copy_within(1..self.len, 0);
                self.len -= 1;
                continue;
            }
            // 4. Longest rule that is a prefix -> emit it, retry with rest.
            if let Some(r) = longest_rule_prefix(b) {
                emit(r.kana)?;
                let plen = r.pattern.len();
                self.buf.copy_within(plen..self.len, 0);
                self.len -= plen;
                continue;
            }
            // 5. Word-final n before a non-extending letter: ん.
            if b[0] == b'n' {
                emit(FLUSH_N)?;
                self.buf.copy_within(1..self.len, 0);
                self.len -= 1;
                continue;
            }
            // 6. Unbound romaji char: pass through literally (matches the
            //    behavior of mainstream desktop IMEs for `q`, `wi`, ...).
            emit(core::str::from_utf8(&b[..1]).unwrap_or(""))?;
            self.buf.copy_within(1..self.len, 0);
            self.len -= 1;
        }
    }

    /// Flushes everything pending at a boundary (Convert/Commit/mode
    /// switch). `n` -> `ん`; anything unmatchable passes through as ASCII.
    pub fn force_flush<E: FnMut(&str) -> Result<(), ime_core::Error>>(
        &mut self,
        mut emit: E,
    ) -> Result<(), ime_core::Error> {
        while self.len > 0 {
            if let Some(r) = lookup_exact(self.bytes()) {
                emit(r.kana)?;
                self.len = 0;
            } else if let Some(r) = longest_rule_prefix(self.bytes()) {
                emit(r.kana)?;
                let plen = r.pattern.len();
                self.buf.copy_within(plen..self.len, 0);
                self.len -= plen;
            } else if self.buf[0] == b'n' {
                emit(FLUSH_N)?;
                self.buf.copy_within(1..self.len, 0);
                self.len -= 1;
            } else {
                emit(core::str::from_utf8(&self.buf[..1]).unwrap_or(""))?;
                self.buf.copy_within(1..self.len, 0);
                self.len -= 1;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ime_core::Utf8Buf;
    use std::string::{String, ToString};

    fn run(input: &str, force: bool) -> String {
        let mut rb = RomajiBuffer::new();
        let mut out = Utf8Buf::<256>::new();
        for c in input.chars() {
            rb.feed(c, |s| out.push_str(s)).unwrap();
        }
        if force {
            rb.force_flush(|s| out.push_str(s)).unwrap();
        }
        // Append leftover romaji so tests can assert pending state too.
        let mut full = out.as_str().to_string();
        if let Ok(rest) = core::str::from_utf8(rb.bytes()) {
            full.push_str(rest);
        }
        full
    }

    #[test]
    fn basic_words() {
        assert_eq!(run("nihon", true), "にほん");
        assert_eq!(run("toukyou", true), "とうきょう");
        assert_eq!(run("sensei", true), "せんせい");
        assert_eq!(run("kyouto", true), "きょうと");
        // Spec: bare "kyoto" is kyo+to (mainstream IMEs behave the same).
        assert_eq!(run("kyoto", true), "きょと");
        assert_eq!(run("katakana", true), "かたかな");
        assert_eq!(run("sushi-", true), "すしー");
        // Without a boundary, the long mark stays pending as itself.
        assert_eq!(run("sushi-", false), "すしー");
    }

    #[test]
    fn n_rules() {
        assert_eq!(run("nn", true), "ん");
        assert_eq!(run("n'", true), "ん");
        assert_eq!(run("n", true), "ん"); // force flush at boundary
        assert_eq!(run("n", false), "n"); // still pending without boundary
        assert_eq!(run("nna", true), "んあ"); // Desktop Mozc's nn consumes both keys.
        assert_eq!(run("n'ya", true), "んや");
        assert_eq!(run("nyan", true), "にゃん"); // na..n: n pending -> flush ん
                                                 // こんな needs "konnna" or "kon'na" under these rules.
        assert_eq!(run("konna", true), "こんあ");
        assert_eq!(run("konnna", true), "こんな");
        assert_eq!(run("kon'na", true), "こんな");
        assert_eq!(run("shinbun", true), "しんぶん");
        // Greedy `ny` binds: "honya" -> ほにゃ; the separator disambiguates.
        assert_eq!(run("honya", true), "ほにゃ");
        assert_eq!(run("hon'ya", true), "ほんや");
        // Greedy nn binds first: "konnichiwa" -> ko+nn+i... = こんいちわ.
        assert_eq!(run("konnichiwa", true), "こんいちわ");
        // Spec: "wa" maps to わ (Mozc-style; readings are phonetic, the
        // conversion layer handles particles). The greeting is typed with
        // "ha": kon'nichiha -> こんにちは.
        assert_eq!(run("kon'nichiha", true), "こんにちは");
    }

    #[test]
    fn geminates() {
        assert_eq!(run("gakkou", true), "がっこう");
        assert_eq!(run("kitte", true), "きって");
        assert_eq!(run("zassou", true), "ざっそう");
        assert_eq!(run("appu", true), "あっぷ");
        // "tto" at start: っと
        assert_eq!(run("tto", true), "っと");
        assert_eq!(run("n'", false), "ん"); // exact rule consumes immediately
    }

    #[test]
    fn small_kana_and_long() {
        assert_eq!(run("koreha", true), "これは");
        assert_eq!(run("mon-", true), "もんー");
        assert_eq!(run("xtu", true), "っ");
        assert_eq!(run("laka", true), "ぁか");
        assert_eq!(run("xwa", true), "ゎ");
        assert_eq!(run("xya", true), "ゃ");
        assert_eq!(run("xa", true), "ぁ");
    }

    #[test]
    fn passthrough() {
        // Uppercase and digits are not romaji.
        assert_eq!(run("AI", true), "AI");
        assert_eq!(run("123", true), "123");
        // Unbound lowercase letters pass through literally (mainstream IME).
        assert_eq!(run("q", true), "q");
        assert_eq!(run("qi", true), "qい");
        // Direct kana insertion flushes pending romaji first.
        assert_eq!(run("kaか", true), "かか");
    }

    /// Compare the required cases against the desktop Mozc preedit rules.
    #[test]
    fn desktop_mozc_romaji_cases() {
        // Doubled-n ambiguity: greedy nn (Mozc-style).
        assert_eq!(run("konna", true), "こんあ"); // documented ambiguity
        assert_eq!(run("kon'na", true), "こんな"); // separator resolves it
        assert_eq!(run("minna", true), "みんあ");
        assert_eq!(run("annai", true), "あんあい");
        assert_eq!(run("kanna", true), "かんあ");
        assert_eq!(run("nna", true), "んあ"); // documented ambiguity
        assert_eq!(run("n'ya", true), "んや");
        assert_eq!(run("nn", true), "ん");
        // n flushes before other consonants -> かんぱい, not かな..
        assert_eq!(run("kanpai", true), "かんぱい");
        // Geminate.
        assert_eq!(run("gakkou", true), "がっこう");
        // s-row and z/j-row aliases (Hepburn + Kunreishiki spellings).
        assert_eq!(run("shi", true), "し");
        assert_eq!(run("si", true), "し");
        assert_eq!(run("ji", true), "じ");
        assert_eq!(run("zi", true), "じ");
        assert_eq!(run("jya", true), "じゃ");
        assert_eq!(run("zya", true), "じゃ");
        assert_eq!(run("jidai", true), "じだい");
        assert_eq!(run("jyidai", true), "じぃだい");
        assert_eq!(run("zyidai", true), "じぃだい");
        // Neighbors of the checklist (regression protection for the table).
        assert_eq!(run("jyu", true), "じゅ");
        assert_eq!(run("jyo", true), "じょ");
        assert_eq!(run("sya", true), "しゃ");
        assert_eq!(run("tu", true), "つ");
    }

    #[test]
    fn backspace_semantics_via_pop() {
        let mut rb = RomajiBuffer::new();
        let mut out = Utf8Buf::<16>::new();
        for c in "kak".chars() {
            rb.feed(c, |s| out.push_str(s)).unwrap();
        }
        assert_eq!(rb.bytes(), b"k"); // "ka" emitted, "k" pending
        assert_eq!(out.as_str(), "か");
        rb.pop(); // removes pending 'k'
        assert!(rb.is_empty());
        // Next pop would hit the already-emitted か at session level.
    }

    /// C3 support: every 1- and 2-character input from a broad character set
    /// must feed without panic and leave valid UTF-8 output + buffer state.
    #[test]
    fn exhaustive_two_char_inputs_no_panic() {
        let alphabet: std::vec::Vec<char> = {
            let mut v: std::vec::Vec<char> = (0x20u8..0x7F).map(|b| b as char).collect();
            v.extend('\u{3040}'..'\u{30FF}'); // kana block
            v.push('\u{2018}');
            v.push('\u{2019}');
            v.push('\u{FF71}'); // halfwidth kana
            v.push('\u{1F600}'); // emoji
            v
        };
        for a in &alphabet {
            for b in alphabet.iter().chain(core::iter::once(&'\0')) {
                let mut rb = RomajiBuffer::new();
                let mut out = Utf8Buf::<64>::new();
                let _ = rb.feed(*a, |s| out.push_str(s));
                let _ = rb.feed(*b, |s| out.push_str(s));
                let _ = rb.force_flush(|s| out.push_str(s));
                assert!(core::str::from_utf8(out.as_str().as_bytes()).is_ok());
                assert!(core::str::from_utf8(rb.bytes()).is_ok());
            }
        }
    }

    #[test]
    fn table_sanity() {
        for r in RULES {
            assert!(!r.pattern.is_empty());
            assert!(r.pattern.len() <= 4, "{}", r.pattern);
            assert!(r
                .pattern
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'\'' || b == b'-'));
            assert!(!r.kana.is_empty());
        }
        // No duplicate patterns.
        for (i, a) in RULES.iter().enumerate() {
            for b in RULES.iter().skip(i + 1) {
                assert_ne!(a.pattern, b.pattern, "dup {}", a.pattern);
            }
        }
        // `n` alone must NOT be a rule (pending marker).
        assert!(lookup_exact(b"n").is_none());
    }
}
