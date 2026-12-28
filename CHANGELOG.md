# Changes

## 0.1.0

First public version.

- Romaji to kana, kana to kanji, candidates, clause editing.
- Dictionaries in memory, in memory-mapped Flash or read in small pieces from
  storage such as an SD card.
- Staged verification: typing can start before a dictionary on slow storage
  has been checked completely.
- WebAssembly interface, and a browser demo that converts inside the page.
- Dictionaries made from the Mozc open-source dictionary, with the tools that
  build them: Web Lite, Web Full and Micro.
