// The whole way of a dashboard through flAPI into an MCP host (#1580): a real
// flAPI, the real anofox_visualization extension, the real renderer bundle, and
// Chromium as the host, which frames the page as MCP hosts do (sandboxed, with
// the content security policy that flAPI asks for).
//
//   node scripts/flapi-e2e.mjs --flapi <binary> --extension <anofox_visualization.duckdb_extension>
//        --bundle <anofox-visualization-flapi-….tar.gz> [--svg draws|refuses] [--shots <dir>]
//
// `--svg draws` needs the C++ build for flAPI's DuckDB and a flAPI that sends
// the view's `redact` list. `--svg refuses`: one of them is missing (the C-API
// toolkit has no SVG function), and there is no picture.
import { execFileSync, spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import { createRequire } from "node:module";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const arg = (name, or) => {
  const at = process.argv.indexOf("--" + name);
  if (at > 0) return process.argv[at + 1];
  if (or === undefined) throw new Error(`--${name} is missing`);
  return or;
};
const flapiBin = path.resolve(arg("flapi"));
const extension = path.resolve(arg("extension"));
const bundle = path.resolve(arg("bundle"));
const svgDraws = arg("svg", "draws") === "draws";
const shots = arg("shots", "");
const { chromium } = createRequire(path.join(root, "tests/web/"))("playwright");

const PORT = 18931;
const FLAPI = `http://127.0.0.1:${PORT}`;
const HOST_PORT = 18932;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

let failures = 0;
function check(ok, what, info = "") {
  console.log(`${ok ? "ok  " : "FAIL"} ${what}${!ok && info !== "" ? `\n     ${String(info).slice(-1500)}` : ""}`);
  if (!ok) failures++;
}

// ---- the project ------------------------------------------------------------
// Nothing with a marker may reach a viewer: not the SQL, not a path, not the
// column that is redacted.
const PROBE = `
-- @title Probe
-- @param tenant [acme, globex] = acme
CREATE TABLE marker_table AS SELECT * FROM (VALUES
  ('north', 9007199254740991::BIGINT, 12.50::DECIMAL(18,2), DATE '2026-03-01', NULL::INTEGER, 'marker_secret_1'),
  ('south', 5::BIGINT, 0.25::DECIMAL(18,2), DATE '2026-03-02', 7, 'marker_secret_2')) t(area, big, dec, day, maybe, secret);
SELECT v AS mode ::BUTTONS FROM (VALUES ('one'), ('two')) t(v);
-- @name bars
SELECT area::XAXIS, dec::BARCHART, 'Bars for ' || getvariable('mode') || ' of ' || getvariable('tenant')::TITLE FROM marker_table;
-- @name values
SELECT area AS "Area" ::TABLE, big AS "Big", day AS "Day", maybe AS "Maybe", secret FROM marker_table ORDER BY area;
-- @name broken
SELECT area::XAXIS, amount::BARCHART, 'Broken'::TITLE FROM read_csv('/marker/path.csv');
-- @name secrets
SELECT secret::XAXIS, dec::BARCHART, 'By secret'::TITLE FROM marker_table;
`;
const SLOW = `
-- @name slow
SELECT a.i % 3 ::XAXIS, sum(sqrt(a.i * b.i))::BARCHART FROM range(10000000) a(i), range(10000000) b(i) GROUP BY 1;
`;
const dir = fs.mkdtempSync(path.join(os.tmpdir(), "flapi-e2e-"));
const carrier = fs.readFileSync(path.join(root, "tests/fixtures/flapi/carrier-decision.sql"), "utf8");

function project(name, dashboards) {
  const at = path.join(dir, name);
  fs.mkdirSync(path.join(at, "dashboards"), { recursive: true });
  fs.mkdirSync(path.join(at, "sqls"));
  for (const [id, { sql, yaml = "" }] of Object.entries(dashboards)) {
    fs.writeFileSync(path.join(at, "dashboards", `${id}.sql`), sql);
    fs.writeFileSync(path.join(at, "dashboards", `${id}.yaml`), `dashboard:\n  id: ${id}\n  source: ${id}.sql\n  connection: [demo]\n${yaml}`);
  }
  fs.writeFileSync(
    path.join(at, "flapi.yaml"),
    `project-name: e2e
project-description: anofox dashboards in an MCP host
http-port: ${PORT}
template:
  path: ./sqls
dashboards:
  ui-assets-dir: ${path.join(dir, "ui-assets")}
connections:
  demo:
    init: |
      LOAD '${extension}';
    properties:
      path: ':memory:'
mcp:
  enabled: true
`
  );
  return at;
}
const env = { ...process.env, DATAZOO_DISABLE_TELEMETRY: "1" };
const validate = (cwd) => {
  const r = spawnSync(flapiBin, ["--config", "flapi.yaml", "--validate-config"], { cwd, env, encoding: "utf8", timeout: 60000 });
  return { code: r.status, text: r.stdout + r.stderr };
};

// ---- flAPI as an MCP client sees it -----------------------------------------
let session;
async function rpc(method, params) {
  const headers = { "Content-Type": "application/json", ...(session ? { "Mcp-Session-Id": session } : {}) };
  const r = await fetch(`${FLAPI}/mcp/jsonrpc`, { method: "POST", headers, body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }) });
  session ||= r.headers.get("mcp-session-id");
  return r.json();
}

// ---- the host: one page with the app in a sandboxed frame ----------------------
async function open(browser, id, { wasm = true } = {}) {
  const item = (await rpc("resources/read", { uri: `ui://flapi/dashboards/${id}` })).result.contents[0];
  const from = item._meta.ui.csp.resourceDomains.join(" ");
  const to = item._meta.ui.csp.connectDomains.join(" ");
  const policy = `default-src 'none'; script-src 'unsafe-inline' ${wasm ? "'wasm-unsafe-eval'" : ""} ${from}; style-src 'unsafe-inline' ${from}; img-src data: ${from}; font-src ${from}; connect-src ${to}; base-uri 'none'`;
  const page = await browser.newPage({ viewport: { width: 1100, height: 1400 } });
  const app = { page, id, errors: [], calls: [], contexts: [], seen: [item.text], delay: null };
  page.on("console", (m) => m.type() === "error" && app.errors.push(m.text()));
  page.on("pageerror", (e) => app.errors.push(`pageerror ${e}`));
  page.on("requestfailed", (r) => app.errors.push(`failed ${r.url()}`));
  page.on("response", (r) => r.status() >= 400 && app.errors.push(`${r.status()} ${r.url()}`));
  await page.exposeFunction("hostRpc", async (m) => {
    if (m.method === "ui/update-model-context") app.contexts.push(m.params);
    if (m.method !== "tools/call") return { result: {} };
    app.calls.push(m.params);
    const answer = await rpc("tools/call", m.params);
    app.seen.push(JSON.stringify(answer));
    if (app.delay) await app.delay(m.params);
    return answer;
  });
  await page.goto(`http://127.0.0.1:${HOST_PORT}/`);
  await page.evaluate(
    ({ html, policy }) => {
      const f = (window.frame = document.createElement("iframe"));
      f.setAttribute("sandbox", "allow-scripts");
      f.style.cssText = "width:1080px;height:1380px;border:0";
      addEventListener("message", async (e) => {
        if (e.source !== f.contentWindow) return;
        const r = await hostRpc(e.data);
        if (e.data.id) f.contentWindow.postMessage({ jsonrpc: "2.0", id: e.data.id, result: r.result, error: r.error }, "*");
      });
      f.srcdoc = html.replace("<head>", `<head><meta http-equiv="Content-Security-Policy" content="${policy}">`);
      document.body.append(f);
    },
    { html: item.text, policy }
  );
  app.frame = () => page.frames()[1];
  app.text = () => app.frame().evaluate(() => document.body.innerText + [...document.querySelectorAll("svg text")].map((t) => t.textContent).join("\n"));
  app.shows = async (what, ms = 10000) => {
    for (const end = Date.now() + ms; Date.now() < end; await sleep(50)) {
      const text = await app.text().catch(() => "");
      // (CSS shows some labels in capitals)
      if (what instanceof RegExp ? what.test(text) : text.toLowerCase().includes(what.toLowerCase())) return true;
    }
    return false;
  };
  app.expect = async (what, name = `shows ${what}`) => {
    const ok = await app.shows(what);
    check(ok, `${id}: ${name}`, ok ? "" : await app.text().catch(String));
    return ok;
  };
  // the model calls set_dashboard_view; the host hands the result to the app
  app.chat = async (view) => {
    const r = await rpc("tools/call", { name: "set_dashboard_view", arguments: { dashboard: id, view } });
    if (!r.result?.structuredContent) throw new Error(JSON.stringify(r));
    await page.evaluate((sc) => frame.contentWindow.postMessage({ jsonrpc: "2.0", method: "ui/notifications/tool-result", params: { structuredContent: sc } }, "*"), r.result.structuredContent);
  };
  app.click = (text) => app.frame().getByText(text, { exact: true }).first().click({ timeout: 5000 });
  app.shot = (name) => shots && page.screenshot({ path: path.join(shots, `${name}.png`) });
  app.clean = () => check(app.errors.length === 0, `${id}: no console, network or policy error`, [...new Set(app.errors)].join("\n     "));
  return app;
}
const panelCalls = (app, from = 0) => app.calls.slice(from).filter((c) => c.name === "dashboard_panel");

// ---- the checks -----------------------------------------------------------------
async function carrierDecision(browser) {
  const app = await open(browser, "carrier-decision");
  // one title of a chart or table, and one value, of every tab
  const tabs = {
    Decision: ["EU0002 carries 87 % of the saving", "Complaints checked against SAP"],
    Complaints: ["23 of 40 complaints are the carrier's fault", "All 40 complaints", "INC0001"],
    Carriers: ["Łyczek is late on four of ten loads, month after month", "What each carrier costs, last 12 weeks", "Röhricht"],
    Forecast: [/Route EU0002: \d+ deliveries in the next 13 weeks/, "The forecast beats the 13-week mean on every route"],
    "Next quarter": ["Kašpar takes 23 deliveries a week; Röhricht has no room left", "The 18 flows to move, by saving"],
    "This week's truck": ["Goods value on the truck", "Penalties avoided"],
  };
  for (const [tab, texts] of Object.entries(tabs)) {
    if (tab !== "Decision") await app.click(tab);
    for (const t of texts) await app.expect(t, `tab “${tab}” shows ${t}`);
    await app.shot(`tab-${Object.keys(tabs).indexOf(tab) + 1}`);
  }

  // a button: 4 deliveries avoid penalties, all 12 fill the truck equally
  const deliveries = async () => (await app.text()).match(/(\d+)\s*Deliveries, of 12 open/i)?.[1];
  check((await deliveries()) === "4", "strategy “Avoid penalties” takes 4 deliveries", await deliveries());
  await app.click("Equal fill");
  for (let i = 0; i < 100 && (await deliveries()) !== "12"; i++) await sleep(50);
  check((await deliveries()) === "12", "strategy “Equal fill” takes all 12", await deliveries());
  const told = () => app.contexts.at(-1)?.view;
  const right = () => told()?.vars.strategy === "equal fill" && told().tab === "this-week-s-truck";
  for (let i = 0; i < 100 && !right(); i++) await sleep(50);
  check(right(), "the chat knows the tab and the strategy", JSON.stringify(told()));

  // a click on a bar filters the table below it
  await app.click("Complaints");
  await app.expect("All 40 complaints", "back on the complaints");
  await app.frame().evaluate(() => {
    const bar = [...document.querySelectorAll(".dash svg [data-x]")].find((m) => m.dataset.x === "on time per SAP");
    const { x, y } = bar.getBoundingClientRect();
    bar.dispatchEvent(new MouseEvent("click", { bubbles: true, clientX: x + 3, clientY: y + 3 }));
  });
  await app.expect("Complaints: disproved", "a click on a finding lists its complaints");

  // the chat moves the page, and every panel is asked for once
  const before = app.calls.length;
  await app.chat({ tab: "forecast", vars: { route: "DE0001" } });
  await app.expect(/Route DE0001: \d+ deliveries/, "the chat opens the forecast of DE0001");
  await sleep(500);
  const asked = panelCalls(app, before).map((c) => JSON.stringify(c.arguments));
  check(new Set(asked).size === asked.length, "no panel is asked for twice", asked.join("\n     "));

  // a late answer to the view before doesn't overwrite the newer one
  app.delay = (p) => (p.arguments.view?.vars.route === "EU0003" ? sleep(1500) : null);
  await app.chat({ tab: "forecast", vars: { route: "EU0003" } });
  await sleep(200);
  await app.chat({ tab: "forecast", vars: { route: "EU0002" } });
  await app.expect(/Route EU0002: \d+ deliveries/, "the newer view is shown");
  await sleep(2000);
  check(/Route EU0002: \d+/.test(await app.text()) && !/Route EU0003: \d+/.test(await app.text()), "a late answer is dropped");
  app.clean();
  await app.page.close();
}

async function probe(browser) {
  const app = await open(browser, "probe");
  await app.expect("Bars for one of acme", "a title from an input and a @param");
  const text = await app.text();
  // (beyond 2^53 a host's JSON.parse rounds the number before the page sees it)
  check(/9.?007.?199.?254.?740.?991/.test(text), "probe: a 16-digit number keeps its digits", text);
  check(/2026-03-01|Mar 1, 2026|1 Mar 2026|01\/03\/2026|3\/1\/2026/.test(text), "probe: a date is a date", text);
  check(!/undefined|\bNaN\b|\[object/.test(text), "probe: NULL is empty", text);
  await app.click("two");
  await app.expect("Bars for two of acme", "the other panels work beside a broken one");
  await app.chat({ tab: "main", vars: { tenant: "globex", mode: "two" } });
  await app.expect("Bars for two of globex", "the chat changes a @param, which has no input");
  await app.shot("probe");
  leaks(app, await app.frame().evaluate(() => document.documentElement.outerHTML));
  // (the broken panel's error is flAPI's answer, not a failed request)
  app.clean();
  await app.page.close();
}

function leaks(app, html) {
  const all = [...app.seen, html, JSON.stringify(app.contexts)];
  for (const marker of ["marker_table", "marker_secret", "/marker/path"]) {
    const hit = all.find((t) => t.includes(marker));
    const at = hit?.indexOf(marker) ?? 0;
    check(!hit, `${app.id}: no ${marker} reaches the viewer`, hit?.slice(Math.max(0, at - 200), at + 200));
  }
}

async function fallback(browser) {
  for (const id of ["carrier-decision", "probe"]) {
    const app = await open(browser, id, { wasm: false });
    if (!svgDraws) {
      check(await app.shows(/Decision|main|Probe/i), `${id}: fallback controls are there`);
      await sleep(500);
      check(!(await app.frame().evaluate(() => !!document.querySelector("#flapi-fallback-svg svg"))), `${id}: no picture without the SVG function and the redaction list`);
    } else if (id === "probe") {
      await app.expect("Bars for one of acme", "the picture has the chart");
      await app.expect("not shown to you", "the redacted column's chart is hidden");
      await app.expect("could not be loaded", "the broken panel says so");
      const cards = (await app.frame().evaluate(() => document.querySelector("#flapi-fallback-svg").textContent)).split("not shown to you").length - 1;
      check(cards === 1, "probe: one card for the one hidden chart", cards);
    } else {
      await app.expect("EU0002 carries 87 % of the saving", "the picture has the tab's charts");
      await app.frame().locator("button[data-tab-id=forecast]").click();
      await app.frame().locator("select[data-var-name=route]").selectOption("DE0001");
      await app.expect(/Route DE0001: \d+ deliveries/, "the picture follows the controls");
    }
    const room = await app.frame().evaluate(() => [document.documentElement.scrollWidth, innerWidth]);
    check(room[0] <= room[1], `${id}: the fallback fits its frame`, room.join(" > "));
    check(await app.frame().evaluate(() => !document.querySelector(".dash")), `${id}: the bundle leaves flAPI's fallback alone`);
    await app.shot(`fallback-${id}`);
    leaks(app, await app.frame().evaluate(() => document.documentElement.outerHTML));
    await app.page.close();
  }
}

// The picture's queries run on connections of the extension's own: viewers
// don't see each other's choices, and flAPI's timeout reaches them.
async function pictures() {
  const draw = (dashboard, view) => rpc("tools/call", { name: "render_dashboard_view", arguments: { dashboard, view } });
  const routes = ["EU0002", "DE0001", "EU0003", "DE0001", "EU0002", "EU0003", "EU0002", "DE0001"];
  const drawn = await Promise.all(routes.map((route) => draw("carrier-decision", { tab: "forecast", vars: { route } })));
  const wrong = drawn.map((r, i) => [routes[i], r.result?.structuredContent?.svg?.match(/Route (\w+):/)?.[1] ?? JSON.stringify(r).slice(0, 300)]).filter(([a, b]) => a !== b);
  check(wrong.length === 0, "eight pictures at once show each viewer's own route", wrong.join("\n     "));

  const from = Date.now();
  const slow = JSON.stringify(await draw("slow", { tab: "main" }));
  const took = Date.now() - from;
  check(/timed out/i.test(slow) && took < 8000, "flAPI's timeout stops a slow picture", `${took} ms ${slow}`);
  const after = await draw("carrier-decision", { tab: "forecast", vars: { route: "DE0001" } });
  check(after.result?.structuredContent?.svg?.includes("Route DE0001"), "and the next one is drawn", JSON.stringify(after));
}

let flapi, browser, host;
let log = "";
try {
  fs.mkdirSync(path.join(dir, "ui-assets"));
  execFileSync("tar", ["-xzf", bundle, "--strip-components=1", "-C", path.join(dir, "ui-assets")]);
  if (shots) fs.mkdirSync(shots, { recursive: true });
  const good = project("good", { "carrier-decision": { sql: carrier }, probe: { sql: PROBE, yaml: "  redact-columns: [secret]\n" }, slow: { sql: SLOW, yaml: "  timeout-s: 1\n" } });
  const ok = validate(good);
  check(ok.code === 0, "flapi --validate-config accepts the dashboards", ok.text);
  const values = "FROM (VALUES ('EU0002'), ('DE0001'), ('EU0003')) t(route)";
  if (!carrier.includes(values)) throw new Error("the fixture's route input has changed");
  const bad = validate(project("bad", { "carrier-decision": { sql: carrier.replace(values, "FROM volume_check") } }));
  check(bad.code !== 0 && /route/.test(bad.text), "… and refuses an input with options from data, by name", bad.text);

  flapi = spawn(flapiBin, ["--config", "flapi.yaml"], { cwd: good, env });
  flapi.stdout.on("data", (d) => (log += d));
  flapi.stderr.on("data", (d) => (log += d));
  for (let up = false, i = 0; !up; i++) {
    if (i > 300 || flapi.exitCode !== null) throw new Error("flAPI did not start");
    up = await fetch(`${FLAPI}/health/live`).then((r) => r.ok, () => false);
    if (!up) await sleep(100);
  }
  const ui = { mimeTypes: ["text/html;profile=mcp-app"] };
  await rpc("initialize", { protocolVersion: "2025-11-25", capabilities: { extensions: { "io.modelcontextprotocol/ui": ui } }, clientInfo: { name: "e2e", version: "1" } });
  host = http.createServer((_, res) => res.setHeader("Content-Type", "text/html").end("<body style='margin:0'></body>")).listen(HOST_PORT, "127.0.0.1");
  browser = await chromium.launch(process.env.CHROME ? { executablePath: process.env.CHROME } : {});
  await Promise.all([carrierDecision(browser), probe(browser), fallback(browser)]);
  if (svgDraws) await pictures();
} catch (e) {
  check(false, "the run", `${e.stack}\n${log.slice(-3000)}`);
} finally {
  await browser?.close();
  host?.close();
  flapi?.kill();
  fs.rmSync(dir, { recursive: true, force: true });
}
console.log(failures ? `${failures} failed` : "flapi-e2e: ok");
process.exit(failures ? 1 : 0);
