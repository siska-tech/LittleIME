// Extension marker 0xfe plus an ordinal. Keep this ordered list in sync
// with EXTENDED_ENDINGS in the checked reader.
const endings = [
  "かない", "きます", "けば", "こう", "がない", "ぎます", "げば", "ごう",
  "さない", "します", "して", "した", "せば", "そう",
  "たない", "ちます", "って", "った", "てば", "とう",
  "なない", "にます", "んで", "んだ", "ねば", "のう",
  "ばない", "びます", "べば", "ぼう", "まない", "みます", "めば", "もう",
  "らない", "ります", "れば", "ろう", "わない", "います", "えば", "おう",
  "ない", "ます", "よう", "られる", "かった", "くない", "くて", "ければ", "く", "さ",
  "しない", "すれば", "しろ", "せよ", "た", "ない", "ます", "れば", "て",
];
const pair = (reading, surface = reading) => [reading, surface];
const variant = (index, reading = endings[index]) => [reading, endings[index], index];
const list = (...numbers) => numbers.map(index => variant(index));
const families = [
  [/^五段・カ行/u, pair("く"), list(0, 1, 2, 3, 16, 17)],
  [/^五段・ガ行/u, pair("ぐ"), list(4, 5, 6, 7)],
  [/^五段・サ行/u, pair("す"), list(8, 9, 10, 11, 12, 13)],
  [/^五段・タ行/u, pair("つ"), list(14, 15, 16, 17, 18, 19)],
  [/^五段・ナ行/u, pair("ぬ"), list(20, 21, 22, 23, 24, 25)],
  [/^五段・バ行/u, pair("ぶ"), list(26, 27, 22, 23, 28, 29)],
  [/^五段・マ行/u, pair("む"), list(30, 31, 22, 23, 32, 33)],
  [/^五段・ラ行/u, pair("る"), list(34, 35, 16, 17, 36, 37)],
  [/^五段・ワ行/u, pair("う"), list(38, 39, 16, 17, 40, 41)],
  [/^一段/u, pair("る"), list(42, 43, 44, 45, 36)],
  [/^形容詞/u, pair("い"), list(46, 47, 48, 49, 50, 51)],
  [/^サ変/u, pair("する"), list(9, 10, 11, 52, 53, 54, 55)],
  [/^カ変/u, pair("くる", "る"), [
    variant(56, "きた"), variant(57, "こない"), variant(58, "きます"),
    variant(59, "くれば"), variant(60, "きて"),
  ]],
];

// Source rows remain intact. The base's output, reading and conjugation
// namespace must all agree before the suffix is given a wire ordinal.
export function verifiedInflections(rows) {
  const bases = new Map();
  const identity = (key, surface, row) => JSON.stringify([key, surface, row.conjugation, row.conjugationRight]);
  for (const row of rows) {
    if (row.form === "基本形" && row.formRight === "基本形") {
      bases.set(identity(row.key, row.surface, row), row);
    }
  }
  const result = new Map();
  for (const row of rows) {
    if (!row.conjugation || row.form === "基本形" || row.conjugation !== row.conjugationRight) continue;
    const family = families.find(([pattern]) => pattern.test(row.conjugation));
    if (!family) continue;
    const [, [baseReading, baseSurface], forms] = family;
    for (const [readingSuffix, surfaceSuffix, index] of forms) {
      if (!row.key.endsWith(readingSuffix) || !row.surface.endsWith(surfaceSuffix)) continue;
      const key = row.key.slice(0, -readingSuffix.length);
      const surface = row.surface.slice(0, -surfaceSuffix.length);
      const base = bases.get(identity(key + baseReading, surface + baseSurface, row));
      if (!base || !key || !surface) continue;
      // These are byte-identical equalities against the attested form.
      if (key + readingSuffix !== row.key || surface + endings[index] !== row.surface) {
        throw Error("inflection failed round-trip");
      }
      result.set(row, { base, surface, index });
      break;
    }
  }
  return result;
}
