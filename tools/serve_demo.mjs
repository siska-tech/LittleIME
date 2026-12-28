// Serves the built demo the way GitHub Pages does: below a folder, with
// gzip for text and WebAssembly, and ten minutes of caching.
//   node tools/serve_demo.mjs [DIR] [PORT]     defaults: target/demo, 8080
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { createHash } from "node:crypto";
import { fileURLToPath } from "node:url";
import { gzipSync } from "node:zlib";

const types = { ".html": "text/html; charset=utf-8", ".js": "application/javascript; charset=utf-8", ".css": "text/css; charset=utf-8",
  ".json": "application/json; charset=utf-8", ".txt": "text/plain; charset=utf-8", ".wasm": "application/wasm" };

/** `fault(name)` may return "missing", "corrupt" or a delay in milliseconds. */
export async function serve(dir, { port = 0, mount = "/littleime/", fault = () => null, log = () => {} } = {}) {
  const root = path.resolve(dir), cache = new Map();
  const load = name => {
    if (cache.has(name)) return cache.get(name);
    const file = path.resolve(root, name);
    if (!file.startsWith(root + path.sep) || !fs.existsSync(file) || !fs.statSync(file).isFile()) return null;
    const body = fs.readFileSync(file), type = types[path.extname(file)] ?? "application/octet-stream";
    const item = { body, type, gzip: types[path.extname(file)] ? gzipSync(body) : null, tag: `"${createHash("sha256").update(body).digest("hex").slice(0, 16)}"` };
    cache.set(name, item);
    return item;
  };
  const server = http.createServer(async (request, response) => {
    const { pathname } = new URL(request.url, "http://localhost");
    log(request, pathname);
    if (request.method !== "GET" && request.method !== "HEAD") return response.writeHead(405).end();
    if (!pathname.startsWith(mount)) return response.writeHead(404).end();
    const name = decodeURIComponent(pathname.slice(mount.length)) || "index.html";
    const problem = fault(name), item = load(name);
    if (typeof problem === "number") await new Promise(resolve => setTimeout(resolve, problem));
    if (!item || problem === "missing") return response.writeHead(404, { "Content-Type": "text/html" }).end("Not found");
    const headers = { "Content-Type": item.type, "Cache-Control": "max-age=600", ETag: item.tag, Vary: "Accept-Encoding" };
    if (request.headers["if-none-match"] === item.tag && !problem) return response.writeHead(304, headers).end();
    let body = item.body;
    if (problem === "corrupt") { body = Buffer.from(body); body[body.length >> 1] ^= 1; }
    else if (item.gzip && /\bgzip\b/u.test(request.headers["accept-encoding"] ?? "")) { body = item.gzip; headers["Content-Encoding"] = "gzip"; }
    response.writeHead(200, { ...headers, "Content-Length": body.length }).end(request.method === "HEAD" ? undefined : body);
  });
  await new Promise((resolve, reject) => server.once("error", reject).listen(port, "127.0.0.1", resolve));
  return { url: `http://127.0.0.1:${server.address().port}${mount}`, close: () => { server.closeAllConnections(); server.close(); } };
}

if (path.resolve(process.argv[1] ?? "") === fileURLToPath(import.meta.url)) {
  const [dir = path.resolve(import.meta.dirname, "../target/demo"), port = "8080"] = process.argv.slice(2);
  console.log((await serve(dir, { port: Number(port) })).url);
}
