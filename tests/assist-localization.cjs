// node tests/assist-localization.cjs ../opensky
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { resolve } = require("node:path");
const upstream = resolve(process.argv[2], "app");
const phrases = require("../src/assist/fixtures/opensky-phrases.json");
assert.deepEqual(phrases, require(resolve(upstream, "phrases.json")));
const { tables } = require(resolve(upstream, "i18n.js"));
const source = readFileSync(resolve(__dirname, "../src/ui/assist/locale.rs"), "utf8");
function labels(name) {
  const body = source.split(`static ${name}: Labels = Labels {`)[1].split("\n};")[0];
  return Object.fromEntries([...body.matchAll(/(\w+): "([^"\n]+)",/g)].map(m => m.slice(1)));
}
const english = labels("EN");
let matches = 0;
for (const [tag, name] of Object.entries({ ko: "KO", "zh-Hans": "HANS", "zh-Hant": "HANT" })) {
  const localized = labels(name);
  for (const [key, text] of Object.entries(english)) {
    if (!Object.hasOwn(tables[tag], text)) continue;
    // Upstream resumes a download; Assist resumes accepting requests.
    if (key === "resume") {
      assert.notEqual(localized[key], tables[tag][text]);
      continue;
    }
    assert.equal(localized[key], tables[tag][text], `${tag}: ${key}`);
    matches++;
  }
}
assert.ok(matches >= 15);
const detailed = Object.keys(english).slice(Object.keys(english).indexOf("step"));
assert.ok(detailed.includes("paste_warning") && detailed.includes("mask_warning"));
for (const tag of Object.keys(phrases)) {
  const id = tag.replaceAll("-", "_");
  const name = { zh: "HANS", "zh-Hans": "HANS", "zh-Hant": "HANT" }[tag] || id.toUpperCase();
  const body = source.includes(`static ${name}: Labels = Labels {`)
    ? source.split(`static ${name}: Labels = Labels {`)[1].split("\n};")[0]
    : readFileSync(resolve(__dirname, "../src/ui/assist/locale", `${id.toLowerCase()}.rs`), "utf8");
  for (const key of detailed) {
    const inherited = body.includes("..PT") && labels("PT")[key];
    assert.ok(inherited || new RegExp(`\\b${key}:\\s*"[^"]+`).test(body), `${tag}: ${key}`);
  }
}
console.log(`${Object.keys(phrases).length} phrase rows and ${matches} shared labels matched.`);
