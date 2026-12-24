// #1579: the dashboard page inside flAPI's MCP App (web/flapi/page.mjs): it
// gives web/app.js the plan that anofox_plan_dashboard put into the panel
// roles, answers its panel requests with flAPI's `dashboard_panel` tool, and
// keeps the page and the chat on one view.
import { readFileSync } from "fs";
import assert from "assert/strict";
import { clientPlan, onHostMessage, pageRows, serve, viewVars } from "../../web/flapi/page.mjs";

const client = {
  v: 1,
  script: "SELECT 'First'::TAB; SELECT 1;",
  rows: [[{ c0: "First" }], null, null, null],
  panels: [null, "chart", "table", null],
  cols: [null, ["c0", "c1"], null, null],
  deps: [[], ["region"], null, []],
  tabs: [
    { id: "first", title: "First & best" },
    { id: "second", title: "Second" },
  ],
};
const spec = () => ({
  id: "carriers",
  rendererWasmUrl: "https://flapi.example/ui-assets/1/renderer.wasm",
  vars: [
    { name: "region", type: "string", default: "EU" },
    { name: "top", type: "integer", default: 5 },
    { name: "share", type: "number", default: 0.5 },
    { name: "late", type: "boolean", default: false },
  ],
  tabs: [
    { id: "first", title: "First & best", panels: [{ name: "chart", title: "Chart", roles: { region: "XAXIS", __anofox: JSON.stringify(client) } }, { name: "table", title: "Table", roles: {} }] },
    { id: "second", title: "Second", panels: [] },
  ],
});

function makeApp(answer) {
  const s = spec();
  const app = {
    spec: s,
    state: { dashboard: s.id, hostOrigin: "https://host.example", view: { tab: "first", vars: { region: "EU", top: 5, share: 0.5, late: false }, selection: {} } },
    calls: [],
    contexts: [],
    callTool: async (name, args) => {
      app.calls.push({ name, args: structuredClone(args) });
      return answer(args);
    },
    emitModelContext: (panels) => app.contexts.push(structuredClone({ view: app.state.view, panels })),
  };
  return app;
}
const ok = (rows, columns, more = {}) => ({ structuredContent: { columns, rows, truncated: false, ...more } });
const ask = (page, panel, vars = {}, signal) => page.fetch("/api/panel", { method: "POST", signal, body: JSON.stringify({ dashboard: "carriers", panel, vars }) });

// the plan is found on whichever panel has it, and its version is checked
{
  assert.equal(clientPlan(spec()).script, client.script);
  const none = spec();
  delete none.tabs[0].panels[0].roles.__anofox;
  assert.throws(() => clientPlan(none), /anofox_visualization/);
  const newer = spec();
  newer.tabs[0].panels[0].roles.__anofox = JSON.stringify({ ...client, v: 2 });
  assert.throws(() => clientPlan(newer), /version 2/);
}

// only flAPI's variables, in flAPI's types: anything else is refused there
{
  const vars = viewVars(spec().vars, { region: 7, top: "12", share: "0.25", late: "true", __anofox_step: 1, selected: "x" });
  assert.deepEqual(vars, { region: "7", top: 12, share: 0.25, late: true });
  assert.deepEqual(viewVars(spec().vars, { REGION: "US" }), { region: "US" }, "names in any case");
  assert.deepEqual(viewVars(spec().vars, { region: null, top: null, share: "", late: null }), { region: "" }, "no value: empty text, else the default");
  assert.deepEqual(viewVars(spec().vars, { top: "abc", region: ["a", "b"] }), {}, "what flAPI would refuse isn't sent");
}

// the source's column names become the page's, by position
{
  const sc = { columns: ["region", "margin"], rows: [{ margin: 2, region: "EU" }, { region: "US", margin: null }] };
  assert.deepEqual(pageRows(sc, ["c0", "c1"]), [{ c0: "EU", c1: 2 }, { c0: "US", c1: null }]);
  assert.deepEqual(Object.keys(pageRows(sc, null)[0]), ["region", "margin"], "a table keeps its names, in flAPI's column order");
  assert.deepEqual(pageRows({ columns: ["a"], rows: [] }, ["c0"]), []);
}

// a constant statement is answered here, a panel by flAPI
{
  const app = makeApp(() => ok([{ region: "EU", margin: 2 }], ["region", "margin"]));
  const page = serve(app);
  assert.equal(page.sql, client.script);
  assert.deepEqual(page.deps, client.deps);
  assert.equal(page.wasmUrl, app.spec.rendererWasmUrl);
  assert.equal(page.locked, true);
  let r = await ask(page, 0);
  assert.deepEqual(await r.json(), [{ c0: "First" }]);
  assert.equal(app.calls.length, 0);
  r = await ask(page, 1, { region: "US", __step: 2 });
  assert.equal(r.status, 200);
  assert.deepEqual(await r.json(), [{ c0: "EU", c1: 2 }]);
  assert.deepEqual(app.calls, [{ name: "dashboard_panel", args: { dashboard: "carriers", panel: "chart", view: { tab: "first", vars: { region: "US", top: 5, share: 0.5, late: false } } } }], "with the variables the page doesn't know (@param)");
  assert.equal((await ask(page, 3)).ok, false, "a statement without an answer is an error, not an empty panel");
}

// an error is that panel's, in flAPI's words; a dropped request is dropped
{
  const app = makeApp(() => ({ isError: true, content: [{ type: "text", text: "Dashboard panel execution failed" }] }));
  const r = await ask(serve(app), 1);
  assert.equal(r.ok, false);
  assert.match(await r.text(), /panel execution failed/);
  const down = makeApp(() => Promise.reject({ code: -32000, message: "RPC timeout: tools/call" }));
  assert.match(await (await ask(serve(down), 1)).text(), /RPC timeout/);
  const ac = new AbortController();
  const slow = makeApp(async () => (ac.abort(), ok([], [])));
  await assert.rejects(ask(serve(slow), 1, {}, ac.signal), (e) => e.name === "AbortError");
}

// rows that flAPI cut are said to be cut
{
  let cut = true;
  const app = makeApp(() => ok([{ a: 1 }, { a: 2 }], ["a"], { truncated: cut }));
  const notes = [];
  const page = serve(app, { note: (t) => notes.push(t) });
  await ask(page, 2);
  assert.match(notes.at(-1), /first 2 rows of “Table”/);
  cut = false;
  await ask(page, 2);
  assert.equal(notes.at(-1), "");
}

// the page's choice reaches the chat once
{
  const app = makeApp(() => ok([], []));
  const page = serve(app);
  page.onView({ tab: "Second", vars: { region: "US", internal: 1 } });
  assert.deepEqual(app.state.view, { tab: "second", vars: { region: "US", top: 5, share: 0.5, late: false }, selection: {} });
  assert.equal(app.contexts.length, 1);
  page.onView({ tab: "Second", vars: { region: "US" } });
  assert.equal(app.contexts.length, 1, "nothing new, nothing sent");
  page.onView({ tab: null, vars: { region: "EU" } });
  assert.equal(app.state.view.tab, "second", "no tab named: still the same one");
  assert.deepEqual(app.contexts.at(-1).panels, []);
}

// the chat's change reaches the page, and flAPI's shell doesn't ask for the
// panels as well
{
  const app = makeApp(() => ok([], []));
  const page = serve(app);
  const parent = {};
  const event = (over = {}) => {
    const e = {
      source: parent,
      origin: "https://host.example",
      data: { jsonrpc: "2.0", method: "ui/notifications/tool-result", params: { structuredContent: { dashboard: "carriers", view: { tab: "second", vars: { region: "A&B", top: 5, share: 0.5, late: true }, selection: {} } } } },
      stopped: false,
      stopImmediatePropagation() {
        this.stopped = true;
      },
      ...over,
    };
    onHostMessage(page, parent, e);
    return e;
  };
  // before the page is up: kept for its start
  assert.equal(event().stopped, true);
  assert.equal(page.search, "?tab=Second&v.region=A%26B&v.late=true", "only what differs from the defaults");
  const links = [];
  page.onReady({ follow: (u) => links.push(u), forget: () => {} });
  assert.deepEqual(links, [], "the page started with it");
  event({ data: { jsonrpc: "2.0", method: "ui/notifications/tool-result", params: { structuredContent: { view: { tab: "first", vars: { region: "EU", top: 9, share: 0.5, late: false } } } } } });
  assert.deepEqual(links, ["#First%20%26%20best?v.region=EU&v.top=9&v.share=0.5&v.late=false"]);
  assert.equal(app.state.view.vars.top, 9);

  for (const over of [
    { source: {} },
    { origin: "https://evil.example" },
    { data: { jsonrpc: "2.0", id: "1", result: {} } },
    { data: { jsonrpc: "2.0", method: "ui/notifications/tool-result", params: { structuredContent: { dashboard: "other", view: { tab: "first" } } } } },
  ]) {
    assert.equal(event(over).stopped, false);
    assert.equal(links.length, 1);
  }
}

// a variable without an input (`-- @param`): the page can't tell that its
// answers are stale, and the page's old view doesn't go out in between
{
  const app = makeApp(() => ok([], ["a"]));
  app.spec.vars.push({ name: "tenant", type: "string", default: "acme" });
  app.state.view.vars.tenant = "acme";
  const page = serve(app);
  assert.equal(page.search, "");
  const own = { region: "EU", top: 5, share: 0.5, late: false };
  let forgot = 0;
  const follow = () => page.onView({ tab: "First & best", vars: own }); // as followLink does, before it runs
  page.onReady({ follow, forget: () => forgot++ });
  page.onView({ tab: "First & best", vars: own });
  page.applyView({ tab: "first", vars: { ...own, region: "US", tenant: "acme" }, selection: {} });
  assert.equal(forgot, 0, "the page's own variables are in its cache's keys");
  assert.equal(app.state.view.vars.region, "US", "the old view doesn't replace the new one");
  assert.deepEqual(app.contexts, []);
  page.applyView({ tab: "first", vars: { ...own, region: "US", tenant: "globex" }, selection: {} });
  assert.equal(forgot, 1);
}

// a view that arrives while the page starts is shown when it is up
{
  const app = makeApp(() => ok([], []));
  const page = serve(app);
  void page.search; // the page reads its start
  app.state.view = { tab: "second", vars: { region: "US", top: 5, share: 0.5, late: false }, selection: {} };
  const links = [];
  page.onReady({ follow: (u) => links.push(u), forget: () => {} });
  assert.equal(links.length, 1);
}

// app.js: the hooks, each inactive without `window.__served.fetch` & co.
{
  const src = readFileSync(new URL("../../web/app.js", import.meta.url), "utf8");
  assert.match(src, /await init\(window\.__served\?\.wasmUrl \? \{ module_or_path: window\.__served\.wasmUrl \} : undefined\)/);
  assert.match(src, /if \(!window\.__served\?\.fetch\) await loadPlugins\(/);
  assert.equal(src.match(/localStorage\.[gs]etItem\("dp_editor_w"/g), null, "a sandboxed frame has no storage: using it throws");
  assert.equal(src.match(/[^|] fetch\("\/api\/panel"/g), null, "every panel request goes through the hook");
  const request = src.match(/^async function servedRequest\([\s\S]*?^}/m)[0];
  assert.match(request, /\(window\.__served\.fetch \|\| fetch\)\("\/api\/panel"/);
}
console.log("flapi_page_test: ok");
