# The browser demo

<https://siska-tech.github.io/littleime/>

## Build it

You need Node.js 24 and Rust with the target `wasm32-unknown-unknown`.

```text
node tools/fetch_dictionary_sources.mjs
node tools/build_dictionaries.mjs
node tools/build_demo.mjs
node tools/serve_demo.mjs
```

The result in `target/demo` is a folder of static files that works below any
path. `serve_demo.mjs` prints an address on this computer only.

## How it loads

1. The page takes letters at once, before anything else has loaded.
2. The engine (0.2 MB) and a starter dictionary (0.05 MB) make kana and basic
   words possible.
3. Lite follows (2.9 MB). Full (10.0 MB) is loaded only when you choose it.
4. A new dictionary takes over when no text is being converted.

The dictionaries are stored compressed, because GitHub Pages does not compress
such files. The page unpacks them with `DecompressionStream`. Browsers from
before 2023 may lack it. They can still type kana.

Every file below `assets/` is named after the SHA-256 of its content, and the
page checks that hash for the engine and the dictionaries. A page can
therefore never combine files of two versions. If a file is missing or
damaged, the page says so and goes on with the dictionary it has.

## Privacy

The content security policy of the pages allows requests only to the server
that delivered them. The tests check that all requests are plain downloads of
the demo's own files. Browser extensions and the server's own logs of
downloads are outside the control of the page.

## Test it

The tests type with real key events in Chromium, Firefox and WebKit, on a
large screen and on an emulated phone:

```text
cd tests/demo
npm install
npx playwright-core install chromium firefox webkit
cd ../..
node tests/demo/run.mjs chromium desktop
node tests/demo/run.mjs webkit phone
```

They do not replace a test on real devices. Not tested: Safari itself,
iPhones, Android phones, input methods of the operating system, screen
readers.
