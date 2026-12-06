// #1479 P2: the Reports page — a report's Markdown beside its pages,
// typeset live. Against web/ served on --url (CI: serve_nocache.py on :8947)
// with web/pkg-typeset present.
//
//   node scripts/reports-e2e.mjs [--url http://127.0.0.1:8947/]
//
// Checks: ?mode=reports opens a report with its pages; typing a long
// paragraph moves the page break (one page → two); a failing chunk is listed
// under Problems while the pages stay; Download gives a PDF; Save keeps the
// report (it is listed as yours); `format: slides` makes 16:9 slides.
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
const errors = [];
p.on("pageerror", (e) => errors.push(String(e)));
const pages = () => p.$$eval("#rp-pages .rp-page", (x) => x.length);
const until = (fn, arg, ms = 30000) => p.waitForFunction(fn, arg, { timeout: ms }).then(() => true, () => false);
const typeAt = async (at, text) => {
  await p.evaluate((i) => {
    const t = document.querySelector("#rp-src");
    t.focus({ preventScroll: true });
    t.setSelectionRange(i, i);
  }, at);
  await p.keyboard.type(text, { delay: 1 });
};

try {
  await p.goto(base + "?mode=reports");
  await p.waitForSelector("#rp-pages .rp-page svg", { timeout: 120000 });
  check((await p.inputValue("#rp-src")).startsWith("---"), "?mode=reports opens a report's Markdown");
  check((await pages()) === 1, `… and its pages (${await pages()})`);

  const src = await p.inputValue("#rp-src");
  await typeAt(src.indexOf("\n", src.indexOf("has the totals")), "\n\n" + "A paragraph typed live, long enough to move the page break. ".repeat(14));
  check(await until(() => document.querySelectorAll("#rp-pages .rp-page").length === 2), "typing moves the page break: two pages");

  // ```{=typst}: raw Typst reaches the layout — a page break adds a page
  const before = await pages();
  const end0 = (await p.inputValue("#rp-src")).length;
  await typeAt(end0, "\n```{=typst}\n#pagebreak()\n```\n\nAfter the break.\n");
  check(await until((n) => document.querySelectorAll("#rp-pages .rp-page").length === n + 1, before), "a ```{=typst} block with #pagebreak() adds a page");

  const end = (await p.inputValue("#rp-src")).length;
  await typeAt(end, "\n```{sql}\nSELECT nope::METRIC FROM no_such_table\n```\n");
  check(await until(() => !document.querySelector("#rp-errors").hidden && /no_such_table/.test(document.querySelector("#rp-errors").textContent)), "a failing chunk is listed under the pages");
  check((await pages()) >= 1, "… and the pages stay");

  const [dl] = await Promise.all([p.waitForEvent("download", { timeout: 60000 }), p.click("#rp-pdf")]);
  const bytes = readFileSync(await dl.path());
  check(bytes.subarray(0, 5).toString() === "%PDF-" && bytes.length > 10000, `Download gives the PDF (${dl.suggestedFilename()}, ${bytes.length} B)`);

  // format: slides → the same report as 16:9 slides
  const s2 = await p.inputValue("#rp-src");
  await typeAt(s2.indexOf("\n", s2.indexOf("title:")), "\nformat: slides");
  check(await until(() => /slides · 16:9/.test(document.querySelector("#rp-count").textContent)), "format: slides turns the pages into 16:9 slides");

  await p.keyboard.press("Control+s"); // Ctrl/⌘+S saves, as the button does
  check(await until(() => document.querySelector("#rp-pick").selectedOptions[0]?.textContent === "How did the regions do this year?"), "Ctrl+S saves it, listed as yours");
  // params: a choice in the bar, set as a variable before the SQL runs
  const s3 = await p.inputValue("#rp-src");
  await typeAt(s3.length, "\n```{sql}\nSELECT error('picked ' || getvariable('region'))::METRIC\n```\n");
  check(await until(() => /picked All/.test(document.querySelector("#rp-errors").textContent)), "a parameter's default reaches the SQL (region = All)");
  await p.selectOption('#rp-params select[data-param="region"]', "West");
  check(await until(() => /picked West/.test(document.querySelector("#rp-errors").textContent)), "choosing a value re-runs it (region = West)");

  // Open in builder: the report goes along, unsaved
  await p.click("#rp-builder");
  check(await until(() => document.querySelector("#sql")?.value.includes("picked ' || getvariable('region')"), null, 120000), "Open in builder takes the report along");

  // → Report: the builder's dashboard becomes a new report, typeset
  await p.goto(base + "?dashboard=where-do-our-sessions-come-from&mode=edit");
  await p.waitForSelector(".dash .panel svg", { timeout: 120000 });
  await p.click("#to-report");
  check(await until(() => document.body.classList.contains("reports-app") && document.querySelector("#rp-src").value.startsWith("---\ntitle: Where do our sessions come from?"), null, 120000), "→ Report opens the Reports page with the dashboard as a report");
  check(await p.evaluate(() => getComputedStyle(document.querySelector(".sidebar")).display === "none" && !document.querySelector("#to-dashboards").hidden), "… on its own: no dashboard sidebar, a link back to Dashboards");
  check(await until(() => document.querySelectorAll("#rp-pages .rp-page").length >= 1), "… typeset as pages");
  check(errors.length === 0, `no page errors${errors.length ? ": " + errors.join(" | ") : ""}`);
} catch (e) {
  check(false, String(e));
} finally {
  await b.close();
}
if (!failed) console.log("reports e2e: all checks passed");
