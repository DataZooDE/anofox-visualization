// #1607: the slides eval's tasks are well-formed and its number check reads
// what the audience reads (no agent, no cost).
import assert from "assert/strict";
import { loadTasks, says, validate } from "../../scripts/slides-eval.mjs";

const tasks = loadTasks();
validate(tasks);
assert.equal(tasks.length, 10);
assert.ok(says("# Repeat is up 68 % since January", 68));
assert.ok(says("Median 14,5 hours", 14.5));
assert.ok(!says("# Repeat is up\n```{sql}\nSELECT 68;\n```", 68), "a number in the SQL is not said");
assert.ok(!says("# Up 168 %", 68));
assert.ok(says("# Half of all tickets are about login", 50, "share of login tickets %"), "half of = 50 %");
assert.ok(!says("# The first half was good", 50, "share of login tickets %"));
const cost = new RegExp(tasks.find((t) => t.id === "long-text").must[0], "im");
assert.ok(cost.test("Cost: €12,000") && cost.test("12 T€") && !cost.test("€112,000"));
assert.throws(() => validate([{ ...tasks[0], data: "nope" }]), /no data/);
assert.throws(() => validate([tasks[0], tasks[0]]), /duplicate/);
console.log("slides_eval_test: ok");
