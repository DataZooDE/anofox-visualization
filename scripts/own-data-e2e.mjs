// A newcomer's first screen in a real browser (#1587, #1588): the builder
// opens on the sales example, a bar offers the visitor's own file, and a file
// picked or dropped anywhere opens in Explore data. Not on an embed, not once
// closed, not for someone with a saved dashboard.
//
//   node scripts/own-data-e2e.mjs --url http://127.0.0.1:8947/
import { createRequire } from "module";
// (require honours NODE_PATH, import does not)
const { chromium } = createRequire(import.meta.url)("playwright");

const arg = (k, d) => {
  const i = process.argv.indexOf(k);
  return i > 0 ? process.argv[i + 1] : d;
};
const base = arg("--url", "http://127.0.0.1:8947/");
let failed = 0;
const check = (ok, what) => {
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
  if (!ok) failed++;
};
const CSV = "day,shop,revenue\n2026-01-01,North,120\n2026-01-02,North,140\n2026-01-01,South,90\n";
const SQL = "-- @title Dropped dashboard\nSELECT 'a'::XAXIS, 1::BARCHART, 'One'::TITLE;";
const browser = await chromium.launch();

async function open(query = "", opts = {}, init) {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, ...opts });
  if (init) await ctx.addInitScript(init);
  const page = await ctx.newPage();
  page.setDefaultTimeout(15000);
  page.errs = [];
  page.on("pageerror", (e) => page.errs.push(String(e)));
  await page.goto(base + query);
  await page.waitForFunction(() => document.querySelector(".dash .panel") && !document.body.classList.contains("loading"), null, { timeout: 60000 });
  return page;
}
const explored = (page, view) =>
  page
    .waitForFunction((v) => document.body.classList.contains("mode-explore") && document.querySelector(".cat-table.active")?.dataset.fq.includes(`"${v}"`) && document.querySelector(".xp-card"), view, { timeout: 30000 })
    .then(() => true, () => false);
// a real DataTransfer, dispatched on `target` (Playwright has no file drag)
const drag = (page, type, target, name, text) =>
  page.evaluate(
    ([type, target, name, text]) => {
      const dt = new DataTransfer();
      dt.items.add(new File([text], name));
      document.querySelector(target).dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: dt }));
    },
    [type, target, name, text]
  );
const dropping = (page) => page.evaluate(() => document.body.classList.contains("file-dropping"));

await Promise.all([
  (async () => {
    const page = await open();
    check((await page.inputValue("#dash-name")) === "How are sales doing this period against the last?", "a first visit opens the sales example");
    check(await page.isVisible("#own-data"), "the bar is there on an example");
    // #1592
    const tell = new URL(await page.getAttribute("#side-feedback", "href"));
    check(await page.isVisible("#side-feedback"), "the sidebar has a feedback link");
    check([...tell.searchParams.keys()].join() === "template,version" && tell.searchParams.get("version").startsWith("v"), "…which carries the version and nothing else");
    const [chooser] = await Promise.all([page.waitForEvent("filechooser"), page.click("#own-data-open")]);
    await chooser.setFiles({ name: "shop.csv", mimeType: "text/csv", buffer: Buffer.from(CSV) });
    // (the example has a table `shop`: the file takes the next free name)
    check(await explored(page, "shop_2"), "a picked CSV opens in Explore data, beside a table of its name");
    check(!(await page.isVisible("#own-data")), "no bar over Explore data");
    check(await page.isVisible("button:has-text('New dashboard from this table')"), "…which offers a dashboard from it");
    check(!page.errs.length, `no page errors ${page.errs.join(" | ")}`);
  })(),
  (async () => {
    const page = await open();
    await drag(page, "dragover", ".dash", "north.csv", CSV);
    check(await dropping(page), "a file dragged over the page shows where it goes");
    await drag(page, "drop", ".dash", "north.csv", CSV);
    check(!(await dropping(page)), "…and the hint goes with the drop");
    check(await explored(page, "north"), "a CSV dropped on the dashboard opens in Explore data");
    await drag(page, "drop", "#sidebar", "south.csv", CSV);
    check(await explored(page, "south"), "…and one dropped on the sidebar");
    await drag(page, "drop", "#explore-main", "saved.sql", SQL);
    const saved = await page.waitForFunction(() => [...document.querySelectorAll(".side-item")].some((e) => /Dropped dashboard/.test(e.textContent)), null, { timeout: 15000 }).then(() => true, () => false);
    check(saved, "a dropped .sql is imported");
    // (the examples fold away once you have a dashboard of your own)
    await page.evaluate(() => document.querySelector('.side-item[data-key="ex:where-do-our-sessions-come-from"]').click());
    await page.waitForFunction(() => document.getElementById("dash-name").value === "Where do our sessions come from?");
    check(!(await page.isVisible("#own-data")), "no bar once a dashboard is saved");
    check(!page.errs.length, `no page errors ${page.errs.join(" | ")}`);
  })(),
  (async () => {
    const page = await open("", { viewport: { width: 390, height: 844 } });
    check(await page.isVisible("#own-data-open"), "phone: the bar is there");
    check(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), "phone: nothing scrolls sideways");
    await page.click("#own-data-close");
    check(!(await page.isVisible("#own-data")), "closing it hides it");
    await page.reload();
    await page.waitForFunction(() => document.querySelector(".dash .panel") && !document.body.classList.contains("loading"), null, { timeout: 60000 });
    check(!(await page.isVisible("#own-data")), "…for good");
  })(),
  // #1589: ☰ on a phone puts the focus in the drawer, Esc back on ☰
  ...["reduce", "no-preference"].map(async (reducedMotion) => {
    const page = await open("", { viewport: { width: 390, height: 844 }, reducedMotion });
    const focused = (id) => page.waitForFunction((id) => document.activeElement?.id === id, id, { timeout: 3000 }).then(() => true, () => false);
    await page.click("#side-toggle");
    check(await focused("side-new"), `phone, motion ${reducedMotion}: ☰ moves the focus into the drawer`);
    await page.keyboard.press("Escape");
    check(await focused("side-toggle"), "…and Esc back");
  }),
  (async () => {
    const page = await open("?embed=1&dashboard=where-do-our-sessions-come-from");
    check(!(await page.isVisible("#own-data")), "an embed has no bar");
    await drag(page, "dragover", ".dash", "x.csv", CSV);
    check(!(await dropping(page)), "…and takes no files");
  })(),
]);
await browser.close();
console.log(failed ? `\n${failed} failure(s)` : "\nown-data e2e passed");
process.exit(failed ? 1 : 0);
