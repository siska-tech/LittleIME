import fs from "node:fs";
import path from "node:path";
import { crc32 } from "node:zlib";

const [lexFile, matrixFile, posFile, destination, extraCap] = process.argv.slice(2);
if (!destination) throw Error("usage: <LXP1> <CON1> <id.def> <local output directory> [extra cap KiB]");
const lex = fs.readFileSync(lexFile);
const matrix = fs.readFileSync(matrixFile);
const utf8 = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
function check(bytes, tag) {
  if (bytes.toString("ascii", 0, 4) !== tag ||
      crc32(bytes.subarray(0, -4)) !== bytes.readUInt32LE(bytes.length - 4)) {
    throw Error("invalid " + tag);
  }
}
check(lex, "LXP1");
check(matrix, "CON1");
// The LXP may be paired with a verified sparse re-encoding of this CON1.
// All class costs below are computed directly from the pinned CON1.
const n = lex.readUInt32LE(4);
const start = 20 + 17 * n;
const width = matrix.readUInt16LE(4);
if (lex.readUInt16LE(12) !== width || start + lex.readUInt32LE(8) !== lex.length - 4 ||
    matrix.length !== 12 + width ** 2 * 2) throw Error("inconsistent source dimensions");

const native = [];
for (const line of fs.readFileSync(posFile, "utf8").split(/\r?\n/u)) {
  if (!line) continue;
  const found = /^(\d+)\s+([^,\s]+)/u.exec(line);
  if (!found) throw Error("invalid id.def row");
  native[Number(found[1])] = found[2];
}
if (native.length !== width || Array.from({ length: width }, (_, i) => native[i]).some(x => !x)) {
  throw Error("POS namespace mismatch");
}
const labels = [...new Set(native.slice(1))].sort();
if (labels.length > 63) throw Error("too many class labels");
const ids = new Map(labels.map((name, i) => [name, i + 1]));
const classes = native.map((name, i) => i === 0 ? 0 : ids.get(name));
const count = labels.length + 1;

const clamp = value => Math.min(127, Math.max(-127, value));
const finite = new Float64Array(count * count);
const seen = new Uint32Array(count * count);
const impossible = new Uint32Array(count * count);
for (let r = 0; r < width; r++) {
  for (let c = 0; c < width; c++) {
    const k = classes[r] * count + classes[c];
    const cost = matrix.readInt16LE(8 + 2 * (r * width + c));
    if (cost === 32767) {
      impossible[k]++;
    } else {
      finite[k] += cost;
      seen[k]++;
    }
  }
}
const classGrid = Buffer.alloc(count * count);
for (let k = 0; k < finite.length; k++) {
  if (seen[k] && impossible[k]) throw Error("class would mix impossible and finite transitions");
  classGrid.writeInt8(seen[k] ? clamp(Math.round(finite[k] / seen[k] / 128)) : -128, k);
}

function rankControl() {
  const grid = Array.from({ length: count }, (_, r) =>
    Array.from({ length: count }, (_, c) => classGrid.readInt8(r * count + c)));
  const mean = row => {
    const values = row.filter(v => v !== -128);
    return values.length ? values.reduce((s, v) => s + v, 0) / values.length : 0;
  };
  const rows = grid.map(mean);
  const cols = grid[0].map((_, j) => mean(grid.map(row => row[j])));
  const all = mean(grid.flat());
  const factors = Buffer.from([...rows.map(v => clamp(Math.round(v))),
    ...cols.map(v => clamp(Math.round(v - all)))].map(v => v & 255));
  const exceptions = [];
  for (let r = 0; r < count; r++) for (let c = 0; c < count; c++) {
    const actual = grid[r][c];
    const expected = clamp(factors.readInt8(r) + factors.readInt8(count + c));
    // Keep endpoints and impossible transitions exactly as encoded by the
    // dense class model. Retain large residuals, independent of evaluation.
    if (r === 0 || c === 0 || actual === -128 || Math.abs(actual - expected) >= 8) {
      const key = r * count + c;
      exceptions.push(key & 255, key >> 8, actual & 255);
    }
  }
  return Buffer.concat([factors, Buffer.from(exceptions)]);
}

function readString(at) {
  let offset = start + lex.readUIntLE(at, 3);
  let len = lex[at + 3];
  if (len === 255) {
    len = lex.readUInt16LE(offset);
    offset += 2;
  }
  if (offset + len > lex.length - 4) throw Error("invalid LXP string span");
  return utf8.decode(lex.subarray(offset, offset + len));
}
const rowsByIdentity = new Map();
let skipped = 0;
for (let i = 0; i < n; i++) {
  const at = 20 + 17 * i;
  const a = readString(at);
  const b = readString(at + 4);
  const pos = lex.readUInt32LE(at + 10);
  const l = classes[pos & 4095];
  const r = classes[(pos >> 12) & 4095];
  const flags = pos >>> 24;
  if (!l || !r || flags > 15 || !a || !b || Buffer.byteLength(a) > 255 || Buffer.byteLength(b) > 255) {
    skipped++;
    continue;
  }
  const cost = lex.readInt16LE(at + 8);
  const functional = /^(助詞|助動詞|接続詞|接頭詞)$/u.test(labels[l - 1]);
  const identity = JSON.stringify([a, b, l, r, flags]);
  const prev = rowsByIdentity.get(identity);
  if (!prev || prev.cost > cost) rowsByIdentity.set(identity, { a, b, l, r, flags, cost, functional, i });
}
const rows = [...rowsByIdentity.values()];
if (!rows.length) throw Error("no representable source analyses");
let minimum = rows[0].cost;
let maximum = rows[0].cost;
for (const { cost } of rows) {
  minimum = Math.min(minimum, cost);
  maximum = Math.max(maximum, cost);
}
const scale = Math.max(1, Math.ceil((maximum - minimum) / 255));
if (minimum + 255 * scale >= 32767) throw Error("lexical cost range cannot be quantized");

const unique = keys => [...new Set(keys)].map(text => Buffer.from(text)).sort(Buffer.compare);
function construct(selected, costs, mode, emit) {
  const readings = unique(selected.map(t => t.a));
  const surfaces = unique(selected.map(t => t.b));
  const strings = [...new Set([...readings, ...surfaces].map(x => x.toString()))]
    .map(text => ({ text, bytes: Buffer.from(text) }));
  for (const item of strings) item.reverse = Buffer.from(item.bytes).reverse();
  strings.sort((a, b) => Buffer.compare(b.reverse, a.reverse));
  const pool = [];
  let size = 0;
  let prior;
  const spans = new Map();
  for (const item of strings) {
    const len = item.bytes.length;
    const share = prior?.reverse.subarray(0, len).equals(item.reverse);
    const offset = share ? prior.offset + prior.bytes.length - len : size;
    if (!share) { pool.push(item.bytes); size += len; }
    spans.set(item.text, (offset + len * 0x1000000) >>> 0);
    item.offset = offset;
    prior = item;
  }
  const bytes = 24 + 4 * (readings.length + surfaces.length) + selected.length * 7 + size + costs.length + 4;
  if (!emit) return bytes;
  if (Math.max(readings.length, surfaces.length, selected.length) > 65535 || size > 0xff_ffff) {
    throw Error("EDX field overflow");
  }
  const output = Buffer.alloc(bytes);
  output.write("EDX1");
  output.writeUInt16LE(selected.length, 4);
  output.writeUInt16LE(readings.length, 6);
  output.writeUInt16LE(surfaces.length, 8);
  output[10] = count;
  output[11] = mode;
  output.writeInt16LE(minimum, 12);
  output.writeUInt16LE(scale, 14);
  output.writeUInt32LE(size, 16);
  let at = 24;
  for (const item of [...readings, ...surfaces]) {
    output.writeUInt32LE(spans.get(item.toString()), at);
    at += 4;
  }
  const index = keys => new Map(keys.map((key, i) => [key.toString(), i]));
  const read = index(readings);
  const surface = index(surfaces);
  selected.sort((a, b) => read.get(a.a) - read.get(b.a) || a.i - b.i);
  for (const row of selected) {
    output.writeUInt16LE(read.get(row.a), at);
    output.writeUInt16LE(surface.get(row.b), at + 2);
    output[at + 4] = Math.round((row.cost - minimum) / scale);
    output.writeUInt16LE(row.l | row.r << 6 | row.flags << 12, at + 5);
    at += 7;
  }
  for (const block of pool) { block.copy(output, at); at += block.length; }
  costs.copy(output, at);
  output.writeUInt32LE(crc32(output.subarray(0, -4)), output.length - 4);
  return { output, readings: readings.length, surfaces: surfaces.length, pooledStringBytes: size };
}

fs.mkdirSync(destination, { recursive: true });
const report = [];
const caps = [131072, 262144, 524288, 1048576];
if (extraCap !== undefined) {
  const kib = Number(extraCap);
  if (!Number.isInteger(kib) || kib < 1025 || kib > 8192) throw Error("extra cap must be 1025..8192 KiB");
  caps.push(kib * 1024);
}
const lowRank = rankControl();
for (const [policy, credit] of [["cost", 0], ["grammar", 2048]]) {
  rows.sort((a, b) => (a.cost - credit * Number(a.functional)) -
    (b.cost - credit * Number(b.functional)) || a.i - b.i);
  for (const cap of caps) {
    let lo = 0;
    let hi = Math.min(rows.length, 65535) + 1;
    while (hi - lo > 1) {
      const middle = (lo + hi) >> 1;
      const matrixBudget = cap === 262144 && lowRank.length > classGrid.length ? lowRank : classGrid;
      if (construct(rows.slice(0, middle), matrixBudget, 0, false) <= cap) lo = middle;
      else hi = middle;
    }
    if (!lo) throw Error("empty dictionary");
    if (cap === 262144) {
      // Same-row quality control keeps native lexical scores, contexts and IDs.
      const selection = rows.slice(0, lo).sort((a, b) => a.i - b.i);
      const header = Buffer.from(lex.subarray(0, 20));
      header.writeUInt32LE(lo, 4);
      const exact = Buffer.concat([header, ...selection.map(row =>
        lex.subarray(20 + 17 * row.i, 20 + 17 * (row.i + 1))),
      lex.subarray(start, -4), Buffer.alloc(4)]);
      exact.writeUInt32LE(crc32(exact.subarray(0, -4)), exact.length - 4);
      fs.writeFileSync(path.join(destination, policy + "-256-exact-reference.lxp"), exact);
    }
    for (const [mode, costs, suffix] of [[0, classGrid, "class"], [1, lowRank, "rank"]]) {
      // Keep the same lexical selection for a direct comparison at 256 KiB.
      if (mode && cap !== 262144) continue;
      const { output, ...stats } = construct(rows.slice(0, lo), costs, mode, true);
      const file = policy + "-" + (cap / 1024) + "-" + suffix + ".edx";
      fs.writeFileSync(path.join(destination, file), output);
      report.push({ file, cap, bytes: output.length, fits: output.length <= cap, analyses: lo,
        ...stats, generatedForms: 0, transitionBytes: costs.length, classCount: count,
        lexicalQuantization: scale, connectionQuantization: 128, sourceRows: n, skipped });
    }
  }
}
fs.writeFileSync(path.join(destination, "profiles.json"), JSON.stringify(report, null, 2) + "\n");
