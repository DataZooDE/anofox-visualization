// #1582, #1584: what the builder tells an author whose query draws nothing or
// whose role is mistyped — the plan's `undrawn` flag and the `error_hint`
// export (web/app.js mkUndrawnNote, mkErrorBody).
import { readFileSync } from "fs";
import assert from "assert/strict";
import { initSync, plan, error_hint } from "../../web/pkg/anofox_visualization.js";

initSync({ module: readFileSync(new URL("../../web/pkg/anofox_visualization_bg.wasm", import.meta.url)) });

const undrawn = (sql) => JSON.parse(plan(sql)).map((s) => s.undrawn);
assert.deepEqual(
  undrawn("CREATE TABLE t AS SELECT 1 AS a; SELECT setseed(0.5); SELECT a::TABLE FROM t; SELECT a FROM t;"),
  [false, false, false, true]
);

const typo = "Catalog Error: Type with name BARCHRT does not exist!";
assert.equal(error_hint(typo, "SELECT 5::BARCHRT"), "did you mean `::BARCHART`?");
assert.equal(error_hint("Catalog Error: Table with name x does not exist!", "SELECT * FROM x"), "");

// Author only: a locked server, an embed and a published site say nothing.
const app = readFileSync(new URL("../../web/app.js", import.meta.url), "utf8");
assert.match(app, /const undrawn = servedMode \|\| published \|\| document\.body\.classList\.contains\("embed"\) \? \[\]/);
assert.match(app, /const tip = !servedMode && sql \? error_hint\(/);
console.log("first_run_hints_test: ok");
