// Builds the 256 KiB dictionary for microcontrollers (CLP1): a main part with
// words and a panel of single kanji. The words and their order also use word
// counts from the UD Japanese GSD training text, so the result is CC BY-SA 4.0.
import fs from "node:fs";
import path from "node:path";
import { execFileSync } from "node:child_process";

const TOTAL = 256 * 1024;
const PANEL = 48 * 1024;
const node = args => execFileSync(process.execPath, args, { stdio: ["ignore", "ignore", "inherit"] });
const tool = name => path.join(import.meta.dirname, name);

function kanjiRows(words, glyphs) {
  const best = new Map();
  for (const { reading, surface, word } of words) {
    if (!glyphs.has(surface) || !/^\p{Script=Han}$/u.test(surface) || !/^[ぁ-ゖー]{1,16}$/u.test(reading)) continue;
    const id = reading + "\t" + surface, old = best.get(id);
    if (!old || word < old.word) best.set(id, { reading, surface, word });
  }
  const sorted = [...best.values()].sort((a, b) => a.word - b.word ||
    Buffer.compare(Buffer.from(a.reading + a.surface), Buffer.from(b.reading + b.surface)));
  const first = [], other = [], seen = new Set(); // every kanji once, then its other readings
  for (const row of sorted) {
    (seen.has(row.surface) ? other : first).push(row);
    seen.add(row.surface);
  }
  return [...first, ...other].map(r => [r.reading, r.surface,
    Math.max(60, Math.min(255, 60 + Math.round((r.word - sorted[0].word) / 72)))].join("\t")).join("\n") + "\n";
}

function addedWords(files) {
  const seed = new Map();
  for (const file of files) {
    for (const line of fs.readFileSync(file, "utf8").split(/\r?\n/u)) {
      const row = /^([ぁ-ゖー]{2,16})\s+\/([^/;]+)(?:[;/])/u.exec(line);
      if (row && /\p{Script=Han}/u.test(row[2]) && !seed.has(row[1])) seed.set(row[1], row[2]);
    }
  }
  return [...seed].map(row => row.join("\t")).join("\n") + "\n";
}

export function microDictionary({ mozc, words60k, idDef, training, own, work }) {
  fs.mkdirSync(work, { recursive: true });
  const file = (name, data) => {
    fs.writeFileSync(path.join(work, name), data);
    return path.join(work, name);
  };
  const lexical = file("words.lxp", words60k.lex), connections = file("connection.bin", mozc.dense);
  const glyphs = new Set([...fs.readFileSync(path.join(own, "micro-kanji.txt"), "utf8")].filter(c => c !== "\n"));
  const kanji = file("kanji.tsv", kanjiRows(mozc.words, glyphs));
  const lexicalSeed = file("added.tsv", addedWords(["extra.skk", "koto.skk"].map(name => path.join(own, name))));
  node([tool("compile_embedded_dictionary.mjs"), lexical, connections, idDef, path.join(work, "source"), "2048"]);
  const compile = (name, settings) => {
    node([tool("compile_compact_lexicon.mjs"), path.join(work, "source", "cost-2048-class.edx"), idDef,
      path.join(work, name), file(name + ".json", JSON.stringify(settings))]);
    return fs.readFileSync(path.join(work, name, "asset.clx"));
  };
  const panel = compile("panel", { onlyKanji: true, kanji, budgetBytes: PANEL });
  const main = compile("main", { training, lexical, connections, policy: "balanced", inflections: true,
    lexicalFrequency: true, functionSpelling: true, lexicalSeed, seedContext: false, budgetBytes: TOTAL - panel.length - 8 });
  const header = Buffer.alloc(8);
  header.write("CLP1");
  header.writeUInt32LE(main.length, 4);
  return Buffer.concat([header, main, panel]);
}
