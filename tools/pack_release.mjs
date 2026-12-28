// Packs the files of a release. Every archive carries its own licenses.
//   node tools/pack_release.mjs [DICTIONARIES] [DEMO] [OUT]
// Defaults: target/dictionaries, target/demo, target/release-files. The same
// input gives the same bytes.
import fs from "node:fs";
import path from "node:path";
import { gzipSync } from "node:zlib";
import { sha256 } from "./fetch_dictionary_sources.mjs";

const root = path.resolve(import.meta.dirname, "..");
const [dictionaries = path.join(root, "target/dictionaries"), demo = path.join(root, "target/demo"), out = path.join(root, "target/release-files")] = process.argv.slice(2);
const version = /^version = "([^"]+)"/mu.exec(fs.readFileSync(path.join(root, "Cargo.toml"), "utf8"))[1];
const published = JSON.parse(fs.readFileSync(path.join(root, "dictionaries/published.json"))).files;
const at = name => [name, fs.readFileSync(path.join(root, name))];
const dictionary = name => {
  const data = fs.readFileSync(path.join(dictionaries, name));
  if (sha256(data) !== published[name].sha256) throw Error("Not the published dictionary: " + name);
  return [name, data];
};
function tar(top, files) {
  const blocks = [];
  for (const [name, data] of files.sort(([a], [b]) => a < b ? -1 : 1)) {
    const full = `${top}/${name}`, header = Buffer.alloc(512);
    if (Buffer.byteLength(full) > 100) throw Error("Name too long: " + full);
    header.write(full, 0);
    header.write("0000644\0" + "0000000\0".repeat(2) + data.length.toString(8).padStart(11, "0") + "\0" + "0".repeat(11) + "\0" + " ".repeat(8) + "0", 100);
    header.write("ustar\x0000", 257, "latin1");
    header.write(header.reduce((sum, byte) => sum + byte, 0).toString(8).padStart(6, "0") + "\0 ", 148);
    blocks.push(header, data, Buffer.alloc((512 - data.length % 512) % 512));
  }
  const packed = gzipSync(Buffer.concat([...blocks, Buffer.alloc(1024)]), { level: 9 });
  packed[9] = 255; // the operating system is not part of the content
  return packed;
}
const legal = ["DICTIONARY-LICENSES.md", "DICTIONARY-PROVENANCE.md", "NOTICE", "licenses/mozc-LICENSE.txt", "licenses/mozc-dictionary-README.txt"].map(at);
const micro = ["licenses/CC-BY-SA-4.0.txt", "licenses/CC0-1.0.txt", "licenses/UD_Japanese-GSD-LICENSE.txt"].map(at);
const web = Object.keys(published).filter(name => name.startsWith("web-"));
const demoFiles = [...Object.keys(JSON.parse(fs.readFileSync(path.join(demo, "manifest.json"))).files), "manifest.json"];
const archives = {
  [`littleime-web-dictionaries-${version}`]: [...web.map(dictionary), ...legal],
  [`littleime-micro-dictionary-${version}`]: [dictionary("micro.clp"), ...legal, ...micro],
  [`littleime-demo-${version}`]: [...demoFiles.map(name => [name, fs.readFileSync(path.join(demo, name))]), at("NOTICE"), at("DICTIONARY-LICENSES.md")],
};
fs.mkdirSync(out, { recursive: true });
const sums = [];
for (const [name, files] of Object.entries(archives)) {
  const data = tar(name, files);
  fs.writeFileSync(path.join(out, name + ".tar.gz"), data);
  sums.push(`${sha256(data)}  ${name}.tar.gz`);
}
fs.writeFileSync(path.join(out, "SHA256SUMS"), sums.join("\n") + "\n");
console.log(sums.join("\n"));
