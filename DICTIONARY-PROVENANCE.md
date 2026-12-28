# Where the dictionaries come from

Every input is pinned by its SHA-256 in
[tools/dictionary-sources.json](tools/dictionary-sources.json), every output
in [dictionaries/published.json](dictionaries/published.json). Building from
these inputs gives exactly these outputs:

```text
node tools/fetch_dictionary_sources.mjs
node tools/build_dictionaries.mjs
```

The first command downloads about 137 MB. The second stops if one byte of a
result differs. Node.js 24 is enough, nothing has to be installed.

## Inputs from Mozc

Repository <https://github.com/google/mozc>, commit
`2b9916deb8204f121a91e6ddad7bf88f0567d706`, folder `src/data/dictionary_oss`.
License: [the Mozc dictionary terms](DICTIONARY-LICENSES.md#the-mozc-dictionary-terms),
which Mozc's license file states for `src/data/dictionary*`.

| File | Bytes | SHA-256 |
| --- | ---: | --- |
| `dictionary00.txt` | 7,117,042 | `039b20a4b438ab7093b5ac4cef156dac0b14b1a9085eaa8e2f1fb22be7c25e69` |
| `dictionary01.txt` | 6,379,481 | `520eff6061e4c5e353c9be3e5c1a15045073cf9f0a923dddac49a9ad326c1271` |
| `dictionary02.txt` | 6,494,703 | `179724de6225d211ccaff4b9cffc77bb3c0efdb741b8048d732cc21f5732c2f1` |
| `dictionary03.txt` | 7,372,167 | `ce17e3b0bcc99e93f62bfffce2a90b949cbddd1888ae39f8eed5ce1e39db8886` |
| `dictionary04.txt` | 5,353,565 | `344ffdeb3e47da57bd61f205d44c7e603a3133c650efbe6fb2ebf1ba1d2cb85e` |
| `dictionary05.txt` | 5,285,802 | `9b19fc5846dd7cb99ce8c042b4323221c612fe7a4ad74dae76d8709b3f3a188f` |
| `dictionary06.txt` | 5,342,742 | `81fdbd1c2c43be71c9fb29008be4816f2b67077a19c3ce9360c6f7a9b0de983b` |
| `dictionary07.txt` | 5,296,664 | `22313f1e26bf6c79ae01e1097f64a610014025e3ae3de3ff9f0687084ec7f835` |
| `dictionary08.txt` | 4,859,410 | `65bb3f78f21dbe07597dbf484cdbf36a3d8a287c7eb02e32bdbb0523679d21bb` |
| `dictionary09.txt` | 6,656,910 | `4de999526072040953294b2b326db4a0064a2e896213246f6eb0969caf7cf5ce` |
| `id.def` | 151,747 | `07a05a268c3783b7e02b36e4aa591555a2dd19a1f3c93891576740761c154f2d` |
| `connection_single_column.txt` | 36,432,016 | `07aa59453223ecbff74739b5219da7bfdc6a3691a6f8a13a56fc2d4d509432c5` |

`dictionary00.txt` to `dictionary09.txt` hold the words with their costs,
`id.def` the names of the word classes, and `connection_single_column.txt` the
cost of putting one class after another. Not used: `aux_dictionary.tsv`,
`dictionary_filter.tsv`, `evaluation.tsv`, `reading_correction.tsv`, and the
collocation and suggestion files.

## Input from UD Japanese GSD

Repository <https://github.com/UniversalDependencies/UD_Japanese-GSD>, release
`r2.18`. License: CC BY-SA 4.0. Used only for `micro.clp`.

| File | Bytes | SHA-256 |
| --- | ---: | --- |
| `ja_gsd-ud-train.conllu` | 40,583,344 | `99f67fd88257e7cfe81d81c4b8ee98aff85fc22bb525d907475a2856c8cfa9f3` |

## Inputs in this repository

| File | Bytes | SHA-256 | Origin |
| --- | ---: | --- | --- |
| `dictionaries/koto.skk` | 71,082 | `23dee2f2a58990ea87a730b6cd6525ad0fbbcf556e5e6f9e29f81d5d91ebb899` | Added words. Written for KotoOS from scratch, copied from commit `a4bf729d19d7aa15c607a362f95e1df0615b7922`. CC0 1.0 |
| `dictionaries/extra.skk` | 222 | `4997d3202c668195ad02920633d97ff0b03725c246c4d48b4dc36e8183b34ab2` | Added words, written for LittleDOʳS. CC0 1.0 |
| `dictionaries/micro-kanji.txt` | 19,202 | `1a088f350a9d85a5659a70b6a8f8b30d1bb249aa1da8da1c8b2b24733eda016b` | The kanji that the display font of the device can show (JIS X 0208 and 3 more). Only a list of characters, no font data |
| `tests/fixtures/ja-mini.tsv` | 16,202 | `e7634c3d9d22a0c069b9421108e9e7486b400ea46c3e43513d5e9f6776fec444` | The sample dictionary as text. Written for this project. MIT or Apache-2.0 |

## Outputs

| File | Bytes | SHA-256 |
| --- | ---: | --- |
| `web-starter.lxp` | 20,763 | `8b42fb6f8d453cbdc378bffc11522f6bce1406c1708dfef02c3cf9e1aebb1cdc` |
| `web-starter.csm` | 48,837 | `b88365150e225c75a17063a2144d602b781ccadb0ebe1e295fdbb29830e7bf54` |
| `web-lite.lxp` | 3,429,170 | `3b743d3ddcc817b3f1fedf333e8c44b221150925a2d3bf47dedced7a8c0f987e` |
| `web-lite.csm` | 1,480,417 | `47dd523a5e760b5bf86ab4c4ecb922ad8a426af6cddf5ffc8efebbf446eaa44a` |
| `web-full.lxp` | 17,430,684 | `debfb8e3bf5f5d12e6df16efb11b41a6f53fc83791c45fa113f5c6da68e79dc5` |
| `web-full.csm` | 2,353,581 | `96fdeec5f4bcf3097e7ca1663a6c2b6766ecbedd0539c25eedb3f874f2d4ae4c` |
| `micro.clp` | 262,106 | `d110c6d3d779be5906320be5642a92bc930540ba3b9d4490c7fc64f990b3e4a4` |

| Dictionary | What was done |
| --- | --- |
| Web Lite | The 100,000 entries with the lowest cost. Connection costs rounded to steps of 64 |
| Web Full | The 500,000 entries with the lowest cost. Exact connection costs |
| Web starter | 813 entries for the first moments: the words of the sample dictionary and common endings, with the costs from Mozc |
| Micro | Up to 256 KiB. 15,540 entries chosen from the 60,000 with the lowest cost and from the added words, using word counts from UD Japanese GSD, and a panel of single kanji. Word classes are merged into 14 groups |
| Sample | Built by `ime-builder` from `ja-mini.tsv` |

## Not used in any dictionary

These were used only to measure quality, or were only examined. No published
file contains them, and they are not in this repository: SudachiDict,
KANJIDIC2, vocabulary lists and corpora of NINJAL, the JVS corpus, and texts
from Aozora Bunko. The tests in this repository were written for it, partly
by an AI model.
