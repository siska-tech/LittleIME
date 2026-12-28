# LittleIME

[English](README.md)

Pure Rustで書いた、小さな日本語入力エンジンです。ローマ字をかなに、かなを漢字に変換します。マイコンでも、ブラウザーのページでも動きます。

- エンジンは`no_std`で、メモリ確保も`unsafe`も使いません。外部クレートにも依存しません。
- 作業領域は固定長で、呼び出し側が用意します。いっぱいになったときはエラーを返し、入力済みの文字は残します。
- 壊れた辞書や想定外のキーには、パニックせずエラーを返します。辞書を1バイトずつ10万通りに壊すテストを含みます。
- 入力した文字をどこにも送信しません。エンジンに通信のコードはありません。

**現在は0.1.0、技術プレビューです。** APIは変わることがあります。

## 試す

**ブラウザーで試す:** <https://siska-tech.github.io/littleime/>

PCで試すには、最新の安定版Rustが必要です。

```text
cargo run -p ime-cli -- repl
cargo run -p ime-cli -- keys "n i h o n g o space enter"
```

このコマンドは、約500語のサンプル辞書を使います。

## 辞書

| 辞書 | 内容 | 大きさ | 用途 | ライセンス |
| --- | --- | ---: | --- | --- |
| Sample | 約500語 | 17 KB | テスト | MITまたはApache-2.0 |
| Web Lite | 10万項目 | 4.9 MB（圧縮時2.9 MB） | ブラウザー | Mozc辞書の条件 |
| Web Full | 50万項目 | 19.8 MB（圧縮時10.0 MB） | ブラウザー | Mozc辞書の条件 |
| Micro | 15,540項目と単漢字 | 262,106バイト | マイコン | CC BY-SA 4.0とMozc辞書の条件 |

リポジトリに入っているのはSampleだけです。ほかの辞書はリリースに添付します。同じバイト列を自分で作ることもできます（Node.js 24が必要、ダウンロードは137 MB）。

```text
node tools/fetch_dictionary_sources.mjs
node tools/build_dictionaries.mjs
```

**辞書のライセンスは、プログラムとは別です。** 辞書を配布するときは、通知文を必ず付けてください。詳しくは[辞書のライセンス](DICTIONARY-LICENSES.md)と[辞書の由来](DICTIONARY-PROVENANCE.md)（どちらも英語）にあります。

開発中に、UD Japanese GSDの100文で測った結果です。読みは自動で作ったもので、人が確認したのは一部だけです。

| 辞書 | 第1候補が一致した文 | 5位までに一致した文 | 文字の誤り率 |
| --- | ---: | ---: | ---: |
| Web Lite | 32 | 41 | 12.7 % |
| Web Full | 45 | 69 | 7.8 % |

Microは、同じコーパスを使い、探索用メモリを減らした別の試験で、文字の誤り率が28.8 %でした。条件が違うため、表の値とは直接比べられません。Microは単語と短い文のための辞書です。

自分の語を使うには、タブ区切りのファイル（読み、表記、頻度、品詞は省略可）を作って変換します。

```text
cargo run -p ime-builder -- build words.tsv --out words.bin
cargo run -p ime-cli -- --dict words.bin repl
```

## 組み込む

```rust
let dict = Dict::open(include_bytes!("../../../dictionaries/ja-mini.bin")).unwrap();
let mut session = Session::<1024>::new(&dict, InputMode::Hiragana);

for key in "nihongo".chars() {
    session.handle(InputAction::InsertScalar(key)).unwrap();
}
session.handle(InputAction::Convert).unwrap();
session.handle(InputAction::Commit).unwrap();
assert_eq!(session.output(), "日本語");
```

全体は[basic.rs](crates/ime-ja/examples/basic.rs)にあります。

## PicoCalcでの利用

LittleIMEは、RP2350を載せた手のひらサイズの端末PicoCalcで動く自作環境、LittleDOʳSの日本語入力に使っています。辞書はSDカードに置いたMicroです。作者が実機で使い、日本語を快適に入力できることを確かめました。測定値は[組込みでの利用](docs/EMBEDDED.md)（英語）にあります。LittleDOʳS本体は、このリポジトリに入っていません。

実機では、次の試験をまだ行っていません。

- **RP2040**：ビルドはできますが、実機では動かしていません。
- **端末用エンジンの次の小型版**：いまPicoCalcに入っている版を置き換える予定のものです。CPUモデルでの試験だけに合格しています。
- 長時間の動作、断片化したSDカード、入力中にカードを抜く体系的な試験。

## クレート

| クレート | 動く場所 | 役割 |
| --- | --- | --- |
| `ime-core` | どこでも | 文字バッファ、入力操作、エラー |
| `ime-dict` | どこでも | 辞書の読取り |
| `ime-ja` | どこでも | ローマ字、変換、候補 |
| `ime-wasm` | ブラウザー | WebAssemblyの窓口 |
| `ime-builder` | PC | 辞書の作成。同じ入力からは同じバイト列ができる |
| `ime-cli` | PC | デモと測定 |
| `ime-eval` | PC | 変換品質の測定 |

エンジンのクレートは`thumbv6m-none-eabi`（RP2040）、`thumbv8m.main-none-eabihf`（RP2350）、`wasm32-unknown-unknown`向けにビルドできます。SDカード上の辞書を使う方法は[組込みでの利用](docs/EMBEDDED.md)（英語）にあります。

## テスト

```text
cargo test --workspace
cargo test -p ime-ja --all-features
```

一部のテストは無視されます。Micro辞書と、このリポジトリに入っていない文章が必要なためです。[デモ](docs/DEMO.md)（英語）には別のテストがあります。

## 分かっている制限

- ブラウザーのページから、OSの日本語入力を切ることはできません。OS側が変換中だと分かったときは、LittleIMEが入力を譲ります。
- デモは、PC上のChromium、Firefox、WebKitの各エンジンで試しました。本物のSafari、実物のスマートフォン、スクリーンリーダーでは試していません。
- スマートフォンのキーボードは確定した文字を送るため、変換できません。代わりに、デモのかなキーボードを使います。
- Micro辞書では、短い文で文節の区切りを変えられないことがあります。
- 学習機能とユーザー辞書はありません。
- `tests/eval`の評価用の文はAIが書いたもので、第三者の確認を受けていません。

ほかの資料：[辞書の形式](docs/DICTIONARY_FORMAT.md)（英語）・[ローマ字の規則](docs/ROMAJI_SPEC.md)（英語）・[変更履歴](CHANGELOG.md)（英語）

## ライセンス

プログラムは[MIT](LICENSE-MIT)または[Apache-2.0](LICENSE-APACHE)で利用できます。どちらかを選べます。サンプル辞書とテスト用データもこのプロジェクトのために作ったもので、同じ条件です。ほかの辞書には[それぞれのライセンス](DICTIONARY-LICENSES.md)があります。[第三者のライセンス](THIRD-PARTY-LICENSES.md)も見てください。
