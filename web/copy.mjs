// The words on the demo pages. Both languages have the same keys.
const kbd = text => text.replace(/\[([^\]]+)\]/g, "<kbd>$1</kbd>");
const rows = list => list.map(([keys, action]) => `<tr><td>${kbd(keys)}</td><td>${action}</td></tr>`).join("");

export const profiles = [["index", "standard"], ["simple", "simple"], ["enterprise", "enterprise"]];
export const locales = {
  ja: {
    label: "日本語",
    titles: ["LittleIME：ブラウザーで動く日本語入力", "LittleIME かんたん入力", "LittleIME 業務フォーム"],
    pages: ["標準", "かんたん", "業務フォーム"],
    t: {
      description: "ブラウザーの中だけで動く、小さな日本語入力エンジンのデモ。",
      languages: "表示言語", pages: "画面の種類",
      lead: "Rust で書いた小さな日本語入力エンジンです。変換はこのページの中で行い、入力した文字はどこにも送りません。",
      dictionary: "辞書", lite: "Lite（10万項目）", full: "Full（50万項目）",
      starting: "準備中です。文字はもう入力できます。", progress: "辞書の読み込み", retry: "もう一度読み込む",
      loading: "{name} を読み込んでいます。", ready: "{name} で変換できます。", waiting: "入力を確定すると、新しい辞書に切り替わります。",
      failed: "{name} を読み込めませんでした。入力は続けられます。", old: "このブラウザーは古いため、{name} を開けません。",
      unavailable: "LittleIME を開始できませんでした。ブラウザーの通常の入力は使えます。",
      help: "OS の日本語入力をオフにして、ローマ字で入力します。[Space] で変換、[Enter] で確定、[Esc] で取り消し。",
      simpleHelp: "ひらがなを入れて「変換」を押し、よければ「確定」を押します。",
      mode: "入力モード", kanji: "ひらがな・漢字", hiragana: "ひらがな", katakana: "カタカナ", ascii: "英数字",
      text: "本文", convert: "変換", confirm: "確定", cancel: "取り消し", undo: "元に戻す", clear: "全部消す", copy: "コピー",
      examples: "入力例", board: "かなキーボード", deleteOne: "1文字消す", shortcuts: "キー操作",
      nothingToUndo: "元に戻せる操作がありません。", copied: "コピーしました。", selected: "本文を選択しました。Ctrl+C でコピーできます。",
      business: "業務フォーム", fiction: "欄ごとに入力方法が変わる例です。架空の内容で試してください。確認はページの中だけで行い、送信しません。",
      code: "顧客コード（半角）", name: "氏名", furigana: "フリガナ", postal: "郵便番号（数字7桁）", address: "住所", quantity: "数量（数字）",
      check: "入力を確認", valid: "入力内容に問題はありません。", licenses: "ライセンス",
    },
    shortcuts: [["[Space]　[↑] [↓]　[1]〜[5]", "候補を選ぶ"], ["[Page Up] [Page Down]", "候補のページを切り替える"], ["[←] [→]", "変換中に文節を移る"],
      ["[Shift] + [←] [→]", "文節の区切りを変える"], ["[Shift] + [Enter]", "選んだ文節までを確定する"], ["[F6]　[F7]", "ひらがな／カタカナにする"]],
    about: d => `
  <section>
    <h2>辞書の大きさと正確さ</h2>
    <div class="table"><table>
      <tr><th>辞書</th><th class="number">項目数</th><th class="number">ダウンロード</th><th class="number">展開後</th></tr>
      <tr><td>Lite</td><td class="number">100,000</td><td class="number">${d.lite.transfer} MB</td><td class="number">${d.lite.bytes} MB</td></tr>
      <tr><td>Full</td><td class="number">500,000</td><td class="number">${d.full.transfer} MB</td><td class="number">${d.full.bytes} MB</td></tr>
    </table></div>
    <p>項目は読み、表記、品詞の組です。最初に読み込むのは Lite だけです。Full は選んだときに読み込みます。開発中の100文の試験では、第1候補が見本と一致した文は Lite が32、Full が45でした。読みの一部は人による確認が済んでいません。</p>
    <p>辞書は Mozc のオープンソース辞書から作りました。Google 日本語入力の辞書ではありません。</p>
  </section>
  <section>
    <h2>小さな端末でも動きます</h2>
    <p>同じ変換エンジンを、手のひらサイズの端末 PicoCalc（RP2350）で動く自作環境 LittleDOʳS の日本語入力に使っています。辞書は SD カードに置いた 262,106 バイトの小型版で、このページの辞書とは別のものです。作者が実機で使い、日本語を快適に入力できることを確かめました。</p>
    <p>実機での測定（中央値）：日本語入力をオンにしてから、入力できるまで 54 ミリ秒、最初の文字まで 110 ミリ秒、最初の変換まで 526 ミリ秒。</p>
    <p>まだ確かめていないこと：RP2040 の実機では動かしていません。端末用エンジンの次の小型版は、CPU モデルでの試験だけです。端末版では、短い文で文節の区切りを変えられないことがあります。</p>
  </section>
  <section>
    <h2>対応状況</h2>
    <ul>
      <li>自動試験では、PC の Chromium、Firefox、WebKit で動きました。本物の Safari、iPhone、Android では試していません。</li>
      <li>スマートフォンでは、標準とかんたんの画面にあるかなキーボードを使ってください。端末のキーボードからの入力は変換できません。業務フォームは PC 向けです。</li>
      <li>学習機能とユーザー辞書はありません。</li>
      <li>ページを閉じると、入力した文章は消えます。</li>
    </ul>
  </section>`,
  },
  en: {
    label: "English",
    titles: ["LittleIME: Japanese input in your browser", "LittleIME, simple input", "LittleIME, business form"],
    pages: ["Standard", "Simple", "Business form"],
    t: {
      description: "Demo of a small Japanese input engine that runs entirely in the browser.",
      languages: "Language", pages: "Kind of page",
      lead: "A small Japanese input engine written in Rust. It converts inside this page. What you type is not sent anywhere.",
      dictionary: "Dictionary", lite: "Lite (100,000 entries)", full: "Full (500,000 entries)",
      starting: "Starting. You can already type.", progress: "Loading the dictionary", retry: "Load again",
      loading: "Loading {name}.", ready: "Ready. Using {name}.", waiting: "The new dictionary starts when you confirm the current text.",
      failed: "{name} could not be loaded. You can keep typing.", old: "This browser is too old to open {name}.",
      unavailable: "LittleIME could not start. Normal typing in the browser still works.",
      help: "Turn off the Japanese input of your system and type romaji. [Space] converts, [Enter] confirms, [Esc] cancels.",
      simpleHelp: "Enter kana, press Convert, then press Confirm.",
      mode: "Input mode", kanji: "Kana and kanji", hiragana: "Hiragana", katakana: "Katakana", ascii: "English",
      text: "Text", convert: "Convert", confirm: "Confirm", cancel: "Cancel", undo: "Undo", clear: "Clear all", copy: "Copy",
      examples: "Examples", board: "Kana keyboard", deleteOne: "Delete one character", shortcuts: "Keys",
      nothingToUndo: "There is nothing to undo.", copied: "Copied.", selected: "The text is selected. Press Ctrl+C to copy it.",
      business: "Business form", fiction: "Each field has its own way of typing. Please use invented data. The check stays in this page and nothing is submitted.",
      code: "Customer code (ASCII)", name: "Name", furigana: "Name in katakana", postal: "Postal code (7 digits)", address: "Address", quantity: "Quantity (digits)",
      check: "Check the form", valid: "The form is valid.", licenses: "Licenses",
      "入力先が変わりました。復旧用の文字を確認してください。": "The text field has changed. Check the recovery text.",
      "入力の上限です。確定してから入力を続けてください。": "This is as long as it gets. Confirm the text before you go on.",
      "辞書を準備しています。読みは保持しています。確定でかなを入力できます。": "The dictionary is still loading. Your text is kept. Confirm to insert it as kana.",
      "文字数の上限を超えています。": "The text is too long for this field.",
      "復旧用の文字": "Recovery text", "復旧用の文字を選択": "Select the recovery text", "保留中の入力を破棄": "Discard the pending text",
      "入力先が変わりました。復旧用の文字をコピーできます。": "The text field has changed. You can copy the recovery text.",
      "確定できませんでした。再試行できます。": "The text could not be confirmed. You can try again.", "確定を再試行": "Try again",
      "候補を表示": "More candidates", "変換候補": "Candidates", "候補が限られています。読みを短くして試せます。": "Not all candidates were searched. Try a shorter text.",
      "前のページ": "Previous page", "次のページ": "Next page", "固定解除": "Unlock", "固定": "Lock", "文節操作": "Clauses",
      "縮める": "Shorten", "伸ばす": "Lengthen", "{text} まで確定": "Confirm up to {text}",
    },
    shortcuts: [["[Space], [↑] [↓], [1] to [5]", "Choose a candidate"], ["[Page Up] [Page Down]", "Next or previous page of candidates"], ["[←] [→]", "Move between clauses while converting"],
      ["[Shift] + [←] [→]", "Change where a clause ends"], ["[Shift] + [Enter]", "Confirm up to the selected clause"], ["[F6], [F7]", "Show as hiragana or katakana"]],
    about: d => `
  <section>
    <h2>Size and accuracy of the dictionaries</h2>
    <div class="table"><table>
      <tr><th>Dictionary</th><th class="number">Entries</th><th class="number">Download</th><th class="number">Unpacked</th></tr>
      <tr><td>Lite</td><td class="number">100,000</td><td class="number">${d.lite.transfer} MB</td><td class="number">${d.lite.bytes} MB</td></tr>
      <tr><td>Full</td><td class="number">500,000</td><td class="number">${d.full.transfer} MB</td><td class="number">${d.full.bytes} MB</td></tr>
    </table></div>
    <p>An entry is a reading, a spelling and a word class. The page loads Lite at first, and Full only when you choose it. In a development test with 100 sentences, the first candidate matched the reference in 32 sentences with Lite and 45 with Full. Some of the readings in that test have not been checked by a person.</p>
    <p>The dictionaries are made from the open-source dictionary of Mozc. They are not the dictionary of Google Japanese Input.</p>
  </section>
  <section>
    <h2>It also runs on a small device</h2>
    <p>The same engine provides Japanese input in LittleDOʳS, the author's own environment for the PicoCalc, a handheld with an RP2350. The dictionary there is a small one of 262,106 bytes on an SD card, not one of those on this page. The author uses it on the device and finds typing Japanese comfortable.</p>
    <p>Measured on the device (median), from the moment Japanese input is turned on: ready for typing after 54 ms, first letter after 110 ms, first conversion after 526 ms.</p>
    <p>Not verified yet: it has not been run on RP2040 hardware. The next, smaller build of the device engine has been tested only on a CPU model. On the device, the end of a clause cannot always be moved in short sentences.</p>
  </section>
  <section>
    <h2>What works</h2>
    <ul>
      <li>Automatic tests passed in Chromium, Firefox and WebKit on a PC. Safari itself, iPhones and Android phones have not been tried.</li>
      <li>On a phone, use the kana keyboard on the Standard and Simple pages. Text from the phone's own keyboard cannot be converted. The business form is meant for a PC.</li>
      <li>There is no learning and no user dictionary.</li>
      <li>Your text is gone when you close the page.</li>
    </ul>
  </section>`,
  },
};
export const shortcuts = locale => `<div class="table"><table>${rows(locale.shortcuts)}</table></div>`;
export const marked = kbd;
export const examples = [["今日はいい天気です", "kyouhaiitenkidesu"], ["日本語を入力する", "nihongowonyuuryokusuru"],
  ["明日の朝、電車で行く", "ashitanoasa、denshadeiku"], ["新しい辞書を使って文章を書く", "atarashiijishowotsukattebunshouwokaku"]];
