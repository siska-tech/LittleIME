# Third-party licenses

The Rust code of this repository uses no external crates.

| Part | Where it is used | License | Text |
| --- | --- | --- | --- |
| Mozc open-source dictionary, with material from IPAdic, ICOT Free Software and the Okinawa Dictionary | `web-*`, `micro.clp` | BSD-3-Clause, the NAIST and ICOT terms, public domain | [mozc-LICENSE.txt](licenses/mozc-LICENSE.txt) |
| UD Japanese GSD r2.18 (word counts only) | `micro.clp` | CC BY-SA 4.0 | [CC-BY-SA-4.0.txt](licenses/CC-BY-SA-4.0.txt) |
| Rust standard library, including its allocator for WebAssembly | the `.wasm` file of the demo | MIT or Apache-2.0, and others for some parts | `licenses/rust-standard-library.html` in the demo, copied from the compiler that built it |

The dictionaries are separate files. Their licenses do not change the license
of the program code. Details: [DICTIONARY-LICENSES.md](DICTIONARY-LICENSES.md).
