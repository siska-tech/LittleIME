// Tests of the built demo in real browser engines.
//   node tests/demo/run.mjs ENGINE DEVICE [DEMO] [REPORT]
// ENGINE: chromium, firefox or webkit. DEVICE: desktop or phone (emulated: a
// small touch screen, not a real phone). See docs/DEMO.md for the installation.
import fs from "node:fs";
import path from "node:path";
import { serve } from "../../tools/serve_demo.mjs";

const [engine = "chromium", device = "desktop", demo = path.resolve(import.meta.dirname, "../../target/demo"), report] = process.argv.slice(2);
const playwright = await import(process.env.PLAYWRIGHT ?? "playwright-core");
const phone = device === "phone";
const settings = !phone ? { viewport: { width: 1100, height: 800 } }
  : engine === "firefox" ? { viewport: { width: 390, height: 760 }, hasTouch: true }
  : playwright.devices[engine === "webkit" ? "iPhone 15" : "Pixel 7"];

// Typed key by key. The first candidate has to be this text with both dictionaries.
const SAME = [["今日はいい天気です", "kyouhaiitenkidesu"], ["日本語を入力する", "nihongowonyuuryokusuru"],
  ["明日の朝、電車で行く", "ashitanoasa,denshadeiku"], ["新しい辞書を使って文章を書く", "atarashiijishowotsukattebunshouwokaku"],
  ["私は学生です", "watashihagakuseidesu"], ["駅前の本屋で雑誌を買った", "ekimaenohonnyadezasshiwokatta"],
  ["会議の資料を送ってください", "kaiginoshiryouwookuttekudasai"], ["来週の予定を確認する", "raishuunoyoteiwokakuninsuru"],
  ["東海道新幹線", "toukaidoushinkansen"], ["量子力学を学ぶ", "ryoushirikigakuwomanabu"], ["美味しいコーヒーを飲みたい", "oishiiko-hi-wonomitai"],
  ["明治維新の歴史を調べる", "meijiishinnnorekishiwoshiraberu"]];
const LONG = ["来週の会議では、新しい製品の計画について話し合う予定です。", "raishuunokaigideha,atarashiiseihinnnokeikakunitsuitehanashiauyoteidesu."];

const faults = new Map(), seen = [], results = [];
const host = await serve(demo, { fault: name => faults.get(name), log: (request, name) => seen.push([request.method, request.url, name]) });
const manifest = JSON.parse(fs.readFileSync(path.join(demo, "manifest.json")));
const file = asset => asset.url.slice(2);
const browser = await playwright[engine].launch();
const requests = [], failures = [];

async function open(page = "index.html", { wait = "lite", options = {} } = {}) {
  const context = await browser.newContext({ ...settings, ...options });
  const tab = await context.newPage();
  tab.on("request", r => requests.push([r.method(), r.url(), r.postData()]));
  tab.on("pageerror", e => failures.push(String(e)));
  tab.on("dialog", d => d.accept().catch(() => {}));
  await tab.goto(host.url + page);
  if (wait) await tab.waitForFunction(name => window.demo?.dictionary === name, wait, { timeout: 60000 });
  return tab;
}
const same = (got, want, what = "") => { if (JSON.stringify(got) !== JSON.stringify(want)) throw Error(`${what} expected ${JSON.stringify(want)}, got ${JSON.stringify(got)}`); };
const yes = (value, what) => { if (!value) throw Error(what); };
const value = tab => tab.inputValue("#message");
const shown = tab => tab.textContent("#message-composition output");
const status = tab => tab.textContent("#readiness");
const use = async (tab, name) => { await tab.click(`[data-dictionary=${name}]`); await tab.waitForFunction(n => window.demo.dictionary === n, name, { timeout: 60000 }); };
async function type(tab, keys) { await tab.focus("#message"); for (const key of keys) await tab.keyboard.press(key === " " ? "Space" : key); }
async function press(tab, ...keys) { for (const key of keys) await tab.keyboard.press(key); }
async function test(name, action) {
  const start = Date.now();
  try { await action(); results.push({ name, ok: true, ms: Date.now() - start }); }
  catch (error) { results.push({ name, ok: false, error: String(error.message).split("\n")[0] }); }
  finally { faults.clear(); for (const context of browser.contexts()) await context.close(); }
  console.log(results.at(-1).ok ? "ok  " : "FAIL", name, results.at(-1).error ?? "");
}

await test("Lite loads first, Full is not requested, no text is wider than the screen", async () => {
  for (const page of ["index.html", "simple.html", "enterprise.html", "index-en.html", "simple-en.html", "enterprise-en.html", "licenses.html", "licenses-en.html"]) {
    seen.length = 0;
    const tab = await open(page, { wait: page.startsWith("licenses") ? null : "lite" });
    const { lex, conn } = manifest.models.full;
    yes(!seen.some(([, , name]) => name === file(lex) || name === file(conn)), page + " requested Full");
    yes(await tab.evaluate(() => document.documentElement.scrollWidth <= innerWidth), page + " scrolls sideways");
    yes(!/%%|undefined/u.test(await tab.content()), page + " has an unfilled text");
    if (page.endsWith("-en.html")) yes(!/[ぁ-ん]{3}/u.test((await tab.innerText("body")).replaceAll(/今日はいい天気です|日本語を入力する|新しい辞書を使って文章を書く/gu, "")), page + " has Japanese text");
  }
});

for (const dictionary of ["lite", "full"]) await test("sentences typed with real keys, " + dictionary, async () => {
  const tab = await open();
  if (dictionary === "full") await use(tab, "full");
  yes((await status(tab)).includes(dictionary === "full" ? "Full" : "Lite"), "the status names another dictionary");
  let all = "";
  const wrong = [];
  for (const [want, keys] of [...SAME, LONG]) {
    await type(tab, keys + " ");
    const got = await shown(tab);
    if (got !== want) wrong.push(got);
    await press(tab, "Enter");
    all += got;
    same(await value(tab), all, "committed");
  }
  same(wrong, [], "wrong first candidates");
});

await test("words that only Full knows", async () => {
  const tab = await open();
  const known = () => tab.evaluate(words => words.map(([word, reading]) => {
    const field = window.demo.engine.fields[0];
    field.cancel(); field.cancel();
    for (const kana of reading) field.insert(kana);
    field.convert(); field.dispatch("ce_more");
    const found = field.selection.candidates.includes(word);
    field.cancel(); field.cancel();
    return found;
  }), [["今日", "きょう"], ["掩蔽壕", "えんぺいごう"], ["国立天文台", "こくりつてんもんだい"], ["蓋然性", "がいぜんせい"], ["橈骨", "とうこつ"], ["鸚鵡貝", "おうむがい"], ["咬合", "こうごう"]]);
  const lite = await known();
  await use(tab, "full");
  const full = await known();
  yes(lite[0] && full[0], "a common word is missing");
  yes(full.filter(Boolean).length > lite.filter(Boolean).length, `Full does not know more: ${lite} / ${full}`);
});

await test("candidates by Space, arrows, digits and pointer", async () => {
  const tab = await open();
  await type(tab, "kikou ");
  const rows = () => tab.locator("#message-candidates .ime-candidate").allTextContents();
  await press(tab, "Space");
  const list = await rows();
  same(list.length, 5, "rows");
  same(new Set(list).size, 5, "different rows");
  const text = i => list[i].replace(/^\d\. /u, "");
  same(await shown(tab), text(1));
  await press(tab, "ArrowUp");
  same(await shown(tab), text(0));
  await press(tab, "ArrowDown", "ArrowDown");
  same(await shown(tab), text(2));
  await press(tab, "4");
  same(await shown(tab), text(3));
  await tab.locator("#message-candidates .ime-candidate").nth(4)[phone ? "tap" : "click"]();
  same(await value(tab), text(4), "pointer choice");
});

await test("clauses: move, resize, commit a part", async () => {
  const tab = await open();
  await type(tab, "watashihagakuseidesu ");
  const clauses = () => tab.evaluate(() => window.demo.engine.fields[0].selection.segments.map(s => s.text));
  same(await clauses(), ["私は", "学生です"]);
  await press(tab, "Shift+ArrowRight");
  const longer = await clauses();
  yes(longer[0] !== "私は", "the first clause did not change");
  await press(tab, "Shift+ArrowLeft");
  same(await clauses(), ["私は", "学生です"], "back again");
  await press(tab, "Shift+Enter");
  same(await value(tab), "私は", "first clause");
  yes((await shown(tab)).length > 0, "the rest is gone");
  await press(tab, "Space", "Enter");
  same(await value(tab), "私は学生です", "all");
});

await test("cancel, backspace, undo, clear, copy and modes", async () => {
  const tab = await open("index.html", engine === "chromium" ? { options: { permissions: ["clipboard-read", "clipboard-write"] } } : {});
  await type(tab, "nihongo ");
  same(await shown(tab), "日本語");
  await press(tab, "Escape");
  same(await shown(tab), "にほんご", "first Escape");
  await press(tab, "Escape");
  same([await shown(tab), await value(tab)], ["", ""], "second Escape");
  await type(tab, "nihongoo");
  await press(tab, "Backspace", "Space", "Enter");
  same(await value(tab), "日本語");
  await tab.click("#undo");
  same(await value(tab), "", "undo");
  await tab.click("[data-mode=katakana]");
  await type(tab, "kamera");
  await press(tab, "Enter");
  await tab.click("[data-mode=ascii]");
  await type(tab, "abc");
  same(await value(tab), "カメラabc", "modes");
  await tab.click("#copy");
  await tab.waitForFunction(() => document.querySelector("#readiness").textContent.includes("コピー"), null, { timeout: 5000 });
  if (engine === "chromium") same(await tab.evaluate(() => navigator.clipboard.readText()), "カメラabc", "clipboard");
  await tab.click("#clear");
  same(await value(tab), "", "clear");
  await tab.click("#undo");
  same(await value(tab), "カメラabc", "undo of clear");
});

await test("too much text is refused and nothing is lost", async () => {
  const tab = await open();
  await type(tab, "ka".repeat(70));
  yes((await tab.evaluate(() => window.demo.engine.fields[0].keys.length)) === 128, "limit");
  await press(tab, "Enter");
  same(await value(tab), "か".repeat(64));
});

await test("examples and kana keyboard", async () => {
  for (const page of ["index.html", "simple.html"]) {
    const tab = await open(page);
    const act = target => tab.locator(target)[phone ? "tap" : "click"]();
    const examples = tab.locator("#examples button");
    for (let i = 0; i < await examples.count(); i++) {
      await examples.nth(i)[phone ? "tap" : "click"]();
      same(await shown(tab), await examples.nth(i).textContent(), "example");
      await act("#cancel"); await act("#cancel");
    }
    same(await value(tab), "");
    if (phone) yes(await tab.evaluate(() => document.querySelector("#kana-board").open && document.querySelector("#message").inputMode === "none"), "board closed on a touch screen");
    else await tab.click("#kana-board summary");
    for (const kana of "にほんごご") await act(`#kana-keys button:text-is("${kana}")`);
    await act('#kana-keys button:text-is("⌫")');
    await act("#convert"); await act("#confirm");
    same(await value(tab), "日本語", page);
    await act('#kana-keys button:text-is("⌫")');
    same(await value(tab), "日本", "delete");
  }
});

await test("business form", async () => {
  const tab = await open("enterprise.html");
  const fill = async (id, keys) => { await tab.focus("#" + id); for (const key of keys) await tab.keyboard.press(key === " " ? "Space" : key); };
  await fill("customer-code", "DEMO-01");
  await fill("customer", "yamada "); await press(tab, "Enter");
  await fill("furigana", "yamada"); await press(tab, "Enter");
  await fill("postal", "abc1234567");
  await fill("address", "toukyou "); await press(tab, "Enter");
  await fill("quantity", "3");
  same(await tab.evaluate(() => Object.fromEntries(new FormData(document.querySelector("#business")))),
    { code: "DEMO-01", name: "山田", furigana: "ヤマダ", postal: "1234567", address: "東京", quantity: "3" });
  await tab.click("#business button[type=submit]");
  same(await tab.textContent("#form-result"), "入力内容に問題はありません。");
  same(new URL(tab.url()).search, "", "the form changed the address");
});

await test("a switch waits for the text that is being converted", async () => {
  const tab = await open();
  await type(tab, "nihongo ");
  await tab.click("[data-dictionary=full]");
  await tab.waitForFunction(() => window.demo.engine.staged?.name === "full", null, { timeout: 60000 });
  same(await tab.evaluate(() => window.demo.dictionary), "lite");
  await tab.focus("#message");
  await press(tab, "Enter");
  same(await value(tab), "日本語");
  await tab.waitForFunction(() => window.demo.dictionary === "full");
  same(await tab.getAttribute("nav.pages a:nth-child(2)", "href").then(h => h.split("/").at(-1)), "simple.html?dictionary=full");
});

for (const fault of ["missing", "corrupt"]) await test(`Full is ${fault}: message, Lite goes on, retry works`, async () => {
  const tab = await open();
  faults.set(file(manifest.models.full.conn), fault);
  await tab.click("[data-dictionary=full]");
  await tab.waitForSelector("#retry:not([hidden])");
  yes((await status(tab)).includes("読み込めませんでした"), "no message");
  same(await tab.getAttribute("[data-dictionary=lite]", "aria-pressed"), "true");
  await type(tab, "nihongo "); await press(tab, "Enter");
  same(await value(tab), "日本語");
  faults.clear();
  await tab.click("#retry");
  await tab.waitForFunction(() => window.demo.dictionary === "full", null, { timeout: 60000 });
});

await test("Lite is missing: the starter converts basic words", async () => {
  faults.set(file(manifest.models.lite.lex), "missing");
  const tab = await open("index.html", { wait: "starter" });
  await tab.waitForSelector("#retry:not([hidden])");
  await type(tab, "nihongo "); await press(tab, "Enter");
  same(await value(tab), "日本語");
});

await test("no dictionary at all: kana still works", async () => {
  for (const name of ["starter", "lite"]) faults.set(file(manifest.models[name].lex), "missing");
  const tab = await open("index.html", { wait: null });
  await tab.waitForSelector("#retry:not([hidden])");
  await type(tab, "nihongo"); await press(tab, "Enter");
  same(await value(tab), "にほんご");
});

await test("a damaged engine leaves the browser's own typing", async () => {
  faults.set(file(manifest.models && JSON.parse((await (await fetch(host.url)).text()).match(/id="ime-assets"[^>]*>(.*?)<\/script>/u)[1]).wasm), "corrupt");
  const tab = await open("index.html", { wait: null });
  await tab.waitForFunction(() => document.querySelector("#readiness").textContent.includes("開始できませんでした"));
  await tab.focus("#message");
  await tab.keyboard.type("abc");
  same(await value(tab), "abc");
});

await test("letters typed before the engine is ready are kept", async () => {
  const wasm = Object.keys(manifest.files).find(name => name.endsWith(".wasm"));
  faults.set(wasm, 1500);
  const tab = await open("index.html", { wait: null });
  await tab.focus("#message");
  await tab.keyboard.type("nihongo");
  same(await value(tab), "nihongo", "before");
  // The starter converts this text. Lite waits until it is confirmed.
  await tab.waitForFunction(() => window.demo.dictionary === "starter" && window.demo.engine.staged?.name === "lite", null, { timeout: 60000 });
  await press(tab, "Space", "Enter");
  same(await value(tab), "日本語");
  await tab.waitForFunction(() => window.demo.dictionary === "lite");
});

await test("progress is shown and the last choice wins", async () => {
  const tab = await open();
  faults.set(file(manifest.models.full.lex), 800);
  await tab.click("[data-dictionary=full]");
  await tab.waitForFunction(() => /^[1-9]\d*\.\d \/ 10\.0 MB$/u.test(document.querySelector("#loaded").textContent));
  await tab.click("[data-dictionary=lite]");
  yes(await tab.isHidden("#loading"), "still loading");
  await tab.waitForTimeout(1200);
  same(await tab.evaluate(() => [window.demo.dictionary, window.demo.engine.staged]), ["lite", null]);
});

await test("the license texts are reachable from every page", async () => {
  for (const [page, texts] of [["index.html", "licenses.html"], ["simple-en.html", "licenses-en.html"], ["enterprise.html", "licenses.html"]]) {
    const tab = await open(page);
    await tab.click("footer a:nth-of-type(2)");
    await tab.waitForURL("**/" + texts);
    const body = await tab.innerText("main");
    for (const notice of ["Google Inc.", "Nara Institute of Science and Technology", "ICOT", "Okinawa"]) yes(body.includes(notice), notice);
    for (const link of await tab.locator("main a").evaluateAll(all => all.map(a => a.href))) yes((await fetch(link)).ok, link);
  }
  const text = await (await fetch(host.url + "licenses/mozc-LICENSE.txt")).text();
  for (const notice of ["Redistributions in binary form", "Nara Institute of Science", "NO WARRANTY", "Public Domain Data"]) yes(text.includes(notice), notice);
});

await test("the page cannot reach another server", async () => {
  const tab = await open();
  same(await tab.evaluate(() => fetch("https://example.com/?q=test").then(() => "sent", () => "blocked")), "blocked");
  requests.splice(requests.findIndex(([, url]) => url.startsWith("https://example.com")), requests.some(([, url]) => url.startsWith("https://example.com")) ? 1 : 0);
});

await browser.close();
host.close();
// Over the whole run: only GET, only this folder, never with a text in the address.
const odd = requests.filter(([method, url, body]) => method !== "GET" || body || !(url.startsWith(host.url) || url.startsWith("data:") || url.startsWith("blob:")) ||
  !/^(\?dictionary=full)?$/u.test(new URL(url).search));
results.push({ name: `${requests.length} requests: all GET, all to the demo folder, no typed text`, ok: !odd.length, error: odd.length ? JSON.stringify(odd[0]) : undefined });
results.push({ name: "no script errors", ok: !failures.length, error: failures[0] });
for (const r of results.slice(-2)) console.log(r.ok ? "ok  " : "FAIL", r.name, r.error ?? "");
const failed = results.filter(r => !r.ok).length;
console.log(`${engine} ${device}: ${results.length - failed} of ${results.length} passed`);
if (report) fs.writeFileSync(report, JSON.stringify({ engine, device, version: browser.version(), commit: manifest.commit, results }, null, 2) + "\n");
process.exit(failed ? 1 : 0);
