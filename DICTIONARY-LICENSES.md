# Dictionary licenses

The license depends on the dictionary, not on the program that reads it.

| Dictionary | Files | License |
| --- | --- | --- |
| Sample, about 500 words | `ja-mini.bin` | MIT or Apache-2.0. Written for this project |
| Web starter, Lite, Full | `web-starter.*`, `web-lite.*`, `web-full.*` | The Mozc dictionary terms |
| Micro | `micro.clp` | CC BY-SA 4.0, and the Mozc dictionary terms for the material from Mozc |
| Added words | `koto.skk`, `extra.skk` | [CC0 1.0](licenses/CC0-1.0.txt). Written for KotoOS and LittleDOʳS |

## The Mozc dictionary terms

[mozc-LICENSE.txt](licenses/mozc-LICENSE.txt) is the unchanged file from
Mozc. It has three parts that apply here, and all three must go with every
copy of a dictionary made from Mozc, also when the copy is compressed or part
of a program:

1. **BSD-3-Clause, Google Inc.** Keep the copyright notice, the conditions
   and the disclaimer. Do not use Google's name to endorse your product.
2. **IPAdic: Nara Institute of Science and Technology and ICOT.** Keep the
   copyright notice and the paragraphs after it, including "NO WARRANTY".
3. **Okinawa Dictionary.** Public domain, no conditions.

[mozc-dictionary-README.txt](licenses/mozc-dictionary-README.txt) explains
which words came from where. Mozc does not mark the origin of single entries,
so treat every entry as covered by all of these notices.

## The Micro dictionary

`micro.clp` has room for few words. Which words it holds, and in what order
their candidates appear, also depends on how often words occur in the training
part of **UD Japanese GSD r2.18**. That corpus is under CC BY-SA 4.0. No
sentence of it is in the dictionary. Whether word counts alone carry the
license over is debatable, so this project takes the careful reading and
distributes `micro.clp` under CC BY-SA 4.0.

If you pass `micro.clp` on, keep this credit, say what you changed, and use
the same license for your changed dictionary file:

> Micro dictionary of LittleIME. Uses word counts from UD Japanese GSD r2.18
> (<https://github.com/UniversalDependencies/UD_Japanese-GSD>) by Mai Omura,
> Yusuke Miyao, Hiroshi Kanayama, Hiroshi Matsuda and other contributors,
> based on Google Universal Dependency Treebanks v2.0. The counts were used to
> select and rank words from the Mozc dictionary. License: CC BY-SA 4.0,
> <https://creativecommons.org/licenses/by-sa/4.0/>. No warranty.

## This is not the dictionary of Google Japanese Input

The Mozc project publishes a separate open-source dictionary. The dictionary
of Google Japanese Input is not public and nothing here comes from it.

This page describes how the project reads the licenses. It is not legal advice.
