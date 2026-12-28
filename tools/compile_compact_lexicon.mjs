import fs from "node:fs";
import path from "node:path";
import { crc32 } from "node:zlib";
import { adjustConnections, nativeModel, orderRows, trainingCounts } from "./clx1_selection.mjs";
import { verifiedInflections } from "./clx1_inflections.mjs";

const [source, posFile, output, settings] = process.argv.slice(2);
if (!output) throw Error("usage: <EDX1 dense class image> <id.def> <output dir> [experiment JSON]");
const config = settings ? JSON.parse(fs.readFileSync(settings, "utf8")) : {};
const policy = config.policy ?? "cost";
const edx = fs.readFileSync(source);
const sealed = edx.readUInt32LE(edx.length - 4);
if (edx.toString("ascii", 0, 4) !== "EDX1" || edx[11] ||
    crc32(edx.subarray(0, -4)) !== sealed) throw Error("expected validated EDX1 dense class image");
const n = edx.readUInt16LE(4);
const keys = edx.readUInt16LE(6);
const surfaces = edx.readUInt16LE(8);
const baseClasses = edx[10];
const classes = config.classes ?? baseClasses;
if (![baseClasses, 32, 64, 128].includes(classes)) throw Error("unsupported connection size");
const first = 24 + 4 * (keys + surfaces);
const pool = first + n * 7;
const poolBytes = edx.readUInt32LE(16);
const baseMatrix = edx.subarray(pool + poolBytes, -4);
if (baseMatrix.length !== baseClasses ** 2) throw Error("bad source matrix");
const decode = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
function string(id) {
  const d = edx.readUInt32LE(24 + 4 * id);
  const at = d & 0xffffff;
  const len = d >>> 24;
  if (!len || at + len > poolBytes) throw Error("bad source string");
  return decode.decode(edx.subarray(pool + at, pool + at + len));
}
const pos = [];
for (const line of fs.readFileSync(posFile, "utf8").trimEnd().split(/\r?\n/u)) {
  const row = /^(\d+)\s+(\S+)$/u.exec(line);
  if (!row) throw Error("invalid id.def row");
  pos[Number(row[1])] = row[2].split(",");
}
const labels = [...new Set(pos.slice(1).map(fields => fields[0]))].sort();
if (labels.length + 1 !== baseClasses) throw Error("class namespace mismatch");
const verb = labels.indexOf("動詞") + 1;
if (!verb) throw Error("verb class missing");
const rows = Array.from({ length: n }, (_, i) => {
  const at = first + 7 * i;
  const pair = edx.readUInt16LE(at + 5);
  return { i, key: string(edx.readUInt16LE(at)), surface: string(keys + edx.readUInt16LE(at + 2)),
    cost: edx[at + 4], left: pair & 63, right: pair >> 6 & 63, flags: pair >> 12,
    pos: labels[(pair & 63) - 1], inflecting: /^(動詞|形容詞|助動詞)$/u.test(labels[(pair & 63) - 1]) };
});
const native = config.lexical ? nativeModel(rows, pos, labels, config.lexical, config.connections, classes) : null;
if (classes !== baseClasses && !native) throw Error("native LXP1 and CON1 required");
if (config.inflections && !config.lexical) throw Error("native LXP1 required for attested forms");
const attested = config.inflections ? verifiedInflections(rows) : new Map();
for (const row of attested.keys()) row.attestedForm = true;
const counts = trainingCounts(config.training, config.trainingType);
if ((["frequency", "pos-share", "compound", "balanced"].includes(policy) ||
    config.lexicalFrequency || config.functionSpelling) && !counts.size) {
  throw Error("frequency profile needs an independent training corpus");
}
const quantum = config.quantization ?? 1;
const connectionWeight = config.connectionWeight ?? 1;
if (![1, 2, 4].includes(quantum) || ![0.5, 1, 1.5].includes(connectionWeight)) {
  throw Error("unsupported connection quantization or balance");
}
const { matrix, exceptional, sparseEstimate } = adjustConnections(
  native?.matrix ?? baseMatrix, baseMatrix, classes, native, quantum, connectionWeight, config.exceptions,
);
if (config.lexicalFrequency) {
  for (const row of rows) {
    const frequency = counts.get(row.surface)?.[0] ?? 0;
    row.cost = Math.max(0, row.cost - Math.min(24, Math.floor(3 * Math.log2(1 + frequency))));
  }
}
if (config.functionSpelling) {
  const functional = /^(助詞|助動詞)$/u;
  const observed = new Map();
  for (const row of rows) {
    if (!functional.test(row.pos) || !/^[ぁ-ゖー]+$/u.test(row.surface)) continue;
    const frequency = counts.get(row.surface)?.[0] ?? 0;
    const context = `${row.key}:${row.left}:${row.right}`;
    if (frequency > (observed.get(context) ?? 0)) observed.set(context, frequency);
  }
  for (const row of rows) {
    if (!functional.test(row.pos) || !/^[ァ-ヶー]+$/u.test(row.surface)) continue;
    const prefix = observed.get(`${row.key}:${row.left}:${row.right}`) ?? 0;
    const frequency = counts.get(row.surface)?.[0] ?? 0;
    // Penalize only an unobserved katakana spelling that competes with a
    // repeatedly observed hiragana form in the same training context.
    if (frequency === 0 && prefix >= 16) {
      row.cost = Math.min(255, row.cost + Math.ceil(Math.log2(prefix)));
    }
  }
}
const imported = [];
const preferred = new Set();
if (config.lexicalSeed) {
  const noun = labels.indexOf("名詞") + 1;
  if (!noun || classes !== baseClasses) throw Error("the legacy seed requires coarse contexts");
  const existing = new Map();
  const bySurface = new Map();
  for (const row of rows) {
    const id = `${row.key}\t${row.surface}`;
    const old = existing.get(id);
    if (!old || row.cost < old.cost) existing.set(id, row);
    if (config.seedContext) {
      const forms = bySurface.get(row.surface) ?? [];
      forms.push(row);
      bySurface.set(row.surface, forms);
    }
  }
  for (const id of fs.readFileSync(config.lexicalSeed, "utf8").trimEnd().split(/\r?\n/u)) {
    const [key, surface] = id.split("\t");
    if (!/^[ぁ-ゖー]{2,16}$/u.test(key) || !surface || !/\p{Script=Han}/u.test(surface) ||
        /[\p{Cc}]/u.test(surface)) throw Error("invalid legacy seed");
    const old = existing.get(id);
    const frequency = counts.get(surface)?.[0] ?? 0;
    if (old) {
      old.cost = config.seedContext ? Math.max(0, old.cost - Math.min(64, 20 + Math.floor(8 * Math.log2(1 + frequency))))
        : Math.min(120, old.cost);
      preferred.add(old);
    } else {
      const okuri = /[ぁ-ゖ]+$/u.exec(surface)?.[0];
      const forms = config.seedContext && okuri && key.endsWith(okuri) ? (bySurface.get(surface) ?? []) : [];
      const known = forms[0];
      const context = known?.inflecting && forms.every(r => r.left === known.left && r.right === known.right)
        ? known : null;
      const cost = config.seedContext ? Math.max(132, 186 - Math.floor(10 * Math.log2(1 + frequency))) : 170;
      const row = { i: n + rows.length, key, surface, left: context?.left ?? noun, right: context?.right ?? noun,
        cost, flags: 0, pos: context?.pos ?? "名詞" };
      rows.push(row);
      existing.set(id, row);
      preferred.add(row);
    }
  }
}
if (config.kanji) {
  const noun = labels.indexOf("名詞") + 1;
  if (!noun || classes !== baseClasses) throw Error("single-kanji rows require the coarse noun context");
  const seen = new Set();
  for (const line of fs.readFileSync(config.kanji, "utf8").trimEnd().split(/\r?\n/u)) {
    const [key, surface, cost] = line.split("\t");
    const value = Number(cost);
    if (!/^[ぁ-ゖー]+$/u.test(key) || !/^\p{Script=Han}$/u.test(surface) ||
        !Number.isInteger(value) || value < 0 || value > 255) throw Error("invalid single-kanji source");
    const keySurface = `${key}\t${surface}`;
    if (seen.has(keySurface)) throw Error("duplicate single-kanji source");
    seen.add(keySurface);
    imported.push({ i: n + imported.length, key, surface, left: noun, right: noun,
      cost: value, flags: 0, pos: "名詞" });
  }
}
if (config.onlyKanji && !imported.length) throw Error("single-kanji source required");
const inputRows = config.onlyKanji ? imported : [...rows, ...imported];
const commonCounts = new Map();
for (const text of new Set(inputRows.map(r => r.surface))) {
  for (const c of text) if (/[\u4e00-\u9fff]/u.test(c)) {
    commonCounts.set(c, (commonCounts.get(c) ?? 0) + 1);
  }
}
const common = [...commonCounts.keys()].sort((a, b) =>
  commonCounts.get(b) - commonCounts.get(a) || a.codePointAt(0) - b.codePointAt(0))
  .slice(0, 128).sort();
const codes = new Map(common.map((c, i) => [c, 0x60 + i]));
const alphabet = Buffer.alloc(2 * common.length);
common.forEach((c, i) => alphabet.writeUInt16LE(c.codePointAt(0), 2 * i));

// Wire suffixes. A rule is instantiated only for an attested reading/surface
// pair from this asset and one attested base with the same stems and class.
const endings = ["く", "き", "いて", "いた", "か", "け", "こう", "ぐ", "ぎ", "いで",
  "いだ", "が", "げ", "ごう", "る", "れ", "た", "て"];
const families = [[0, 1, 2, 3, 4, 5, 6], [7, 8, 9, 10, 11, 12, 13], [14, 15, 16, 17]];
function encode(text) {
  const record = [];
  for (const c of text) {
    const cp = c.codePointAt(0);
    if (cp >= 0x3041 && cp <= 0x3096) record.push(cp - 0x3040);
    else if (c === "ー") record.push(0x57);
    else if (codes.has(c)) record.push(codes.get(c));
    else record.push(0xff, ...Buffer.from(c));
  }
  return Buffer.from(record);
}
for (const r of inputRows) {
  r.keyBytes = encode(r.key);
  r.surfaceBytes = encode(r.surface);
}
const merged = new Set(imported.map(r => `${r.key}\t${r.surface}`));
const ordinary = config.onlyKanji ? [] : orderRows(rows.filter(r => r.keyBytes.length <= 192 &&
  r.surfaceBytes.length <= 192 && !merged.has(`${r.key}\t${r.surface}`))
  .sort((a, b) => a.cost - b.cost || a.i - b.i), policy, counts);
const eligible = [...imported, ...ordinary.filter(r => preferred.has(r)), ...ordinary.filter(r => !preferred.has(r))];

function rules(picked) {
  const bases = new Set(picked.filter(r => r.left === verb && r.right === verb)
    .map(r => JSON.stringify([r.key, r.surface])));
  const generated = new Map();
  for (const r of picked) {
    if (r.left !== verb || r.right !== verb || !/[\u4e00-\u9fff]/u.test(r.surface)) continue;
    for (const family of families) {
      const form = family.slice(1).find(i => r.key.endsWith(endings[i]) && r.surface.endsWith(endings[i]));
      if (form === undefined) continue;
      const len = endings[form].length;
      const key = r.key.slice(0, -len);
      const surface = r.surface.slice(0, -len);
      const base = endings[family[0]];
      if (!bases.has(JSON.stringify([key + base, surface + base]))) continue;
      const encoded = Buffer.concat([encode(surface), Buffer.of(0xe0 + form)]);
      if (encoded.length <= r.surfaceBytes.length) {
        if (surface + endings[form] !== r.surface || key + endings[form] !== r.key) throw Error("rule mismatch");
        generated.set(r.surface, encoded);
      }
    }
  }
  return generated;
}
function table(strings) {
  const parts = [];
  const offsets = [];
  let bytes = 0;
  for (const [i, s] of strings.entries()) {
    let prefix = 0;
    if (i % 16 === 0) offsets.push(bytes);
    else {
      const previous = strings[i - 1];
      while (prefix < previous.length && prefix < s.length && s[prefix] === previous[prefix]) prefix++;
    }
    parts.push(Buffer.of(prefix, s.length - prefix), s.subarray(prefix));
    bytes += 2 + s.length - prefix;
  }
  offsets.push(bytes);
  const directory = Buffer.alloc(3 * offsets.length);
  offsets.forEach((n, i) => directory.writeUIntLE(n, 3 * i, 3));
  return Buffer.concat([directory, ...parts]);
}
const bits = max => Math.max(1, 32 - Math.clz32(max));
function make(picked, emit) {
  const generated = rules(picked);
  const verified = new Set();
  const encodedRules = new Set();
  let sharedRows = 0;
  let estimatedSharedBytes = 0;
  if (attested.size) {
    const selected = new Set(picked);
    for (const row of picked) {
      const rule = attested.get(row);
      if (!rule || !selected.has(rule.base)) continue;
      verified.add(row.surface);
      const encoded = Buffer.concat([encode(rule.surface), Buffer.of(0xfe, rule.index)]);
      if (encoded.length <= (generated.get(row.surface) ?? row.surfaceBytes).length) {
        generated.set(row.surface, encoded);
        encodedRules.add(row.surface);
      }
      // Upper bound before indexing/exception costs: identical ordinal-free
      // metadata can share a stem analysis if lookup also preserves the form.
      if (row.cost === rule.base.cost && row.left === rule.base.left && row.right === rule.base.right &&
          row.flags === rule.base.flags) {
        sharedRows++;
        estimatedSharedBytes += Math.max(0, row.keyBytes.length - rule.base.keyBytes.length + 1);
      }
    }
  }
  const reads = new Map();
  const outputs = new Map();
  for (const r of picked) {
    if (!reads.has(r.key)) reads.set(r.key, []);
    reads.get(r.key).push(r);
    outputs.set(r.surface, generated.get(r.surface) ?? r.surfaceBytes);
  }
  const groups = [...reads.values()].sort((a, b) => Buffer.compare(a[0].keyBytes, b[0].keyBytes));
  const surfaces = [...outputs.keys()].sort((a, b) => Buffer.compare(outputs.get(a), outputs.get(b)));
  const index = new Map(surfaces.map((text, i) => [text, i]));
  const keyTable = table(groups.map(group => group[0].keyBytes));
  const surfaceTable = table(surfaces.map(text => outputs.get(text)));
  const widths = [bits(surfaces.length - 1), bits(classes - 1),
    bits(picked.reduce((max, r) => Math.max(max, r.cost), 0)),
    bits(picked.reduce((max, r) => Math.max(max, r.flags), 0))];
  const stride = widths[0] + 2 * widths[1] + widths[2] + widths[3];
  const bytes = 32 + alphabet.length + 2 * groups.length + keyTable.length + surfaceTable.length
    + Math.ceil(stride * picked.length / 8) + matrix.length + 4;
  if (!emit) return bytes;
  const header = Buffer.alloc(32);
  header.write("CLX1");
  header.writeUInt16LE(picked.length, 4);
  header.writeUInt16LE(groups.length, 6);
  header.writeUInt16LE(surfaces.length, 8);
  header[10] = classes;
  header[11] = common.length;
  edx.copy(header, 12, 12, 16);
  header.set(widths, 16);
  header.writeUInt32LE(keyTable.length, 20);
  header.writeUInt32LE(surfaceTable.length, 24);
  const ends = Buffer.alloc(2 * groups.length);
  const stream = Buffer.alloc(Math.ceil(stride * picked.length / 8));
  let bit = 0;
  const put = (value, width) => {
    for (let j = 0; j < width; j++, bit++) stream[bit >> 3] |= (value >> j & 1) << (bit & 7);
  };
  let count = 0;
  groups.forEach((group, i) => {
    group.sort((a, b) => a.i - b.i);
    for (const r of group) {
      put(index.get(r.surface), widths[0]);
      put(r.left, widths[1]);
      put(r.right, widths[1]);
      put(r.cost, widths[2]);
      put(r.flags, widths[3]);
      count++;
    }
    ends.writeUInt16LE(count, i * 2);
  });
  const image = Buffer.concat([header, alphabet, keyTable, surfaceTable, ends, stream, matrix, Buffer.alloc(4)]);
  image.writeUInt32LE(crc32(image.subarray(0, -4)), image.length - 4);
  if (image.length !== bytes) throw Error("size mismatch");
  // LOUDS byte trie follows the same encoded keys and group identifiers.
  let nodes = 1;
  let last = Buffer.alloc(0);
  for (const group of groups) {
    const s = group[0].keyBytes;
    let prefix = 0;
    while (prefix < Math.min(s.length, last.length) && last[prefix] === s[prefix]) prefix++;
    nodes += s.length - prefix;
    last = s;
  }
  const louds = Math.ceil((2 * nodes + 1) / 8) + nodes - 1 + Math.ceil(nodes / 8)
    + 16 * Math.ceil(nodes / 256) + 2 * groups.length;
  const rawText = groups.reduce((sum, g) => sum + Buffer.byteLength(g[0].key), 0)
    + surfaces.reduce((sum, s) => sum + Buffer.byteLength(s), 0);
  const codedText = groups.reduce((sum, g) => sum + g[0].keyBytes.length, 0)
    + surfaces.reduce((sum, s) => sum + outputs.get(s).length, 0);
  return { image, stats: { bytes, analyses: count, readings: groups.length, surfaces: surfaces.length,
    verifiedGeneratedSurfaces: new Set([...generated.keys(), ...verified]).size,
    extendedVerified: verified.size, extendedEncoded: encodedRules.size,
    sharedRows, estimatedReadingSuffixBytes: estimatedSharedBytes,
    readingIndex: keyTable.length, surfaceTable: surfaceTable.length,
    groups: ends.length, bitsPerAnalysis: stride, connection: matrix.length, loudsIndexEstimate: louds,
    rawText, codedText } };
}
fs.mkdirSync(output, { recursive: true });
const profiles = [];
const caps = config.caps ?? [256, 512, 1024];
if (!caps.length || caps.some(kib => ![256, 512, 1024].includes(kib))) throw Error("unsupported CLX1 budget");
const budgets = config.budgetBytes === undefined ? caps.map(kib => [`cost-${kib}.clx`, kib * 1024])
  : [["asset.clx", config.budgetBytes]];
for (const [filename, budgetBytes] of budgets) {
  if (!Number.isSafeInteger(budgetBytes) || budgetBytes < 1024 || budgetBytes > 1048576) throw Error("invalid budget");
  let lo = 0, hi = Math.min(eligible.length, 65535) + 1;
  while (hi - lo > 1) {
    const mid = (lo + hi) >> 1;
    if (make(eligible.slice(0, mid), false) <= budgetBytes) lo = mid;
    else hi = mid;
  }
  if (!lo || (!config.onlyKanji && lo < imported.length)) throw Error("forced rows exceed capacity");
  const picked = eligible.slice(0, lo);
  const { image, stats } = make(picked, true);
  if (image.length > budgetBytes) throw Error("capacity exceeded");
  fs.writeFileSync(path.join(output, filename), image);
  if (config.onlyKanji) {
    fs.writeFileSync(path.join(output, "panel.tsv"),
      picked.map(r => [r.key, r.surface, r.cost].join("\t")).join("\n") + "\n");
  }
  profiles.push({ kib: budgetBytes / 1024, ...stats, availableRows: eligible.length, sourceRows: n,
    lexicalSeedRows: picked.filter(row => preferred.has(row)).length,
    forcedKanjiRows: Math.min(imported.length, picked.length), policy, classes,
    training: config.training ? (config.trainingType ?? "gsd") : null,
    quantization: quantum * 128, connectionWeight, exceptional, sparseEstimate,
    mixedBlocked: native?.mixedBlocked ?? 0 });
}
fs.writeFileSync(path.join(output, "profiles.json"), JSON.stringify(profiles, null, 2) + "\n");
