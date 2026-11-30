// Table options in a real browser: ::TREND_NEUTRAL (#1432) — a ::TREND value
// inside its band reads neutral (grey, sign kept), outside it as before, and
// the option belongs to the next table only.
//
//   bash scripts/build-wasm-pkg.sh
//   python3 serve_nocache.py 8798 &
//   NODE_PATH=<dir with playwright>/node_modules node scripts/table-options-e2e.mjs [--url http://127.0.0.1:8798/]
import { createRequire } from "module";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");
const arg = (k, d) => {
  const i = process.argv.indexOf(k);
  return i > 0 ? process.argv[i + 1] : d;
};
const base = arg("--url", "http://127.0.0.1:8798/");
const b64 = (s) => Buffer.from(s, "utf8").toString("base64");
let bad = 0;
const check = (ok, m) => (ok ? console.log("ok   " + m) : (bad++, console.error("FAIL " + m)));

const browser = await chromium.launch();
async function open(sql) {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 }, reducedMotion: "reduce" });
  const errs = [];
  page.on("pageerror", (e) => errs.push(String(e)));
  await page.goto(`${base}?mode=view#sql=${b64(sql)}`);
  await page.waitForFunction(
    () => /\d+ panels?/.test(document.getElementById("status")?.textContent || "") && !document.body.classList.contains("loading"),
    null,
    { timeout: 120000 }
  );
  return { page, errs };
}
const trends = (page) =>
  page.$$eval(".dash table", (ts) => ts.map((t) => [...t.querySelectorAll("tbody .trend")].map((s) => `${s.className.replace("trend ", "")}|${s.textContent}`)));

// (a) #1432: a band per column; the table after it is unaffected
{
  const { page, errs } = await open(`-- @title Trend band
SELECT 'de-DE'::LOCALE;
SELECT 'delta_pct: 1'::TREND_NEUTRAL;
SELECT unit::TABLE, delta_pct::TREND FROM (VALUES ('A', 12.4), ('B', 0.4), ('C', -0.6), ('D', -7.9)) t(unit, delta_pct);
SELECT unit::TABLE, delta_pct::TREND FROM (VALUES ('A', 12.4), ('B', 0.4)) t(unit, delta_pct);
SELECT '-2..0,5'::TREND_NEUTRAL;
SELECT unit::TABLE, d::TREND FROM (VALUES ('E', -1.5), ('F', 0.8)) t(unit, d);
`);
  const [t1, t2, t3] = await trends(page);
  check(
    JSON.stringify(t1) === JSON.stringify(["up|▲ +12,4", "flat neutral|– +0,4", "flat neutral|– −0,6", "down|▼ −7,9"]),
    `(a) inside ±1 reads neutral with its sign, outside as before (${JSON.stringify(t1)})`
  );
  check(JSON.stringify(t2) === JSON.stringify(["up|▲ +12,4", "up|▲ +0,4"]), `(a) the next table has no band (${JSON.stringify(t2)})`);
  check(
    JSON.stringify(t3) === JSON.stringify(["flat neutral|– −1,5", "up|▲ +0,8"]),
    `(a) an asymmetric band with a decimal comma, for every ::TREND column (${JSON.stringify(t3)})`
  );
  check(!errs.length, "(a) no page errors: " + errs.join(" | "));
  await page.close();
}

await browser.close();
console.log(`table-options-e2e: ${bad} failed`);
process.exit(bad ? 1 : 0);
