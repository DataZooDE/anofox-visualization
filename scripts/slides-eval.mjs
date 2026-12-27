// #1607: do agents make better slides with the slides skill? Ten requests
// (tests/slides-eval/tasks.jsonl), each answered by an agent that has the
// `dashboard` CLI, a data.sql and a folder of skills, then scored without a
// model: the checks, the layout, the numbers computed from the data.
//
//   node scripts/slides-eval.mjs --dry                 the tasks only; free
//   node scripts/slides-eval.mjs --grade DIR           score DIR/<id>/deck.md; free
//   node scripts/slides-eval.mjs --out DIR --yes       ask an agent, then score: COSTS MONEY
//       [--skills DIR]   the skills to give it (default: this checkout's)
//       [--agent CMD]    default: claude -p --permission-mode acceptEdits …
//       [--case ID]
//   DASHBOARD=target/release/dashboard   the CLI to use
//
// Compare two skill versions by two runs with their --skills. An agent reads
// the request on stdin and works in DIR/<id>.
import { execFileSync, spawnSync } from "child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "fs";
import os from "os";
import path from "path";

const root = path.resolve(path.dirname(new URL(import.meta.url).pathname), "..");
const evalDir = path.join(root, "tests/slides-eval");
const env = { ...process.env, DATAZOO_DISABLE_TELEMETRY: "1" };

export function loadTasks() {
  return readFileSync(path.join(evalDir, "tasks.jsonl"), "utf8").trim().split("\n").map((l) => JSON.parse(l));
}

export function validate(tasks) {
  const ids = new Set();
  for (const t of tasks) {
    if (!/^[a-z-]+$/.test(t.id) || ids.has(t.id)) throw new Error(`bad or duplicate id ${t.id}`);
    ids.add(t.id);
    if (!t.request?.trim()) throw new Error(`${t.id}: no request`);
    if (!existsSync(path.join(evalDir, "data", `${t.data}.sql`))) throw new Error(`${t.id}: no data ${t.data}`);
    if (!t.must?.length) throw new Error(`${t.id}: nothing it must have`);
    for (const m of t.must) new RegExp(m, "im");
    for (const q of t.truth) if (!q.what || !/^SELECT /i.test(q.sql)) throw new Error(`${t.id}: a truth needs what and a SELECT`);
  }
}

// The one number a truth query gives on the task's data.
export function truth(task, sql) {
  const out = execFileSync("duckdb", ["-csv", "-noheader", "-c", `${readFileSync(path.join(evalDir, "data", `${task.data}.sql`), "utf8")}\n${sql};`], { encoding: "utf8", env });
  const v = Number(out.trim().split("\n").pop());
  if (!Number.isFinite(v)) throw new Error(`${task.id}: ${sql} gives no number: ${out}`);
  return v;
}

// A number in what the audience reads ("68 %", "14.5", "14,5", "half of" for 50 %),
// not in the SQL.
export function says(md, value, what = "") {
  const prose = md.replace(/```[\s\S]*?```/g, "").replace(/(\d),(\d)/g, "$1.$2");
  if (value === 50 && /%/.test(what) && /\bhalf of\b/i.test(prose)) return true;
  return [...prose.matchAll(/(?<![\d.])\d+(?:\.\d+)?/g)].some((m) => Math.abs(Number(m[0]) - value) < 0.051);
}

export function grade(task, dir, dashboard) {
  const file = path.join(dir, "deck.md");
  const r = { id: task.id, deck: existsSync(file) };
  if (!r.deck) return { ...r, pass: false };
  const md = readFileSync(file, "utf8");
  const tmp = mkdtempSync(path.join(os.tmpdir(), "slides-eval-"));
  const pptx = path.join(tmp, "deck.pptx");
  const run = (...a) => spawnSync(dashboard, a, { cwd: dir, encoding: "utf8", env });
  const check = run("--check", "--strict", "deck.md");
  r.check = check.status === 0;
  const lay = run("deck.md", pptx, "--layout", "--json");
  try {
    const j = JSON.parse(lay.stdout.slice(lay.stdout.indexOf("{")));
    r.slides = (j.slides ?? j.pages).length;
    // a chart that stays a picture is a choice, not a layout fault
    r.warnings = j.warnings.map((w) => w.code).filter((c) => c !== "slide/not-editable");
  } catch (_) {
    r.slides = 0;
    r.warnings = ["no-layout"];
  }
  const native = /(\d+) editable chart/.exec(run("deck.md", pptx).stdout);
  r.native = native ? Number(native[1]) : 0;
  rmSync(tmp, { recursive: true, force: true });
  r.missing = task.must.filter((m) => !new RegExp(m, "im").test(md));
  r.wrong = task.truth.filter((q) => !says(md, truth(task, q.sql), q.what)).map((q) => q.what);
  const notes = (md.match(/^::: *\{?\.?notes/gm) || []).length;
  r.size =
    r.slides >= (task.slides_min ?? 1) && r.slides <= (task.slides_max ?? 99) &&
    r.native >= (task.native_min ?? 0) && notes >= (task.notes_min ?? 0);
  r.pass = r.check && !r.warnings.length && !r.missing.length && !r.wrong.length && r.size;
  return r;
}

if (process.argv[1] && path.resolve(process.argv[1]) === path.resolve(new URL(import.meta.url).pathname)) {
  const arg = (n) => { const i = process.argv.indexOf(n); return i < 0 ? undefined : process.argv[i + 1]; };
  const has = (n) => process.argv.includes(n);
  let tasks = loadTasks();
  validate(tasks);
  if (arg("--case")) tasks = tasks.filter((t) => t.id === arg("--case"));
  if (!tasks.length) { console.error("no such case"); process.exit(2); }
  if (has("--dry")) {
    for (const t of tasks) for (const q of t.truth) console.log(`${t.id}: ${q.what} = ${truth(t, q.sql)}`);
    console.log(`slides-eval --dry: ${tasks.length} tasks, ok`);
    process.exit(0);
  }
  const dashboard = path.resolve(process.env.DASHBOARD || path.join(root, "target/release/dashboard"));
  const out = arg("--grade") || arg("--out");
  if (!out) { console.error("--dry, --grade DIR or --out DIR --yes"); process.exit(2); }
  if (!arg("--grade")) {
    if (!has("--yes")) { console.error(`this asks an agent ${tasks.length} times and costs money: add --yes`); process.exit(2); }
    const skills = path.resolve(arg("--skills") || path.join(root, "plugins/anofox-visualization/skills"));
    const agent = arg("--agent") || `claude -p --permission-mode acceptEdits --allowedTools "Read,Write,Edit,Glob,Grep,Bash(dashboard:*),Bash(duckdb:*),Bash(soffice:*),Bash(pdftoppm:*)"`;
    for (const t of tasks) {
      const dir = path.resolve(out, t.id);
      if (existsSync(dir)) { console.error(`${dir} exists: give a new --out`); process.exit(2); }
      mkdirSync(path.join(dir, ".claude"), { recursive: true });
      cpSync(skills, path.join(dir, ".claude/skills"), { recursive: true });
      cpSync(path.join(evalDir, "data", `${t.data}.sql`), path.join(dir, "data.sql"));
      const input = `${t.request}\n\nThe data is in data.sql (it creates the table ${t.data}; put it into the deck's first, hidden chunk). Write the deck to deck.md and export it to deck.pptx with the dashboard command. Nobody can answer questions.`;
      const r = spawnSync("sh", ["-c", agent], { cwd: dir, input, encoding: "utf8", timeout: 15 * 60e3, env: { ...env, PATH: `${path.dirname(dashboard)}:${env.PATH}` } });
      writeFileSync(path.join(dir, "agent.log"), `${r.stdout}\n${r.stderr}`);
      console.log(`${t.id}: agent done (${r.status})`);
    }
  }
  const res = tasks.map((t) => grade(t, path.resolve(out, t.id), dashboard));
  for (const r of res) console.log(JSON.stringify(r));
  writeFileSync(path.join(out, "results.json"), JSON.stringify(res, null, 2));
  console.log(`${res.filter((r) => r.pass).length} of ${res.length} pass`);
}
