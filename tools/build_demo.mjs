// Builds the demo pages as plain static files.
//   node tools/build_demo.mjs [DICTIONARIES] [OUT]     defaults: target/dictionaries, target/demo
// All file names under assets/ are the SHA-256 of the content, so a page can
// never load files of another version. OUT must not exist.
import fs from "node:fs";
import path from "node:path";
import { execFileSync } from "node:child_process";
import { gzipSync } from "node:zlib";
import { sha256 } from "./fetch_dictionary_sources.mjs";
import { examples, locales, marked, profiles, shortcuts } from "../web/copy.mjs";

const root = path.resolve(import.meta.dirname, "..");
const [dictionaries = path.join(root, "target/dictionaries"), out = path.join(root, "target/demo")] = process.argv.slice(2);
if (fs.existsSync(out)) throw Error("Already there: " + out);
const read = file => fs.readFileSync(path.join(root, file));
const REPOSITORY = "https://github.com/siska-tech/LittleIME";
const version = /^version = "([^"]+)"/mu.exec(read("Cargo.toml").toString())[1];
const cargo = path.join(root, "target/demo-wasm");
const home = process.env.CARGO_HOME ?? path.join(process.env.USERPROFILE ?? process.env.HOME, ".cargo");
const sysroot = execFileSync("rustc", ["--print", "sysroot"]).toString().trim();
execFileSync("cargo", ["build", "--release", "--locked", "-p", "ime-wasm", "--features", "contextual-edit",
  "--target", "wasm32-unknown-unknown", "--target-dir", cargo], { cwd: root, stdio: "inherit",
  env: { ...process.env, CARGO_ENCODED_RUSTFLAGS: [[root, "/src"], [home, "/cargo"], [sysroot, "/rust"]]
    .map(([from, to]) => `--remap-path-prefix=${from}=${to}`).join("\x1f") } });

const files = new Map();
const put = (name, data) => files.set(name, Buffer.from(data));
function asset(data, extension) {
  const name = `assets/${sha256(data)}.${extension}`;
  put(name, data);
  return "./" + name;
}
const published = JSON.parse(read("dictionaries/published.json")).files;
function part(name) {
  const bytes = fs.readFileSync(path.join(dictionaries, name));
  if (sha256(bytes) !== published[name].sha256) throw Error("Not the published dictionary: " + name);
  const packed = gzipSync(bytes, { level: 9 });
  packed[9] = 255; // the operating system is not part of the content
  return { url: asset(packed, "bin"), sha256: sha256(bytes), gzip: true, bytes: bytes.length, transfer: packed.length };
}
const model = name => ({ name, lex: part(`web-${name}.lxp`), conn: part(`web-${name}.csm`) });
const plain = (data, extension) => ({ url: asset(data, extension), sha256: sha256(data), bytes: data.length });
const config = {
  wasm: plain(fs.readFileSync(path.join(cargo, "wasm32-unknown-unknown/release/ime_wasm.wasm")), "wasm"),
  composer: plain(read("dictionaries/ja-mini.bin"), "bin"),
  models: { starter: model("starter"), lite: model("lite"), full: model("full") },
};
function script(name, imports = {}) {
  let text = read("web/" + name).toString();
  for (const [from, to] of Object.entries(imports)) {
    if (!text.includes(`"./${from}"`)) throw Error(name + " does not import " + from);
    text = text.replaceAll(`"./${from}"`, JSON.stringify("./" + path.posix.basename(to)));
  }
  return asset(text, "js");
}
const engine = script("littleime.mjs");
const keys = script("field-interaction.mjs", { "littleime.mjs": engine });
const contextual = script("contextual.mjs", { "littleime.mjs": engine, "field-interaction.mjs": keys });
const presentation = script("ime-presentation.mjs");
const demo = script("demo.mjs", { "contextual.mjs": contextual, "ime-presentation.mjs": presentation });
const style = asset(read("web/demo.css"), "css");
const early = read("web/early.js").toString();
const html = text => String(text).replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll('"', "&quot;");
const json = value => JSON.stringify(value).replaceAll("<", "\\u003c");
const mb = (m, field) => ((m.lex[field] + m.conn[field]) / 1e6).toFixed(1);
const sizes = Object.fromEntries(["lite", "full"].map(n => [n, { transfer: mb(config.models[n], "transfer"), bytes: mb(config.models[n], "bytes") }]));
const policy = inline => `default-src 'self'; img-src 'self' data:; script-src 'self'${inline ? ` 'sha256-${Buffer.from(sha256(inline), "hex").toString("base64")}'` : ""} 'wasm-unsafe-eval'; object-src 'none'; base-uri 'none'; form-action 'none'`;
const secure = (page, inline) => page.replace('<meta charset="utf-8">', `<meta charset="utf-8">\n<meta http-equiv="Content-Security-Policy" content="${policy(inline)}">\n<meta name="referrer" content="no-referrer">`);
const file = (name, lang) => `${name}${lang === "ja" ? "" : "-" + lang}.html`;
const languages = (name, lang) => Object.entries(locales).map(([id, l]) =>
  `<a href="./${file(name, id)}" lang="${id}"${id === lang ? ' aria-current="page"' : ""}>${l.label}</a>`).join(" ");
const template = read("web/demo.html").toString();

for (const [lang, locale] of Object.entries(locales)) {
  for (const [i, [name, profile]] of profiles.entries()) {
    const text = { ...locale.t };
    if (profile === "simple") text.help = text.simpleHelp;
    const slots = {
      LANG: lang, TITLE: html(locale.titles[i]), PROFILE: profile, STYLE: style, SCRIPT: demo, EARLY: early, VERSION: version,
      REPOSITORY, LICENSES: "./" + file("licenses", lang), LANGUAGES: languages(name, lang),
      PAGES: profiles.map(([page], j) => `<a href="./${file(page, lang)}"${i === j ? ' aria-current="page"' : ""}>${html(locale.pages[j])}</a>`).join(" "),
      HIDE_WRITING: profile === "enterprise" ? " hidden" : "", HIDE_BUSINESS: profile === "enterprise" ? "" : " hidden",
      ADVANCED: profile === "simple" ? ' data-advanced="off"' : "", SHORTCUTS: shortcuts(locale), ABOUT: locale.about(sizes),
      EXAMPLES: examples.map(([label, typed]) => `<button type="button" lang="ja" data-keys="${typed}">${label}</button>`).join("\n      "),
      ASSETS: json(config), MESSAGES: json(text),
    };
    const page = template.replace(/%%(t:)?(\w+)%%/gu, (all, translated, key) => {
      const value = translated ? text[key] && marked(html(text[key])) : slots[key];
      if (value === undefined) throw Error("No text for " + all);
      return value;
    });
    const preload = [config.wasm, config.composer, config.models.starter.lex, config.models.starter.conn]
      .map(({ url }) => `<link rel="preload" as="fetch" crossorigin href="${url}">`)
      .concat([engine, keys, contextual, presentation].map(url => `<link rel="modulepreload" href="${url}">`)).join("\n");
    put(file(name, lang), secure(page, early).replace("<body", preload + "\n<body"));
  }
}

// The license texts travel with the files they belong to.
for (const name of ["LICENSE-MIT", "LICENSE-APACHE"]) put(name + ".txt", read(name));
for (const name of fs.readdirSync(path.join(root, "licenses"))) put("licenses/" + name, read("licenses/" + name));
put("licenses/rust-standard-library.html", fs.readFileSync(path.join(sysroot, "share/doc/rust/COPYRIGHT-library.html")));
for (const [lang, locale] of Object.entries(locales)) {
  const body = read(`web/licenses.${lang}.html`).toString();
  put(file("licenses", lang), secure(`<!doctype html>\n<html lang="${lang}">\n<meta charset="utf-8">\n<meta name="viewport" content="width=device-width, initial-scale=1">\n<title>LittleIME ${html(locale.t.licenses)}</title>\n<link rel="icon" href="data:,">\n<link rel="stylesheet" href="${style}">\n<body>\n<header><div class="top"><h1>${html(locale.t.licenses)}</h1><nav class="languages" aria-label="${html(locale.t.languages)}">${languages("licenses", lang)}</nav></div>\n<p><a href="./${file("index", lang)}">LittleIME</a></p></header>\n<main>\n${body}</main>\n</html>\n`));
}
put(".nojekyll", "");
let commit = process.env.GITHUB_SHA;
try { commit ??= execFileSync("git", ["rev-parse", "HEAD"], { cwd: root, stdio: ["ignore", "pipe", "ignore"] }).toString().trim(); } catch { /* not a repository */ }
put("manifest.json", JSON.stringify({ name: "LittleIME demo", version, commit: commit ?? null,
  rust: execFileSync("rustc", ["-V"]).toString().trim(), models: config.models,
  files: Object.fromEntries([...files].sort(([a], [b]) => a < b ? -1 : 1).map(([name, data]) => [name, { bytes: data.length, sha256: sha256(data) }])) }, null, 2) + "\n");
for (const [name, data] of files) {
  fs.mkdirSync(path.dirname(path.join(out, name)), { recursive: true });
  fs.writeFileSync(path.join(out, name), data);
}
console.log(out, files.size + " files", [...files.values()].reduce((n, d) => n + d.length, 0) + " bytes");
