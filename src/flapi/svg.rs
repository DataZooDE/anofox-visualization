//! `anofox_render_dashboard_svg(script, tab, view)` (#1578): one tab of a
//! dashboard as a picture, for a host that blocks WebAssembly.
//!
//! flAPI shows the tab's tables itself, below the picture. Everything runs in
//! the order flAPI runs a panel in: the plan's setup, the view's variables,
//! the queries.

use super::{kind, planned, Built};
use crate::dashboard::{render_dashboard, DashboardOptions, DataProvider};
use crate::host::serving::{scalar_literal, set_variable, sql_string_literal};
use crate::roles::is_directive_panel;
use crate::sql::lex::{code_tokens, simple_ident, TokKind};
use crate::sql::{self, Panel};
use crate::Value;
use serde_json::{Map, Value as Json};
use std::collections::{HashMap, HashSet};

/// Runs one SQL text (setup: several statements). A query's answer is
/// `{"types": {"<column>": "<DuckDB type>"}, "rows": [{…}]}`; that of a
/// statement without rows is not read.
pub type Run<'a> = dyn FnMut(&str) -> Result<String, String> + 'a;

const HIDDEN: &str = "This panel uses data that is not shown to you.";
const FAILED: &str = "This panel could not be loaded.";

/// The picture of tab `tab` with the variables of `view`, flAPI's view as JSON:
/// `{"vars": {"region": "EU"}, "redact": ["margin"]}`. `redact` holds the
/// dashboard's `redact-columns` and must be there, if empty: a flAPI that
/// doesn't send it can't tell us what to hide.
pub fn render_dashboard_svg(
    script: &str,
    tab: &str,
    view: &str,
    run: &mut Run,
) -> Result<String, String> {
    let view: Json =
        serde_json::from_str(view).map_err(|e| format!("the view is not valid JSON: {e}"))?;
    let redact = redacted(&view)?;
    let built = planned(script)?;
    let sets = view_variables(&view, &built.plan)?;
    let only = drawn_statements(tab, &built)?;

    let setup = built.plan["setup_sql"].as_str().unwrap_or("");
    if !setup.is_empty() {
        run(setup)?;
    }
    for (name, value) in &sets {
        run(&set_variable(name, value))?;
    }

    let panels = &built.panels;
    let hidden: Vec<usize> = (0..panels.len())
        .filter(|&i| !panels[i].setup && names_one(&panels[i], &built.sources[i], &redact))
        .collect();
    let mut cards: HashMap<usize, &str> = hidden
        .iter()
        .filter(|&&i| only.contains(&i) && !is_directive_panel(&panels[i].roles))
        .map(|&i| (i, HIDDEN))
        .collect();
    let mut db = Db {
        run,
        setup: panels
            .iter()
            .filter(|p| p.setup)
            .map(|p| p.sql.clone())
            .collect(),
        hidden: hidden.iter().map(|&i| panels[i].sql.clone()).collect(),
        redact,
        answers: HashMap::new(),
    };
    let opts = DashboardOptions {
        only: Some(only),
        vars: sets
            .into_iter()
            .map(|(n, v)| (n.to_lowercase(), v))
            .collect(),
        ..Default::default()
    };
    let first = render_dashboard(&with_cards(script, &cards), &mut db, &opts)?;
    let failed: Vec<usize> = first
        .dropped
        .iter()
        .filter(|d| !d.optional)
        .map(|d| d.stmt)
        .collect();
    if failed.is_empty() {
        return Ok(fit_width(&first.svg));
    }
    // once more with a card in each gap; the database is not asked again
    cards.extend(failed.into_iter().map(|i| (i, FAILED)));
    let second = render_dashboard(&with_cards(script, &cards), &mut db, &opts)?;
    Ok(fit_width(&second.svg))
}

/// The picture as wide as its place in the page, not its 1200 pixels: a chat's
/// frame is narrower, and would cut it off. Its height follows from `viewBox`.
fn fit_width(svg: &str) -> String {
    let (root, rest) = svg.split_at(svg.find('>').unwrap_or(0));
    let attributes = root.split(' ').filter(|a| !a.starts_with("height=\""));
    let sized: Vec<&str> = attributes
        .map(|a| {
            if a.starts_with("width=\"") {
                "width=\"100%\""
            } else {
                a
            }
        })
        .collect();
    sized.join(" ") + rest
}

/// The view's `redact`, in lower case.
fn redacted(view: &Json) -> Result<HashSet<String>, String> {
    view["redact"]
        .as_array()
        .and_then(|a| a.iter().map(|c| Some(c.as_str()?.to_lowercase())).collect())
        .ok_or_else(|| {
            "the view has no `redact` list of column names: this flAPI is too old to say which columns \
             the picture must not show. Update flAPI"
                .into()
        })
}

/// The view's variables with their values as SQL literals.
fn view_variables(view: &Json, plan: &Json) -> Result<Vec<(String, String)>, String> {
    let Some(vars) = view.get("vars").filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    let vars = vars
        .as_object()
        .ok_or("the view's `vars` is not an object")?;
    vars.iter()
        .map(|(name, value)| {
            let mut known = plan["vars"].as_array().into_iter().flatten();
            if !known.any(|v| v["name"] == name.as_str()) {
                return Err(format!(
                    "the view sets `{name}`, which this dashboard does not have"
                ));
            }
            let literal = scalar_literal(value).map_err(|e| format!("the view's `{name}`: {e}"))?;
            Ok((name.clone(), literal))
        })
        .collect()
}

/// The statements to draw for tab `tab`: those of that tab but its tables, and
/// not the ::TAB itself. The host shows both.
fn drawn_statements(tab: &str, built: &Built) -> Result<Vec<usize>, String> {
    let mut tabs = built.plan["tabs"].as_array().into_iter().flatten();
    let at = tabs
        .position(|t| t["id"] == tab)
        .ok_or_else(|| format!("this dashboard has no tab `{tab}`"))?;
    let drawn = |i: &usize| {
        let p = &built.panels[*i];
        built.tabs[*i] == at && p.tab_kind() != Some(false) && kind(p) != "table"
    };
    Ok((0..built.panels.len()).filter(drawn).collect())
}

/// Does statement `p` name a redacted column: read it, or call one of its own
/// so? (`redact` in lower case)
fn names_one(p: &Panel, source: &str, redact: &HashSet<String>) -> bool {
    /// `plot`: the words inside a call's texts too (`y := 'margin'`)
    fn names(text: &str, plot: bool, redact: &HashSet<String>) -> bool {
        let toks = code_tokens(text);
        let mut depth = 0;
        toks.iter().any(|t| match t.kind {
            TokKind::Word | TokKind::QuotedIdent => {
                simple_ident(t.text(text)).is_some_and(|n| redact.contains(&n.to_lowercase()))
            }
            // `struct_extract(t, 'margin')`, `t['margin']`; a title may say the word
            TokKind::String if depth > 0 => {
                let inner = t.text(text).trim_matches(['\'', '$']);
                redact.contains(&inner.to_lowercase()) || (plot && names(inner, false, redact))
            }
            TokKind::Punct => {
                match t.text(text) {
                    "(" | "[" => depth += 1,
                    ")" | "]" => depth -= 1,
                    _ => {}
                }
                // `#2`: a column by its position, which may be a redacted one
                t.is_punct(text, '#')
            }
            _ => false,
        })
    }
    let plot = p.contract.is_some();
    !redact.is_empty() && (names(source, plot, redact) || names(&p.sql, plot, redact))
}

/// `script` with a text card in place of some statements.
fn with_cards(script: &str, cards: &HashMap<usize, &str>) -> String {
    if cards.is_empty() {
        return script.to_string();
    }
    let mut out = String::new();
    let mut at = 0;
    for raw in sql::split_statements(script) {
        let empty = sql::strip_comments(&raw).trim().is_empty();
        match cards.get(&at).filter(|_| !empty) {
            Some(text) => out.push_str(&format!("SELECT {} ::MARKDOWN", sql_string_literal(text))),
            None => out.push_str(&raw),
        }
        out.push_str("\n;\n");
        at += usize::from(!empty);
    }
    out
}

type Columns = Vec<(String, Vec<Value>)>;

/// The database as [`render_dashboard`] sees it: setup has run, redacted
/// columns are empty, and no query is asked twice.
struct Db<'a, 'b> {
    run: &'a mut Run<'b>,
    /// The script's own setup statements.
    setup: HashSet<String>,
    /// The queries that name a redacted column.
    hidden: HashSet<String>,
    redact: HashSet<String>,
    answers: HashMap<String, Result<Columns, String>>,
}

impl DataProvider for Db<'_, '_> {
    fn execute(&mut self, sql: &str) -> Result<(), String> {
        if self.setup.contains(sql) {
            return Ok(());
        }
        (self.run)(sql).map(|_| ())
    }

    fn query(&mut self, sql: &str) -> Result<Columns, String> {
        if self.hidden.contains(sql) {
            return Err("hidden".into());
        }
        if let Some(a) = self.answers.get(sql) {
            return a.clone();
        }
        let a = (self.run)(sql).and_then(|text| self.columns(&text));
        self.answers.insert(sql.to_string(), a.clone());
        a
    }
}

impl Db<'_, '_> {
    fn columns(&self, answer: &str) -> Result<Columns, String> {
        type Rows = Vec<Map<String, Json>>;
        let mut a: Json = serde_json::from_str(answer).map_err(|e| e.to_string())?;
        let mut rows: Rows = serde_json::from_value(a["rows"].take()).map_err(|e| e.to_string())?;
        let types: HashMap<String, String> =
            serde_json::from_value(a["types"].take()).map_err(|e| e.to_string())?;
        if !self.redact.is_empty() {
            rows.iter_mut().for_each(|r| self.clear(r));
        }
        Ok(sql::result_columns_typed(&rows, &types))
    }

    /// Empties the redacted columns that came with a `*`, and the fields of
    /// that name inside a value.
    fn clear(&self, row: &mut Map<String, Json>) {
        for (name, v) in row.iter_mut() {
            if self.redact.contains(&name.to_lowercase()) {
                *v = Json::Null;
            } else {
                self.clear_in(v);
            }
        }
    }

    fn clear_in(&self, v: &mut Json) {
        match v {
            Json::Object(o) => self.clear(o),
            Json::Array(a) => a.iter_mut().for_each(|v| self.clear_in(v)),
            _ => {}
        }
    }
}
