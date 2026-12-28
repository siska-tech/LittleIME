# LIDC v1 — LittleIME dictionary format specification

Status: **v1 frozen** (implemented and verified). Extensions are considered only via `flags` bits.

LIDC = **L**ittle-**I**ME **D**i**c**tionary (name retained from the pre-rename
era; the magic bytes `LIDC` are part of the frozen format). Design goals:

1. **Zero-copy**: the reader references the byte slice directly; parsing
   copies nothing.
2. **no_std / no_alloc**: explicitly-widthed little-endian integers; no
   alignment requirements (byte access only).
3. **Fail-closed**: `open()` validates CRC + full scan; every inconsistency
   yields `DictError`. Panics are impossible.
4. **Never persist Rust memory layout** (no transmute; read field by field).

## 1. Header (48 bytes, offset 0x00)

| offset | size | field | description |
|---|---|---|---|
| 0x00 | 4 | magic | `LIDC` |
| 0x04 | 2 | version | u16 = **1** |
| 0x06 | 2 | endian | u16 = `0x4C45` ('L','E'). Mismatch → `WrongEndianness` |
| 0x08 | 4 | flags | u32. **Must be 0 in v1.** Non-zero = unknown extension → `UnsupportedFlags` |
| 0x0C | 4 | total_len | u32 = exact file length. Mismatch → `BadLength` |
| 0x10 | 4 | dict_id | u32 = content identity (§4) |
| 0x14 | 4 | entry_count | u32. 0 → `Empty`. > 4,000,000 → reject |
| 0x18 | 4 | index_off | start of entry array |
| 0x1C | 4 | pool_off | start of string pool |
| 0x20 | 4 | pool_len | string pool length |
| 0x24 | 4 | pos_off | start of POS table |
| 0x28 | 4 | reserved | 0 |
| 0x2C | 4 | crc32 | CRC-32/ISO-HDLC of the **whole file**; this 4-byte field is treated as 0 during the calculation |

Section layout (builder default): `header(0x30) → index → pool → pos`.
Validation is exact: `pos_off + 2 + count*8 == total_len`.

## 2. Entries (16 bytes × entry_count, from `index_off`)

| offset | size | field | description |
|---|---|---|---|
| 0 | 4 | reading_off | pool-relative offset (`pool_off` base) |
| 4 | 4 | surface_off | same |
| 8 | 1 | reading_len | 1..=255. 0 → `BadEntry` |
| 9 | 1 | surface_len | 1..=255. 0 → `BadEntry` |
| 10 | 2 | freq | u16. Higher = more frequent |
| 12 | 2 | pos | POS table index (out of range → `BadEntry`) |
| 14 | 1 | flags | bit0 = RESERVED_SURFACE (build-only word). Others reserved |
| 15 | 1 | reserved | 0 |

- **Sort order**: readings UTF-8 bytes **ascending** (byte-lexicographic).
  Any inversion → `Unsorted`.
- Order within identical readings (builder-determined, reproducible): freq
  descending → surface bytes ascending.
- reading/surface must be valid UTF-8 or `MalformedString`.
- Ranges checked with checked addition: `reading_off + reading_len <=
  pool_len` (else `BadEntry`).

## 3. POS table (from `pos_off`)

```text
u16 count
count × { name_off u32, name_len u16, reserved u16 }
```

`name` is a pool-relative UTF-8 string. Bounds and UTF-8 validated at open.

## 4. dict_id and CRC

- `dict_id` = CRC32(index bytes ‖ pool bytes ‖ pos bytes) — content identity.
  Rebuilding the same source always yields the same value (no timestamps).
- The file CRC treats the field above as 0. The builder assembles with CRC=0
  then seals (`ime_builder::file_crc`). The reader verifies **CRC first**,
  then scans sections (cheap whole-file integrity → expensive structural
  validation).

## 5. `Dict::open` validation order (fail-closed)

1. length ≥ 48 / magic / version / endian / flags → format-family `DictError`
2. `total_len == data.len()`; entry_count non-zero and within cap
3. CRC-32 match (mismatch → `CrcMismatch`)
4. Section ranges fit within total_len (checked arithmetic)
5. All POS records (bounds + UTF-8)
6. All entries (bounds + lengths + pos range + UTF-8 + sort order)

Accessors keep individual bounds checks after `open()` (defense in depth).
Corruption/truncation tests: `crates/ime-dict/tests/corruption.rs` — full
truncation sweep, per-field header tampering, structural tampering after CRC
restamping, and a deterministic LCG fuzz of **100,000** single-byte mutations. Zero panics verified.

## 6. Lookup API

```rust
pub fn lookup_exact(&self, reading: &[u8], out: &mut [u32; MAX_HITS]) -> usize;
pub fn lookup_prefix(&self, prefix: &[u8], out: &mut [u32; MAX_HITS]) -> usize; // MAX_HITS = 16
```

- Binary search to the reading's first position, then linear walk over the
  run in both directions.
- Invalid UTF-8 queries simply return 0 hits (no panic).

## 7. Known limits (v1)

- reading/surface ≤ 255 bytes; ≤ 4,000,000 entries.
- No shared strings, front-coding, or compression in the pool (future
  extension via `flags`). Note: a **deduplicated pool** (each unique string
  stored once, multiple entries referencing it) is already a valid v1 file —
  a prototype confirms format compatibility.
- No chained conversion (bunsetsu splitting). 1 lookup = 1 exact reading or
  prefix.

## 8. Measured sizes

Self-authored ja-mini: 542 entries / 489 unique readings → **17,486 B**
(index 8,672 + pool 8,691 + header/pos 123), 32.3 B/entry average.

Self-authored fx dictionary: 1,078 entries → **43,634 B** (40.5 B/entry).

Synthetic scale series (gen-scale; benchmark data, dedup-inflated caveats in
BENCHMARK_RESULTS §6/§7): 45.96 B/entry uniform from 10k to 300k entries —
**300k entries = 13.8 MB uncompressed** (measured, replaces an earlier
linear extrapolation of ~3 MB @50k readings). At this density, 500k entries
land at ~23 MB (extrapolated from the measured constant).
