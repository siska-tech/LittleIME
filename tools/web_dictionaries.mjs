// Turns the Mozc dictionary text into the two files a browser loads:
// LXP1 (words) and CSM1 (connection costs). Same input, same bytes.
import fs from "node:fs";
import path from "node:path";
import { crc32 } from "node:zlib";

const seal = data => {
  const sum = Buffer.alloc(4);
  sum.writeUInt32LE(crc32(data));
  return Buffer.concat([data, sum]);
};
const integer = (text, low, high) => {
  if (!/^-?\d+$/u.test(text) || Number(text) < low || Number(text) > high) throw Error("Bad number: " + text);
  return Number(text);
};
const order = (a, b) => a < b ? -1 : a > b ? 1 : 0;

export function readMozc(dir) {
  const read = name => fs.readFileSync(path.join(dir, name), "utf8").trimEnd().split(/\r?\n/u);
  const lines = read("connection_single_column.txt");
  const size = integer(lines[0], 2, 65534);
  if (lines.length !== size ** 2 + 1 || read("id.def").length !== size) throw Error("The connection table has the wrong size");
  const dense = Buffer.alloc(8 + size ** 2 * 2);
  dense.write("CON1");
  dense.writeUInt16LE(size, 4);
  for (let i = 0; i < size ** 2; i++) {
    const cost = integer(lines[i + 1], -32768, 32766);
    dense.writeInt16LE(i === 0 ? 0 : cost === 30000 ? 32767 : cost, 8 + 2 * i); // 30000 means "never"
  }
  const words = [];
  for (let shard = 0; shard < 10; shard++) {
    for (const [i, line] of read(`dictionary0${shard}.txt`).entries()) {
      const [reading, left, right, cost, surface] = line.split("\t");
      if (!reading || !surface) throw Error("Bad dictionary line");
      words.push({ reading, surface, word: integer(cost, -32768, 32767),
        left: integer(left, 1, size - 1), right: integer(right, 1, size - 1), id: shard * 0x1000000 + i + 1 });
    }
  }
  // The most frequent words come first: Mozc gives them the lowest cost.
  words.sort((a, b) => a.word - b.word || order(a.reading, b.reading) || order(a.surface, b.surface) || a.id - b.id);
  const type = new Map(read("id.def").map(line => {
    const [id, fields] = line.split(/\s+/u);
    return [Number(id), fields.split(",")];
  }));
  for (const word of words) {
    const [kind, detail] = type.get(word.left);
    word.flags = Number(/^(助詞|助動詞|接続詞)$/u.test(kind) || detail === "接尾");
  }
  return { size, dense: seal(dense), crc: crc32(dense), words };
}

function uniqueAxis(axis, opposite, value, size) {
  const index = new Map(), kept = [], mapping = Buffer.alloc(size * 2, 255);
  const signature = Buffer.alloc(opposite.length * 2);
  for (const native of axis) {
    for (const [i, other] of opposite.entries()) signature.writeInt16LE(value(native, other), 2 * i);
    const key = signature.toString("latin1");
    if (!index.has(key)) {
      index.set(key, kept.length);
      kept.push(native);
    }
    mapping.writeUInt16LE(index.get(key), native * 2);
  }
  return { kept, mapping };
}

function mostCommon(row) {
  const count = new Map();
  for (const v of row) count.set(v, (count.get(v) ?? 0) + 1);
  return [...count].reduce((a, b) => b[1] > a[1] ? b : a, [32767, -1])[0];
}

// Only the word classes that occur are kept. Each row stores its most common
// cost once and lists the exceptions. bits 8 rounds the costs to steps of 64.
function connections({ size, dense, crc }, tokens, bits) {
  const used = field => [...new Set([0, ...tokens.map(t => t[field])])].sort((a, b) => a - b);
  const exact = (r, c) => dense.readInt16LE(8 + 2 * (r * size + c));
  const value = bits === 16 ? exact : (r, c) => exact(r, c) === 32767 ? 32767 : Math.round(exact(r, c) / 64) * 64;
  const rows = uniqueAxis(used("right"), used("left"), value, size);
  const cols = uniqueAxis(used("left"), rows.kept, (c, r) => value(r, c), size);
  const header = Buffer.alloc(24);
  header.write("CSM1");
  header.writeUInt16LE(size, 4);
  header.writeUInt16LE(rows.kept.length, 6);
  header.writeUInt16LE(cols.kept.length, 8);
  header.writeUInt32LE(crc, 12);
  if (bits !== 16) header.writeUInt32LE(bits, 16);
  const offsets = Buffer.alloc(4 * (rows.kept.length + 1));
  const data = [];
  let length = 0;
  for (const [index, r] of rows.kept.entries()) {
    const row = cols.kept.map(c => value(r, c));
    const base = mostCommon(row);
    const directory = Buffer.alloc(4 + 2 * Math.ceil(row.length / 64));
    directory.writeInt16LE(base);
    const parts = [];
    let end = 0;
    for (let start = 0; start < row.length; start += 64) {
      let chunks = 0;
      const masks = [], exceptions = [];
      for (let chunk = 0; chunk < 8; chunk++) {
        let mask = 0;
        for (let bit = 0; bit < 8; bit++) {
          const col = start + chunk * 8 + bit;
          if (col < row.length && row[col] !== base) {
            mask |= 1 << bit;
            exceptions.push(row[col]);
          }
        }
        if (mask) {
          chunks |= 1 << chunk;
          masks.push(mask);
        }
      }
      const bytes = Buffer.alloc(1 + masks.length + bits / 8 * exceptions.length);
      bytes[0] = chunks;
      bytes.set(masks, 1);
      for (const [i, v] of exceptions.entries()) {
        const at = 1 + masks.length;
        if (bits === 16) bytes.writeInt16LE(v, at + 2 * i);
        else {
          const code = v === 32767 ? 255 : v / 64;
          if (!Number.isInteger(code) || code < 0 || (v !== 32767 && code >= 255)) throw Error("Cost outside the 8-bit range");
          bytes[at + i] = code;
        }
      }
      parts.push(bytes);
      end += bytes.length;
      directory.writeUInt16LE(end, 4 + 2 * (start / 64));
    }
    data.push(directory, ...parts);
    length += directory.length + end;
    offsets.writeUInt32LE(length, 4 * (index + 1));
  }
  return seal(Buffer.concat([header, rows.mapping, cols.mapping, offsets, ...data]));
}

function lexicon(size, tokens, binding) {
  const records = Buffer.alloc(20 + tokens.length * 17);
  const strings = new Map(), parts = [];
  let length = 0;
  records.write("LXP1");
  records.writeUInt32LE(tokens.length, 4);
  records.writeUInt16LE(size, 12);
  records.writeUInt32LE(binding, 16);
  const span = text => {
    if (!strings.has(text)) {
      const bytes = Buffer.from(text);
      if (length >= 0x1000000) throw Error("Too much text for LXP1");
      strings.set(text, length + Math.min(255, bytes.length) * 0x1000000);
      if (bytes.length >= 255) {
        const long = Buffer.alloc(2);
        long.writeUInt16LE(bytes.length);
        parts.push(long);
        length += 2;
      }
      parts.push(bytes);
      length += bytes.length;
    }
    return strings.get(text);
  };
  for (const [i, t] of tokens.entries()) {
    const p = 20 + 17 * i;
    if (t.left >= 4096 || t.right >= 4096 || (t.id & 0xf0f00000) !== 0) throw Error("Word outside the LXP1 range");
    records.writeUInt32LE(span(t.reading), p);
    records.writeUInt32LE(span(t.surface), p + 4);
    records.writeInt16LE(t.word, p + 8);
    records.writeUIntLE(t.left + 4096 * t.right, p + 10, 3);
    records[p + 13] = t.flags;
    records.writeUIntLE(((t.id >>> 24) << 20) | (t.id & 0xfffff), p + 14, 3);
  }
  records.writeUInt32LE(length, 8);
  return seal(Buffer.concat([records, ...parts]));
}

export function webDictionary(mozc, words, bits = 16) {
  const tokens = words.map(word => [Buffer.from(word.reading), word])
    .sort((a, b) => a[0].compare(b[0]) || a[1].id - b[1].id).map(([, word]) => word);
  const conn = connections(mozc, tokens, bits);
  return { lex: lexicon(mozc.size, tokens, conn.readUInt32LE(conn.length - 4)), conn };
}
