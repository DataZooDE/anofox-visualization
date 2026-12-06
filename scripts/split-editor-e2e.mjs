// #1471: the builder's ⫼ Split mode — the editor beside the dashboard, which
// renders again after a pause in typing. Against web/ served on --url (CI:
// serve_nocache.py on :8947), with the example report (report-sales-review.md).
//
//   node scripts/split-editor-e2e.mjs [--url http://127.0.0.1:8947/]
//
// Checks: ?mode=split opens Split with the report's Markdown in the editor;
// typing into the front matter's title changes the rendered headline; a new
// `#` part appears in the contents; a statement that fails shows its error in
// its own panel while the rest still renders; a click on a part's heading puts
// the cursor at its `#` line; the editor stays in view while the page scrolls;
// ✎ Edit turns live rendering off (typing changes nothing until Run); the
// editor is labelled Markdown / SQL and ＋ Report starts from a template.
import { createRequire } from "module";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");
const arg = (k, d) => {
  const i = process.argv.indexOf(k);
  return i > 0 ? process.argv[i + 1] : d;
};
const base = arg("--url", "http://127.0.0.1:8947/");
let failed = 0;
const fail = (m) => {
  console.error("FAIL: " + m);
  failed++;
  process.exitCode = 1;
};
const ok = (m) => console.log("ok   " + m);
const check = (cond, m) => (cond ? ok(m) : fail(m));

const b = await chromium.launch();
const p = await b.newPage({ viewport: { width: 1440, height: 900 } });
// the installation's switch for the builder's report features (#1479)
await p.addInitScript(() => (window.__anofoxApp = { ...(window.__anofoxApp || {}), reports: true }));
const errors = [];
p.on("pageerror", (e) => errors.push(String(e)));
// type at a character offset of the editor's text
const typeAt = async (at, text) => {
  await p.evaluate((i) => {
    const t = document.querySelector("#sql");
    t.focus({ preventScroll: true });
    t.setSelectionRange(i, i);
  }, at);
  await p.keyboard.type(text, { delay: 5 });
};
const until = (fn, arg, ms = 20000) => p.waitForFunction(fn, arg, { timeout: ms }).then(() => true, () => false);

try {
  await p.goto(base + "?dashboard=how-did-the-regions-do-this-year&mode=split");
  await p.waitForSelector(".dash.dp-story .panel svg", { timeout: 120000 });
  check((await p.getAttribute("#mode-split", "class")).includes("active"), "?mode=split opens ⫼ Split");
  const src = await p.inputValue("#sql");
  check(src.startsWith("---\ntitle: How did the regions do this year?"), "the editor holds the report's Markdown");

  // the title in the front matter → the headline
  await typeAt(src.indexOf("this year?") + "this year".length, " in 2026");
  check(
    await until(() => document.querySelector(".dash .story-title")?.textContent.includes("this year in 2026?")),
    "typing into the title renders the new headline",
  );

  // a new part at the end → one more entry in the contents
  const parts = () => p.$$eval(".dash.dp-story > .tabwrap > .tabpane", (x) => x.length);
  const before = await parts();
  const end = (await p.inputValue("#sql")).length;
  await typeAt(end, "\n# Added live\n\nA part typed in Split mode.\n");
  check(
    await until((n) => document.querySelectorAll(".dash.dp-story > .tabwrap > .tabpane").length === n + 1, before),
    "a new # part appears",
  );

  // a statement that fails: its own panel says so, the others still draw
  const end2 = (await p.inputValue("#sql")).length;
  await typeAt(end2, "\n```{sql}\nSELECT nope::METRIC FROM no_such_table\n```\n");
  check(
    await until(() => [...document.querySelectorAll(".dash .panel")].some((x) => /no_such_table/.test(x.textContent))),
    "a failing statement shows its error in its panel",
  );
  check((await p.$$(".dash.dp-story .panel svg")).length > 0, "… and the other panels still render");

  // a click on the first part's heading → the cursor at "# Overview"
  await p.evaluate(() => window.scrollTo(0, 0));
  await p.click(".dash.dp-story > .tabwrap > .tabpane:first-child h2.story-h");
  const caret = await p.evaluate(() => {
    const t = document.querySelector("#sql");
    return t.value.slice(t.selectionStart, t.selectionStart + 10);
  });
  check(caret === "# Overview", `a click on a part's heading moves the cursor to its source (${JSON.stringify(caret)})`);

  // the editor stays in view while the page scrolls the document
  await p.evaluate(() => window.scrollTo(0, 1200));
  await p.waitForTimeout(200);
  const top = await p.evaluate(() => document.querySelector("#ed-col").getBoundingClientRect().top);
  check(top >= 0 && top < 120, `the editor stays in view while the page scrolls (top ${Math.round(top)} px)`);

  // ✎ Edit: no live rendering
  await p.click("#mode-edit");
  const title = await p.textContent(".dash .story-title");
  const s3 = await p.inputValue("#sql");
  await typeAt(s3.indexOf("in 2026") + "in 2026".length, " (not live)");
  await p.waitForTimeout(2000);
  check((await p.textContent(".dash .story-title")) === title, "✎ Edit renders only on Run");
  // Ctrl/⌘+S saves the dashboard (not the browser's "save page")
  await p.fill("#dash-name", "Saved with Ctrl S");
  await p.focus("#sql");
  await p.keyboard.press("Control+s");
  check(await until(() => /saved/.test(document.querySelector("#status").textContent)), "Ctrl+S saves the dashboard");

  // the editor says what it holds; ＋ Report starts a report from a template
  check((await p.textContent("#src-kind")) === "Markdown", "the editor is labelled Markdown for a report");
  await p.click("#side-new-report");
  check(
    await until(() => document.querySelector(".dash .story-title")?.textContent === "Untitled report"),
    "＋ Report opens a report template that renders",
  );
  check((await p.inputValue("#sql")).startsWith("---\ntitle: Untitled report"), "… with its Markdown in the editor");
  await p.click("#side-new");
  check(await until(() => document.querySelector("#src-kind")?.textContent === "SQL"), "＋ Dashboard: the editor is labelled SQL");
  // #1479: without the installation's switch the builder has no report features
  {
    const ctx = await b.newContext({ viewport: { width: 1440, height: 900 } });
    const q = await ctx.newPage();
    await q.goto(base + "?mode=edit");
    await q.waitForSelector(".dash .panel svg", { timeout: 120000 });
    const off = await q.evaluate(() => ({
      body: document.body.classList.contains("no-reports"),
      plus: getComputedStyle(document.querySelector("#side-new-report")).display === "none",
      ex: ![...document.querySelectorAll(".side-item .s-name")].some((n) => /How did the regions/.test(n.textContent)),
    }));
    check(off.body && off.plus && off.ex, `by default the builder has no report features (${JSON.stringify(off)})`);
    await ctx.close();
  }
  check(errors.length === 0, `no page errors${errors.length ? ": " + errors.join(" | ") : ""}`);
} catch (e) {
  fail(String(e));
} finally {
  await b.close();
}
if (failed) console.error(`${failed} check(s) failed`);
else console.log("split-editor e2e: all checks passed");
