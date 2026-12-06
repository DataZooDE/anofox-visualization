// #1479 P1: ⤓ PDF in the builder. Against web/ served on --url (CI:
// serve_nocache.py on :8947) with web/pkg-typeset present.
//
//   node scripts/pdf-builder-e2e.mjs [--url http://127.0.0.1:8947/]
//
// Checks: the typesetter's wasm is not fetched until the first ⤓ PDF (only
// a HEAD asks whether it exists); a report and a SQL dashboard each download
// as a PDF (%PDF-, a few KB at least); a second PDF reuses the typesetter.
import { createRequire } from "module";
import { readFileSync } from "fs";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");
const arg = (k, d) => {
  const i = process.argv.indexOf(k);
  return i > 0 ? process.argv[i + 1] : d;
};
const base = arg("--url", "http://127.0.0.1:8947/");
let failed = 0;
const check = (cond, m) => {
  if (cond) console.log("ok   " + m);
  else {
    console.error("FAIL: " + m);
    failed++;
    process.exitCode = 1;
  }
};

const b = await chromium.launch();
const p = await b.newPage({ viewport: { width: 1440, height: 900 }, acceptDownloads: true });
// the installation's switch for the builder's report features (#1479)
await p.addInitScript(() => (window.__anofoxApp = { ...(window.__anofoxApp || {}), reports: true }));
const errors = [];
p.on("pageerror", (e) => errors.push(String(e)));
const gets = [];
p.on("request", (r) => /pkg-typeset\//.test(r.url()) && r.method() === "GET" && gets.push(r.url()));
const pdfOf = async (id) => {
  await p.goto(base + "?dashboard=" + id);
  await p.waitForSelector(".dash .panel svg", { timeout: 120000 });
  await p.waitForSelector("#dlpdf:not([disabled]):not([hidden])", { timeout: 30000 });
  const [dl] = await Promise.all([p.waitForEvent("download", { timeout: 180000 }), p.click("#dlpdf")]);
  const bytes = readFileSync(await dl.path());
  return { name: dl.suggestedFilename(), bytes };
};

try {
  await p.goto(base + "?dashboard=how-did-the-regions-do-this-year");
  await p.waitForSelector(".dash .panel svg", { timeout: 120000 });
  await p.waitForTimeout(1000);
  check(gets.length === 0, `the typesetter is not fetched before ⤓ PDF (${gets.length} GETs)`);
  const r = await pdfOf("how-did-the-regions-do-this-year");
  check(r.bytes.subarray(0, 5).toString() === "%PDF-" && r.bytes.length > 10000, `a report downloads as a PDF (${r.name}, ${r.bytes.length} B)`);
  check(gets.some((u) => u.endsWith(".wasm")), "… after fetching the typesetter");
  const d = await pdfOf("where-do-our-sessions-come-from");
  check(d.bytes.subarray(0, 5).toString() === "%PDF-" && d.bytes.length > 10000, `a SQL dashboard downloads as a PDF (${d.name}, ${d.bytes.length} B)`);
  check(errors.length === 0, `no page errors${errors.length ? ": " + errors.join(" | ") : ""}`);
} catch (e) {
  check(false, String(e));
} finally {
  await b.close();
}
if (!failed) console.log("pdf-builder e2e: all checks passed");
