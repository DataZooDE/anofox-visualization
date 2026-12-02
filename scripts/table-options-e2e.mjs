// Table options in a real browser: ::TREND_NEUTRAL (#1432) — a ::TREND value
// inside its band reads neutral (grey, sign kept), outside it as before, and
// the option belongs to the next table only; ::STICKY_COLUMNS and
// ::HIDDEN_COLUMNS (#1431) — the first column stays in view on a sideways
// scroll, preset hidden columns are off but listed under Columns, and the
// CSV export keeps them.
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

// (b) #1431: a sticky first column and preset hidden columns
{
  const { page, errs } = await open(`-- @title Wide
SELECT 1::STICKY_COLUMNS;
SELECT 'key_id, a11, a12'::HIDDEN_COLUMNS;
SELECT unit::TABLE, a1::MONEY, a2::MONEY, a3::MONEY, a4::MONEY, a5::MONEY, a6::MONEY,
       a7::MONEY, a8::MONEY, a9::MONEY, a10::MONEY, a11::MONEY, a12::MONEY, key_id
FROM (SELECT 'Unit ' || i AS unit, i * 101000 AS a1, i * 102000 AS a2, i * 103000 AS a3, i * 104000 AS a4,
             i * 105000 AS a5, i * 106000 AS a6, i * 107000 AS a7, i * 108000 AS a8, i * 109000 AS a9,
             i * 110000 AS a10, i * 111000 AS a11, i * 112000 AS a12, 'K-' || i AS key_id
      FROM range(1, 20) r(i));
`);
  await page.setViewportSize({ width: 520, height: 900 });
  await page.waitForTimeout(300);
  const heads = await page.$$eval(".dash table.dp-table thead th", (ths) => ths.map((t) => t.textContent.trim()));
  check(!heads.some((h) => /key|a11|a12/i.test(h)) && heads.some((h) => /a10/i.test(h)), `(b) preset hidden columns are off (${heads.join("|").slice(0, 120)})`);
  const menu = await page.evaluate(() => {
    const d = document.querySelector(".dash .tbl-cols:not(.tbl-export)");
    if (!d) return null;
    return [...d.querySelectorAll("label")].map((l) => `${l.textContent.trim()}:${l.querySelector("input").checked}`);
  });
  check(!!menu && menu.some((m) => /key.*:false/i.test(m)) && menu.some((m) => /^a12\b.*:false$/i.test(m)), `(b) listed unchecked under Columns (${(menu || []).slice(-3)})`);
  // scroll sideways: the first column keeps its place
  const pos = await page.evaluate(async () => {
    const sc = document.querySelector(".dash .tbl-scroll");
    const cell = () => document.querySelector(".dash table.dp-table tbody tr td");
    const x0 = cell().getBoundingClientRect().left;
    sc.scrollLeft = 300;
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    return { scrolled: sc.scrollLeft, dx: Math.round(cell().getBoundingClientRect().left - x0), sticky: cell().classList.contains("dp-sticky"), rule: sc.classList.contains("dp-scrolled-x") };
  });
  check(pos.scrolled > 0 && Math.abs(pos.dx) <= 1 && pos.sticky && pos.rule, `(b) the first column stays in view on a sideways scroll (${JSON.stringify(pos)})`);
  // the CSV export keeps the author-hidden columns
  const [dl] = await Promise.all([page.waitForEvent("download", { timeout: 30000 }), page.evaluate(() => [...document.querySelectorAll(".dash .tbl-export .tbl-mi")].find((b) => /CSV/.test(b.textContent))?.click())]);
  const csvHead = (await (await import("fs")).promises.readFile(await dl.path(), "utf8")).split("\n")[0];
  check(/key_id/i.test(csvHead) && /a12/i.test(csvHead), `(b) the CSV keeps the hidden columns (${csvHead.slice(0, 120)})`);
  // the viewer's own pick wins: show key_id, re-run, still shown
  await page.evaluate(() => {
    const d = document.querySelector(".dash .tbl-cols:not(.tbl-export)");
    d.open = true;
    const cb = [...d.querySelectorAll("label")].find((l) => /key/i.test(l.textContent)).querySelector("input");
    cb.click();
  });
  await page.waitForTimeout(200);
  const shown = await page.$$eval(".dash table.dp-table thead th", (ths) => ths.some((t) => /key/i.test(t.textContent)));
  check(shown, "(b) a viewer can show a hidden column");
  check(!errs.length, "(b) no page errors: " + errs.join(" | "));
  await page.close();
}

// (c) #1430: ::MONEY_SCALE — KPIs, a table per column and a currency axis in
// the locale's units
{
  const { page, errs } = await open(`-- @title Amount scale
SELECT 'de-DE'::LOCALE;
SELECT -268365::MONEY, 'Change'::LABEL, 'EUR'::CURRENCY_CODE, 'auto'::MONEY_SCALE;
SELECT 61612345::MONEY, 'Year-end'::LABEL, 'auto'::MONEY_SCALE;
SELECT 8400::MONEY, 'Small'::LABEL, 'auto'::MONEY_SCALE;
SELECT 'K'::MONEY_SCALE;
SELECT -84000::MONEY, 'Statement'::LABEL;
SELECT -84000::MONEY, 'After'::LABEL;
SELECT unit::TABLE, amount::MONEY, delta::MONEY, 'Amount: K; Delta: auto'::MONEY_SCALE
FROM (VALUES ('A', 612345, -268365), ('B', 84000, 12500), ('C', 230500, -4100)) t(unit, amount, delta);
SELECT m::XAXIS, v::LINECHART, '€'::YFORMAT, 'auto'::MONEY_SCALE, 'Monthly'::TITLE FROM (VALUES (1, 412000), (2, 655000), (3, 890000)) t(m, v);
`);
  const r = await page.evaluate(() => ({
    kpis: [...document.querySelectorAll(".dash .metric-value")].map((e) => e.textContent),
    heads: [...document.querySelectorAll(".dash table.dp-table thead th")].map((e) => e.textContent.replace("↕", "").trim()),
    cells: [...document.querySelectorAll(".dash table.dp-table tbody tr")].map((tr) => [...tr.cells].map((c) => c.textContent.trim()).join("|")),
    ticks: [...document.querySelectorAll(".dash svg text")].map((t) => t.textContent).filter((t) => /T€/.test(t)),
  }));
  check(JSON.stringify(r.kpis) === JSON.stringify(["\u2212268 T€", "61,6 Mio. €", "8.400 €", "\u221284 T€", "\u221284.000 €"]), `(c) KPIs in T€ / Mio. €, full below 10 000; a statement scales the next panel only; a true minus (${JSON.stringify(r.kpis)})`);
  check(r.heads.includes("Amount (T€)") && r.heads.includes("Delta (T€)"), `(c) the unit once in the header (${r.heads})`);
  check(r.cells[0] === "A|612|\u2212268" && r.cells[2] === "C|231|\u22124", `(c) cells in thousands (${r.cells})`);
  check(r.ticks.includes("400 T€") && r.ticks.includes("900 T€"), `(c) the y axis in T€ (${r.ticks})`);
  check(!errs.length, "(c) no page errors: " + errs.join(" | "));
  await page.close();
}

await browser.close();
console.log(`table-options-e2e: ${bad} failed`);
process.exit(bad ? 1 : 0);
