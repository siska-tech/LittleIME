// Loading times and memory of the demo in one browser engine.
//   node tests/demo/measure.mjs ENGINE [DEMO]
// The server is on this computer. In Chromium a second row slows the network
// down to 10 Mbit/s and 40 ms, which is close to a slow home or mobile line.
import path from "node:path";
import { serve } from "../../tools/serve_demo.mjs";

const [engine = "chromium", demo = path.resolve(import.meta.dirname, "../../target/demo")] = process.argv.slice(2);
const playwright = await import(process.env.PLAYWRIGHT ?? "playwright-core");
const host = await serve(demo), browser = await playwright[engine].launch();
const middle = list => Math.round(list.toSorted((a, b) => a - b)[list.length >> 1]);
async function visit(tab) {
  await tab.goto(host.url);
  await tab.waitForFunction(() => window.demo?.dictionary === "lite", null, { timeout: 120000 });
  return tab.evaluate(() => { const t = window.demo.timing; return { kana: t.kana, starter: t.starter.ready, lite: t.lite.ready, memory: window.demo.memory() / 1048576 }; });
}
for (const slow of engine === "chromium" ? [false, true] : [false]) {
  const rows = { first: [], again: [], full: [], back: [], memory: [] };
  for (let i = 0; i < (slow ? 3 : 7); i++) {
    const context = await browser.newContext(), tab = await context.newPage();
    if (slow) {
      const cdp = await context.newCDPSession(tab);
      await cdp.send("Network.enable");
      await cdp.send("Network.emulateNetworkConditions", { offline: false, latency: 40, downloadThroughput: 1.25e6, uploadThroughput: 1.25e6 });
    }
    rows.first.push(await visit(tab));
    rows.again.push(await visit(tab));
    const change = name => tab.evaluate(async want => {
      const start = performance.now();
      document.querySelector(`[data-dictionary=${want}]`).click();
      while (window.demo.dictionary !== want) await new Promise(resolve => setTimeout(resolve, 2));
      return performance.now() - start;
    }, name);
    rows.full.push(await change("full"));
    rows.memory.push(await tab.evaluate(() => window.demo.memory() / 1048576));
    rows.back.push(await change("lite"));
    await context.close();
  }
  const of = (list, key) => middle(list.map(row => row[key]));
  console.log(JSON.stringify({ engine, version: browser.version(), network: slow ? "10 Mbit/s, 40 ms" : "this computer", runs: rows.first.length, unit: "ms, MiB",
    first: { kana: of(rows.first, "kana"), starter: of(rows.first, "starter"), lite: of(rows.first, "lite") },
    cached: { kana: of(rows.again, "kana"), starter: of(rows.again, "starter"), lite: of(rows.again, "lite") },
    toFull: middle(rows.full), backToLite: middle(rows.back), memoryLite: of(rows.first, "memory"), memoryAfterFull: middle(rows.memory) }));
}
await browser.close();
host.close();
