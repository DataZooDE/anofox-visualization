// #1391 (5): an upgrade keeps what a locked server stored. The previous
// release serves three dashboards with recorded answers (options.state,
// ::SUBMIT), saved views (options.views), notes (options.notes) and saved
// rows (options.writeback, ::SAVE); a viewer writes one of each. Then this build starts on the same files and the same
// dashboards: the views, notes and answers read back, new writes append to
// the same files, and the dashboards still draw.
//
//   node scripts/upgrade-served-e2e.mjs --old-ext <previous release's .duckdb_extension> \
//       --ext <this build's anofox_visualization.duckdb_extension> [--port 8975] [--duckdb duckdb]
//
// The previous release's extension: e.g.
//   gh release download <tag> -p 'anofox_visualization.*linux_amd64.duckdb_extension'
import { spawn } from "child_process";
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, rmSync, existsSync } from "fs";
import path from "path";
import crypto from "crypto";

const arg = (k, d) => {
  const i = process.argv.indexOf(k);
  return i > 0 ? process.argv[i + 1] : d;
};
// absolute: LOAD reads a bare name as an extension to install
const oldExt = arg("--old-ext", "") && path.resolve(arg("--old-ext", ""));
const newExt = arg("--ext", "") && path.resolve(arg("--ext", ""));
const port = Number(arg("--port", "8975"));
const duckdb = arg("--duckdb", "duckdb");
for (const e of [oldExt, newExt]) {
  if (!e || !existsSync(e)) {
    console.error("usage: upgrade-served-e2e.mjs --old-ext <previous release's extension> --ext <this build's extension>");
    process.exit(2);
  }
}
let bad = 0;
const check = (ok, m) => (ok ? console.log("ok   " + m) : (bad++, console.error("FAIL " + m)));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const sqlStr = (s) => `'${s.replace(/'/g, "''")}'`;
const env = { ...process.env, DATAZOO_DISABLE_TELEMETRY: "1" };

const W = mkdtempSync(path.join(path.dirname(path.resolve(newExt)), "upgrade-served-e2e-"));
const dashDir = path.join(W, "dash");
mkdirSync(dashDir, { recursive: true });
writeFileSync(
  path.join(dashDir, "sales.sql"),
  `-- @title Sales
SELECT d ::XAXIS, units ::LINECHART, 'Units' ::TITLE FROM sales ORDER BY d;
`
);
writeFileSync(
  path.join(dashDir, "quiz.sql"),
  `-- @title Quiz
SELECT q1 ::BUTTONS FROM (VALUES ('A'), ('B'), ('C')) t(q1);
SELECT 'Check my answer' AS quiz_1 ::SUBMIT, 'q1' AS r ::SUBMIT_VARS;
SELECT count(*) AS n ::METRIC FROM viewer_state;
`
);
writeFileSync(
  path.join(dashDir, "plan.sql"),
  `-- @title Plan
SELECT field AS lt ::FORM, type, value FROM (VALUES ('lead_time', 'number', '5')) v(field, type, value);
SELECT 'Save parameters' ::SAVE, 'lt' ::SAVE_FORM, 'plan_params' ::SAVE_TABLES;
SELECT string_agg(id || '=' || lead_time, ',' ORDER BY id) AS p ::TEXT_SMALL FROM plan_params;
`
);
const SETUP = `CREATE TABLE sales AS SELECT DATE '2026-02-01' + i::INTEGER AS d, (3 + i % 4)::DOUBLE AS units FROM range(7) t(i);
CREATE TABLE plan_params AS SELECT * FROM (VALUES ('sup', 7.0), ('wh', 3.0)) v(id, lead_time);`;
const sec = crypto.randomBytes(24).toString("hex");
const files = {
  state: path.join(W, "state.jsonl"),
  views: path.join(W, "views.jsonl"),
  notes: path.join(W, "notes.jsonl"),
  writeback: path.join(W, "changes.jsonl"),
};
const opts = {
  auth: { mode: "proxy", shared_secret: sec, trusted_proxies: ["127.0.0.1"] },
  policy: "none",
  state: { path: files.state, dashboards: ["quiz"] },
  views: { path: files.views },
  notes: { path: files.notes, dashboards: ["sales"], writers: { users: ["alice"] } },
  writeback: {
    path: files.writeback,
    dashboards: ["plan"],
    writers: { users: ["alice"] },
    tables: { plan_params: { key: ["id"], columns: { id: "VARCHAR", lead_time: "DOUBLE" } } },
  },
};

async function serve(ext) {
  const p = spawn(duckdb, ["-unsigned", "-batch", ":memory:"], { stdio: ["pipe", "pipe", "pipe"], env });
  let log = "";
  p.stdout.on("data", (d) => (log += d));
  p.stderr.on("data", (d) => (log += d));
  p.stdin.write(`LOAD ${sqlStr(ext)};\n${SETUP}\nSELECT anofox_serve_dashboards(${sqlStr(dashDir)}, ${port}, ${sqlStr(JSON.stringify(opts))});\n`);
  for (let i = 0; i < 150; i++) {
    try {
      if ((await fetch(`http://127.0.0.1:${port}/healthz`)).ok) return { proc: p, log: () => log };
    } catch (_) {}
    if (p.exitCode != null) break;
    await sleep(100);
  }
  p.kill();
  throw new Error(`the server (${path.basename(ext)}) did not start:\n${log}`);
}
async function stop(s) {
  s.proc.stdin.end();
  s.proc.kill(); // our own child (pid known), never by name
  for (let i = 0; i < 50 && s.proc.exitCode == null && s.proc.signalCode == null; i++) await sleep(100);
}
const BASE = `http://127.0.0.1:${port}`;
// A request as `user` through the trusted proxy; writes carry the page's
// same-origin headers.
async function api(user, method, p, body, extra = {}) {
  const headers = { "X-Anofox-Proxy-Secret": sec, "X-Forwarded-User": user, ...extra };
  if (body !== undefined) Object.assign(headers, { "Content-Type": "application/json", Origin: BASE });
  const r = await fetch(BASE + p, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
  const text = await r.text();
  let json = null;
  try {
    json = JSON.parse(text);
  } catch (_) {}
  return { status: r.status, text, json };
}
const answers = async (user) => (await api(user, "POST", "/api/panel", { dashboard: "quiz", panel: 2, vars: {} })).json?.[0]?.c0;
const submit = (user, q1, id) =>
  api(user, "POST", "/api/submit", { dashboard: "quiz", panel: 1, id, vars: { q1 } }, { "X-Anofox-Submit": "1" });
const views = async (user) => (await api(user, "GET", "/api/views?dashboard=sales")).json?.views ?? null;
const notes = async (user) => (await api(user, "GET", "/api/notes?dashboard=sales")).json?.notes ?? null;
const save = (key, lead_time, id) =>
  api("alice", "POST", "/api/save", { dashboard: "plan", panel: 1, vars: {}, form: { lead_time }, key, base: 0, id }, { "X-Anofox-Submit": "1" });
const params = async () => (await api("alice", "POST", "/api/panel", { dashboard: "plan", panel: 2, vars: {} })).json?.[0]?.c0;
const lines = (f) => (existsSync(f) ? readFileSync(f, "utf8").split("\n").filter(Boolean).length : 0);

try {
  // 1. the previous release: one answer, one view, one note
  let s = await serve(oldExt);
  let r = await submit("alice", "B", "a1");
  check(r.status >= 200 && r.status < 300, `old: an answer is recorded (${r.status} ${r.text.slice(0, 120)})`);
  r = await api("alice", "POST", "/api/views", { dashboard: "sales", name: "First week", query: "tab=units" }, { "X-Anofox-Views": "1" });
  check(r.status === 201, `old: a view is saved (${r.status} ${r.text.slice(0, 120)})`);
  r = await api("alice", "POST", "/api/notes", { dashboard: "sales", panel: 0, x: "2026-02-03", text: "Promo starts" }, { "X-Anofox-Notes": "1" });
  check(r.status === 201, `old: a note is written (${r.status} ${r.text.slice(0, 120)})`);
  check(Number(await answers("alice")) === 1, "old: the dashboard reads the answer back");
  r = await save("sup", 4, "b1");
  check(r.status === 201 && (await params()) === "sup=4.0,wh=3.0", `old: a saved row shows over the base (${r.status} ${await params()})`);
  await stop(s);
  const before = Object.fromEntries(Object.entries(files).map(([k, f]) => [k, lines(f)]));

  // 2. this build on the same files
  s = await serve(newExt);
  check(Number(await answers("alice")) === 1, "new: the old answer is still there");
  const v = await views("alice");
  check(v && v.length === 1 && v[0].name === "First week" && v[0].query === "tab=units", `new: the old view reads back (${JSON.stringify(v)})`);
  const n = await notes("alice");
  check(n && n.length === 1 && n[0].text === "Promo starts" && n[0].x === "2026-02-03", `new: the old note reads back (${JSON.stringify(n)})`);
  check((await views("bob"))?.length === 0, "new: another viewer still sees none of alice's views");
  check((await params()) === "sup=4.0,wh=3.0", `new: the old saved row still shows (${await params()})`);
  // new writes go on in the same files
  r = await submit("alice", "C", "a2");
  check(r.status >= 200 && r.status < 300 && Number(await answers("alice")) === 2, `new: a new answer appends (${r.status})`);
  r = await api("alice", "POST", "/api/views", { dashboard: "sales", name: "Second", query: "tab=units" }, { "X-Anofox-Views": "1" });
  check(r.status === 201 && (await views("alice"))?.length === 2, `new: a new view is saved beside the old one (${r.status})`);
  r = await api("alice", "POST", "/api/notes", { dashboard: "sales", panel: 0, x: "2026-02-05", text: "Promo ends" }, { "X-Anofox-Notes": "1" });
  check(r.status === 201 && (await notes("alice"))?.length === 2, `new: a new note is written beside the old one (${r.status})`);
  r = await save("wh", 9, "b2");
  check(r.status === 201 && (await params()) === "sup=4.0,wh=9.0", `new: a new save merges beside the old one (${r.status} ${await params()})`);
  for (const [k, f] of Object.entries(files)) check(lines(f) > before[k], `new: ${k} appends to the old file (${before[k]} → ${lines(f)} lines)`);
  // the dashboards still draw
  for (const [d, p] of [["sales", 0], ["quiz", 0]]) {
    r = await api("alice", "POST", "/api/panel", { dashboard: d, panel: p, vars: {} });
    check(r.status === 200 && Array.isArray(r.json) && r.json.length > 0, `new: ${d} panel ${p} draws (${r.status})`);
  }
  r = await api("alice", "GET", "/d/sales");
  check(r.status === 200 && r.text.includes("Sales"), `new: the sales page loads (${r.status})`);
  await stop(s);
} catch (e) {
  bad++;
  console.error("FAIL " + e.message);
} finally {
  rmSync(W, { recursive: true, force: true });
}
console.log(`upgrade-served-e2e: ${bad} failed`);
process.exit(bad ? 1 : 0);
