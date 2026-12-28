# Romaji → kana conversion specification

Implementation: `crates/ime-ja/src/romaji.rs`. Behavior pinned by tests
(`cargo test -p ime-ja`), including a review checklist test.

## 1. Mechanism

- **Longest greedy match** over a static rule table (`k`/`s`/`t`/`n`/`h`/`m`/
  `y`/`r`/`g`/`z`/`j` series + small-kana + specials). Unmatched trailing
  letters stay in the unsettled buffer.
- Input character classes:
  - lowercase romaji → FSM
  - uppercase, digits, symbols (absent from the table) → **pass through
    directly** (inserted into pending) after flushing unsettled romaji.
  - curly quotes U+2018 / U+2019 → normalized to `'` (separator) before the
    FSM (soft-keyboard accommodation).
  - kana itself → inserted directly after a flush (soft-keyboard co-use).

## 2. Core table (excerpt)

- Seion/yōon: `ka…ko`, `kya…kyo`, `sha`/`shi`→し, `tsu`, `fu`/`hu`→ふ and
  other standard romaji; idiomatic variants `tya/tyu/tyo`, `chya…`, `fya…`.
- Dakuon/handaku/before-n: `ga…`, `za/zu/zo`, `ja/ju/jo`, `pa…` etc.
- Kunrei-shiki: `jya じゃ`, `jyu じゅ`, `jyo じょ`, `jyi じぃ`,
  `jye じぇ`, alongside `zya/zyu/zyo`. `si/syu/syo`, `ti/tyu/to` etc. remain
  from the Hepburn-variant set. `zyi` → じぃ.
- `nn` → ん, `n'` → ん. **A lone `n` never commits as ん (held pending).**
  Example: while typing `nihon` the trailing `n` stays in the romaji buffer
  (pending shows `にほ`); it flushes as `ん` at a consonant outside a valid n-row sequence, punctuation,
  or an input boundary (Enter, mode switch) → `にほん`.
- Gemination: doubled consonant (`tt kk ss cc pp chh`…, GEMINATE_ONSETS =
  `bcdfgjkmprstv`) → `っ` + remainder. `nn` is claimed by the syllabic-n rule
  (`nn` → ん).
- Long mark: `-` → ー. `^`-style not supported.
- Small kana: `xa/xi/xu/xe/xo`, `xka/xke`, `xtsu`, `xya/xyu/xyo` etc., plus
  `l-` aliases (`la` → ぁ); a lone `l` is held.
- Separator `'`: forces a syllable boundary (`hon'ya` → ほんや vs `honya` →
  ほにゃ; `kon'na` → こんな).

## 3. Desktop compatibility evidence

The Mozc desktop default table encodes nn and n' as terminal ん rules,
with no pending suffix. These predictions are table-level evidence, and
the LittleIME column is covered by executable regression tests. Apple's
kana table corroborates individual mappings such as nn/n' and ji/zi.
Microsoft's walkthrough establishes the general input method. Neither
vendor's cited document establishes the whole sequence matrix; actual
Microsoft/macOS desktop results for these sequences remain unverified.

| Keys | Mozc desktop table prediction | LittleIME |
|---|---|---|
| konna | こんあ | こんあ |
| kon'na | こんな | こんな |
| minna | みんあ | みんあ |
| annai | あんあい | あんあい |
| kanna | かんあ | かんあ |
| kanpai | かんぱい | かんぱい |
| gakkou | がっこう | がっこう |
| nn | ん | ん |
| nna | んあ | んあ |
| n'ya | んや | んや |
| jya / zya | じゃ | じゃ |
| jidai | じだい | じだい |
| jyidai / zyidai | じぃだい | じぃだい |

Use kon'na/min'na/an'nai/kan'na for こんな/みんな/あんない/かんな;
a third n also supplies an n-row onset. The explicit apostrophe is
deterministic. Using plain jidai or zidai reaches 時代. wa produces わ and
ha produces は; the greeting こんにちは can be typed kon'nichiha. A lone n
stays pending until context or a boundary; nya binds にゃ. LittleIME's
intentional profile differences include ASCII punctuation handling,
unsupported extended key families and literal passthrough. It does not
implement Mozc's other preedit/mobile tables.

[Desktop Mozc table](https://github.com/google/mozc/blob/master/src/data/preedit/romanji-hiragana.tsv) ·
[Apple kana table](https://support.apple.com/en-eg/guide/japanese-input-method/jpim10277/6.3/mac/26) ·
[Microsoft Japanese IME walkthrough](https://learn.microsoft.com/en-us/globalization/input/japanese-ime)

## 4. Backspace rules

- Unsettled romaji is deleted **first** (`ke` + bs → `k`).
- With romaji empty, delete the previous scalar of pending text.
- Backspace during Selecting cancels conversion (returns to editing state).

## 5. Panic / infinite-loop prevention

- Every input path returns `Result`; buffer overflow is an atomic `Err`
  (text preserved).
- Per input character the FSM either consumes ≥1 byte or moves it to held
  state (no stall).
- Tests: exhaustive 1–2-char inputs over all 95 ASCII chars + kana blocks +
  quotes + halfwidth kana + emoji + NUL
  (`exhaustive_two_char_inputs_no_panic`) — no panic.

## 6. Not supported

- User-configurable priorities for some ambiguous chains (e.g. `kk`+`n`).
- V-sounds (`va` `vi`…), extended `n`+geminate forms (`tn` etc.).
