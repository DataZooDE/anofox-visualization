// #1479 P2: the Reports page — a report's Markdown beside its pages,
// typeset live. Against web/ served on --url (CI: serve_nocache.py on :8947)
// with web/pkg-typeset present.
//
//   node scripts/reports-e2e.mjs [--url http://127.0.0.1:8947/]
//
// Checks: reports.html opens a report with its pages; typing a long
// paragraph moves the page break (one page → two); a failing chunk is listed
// under Problems while the pages stay; Download gives a PDF; Save keeps the
// report (it is listed as yours); `format: slides` makes 16:9 slides;
// problems at their line, scroll sync, the paper picker (P5); citations
// and a References part (#1468 R4); a callout and an appendix (R5).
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
  await p.goto(base + "reports.html");
  await p.waitForSelector("#rp-pages .rp-page svg", { timeout: 120000 });
  check((await p.inputValue("#rp-src")).startsWith("---"), "reports.html opens a report's Markdown");
  check((await pages()) === 1, `… and its pages (${await pages()})`);

  const src = await p.inputValue("#rp-src");
  await typeAt(src.indexOf("\n", src.indexOf("has the totals")), "\n\n" + "A paragraph typed live, long enough to move the page break. ".repeat(14));
  check(await until(() => document.querySelectorAll("#rp-pages .rp-page").length === 2), "typing moves the page break: two pages");

  // ```{=typst}: raw Typst reaches the layout — a page break adds a page
  const before = await pages();
  const end0 = (await p.inputValue("#rp-src")).length;
  await typeAt(end0, "\n```{=typst}\n#pagebreak()\n```\n\nAfter the break.\n");
  check(await until((n) => document.querySelectorAll("#rp-pages .rp-page").length === n + 1, before), "a ```{=typst} block with #pagebreak() adds a page");
  // #1479 P5: a raw Typst block that fails is listed at its line; the pages stay
  const bad = (await p.inputValue("#rp-src")).length;
  await typeAt(bad, "\n```{=typst}\n#no-such-thing\n```\n");
  check(await until(() => [...document.querySelectorAll("#rp-errors li")].some((li) => /raw Typst block 2/.test(li.textContent) && li.querySelector(".rp-line"))), "a failing ```{=typst} block is listed at its line");
  check((await pages()) === before + 1, "… and the last pages stay");
  await p.evaluate((n) => {
    const t = document.querySelector("#rp-src");
    t.focus();
    t.setSelectionRange(n, t.value.length);
  }, bad);
  await p.keyboard.press("Delete");
  // (#1507: layout advice may stay listed; it is not a fault of the report)
  check(await until(() => !document.querySelector("#rp-errors li:not(.rp-layout)")), "… gone once the block is");

  const end = (await p.inputValue("#rp-src")).length;
  await typeAt(end, "\n```{sql}\nSELECT nope::METRIC FROM no_such_table\n```\n");
  check(await until(() => !document.querySelector("#rp-errors").hidden && /no_such_table/.test(document.querySelector("#rp-errors").textContent)), "a failing chunk is listed under the pages");
  check((await pages()) >= 1, "… and the pages stay");
  // #1479 P5: a problem at its line — a click puts the cursor there
  const lineAt = () => p.evaluate(() => {
    const t = document.querySelector("#rp-src");
    return t.value.slice(t.selectionStart, t.selectionStart + 40);
  });
  const lineBtn = await p.$("#rp-errors .rp-line");
  check(!!lineBtn, "… at its line");
  if (lineBtn) {
    await lineBtn.click();
    check((await lineAt()).startsWith("SELECT nope"), `… a click puts the cursor there (${JSON.stringify(await lineAt())})`);
  }
  // the report's own checks too: a reference to no chunk
  await typeAt((await p.inputValue("#rp-src")).length, "\nSee @fig-nothing here.\n");
  check(await until(() => [...document.querySelectorAll("#rp-errors li")].some((li) => /unknown-ref/.test(li.textContent) && li.querySelector(".rp-line"))), "an unknown @fig- reference is listed at its line");

  // scroll sync: a click on the last page puts the cursor at the heading
  // above it; the cursor at the first heading scrolls the pages back up
  const last = await p.$("#rp-pages .rp-page:last-child");
  await last.scrollIntoViewIfNeeded();
  const lb = await last.boundingBox();
  await p.mouse.click(lb.x + lb.width / 2, lb.y + lb.height * 0.9);
  check(/^#{1,2} /.test(await lineAt()), `a click on a page puts the cursor at its heading (${JSON.stringify(await lineAt())})`);
  const down = await p.evaluate(() => window.scrollY);
  const first = (await p.inputValue("#rp-src")).search(/^# /m);
  await p.evaluate((i) => {
    const t = document.querySelector("#rp-src");
    t.focus({ preventScroll: true });
    t.setSelectionRange(i, i);
  }, first);
  await p.keyboard.press("End");
  check(await until((d) => window.scrollY < d - 200, down), "the cursor at the first heading scrolls the pages up to it");

  // the paper, chosen in the bar: front matter, then the pages
  await p.selectOption("#rp-paper", "us-letter");
  check(await until(() => /^---\n[\s\S]*?\npaper: us-letter\n[\s\S]*?---/.test(document.querySelector("#rp-src").value) && /US Letter/.test(document.querySelector("#rp-count").textContent)), "choosing the paper writes paper: and lays the pages out on it");

  // #1468 R4: citations — a ```{=bibtex} block, [@key] formatted, a
  // References part; a key in no bibliography listed at its line
  await typeAt((await p.inputValue("#rp-src")).length, "\nCalls help [@smith2020, p. 3] but not [@nobody].\n\n```{=bibtex}\n@book{smith2020, author = {Smith, Ann}, title = {Care}, publisher = {Acme}, year = {2020}}\n```\n");
  check(await until(() => /(^|\|)References(\||$)/.test(document.querySelector("#rp-pages").dataset.parts || "")), "a citation adds a References part to the pages");
  check(await until(() => [...document.querySelectorAll("#rp-errors li")].some((li) => /unknown-citation: @nobody/.test(li.textContent) && li.querySelector(".rp-line"))), "… a key in no bibliography is listed at its line");
  check(!/citations-off/.test(await p.textContent("#rp-errors")), "… formatted here, not left as written");

  // #1468 R5: a callout and a lettered appendix part
  await typeAt((await p.inputValue("#rp-src")).length, "\n::: {.callout-warning title=\"Mind\"}\nCareful.\n:::\n\n# Data {.appendix}\nHow it was built.\n");
  check(await until(() => /(^|\|)Appendix A: Data(\||$)/.test(document.querySelector("#rp-pages").dataset.parts || "")), "# Data {.appendix} lands as the part “Appendix A: Data”");

  const [dl] = await Promise.all([p.waitForEvent("download", { timeout: 60000 }), p.click("#rp-pdf")]);
  const bytes = readFileSync(await dl.path());
  check(bytes.subarray(0, 5).toString() === "%PDF-" && bytes.length > 10000, `Download gives the PDF (${dl.suggestedFilename()}, ${bytes.length} B)`);

  // #1468 R7: ⤓ Word gives a .docx (a zip with word/document.xml)
  const [wd] = await Promise.all([p.waitForEvent("download", { timeout: 60000 }), p.click("#rp-docx")]);
  const wb = readFileSync(await wd.path());
  check(wb.subarray(0, 4).toString("latin1") === "PK\x03\x04" && wb.includes("word/document.xml") && /\.docx$/.test(wd.suggestedFilename()), `⤓ Word gives a .docx (${wd.suggestedFilename()}, ${wb.length} B)`);

  // #1506: ⤓ PowerPoint gives a .pptx (a zip with ppt/presentation.xml)
  const [pd] = await Promise.all([p.waitForEvent("download", { timeout: 60000 }), p.click("#rp-pptx")]);
  const pb = readFileSync(await pd.path());
  check(pb.subarray(0, 4).toString("latin1") === "PK\x03\x04" && pb.includes("ppt/presentation.xml") && /\.pptx$/.test(pd.suggestedFilename()), `⤓ PowerPoint gives a .pptx (${pd.suggestedFilename()}, ${pb.length} B)`);

  // #1506 P2: `reference-doc: brand.potx` — ⤓ PowerPoint asks for the file
  // (the browser can't read the report's folder) and builds on its masters
  // (P3: with speaker notes typed first — the run that brings the header has them)
  await typeAt((await p.inputValue("#rp-src")).length, "\n::: notes\nSay hello first.\n:::\n");
  const s1 = await p.inputValue("#rp-src");
  await typeAt(s1.indexOf("\n", s1.indexOf("title:")), "\nreference-doc: brand.potx");
  check(await until(() => document.querySelector("#rp-pages").dataset.reference === "brand.potx"), "reference-doc: lands in the report's header");
  const [fc] = await Promise.all([p.waitForEvent("filechooser", { timeout: 30000 }), p.click("#rp-pptx")]);
  const [td] = await Promise.all([p.waitForEvent("download", { timeout: 60000 }), fc.setFiles(new URL("../tests/fixtures/report/brand.potx", import.meta.url).pathname)]);
  const tb = readFileSync(await td.path());
  check(tb.includes("ppt/slideLayouts/slideLayout11.xml") && tb.includes("ppt/media/anofox-image1.png"), `… with the template chosen, the deck is built on its layouts (${tb.length} B)`);
  check(tb.includes("ppt/notesSlides/notesSlide") && !/Say hello first/.test(await p.textContent("#rp-pages")), "… and ::: notes are speaker notes, not on the pages");
  const t2 = await p.inputValue("#rp-src");
  const at = t2.indexOf("\nreference-doc: brand.potx");
  await p.evaluate(([a, n]) => {
    const ta = document.querySelector("#rp-src");
    ta.focus({ preventScroll: true });
    ta.setSelectionRange(a, a + n);
  }, [at, "\nreference-doc: brand.potx".length]);
  await p.keyboard.press("Delete");
  check(await until(() => document.querySelector("#rp-pages").dataset.reference === ""), "… and gone again when the line is removed");

  // format: slides → the same report as 16:9 slides
  const s2 = await p.inputValue("#rp-src");
  await typeAt(s2.indexOf("\n", s2.indexOf("title:")), "\nformat: slides");
  check(await until(() => /slides · 16:9/.test(document.querySelector("#rp-count").textContent)), "format: slides turns the pages into 16:9 slides");
  // #1516: a box and an arrow on a slide — drawn, a handle over each box;
  // dragging one writes left= / top= into its ::: line
  await typeAt((await p.inputValue("#rp-src")).length, "\n# Flow\n::: {#ask .box}\nAsk\n:::\n::: {#answer .box fill=accent color=bg}\nAnswer\n:::\n[]{.arrow from=ask to=answer}\n");
  check(await until(() => document.querySelectorAll('#rp-pages .rp-box-handle[data-id="answer"]').length === 1), "a ::: {.box} is drawn on its slide, with a handle to drag it");
  const hd = await p.$('#rp-pages .rp-box-handle[data-id="answer"]');
  await hd.scrollIntoViewIfNeeded();
  await hd.hover();
  const hb = await hd.boundingBox();
  await p.mouse.move(hb.x + hb.width / 2, hb.y + hb.height / 2);
  await p.mouse.down();
  await p.mouse.move(hb.x + hb.width / 2 + 30, hb.y + hb.height / 2 + 40, { steps: 6 });
  await p.mouse.up();
  check(await until(() => /::: \{#answer \.box \.absolute fill=accent color=bg left=[\d.]+in top=[\d.]+in width=[\d.]+in height=[\d.]+in\}/.test(document.querySelector("#rp-src").value)), "… dragging it writes its place into the source");
  check(await until(() => /::: \{#ask \.box \.absolute left=/.test(document.querySelector("#rp-src").value)), "… and pins the other box of its row where it was");
  // #1507: the long paragraph typed above doesn't fit one slide — a layout warning with the problems
  check(await until(() => [...document.querySelectorAll("#rp-errors li")].some((li) => /slide\/overfull: slide \d+: “[^”]+” doesn't fit on one slide/.test(li.textContent))), "… and an overfull slide is listed with the problems (layout report)");

  await p.keyboard.press("Control+s"); // Ctrl/⌘+S saves, as the button does
  check(await until(() => document.querySelector("#rp-pick").selectedOptions[0]?.textContent === "How did the regions do this year?"), "Ctrl+S saves it, listed as yours");
  // params: a choice in the bar, set as a variable before the SQL runs
  const s3 = await p.inputValue("#rp-src");
  await typeAt(s3.length, "\n```{sql}\nSELECT error('picked ' || getvariable('region'))::METRIC\n```\n");
  check(await until(() => /picked All/.test(document.querySelector("#rp-errors").textContent)), "a parameter's default reaches the SQL (region = All)");
  await p.selectOption('#rp-params select[data-param="region"]', "West");
  check(await until(() => /picked West/.test(document.querySelector("#rp-errors").textContent)), "choosing a value re-runs it (region = West)");

  // #1468 R8: the use case as a report — anofox_statistics in the browser,
  // every part typeset, References and the appendix last, no problems
  const opts = await p.$$eval("#rp-pick option", (o) => o.map((x) => [x.value, x.textContent]));
  const churn = opts.find((o) => /onboarding call keep customers/i.test(o[1]));
  check(!!churn, "the churn use case is a report example");
  if (churn) {
    await p.selectOption("#rp-pick", churn[0]);
    check(await until(() => /\|References\|Notes\|Appendix A: How the data was made$/.test(document.querySelector("#rp-pages").dataset.parts || "") && /typeset in/.test(document.querySelector("#rp-status").textContent), null, 180000), "… typesets with its References, Notes and appendix last");
    // (layout advice — a nearly empty last page — is not a problem of the report)
    const faults = () => [...document.querySelectorAll("#rp-errors li:not(.rp-layout)")].map((li) => li.textContent).join(" | ").slice(0, 300);
    check((await p.evaluate(faults)) === "", `… with no problems${await p.evaluate(faults).then((t) => (t ? ": " + t : ""))}`);
  }

  // ?report=<id> opens that report
  if (churn) {
    await p.goto(base + "reports.html?report=" + churn[0].slice(3));
    check(await until((v) => document.querySelector("#rp-pick").value === v, churn[0], 60000), "reports.html?report=<id> opens that report");
  }

  // → Report: the builder's dashboard becomes a new report, typeset
  await p.goto(base + "?dashboard=where-do-our-sessions-come-from&mode=edit");
  await p.waitForSelector(".dash .panel svg", { timeout: 120000 });
  await p.click("#to-report");
  check(await until(() => document.body.classList.contains("reports-app") && document.querySelector("#rp-src").value.startsWith("---\ntitle: Where do our sessions come from?"), null, 120000), "→ Report opens the Reports page with the dashboard as a report");
  check(await p.evaluate(() => getComputedStyle(document.querySelector(".sidebar")).display === "none" && !document.querySelector("#to-dashboards, #rp-builder")), "… on its own: no dashboard sidebar, no link to the builder");
  check(await until(() => document.querySelectorAll("#rp-pages .rp-page").length >= 1), "… typeset as pages");
  // #1501: the editor's width, dragged on the boundary, remembered
  await p.setViewportSize({ width: 1440, height: 900 });
  const edW = () => p.evaluate(() => Math.round(document.querySelector(".rp-ed").getBoundingClientRect().width));
  const w0 = await edW();
  const sb = await p.$("#rp-splitter");
  const bb = await sb.boundingBox();
  await p.mouse.move(bb.x + bb.width / 2, bb.y + 200);
  await p.mouse.down();
  await p.mouse.move(bb.x + bb.width / 2 + 200, bb.y + 200, { steps: 8 });
  await p.mouse.up();
  const w1 = await edW();
  check(Math.abs(w1 - (w0 + 200)) <= 4, `dragging the boundary widens the editor (${w0} → ${w1} px)`);
  await p.reload();
  await p.waitForSelector("#rp-pages .rp-page svg", { timeout: 120000 });
  check(Math.abs((await edW()) - w1) <= 4, "… remembered after a reload");
  await p.focus("#rp-splitter");
  await p.keyboard.press("ArrowLeft");
  check(Math.abs((await edW()) - (w1 - 20)) <= 4, "… and ← on the boundary narrows it");
  await p.keyboard.press("Home");
  check(Math.abs((await edW()) - w0) <= 4, "… Home puts it back");

  // a phone: the pages under the editor, as wide as the screen
  await p.setViewportSize({ width: 390, height: 844 });
  const phone = await p.evaluate(() => ({ w: document.querySelector("#rp-pages .rp-page").getBoundingClientRect().width, over: document.documentElement.scrollWidth - innerWidth }));
  check(phone.w > 330 && phone.over <= 0, `on a phone the pages fill the width (${Math.round(phone.w)} px, overflow ${phone.over})`);
  check(errors.length === 0, `no page errors${errors.length ? ": " + errors.join(" | ") : ""}`);
} catch (e) {
  check(false, String(e));
} finally {
  await b.close();
}
if (!failed) console.log("reports e2e: all checks passed");
