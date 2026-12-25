// The dashboard page inside flAPI's MCP App (#1579).
//
// flAPI's own page (its src/dashboard_app_handler.cpp) talks to the MCP host
// and offers `window.__flapiDashboardApp`; web/app.js draws dashboards from
// `window.__served`. This is what lies between: the plan that
// anofox_plan_dashboard put into the panel roles (src/flapi.rs), panel
// requests as calls of flAPI's `dashboard_panel` tool, and one view for the
// page and the chat. No SQL is here: flAPI doesn't send any.

/** The page's own plan, which one of the panels carries in its roles. */
export function clientPlan(spec) {
  const panels = (spec.tabs || []).flatMap((t) => t.panels || []);
  const text = panels.map((p) => p.roles?.__anofox).find((t) => typeof t === "string");
  if (!text) throw new Error("this dashboard's plan is not from the anofox_visualization extension");
  const plan = JSON.parse(text);
  if (plan.v !== 1) throw new Error(`this dashboard's plan has version ${plan.v}, this page reads version 1`);
  return plan;
}

/** `value` as flAPI's `type`; undefined when flAPI would refuse it. */
function typed(type, value) {
  if (value !== null && typeof value === "object") return undefined;
  if (type === "boolean") return /^(true|false)$/.test(String(value)) ? String(value) === "true" : undefined;
  if (type === "integer" || type === "number") {
    const n = value === null || String(value).trim() === "" ? NaN : Number(value);
    return Number.isFinite(n) && (type === "number" || Number.isInteger(n)) ? n : undefined;
  }
  return value === null ? "" : String(value);
}

/** The variables of `values` that flAPI knows, under its names and in its types. */
export function viewVars(vars, values) {
  const given = new Map(Object.entries(values || {}).map(([k, v]) => [k.toLowerCase(), v]));
  const out = {};
  for (const { name, type } of vars || []) {
    const v = given.get(name.toLowerCase());
    const t = v === undefined ? undefined : typed(type, v);
    if (t !== undefined) out[name] = t;
  }
  return out;
}

/** A panel's rows with the page's column names (null: as they come). */
export function pageRows(result, names) {
  const columns = result.columns || [];
  return (result.rows || []).map((row) => Object.fromEntries(columns.map((c, i) => [names?.[i] ?? c, row[c] ?? null])));
}

const messageOf = (e) => String(e?.message || e || "the request failed");
const failed = (result) => (result?.content || []).map((c) => c.text).filter(Boolean).join("\n") || "flAPI could not answer this panel";

/** `window.__served` for web/app.js. `note(text)` shows a line above the dashboard. */
export function serve(app, { note = () => {} } = {}) {
  const { spec, state } = app;
  const plan = clientPlan(spec);
  const panels = new Map(spec.tabs.flatMap((t) => t.panels || []).map((p) => [p.name, p]));
  const cut = new Map(); // panel -> what is missing
  let hooks = null; // app.js's followLink and "forget the answers", once the page is up
  let applying = false;
  let own = new Set(); // the variables the page knows, in lower case
  let shown = null; // the view the page and the chat both have
  let start = null; // `search`, once read

  const tabTitle = (id) => plan.tabs.find((t) => t.id === id)?.title;
  const sign = (view) => JSON.stringify([view.tab, viewVars(spec.vars, view.vars)]);
  // The view as a link of the page: `followLink` checks the values against
  // the inputs, as for any shared link.
  const query = (vars) => Object.entries(vars).map(([k, v]) => `v.${k}=${encodeURIComponent(v)}`);

  // The page's variables over the chat's: the page doesn't know every one (a
  // `-- @param` has no input).
  const withChat = (vars) => ({ ...viewVars(spec.vars, state.view.vars), ...viewVars(spec.vars, vars) });

  const page = {
    app,
    id: state.dashboard,
    title: spec.title || plan.tabs[0]?.title || state.dashboard,
    sql: plan.script,
    deps: plan.deps,
    nav: [],
    locked: true,
    wasmUrl: spec.rendererWasmUrl,

    /** Where the page starts, in place of location.search. */
    get search() {
      if (start !== null) return start; // read more than once while it starts
      shown = sign(state.view);
      const defaults = viewVars(spec.vars, Object.fromEntries(spec.vars.map((v) => [v.name, v.default])));
      const vars = Object.entries(viewVars(spec.vars, state.view.vars)).filter(([k, v]) => v !== defaults[k]);
      const tab = state.view.tab !== plan.tabs[0]?.id && tabTitle(state.view.tab);
      const all = [...(tab ? [`tab=${encodeURIComponent(tab)}`] : []), ...query(Object.fromEntries(vars))];
      start = all.length ? "?" + all.join("&") : "";
      return start;
    },

    /** In place of fetch("/api/panel"). */
    async fetch(_url, { body, signal }) {
      const { panel: at, vars } = JSON.parse(body);
      if (plan.rows[at]) return new Response(JSON.stringify(plan.rows[at]));
      const name = plan.panels[at];
      if (!name) return new Response(`statement ${at + 1} has no answer in this plan`, { status: 500 });
      const view = { tab: state.view.tab, vars: withChat(vars) };
      let result;
      try {
        result = await app.callTool("dashboard_panel", { dashboard: state.dashboard, panel: name, view });
      } catch (e) {
        return new Response(messageOf(e), { status: 500 });
      }
      if (signal?.aborted) throw new DOMException("superseded", "AbortError");
      const answer = result?.structuredContent;
      if (result?.isError || !answer) return new Response(failed(result), { status: 500 });
      if (answer.truncated) cut.set(name, `the first ${answer.rows.length} rows of “${panels.get(name)?.title || name}”`);
      else cut.delete(name);
      note(cut.size ? `Shown are only ${[...cut.values()].join(", ")}.` : "");
      return new Response(JSON.stringify(pageRows(answer, plan.cols[at])));
    },

    /** The page shows this now: tell the chat. */
    onView({ tab, vars }) {
      if (applying) return; // still the view before
      own = new Set(Object.keys(vars).map((k) => k.toLowerCase()));
      const id = plan.tabs.find((t) => t.title === tab)?.id ?? state.view.tab;
      const view = { tab: id, vars: withChat(vars), selection: state.view.selection || {} };
      if (sign(view) === shown) return;
      state.view = view;
      shown = sign(view);
      const visible = spec.tabs.find((t) => t.id === id)?.panels || [];
      app.emitModelContext(visible.map(({ name, title }) => ({ name, title })));
    },

    /** The chat shows this now: show it here. */
    applyView(view) {
      const before = viewVars(spec.vars, state.view.vars);
      const now = viewVars(spec.vars, view.vars);
      state.view = view;
      if (!hooks || sign(view) === shown) return;
      shown = sign(view);
      // the page keeps answers by its own variables: a `-- @param` isn't one
      if (spec.vars.some(({ name }) => !own.has(name.toLowerCase()) && before[name] !== now[name])) hooks.forget();
      const tab = tabTitle(view.tab);
      const hash = plan.tabs.length > 1 && tab ? "#" + encodeURIComponent(tab) : "";
      applying = true;
      try {
        hooks.follow(`${hash}?${query(now).join("&")}`);
      } finally {
        applying = false;
      }
    },

    /** app.js is up. */
    onReady(h) {
      hooks = h;
      page.applyView(state.view); // one that came while it started
    },
  };
  return page;
}

/**
 * Takes the chat's change of the view, before flAPI's page does: that would ask
 * for every panel of the tab once more, one after the other.
 */
export function onHostMessage(page, parent, ev) {
  const { state } = page.app;
  if (ev.source !== parent || !ev.origin || (state.hostOrigin && ev.origin !== state.hostOrigin)) return;
  const m = ev.data;
  if (m?.jsonrpc !== "2.0" || m.method !== "ui/notifications/tool-result") return;
  const sc = m.params?.structuredContent;
  if (!sc?.view || (sc.dashboard && sc.dashboard !== state.dashboard)) return;
  ev.stopImmediatePropagation();
  page.applyView(sc.view);
}

/** The body of the app's index.html, without its scripts, in this document. */
async function build(base) {
  const r = await fetch(`${base}/index.html`);
  if (!r.ok) throw new Error(`index.html: ${r.status}`);
  const doc = new DOMParser().parseFromString(await r.text(), "text/html");
  doc.querySelectorAll("script").forEach((s) => s.remove());
  document.head.append(...[...doc.querySelectorAll("style")].map((s) => document.importNode(s, true)));
  document.body.className = doc.body.className;
  document.body.append(...[...doc.body.childNodes].map((n) => document.importNode(n, true)));
}

export async function start(app) {
  await app.bootPromise;
  // flAPI draws its fallback into the page then: leave it alone
  if (app.state.wasmBlocked || !app.spec.assetsEnabled) return;
  const root = document.getElementById("flapi-dashboard-root");
  const line = (role, text) => {
    let el = root.querySelector(`[role=${role}]`);
    if (!el) {
      el = document.createElement("p");
      el.setAttribute("role", role);
      root.append(el);
    }
    el.textContent = text;
    el.hidden = !text;
  };
  try {
    const page = serve(app, { note: (text) => line("status", text) });
    // (capture: before the listener of flAPI's page)
    window.addEventListener("message", (ev) => onHostMessage(page, window.parent, ev), true);
    await build(app.spec.assetsBaseUrl);
    window.__served = page;
    await import(`${app.spec.assetsBaseUrl}/dashboard.js`);
  } catch (e) {
    line("alert", `The dashboard could not be shown: ${messageOf(e)}`);
    throw e;
  }
}
