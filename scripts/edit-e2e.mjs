// #1504: `dashboard edit report.md` — the Reports page bound to one file,
// in a browser. Needs a dashboard CLI built with `serve` and `pdf` (the
// page embedded: web/pkg present) and `duckdb` on PATH; not in CI (its e2e
// job's CLI has neither feature — tests/edit_1504.rs covers the server).
//
//   node scripts/edit-e2e.mjs [--bin target/debug/dashboard]
//
// Checks: the page opens the file and typesets it with the CLI's Typst (its
// data read from the report's folder); a change to the file on disk shows
// in the editor; what is typed is saved to the file; when both changed the
// page asks, and Cancel keeps the page's text over the file's; ⤓ PDF and
// ⤓ PowerPoint come from the CLI.
import { createRequire } from "module";
import { spawn } from "child_process";
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "fs";
import { tmpdir } from "os";
import { join } from "path";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");
const arg = (k, d) => {
  const i = process.argv.indexOf(k);
  return i > 0 ? process.argv[i + 1] : d;
};
const bin = arg("--bin", "target/debug/dashboard");
const dir = mkdtempSync(join(tmpdir(), "anofox-edit-e2e-"));
const file = join(dir, "report.md");
mkdirSync(join(dir, "data"));
writeFileSync(join(dir, "data/sales.csv"), "region,revenue\nNorth,10\nSouth,20\nWest,30\n");
writeFileSync(
  file,
  "---\ntitle: Live report\n---\n# Findings\nRevenue by region.\n\n```{sql}\n#| label: fig-rev\n#| fig-cap: Revenue per region\nSELECT region::XAXIS, revenue::BARCHART FROM read_csv('data/sales.csv')\n```\n",
);
let failed = 0;
const check = (cond, m) => {
  if (cond) console.log("ok   " + m);
  else {
    console.error("FAIL: " + m);
    failed++;
  }
};

const srv = spawn(bin, ["edit", file, "--no-open", "--port", "0"]);
const url = await new Promise((res, rej) => {
  srv.on("error", rej);
  srv.stdout.on("data", (d) => {
    const m = /http:\/\/127\.0\.0\.1:\d+\/\S+/.exec(String(d));
    if (m) res(m[0]);
  });
});
const browser = await chromium.launch();
const p = await browser.newPage();
const errors = [];
p.on("pageerror", (e) => errors.push(String(e)));
const until = (fn, a, ms = 30000) => p.waitForFunction(fn, a, { timeout: ms }).then(() => true, () => false);
try {
  await p.goto(url);
  check(await until(() => document.querySelector("#rp-src")?.value.includes("Revenue by region.")), "the page opens the file");
  check(await until(() => document.querySelector("#rp-pages .rp-page svg"), null, 90000), "… and typesets it with the CLI's Typst");
  check((await p.textContent("#rp-errors")).trim() === "", "… its data read from the report's folder (no problems)");

  // an AI CLI (or an editor) changes the file
  writeFileSync(file, readFileSync(file, "utf8").replace("Revenue by region.", "Revenue by region, edited on disk."));
  check(await until(() => document.querySelector("#rp-src").value.includes("edited on disk")), "a change on disk shows in the editor");
  check(await until(() => /changed on disk — loaded/.test(document.querySelector("#rp-status").textContent)), "… and the page says so");

  // what is typed is saved back
  await p.evaluate(() => {
    const t = document.querySelector("#rp-src");
    t.focus();
    t.setSelectionRange(t.value.length, t.value.length);
  });
  await p.keyboard.type("\nTyped in the page.\n");
  await p.waitForTimeout(2500);
  check(readFileSync(file, "utf8").includes("Typed in the page."), "what is typed is saved to the file");

  // both changed: the page asks; Cancel keeps the page's text
  await p.keyboard.type("Mine.\n");
  writeFileSync(file, readFileSync(file, "utf8") + "\nTheirs.\n");
  const d = await p.waitForEvent("dialog", { timeout: 15000 });
  check(/changed on disk while you were editing/.test(d.message()), "both changed: the page asks");
  await d.dismiss();
  await p.waitForTimeout(1500);
  const now = readFileSync(file, "utf8");
  check(now.includes("Mine.") && !now.includes("Theirs."), "… Cancel keeps the page's text and saves it over the file");

  const [pdf] = await Promise.all([p.waitForEvent("download", { timeout: 60000 }), p.click("#rp-pdf")]);
  check(readFileSync(await pdf.path()).subarray(0, 5).toString() === "%PDF-", "⤓ PDF comes from the CLI");
  const [ppt] = await Promise.all([p.waitForEvent("download", { timeout: 60000 }), p.click("#rp-pptx")]);
  check(readFileSync(await ppt.path()).subarray(0, 2).toString() === "PK", "⤓ PowerPoint too");
  check(errors.length === 0, `no page errors${errors.length ? ": " + errors.join(" | ") : ""}`);
} finally {
  await browser.close();
  srv.kill();
  rmSync(dir, { recursive: true, force: true });
}
console.log(failed ? `${failed} check(s) failed` : "all checks passed");
process.exit(failed ? 1 : 0);
