// #1332: "Does the onboarding call keep customers longer?" in a real browser
// (DuckDB-Wasm with the pinned anofox_statistics, which has Cox since
// wasm-ext-v1.5.6-20261204). Every number is fitted when the page opens:
// the Kaplan-Meier curves, the Cox models and their predicted curves. The
// customer table is simulated with the call's true hazard ratio 0.65, so the
// test checks the fit against it, and that picking a Pro customer re-runs
// cox_survival (the call keeps fewer extra Pro customers than Basic ones).
//
//   scripts/build-wasm-pkg.sh && scripts/fetch-wasm-extensions.sh "$(cat .duckdb-version)"
//   (cd web && python3 ../serve_nocache.py 8947 &)
//   NODE_PATH=<dir with playwright>/node_modules node scripts/churn-onboarding-e2e.mjs [--url http://127.0.0.1:8947/] [--shot out.png]
import { createRequire } from "module";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");
const arg = (k, d) => {
  const i = process.argv.indexOf(k);
  return i > 0 ? process.argv[i + 1] : d;
};
const base = arg("--url", "http://127.0.0.1:8947/");
const shot = arg("--shot", null);
let bad = 0;
const check = (ok, m, got) => (ok ? console.log("ok   " + m) : (bad++, console.error("FAIL " + m + (got === undefined ? "" : " " + JSON.stringify(got)))));

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1400, height: 1000 } });
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
await page.goto(base + "?dashboard=does-the-onboarding-call-keep-customers-longer");
const named = (n) => `.dash [data-dp-name="${n}"]`;
await page.waitForSelector(`${named("km")} svg`, { timeout: 180000 });
await page.waitForSelector(`${named("cox")} svg`, { timeout: 60000 });
await page.waitForSelector(`${named("truth")} table`, { timeout: 60000 });
await page.waitForTimeout(1000);

const visible = (sel) =>
  page.evaluate((sel) => [...document.querySelectorAll(sel)].filter((e) => e.offsetParent !== null).map((e) => e.textContent.trim().slice(0, 160)), sel);
check((await visible(".dash .err, .dash .dp-errcard")).length === 0, "no panel fails", await visible(".dash .err, .dash .dp-errcard"));

// The Kaplan-Meier curves: one per group.
const kmSeries = await page.evaluate((sel) => document.querySelector(sel)?.textContent || "", named("km"));
check(/with call/.test(kmSeries) && /without call/.test(kmSeries), "Kaplan-Meier draws both groups");

// The Cox fit lands on the truth: the call's hazard ratio and its interval.
const truth = await page.evaluate((sel) => {
  const rows = [...document.querySelectorAll(`${sel} tbody tr`)].map((tr) => [...tr.cells].map((c) => c.textContent.trim()));
  return rows.map(([term, t, est, ci]) => ({ term, truth: parseFloat(t), est: parseFloat(est), lo: parseFloat(ci), hi: parseFloat(ci.split(/[–-]/)[1]) }));
}, named("truth"));
check(truth.length === 3, "three factors in the truth table", truth);
for (const r of truth) check(r.lo <= r.truth && r.truth <= r.hi, `${r.term}: the truth ${r.truth} is inside the interval ${r.lo}–${r.hi}`, r);
const call = truth.find((r) => r.term === "Onboarding call");
check(call && Math.abs(call.est - 0.65) < 0.05, "the call's hazard ratio is near 0.65", call);

// The story's text carries the fitted numbers.
const text = await page.evaluate(() => document.querySelector(".dash")?.innerText || "");
const cut = Number((text.match(/cuts the monthly chance of cancelling by about (\d+) %/) || [])[1]);
check(cut >= 25 && cut <= 41, "the text says the call cuts cancelling by about a third", cut);
check(/cuts churn by \d+ %/.test(text), "the usual-chart paragraph is filled in");

// What a call is worth: Basic small (the default) against Pro small.
const worth = () => page.evaluate((sel) => parseFloat(document.querySelector(sel)?.textContent.replace(/[^\d.-]/g, "") || "NaN"), `${named("worth")} .metric-value`);
const basic = await worth();
check(basic >= 8 && basic <= 20, "a call keeps 8–20 more of 100 Basic customers after a year", basic);
await page.click('.dash .dp-seg button:has-text("Pro")');
await page.waitForFunction(([sel, b]) => {
  const t = document.querySelector(sel)?.textContent.replace(/[^\d.-]/g, "");
  return t && parseFloat(t) !== b;
}, [`${named("worth")} .metric-value`, basic], { timeout: 60000 }).catch(() => {});
const pro = await worth();
check(pro < basic, "picking Pro re-runs cox_survival: fewer extra customers kept than for Basic", { basic, pro });

check(errors.length === 0, "no page errors", errors);
if (shot) await page.screenshot({ path: shot, fullPage: true });
await browser.close();
if (bad) {
  console.error(`${bad} check(s) failed`);
  process.exit(1);
}
console.log("churn onboarding e2e: all checks passed");
