# Embedded use

The engine crates have no allocator, no `unsafe` and no recursion. They build
for `thumbv6m-none-eabi` and `thumbv8m.main-none-eabihf`:

```text
cargo build --release -p ime-ja --target thumbv6m-none-eabi
```

## Which dictionary reader

| Where the dictionary is | Reader | Feature of `ime-ja` |
| --- | --- | --- |
| RAM or memory-mapped Flash | `ime_dict::Dict` | none |
| Storage read in pieces | `compact_lexicon::stream` | `compact-stream` |

The first uses the LIDC format, which `ime-builder` makes. The second uses the
compact CLP1 format, with clause conversion and more candidates. The Micro
dictionary `micro.clp` has this format. `node tools/build_dictionaries.mjs`
builds it, and its [license](../DICTIONARY-LICENSES.md#the-micro-dictionary)
is CC BY-SA 4.0.

There is one Micro dictionary. The module `ime_ja::numeric` handles numbers
and dates by rules. It costs Flash only if you call it, and the dictionary
stays the same.

## Dictionary on an SD card

Implement `ime_dict::read_at::ReadAt` for your storage and give the reader one
or two small windows of RAM. `Opening` then checks the dictionary in steps:

1. `poll` does a limited amount of work and returns.
2. When `usable` is true, `dict` can convert. The parts that a conversion
   needs have been checked by then.
3. Keep calling `poll` between keys until `complete` is true. That covers the
   checksum of the whole file and all of its structure.

If any check fails, the dictionary is withdrawn. Stop using it and tell the
user. If the card is removed or the file changes, open it again from the
start: an earlier success says nothing about the new content.

Bound the wait. If keys arrive without a pause, still give `poll` a turn from
time to time, or the verification never ends.

## Measured on a device

The author runs this engine on a PicoCalc with an RP2350, as a component of a
larger system that is not part of this repository. The dictionary is 262,106
bytes on an SD card. Median and maximum with automatic key input, from the key
that turns Japanese input on (24 runs; 8 for the first row):

| Until | Checked completely first | In stages |
| --- | ---: | ---: |
| ready for typing | 942 / 944 ms | 54 / 54 ms |
| first letter drawn | 993 / 995 ms | 110 / 111 ms |
| first conversion drawn | 1,032 / 1,035 ms | 526 / 527 ms |

Conversions that run while the verification is still going on are slower: up
to 220 ms instead of 127 ms. The numbers leave out the keyboard scan and the
response time of the display. The times belong to this
dictionary and this device. They say nothing about the browser demo.

Not verified on hardware yet:

- RP2040. For RP2040 this version has only been
compiled. It has not been run on that hardware.
- A smaller build of the same engine. It passed its tests on a CPU model only.

Known limit: in short sentences the end of a clause cannot always be moved,
for example in 私は学生です.
