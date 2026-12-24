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

use crate::host::serving::{parse_dashboard_meta, quote_ident, set_variable, sql_string_literal};
use crate::sql::deps::{self, Deps};
use crate::sql::{self, lex, vars, Panel};
use crate::{inputs, lint, InputKind, Role};
use serde_json::{json, Map, Value as Json};
use std::collections::{BTreeSet, HashMap, HashSet};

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

struct Built {
    plan: Json,
    findings: Vec<Finding>,
    /// The panel name of each statement that is one.
    names: Vec<Option<String>>,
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

/// The variables each statement's answer depends on: its own reads and those
/// of the views and macros it uses. (A table reads nothing that a viewer can
/// change: it is made before flAPI sets the view's variables.)
pub(crate) fn reads(panels: &[Panel]) -> Vec<Deps> {
    let implicit = later_reads(panels);
    panels
        .iter()
        .map(|p| {
            if p.setup || literal::rows(&p.sql).is_some() {
                Deps::default()
            } else {
                deps::reads(&p.sql, &implicit)
            }
        })
        .collect()
}

/// The variables that each view and macro of the script reads, by name.
fn later_reads(panels: &[Panel]) -> HashMap<String, Deps> {
    let later: Vec<(String, String)> = panels
        .iter()
        .filter(|p| p.setup)
        .filter_map(|p| match setup::convert(&p.sql, &mut Vec::new()) {
            Ok(setup::Setup::Later(name, sql)) => Some((name, sql)),
            _ => None,
        })
        .collect();
    deps::catalog_reads(&later)
}

/// flAPI's variables, in script order.
#[derive(Default)]
struct Vars {
    list: Vec<Json>,
    /// Lower-case names of everything the script itself sets.
    known: HashSet<String>,
    /// Lower-case names of a click's ranges (`week_from`): always NULL here.
    ranges: HashSet<String>,
    /// `SET VARIABLE …` of the inputs and click variables.
    defaults: Vec<String>,
}

impl Vars {
    fn add(&mut self, name: &str, kind: &str, default: Json, options: Option<Vec<Json>>) {
        if !self.known.insert(name.to_lowercase()) {
            return;
        }
        let mut v = json!({"name": name, "type": kind, "default": default});
        if let Some(o) = options {
            v["options"] = Json::Array(o);
        }
        self.list.push(v);
    }
}

fn build(script: &str) -> Built {
    let meta = parse_dashboard_meta("", &skeleton::comments(script));
    let panels = sql::plan(script);
    let sources = sql::source_statements(script);
    let deps = reads(&panels);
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
        findings.push(Finding {
            error: true,
            stmt: None,
            code: "flapi/load",
            message,
        });
    }
    let mut error = |i: usize, (code, message): Refusal| {
        findings.push(Finding {
            error: true,
            stmt: Some(i),
            code,
            message,
        })
    };

    let mut vars = Vars::default();
    let mut setup_sql: Vec<String> = Vec::new();
    for p in &meta.params {
        let default = sql_string_literal(&p.default);
        setup_sql.push(set_variable(&p.name, &default));
        let options =
            (!p.allowed.is_empty()).then(|| p.allowed.iter().map(|a| json!(a)).collect::<Vec<_>>());
        vars.add(&p.name, "string", json!(p.default), options);
    }
    let mut created = Vec::new();
    let mut run: Vec<String> = Vec::new();
    // setup that reads its sources at once, for the check below
    let mut now: Vec<(usize, String)> = Vec::new();
    for (i, p) in panels.iter().enumerate() {
        if let Err(e) = setup::no_nested_write(&p.sql) {
            error(i, ("flapi/setup", e));
            continue;
        }
        if p.setup {
            if !p.roles.is_empty() {
                continue; // a ::MONEY_SCALE of the next panel, already in it
            }
            match setup::convert(&p.sql, &mut created) {
                Ok(setup::Setup::Now(s)) => {
                    vars.known
                        .extend(vars::set_variable_name(&p.sql).map(|n| n.to_lowercase()));
                    now.push((i, s.clone()));
                    run.push(s);
                }
                Ok(setup::Setup::Later(_, s)) => run.push(s),
                Ok(setup::Setup::Skip) => {}
                Err(e) => error(i, ("flapi/setup", e)),
            }
            continue;
        }
        if let Some(what) = server_only(p, sources.get(i).map_or("", String::as_str)) {
            let message =
                format!("{what} needs anofox's own server (`serve`): flAPI has no such service");
            error(i, (SERVER_ONLY, message));
            continue;
        }
        if let Some(item) = many_columns(sources.get(i).map_or("", String::as_str)) {
            let message = format!(
                "`{}` can become several columns, which moves the names of those after it: read it in a \
                 subquery or view and select its columns by name",
                setup::head(&item)
            );
            error(i, ("flapi/many-columns", message));
            continue;
        }
        if let Err(e) = variables(&panels, i, rows[i].as_deref(), &mut vars) {
            // one finding is enough: what it would set isn't unknown as well
            let own = vars::declared(std::slice::from_ref(p));
            vars.known
                .extend(own.into_iter().filter(|n| n != "anofox_data"));
            error(i, e);
        }
    }
    let reads_selected = deps.iter().any(|d| match d {
        Deps::Vars(v) => v.contains("selected"),
        Deps::All => false,
    });
    if reads_selected && vars.known.insert("selected".into()) {
        // what a click sets on a chart without a ::SELECT_AS of its own
        vars.list
            .push(json!({"name": "selected", "type": "string", "default": ""}));
        vars.defaults.push(set_variable("selected", "''"));
    }
    if sql::script_needs_viewer_state(script) {
        let at = panels.iter().position(|p| p.sql.contains("viewer_state"));
        let message =
            "viewer_state is kept by anofox's own server (`serve`): flAPI has no such table";
        // (a ::SUBMIT, which needs it too, is reported above)
        if let Some(i) = at {
            error(i, (SERVER_ONLY, message.into()));
        }
    }
    if let Some(allowed) = &meta.vars {
        vars.list.retain(|v| {
            let name = v["name"].as_str().unwrap_or("");
            allowed.iter().any(|a| a.eq_ignore_ascii_case(name))
        });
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
    let viewer: BTreeSet<String> = vars
        .list
        .iter()
        .filter_map(|v| Some(v["name"].as_str()?.to_lowercase()))
        .collect();
    let implicit = later_reads(&panels);
    for (i, s) in &now {
        let read = deps::reads(s, &implicit);
        if let Some(name) = viewer.iter().find(|n| !read.is_all() && read.contains(n)) {
            let message = format!(
                "this setup statement reads `{name}`, which a viewer sets: flAPI runs setup before it sets the \
                 view's variables, so it would always see the default. Make it a view, or read `{name}` in the panels"
            );
            error(*i, ("flapi/setup-reads-viewer", message));
        }
    }
    setup_sql.append(&mut vars.defaults);
    setup_sql.append(&mut run);

    // tabs: a statement before the first ::TAB is part of that tab
    let mut tabs: Vec<(String, String, Vec<Json>)> = Vec::new();
    let mut before: Vec<Json> = Vec::new();
    let mut cols: Vec<Json> = Vec::new();
    let mut warn: Vec<Finding> = Vec::new();
    for (i, p) in panels.iter().enumerate() {
        if p.tab_kind() == Some(false) {
            let title = vars::literal_value(p).unwrap_or_else(|| {
                let message =
                    "a ::TAB needs a plain text: flAPI lists the tabs without running a query";
                error(i, ("flapi/tab", message.into()));
                String::new()
            });
            let id = tab_id(&title, &tabs);
            tabs.push((id, title, Vec::new()));
        }
        let Some(name) = &names[i] else {
            cols.push(Json::Null);
            continue;
        };
        let (panel, own, renamed) = panel(p, name, sources.get(i).map_or("", String::as_str));
        warn.extend(warnings(p, i, &renamed));
        cols.push(own.map_or(Json::Null, |c| json!(c)));
        match tabs.last_mut() {
            Some(t) => t.2.push(panel),
            None => before.push(panel),
        }
    }
    if tabs.is_empty() {
        tabs.push(("main".into(), meta.title.clone(), Vec::new()));
    }
    tabs[0].2.splice(0..0, before);
    let client = json!({
        "v": 1,
        "script": skeleton::script(script),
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
    let plan = json!({
        "version": "1",
        "setup_sql": setup_sql.iter().map(|s| format!("{s};\n")).collect::<String>(),
        "vars": vars.list,
        "tabs": tabs
            .into_iter()
            .map(|(id, title, panels)| json!({"id": id, "title": title, "panels": panels}))
            .collect::<Vec<_>>(),
    });
    findings.append(&mut warn);
    Built {
        plan,
        findings,
        names,
    }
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
    let scenario = sql::cast_tokens(source)
        .iter()
        .any(|t| t.eq_ignore_ascii_case("SCENARIO"));
    scenario.then(|| "::SCENARIO".into())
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

/// The first item of `source`'s select list that DuckDB may turn into several
/// columns although it isn't a plain `*`: the plan names columns by position.
/// (With a `*` in the list, they keep DuckDB's names.)
fn many_columns(source: &str) -> Option<String> {
    let items = sql::select_items(source);
    if items.iter().any(sql::SelectItem::is_star) {
        return None;
    }
    let several = |expr: &str| {
        let toks: Vec<lex::Token> = lex::tokenize(expr)
            .into_iter()
            .filter(|t| !t.is_trivia())
            .collect();
        toks.windows(2).any(|w| {
            let called = w[1].is_punct(expr, '(')
                && lex::simple_ident(w[0].text(expr)).is_some_and(|n| {
                    ["unnest", "unlist", "columns"]
                        .iter()
                        .any(|f| n.eq_ignore_ascii_case(f))
                });
            called || (w[0].is_punct(expr, '.') && w[1].is_punct(expr, '*'))
        })
    };
    items.into_iter().map(|it| it.expr).find(|e| several(e))
}

/// What is worth a look on panel `p`; `renamed`: its columns that got another
/// name because theirs was taken.
fn warnings(p: &Panel, i: usize, renamed: &[(String, String)]) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut warn = |code: &'static str, message: String| {
        out.push(Finding {
            error: false,
            stmt: Some(i),
            code,
            message,
        })
    };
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

/// `This week's truck` → `this-week-s-truck`.
fn tab_id(title: &str, tabs: &[(String, String, Vec<Json>)]) -> String {
    let slug = title
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let slug = if slug.is_empty() {
        format!("tab-{}", tabs.len() + 1)
    } else {
        slug
    };
    unique(&slug, "-", &mut tabs.iter().map(|t| t.0.clone()).collect())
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
            if identifier(&name) {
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

/// A name flAPI accepts for a variable.
fn identifier(name: &str) -> bool {
    let mut cs = name.chars();
    cs.next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && cs.all(|c| c.is_ascii_alphanumeric() || c == '_')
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
                if identifier(&shown) { &shown } else { "name" },
                p.roles
                    .iter()
                    .find(|(_, r)| matches!(r, Role::Input(_)))
                    .map_or("DROPDOWN", |(_, r)| r.token()),
            ),
        ));
    };
    if !identifier(&shown) {
        return Err((
            VARIABLE_NAME,
            format!("the input `{shown}` needs a name of letters, digits and _ (`AS region`)"),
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
    let values: Vec<Json> = rows.iter().map(cell).filter(|v| !v.is_null()).collect();
    let ty = match kind {
        InputKind::Toggle => {
            default = json!(inputs::truthy(&default));
            "boolean"
        }
        // a typed 2.5 is as good as a 2
        InputKind::Number => "number",
        _ if values.iter().all(Json::is_i64) && !values.is_empty() => "integer",
        _ if values.iter().all(Json::is_number) && !values.is_empty() => "number",
        _ if values.iter().all(Json::is_boolean) && !values.is_empty() => "boolean",
        _ => "string",
    };
    if default.is_null() && ty == "string" {
        default = json!("");
    }
    vars.add(&shown, ty, default, choice.then_some(values));
    vars.defaults.extend(sets);
    Ok(())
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
    let kind = match (&p.contract, p.roles.iter().map(|(_, r)| *r)) {
        (Some(c), _) => c.macro_name.clone(),
        (None, mut roles) => {
            let main = roles
                .clone()
                .find(|r| skeleton::shows_data(*r))
                .or_else(|| roles.next());
            match main {
                Some(Role::Metric(_)) => "metric".into(),
                Some(Role::Table | Role::Record) => "table".into(),
                Some(r) => r.token().to_lowercase(),
                None => "table".into(),
            }
        }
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
        None => (sql_text.to_string(), Vec::new()),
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
        "kind": kind,
        "sql": sql_text,
        "roles": roles,
    });
    (panel, own, renamed)
}

/// The names the role rewrite gave a panel's columns, in order. `None` when it
/// kept the author's (a table) or when they can't be counted (`*`).
fn own_columns(p: &Panel, items: &[sql::SelectItem]) -> Option<Vec<String>> {
    let kept = p.roles.iter().any(|(_, r)| {
        matches!(
            r,
            Role::Table
                | Role::Record
                | Role::PagedTable
                | Role::Download(_)
                | Role::DiagramPalette
                | Role::DiagramCheck
        )
    });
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
