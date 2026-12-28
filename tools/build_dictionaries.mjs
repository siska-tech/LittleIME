// Builds every published dictionary and compares it with the recorded SHA-256.
//   node tools/build_dictionaries.mjs [SOURCES] [OUT]
// defaults: target/dictionary-sources (see fetch_dictionary_sources.mjs) and target/dictionaries
import fs from "node:fs";
import path from "node:path";
import { check, sha256, sources } from "./fetch_dictionary_sources.mjs";
import { readMozc, webDictionary } from "./web_dictionaries.mjs";
import { microDictionary } from "./micro_dictionary.mjs";

const root = path.resolve(import.meta.dirname, "..");
const [from = path.join(root, "target/dictionary-sources"), out = path.join(root, "target/dictionaries")] = process.argv.slice(2);
const own = path.join(root, "dictionaries");
for (const id of ["mozc", "gsd"]) {
  for (const [name, want] of Object.entries(sources[id].files)) check(name, fs.readFileSync(path.join(from, id, name)), want);
}
fs.mkdirSync(out, { recursive: true });
const want = JSON.parse(fs.readFileSync(path.join(own, "published.json"))).files;
const wrong = [];
function write(name, bytes) {
  const same = want[name]?.sha256 === sha256(bytes) && want[name].bytes === bytes.length;
  if (!same) wrong.push(name);
  fs.writeFileSync(path.join(out, name), bytes);
  console.log(same ? "same     " : "DIFFERENT", name, bytes.length, sha256(bytes));
}
const mozc = readMozc(path.join(from, "mozc"));
const web = (name, words, bits) => {
  const { lex, conn } = webDictionary(mozc, words, bits);
  write(name + ".lxp", lex);
  write(name + ".csm", conn);
};
// The starter has the words of the sample dictionary and common endings, with Mozc's costs.
const basic = new Set(fs.readFileSync(path.join(root, "tests/fixtures/ja-mini.tsv"), "utf8").split(/\r?\n/u)
  .filter(line => line && !line.startsWith("#")).map(line => line.split("\t").slice(0, 2).join("\t")));
for (const kana of ["は", "が", "を", "に", "で", "の", "と", "も", "へ", "から", "まで", "だけ", "です", "ます",
  "でした", "ました", "ません", "ない", "なかった", "ください"]) basic.add(kana + "\t" + kana);
web("web-starter", mozc.words.slice(0, 300000).filter(w => basic.has(w.reading + "\t" + w.surface)), 16);
web("web-lite", mozc.words.slice(0, 100000), 8);
web("web-full", mozc.words.slice(0, 500000), 16);
write("micro.clp", microDictionary({ mozc, words60k: webDictionary(mozc, mozc.words.slice(0, 60000), 16),
  idDef: path.join(from, "mozc", "id.def"), training: path.join(from, "gsd", "ja_gsd-ud-train.conllu"),
  own, work: path.join(out, "work") }));
fs.rmSync(path.join(out, "work"), { recursive: true });
if (wrong.length) throw Error("Not the published bytes: " + wrong.join(", "));
