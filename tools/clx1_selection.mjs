import fs from "node:fs";
import { createHash } from "node:crypto";
import { crc32 } from "node:zlib";

export const compoundKey = (a, b, l, r, flags) => JSON.stringify([a, b, l, r, flags]);
const TRAIN = "99f67fd88257e7cfe81d81c4b8ee98aff85fc22bb525d907475a2856c8cfa9f3";
const functional = /^(助詞|助動詞|接続詞|接頭詞|連体詞)$/u;

export function trainingCounts(file, kind = "gsd") {
  const counts = new Map();
  if (!file) return counts;
  const bytes = fs.readFileSync(file);
  if (kind !== "gsd" || createHash("sha256").update(bytes).digest("hex") !== TRAIN) {
    throw Error("expected the pinned GSD training file");
  }
  for (const line of bytes.toString("utf8").split(/\r?\n/u)) {
    if (!/^\d+\t/u.test(line)) continue;
    const [, surface, lemma] = line.split("\t");
    const row = counts.get(surface) ?? [0, 0];
    ++row[0];
    counts.set(surface, row);
    if (lemma !== "_" && lemma !== surface) {
      const base = counts.get(lemma) ?? [0, 0];
      ++base[1];
      counts.set(lemma, base);
    }
  }
  return counts;
}

export function orderRows(rows, policy, counts) {
  const policies = ["cost", "frequency", "function", "pos-share", "coverage", "compound", "homophones", "balanced"];
  if (!policies.includes(policy)) throw Error("unknown CLX1 selection policy");
  if (policy === "cost") return rows;
  const score = fn => (a, b) => fn(b) - fn(a) || a.cost - b.cost || a.i - b.i;
  const frequency = r => (counts.get(r.surface) ?? [0])[0];
  const forms = r => (counts.get(r.surface) ?? [0, 0])[1];
  const sort = fn => [...rows].sort(score(fn));
  if (policy === "frequency") return sort(frequency);
  if (policy === "function") return sort(r => Number(functional.test(r.pos)));
  if (policy === "coverage") return sort(r => (r.inflecting ? 1 : 0) + (r.attestedForm ? 2 : 0));
  if (policy === "compound") {
    // Favor independently observed multi-kanji words; observed common short
    // words remain useful as separate arcs and share the same frequency credit.
    return sort(r => 2 * Math.log2(1 + frequency(r)) +
      (/\p{Script=Han}{2,}/u.test(r.surface) ? 4 : 0) - r.cost / 48);
  }
  if (policy === "homophones") {
    const seen = new Map();
    const deferred = [];
    const primary = [];
    for (const row of rows) {
      const set = seen.get(row.key) ?? new Set();
      (set.size < 4 || set.has(row.surface) ? primary : deferred).push(row);
      set.add(row.surface);
      seen.set(row.key, set);
    }
    return [...primary, ...deferred];
  }
  if (policy === "pos-share") {
    const buckets = new Map();
    for (const row of sort(frequency)) {
      const key = functional.test(row.pos) ? "functional" : row.pos;
      if (!buckets.has(key)) buckets.set(key, []);
      buckets.get(key).push(row);
    }
    // Approximate row-share rather than claiming an exact byte quota. Borrow
    // unused slots automatically when a class runs out.
    const credit = new Map([["名詞", 48], ["動詞", 14], ["形容詞", 7], ["functional", 12], ["副詞", 6]]);
    const interleaved = [];
    for (let start = 0; interleaved.length < rows.length; start++) {
      for (const [key, entries] of buckets) {
        const take = credit.get(key) ?? 3;
        interleaved.push(...entries.slice(start * take, (start + 1) * take));
      }
    }
    return interleaved;
  }
  return sort(r => 3 * Math.log2(1 + frequency(r)) + Math.log2(1 + forms(r))
    + (functional.test(r.pos) ? 4 : 0) + (r.attestedForm ? 1 : 0) - r.cost / 48);
}

function sealed(file, magic) {
  const bytes = fs.readFileSync(file);
  if (bytes.length < 16 || bytes.toString("ascii", 0, 4) !== magic ||
      crc32(bytes.subarray(0, -4)) !== bytes.readUInt32LE(bytes.length - 4)) {
    throw Error("invalid " + magic);
  }
  return bytes;
}

export function nativeModel(rows, pos, labels, lexical, connection, classCount) {
  const lex = sealed(lexical, "LXP1");
  const n = lex.readUInt32LE(4);
  const pool = 20 + 17 * n;
  const width = lex.readUInt16LE(12);
  if (pool + lex.readUInt32LE(8) !== lex.length - 4 || width !== pos.length) {
    throw Error("LXP1 dimensions do not match the POS namespace");
  }
  const coarse = pos.map((fields, i) => i === 0 ? 0 : 1 + labels.indexOf(fields[0]));
  const finer = pos.map(fields => fields.slice(0, 6).join(","));
  const popularity = new Map();
  const lexemes = new Map();
  const decode = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
  function string(at) {
    let off = pool + lex.readUIntLE(at, 3);
    let length = lex[at + 3];
    if (length === 255) {
      length = lex.readUInt16LE(off);
      off += 2;
    }
    if (off + length > lex.length - 4) throw Error("bad lexical string");
    return decode.decode(lex.subarray(off, off + length));
  }
  for (let i = 0; i < n; i++) {
    const at = 20 + 17 * i;
    const ids = lex.readUInt32LE(at + 10);
    const l = ids & 4095, r = (ids >> 12) & 4095;
    const key = compoundKey(string(at), string(at + 4), coarse[l], coarse[r], ids >>> 24);
    const cost = lex.readInt16LE(at + 8);
    if (!lexemes.has(key) || lexemes.get(key).cost > cost) lexemes.set(key, { l, r, cost });
    for (const id of [l, r]) {
      if (id && finer[id]) popularity.set(finer[id], (popularity.get(finer[id]) ?? 0) + 1);
    }
  }
  const groups = new Map([...popularity].sort((a, b) => b[1] - a[1] || (a[0] < b[0] ? -1 : 1))
    .slice(0, classCount - labels.length - 1)
    .map(([key], i) => [key, i + labels.length + 1]));
  const fine = coarse.map((c, i) => groups.get(finer[i]) ?? c);
  for (const row of rows) {
    const original = lexemes.get(compoundKey(row.key, row.surface, row.left, row.right, row.flags));
    if (!original) throw Error("EDX1 analysis is not in the native POS source");
    const left = pos[original.l], right = pos[original.r];
    row.conjugation = left[4];
    row.form = left[5];
    row.conjugationRight = right[4];
    row.formRight = right[5];
    if (classCount > labels.length + 1) {
      row.left = fine[original.l];
      row.right = fine[original.r];
    }
  }
  if (!connection || classCount === labels.length + 1) return null;
  const con = sealed(connection, "CON1");
  if (con.readUInt16LE(4) !== width || con.length !== 12 + width ** 2 * 2) {
    throw Error("CON1 dimensions do not match POS namespace");
  }
  const counts = new Uint32Array(classCount ** 2);
  const sums = new Float64Array(counts.length);
  const blocked = new Uint8Array(counts.length);
  for (let r = 0; r < width; r++) {
    for (let l = 0; l < width; l++) {
      const at = fine[r] * classCount + fine[l];
      const cost = con.readInt16LE(8 + 2 * (r * width + l));
      if (cost === 32767) {
        blocked[at] = 1;
      } else {
        sums[at] += cost;
        counts[at]++;
      }
    }
  }
  const matrix = Buffer.alloc(counts.length);
  let mixedBlocked = 0;
  for (let i = 0; i < counts.length; i++) {
    if (blocked[i] && counts[i]) mixedBlocked++;
    const val = counts[i] && !blocked[i]
      ? Math.max(-127, Math.min(127, Math.round(sums[i] / counts[i] / 128)))
      : -128;
    matrix.writeInt8(val, i);
  }
  return { matrix, fine, coarse, mixedBlocked };
}

// Keep native endpoint cells and impossible edges. Count storage for one
// coarse-cell index per class plus u16-index/i8-value exceptions.
export function adjustConnections(matrix, source, classes, native, stride = 1, multiplier = 1, exceptions = false) {
  const coarseCount = Math.sqrt(source.length);
  const remap = Array.from({ length: classes }, (_, i) => i < coarseCount ? i : 0);
  if (native) native.fine.forEach((id, i) => { remap[id] = native.coarse[i]; });
  const output = Buffer.from(matrix);
  let exceptional = 0;
  for (let r = 0; r < classes; r++) {
    for (let l = 0; l < classes; l++) {
      const at = r * classes + l;
      const raw = matrix.readInt8(at);
      const base = source.readInt8(remap[r] * coarseCount + remap[l]);
      const keep = r === 0 || l === 0 || raw === -128 || base === -128 || Math.abs(raw - base) >= 16;
      if (keep && raw !== base) exceptional++;
      const chosen = exceptions && !keep ? base : raw;
      if (chosen !== -128) {
        output.writeInt8(Math.max(-127, Math.min(127, Math.round(chosen * multiplier / stride) * stride)), at);
      }
    }
  }
  return { matrix: output, exceptional, sparseEstimate: source.length + classes + 3 * exceptional };
}
