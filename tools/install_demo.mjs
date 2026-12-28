// Copies a built demo into a checkout of the site repository.
//   node tools/install_demo.mjs DEMO SITE
// It writes only below SITE/littleime. The assets of the version before are
// kept once, because a page that is still open or cached asks for them.
import fs from "node:fs";
import path from "node:path";
import { sha256 } from "./fetch_dictionary_sources.mjs";

const [demo, site] = process.argv.slice(2);
if (!site || !fs.existsSync(path.join(site, "index.html"))) throw Error("usage: install_demo.mjs DEMO SITE (SITE must hold index.html)");
const target = path.join(site, "littleime");
const list = dir => fs.existsSync(dir) ? fs.readdirSync(dir, { recursive: true, withFileTypes: true }).filter(e => e.isFile())
  .map(e => path.relative(dir, path.join(e.parentPath, e.name)).replaceAll("\\", "/")) : [];
const manifest = dir => JSON.parse(fs.readFileSync(path.join(dir, "manifest.json")));
const next = manifest(demo);
for (const [name, want] of Object.entries(next.files)) {
  if (sha256(fs.readFileSync(path.join(demo, name))) !== want.sha256) throw Error("Damaged demo: " + name);
}
const present = list(target);
if (present.length && !present.includes("manifest.json")) throw Error(target + " is not a LittleIME demo");
const before = present.length ? manifest(target) : { files: {} };
if (present.length && before.name !== next.name) throw Error(target + " is not a LittleIME demo");
const keep = new Set([...Object.keys(next.files), "manifest.json", ...Object.keys(before.files).filter(name => name.startsWith("assets/"))]);
for (const name of present) if (!keep.has(name)) fs.rmSync(path.join(target, name));
for (const name of [...Object.keys(next.files), "manifest.json"]) {
  fs.mkdirSync(path.dirname(path.join(target, name)), { recursive: true });
  fs.copyFileSync(path.join(demo, name), path.join(target, name));
}
console.log(target, list(target).length + " files, " + present.filter(name => !keep.has(name)).length + " removed");
