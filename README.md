# LittleIME

[日本語](README.ja.md)

A small Japanese input method engine in pure Rust. It turns romaji into kana
and kana into kanji, on a microcontroller or in a browser page.

- `no_std`, no allocator, no `unsafe` in the engine crates, no external crates.
- Fixed buffers owned by the caller. A full buffer returns an error and keeps
  the text.
- Damaged dictionaries and arbitrary keys return errors instead of panicking.
  The tests include 100,000 single-byte corruptions of a dictionary.
- Nothing is sent anywhere. The engine has no network code.

**Status: 0.1.0, a technology preview.** The API may change.

## Try it

**In the browser:** <https://siska-tech.github.io/littleime/>

On your computer you need a current stable Rust:

```text
cargo run -p ime-cli -- repl
cargo run -p ime-cli -- keys "n i h o n g o space enter"
```

These commands use the sample dictionary with about 500 words.

## Dictionaries

| Dictionary | Contents | Size | For | License |
| --- | --- | ---: | --- | --- |
| Sample | about 500 words | 17 KB | tests | MIT or Apache-2.0 |
| Web Lite | 100,000 entries | 4.9 MB, 2.9 MB compressed | browser | Mozc dictionary terms |
| Web Full | 500,000 entries | 19.8 MB, 10.0 MB compressed | browser | Mozc dictionary terms |
| Micro | 15,540 entries and a kanji panel | 262,106 bytes | microcontrollers | CC BY-SA 4.0 and Mozc dictionary terms |

Only the sample is in the repository. The others are attached to the releases,
or you build the same bytes yourself (Node.js 24, a download of 137 MB):

```text
node tools/fetch_dictionary_sources.mjs
node tools/build_dictionaries.mjs
```

**The dictionaries have their own licenses.** If you pass one on, keep its
notices: [dictionary licenses](DICTIONARY-LICENSES.md) ·
[where the dictionaries come from](DICTIONARY-PROVENANCE.md).

How good the first candidate is, measured with 100 sentences of UD Japanese
GSD during development. The readings were derived automatically and only partly
checked by people:

| Dictionary | Sentence right at first | Right among the first five | Character errors |
| --- | ---: | ---: | ---: |
| Web Lite | 32 | 41 | 12.7 % |
| Web Full | 45 | 69 | 7.8 % |

For Micro the character error rate in the same corpus was 28.8 %, in a test
with less search memory. Do not compare it directly with the table. It is made
for words and short phrases.

To use your own words, write a tab-separated file (`reading`, `surface`,
`frequency`, optional part of speech):

```text
cargo run -p ime-builder -- build words.tsv --out words.bin
cargo run -p ime-cli -- --dict words.bin repl
```

## Use it

```rust
let dict = Dict::open(include_bytes!("../../../dictionaries/ja-mini.bin")).unwrap();
let mut session = Session::<1024>::new(&dict, InputMode::Hiragana);

for key in "nihongo".chars() {
    session.handle(InputAction::InsertScalar(key)).unwrap();
}
session.handle(InputAction::Convert).unwrap();
session.handle(InputAction::Commit).unwrap();
assert_eq!(session.output(), "日本語");
```

The whole file is [basic.rs](crates/ime-ja/examples/basic.rs).

## On a PicoCalc

LittleIME provides Japanese input in LittleDOʳS, the author's own environment
for the PicoCalc, a handheld with an RP2350. It uses the Micro dictionary from
the SD card. The author uses it on the device and finds typing Japanese
comfortable. [Embedded use](docs/EMBEDDED.md) has the measurements. LittleDOʳS
itself is not in this repository.

Not run on hardware yet:

- **RP2040.** The engine compiles for it, but has not run on that hardware.
- **The smaller build of the device engine** that will replace the one now on
  the PicoCalc. It passed its tests on a CPU model only.
- Long runs, fragmented SD cards, and a systematic test of removing the card
  while typing.

## Crates

| Crate | Runs on | Purpose |
| --- | --- | --- |
| `ime-core` | anything | Text buffer, input actions, errors |
| `ime-dict` | anything | Dictionary readers |
| `ime-ja` | anything | Romaji, conversion, candidates |
| `ime-wasm` | browser | WebAssembly interface |
| `ime-builder` | PC | Builds dictionaries; same input, same bytes |
| `ime-cli` | PC | Demo and measurements |
| `ime-eval` | PC | Measures conversion quality |

The engine crates build for `thumbv6m-none-eabi` (RP2040),
`thumbv8m.main-none-eabihf` (RP2350) and `wasm32-unknown-unknown`.

## Tests

```text
cargo test --workspace
cargo test -p ime-ja --all-features
```

Some tests are marked as ignored, because they need the Micro dictionary and
text that is not in this repository. [The demo](docs/DEMO.md) has its own
tests.

## Known limits

- A web page cannot turn off the input method of the operating system. When
  the demo notices that one is composing, it steps aside.
- The demo was tested with the Chromium, Firefox and WebKit engines on a PC.
  Not tested: Safari itself, real phones, screen readers.
- The keyboard of a phone sends finished text, which cannot be converted. The
  demo has its own kana keyboard for that.
- With the Micro dictionary, the end of a clause cannot always be moved in
  short sentences.
- There is no learning and no user dictionary.
- The evaluation sentences in `tests/eval` were written by an AI model and
  have not been reviewed by independent readers.

More: [dictionary format](docs/DICTIONARY_FORMAT.md) ·
[romaji rules](docs/ROMAJI_SPEC.md) · [changes](CHANGELOG.md)

## License

The program code is available under [MIT](LICENSE-MIT) or
[Apache-2.0](LICENSE-APACHE), at your option. This also covers the sample
dictionary and the test data, which were made for this project. The other
dictionaries have [their own licenses](DICTIONARY-LICENSES.md). See also
[third-party licenses](THIRD-PARTY-LICENSES.md).
