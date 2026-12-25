//! Dashboards served by flAPI as MCP Apps (#1580).
//!
//! flAPI has no planner of its own: at startup it calls
//! `anofox_lint_dashboard(script)` and `anofox_plan_dashboard(script)`, and
//! serves the panels of that plan (its `docs/spec/components/dashboards-contract.md`).
//! It runs a panel's SQL on a new connection, after `setup_sql` and one
//! `SET VARIABLE` per variable of the view.
//!
//! The page is the full dashboard page (`web/app.js`). What it needs beyond
//! the contract travels in the first panel's `roles`, under `__anofox`, as a
//! JSON *text* (flAPI may reorder the keys of an object):
//!
//! ```json
//! {"v": 1, "script": "…", "rows": [[{"c0": 12}], null], "panels": [null, "by_carrier"],
//!  "cols": [null, ["c0", "c1"]], "deps": [[], ["route"]], "tabs": [{"id": "decision", "title": "Decision"}]}
//! ```
//!
//! with one entry per statement in `rows` (a constant statement's answer),
//! `panels` (the panel to ask for), `cols` (the page's names of that panel's
//! columns, by position; `null`: as they come) and `deps` (the variables its
//! answer depends on, `null`: all). `script` is [`skeleton::script`].

pub mod literal;
pub mod setup;
pub mod skeleton;
pub mod svg;

use crate::host::scenarios::picker_var;
use crate::host::serving::{
    parse_dashboard_meta, quote_ident, set_variable, sql_string_literal, valid_ident,
};
use crate::sql::deps::{self, Deps};
use crate::sql::{self, lex, vars, Panel};
use crate::{inputs, lint, InputKind, Role};
use serde_json::{json, Map, Value as Json};
use std::collections::{HashMap, HashSet};

/// `anofox_visualization_version()`: flAPI only serves a renderer bundle whose
/// `manifest.json` has the same version as the extension it asks for plans.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// One finding of the checks.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Finding {
    error: bool,
    /// 0-based statement; `None`: the whole script.
    stmt: Option<usize>,
    code: &'static str,
    message: String,
}

impl Finding {
    fn new(error: bool, stmt: Option<usize>, (code, message): Refusal) -> Finding {
        Finding {
            error,
            stmt,
            code,
            message,
        }
    }
}

/// A finding's code and message.
type Refusal = (&'static str, String);

const ONE_VALUE: &str = "flapi/one-value";
const SERVER_ONLY: &str = "flapi/server-only";
const VARIABLE_NAME: &str = "flapi/variable-name";

/// The contract-v1 plan of `script`, or what keeps flAPI from serving it (the
/// errors of [`lint_dashboard`], one per line).
pub fn plan_dashboard(script: &str) -> Result<String, String> {
    planned(script).map(|built| built.plan.to_string())
}

fn planned(script: &str) -> Result<Built, String> {
    let built = build(script);
    let errors: Vec<String> = all_findings(script, &built)
        .iter()
        .filter(|f| f.error)
        .map(|f| format!("{}: {}", built.place(f), f.message))
        .collect();
    if errors.is_empty() {
        Ok(built)
    } else {
        Err(errors.join("\n"))
    }
}

/// What keeps flAPI from serving `script` (`error`: it doesn't load), and what
/// is worth a look (`warning`), as the contract's JSON array of `{severity,
/// panel, message}` plus our `code`; `None` when there is nothing.
pub fn lint_dashboard(script: &str) -> Option<String> {
    let built = build(script);
    let all: Vec<Json> = all_findings(script, &built)
        .iter()
        .map(|f| {
            json!({
                "severity": if f.error { "error" } else { "warning" },
                "panel": built.place(f),
                "message": f.message,
                "code": f.code,
            })
        })
        .collect();
    (!all.is_empty()).then(|| Json::Array(all).to_string())
}

/// The findings of `dashboard --check` that a script's text alone decides, by
/// code or group. The others look at a panel's rows, or at the panels around
/// it: without a database those are missing, and the finding would be wrong.
const FROM_TEXT: &[&str] = &[
    "header/",
    "input/",
    "interaction/",
    "layout/inline-layout-role",
    "locale/",
    "module/missing",
    "name/",
    "perf/view-expansion",
    "period/",
    "question/",
    "silent-setup",
    "state/shadowed",
    "theme/",
    "chrome/",
    "tour/",
    "undrawn-query",
    "unknown-cast",
    "view/",
];

/// The findings of `dashboard --check` that need no database, and flAPI's own.
fn all_findings(script: &str, built: &Built) -> Vec<Finding> {
    /// The answer for a statement whose rows only a database knows.
    const UNKNOWN: &str = "flapi: rows unknown without a database";
    let opts = lint::LintOptions {
        stateful_session: true,
        ..Default::default()
    };
    let run = |q: &str| match literal::rows(q) {
        Some(rows) => Ok(rows),
        None if sql::is_query_statement(q) => Err(UNKNOWN.to_string()),
        None => Ok(Vec::new()), // setup
    };
    let mut out: Vec<Finding> = lint::check_opts(script, run, opts)
        .into_iter()
        .filter(|d| FROM_TEXT.iter().any(|c| d.code.starts_with(c)))
        .map(|d| Finding {
            error: d.severity == lint::Severity::Error,
            stmt: d.stmt.checked_sub(1),
            code: d.code,
            message: d.message,
        })
        .collect();
    out.extend(built.findings.iter().cloned());
    out.sort_by_key(|f| (f.stmt, !f.error));
    out
}

/// The plan, and what it was made from: one entry per statement.
struct Built {
    plan: Json,
    findings: Vec<Finding>,
    panels: Vec<Panel>,
    /// As the author wrote them.
    sources: Vec<String>,
    /// The panel name of each statement that is one.
    names: Vec<Option<String>>,
    /// The position of each statement's tab.
    tabs: Vec<usize>,
}

impl Built {
    /// Where a finding is: the panel's name in the plan, else the statement.
    fn place(&self, f: &Finding) -> String {
        let Some(i) = f.stmt else {
            return "dashboard".into();
        };
        let name = self.names.get(i).cloned().flatten();
        name.unwrap_or_else(|| format!("statement {}", i + 1))
    }
}

/// flAPI's variables, in script order.
#[derive(Default)]
struct Vars {
    list: Vec<Json>,
    /// Lower-case names of everything the script itself sets.
    known: HashSet<String>,
    /// Lower-case names of a click's ranges (`week_from`): always NULL here.
    ranges: HashSet<String>,
    /// `SET VARIABLE …` of the parameters, inputs and click variables.
    defaults: Vec<String>,
}

impl Vars {
    /// The first one of a name counts.
    fn add(&mut self, name: &str, kind: &str, default: Json, options: Option<Vec<Json>>) {
        if self.has(name) {
            return;
        }
        let mut v = json!({"name": name, "type": kind, "default": default});
        if let Some(o) = options {
            v["options"] = Json::Array(o);
        }
        self.list.push(v);
    }

    fn names(&self) -> impl Iterator<Item = &str> {
        self.list.iter().filter_map(|v| v["name"].as_str())
    }

    /// Does the viewer set `name`?
    fn has(&self, name: &str) -> bool {
        self.names().any(|n| n.eq_ignore_ascii_case(name))
    }
}

fn build(script: &str) -> Built {
    let meta = parse_dashboard_meta("", &skeleton::comments(script));
    let panels = sql::plan(script);
    let mut sources = sql::source_statements(script);
    sources.resize(panels.len(), String::new());
    let rows: Vec<Option<Vec<Map<String, Json>>>> = panels
        .iter()
        .map(|p| {
            let drawn = p.roles.iter().any(|(_, r)| skeleton::shows_data(*r));
            if p.setup || p.contract.is_some() || drawn {
                None
            } else {
                literal::rows(&p.sql)
            }
        })
        .collect();
    let names = panel_names(&panels, &rows);
    let mut findings: Vec<Finding> = Vec::new();
    if let Some(ext) = meta.loads.first() {
        let message = format!(
            "`-- @load {ext}`: put `LOAD {ext}` in the `init` of the flAPI connection, and leave this line out"
        );
        findings.push(Finding::new(true, None, ("flapi/load", message)));
    }
    let mut error = |i: usize, why: Refusal| findings.push(Finding::new(true, Some(i), why));

    let mut vars = Vars::default();
    vars.known.extend(vars::declared_without_steps(&panels));
    vars.known.remove("anofox_data"); // `serve` sets it, not the script
    for p in &meta.params {
        vars.known.insert(p.name.to_lowercase());
        let default = sql_string_literal(&p.default);
        vars.defaults.push(set_variable(&p.name, &default));
        let options =
            (!p.allowed.is_empty()).then(|| p.allowed.iter().map(|a| json!(a)).collect::<Vec<_>>());
        vars.add(&p.name, "string", json!(p.default), options);
    }
    let mut created = Vec::new();
    let mut setup: Vec<(usize, setup::Setup)> = Vec::new();
    for (i, p) in panels.iter().enumerate() {
        let checked = setup::no_nested_write(&p.sql).map_err(|e| ("flapi/setup", e));
        let checked = checked.and_then(|()| match p.setup {
            // (one with a role: a ::MONEY_SCALE of the next panel, already in it)
            true if !p.roles.is_empty() => Ok(()),
            true => setup::convert(&p.sql, &mut created)
                .map(|s| setup.push((i, s)))
                .map_err(|e| ("flapi/setup", e)),
            false => servable(p, &sources[i])
                .and_then(|()| variables(&panels, i, rows[i].as_deref(), &mut vars)),
        });
        if let Err(e) = checked {
            error(i, e);
        }
    }
    let later: Vec<(String, String)> = setup
        .iter()
        .filter_map(|(_, s)| match s {
            setup::Setup::Later(name, sql) => Some((name.clone(), sql.clone())),
            _ => None,
        })
        .collect();
    // the variables that each statement's answer depends on: its own reads and
    // those of the views and macros it uses
    let implicit = deps::catalog_reads(&later);
    let deps: Vec<Deps> = panels
        .iter()
        .map(|p| match p.setup {
            true => Deps::default(),
            false => deps::reads(&p.sql, &implicit),
        })
        .collect();
    let reads_selected = deps.iter().any(|d| !d.is_all() && d.contains("selected"));
    if reads_selected && vars.known.insert("selected".into()) {
        // what a click sets on a chart without a ::SELECT_AS of its own
        vars.add("selected", "string", json!(""), None);
        vars.defaults.push(set_variable("selected", "''"));
    }
    if let Some(allowed) = &meta.vars {
        vars.list.retain(|v| {
            let name = v["name"].as_str().unwrap_or("");
            allowed.iter().any(|a| a.eq_ignore_ascii_case(name))
        });
    }
    for (i, s) in &setup {
        let setup::Setup::Now(s) = s else { continue };
        let read = deps::reads(s, &implicit);
        let name = vars.names().map(str::to_lowercase);
        if let Some(name) = name.filter(|_| !read.is_all()).find(|n| read.contains(n)) {
            let message = format!(
                "this setup statement reads `{name}`, which a viewer sets: flAPI runs setup before it sets the \
                 view's variables, so it would always see the default. Make it a view, or read `{name}` in the panels"
            );
            error(*i, ("flapi/setup-reads-viewer", message));
        }
    }
    // the viewer's value wins over a SET VARIABLE of its name
    setup.retain(|(i, _)| {
        !vars::set_variable_name(&panels[*i].sql).is_some_and(|name| vars.has(&name))
    });
    if sql::script_needs_viewer_state(script) {
        let at = panels.iter().position(|p| p.sql.contains("viewer_state"));
        let message =
            "viewer_state is kept by anofox's own server (`serve`): flAPI has no such table";
        // (a ::SUBMIT, which needs it too, is reported above)
        if let Some(i) = at {
            error(i, (SERVER_ONLY, message.into()));
        }
    }
    for (i, p) in panels.iter().enumerate() {
        if !p.requires.is_empty() {
            let message = "`-- @requires` can't be decided by flAPI, which has no data folder: leave the line out";
            error(i, ("flapi/requires", message.into()));
        }
        if let Deps::Vars(read) = deps::reads(&p.sql, &HashMap::new()) {
            for name in &read {
                if let Some(refusal) = unreadable(name, &vars) {
                    error(i, refusal);
                }
            }
        }
    }

    let mut tabs: Vec<(String, String, Vec<Json>)> = Vec::new();
    let mut ids = HashSet::new();
    // a statement before the first ::TAB is part of that tab
    let mut tab_of: Vec<usize> = Vec::new();
    for (i, p) in panels.iter().enumerate() {
        if p.tab_kind() == Some(false) {
            let title = tab_title(p, rows[i].as_deref(), &tabs).unwrap_or_else(|e| {
                error(i, ("flapi/tab", e));
                String::new()
            });
            tabs.push((tab_id(&title, &mut ids), title, Vec::new()));
        }
        tab_of.push(tabs.len().max(1) - 1);
    }
    if tabs.is_empty() {
        tabs.push(("main".into(), meta.title.clone(), Vec::new()));
    }
    let mut cols: Vec<Json> = Vec::new();
    for (i, p) in panels.iter().enumerate() {
        let Some(name) = &names[i] else {
            cols.push(Json::Null);
            continue;
        };
        let (panel, own, renamed) = panel(p, name, &sources[i]);
        findings.extend(warnings(p, i, &renamed));
        cols.push(own.map_or(Json::Null, |c| json!(c)));
        tabs[tab_of[i]].2.push(panel);
    }
    let client = json!({
        "v": 1,
        "script": skeleton::script(script, &panels, &deps),
        "rows": rows,
        "panels": names,
        "cols": cols,
        "deps": deps.iter().map(Deps::to_json).collect::<Vec<_>>(),
        "tabs": tabs.iter().map(|(id, title, _)| json!({"id": id, "title": title})).collect::<Vec<_>>(),
    })
    .to_string();
    match tabs.iter_mut().find_map(|t| t.2.first_mut()) {
        Some(first) => first["roles"]["__anofox"] = json!(client),
        // nothing to ask flAPI for: a panel that only carries the page's plan
        None => tabs[0].2.push(json!({
            "name": "settings", "title": "", "subtitle": "", "kind": "settings",
            "sql": "SELECT 1 AS settings", "roles": {"__anofox": client},
        })),
    }
    let setup = setup.iter().filter_map(|(_, s)| match s {
        setup::Setup::Now(sql) | setup::Setup::Later(_, sql) => Some(sql),
        setup::Setup::Skip => None,
    });
    let plan = json!({
        "version": "1",
        "setup_sql": vars.defaults.iter().chain(setup).map(|s| format!("{s};\n")).collect::<String>(),
        "vars": vars.list,
        "tabs": tabs
            .into_iter()
            .map(|(id, title, panels)| json!({"id": id, "title": title, "panels": panels}))
            .collect::<Vec<_>>(),
    });
    Built {
        plan,
        findings,
        panels,
        sources,
        names,
        tabs: tab_of,
    }
}

/// Why flAPI can't serve panel `p` at all, if it can't.
fn servable(p: &Panel, source: &str) -> Result<(), Refusal> {
    if let Some(what) = server_only(p, source) {
        let message =
            format!("{what} needs anofox's own server (`serve`): flAPI has no such service");
        return Err((SERVER_ONLY, message));
    }
    if let Some(item) = nameless(p, source) {
        let message = format!(
            "the plan can't tell the names of the columns from `{}` on, and `redact-columns` would miss them: \
             select the columns by name, from a subquery or view if need be",
            setup::head(&item)
        );
        return Err(("flapi/many-columns", message));
    }
    Ok(())
}

/// The construct of statement `p` that only anofox's own server can answer.
fn server_only(p: &Panel, source: &str) -> Option<String> {
    let role = p.roles.iter().map(|(_, r)| *r).find(|r| {
        matches!(
            r,
            Role::Submit
                | Role::Save
                | Role::PagedTable
                | Role::MapTiles
                | Role::Input(InputKind::Form)
        )
    });
    if let Some(r) = role {
        return Some(format!("::{}", r.token()));
    }
    // an alias of ::DROPDOWN, whose server-side part is the scenario's data
    picker_var(&[(false, source.to_string())]).map(|_| "::SCENARIO".into())
}

/// Why a statement can't read variable `name` (lower case), if it can't.
fn unreadable(name: &str, vars: &Vars) -> Option<Refusal> {
    if vars.ranges.contains(name) {
        return Some((
            ONE_VALUE,
            format!("getvariable('{name}') is a brushed range, which a flAPI view doesn't carry"),
        ));
    }
    if vars.known.contains(name) || name == "anofox_fg_slices" {
        return None;
    }
    let why = if name == "anofox_data" {
        "the data folder of anofox's own server: read from what the flAPI connection attaches"
    } else if name.starts_with("__claim") {
        "the signed-in viewer's claim, which only anofox's own server sets"
    } else {
        "not set by an input, a click or a SET VARIABLE of this script"
    };
    Some((
        "flapi/unknown-variable",
        format!("getvariable('{name}'): {why}"),
    ))
}

/// The first item of `source`'s select list whose columns the plan can't name.
/// It names them by position, so none may become several. With a `*` they keep
/// DuckDB's names, but the role rewrite has made `margin::METRIC` a `c<i>`.
fn nameless(p: &Panel, source: &str) -> Option<String> {
    let items = sql::select_items(source);
    let star = items.iter().any(sql::SelectItem::is_star);
    if star && p.roles.iter().any(|(_, r)| sql::keeps_columns(*r)) {
        return None;
    }
    let bad = |it: &sql::SelectItem| match star {
        true => it.role.is_some() && (it.name().is_some() || it.is_star() || several(&it.expr)),
        false => several(&it.expr),
    };
    items.into_iter().find(bad).map(|it| it.expr)
}

/// May DuckDB turn `expr` into several columns?
fn several(expr: &str) -> bool {
    let toks = lex::code_tokens(expr);
    let is = |i: usize, c: char| toks.get(i).is_some_and(|t| t.is_punct(expr, c));
    let word = |i: usize, w: &str| toks.get(i).is_some_and(|t| t.is_word(expr, w));
    // brackets open since a subquery began: that is one column
    let mut inside = 0;
    (0..toks.len()).any(|i| {
        let subquery = ["select", "from", "with", "values"]
            .iter()
            .any(|w| word(i + 1, w));
        if is(i, '(') && (inside > 0 || subquery) {
            inside += 1;
        } else if is(i, ')') && inside > 0 {
            inside -= 1;
        }
        let called = is(i + 1, '(')
            && lex::simple_ident(toks[i].text(expr)).is_some_and(|n| {
                ["unnest", "unlist", "columns"]
                    .iter()
                    .any(|f| n.eq_ignore_ascii_case(f))
            });
        inside == 0 && (called || (is(i, '.') && is(i + 1, '*')))
    })
}

/// What is worth a look on panel `p`; `renamed`: its columns that got another
/// name because theirs was taken.
fn warnings(p: &Panel, i: usize, renamed: &[(String, String)]) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut warn = |code, message| out.push(Finding::new(false, Some(i), (code, message)));
    if p.name.is_none() {
        warn(
            "flapi/unnamed-panel",
            "flAPI addresses this panel by its position, so its name changes when a panel is added \
             above it: name it with `-- @name <name>` above the statement"
                .into(),
        );
    }
    for (from, to) in renamed {
        warn(
            "flapi/duplicate-column",
            format!(
                "two columns are named `{from}`: this one is sent as `{to}`, which `redact-columns: \
                 [{from}]` does not match. Redact `{to}` too, or give it another name"
            ),
        );
    }
    if let Some(c) = &p.contract {
        warn(
            "flapi/packed-rows",
            format!(
                "{}() sends its rows as one JSON column: flAPI's `redact-columns` does not see the \
                 columns inside",
                c.macro_name
            ),
        );
    }
    out
}

/// The name of every statement that is a panel of the plan: its `-- @name`,
/// else `panel_<n>` by position, with a suffix when it is taken.
fn panel_names(panels: &[Panel], rows: &[Option<Vec<Map<String, Json>>>]) -> Vec<Option<String>> {
    // (an input or a tab is never one: their values must be constant)
    let is_panel = |i: usize| {
        !panels[i].setup
            && rows[i].is_none()
            && inputs::input_kind(&panels[i].roles).is_none()
            && panels[i].tab_kind() != Some(false)
    };
    let own = |p: &Panel| p.name.clone().filter(|n| sql::name::valid(n));
    let mut taken: HashSet<String> = HashSet::new();
    let mut out = vec![None; panels.len()];
    for i in (0..panels.len()).filter(|&i| is_panel(i)) {
        if let Some(n) = own(&panels[i]) {
            out[i] = Some(unique(&n, "_", &mut taken));
        }
    }
    for (k, i) in (0..panels.len()).filter(|&i| is_panel(i)).enumerate() {
        if out[i].is_none() {
            out[i] = Some(unique(&format!("panel_{}", k + 1), "_", &mut taken));
        }
    }
    out
}

/// `name`, or `name<sep>2`, `name<sep>3`, … when that is taken (in any case).
fn unique(name: &str, sep: &str, taken: &mut HashSet<String>) -> String {
    let mut out = name.to_string();
    let mut n = 1;
    while !taken.insert(out.to_lowercase()) {
        n += 1;
        out = format!("{name}{sep}{n}");
    }
    out
}

/// The title of a ::TAB; `tabs`: those before it.
fn tab_title(
    p: &Panel,
    rows: Option<&[Map<String, Json>]>,
    tabs: &[(String, String, Vec<Json>)],
) -> Result<String, String> {
    let at = p.roles.iter().find(|(_, r)| *r == Role::Tab);
    let cell = rows.and_then(|r| r.first()?.values().nth(at?.0)?.as_str());
    let title =
        cell.ok_or("a ::TAB needs a plain text: flAPI lists the tabs without running a query")?;
    if tabs.iter().any(|t| t.1 == title) {
        return Err(format!(
            "there is a tab `{title}` already, and the page knows a tab by its title"
        ));
    }
    Ok(title.to_string())
}

/// `This week's truck` → `this-week-s-truck`.
fn tab_id(title: &str, taken: &mut HashSet<String>) -> String {
    let slug = title
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let slug = if slug.is_empty() {
        format!("tab-{}", taken.len() + 1)
    } else {
        slug
    };
    unique(&slug, "-", taken)
}

/// The variables that statement `i` sets: an input's, or those of a click.
fn variables(
    panels: &[Panel],
    i: usize,
    rows: Option<&[Map<String, Json>]>,
    vars: &mut Vars,
) -> Result<(), Refusal> {
    let p = &panels[i];
    let has = |want: Role| p.roles.iter().any(|(_, r)| *r == want);
    if let Some(kind) = inputs::input_kind(&p.roles) {
        return input(p, kind, rows, vars);
    }
    if has(Role::SelectAs) {
        let value = vars::literal_value(p).ok_or_else(|| {
            (
                VARIABLE_NAME,
                "a ::SELECT_AS needs a plain text".to_string(),
            )
        })?;
        let sets = vars::select_as_prelude(&value).map_err(|e| (VARIABLE_NAME, e))?;
        if value.to_ascii_lowercase().contains("multi") && sets.contains("[]") {
            return Err(list_message("::SELECT_AS … multi"));
        }
        let text = if sets.contains("'[]'") { "[]" } else { "" };
        for name in vars::names_from_sets(&sets) {
            // a brushed range (`x_from`, `x_to`) stays NULL
            if name.ends_with("_from") || name.ends_with("_to") {
                vars.ranges.insert(name.to_lowercase());
            } else {
                vars.add(&name, "string", json!(text), None);
            }
        }
        vars.defaults
            .extend(sets.lines().map(|l| l.trim_end_matches(';').to_string()));
    }
    if has(Role::RowSelect) {
        if vars::literal_value(p).is_some_and(|v| v.eq_ignore_ascii_case("multi")) {
            return Err(list_message("::ROWSELECT 'multi'"));
        }
        for name in vars::rowselect_key(panels, i) {
            if valid_ident(&name) {
                vars.add(&name, "string", json!(""), None);
                vars.defaults.push(set_variable(&name, "''"));
            }
        }
    }
    if has(Role::Drill) {
        return Err(list_message("::DRILL"));
    }
    Ok(())
}

fn list_message(what: &str) -> Refusal {
    let message =
        format!("{what} sets a list or a range: a variable of a flAPI dashboard holds one value");
    (ONE_VALUE, message)
}

fn input(
    p: &Panel,
    kind: InputKind,
    rows: Option<&[Map<String, Json>]>,
    vars: &mut Vars,
) -> Result<(), Refusal> {
    let names = vars::input_names(p, kind);
    let shown = names.first().cloned().unwrap_or_default();
    match kind {
        InputKind::Multiselect => return Err(list_message(&format!("::MULTISELECT `{shown}`"))),
        InputKind::DateRange => return Err(list_message(&format!("::DATERANGE `{shown}`"))),
        InputKind::Period => return Err(list_message("::PERIOD")),
        _ => {}
    }
    let Some(rows) = rows else {
        return Err((
            "flapi/input-from-data",
            format!(
                "the input `{shown}` takes its values from a query, which flAPI does not run: \
             write them out, e.g. `SELECT v AS {} ::{} FROM (VALUES ('a'), ('b')) t(v)`",
                if valid_ident(&shown) { &shown } else { "name" },
                p.roles
                    .iter()
                    .find(|(_, r)| matches!(r, Role::Input(_)))
                    .map_or("DROPDOWN", |(_, r)| r.token()),
            ),
        ));
    };
    if !valid_ident(&shown) {
        return Err((
            VARIABLE_NAME,
            format!("the input `{shown}` needs a name of at most 64 letters, digits and _ (`AS region`)"),
        ));
    }
    let idx = inputs::input_index(&p.roles);
    let cell = |r: &Map<String, Json>| r.values().nth(idx).cloned().unwrap_or(Json::Null);
    let sets = inputs::input_defaults_with(kind, idx, inputs::default_index(&p.roles), rows);
    let choice = matches!(kind, InputKind::Dropdown | InputKind::Buttons);
    // the value the default statement sets: the marked row's, else the first
    let marked = inputs::default_index(&p.roles)
        .filter(|_| choice)
        .and_then(|d| {
            rows.iter()
                .find(|r| r.values().nth(d).is_some_and(inputs::truthy))
        });
    let mut default = marked.or(rows.first()).map(cell).unwrap_or(Json::Null);
    let values: Vec<Json> = rows.iter().map(cell).collect();
    if choice && values.iter().any(Json::is_null) {
        let message = format!(
            "`{shown}` has the option NULL, which a flAPI view can't carry: write `''` or `'all'`"
        );
        return Err(("flapi/null-option", message));
    }
    // (free text stays text, even if it starts as `2026`)
    let all = |is: fn(&Json) -> bool| choice && !values.is_empty() && values.iter().all(is);
    let ty = match kind {
        InputKind::Toggle => {
            default = json!(inputs::truthy(&default));
            "boolean"
        }
        // a typed 2.5 is as good as a 2
        InputKind::Number => "number",
        _ if all(Json::is_i64) => "integer",
        _ if all(Json::is_number) => "number",
        _ if all(Json::is_boolean) => "boolean",
        _ => "string",
    };
    if ty == "string" && !default.is_string() {
        default = match default {
            Json::Null => json!(""),
            v => json!(v.to_string()),
        };
    }
    vars.add(&shown, ty, default, choice.then_some(values));
    vars.defaults.extend(sets);
    Ok(())
}

/// What a panel shows, for flAPI and the model.
fn kind(p: &Panel) -> String {
    if let Some(c) = &p.contract {
        return c.macro_name.clone();
    }
    let mut roles = p.roles.iter().map(|(_, r)| *r);
    let main = roles.clone().find(|r| skeleton::shows_data(*r));
    match main.or_else(|| roles.next()) {
        Some(Role::Metric(_)) => "metric".into(),
        Some(Role::Table | Role::Record) | None => "table".into(),
        Some(r) => r.token().to_lowercase(),
    }
}

type PlannedPanel = (Json, Option<Vec<String>>, Vec<(String, String)>);

/// The contract's panel object, and the page's names of its columns (`None`:
/// the page takes them as they come).
///
/// Third: `(name, new name)` of the columns whose name another one has.
fn panel(p: &Panel, name: &str, source: &str) -> PlannedPanel {
    let items = sql::select_items(source);
    let text = |want: &[Role]| -> String {
        items
            .iter()
            .filter(|it| it.role.is_some_and(|r| want.contains(&r)))
            .find_map(|it| {
                let rows = literal::rows(&format!("SELECT {} AS c0", it.expr))?;
                Some(rows[0]["c0"].as_str()?.to_string())
            })
            .unwrap_or_default()
    };
    let kpi = p.roles.iter().any(|(_, r)| matches!(r, Role::Metric(_)));
    let title = match text(&[Role::Title]) {
        t if t.is_empty() && kpi => text(&[Role::Label]),
        t => t,
    };
    let sql_text = p.sql.trim().trim_end_matches(';').trim_end();
    let own = own_columns(p, &items);
    let mut roles = Map::new();
    // the author's names (flAPI's redact-columns matches them), `c<i>` for a
    // column without one: DuckDB would name it by its SQL text
    let sources: Option<Vec<Option<String>>> = match &own {
        Some(own) if p.contract.is_some() => Some(vec![None; own.len()]),
        Some(own) => Some(
            (0..own.len())
                .map(|i| items.get(i).and_then(|it| it.name()))
                .collect(),
        ),
        None if items.is_empty() || items.iter().any(sql::SelectItem::is_star) => None,
        None => Some(items.iter().map(sql::SelectItem::name).collect()),
    };
    let mut renamed = Vec::new();
    let (sql_text, named): (String, Vec<String>) = match sources {
        Some(sources) => {
            let mut taken = HashSet::new();
            let out: Vec<String> = sources
                .into_iter()
                .enumerate()
                .map(|(i, n)| {
                    let own = n.is_some();
                    let n = n.unwrap_or_else(|| format!("c{i}"));
                    let out = unique(&n, "_", &mut taken);
                    if own && out != n {
                        renamed.push((n, out.clone()));
                    }
                    out
                })
                .collect();
            let list: Vec<String> = out.iter().map(|n| quote_ident(n)).collect();
            (
                format!("SELECT * FROM ({sql_text}) AS t({})", list.join(", ")),
                out,
            )
        }
        None => {
            // DuckDB calls the second `margin` of `SELECT *, margin` so
            if items.iter().any(|it| it.expr == "*") {
                let bare = items.iter().filter(|it| it.alias.is_none());
                renamed.extend(bare.filter_map(|it| Some((it.name()?, it.name()? + "_1"))));
            }
            (sql_text.to_string(), Vec::new())
        }
    };
    for (i, r) in &p.roles {
        let column = named
            .get(*i)
            .cloned()
            .or_else(|| items.get(*i).and_then(|it| it.name()))
            .unwrap_or_else(|| format!("c{i}"));
        roles.insert(column, json!(r.token()));
    }
    let panel = json!({
        "name": name,
        "title": title,
        "subtitle": text(&[Role::Subtitle]),
        "kind": kind(p),
        "sql": sql_text,
        "roles": roles,
    });
    (panel, own, renamed)
}

/// The names the role rewrite gave a panel's columns, in order. `None` when it
/// kept the author's (a table) or when they can't be counted (`*`).
fn own_columns(p: &Panel, items: &[sql::SelectItem]) -> Option<Vec<String>> {
    let kept = p.roles.iter().any(|(_, r)| sql::keeps_columns(*r));
    if kept || items.is_empty() || items.iter().any(sql::SelectItem::is_star) {
        return None;
    }
    // the select list of the panel's SQL; a ::MONEY_SCALE put around it by the
    // statement above adds one column at the end
    let scale = p
        .roles
        .iter()
        .find(|(i, r)| *r == Role::MoneyScale && *i == items.len())
        .is_some();
    let n = items.len() + usize::from(scale) + usize::from(p.contract.is_some());
    let markdown = p.roles.iter().any(|(_, r)| *r == Role::Markdown);
    Some(
        (0..n)
            .map(|i| match items.get(i) {
                Some(it) if markdown && it.role.is_none() => match it.name() {
                    Some(name) => format!("{}{name}", sql::MD_PREFIX),
                    None => format!("c{i}"),
                },
                _ => format!("c{i}"),
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    /// A code renamed in the lint must not drop out of flAPI's check unseen.
    #[test]
    fn every_code_from_text_is_one_of_the_lints() {
        let lint = include_str!("lint.rs");
        for code in super::FROM_TEXT {
            assert!(lint.contains(&format!("\"{code}")), "{code}");
        }
    }
}
