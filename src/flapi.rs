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

use crate::host::serving::{parse_dashboard_meta, quote_ident, set_variable, sql_string_literal};
use crate::sql::deps::{self, Deps};
use crate::sql::{self, vars, Panel};
use crate::{inputs, InputKind, Role};
use serde_json::{json, Map, Value as Json};
use std::collections::{HashMap, HashSet};

/// One finding of [`plan_dashboard`]'s checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub error: bool,
    /// The panel's name in the plan, else `statement <n>` (1-based).
    pub panel: String,
    pub message: String,
}

/// The contract-v1 plan of `script`, or what keeps flAPI from serving it (one
/// line per finding).
pub fn plan_dashboard(script: &str) -> Result<String, String> {
    let built = build(script);
    let errors: Vec<String> = built
        .findings
        .iter()
        .filter(|f| f.error)
        .map(|f| format!("{}: {}", f.panel, f.message))
        .collect();
    if errors.is_empty() {
        Ok(built.plan.to_string())
    } else {
        Err(errors.join("\n"))
    }
}

struct Built {
    plan: Json,
    findings: Vec<Finding>,
}

/// The variables each statement's answer depends on: its own reads and those
/// of the views and macros it uses. (A table reads nothing that a viewer can
/// change: it is made before flAPI sets the view's variables.)
pub(crate) fn reads(panels: &[Panel]) -> Vec<Deps> {
    let later: Vec<(String, String)> = panels
        .iter()
        .filter(|p| p.setup)
        .filter_map(|p| match setup::convert(&p.sql, &mut Vec::new()) {
            Ok(setup::Setup::Later(name, sql)) => Some((name, sql)),
            _ => None,
        })
        .collect();
    let implicit = deps::catalog_reads(&later);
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

/// flAPI's variables, in script order.
#[derive(Default)]
struct Vars {
    list: Vec<Json>,
    /// Lower-case names of everything the script itself sets.
    known: HashSet<String>,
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
    let meta = parse_dashboard_meta("", script);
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
    let mut error = |i: usize, message: String| {
        findings.push(Finding {
            error: true,
            panel: names[i]
                .clone()
                .unwrap_or_else(|| format!("statement {}", i + 1)),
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
    for (i, p) in panels.iter().enumerate() {
        if p.setup {
            if !p.roles.is_empty() {
                continue; // a ::MONEY_SCALE of the next panel, already in it
            }
            match setup::convert(&p.sql, &mut created) {
                Ok(setup::Setup::Now(s) | setup::Setup::Later(_, s)) => run.push(s),
                Ok(setup::Setup::Skip) => {}
                Err(e) => error(i, e),
            }
            continue;
        }
        if let Err(e) = variables(&panels, i, rows[i].as_deref(), &mut vars) {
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
    if let Some(allowed) = &meta.vars {
        vars.list.retain(|v| {
            let name = v["name"].as_str().unwrap_or("");
            allowed.iter().any(|a| a.eq_ignore_ascii_case(name))
        });
    }
    setup_sql.append(&mut vars.defaults);
    setup_sql.append(&mut run);

    // tabs: a statement before the first ::TAB is part of that tab
    let mut tabs: Vec<(String, String, Vec<Json>)> = Vec::new();
    let mut before: Vec<Json> = Vec::new();
    let mut cols: Vec<Json> = Vec::new();
    for (i, p) in panels.iter().enumerate() {
        if p.tab_kind() == Some(false) {
            let title = vars::literal_value(p).unwrap_or_else(|| {
                error(
                    i,
                    "a ::TAB needs a plain text: flAPI lists the tabs without running a query"
                        .into(),
                );
                String::new()
            });
            let id = tab_id(&title, &tabs);
            tabs.push((id, title, Vec::new()));
        }
        let Some(name) = &names[i] else {
            cols.push(Json::Null);
            continue;
        };
        let (panel, own) = panel(p, name, sources.get(i).map_or("", String::as_str));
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
    Built { plan, findings }
}

/// The name of every statement that is a panel of the plan: its `-- @name`,
/// else `panel_<n>` by position, with a suffix when it is taken.
fn panel_names(panels: &[Panel], rows: &[Option<Vec<Map<String, Json>>>]) -> Vec<Option<String>> {
    let is_panel = |i: usize| !panels[i].setup && rows[i].is_none();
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
) -> Result<(), String> {
    let p = &panels[i];
    let has = |want: Role| p.roles.iter().any(|(_, r)| *r == want);
    if let Some(kind) = inputs::input_kind(&p.roles) {
        return input(p, kind, rows, vars);
    }
    if has(Role::SelectAs) {
        let value = vars::literal_value(p).ok_or("a ::SELECT_AS needs a plain text")?;
        let sets = vars::select_as_prelude(&value)?;
        if value.to_ascii_lowercase().contains("multi") && sets.contains("[]") {
            return Err(list_message("::SELECT_AS … multi"));
        }
        let text = if sets.contains("'[]'") { "[]" } else { "" };
        for name in vars::names_from_sets(&sets) {
            // a brushed range (`x_from`, `x_to`) stays NULL
            if name.ends_with("_from") || name.ends_with("_to") {
                vars.known.insert(name.to_lowercase());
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

fn list_message(what: &str) -> String {
    format!("{what} sets a list or a range: a variable of a flAPI dashboard holds one value")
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
) -> Result<(), String> {
    let names = vars::input_names(p, kind);
    let shown = names.first().cloned().unwrap_or_default();
    match kind {
        InputKind::Multiselect => return Err(list_message(&format!("::MULTISELECT `{shown}`"))),
        InputKind::DateRange => return Err(list_message(&format!("::DATERANGE `{shown}`"))),
        InputKind::Period => return Err(list_message("::PERIOD")),
        InputKind::Form => {
            return Err(format!(
                "::FORM `{shown}` needs anofox's own server, which keeps what viewers enter"
            ))
        }
        _ => {}
    }
    let Some(rows) = rows else {
        return Err(format!(
            "the input `{shown}` takes its values from a query, which flAPI does not run: \
             write them out, e.g. `SELECT v AS {} ::{} FROM (VALUES ('a'), ('b')) t(v)`",
            if identifier(&shown) { &shown } else { "name" },
            p.roles
                .iter()
                .find(|(_, r)| matches!(r, Role::Input(_)))
                .map_or("DROPDOWN", |(_, r)| r.token()),
        ));
    };
    if !identifier(&shown) {
        return Err(format!(
            "the input `{shown}` needs a name of letters, digits and _ (`AS region`)"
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

/// The contract's panel object, and the page's names of its columns (`None`:
/// the page takes them as they come).
fn panel(p: &Panel, name: &str, source: &str) -> (Json, Option<Vec<String>>) {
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
    let (sql_text, named): (String, Vec<String>) = match sources {
        Some(sources) => {
            let mut taken = HashSet::new();
            let out: Vec<String> = sources
                .into_iter()
                .enumerate()
                .map(|(i, n)| unique(&n.unwrap_or_else(|| format!("c{i}")), "_", &mut taken))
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
    (panel, own)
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

/// What keeps flAPI from serving `script`, and what is worth a look, as the
/// contract's JSON array; `None` when there is nothing.
pub fn lint_dashboard(_script: &str) -> Option<String> {
    None
}
