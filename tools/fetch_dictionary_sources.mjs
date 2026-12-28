// Downloads the pinned dictionary sources (about 137 MB) and checks them.
//   node tools/fetch_dictionary_sources.mjs [DIR]      default: target/dictionary-sources
// Files that are already there and correct are not downloaded again.
import fs from "node:fs";
import path from "node:path";
import { createHash } from "node:crypto";
import { fileURLToPath } from "node:url";

export const sources = JSON.parse(fs.readFileSync(new URL("dictionary-sources.json", import.meta.url)));
export const sha256 = bytes => createHash("sha256").update(bytes).digest("hex");
export const check = (name, bytes, want) => {
  if (bytes.length !== want.bytes || sha256(bytes) !== want.sha256) throw Error("Not the pinned file: " + name);
  return bytes;
};

if (path.resolve(process.argv[1] ?? "") === fileURLToPath(import.meta.url)) {
  const dir = process.argv[2] ?? "target/dictionary-sources";
  const jobs = Object.entries(sources).filter(([, group]) => group.files).flatMap(([id, group]) => {
    const base = process.env[`LITTLEIME_${id.toUpperCase()}_BASE`] ?? group.base;
    return Object.entries(group.files).map(([name, want]) => ({ id, name, want, url: base + name }));
  });
  async function get({ id, name, want, url }) {
    const file = path.join(dir, id, name);
    if (fs.existsSync(file) && sha256(fs.readFileSync(file)) === want.sha256) return console.log("have      ", id + "/" + name);
    const response = await fetch(url);
    if (!response.ok) throw Error(`${url}: HTTP ${response.status}`);
    const bytes = check(name, Buffer.from(await response.arrayBuffer()), want);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file + ".part", bytes);
    fs.renameSync(file + ".part", file);
    console.log("downloaded", id + "/" + name, bytes.length);
  }
  await Promise.all(Array.from({ length: 4 }, async () => { for (let job; (job = jobs.shift());) await get(job); }));
}
