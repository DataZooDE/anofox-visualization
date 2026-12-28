// #1620: a download from outside that is never answered. Google Fonts must not
// hold the page back at all; without a part of DuckDB-Wasm the page says what
// it is waiting for and where from, and offers to try again — which works once
// the download is answered. The note also goes away by itself when the answer
// is only late. All cases run at the same time (the note comes after 15 s).
//
//   NODE_PATH=<dir with playwright>/node_modules node scripts/boot-stall-e2e.mjs \
//       [--url http://127.0.0.1:8947/]
import { createRequire } from "module";

const { chromium } = createRequire(import.meta.url)("playwright");
const at = process.argv.indexOf("--url");
const base = at > 0 ? process.argv[at + 1] : "http://127.0.0.1:8947/";
const browser = await chromium.launch();
const READY = () => /\d+ panels?/.test(document.getElementById("status")?.textContent || "") && !document.body.classList.contains("loading");

// one browser context per case; `held` collects the routes left unanswered
async function open(pattern, { fail = false } = {}) {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  const held = [];
  let holding = true;
  await ctx.route(pattern, (r) => (!holding ? r.continue() : fail ? r.abort() : void held.push(r)));
  const page = await ctx.newPage();
  await page.goto(base, { waitUntil: "commit" });
  const release = async () => {
    holding = false;
    await Promise.all(held.splice(0).map((r) => r.continue().catch(() => {})));
  };
  return { ctx, page, held, release, stop: () => (holding = false) };
}
const ready = (page) => page.waitForFunction(READY, null, { timeout: 120000 });
const noteOf = async (page, timeout = 40000) => {
  await page.waitForSelector("#boot-wait button", { state: "visible", timeout });
  return page.textContent("#boot-wait");
};
const must = (cond, msg) => {
  if (!cond) throw new Error(msg);
};
const STALLED = "Still loading the database engine (DuckDB) from cdn.jsdelivr.net.";

const cases = {
  "the fonts' stylesheet stalls: the dashboard shows": async () => {
    const c = await open(/fonts\.googleapis\.com/);
    await ready(c.page);
    must(c.held.length > 0, "the stylesheet was never asked for");
    must(!(await c.page.$("#boot-wait")), "a note although the page is ready");
    return c;
  },
  "nothing stalls: the web font is applied": async () => {
    const c = await open(/nothing\.invalid/);
    await ready(c.page);
    await c.page.waitForFunction(() => [...document.styleSheets].some((s) => (s.href || "").includes("fonts.googleapis.com")), null, { timeout: 30000 });
    return c;
  },
  "DuckDB's module stalls: a note, and Try again works": async () => {
    const c = await open(/duckdb-wasm@[^/]+\/\+esm/);
    const t = await noteOf(c.page);
    must(t.startsWith(STALLED), `the note says: ${t}`);
    c.stop();
    await c.page.click("#boot-wait button");
    await ready(c.page);
    must(!(await c.page.$("#boot-wait")), "the note is still there");
    return c;
  },
  "a module DuckDB imports stalls: a note": async () => {
    const c = await open(/apache-arrow@/);
    const t = await noteOf(c.page);
    must(t.startsWith(STALLED), `the note says: ${t}`);
    return c;
  },
  "DuckDB's worker is late: the note goes away by itself": async () => {
    const c = await open(/duckdb-browser-[a-z]+\.worker\.js/);
    const t = await noteOf(c.page);
    must(t.startsWith(STALLED), `the note says: ${t}`);
    must(c.held.length > 0, "the worker was never asked for");
    await c.release();
    await ready(c.page);
    must(!(await c.page.$("#boot-wait")), "the note is still there");
    return c;
  },
  "DuckDB's module fails: the note comes at once": async () => {
    const c = await open(/duckdb-wasm@[^/]+\/\+esm/, { fail: true });
    const t = await noteOf(c.page, 12000);
    must(t.startsWith("Could not load the database engine (DuckDB) from cdn.jsdelivr.net."), `the note says: ${t}`);
    return c;
  },
};
await Promise.all(
  Object.entries(cases).map(async ([name, run]) => {
    try {
      const c = await run();
      console.log("ok   " + name);
      if (process.env.SHOTS) await c.page.screenshot({ path: `${process.env.SHOTS}/${name.replace(/\W+/g, "-")}.png`, timeout: 10000 }).catch((e) => console.log(String(e).split("\n")[0]));
    } catch (e) {
      console.error(`FAIL: ${name}: ${String(e).split("\n")[0]}`);
      process.exitCode = 1;
    }
  })
);
await browser.close();
