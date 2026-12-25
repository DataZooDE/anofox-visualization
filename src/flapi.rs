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
mod setup;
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
        .map(|d| {
            let error = d.severity == lint::Severity::Error;
            Finding::new(error, d.stmt.checked_sub(1), (d.code, d.message))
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
            let drawn = p.roles.iter().any(|(_, r)| shows_data(*r));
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
    let error = |i: usize, why: Refusal| Finding::new(true, Some(i), why);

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
            findings.push(error(i, e));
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
        let mut names = vars.names().map(str::to_lowercase);
        if let Some(name) = names.find(|n| read.contains(n)) {
            // (a name that is computed may be any)
            let reads = if read.is_all() { "may read" } else { "reads" };
            let message = format!(
                "this setup statement {reads} `{name}`, which a viewer sets: flAPI runs setup before it sets the \
                 view's variables, so it would always see the default. Make it a view, or read `{name}` in the panels"
            );
            let why = ("flapi/setup-reads-viewer", message);
            findings.push(Finding::new(!read.is_all(), Some(*i), why));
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
            findings.push(error(i, (SERVER_ONLY, message.into())));
        }
    }
    for (i, p) in panels.iter().enumerate() {
        if !p.requires.is_empty() {
            let message = "`-- @requires` can't be decided by flAPI, which has no data folder: leave the line out";
            findings.push(error(i, ("flapi/requires", message.into())));
        }
        if let Deps::Vars(read) = deps::reads(&p.sql, &HashMap::new()) {
            for name in &read {
                if let Some(refusal) = unreadable(name, &vars) {
                    findings.push(error(i, refusal));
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
                findings.push(error(i, ("flapi/tab", e)));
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
        findings.extend(warnings(p, i, &sources[i], &renamed));
        cols.push(own.map_or(Json::Null, |c| json!(c)));
        tabs[tab_of[i]].2.push(panel);
    }
    let client = json!({
        "v": 1,
        "script": skeleton::script(script, &sources, &panels, &deps),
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
            "the plan can't tell the column names around `{}`, and `redact-columns` could miss one: select every \
             column by name (no `*`, `COLUMNS`, `unnest`, `#2` or `BY NAME`), from a subquery or view if need be",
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

/// The first part of `source` that keeps the plan from telling the names of its
/// columns: the role rewrite has made each a `c<i>`, and it names them by
/// position. (A table's columns DuckDB names itself.)
fn nameless(p: &Panel, source: &str) -> Option<String> {
    if union_by_name(source) {
        return Some("UNION … BY NAME".into());
    }
    if is_table(p) {
        return None;
    }
    let items = sql::select_items(source);
    let star = items.iter().any(sql::SelectItem::is_star);
    let bad = |it: &sql::SelectItem| match it.is_star() {
        true => it.role.is_some(),
        false => several(it) || (star && it.name().is_some()),
    };
    items.into_iter().find(bad).map(|it| it.expr)
}

/// Did the role rewrite leave the columns of `p` as they are?
fn is_table(p: &Panel) -> bool {
    p.roles.iter().any(|(_, r)| sql::keeps_columns(*r))
}

/// The code tokens of `sql` that are in no subquery (whose brackets stay).
fn outside_subqueries(sql: &str) -> Vec<lex::Token> {
    let toks = lex::code_tokens(sql);
    let query = |t: &lex::Token| {
        let starts = ["select", "from", "with", "values"];
        starts.iter().any(|w| t.is_word(sql, w))
    };
    let mut inside = 0; // brackets open since a subquery began
    let mut out = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        let before = inside;
        if t.is_punct(sql, '(') && (inside > 0 || toks.get(i + 1).is_some_and(query)) {
            inside += 1;
        } else if t.is_punct(sql, ')') && inside > 0 {
            inside -= 1;
        }
        if before == 0 || inside == 0 {
            out.push(*t);
        }
    }
    out
}

/// Is there a `UNION [ALL] BY NAME` outside of brackets?
fn union_by_name(source: &str) -> bool {
    let mut depth = 0;
    let mut outside = String::new();
    for t in lex::code_tokens(source) {
        depth += i32::from(t.is_punct(source, '(')) - i32::from(t.is_punct(source, ')'));
        if depth == 0 {
            outside.push_str(&t.text(source).to_uppercase());
            outside.push(' ');
        }
    }
    ["", "ALL ", "DISTINCT "]
        .iter()
        .any(|all| outside.contains(&format!("UNION {all}BY NAME ")))
}

/// May DuckDB turn `item` into several columns, or (`#2`) name it like another?
fn several(item: &sql::SelectItem) -> bool {
    let expr = &*item.expr;
    let toks = outside_subqueries(expr);
    let called = |w: &[lex::Token]| {
        let name = lex::simple_ident(w[0].text(expr)).unwrap_or_default();
        let several = ["unnest", "unlist", "columns"];
        w[1].is_punct(expr, '(') && several.iter().any(|f| name.eq_ignore_ascii_case(f))
    };
    let bare = |t: &&lex::Token| !t.is_punct(expr, '(') && !t.is_punct(expr, ')');
    let bare: Vec<_> = toks.iter().filter(bare).collect();
    let position = matches!(bare[..], [hash, _] if hash.is_punct(expr, '#'));
    let star = bare
        .first()
        .is_some_and(|t| lex::is_star_item(&expr[t.start..]));
    star || (position && item.alias.is_none()) || toks.windows(2).any(called)
}

/// May a `*` or the like of `source` bring a second column of a name?
fn star_twins(source: &str) -> bool {
    let items = sql::select_items(source);
    let (stars, others): (Vec<_>, Vec<_>) =
        items.iter().partition(|it| it.is_star() || several(it));
    let from = lex::find_top_level_keyword(source, "FROM", 0).map_or("", |at| &source[at + 4..]);
    // `FROM a, b`: a comma ahead of the clauses that have some of their own
    let tables = lex::split_top_commas(from);
    let clauses = ["SELECT", "GROUP", "ORDER", "WINDOW"];
    let comma = tables.len() > 1 && lex::find_top_level_any(&tables[0], &clauses, 0).is_none();
    let toks = outside_subqueries(source);
    let joined = comma || toks.iter().any(|t| t.is_word(source, "JOIN"));
    let named = joined || others.iter().any(|it| it.name().is_some());
    // `COLUMNS('m.*') AS q`: all have that name
    let one_name = stars.iter().any(|it| it.is_star() && it.alias.is_some());
    stars.len() > 1 || one_name || (stars.len() == 1 && named)
}

/// What is worth a look on panel `p`; `renamed`: its columns that got another
/// name because theirs was taken.
fn warnings(p: &Panel, i: usize, source: &str, renamed: &[(String, String)]) -> Vec<Finding> {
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
    if star_twins(source) {
        warn(
            "flapi/duplicate-column",
            "`*`, `unnest` or `#2` may bring a second column of a name: it is sent as `<name>_1`, which \
             `redact-columns: [<name>]` does not match. Select the columns by name, or use `* REPLACE (…)`"
                .into(),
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

/// `name`, or `name<sep>1`, `name<sep>2`, … when that is taken (in any case):
/// DuckDB's way for columns.
fn unique(name: &str, sep: &str, taken: &mut HashSet<String>) -> String {
    let mut out = name.to_string();
    let mut n = 0;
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
        if sets.contains("[]::VARCHAR[]") {
            return Err(list_message("::SELECT_AS … multi"));
        }
        for (name, set) in vars::names_from_sets(&sets).iter().zip(sets.lines()) {
            // a brushed range (`x_from`, `x_to`) stays NULL
            if set.ends_with("NULL;") {
                vars.ranges.insert(name.to_lowercase());
            } else {
                let evidence = set.ends_with("'[]';");
                vars.add(
                    name,
                    "string",
                    json!(if evidence { "[]" } else { "" }),
                    None,
                );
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
    let mark = inputs::default_index(&p.roles);
    let sets = inputs::input_defaults_with(kind, idx, mark, rows);
    let choice = matches!(kind, InputKind::Dropdown | InputKind::Buttons);
    // the value the default statement sets: the marked row's, else the first
    let mark = mark.filter(|_| choice);
    let marked = |r: &&Map<String, Json>| r.values().nth(mark?).map(inputs::truthy);
    let first = rows
        .iter()
        .find(|r| marked(r) == Some(true))
        .or(rows.first());
    let mut default = first.map(cell).unwrap_or(Json::Null);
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
    let main = roles.clone().find(|r| shows_data(*r));
    match main.or_else(|| roles.next()) {
        Some(Role::Metric(_)) => "metric".into(),
        Some(Role::Table | Role::Record) | None => "table".into(),
        Some(r) => r.token().to_lowercase(),
    }
}

/// Is `role` one whose panel shows data (and so is a panel of its own, even
/// when its rows are constant)?
fn shows_data(role: Role) -> bool {
    role.category() == "chart"
        || matches!(
            role,
            Role::Metric(_) | Role::Table | Role::Record | Role::PagedTable
        )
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
    // the author's names (flAPI's redact-columns matches them), `c<i>` for an
    // expression
    let mut named: Vec<Option<String>> = items.iter().map(sql::SelectItem::name).collect();
    if let Some(c) = p.contract.as_ref().filter(|c| c.rows < named.len()) {
        named.splice(c.rows..=c.rows, [None, None]); // the call has become two
    }
    named.resize(own.as_ref().map_or(named.len(), Vec::len), None);
    let mut taken = HashSet::new();
    let mut renamed = Vec::new();
    let columns: Vec<String> = named
        .into_iter()
        .enumerate()
        .map(|(i, n)| {
            let column = n.clone().unwrap_or_else(|| format!("c{i}"));
            let out = unique(&column, "_", &mut taken);
            renamed.extend(n.filter(|n| *n != out).map(|n| (n, out.clone())));
            out
        })
        .collect();
    let sql_text = match own {
        Some(_) => {
            let list: Vec<String> = columns.iter().map(|n| quote_ident(n)).collect();
            format!("SELECT * FROM ({sql_text}) AS t({})", list.join(", "))
        }
        None => name_expressions(sql_text, p, &items, &columns),
    };
    for (i, r) in &p.roles {
        let column = columns.get(*i).cloned();
        let column = column.unwrap_or_else(|| format!("c{i}"));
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

/// The SQL of a table, whose `columns` have the author's names, with an `AS` at
/// its expressions: DuckDB would name them by their text. (If one has a name
/// that `items` misses, this is a syntax error and not a column that
/// redact-columns misses.)
fn name_expressions(sql: &str, p: &Panel, items: &[sql::SelectItem], columns: &[String]) -> String {
    // a ::MONEY_SCALE statement has put its SELECT around the table's
    let from = lex::find_top_level_keyword(sql, "FROM", 0).map(|at| at + "FROM (".len());
    if let (Some(own), Some(at)) = (sql.strip_suffix(") __ms"), from) {
        let own = name_expressions(&own[at..], p, items, columns);
        return format!("{}{own}) __ms", &sql[..at]);
    }
    let span = sql::select_list_spans(sql).first().copied();
    let Some((from, to)) = span.filter(|_| is_table(p)) else {
        return sql.to_string();
    };
    let list = lex::split_top_commas(&sql[from..to]);
    if list.len() != items.len() {
        return sql.to_string();
    }
    let named = list.iter().zip(items).enumerate().map(|(i, (text, it))| {
        let text = text.trim();
        match it.name() {
            None if !it.is_star() && !several(it) => {
                format!("{text} AS {}", quote_ident(&columns[i]))
            }
            _ => text.to_string(),
        }
    });
    let named = named.collect::<Vec<_>>().join(", ");
    format!("{} {named} {}", &sql[..from], &sql[to..])
}

/// The names the role rewrite gave a panel's columns, in order. `None` when it
/// kept the author's (a table) or when they can't be counted (`*`).
fn own_columns(p: &Panel, items: &[sql::SelectItem]) -> Option<Vec<String>> {
    if is_table(p) || items.is_empty() || items.iter().any(sql::SelectItem::is_star) {
        return None;
    }
    // the select list of the panel's SQL; a ::MONEY_SCALE put around it by the
    // statement above adds one column at the end
    let scale = p
        .roles
        .iter()
        .any(|(i, r)| *r == Role::MoneyScale && *i == items.len());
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
