//! SQL parsing: strip comments, split statements, and pull `::ROLE`
//! casts off the SELECT list. Shared by the native `dashboard` bin, `serve`,
//! the DuckDB extension and the wasm binding so every host behaves identically.
//!
//! All SQL surgery goes through one lexer ([`lex`]), so quotes, `''`/`""`
//! escapes, `E''` strings, `$$`/`$tag$` strings and `--`/`/* */` comments are
//! handled consistently everywhere.
//!
//! ## Which statements are panels
//!
//! Only **query statements** — those whose first keyword is `SELECT`, `WITH`
//! or `FROM` (or that start with `(`) — are inspected for role casts; DDL/DML
//! (`CREATE … AS SELECT`, `INSERT … SELECT`, `SET`, …) is always setup. In a
//! query the **main** `SELECT` list is the first `SELECT` at bracket depth 0,
//! so a leading `WITH` CTE list works (`WITH t AS (…) SELECT x::XAXIS …`).
//!
//! ## Role tokens that are also SQL types
//!
//! `::DATE`, `::TEXT`, `::STRING`, `::NUMERIC` (inputs) and `::MAP`,
//! `::GEOMETRY` (maps) are both DuckDB types and roles
//! ([`crate::roles::SQL_TYPE_TOKENS`]). They are roles only in a query
//! statement, and then:
//! - `::MAP`/`::GEOMETRY` are always the map role;
//! - the input tokens are roles only when the SELECT is an **input
//!   statement** — no other unambiguous role except `::HINT`/`::LABEL`/
//!   `::TITLE`. In a chart panel (`SELECT day::DATE, n::BARCHART …`) they stay
//!   real casts;
//! - inside a `::TABLE`/`::PAGED`/`::DOWNLOAD_*`/`::DATERANGE` panel they stay
//!   real casts.
//!
//! Chain a role after a type cast to get both: `ts::DATE::XAXIS`.

pub mod ask;
pub mod condition;
pub mod contract_call;
pub mod deps;
pub mod lex;
pub mod lint_allow;
pub mod materialize;
pub mod name;
pub mod question;
pub mod requires;
pub mod shared;
pub mod show_if;
pub mod steps;
pub mod vars;
pub mod views;

pub use contract_call::ContractPanel;
pub use lex::{split_top_commas, strip_comments, trailing_alias};
pub use steps::StepAt;
pub use views::ViewAt;

use crate::roles::is_sql_type_token;
use crate::{parse_role, Column, InputKind, Kind, Role};
use ggplot_rs::prelude::Value;

/// A planned statement: either setup (run for effect) or a panel (rewritten SQL
/// plus the role each output column plays).
pub struct Panel {
    pub setup: bool,
    /// SQL with the `::ROLE` casts rewritten to `AS c{i}` aliases.
    pub sql: String,
    pub roles: Vec<(usize, Role)>,
    /// Human display name per charted-measure column (`AS alias`, or the bare
    /// column name) keyed by output position — used to label combo legends.
    pub names: Vec<(usize, String)>,
    /// A contract plot call (`SELECT anofox_plot_terms(t) FROM … t`), rewritten
    /// to return the rows + arguments as JSON — see [`contract_call`].
    pub contract: Option<ContractPanel>,
    /// Optional inputs (`-- @requires <path> | <alternative>, …` comment
    /// lines above the statement, see [`requires`]): when one is missing the
    /// statement is skipped and its panel reads "Not available" instead of an
    /// error.
    pub requires: Vec<requires::Requirement>,
    /// What is malformed in those lines (`dashboard --check` reports it).
    pub requires_issues: Vec<(&'static str, String)>,
    /// Variable names a `-- @shared <name>, …` comment above the statement
    /// names as deliberately shared (#398): when this statement's own
    /// `interaction/rowselect-shared-name` / `interaction/name-clash` claim
    /// would otherwise warn for one of these names, the warning is skipped —
    /// every other clash still is. A listed name this statement doesn't
    /// itself set (a typo) is flagged on its own (`interaction/shared-unused`).
    pub shared: Vec<String>,
    /// Lint codes a `-- @lint_allow <code>, …` comment above the statement
    /// allows for it (#639): a matching `design/*` advisory on this statement
    /// becomes an "allowed" note that doesn't fail `--strict`. See
    /// [`lint_allow`].
    pub lint_allow: Vec<String>,
    /// The first `-- @name <name>` line directly above the statement (#518):
    /// a stable, author-given name for what it draws, carried through to
    /// wasm `plan()` and tagged on the element as `data-dp-name` in the
    /// browser. See [`name`].
    pub name: Option<String>,
    /// A `-- @materialize` line directly above the statement (#727): a
    /// locked server runs this setup statement once per input and shares the
    /// result. See [`materialize`].
    pub materialize: bool,
    /// A `-- @appendix` line directly above a `::TAB` statement (#1468 R5):
    /// the part is an appendix, which a typeset document (PDF, slides)
    /// doesn't number. See [`appendix_line`].
    pub appendix: bool,
    /// A `-- @editable` line above the statement (#1604, a report's
    /// `#| editable: true`): in PowerPoint its chart is a native one, with
    /// its data, if it can be. See [`editable_line`].
    pub editable: bool,
    /// `-- @notes <text>` lines in the statement (#1506 P3): a report's
    /// `::: notes`, the speaker notes of the slide the statement is on
    /// (lines joined by `\n`). See [`notes_lines`].
    pub notes: Option<String>,
    /// A `-- @slide {layout="…" subtitle="…"}` line above a `::TAB` /
    /// `::SUBTAB` statement (#1521): the template layout and subtitle of the
    /// slide its heading starts, as the attribute text. See [`slide_line`].
    pub slide: Option<String>,
    /// The `-- @requires` of the `::TAB` / `::SUBTAB` whose section the
    /// statement is in (a `::SUBTAB` statement: its `::TAB`'s), see
    /// [`section_requires`]. A tab whose own requirements are not met is
    /// hidden: its statements other than setup are not run. (Setup still runs;
    /// a missing-input failure of one in such a section is expected.)
    pub tab_requires: Vec<requires::Requirement>,
    /// The plan indices of those `::TAB` / `::SUBTAB` statements (with
    /// `-- @requires` or not), outermost first. Their requirements are
    /// decided where they stand: with the variables set above the tab.
    pub tabs: Vec<usize>,
    /// This statement's place in a `::VIEW` group (#214), if it is in one —
    /// set on every statement of the group, setup included. See
    /// [`views::assign_views`].
    pub view: Option<views::ViewAt>,
    /// Plan indices of the `::SHOW_IF` conditions that must all hold
    /// (BOOLEAN `TRUE`) for this statement to be shown (#515); empty = always
    /// shown. Never set on a `::SHOW_IF` statement itself (a condition, not
    /// content) or on setup (it always runs). See [`show_if::assign`].
    pub show_if: Vec<usize>,
    /// This statement's place in a `::GUIDE_STEP` group (#516), if it is in
    /// one — set on every statement of the group, setup included. See
    /// [`steps::assign_steps`].
    pub step: Option<steps::StepAt>,
    /// The plan index of the `::FIGURE` this statement is a cell of (#661),
    /// if it is one — see [`crate::figure::blocks`]: the figure draws it,
    /// so no host draws it as a panel of its own.
    pub figure: Option<usize>,
}

impl Panel {
    /// A `::TAB` (`Some(false)`) or `::SUBTAB` (`Some(true)`) statement?
    pub fn tab_kind(&self) -> Option<bool> {
        if self.setup {
            return None;
        }
        self.roles.iter().find_map(|(_, r)| match r {
            Role::Tab => Some(false),
            Role::SubTab => Some(true),
            _ => None,
        })
    }

    /// The requirements a statement runs under: its own, and — unless it is
    /// setup — those of the tab it is in.
    pub fn all_requires(&self) -> Vec<requires::Requirement> {
        let mut out = self.requires.clone();
        if !self.setup {
            out.extend(self.tab_requires.iter().cloned());
        }
        out
    }
}

/// Fill each statement's [`Panel::tab_requires`]: a `::TAB`'s section runs to
/// the next `::TAB`, a `::SUBTAB`'s to the next `::SUBTAB` or `::TAB`, a
/// `::GUIDE_STEP`'s (#516) to the next marker or closer in its group — a
/// sibling of `::SUBTAB` under a `::TAB`, never nested inside one — and a
/// `::VIEW` alternative's to the next alternative, closer or end of its
/// group (nested inside a `::SUBTAB` or a `::GUIDE_STEP`, gated exactly
/// like those are inside a `::TAB` — see [`views::assign_views`] and
/// [`steps::assign_steps`], which have already filled [`Panel::view`] /
/// [`Panel::step`] by the time this runs). Chrome directives (`::THEME`,
/// `::DASHBOARD_TITLE`, …) apply to the whole dashboard wherever they sit:
/// they inherit nothing.
fn section_requires(panels: &mut [Panel]) {
    let mut tab: Vec<requires::Requirement> = Vec::new();
    let mut sub: Vec<requires::Requirement> = Vec::new();
    let mut step: Vec<requires::Requirement> = Vec::new();
    let mut view: Vec<requires::Requirement> = Vec::new();
    let (mut tab_at, mut sub_at, mut step_at, mut view_at) = (None, None, None, None);
    for (i, p) in panels.iter_mut().enumerate() {
        match p.tab_kind() {
            Some(false) => {
                tab = p.requires.clone();
                sub.clear();
                step.clear();
                view.clear();
                (tab_at, sub_at, step_at, view_at) = (Some(i), None, None, None);
                continue;
            }
            Some(true) => {
                p.tab_requires = tab.clone();
                p.tabs = tab_at.into_iter().collect();
                sub = p.requires.clone();
                sub_at = Some(i);
                step.clear();
                step_at = None;
                view.clear();
                view_at = None;
                continue;
            }
            None => {}
        }
        if p.roles
            .iter()
            .any(|(_, r)| crate::roles::is_chrome_directive(*r))
        {
            continue;
        }
        // A `::GUIDE_STEP` marker (#516): like a `::SUBTAB`, its own
        // requires gate everything from here to the next marker/closer in
        // its group — a step never nests inside a `::SUBTAB` (steps.rs's
        // `scan` never gives such a marker a `p.step` at all), so `sub` is
        // always empty here.
        if p.step.as_ref().is_some_and(|s| s.marker) {
            p.tab_requires = tab.iter().chain(&sub).cloned().collect();
            p.tabs = tab_at.into_iter().chain(sub_at).collect();
            step = p.requires.clone();
            step_at = Some(i);
            view.clear();
            view_at = None;
            continue;
        }
        // Left the step group (or never in one): its level doesn't carry
        // over to this statement.
        if p.step.is_none() {
            step.clear();
            step_at = None;
        }
        // A `::VIEW` marker: like a `::SUBTAB`, its own requires gate
        // everything from here to the next marker/closer in its group.
        if p.view.as_ref().is_some_and(|v| v.marker) {
            p.tab_requires = tab.iter().chain(&sub).chain(&step).cloned().collect();
            p.tabs = tab_at.into_iter().chain(sub_at).chain(step_at).collect();
            view = p.requires.clone();
            view_at = Some(i);
            continue;
        }
        // Left the group (or never in one): nothing of its view level
        // carries over to this statement.
        if p.view.is_none() {
            view.clear();
            view_at = None;
        }
        p.tab_requires = tab
            .iter()
            .chain(&sub)
            .chain(&step)
            .chain(&view)
            .cloned()
            .collect();
        p.tabs = tab_at
            .into_iter()
            .chain(sub_at)
            .chain(step_at)
            .chain(view_at)
            .collect();
    }
}

/// Parse a whole script into ordered [`Panel`]s.
pub fn plan(script: &str) -> Vec<Panel> {
    let mut panels = plan_statements(script);
    money_scale_statements(&mut panels);
    views::assign_views(&mut panels);
    steps::assign_steps(&mut panels);
    section_requires(&mut panels);
    show_if::assign(&mut panels);
    for b in crate::figure::blocks(&panels) {
        for c in b.cells {
            panels[c].figure = Some(b.start);
        }
    }
    panels
}

/// #1446: a statement of its own, `SELECT 'auto'::MONEY_SCALE;`, scales the
/// next panel: its value becomes a `::MONEY_SCALE` column of that panel
/// (`SELECT *, (…) AS cN FROM (…)`), unless the panel has one itself, and
/// the statement runs as setup (nothing drawn). A contract plot keeps its
/// own options.
fn money_scale_statements(panels: &mut [Panel]) {
    use crate::Role;
    for i in 0..panels.len() {
        let p = &panels[i];
        if p.setup || p.roles.is_empty() || p.roles.iter().any(|(_, r)| *r != Role::MoneyScale) {
            continue;
        }
        let Some(&(idx, _)) = p.roles.first() else {
            continue;
        };
        let value = format!(
            "(SELECT c{idx} FROM ({}) __ms_src LIMIT 1)",
            p.sql.trim().trim_end_matches(';')
        );
        panels[i].setup = true;
        let Some(j) = (i + 1..panels.len()).find(|&j| !panels[j].setup) else {
            continue;
        };
        let next = &mut panels[j];
        if next.contract.is_some() || next.roles.iter().any(|(_, r)| *r == Role::MoneyScale) {
            continue;
        }
        // the new column goes last: after every item of the outer select list
        // (a `*` item hides the count: then the next panel is left as it is)
        let Some(items) = select_list_spans(&next.sql)
            .into_iter()
            .next()
            .map(|(a, b)| lex::split_top_commas(&next.sql[a..b]))
        else {
            continue;
        };
        if items.is_empty() || items.iter().any(|it| it.trim().ends_with('*')) {
            continue;
        }
        let n = items.len();
        next.sql = format!(
            "SELECT *, {value} AS c{n} FROM ({}) __ms",
            next.sql.trim().trim_end_matches(';')
        );
        next.roles.push((n, Role::MoneyScale));
    }
}

/// Each planned statement's own text (comments stripped), in [`plan`]'s
/// order — what the author wrote, before the role rewrite (#1081).
pub fn source_statements(script: &str) -> Vec<String> {
    split_statements(script)
        .into_iter()
        .map(|raw| {
            normalize_role_alias(strip_comments(&raw).trim())
                .trim()
                .to_string()
        })
        .filter(|s| !s.is_empty())
        .collect()
}

/// #1081: DuckDB's `Referenced column "x" not found` where `x` is an alias
/// defined earlier in the same select list (`strftime(m, '%b') AS mo_name, …,
/// mo_name::XAXIS`). DuckDB itself allows that, but the role rewrite renames
/// every item to `c{i}`, so the alias is gone. Not rewritten: DuckDB prefers
/// a source column of that name, which a rewrite can't know — but when it
/// errors, there is none, and repeating the expression is what was meant.
pub fn lateral_alias_hint(err: &str, source: &str) -> Option<String> {
    let rest = err.split("Referenced column \"").nth(1)?;
    let name = &rest[..rest.find('"')?];
    let (a, b) = select_list_spans(source).into_iter().next()?;
    let items = lex::split_top_commas(&source[a..b]);
    let (j, expr) = items.iter().enumerate().find_map(|(j, it)| {
        let it = it.trim();
        let core = lex::trailing_cast(it).map_or(it, |(e, _)| e);
        let (expr, alias) = trailing_alias(core);
        alias
            .filter(|a| a.eq_ignore_ascii_case(name))
            .map(|_| (j, expr.trim().to_string()))
    })?;
    // used by a later item, not only defined — with that item's role
    let user = items[j + 1..].iter().find(|it| {
        lex::tokenize(it)
            .iter()
            .any(|t| t.kind == lex::TokKind::Word && t.is_word(it, name))
    })?;
    let role = lex::trailing_cast(user.trim())
        .map(|(_, tok)| tok)
        .filter(|tok| parse_role(tok).is_some())
        .map_or_else(String::new, |tok| format!("::{}", tok.to_ascii_uppercase()));
    Some(format!(
        "`{name}` is an alias of this SELECT — the role rewrite renames each column (`AS c{j}`), \
         so a later column can't refer to it: repeat the expression there, `{expr}{role}`"
    ))
}

/// Is there a `-- @appendix` line directly above the statement (#1468 R5)?
/// Parsed like `-- @materialize`.
pub fn appendix_line(raw: &str) -> bool {
    raw.lines()
        .filter_map(|l| l.trim().strip_prefix("--"))
        .filter_map(|l| l.trim().strip_prefix("@appendix"))
        .any(|rest| rest.trim().is_empty())
}

/// Whether a statement has a `-- @editable` line (#1604).
pub fn editable_line(raw: &str) -> bool {
    raw.lines()
        .filter_map(|l| l.trim().strip_prefix("--"))
        .any(|l| l.trim() == "@editable")
}

/// The `-- @notes` lines of a statement (#1506 P3), joined by `\n` (an
/// empty one is a paragraph break); `None` without any.
pub fn notes_lines(raw: &str) -> Option<String> {
    let lines: Vec<&str> = raw
        .lines()
        .filter_map(|l| l.trim().strip_prefix("--"))
        .filter_map(|l| l.trim_start().strip_prefix("@notes"))
        .filter(|r| r.is_empty() || r.starts_with(char::is_whitespace))
        .map(|r| r.strip_prefix(' ').unwrap_or(r).trim_end())
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n").trim().to_string())
}

/// The attributes of a `-- @slide {…}` line (#1521), the last one if
/// there are several; `None` without one.
pub fn slide_line(raw: &str) -> Option<String> {
    raw.lines()
        .filter_map(|l| l.trim().strip_prefix("--"))
        .filter_map(|l| l.trim_start().strip_prefix("@slide"))
        .filter(|r| r.starts_with(char::is_whitespace) && !r.trim().is_empty())
        .map(|r| r.trim().to_string())
        .next_back()
}

fn plan_statements(script: &str) -> Vec<Panel> {
    split_statements(script)
        .into_iter()
        .filter_map(|raw| {
            let requires = requires::parse(&raw);
            let requires_issues = requires::issues(&raw);
            let shared = shared::parse(&raw);
            let lint_allow = lint_allow::parse(&raw);
            let name = name::parse(&raw);
            let materialize = materialize::parse(&raw);
            let appendix = appendix_line(&raw);
            let editable = editable_line(&raw);
            let notes = notes_lines(&raw);
            let slide = slide_line(&raw);
            let clean = strip_comments(&raw);
            let clean = normalize_role_alias(clean.trim()).into_owned();
            let stmt = clean.trim();
            if stmt.is_empty() {
                return None;
            }
            if let Some((mut panel, _)) = contract_call::plan_contract(stmt) {
                panel.requires = requires;
                panel.requires_issues = requires_issues;
                panel.shared = shared;
                panel.lint_allow = lint_allow;
                panel.name = name;
                panel.materialize = materialize;
                panel.appendix = appendix;
                panel.notes = notes;
                panel.slide = slide;
                return Some(panel);
            }
            let (sql, roles, names) = rewrite(stmt);
            // #774: a bare DESCRIBE / SUMMARIZE / SHOW is a table of what it
            // returns (they are queries to DuckDB; under an access policy a
            // bare name is refused there, `DESCRIBE SELECT …` is rewritten).
            let (sql, roles) = match (roles.is_empty(), describe_table(stmt)) {
                (true, Some(q)) => (q, vec![(0, Role::Table)]),
                _ => (sql, roles),
            };
            Some(if roles.is_empty() {
                Panel {
                    setup: true,
                    sql: stmt.to_string(),
                    roles,
                    names: Vec::new(),
                    contract: None,
                    requires,
                    requires_issues,
                    shared,
                    lint_allow,
                    name,
                    materialize,
                    appendix,
                    editable,
                    notes: notes.clone(),
                    slide: slide.clone(),
                    tab_requires: Vec::new(),
                    tabs: Vec::new(),
                    view: None,
                    show_if: Vec::new(),
                    step: None,
                    figure: None,
                }
            } else {
                Panel {
                    setup: false,
                    sql,
                    roles,
                    names,
                    contract: None,
                    requires,
                    requires_issues,
                    shared,
                    lint_allow,
                    name,
                    materialize,
                    appendix,
                    editable,
                    notes: notes.clone(),
                    slide: slide.clone(),
                    tab_requires: Vec::new(),
                    tabs: Vec::new(),
                    view: None,
                    show_if: Vec::new(),
                    step: None,
                    figure: None,
                }
            })
        })
        .collect()
}

/// #774: `DESCRIBE t`, `SUMMARIZE t`, `SHOW TABLES`, … as the query that
/// shows their result as a table (`SELECT * FROM (…)`), else `None`.
pub fn describe_table(stmt: &str) -> Option<String> {
    let kw = lex::first_keyword(stmt)?.to_ascii_uppercase();
    matches!(kw.as_str(), "DESCRIBE" | "SUMMARIZE" | "SHOW").then(|| {
        format!(
            "SELECT * FROM ({})",
            stmt.trim().trim_end_matches(';').trim_end()
        )
    })
}

/// Does a query error say an input file / table is missing? (The class of
/// error a `-- @requires` statement turns into "Not available".)
pub fn is_missing_input_error(msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    [
        "no files found",
        "cannot open file",
        "no such file",
        "does not exist",
        "http 404",
        "couldn't fetch",
    ]
    .iter()
    .any(|k| m.contains(k))
}

/// Build anofox-visualization [`Column`]s from JSON result rows (`[{c0:…,c1:…}, …]`) and the
/// role mapping. Measure columns are coerced to numeric (DuckDB emits
/// BIGINT/DECIMAL as JSON strings); `"NaN"`/`"inf"` strings become missing.
pub fn columns_from_rows(
    rows: &[serde_json::Map<String, serde_json::Value>],
    roles: &[(usize, Role)],
) -> Vec<Column> {
    roles
        .iter()
        .map(|(i, role)| {
            let key = format!("c{i}");
            let numeric = matches!(role, Role::Value(_));
            let values: Vec<Value> = rows.iter().map(|r| jval(r.get(&key), numeric)).collect();
            let values = coerce_for_role(*role, values);
            Column::new(key, *role, values)
        })
        .collect()
}

/// JSON rows (as the DuckDB CLI's `-json` prints them) → columns in SELECT
/// order, for a headless [`crate::dashboard::DataProvider`]. No DuckDB type
/// info (a `::XAXIS`/`::YAXIS` string column that merely *looks* numeric,
/// `'0'`/`'1'`, would wrongly promote to a continuous axis, #424) — prefer
/// [`result_columns_typed`] when `DESCRIBE`'s column types are available
/// (`CliProvider` in `src/bin/dashboard.rs` always has them).
pub fn result_columns(
    rows: &[serde_json::Map<String, serde_json::Value>],
) -> Vec<(String, Vec<Value>)> {
    result_columns_typed(rows, &std::collections::HashMap::new())
}

/// [`result_columns`], keyed on each column's real DuckDB type (`column_name`
/// → `column_type`, as `DESCRIBE <query>` reports them) rather than guessing
/// numeric-ness from the JSON text: #424, a VARCHAR `::XAXIS`/`::YAXIS` whose
/// values happen to parse as numbers (`'0'`/`'1'`, a binary classifier's
/// labels) must stay discrete, the same way a column of `'cat'`/`'dog'`
/// already does. A type DuckDB serialises as a JSON string despite being
/// numeric (`BIGINT`/`HUGEINT`/`DECIMAL`) still parses to `Value::Float`; a
/// column missing from `types` (e.g. a `DataProvider` with no `DESCRIBE`
/// step) falls back to the old per-value heuristic, unchanged.
pub fn result_columns_typed(
    rows: &[serde_json::Map<String, serde_json::Value>],
    types: &std::collections::HashMap<String, String>,
) -> Vec<(String, Vec<Value>)> {
    let Some(first) = rows.first() else {
        return Vec::new();
    };
    first
        .keys()
        .map(|k| {
            let vals: Vec<Value> = rows.iter().map(|r| jval(r.get(k), false)).collect();
            let numeric = match types.get(k).map(|t| is_discrete_sql_type(t)) {
                Some(discrete) => !discrete,
                // No type info for this column: the old heuristic — every
                // string value parses as a number.
                None => vals.iter().all(|v| match v {
                    Value::Str(s) => s.trim().parse::<f64>().is_ok(),
                    _ => true,
                }),
            };
            let vals = if numeric {
                rows.iter().map(|r| jval(r.get(k), true)).collect()
            } else {
                vals
            };
            (k.clone(), vals)
        })
        .collect()
}

/// Is a DuckDB `column_type` (as `DESCRIBE` reports it, e.g. `"VARCHAR"`,
/// `"DECIMAL(10,2)"`, `"ENUM('a', 'b')"`) a string/text type — so its values
/// stay discrete even when every one of them happens to parse as a number?
fn is_discrete_sql_type(t: &str) -> bool {
    let head = t
        .split(['(', '['])
        .next()
        .unwrap_or(t)
        .trim()
        .to_ascii_uppercase();
    matches!(
        head.as_str(),
        "VARCHAR" | "CHAR" | "BPCHAR" | "TEXT" | "STRING" | "ENUM" | "UUID" | "BLOB" | "BIT"
    )
}

#[cfg(test)]
mod money_scale_statement_tests {
    use crate::Role;

    #[test]
    fn a_money_scale_statement_scales_the_next_panel() {
        let p = super::plan(
            "SELECT 'auto'::MONEY_SCALE;\nSELECT unit::TABLE, amount::MONEY, delta FROM t;\nSELECT 1::MONEY;",
        );
        assert!(p[0].setup, "the statement draws nothing");
        assert!(
            p[1].roles.contains(&(3, Role::MoneyScale)),
            "{:?}",
            p[1].roles
        );
        assert!(
            p[1].sql.contains(" AS c3 FROM (") && p[1].sql.contains("LIMIT 1"),
            "{}",
            p[1].sql
        );
        assert!(
            !p[2].roles.iter().any(|(_, r)| *r == Role::MoneyScale),
            "the next panel only"
        );
    }
}

#[cfg(test)]
mod result_columns_typed_tests {
    use super::*;
    use std::collections::HashMap;

    fn rows(vals: &[&str]) -> Vec<serde_json::Map<String, serde_json::Value>> {
        vals.iter()
            .map(|v| {
                let mut m = serde_json::Map::new();
                m.insert("c0".to_string(), serde_json::Value::String(v.to_string()));
                m
            })
            .collect()
    }

    #[test]
    fn a_varchar_column_stays_discrete_even_when_every_value_looks_numeric() {
        // #424: '0'/'1' class labels — the old per-value heuristic (every
        // string parses as a number) would wrongly promote this to a
        // continuous axis; DESCRIBE's real VARCHAR type must win.
        let r = rows(&["0", "1", "0", "1"]);
        let mut types = HashMap::new();
        types.insert("c0".to_string(), "VARCHAR".to_string());
        let cols = result_columns_typed(&r, &types);
        assert_eq!(
            cols[0].1,
            vec![
                Value::Str("0".into()),
                Value::Str("1".into()),
                Value::Str("0".into()),
                Value::Str("1".into()),
            ]
        );
    }

    #[test]
    fn a_numeric_type_serialised_as_a_json_string_still_promotes() {
        // DECIMAL/BIGINT/HUGEINT come back from DuckDB's -json as strings.
        let r = rows(&["1.50", "2.75"]);
        let mut types = HashMap::new();
        types.insert("c0".to_string(), "DECIMAL(10,2)".to_string());
        let cols = result_columns_typed(&r, &types);
        assert_eq!(cols[0].1, vec![Value::Float(1.5), Value::Float(2.75)]);
    }

    #[test]
    fn without_type_info_the_old_heuristic_still_applies() {
        let r = rows(&["0", "1"]);
        let cols = result_columns_typed(&r, &HashMap::new());
        assert_eq!(cols[0].1, vec![Value::Float(0.0), Value::Float(1.0)]);
        // A genuinely non-numeric string stays discrete either way.
        let r2 = rows(&["cat", "dog"]);
        let cols2 = result_columns_typed(&r2, &HashMap::new());
        assert_eq!(
            cols2[0].1,
            vec![Value::Str("cat".into()), Value::Str("dog".into())]
        );
    }

    #[test]
    fn is_discrete_sql_type_covers_common_duckdb_spellings() {
        for t in ["VARCHAR", "varchar", "CHAR(10)", "ENUM('a', 'b')", "TEXT"] {
            assert!(is_discrete_sql_type(t), "{t}");
        }
        for t in ["INTEGER", "DOUBLE", "DECIMAL(10,2)", "BIGINT", "DATE"] {
            assert!(!is_discrete_sql_type(t), "{t}");
        }
    }
}

fn jval(v: Option<&serde_json::Value>, numeric: bool) -> Value {
    match v {
        Some(serde_json::Value::Number(n)) => n
            .as_f64()
            .filter(|f| f.is_finite())
            .map(Value::Float)
            .unwrap_or(Value::Na),
        Some(serde_json::Value::String(s)) => match numeric {
            true => match s.trim().parse::<f64>() {
                Ok(f) if f.is_finite() => Value::Float(f),
                Ok(_) => Value::Na, // "NaN", "inf", "-Infinity"
                Err(_) => Value::Str(s.clone()),
            },
            false => Value::Str(s.clone()),
        },
        Some(serde_json::Value::Bool(b)) => Value::Bool(*b),
        // A list (a KPI's `list(v)::SPARKLINE`, a table's list column) or a
        // struct (a contract call's `json_object(…)` arguments) keeps its JSON
        // text.
        Some(v @ (serde_json::Value::Array(_) | serde_json::Value::Object(_))) => {
            Value::Str(v.to_string())
        }
        _ => Value::Na,
    }
}

/// Replace bare `NaN` / `Infinity` / `-Infinity` / `inf` / `nan` tokens
/// **outside JSON strings** with `null`, so JSON from DuckDB (`to_json`, the
/// CLI's `-json`) that contains non-finite doubles still parses. Returns the
/// input unchanged (borrowed) when there is nothing to fix.
pub fn sanitize_json_numbers(s: &str) -> std::borrow::Cow<'_, str> {
    const BAD: [&str; 3] = ["nan", "infinity", "inf"];
    let b = s.as_bytes();
    let mut out: Option<String> = None;
    let mut last = 0usize;
    let mut i = 0usize;
    let mut in_str = false;
    while i < b.len() {
        let c = b[i];
        if in_str {
            match c {
                b'\\' => i += 2,
                b'"' => {
                    in_str = false;
                    i += 1;
                }
                _ => i += 1,
            }
            continue;
        }
        if c == b'"' {
            in_str = true;
            i += 1;
            continue;
        }
        let prev_ok =
            i == 0 || matches!(b[i - 1], b':' | b',' | b'[' | b' ' | b'\t' | b'\n' | b'\r');
        if prev_ok && matches!(c, b'N' | b'n' | b'I' | b'i' | b'-' | b'+') {
            let mut j = i;
            if matches!(b[j], b'-' | b'+') {
                j += 1;
            }
            let word_start = j;
            while j < b.len() && b[j].is_ascii_alphabetic() {
                j += 1;
            }
            let word = s[word_start..j].to_ascii_lowercase();
            let next_ok =
                j == b.len() || matches!(b[j], b',' | b']' | b'}' | b' ' | b'\t' | b'\n' | b'\r');
            if next_ok && BAD.contains(&word.as_str()) {
                let o = out.get_or_insert_with(|| String::with_capacity(s.len()));
                o.push_str(&s[last..i]);
                o.push_str("null");
                last = j;
                i = j;
                continue;
            }
        }
        i += 1;
    }
    match out {
        Some(mut o) => {
            o.push_str(&s[last..]);
            std::borrow::Cow::Owned(o)
        }
        None => std::borrow::Cow::Borrowed(s),
    }
}

/// Parse a DuckDB JSON result (`[{…},…]`, or empty output) into rows,
/// tolerating bare `NaN`/`Infinity`. Use this in every host instead of
/// `serde_json::from_str(..).unwrap_or_default()` so a non-finite double
/// doesn't silently blank a panel.
pub fn parse_rows_json(s: &str) -> Result<Vec<serde_json::Map<String, serde_json::Value>>, String> {
    let t = s.trim();
    if t.is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(&sanitize_json_numbers(t)).map_err(|e| format!("bad result JSON: {e}"))
}

/// DuckDB's JSON writes DECIMAL values as strings (`"5.2"`): an x column whose
/// values are all such decimal strings is numeric (a continuous axis), not a
/// list of category labels. Integer-looking strings (`"2019"`) stay discrete.
pub(crate) fn maybe_decimal(vals: Vec<Value>) -> Vec<Value> {
    let mut saw_point = false;
    for v in &vals {
        match v {
            Value::Str(s) => {
                let t = s.trim();
                if t.parse::<f64>().map_or(true, |f| !f.is_finite())
                    || !t
                        .bytes()
                        .all(|b| b.is_ascii_digit() || b == b'.' || b == b'-')
                {
                    return vals;
                }
                saw_point |= t.contains('.');
            }
            Value::Na => {}
            _ => return vals,
        }
    }
    if !saw_point {
        return vals;
    }
    vals.into_iter()
        .map(|v| match v {
            Value::Str(s) => s.trim().parse::<f64>().map_or(Value::Na, Value::Float),
            other => other,
        })
        .collect()
}

/// Role-specific value coercion shared by the browser and headless paths:
/// - An X axis whose values are all ISO dates/timestamps becomes a continuous
///   datetime scale, so ggplot-rs picks sensible (e.g. yearly) breaks instead
///   of drawing one overlapping label per value.
/// - An x *position* (`::XLINE`, `::MARKAREA`, `::XBAND_FROM`/`_TO`) is not cast to DOUBLE in SQL (a
///   DATE has no such cast), so it arrives as a number, a numeric string
///   (BIGINT/DECIMAL) or an ISO date — all become the x data's units (a date
///   becomes epoch seconds, like a date x axis).
pub(crate) fn coerce_for_role(role: Role, vals: Vec<Value>) -> Vec<Value> {
    match role {
        Role::X => maybe_decimal(maybe_datetime(vals)),
        // A box from statistics: numbers (DuckDB's JSON prints DECIMAL /
        // HUGEINT as strings).
        Role::Q1 | Role::Median | Role::Q3 | Role::WhiskerLow | Role::WhiskerHigh | Role::Mean => {
            vals.into_iter()
                .map(|v| match v {
                    Value::Str(s) => s
                        .trim()
                        .parse::<f64>()
                        .ok()
                        .filter(|f| f.is_finite())
                        .map_or(Value::Na, Value::Float),
                    other => other,
                })
                .collect()
        }
        Role::VLine | Role::MarkArea | Role::XBandFrom | Role::XBandTo => maybe_datetime(vals)
            .into_iter()
            .map(|v| match v {
                Value::Str(s) => s
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|f| f.is_finite())
                    .map_or(Value::Na, Value::Float),
                other => other,
            })
            .collect(),
        _ => vals,
    }
}

/// If every non-null value is an ISO date/timestamp string, reinterpret the
/// column as [`Value::DateTime`] (epoch seconds); otherwise leave it unchanged.
pub(crate) fn maybe_datetime(vals: Vec<Value>) -> Vec<Value> {
    let mut saw_date = false;
    for v in &vals {
        match v {
            Value::Str(s) => match parse_iso_epoch(s) {
                Some(_) => saw_date = true,
                None => return vals, // a non-date string → keep it discrete
            },
            Value::Na => {}
            _ => return vals, // already numeric/datetime/etc.
        }
    }
    if !saw_date {
        return vals;
    }
    vals.into_iter()
        .map(|v| match v {
            Value::Str(s) => parse_iso_epoch(&s)
                .map(Value::DateTime)
                .unwrap_or(Value::Na),
            other => other,
        })
        .collect()
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        _ => 28,
    }
}

/// Parse an ISO date / timestamp into seconds since the Unix epoch (UTC):
/// `YYYY-MM-DD`, optionally followed by `[ T]HH:MM[:SS[.fff…]]` and a zone
/// `Z` / `±HH` / `±HHMM` / `±HH:MM` (DuckDB's `TIMESTAMPTZ` text form). The
/// offset is honoured (`12:00+02` → 10:00 UTC). Impossible dates
/// (`2024-02-31`) and trailing garbage return `None`.
pub fn parse_iso_epoch(s: &str) -> Option<i64> {
    let s = s.trim();
    let b = s.as_bytes();
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' || !s.is_char_boundary(10) {
        return None;
    }
    let digits = |r: std::ops::Range<usize>| -> Option<i64> {
        let t = s.get(r)?;
        if t.is_empty() || !t.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        t.parse().ok()
    };
    let y = digits(0..4)?;
    let mo = digits(5..7)? as u32;
    let d = digits(8..10)? as u32;
    if !(1..=12).contains(&mo) || d < 1 || d > days_in_month(y, mo) {
        return None;
    }
    let mut secs = days_from_civil(y, mo, d) * 86_400;
    let rest = &s[10..];
    if rest.is_empty() {
        return Some(secs);
    }
    let rb = rest.as_bytes();
    if !(rb[0] == b' ' || rb[0] == b'T') || rest.len() < 6 {
        return None;
    }
    let t = &rest[1..];
    let hh = digits_of(t, 0..2)?;
    if t.as_bytes().get(2) != Some(&b':') {
        return None;
    }
    let mi = digits_of(t, 3..5)?;
    let mut k = 5;
    let mut ss = 0;
    if t.as_bytes().get(k) == Some(&b':') {
        ss = digits_of(t, k + 1..k + 3)?;
        k += 3;
        if t.as_bytes().get(k) == Some(&b'.') {
            k += 1;
            while t.as_bytes().get(k).is_some_and(|c| c.is_ascii_digit()) {
                k += 1;
            }
        }
    }
    if hh > 23 || mi > 59 || ss > 60 {
        return None;
    }
    secs += hh * 3600 + mi * 60 + ss;
    let zone = t.get(k..)?.trim_start();
    if zone.is_empty() || zone.eq_ignore_ascii_case("Z") || zone.eq_ignore_ascii_case("UTC") {
        return Some(secs);
    }
    let sign = match zone.as_bytes()[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let z = &zone[1..];
    let (oh, om) = match z.len() {
        2 => (digits_of(z, 0..2)?, 0),
        4 => (digits_of(z, 0..2)?, digits_of(z, 2..4)?),
        5 if z.as_bytes()[2] == b':' => (digits_of(z, 0..2)?, digits_of(z, 3..5)?),
        _ => return None,
    };
    if oh > 18 || om > 59 {
        return None;
    }
    Some(secs - sign * (oh * 3600 + om * 60))
}

fn digits_of(s: &str, r: std::ops::Range<usize>) -> Option<i64> {
    let t = s.get(r)?;
    if t.is_empty() || !t.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    t.parse().ok()
}

/// Days since 1970-01-01 for a civil (Y, M, D) date — Howard Hinnant's algorithm.
pub(crate) fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Strip `--` and `/* */` comments outside literals (kept for compatibility;
/// same as [`strip_comments`], which no longer resets string state per line).
pub fn strip_line_comments(sql: &str) -> String {
    strip_comments(sql)
}

/// Split a script into statements on `;` outside literals and comments.
pub fn split_statements(sql: &str) -> Vec<String> {
    lex::split_statements(sql)
}

/// `(rewritten SQL, [(col idx, role)], [(col idx, display name)])`.
type Rewritten = (String, Vec<(usize, Role)>, Vec<(usize, String)>);

/// Clause keywords that end a SELECT list when there's no `FROM`.
const LIST_END: &[&str] = &[
    "FROM",
    "WHERE",
    "GROUP",
    "HAVING",
    "QUALIFY",
    "WINDOW",
    "ORDER",
    "LIMIT",
    "OFFSET",
    "UNION",
    "INTERSECT",
    "EXCEPT",
];

/// Is this statement a query (the only kind that may be a panel)?
pub fn is_query_statement(stmt: &str) -> bool {
    let first_tok = lex::tokenize(stmt).into_iter().find(|t| !t.is_trivia());
    if first_tok.is_some_and(|t| t.is_punct(stmt, '(')) {
        return true;
    }
    matches!(
        lex::first_keyword(stmt).as_deref(),
        Some("SELECT" | "WITH" | "FROM")
    )
}

/// A query that runs as setup and draws nothing, because no column of it has a
/// `::ROLE` (#1582): its rows go nowhere. Not one run for its effect: a `WITH`
/// that writes, or a function call without a FROM (`SELECT setseed(0.5)`).
pub fn is_undrawn_query(stmt: &str) -> bool {
    is_query_statement(stmt)
        && lex::find_top_level_any(stmt, &["INSERT", "UPDATE", "DELETE", "MERGE"], 0).is_none()
        && (lex::find_top_level_keyword(stmt, "FROM", 0).is_some()
            || !lex::tokenize(stmt).iter().any(|t| t.is_punct(stmt, '(')))
}

/// Locate the main SELECT list: `(byte start, byte end)` of the item list.
fn main_select_list(stmt: &str) -> Option<(usize, usize)> {
    let sel = lex::find_top_level_keyword(stmt, "SELECT", 0)?;
    let start = sel + "SELECT".len();
    let end = lex::find_top_level_any(stmt, LIST_END, start)
        .map(|(p, _)| p)
        .unwrap_or(stmt.len());
    Some((start, end))
}

/// A top-level `UNION [ALL]` / `INTERSECT [ALL]` / `EXCEPT [ALL]` reads as
/// one SELECT list across every branch (#294): locate each branch's own
/// item-list span (`byte start, byte end`), outermost (main) branch first.
/// For a plain query (no set operation) this is just `[main_select_list]`.
fn select_list_spans(stmt: &str) -> Vec<(usize, usize)> {
    const SET_OPS: &[&str] = &["UNION", "INTERSECT", "EXCEPT"];
    let mut spans = Vec::new();
    let mut from = 0usize;
    while let Some(sel) = lex::find_top_level_keyword(stmt, "SELECT", from) {
        let start = sel + "SELECT".len();
        let end = lex::find_top_level_any(stmt, LIST_END, start)
            .map(|(p, _)| p)
            .unwrap_or(stmt.len());
        spans.push((start, end));
        // Another branch follows only if a set-op keyword still shows up
        // (at depth 0) somewhere after this branch's item list — e.g. past
        // its own FROM/WHERE. A trailing ORDER BY/LIMIT on the whole union
        // has none left, so the loop stops there.
        match lex::find_top_level_any(stmt, SET_OPS, end) {
            Some((p, _)) => from = p,
            None => break,
        }
    }
    spans
}

/// #1047: `<expr>::ROLE AS alias`, the cast before the alias (the order a SQL
/// cast usually takes), as `<expr> AS alias ::ROLE`. Only a recognised role
/// that is not also a SQL type: `d::DATE AS day` stays a cast.
fn role_before_alias(item: &str) -> Option<String> {
    let t = item.trim();
    let (core, alias) = trailing_alias(t);
    alias?;
    let (expr, tok) = lex::trailing_cast(core)?;
    if is_sql_type_token(tok) || parse_role(tok).is_none() {
        return None;
    }
    Some(format!("{expr} {} ::{tok}", t[core.len()..].trim()))
}

/// `stmt` with every select list's `<expr>::ROLE AS alias` items in the usual
/// order, `<expr> AS alias ::ROLE` (#1047); unchanged lists keep their text.
pub(crate) fn normalize_role_alias(stmt: &str) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;
    if !is_query_statement(stmt) {
        return Cow::Borrowed(stmt);
    }
    let mut out = String::new();
    let mut prev = 0;
    for (s, e) in select_list_spans(stmt) {
        let items = split_top_commas(&stmt[s..e]);
        let fixed: Vec<Option<String>> = items.iter().map(|it| role_before_alias(it)).collect();
        if fixed.iter().all(Option::is_none) {
            continue;
        }
        out.push_str(&stmt[prev..s]);
        let list: Vec<String> = items
            .iter()
            .zip(fixed)
            .map(|(it, f)| f.unwrap_or_else(|| it.trim().to_string()))
            .collect();
        out.push(' ');
        out.push_str(&list.join(", "));
        out.push(' ');
        prev = e;
    }
    if prev == 0 {
        return Cow::Borrowed(stmt);
    }
    out.push_str(&stmt[prev..]);
    Cow::Owned(out)
}

/// A recognised trailing `::ROLE` on a select item, honouring the SQL-type
/// ambiguity rules (see the module docs). `inputs_ok` = this SELECT is an
/// input statement.
fn item_role(item: &str, inputs_ok: bool) -> Option<(&str, Role)> {
    let (expr, tok) = lex::trailing_cast(item)?;
    let role = parse_role(tok)?;
    if is_sql_type_token(tok) && matches!(role, Role::Input(_)) && !inputs_ok {
        return None;
    }
    Some((expr, role))
}

/// The `x::TOKEN` cast tokens that end an item of `stmt`'s select list, as
/// written (an alias such as `SCENARIO` is a role of another name).
pub(crate) fn cast_tokens(stmt: &str) -> Vec<String> {
    let stmt = &*normalize_role_alias(stmt);
    let Some(&(s, e)) = select_list_spans(stmt).first() else {
        return Vec::new();
    };
    split_top_commas(&stmt[s..e])
        .iter()
        .filter_map(|it| lex::trailing_cast(it.trim()))
        .map(|(_, tok)| tok.to_string())
        .collect()
}

/// One item of a statement's (first) select list, as the author wrote it.
pub(crate) struct SelectItem {
    /// The expression, without its alias, `::ROLE` cast and `DISTINCT`.
    pub expr: String,
    /// Its explicit `AS alias`.
    pub alias: Option<String>,
    /// The `::ROLE` it carries, canonical.
    pub role: Option<Role>,
}

impl SelectItem {
    /// The column's name: the alias, else that of a bare column.
    pub fn name(&self) -> Option<String> {
        self.alias.clone().or_else(|| lex::simple_ident(&self.expr))
    }

    pub fn is_star(&self) -> bool {
        lex::is_star_item(&self.expr)
    }
}

/// The items of `stmt`'s first select list (see [`rewrite`] for which casts
/// are roles); empty for a statement that has none.
pub(crate) fn select_items(stmt: &str) -> Vec<SelectItem> {
    let stmt = &*normalize_role_alias(stmt);
    if !is_query_statement(stmt) {
        return Vec::new();
    }
    let Some(&(s, e)) = select_list_spans(stmt).first() else {
        return Vec::new();
    };
    let split = split_top_commas(&stmt[s..e]);
    let unambiguous: Vec<Role> = split
        .iter()
        .filter_map(|it| lex::trailing_cast(it.trim()))
        .filter(|(_, tok)| !is_sql_type_token(tok))
        .filter_map(|(_, tok)| parse_role(tok))
        .collect();
    let ok = inputs_ok(&unambiguous);
    split
        .iter()
        .map(|it| {
            let it = it.trim();
            let (rest, role) = match item_role(it, ok) {
                Some((rest, role)) => (rest, Some(role)),
                None => (it, None),
            };
            let (core, alias) = trailing_alias(rest);
            SelectItem {
                expr: strip_leading_distinct(core.trim()).trim().to_string(),
                alias,
                role,
            }
        })
        .collect()
}

/// The raw text of the expression behind role `want` in `stmt`'s select
/// list(s) — before its `::ROLE` cast and any trailing `AS alias` — for
/// lints that need to see whether a cast's *source* is a plain literal
/// (`submit/dynamic-vars`, #517). `None` when no item in `stmt` carries
/// `want`. Looks at the raw statement text (casts intact), not a
/// [`Panel`]'s rewritten `sql`.
pub(crate) fn role_source_expr(stmt: &str, want: Role) -> Option<String> {
    let stmt = &*normalize_role_alias(stmt);
    for (s, e) in select_list_spans(stmt) {
        for item in lex::split_top_commas(&stmt[s..e]) {
            if let Some((expr, role)) = item_role(&item, true) {
                if role == want {
                    let (core, _alias) = lex::trailing_alias(expr);
                    return Some(core.trim().to_string());
                }
            }
        }
    }
    None
}

/// Does `stmt` (an item's expression, see [`role_source_expr`]) have to be
/// computed — anything other than a single `'…'`/`E'…'` string literal?
pub(crate) fn is_string_literal(expr: &str) -> bool {
    let toks: Vec<lex::Token> = lex::tokenize(expr)
        .into_iter()
        .filter(|t| !t.is_trivia())
        .collect();
    matches!(toks.as_slice(), [t] if t.kind == lex::TokKind::String)
}

/// The `::SUBMIT`/`::SUBMIT_VARS`/`::SUBMIT_DONE` server-side temps (#517
/// §5): `viewer_state` (one row per recorded variable) and
/// `viewer_state_latest` (each viewer/dashboard/submit's newest row). Lint
/// and headless renderers create these **empty** — one `run_query`/
/// `execute` call per statement, since not every caller's connection runs
/// several `;`-separated statements in one call — when a script mentions
/// `viewer_state` or carries `::SUBMIT`, so a dashboard reading them
/// doesn't fail just because no real server has populated them yet (S3).
/// See [`script_needs_viewer_state`].
pub fn viewer_state_setup_statements() -> [&'static str; 2] {
    [
        "CREATE TEMP TABLE viewer_state (seq BIGINT, ts TIMESTAMPTZ, \"user\" VARCHAR, \
         dashboard VARCHAR, submit VARCHAR, name VARCHAR, value VARCHAR, value_list VARCHAR[])",
        "CREATE TEMP VIEW viewer_state_latest AS SELECT * FROM viewer_state QUALIFY \
         dense_rank() OVER (PARTITION BY \"user\", dashboard, submit ORDER BY seq DESC) = 1",
    ]
}

/// A query a caller runs **before** [`viewer_state_setup_statements`]:
/// `n > 0` (the first column of its one row) means a real (non-temp)
/// `viewer_state`/`viewer_state_latest` already exists on this connection
/// — seeding our own empty temps on top would shadow it (confirmed in
/// DuckDB: a later `CREATE TABLE viewer_state AS …` makes a `SELECT
/// count(*) FROM viewer_state` return the *temp*'s row count, 0, not the
/// real table's — review of #530 #5). The caller must skip seeding when
/// this is `> 0`, so the dashboard's own `viewer_state` wins instead.
pub fn viewer_state_exists_probe_sql() -> &'static str {
    "SELECT count(*) AS n FROM (SELECT table_name AS name FROM duckdb_tables() \
     WHERE NOT temporary UNION ALL SELECT view_name AS name FROM duckdb_views() \
     WHERE NOT temporary) WHERE name IN ('viewer_state', 'viewer_state_latest')"
}

/// Does `script` reference `viewer_state` (any case) or carry a `::SUBMIT`
/// panel? Both mean a real server would (eventually, #517 S3) seed the temp
/// [`viewer_state_setup_sql`] creates — lint and headless renderers create
/// it themselves, empty, so a check or a static render doesn't fail on a
/// missing table.
pub fn script_needs_viewer_state(script: &str) -> bool {
    script.to_ascii_lowercase().contains("viewer_state")
        || plan(script)
            .iter()
            .any(|p| p.roles.iter().any(|(_, r)| matches!(r, Role::Submit)))
}

/// Alias prefix of a ::MARKDOWN statement's named (placeholder) columns:
/// `revenue` → `revenue AS "md:revenue"`, read by `{{revenue}}`.
pub const MD_PREFIX: &str = "md:";

/// The output name of a `::PAGED` table's `::INFO` column (its ⓘ definition):
/// a fixed name, so a page request can leave exactly that column out (`omit`)
/// and nothing else.
pub const INFO_COLUMN: &str = "__anofox_info";

/// Rewrite `<expr>::ROLE` casts in the SELECT list into `<expr> AS c{i}`.
/// A top-level `UNION`/`INTERSECT`/`EXCEPT` reads its roles from the main
/// (first) branch only, but every later branch's own `::ROLE` casts are
/// stripped too — left alone, DuckDB sees them as real (nonexistent) type
/// casts and raises a raw SQL error instead of rendering the panel (#294).
pub fn rewrite(stmt: &str) -> Rewritten {
    let stmt = &*normalize_role_alias(stmt);
    let none = || (stmt.to_string(), Vec::new(), Vec::new());
    if !is_query_statement(stmt) {
        return none();
    }
    let spans = select_list_spans(stmt);
    let Some(&(sel, list_end)) = spans.first() else {
        return none();
    };
    let (items0, roles, names) = rewrite_list(&stmt[sel..list_end]);
    // No early bail-out when `roles` is empty: `rewrite_list` still renamed
    // every item to `c{i}` (or left `::MARKDOWN`'s named columns / `*` alone)
    // even without a recognised role, and callers that use this `sql`
    // directly regardless of `roles` — e.g. `contract_call::plan_contract`,
    // which rewrites a contract call's payload columns this way and may have
    // no other `::ROLE` cast at all — depend on that rewrite happening. It is
    // [`plan_statements`], not this function, that decides setup vs. panel
    // from `roles.is_empty()` and falls back to the original `stmt` text.
    let mut out = String::new();
    out.push_str(&stmt[..sel]);
    out.push(' ');
    out.push_str(&items0);
    let mut prev_end = list_end;
    for &(s, e) in &spans[1..] {
        out.push(' ');
        out.push_str(&stmt[prev_end..s]);
        out.push(' ');
        let (items, _, _) = rewrite_list(&stmt[s..e]);
        out.push_str(&items);
        prev_end = e;
    }
    out.push(' ');
    let tail = &stmt[prev_end..];
    match list_aliases(&stmt[sel..list_end]).and_then(|a| order_by_aliases(tail, &a, &items0)) {
        Some(t) => out.push_str(&t),
        None => out.push_str(tail),
    }
    (out, roles, names)
}

/// #1046: a hint for DuckDB's `Referenced column "x" not found` when the
/// statement's `GROUP BY` or `HAVING` names `x` — most likely a select-list
/// alias, which the role rewrite renames away. It isn't rewritten there:
/// when an alias shares a source column's name, DuckDB groups by the column,
/// so guessing could change the result.
pub fn group_by_alias_hint(err: &str, sql: &str) -> Option<String> {
    let rest = err.split("Referenced column \"").nth(1)?;
    let name = &rest[..rest.find('"')?];
    let at = lex::find_top_level_any(sql, &["GROUP", "HAVING"], 0)?.0;
    let end = lex::find_top_level_any(sql, &["QUALIFY", "WINDOW", "ORDER", "LIMIT", "OFFSET"], at)
        .map_or(sql.len(), |(p, _)| p);
    let clause = &sql[at..end];
    let named = lex::tokenize(clause).into_iter().any(|t| {
        (t.kind == lex::TokKind::Word && t.is_word(clause, name))
            || (t.kind == lex::TokKind::QuotedIdent
                && lex::simple_ident(t.text(clause)).as_deref() == Some(name))
    });
    named.then(|| {
        format!(
            "if `{name}` is a column alias: GROUP BY / HAVING can't see select-list aliases in a panel; \
             group by the expression or its position (`GROUP BY 1`), or use `GROUP BY ALL`"
        )
    })
}

/// #1056: two statements run together — a second top-level `SELECT` that no
/// `UNION` / `INTERSECT` / `EXCEPT` joins to the first (`SELECT … FROM t`
/// newline `SELECT …`, the `;` forgotten).
pub fn missing_semicolon(stmt: &str) -> bool {
    const SET_OPS: &[&str] = &["UNION", "INTERSECT", "EXCEPT"];
    let mut prev = match lex::find_top_level_keyword(stmt, "SELECT", 0) {
        Some(p) => p,
        None => return false,
    };
    while let Some(next) = lex::find_top_level_keyword(stmt, "SELECT", prev + "SELECT".len()) {
        let joined = lex::find_top_level_any(stmt, SET_OPS, prev + "SELECT".len())
            .is_some_and(|(p, _)| p < next);
        if !joined {
            return true;
        }
        prev = next;
    }
    false
}

/// #1082: the names a statement's leading `WITH` defines (`WITH a AS (…),
/// b AS (…) SELECT …` → `a`, `b`), lower-cased; empty without one.
pub fn cte_names(stmt: &str) -> Vec<String> {
    let toks: Vec<lex::Token> = lex::tokenize(stmt)
        .into_iter()
        .filter(|t| !t.is_trivia())
        .collect();
    let word = |i: usize, w: &str| toks.get(i).is_some_and(|t| t.is_word(stmt, w));
    let mut out = Vec::new();
    if !word(0, "WITH") {
        return out;
    }
    let mut i = 1;
    if word(i, "RECURSIVE") {
        i += 1;
    }
    // name [(cols)] AS [NOT] [MATERIALIZED] ( … )
    while let Some(name) = toks.get(i) {
        let n = match name.kind {
            lex::TokKind::Word => name.text(stmt).to_ascii_lowercase(),
            lex::TokKind::QuotedIdent => name.text(stmt).trim_matches('"').to_ascii_lowercase(),
            _ => break,
        };
        i += 1;
        let paren_skip = |mut i: usize| -> usize {
            let mut depth = 0i32;
            while let Some(t) = toks.get(i) {
                match t.text(stmt) {
                    "(" => depth += 1,
                    ")" => depth -= 1,
                    _ => {}
                }
                i += 1;
                if depth == 0 {
                    break;
                }
            }
            i
        };
        if toks.get(i).is_some_and(|t| t.text(stmt) == "(") {
            i = paren_skip(i);
        }
        if !word(i, "AS") {
            break;
        }
        i += 1;
        while word(i, "NOT") || word(i, "MATERIALIZED") {
            i += 1;
        }
        if !toks.get(i).is_some_and(|t| t.text(stmt) == "(") {
            break;
        }
        out.push(n);
        i = paren_skip(i);
        if toks.get(i).is_some_and(|t| t.text(stmt) == ",") {
            i += 1;
        } else {
            break;
        }
    }
    out
}

/// #1082: the expression of the first select-list item without a role
/// (`region` of `region AS supplier` beside `sum(units)::BARCHART`) — what a
/// chart without `::XAXIS` most likely meant to put there. `roles` are the
/// panel's (by output position); `rewritten` its SQL.
pub fn first_unroled_item(rewritten: &str, roles: &[(usize, Role)]) -> Option<String> {
    let (a, b) = select_list_spans(rewritten).into_iter().next()?;
    lex::split_top_commas(&rewritten[a..b])
        .into_iter()
        .enumerate()
        .find(|(i, it)| !roles.iter().any(|(j, _)| j == i) && !it.trim().starts_with('\''))
        .map(|(_, it)| trailing_alias(it.trim()).0.trim().to_string())
}

/// A hint for a DuckDB error that a panel's roles caused (#1046, #1056):
/// an alias in GROUP BY / HAVING, a role that reached DuckDB as a type (two
/// roles on one column, or a role inside a subquery), or text on a role that
/// needs a number. `None` when the error isn't one of those.
pub fn error_hint(err: &str, sql: &str) -> Option<String> {
    error_hint_in(err, sql, false)
}

/// #1083: a parser error our role syntax explains — two aliases around a
/// role cast (`x AS "v" ::BARCHART AS "Units"`), a statement that starts
/// without a `;` before it, a role cast after the FROM clause.
fn parser_hint(err: &str, sql: &str) -> Option<String> {
    if !err.contains("syntax error at or near") {
        return None;
    }
    // the rewrite turned `x AS "v" ::BARCHART AS "Units"` into
    // `CAST(x AS "v" AS DOUBLE)`
    let two_aliases = err.contains("at or near \"AS\"")
        && sql.match_indices("CAST(").any(|(p, _)| {
            let rest = &sql[p..];
            let end = rest.find(" AS DOUBLE)").unwrap_or(0);
            end > 0 && rest[..end].contains(" AS ")
        });
    if two_aliases {
        return Some(
            "one alias per column, before or after its role: `sum(units)::BARCHART AS \"Units\"` \
             (or `sum(units) AS \"Units\" ::BARCHART`), not both"
                .into(),
        );
    }
    // DuckDB quotes the line it stopped at: `LINE 2: SELECT …`
    let line = err.split("LINE ").nth(1).and_then(|l| {
        let (n, rest) = l.split_once(':')?;
        Some((n.trim().parse::<usize>().ok()?, rest.trim_start()))
    });
    if let Some((n, text)) = line {
        let first = text
            .split(|c: char| !c.is_ascii_alphabetic())
            .next()
            .unwrap_or("")
            .to_ascii_uppercase();
        const STARTS: &[&str] = &[
            "SELECT", "WITH", "CREATE", "INSERT", "UPDATE", "DELETE", "DROP", "SET", "ATTACH",
            "COPY", "INSTALL", "LOAD", "PIVOT", "FROM",
        ];
        if n > 1 && STARTS.contains(&first.as_str()) {
            return Some(format!(
                "a new statement starts at line {n} (`{first} …`) without a ';' before it — end the \
                 statement above with ';'"
            ));
        }
        let after_from = lex::find_top_level_keyword(sql, "FROM", 0).map(|p| &sql[p..]);
        let stray = text.strip_prefix("::").map(str::to_string).or_else(|| {
            // the quoted line is cut short: look for the cast after FROM
            err.contains("at or near \"::\"")
                .then(|| after_from?.rsplit_once("::").map(|(_, t)| t.to_string()))
                .flatten()
        });
        if let Some(tok) = stray.as_deref() {
            let tok: String = tok
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if parse_role(&tok).is_some() && !is_sql_type_token(&tok) {
                return Some(format!(
                    "a ::ROLE goes on a column of the SELECT list (`n::{tok}`), not after the FROM / \
                     WHERE clause or on a whole statement"
                ));
            }
        }
    }
    None
}

/// [`error_hint`] for a statement that is (`table`) or isn't a `::TABLE` /
/// `::PAGED` panel — their fix for a chained role differs (#1083).
pub fn error_hint_in(err: &str, sql: &str, table: bool) -> Option<String> {
    if let Some(h) = group_by_alias_hint(err, sql) {
        return Some(h);
    }
    if let Some(h) = parser_hint(err, sql) {
        return Some(h);
    }
    if let Some(rest) = err.split("Type with name ").nth(1) {
        let tok: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if let Some(role) = parse_role(&tok).filter(|_| !is_sql_type_token(&tok)) {
            let how = if table {
                format!(" — in a table, ::TABLE goes on the first column only and a format such as ::{tok} on each amount column: `region::TABLE, revenue::MONEY`")
            } else if matches!(role, Role::Metric(_)) {
                format!(" — on a chart, format the axis instead: `revenue::BARCHART` with `'€'::YFORMAT` (or `'percent'`) rather than `revenue::{tok}::BARCHART`")
            } else {
                " — e.g. a scatter's y column is its `::SCATTER` column, not `y::YAXIS::SCATTER`"
                    .to_string()
            };
            return Some(format!(
                "`::{tok}` is a role, and a column takes one role: only the last cast on a column of the \
                 outermost SELECT is read as its role, so this one reached DuckDB as a type{how}"
            ));
        }
        // #1584: neither a role nor a type — a mistyped role
        if let Some(role) = crate::roles::near(&tok) {
            return Some(format!("did you mean `::{role}`?"));
        }
    }
    if let Some(rest) = err.split("when casting from source column ").nth(1) {
        let col: String = rest.chars().take_while(|c| !c.is_whitespace()).collect();
        if err.contains("Could not convert string") && !col.is_empty() {
            return Some(format!(
                "`{col}` holds text, but its role needs a number (a chart measure such as ::BARCHART or \
                 ::FUNNEL, a KPI value, …): put the text on ::XAXIS / ::CATEGORY / ::LABEL and the \
                 number on the measure"
            ));
        }
    }
    None
}

/// Does the rewritten list name a column `c{i}` (not `c{i}0`, …)?
fn has_column(rewritten: &str, i: usize) -> bool {
    let pat = format!("AS c{i}");
    rewritten.match_indices(&pat).any(|(p, _)| {
        !rewritten[p + pat.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// #1046: each item's explicit `AS alias` in a select list, by output
/// position (`None` with a `*`: the positions after it are unknown).
fn list_aliases(list: &str) -> Option<Vec<Option<String>>> {
    let items = split_top_commas(list);
    if items.iter().any(|it| lex::is_star_item(it.trim())) {
        return None;
    }
    Some(
        items
            .iter()
            .map(|it| {
                let it = it.trim();
                let expr = lex::trailing_cast(it).map_or(it, |(e, _)| e);
                trailing_alias(expr).1
            })
            .collect(),
    )
}

/// #1046: the statement's top-level `ORDER BY` with every item that is a
/// bare alias of the select list (`total DESC`, `"Revenue" NULLS LAST`)
/// pointed at that column's `c{i}` — the rewrite renames every item, so the
/// alias is gone, and DuckDB resolves an ORDER BY name to the select list's
/// alias before a source column, so this is what the statement meant. Only
/// where the rewritten list really has `AS c{i}` (a table keeps its names).
/// `None` when nothing changes.
fn order_by_aliases(tail: &str, aliases: &[Option<String>], rewritten: &str) -> Option<String> {
    let order = lex::find_top_level_keyword(tail, "ORDER", 0)?;
    let by = lex::tokenize(&tail[order + "ORDER".len()..])
        .into_iter()
        .find(|t| !t.is_trivia())
        .filter(|t| t.is_word(&tail[order + "ORDER".len()..], "BY"))?;
    let start = order + "ORDER".len() + by.end;
    let end = lex::find_top_level_any(tail, &["LIMIT", "OFFSET", "FETCH"], start)
        .map_or(tail.len(), |(p, _)| p);
    let mut changed = false;
    let items: Vec<String> = split_top_commas(&tail[start..end])
        .into_iter()
        .map(|item| {
            let it = item.trim().to_string();
            let toks: Vec<_> = lex::tokenize(&it)
                .into_iter()
                .filter(|t| !t.is_trivia())
                .collect();
            let Some(first) = toks.first() else { return it };
            let rest_ok = toks[1..].iter().all(|t| {
                t.kind == lex::TokKind::Word
                    && ["ASC", "DESC", "NULLS", "FIRST", "LAST"]
                        .iter()
                        .any(|k| t.is_word(&it, k))
            });
            let name = match first.kind {
                lex::TokKind::Word => Some((first.text(&it).to_string(), false)),
                lex::TokKind::QuotedIdent => lex::simple_ident(first.text(&it)).map(|n| (n, true)),
                _ => None,
            };
            let hit = name.filter(|_| rest_ok).and_then(|(n, quoted)| {
                aliases.iter().position(|a| {
                    a.as_deref().is_some_and(|a| {
                        if quoted {
                            a == n
                        } else {
                            a.eq_ignore_ascii_case(&n)
                        }
                    })
                })
            });
            match hit {
                Some(i) if has_column(rewritten, i) => {
                    changed = true;
                    format!("c{i}{}", &it[first.end..])
                }
                _ => it,
            }
        })
        .collect();
    changed.then(|| format!("{} {} {}", &tail[..start], items.join(", "), &tail[end..]))
}

/// Strip a leading `DISTINCT` keyword (as DuckDB itself ignores it when
/// naming the column): `"DISTINCT channel"` → `"channel"`. Anything else is
/// returned unchanged.
fn strip_leading_distinct(expr: &str) -> &str {
    let toks = lex::tokenize(expr);
    match toks.iter().find(|t| !t.is_trivia()) {
        Some(t) if t.is_word(expr, "DISTINCT") => expr[t.end..].trim_start(),
        _ => expr,
    }
}

/// Do the SQL-type tokens (DATE/TEXT/…) read as input roles in a list
/// whose unambiguous roles are `unambiguous`?
fn inputs_ok(unambiguous: &[Role]) -> bool {
    unambiguous.iter().all(|r| {
        matches!(
            r,
            Role::Input(_)
                | Role::Hint
                | Role::OptionLabel
                | Role::Label
                | Role::Title
                | Role::Subtitle
                | Role::Class
        )
    })
}

/// The source name of every role column of a statement's (first) SELECT
/// list — its alias, else the bare column name — keyed by output position
/// (`c{i}`). Unlike [`Panel::names`] (the names a chart labels with), this
/// covers every role (`::TABLE`, `::CATEGORY`, `::LINK`, …): Ask's masking
/// reads column names (#195).
pub fn column_labels(stmt: &str) -> Vec<(usize, String)> {
    let stmt = &*normalize_role_alias(stmt);
    if !is_query_statement(stmt) {
        return Vec::new();
    }
    let Some(&(s, e)) = select_list_spans(stmt).first() else {
        return Vec::new();
    };
    let split = split_top_commas(&stmt[s..e]);
    let unambiguous: Vec<Role> = split
        .iter()
        .filter_map(|it| lex::trailing_cast(it.trim()))
        .filter(|(_, tok)| !is_sql_type_token(tok))
        .filter_map(|(_, tok)| parse_role(tok))
        .collect();
    let ok = inputs_ok(&unambiguous);
    split
        .iter()
        .enumerate()
        .filter_map(|(i, it)| {
            let (expr, _) = item_role(it.trim(), ok)?;
            let (core, alias) = trailing_alias(expr);
            alias
                .or_else(|| lex::simple_ident(strip_leading_distinct(core)))
                .map(|n| (i, n))
        })
        .collect()
}

/// Rewrite one SELECT list's items (`<expr>::ROLE` → `<expr> AS c{i}`, same
/// rules as [`rewrite`]) and return the joined item text plus the roles and
/// display names found, keyed by position within this list.
fn rewrite_list(list: &str) -> Rewritten {
    let split = split_top_commas(list);

    // Unambiguous roles present in the list decide whether the SQL-type tokens
    // (DATE/TEXT/STRING/NUMERIC) are input roles or plain casts.
    let unambiguous: Vec<Role> = split
        .iter()
        .filter_map(|it| lex::trailing_cast(it.trim()))
        .filter(|(_, tok)| !is_sql_type_token(tok))
        .filter_map(|(_, tok)| parse_role(tok))
        .collect();
    let inputs_ok = inputs_ok(&unambiguous);

    // ::TABLE, ::DATERANGE and ::DOWNLOAD_* keep every column and its name — the
    // whole result is the payload; strip only the casts.
    let keep_intact = |r: Role| {
        matches!(
            r,
            Role::Table
                | Role::Record
                | Role::PagedTable
                | Role::Input(InputKind::DateRange)
                | Role::DiagramPalette
                | Role::DiagramCheck
                | Role::Input(InputKind::Form)
                | Role::Download(_)
        )
    };
    let intact = unambiguous.iter().copied().find(|r| keep_intact(*r));
    if let Some(role) = intact {
        // Keep every column and its name; strip the recognised (unambiguous)
        // role casts — real casts like `name::TEXT` stay. A ::TITLE column is
        // recorded by its output position so the panel shows a title bar (the
        // browser drops that column from a table's cells).
        let mut roles = vec![(0, role)];
        let items: Vec<String> = split
            .iter()
            .enumerate()
            .map(|(idx, it)| match lex::trailing_cast(it.trim()) {
                Some((expr, tok)) if !is_sql_type_token(tok) && parse_role(tok).is_some() => {
                    // Record per-column table formatting (title bar, trend arrow,
                    // number format, colour scale, badge, sparkline) by output
                    // position so the browser can render each.
                    if let Some(rr) = parse_role(tok) {
                        if crate::roles::is_table_chrome(rr)
                            || crate::roles::is_table_format(rr)
                            // #1233: how a form's sections show
                            || (role == Role::Input(InputKind::Form) && rr == Role::FormLayout)
                        {
                            roles.push((idx, rr));
                        }
                        if rr == Role::Info && role == Role::PagedTable {
                            return format!("{} AS \"{INFO_COLUMN}\"", trailing_alias(expr).0);
                        }
                    }
                    expr.to_string()
                }
                _ => it.trim().to_string(),
            })
            .collect();
        return (items.join(", "), roles, Vec::new());
    }

    let markdown = unambiguous.contains(&Role::Markdown);
    let mut roles = Vec::new();
    let mut names = Vec::new();
    let mut items = Vec::new();
    // A KPI statement (a ::METRIC/::MONEY/… column): its ::SPARKLINE column
    // is the tile's trend line, a list.
    let kpi_stmt = unambiguous.iter().any(|r| matches!(r, Role::Metric(_)));
    // A map statement (#642): its ::SPARKLINE/::SPARKBAR column is a
    // per-feature tooltip trend, a list — never a DOUBLE measure.
    // (`::MAP` is also a SQL type, so it isn't in `unambiguous`.)
    let map_stmt = split.iter().any(|it| {
        item_role(it.trim(), inputs_ok).is_some_and(|(_, r)| {
            matches!(
                r,
                Role::Geometry | Role::Region | Role::Lat | Role::Lon | Role::Origin | Role::Dest
            )
        })
    });
    // #882: a ::GANTT's ::XMIN / ::XMAX are its dates (or numbers): left as
    // their own type, not forced to DOUBLE
    let gantt_stmt = split.iter().any(|it| {
        item_role(it.trim(), inputs_ok).is_some_and(|(_, r)| r == Role::Value(Kind::Gantt))
    });
    // #1277: a ::DUMBBELL's legend names its two ends by the ::XMIN / ::XMAX
    // columns' names
    let dumbbell_stmt = split.iter().any(|it| {
        item_role(it.trim(), inputs_ok).is_some_and(|(_, r)| r == Role::Value(Kind::Dumbbell))
    });
    for (i, item) in split.into_iter().enumerate() {
        let item = item.trim();
        if let Some((expr, role)) = item_role(item, inputs_ok) {
            // Cast measures/metrics to DOUBLE so sum()/BIGINT/HUGEINT come back
            // as real numbers (DuckDB-Wasm otherwise serialises HUGEINT as str).
            let rewritten = match role {
                // A KPI's sparkline is a list (`list(v ORDER BY d)`): cast
                // to DOUBLE[] (a list of HUGEINT sums would not read as
                // numbers in DuckDB-Wasm).
                Role::Value(Kind::Sparkline) if kpi_stmt || map_stmt => {
                    format!("CAST({} AS DOUBLE[]) AS c{i}", trailing_alias(expr).0)
                }
                // A map's ::SPARKBAR list may hold `{'ref', 'cur'}` structs
                // (two overlaid series): left as its own type, like a
                // table cell's.
                Role::Value(Kind::Sparkbar) if map_stmt => {
                    format!("{} AS c{i}", trailing_alias(expr).0)
                }
                // #332: a ::HEATMAP's measure is left as its own type (not
                // forced to DOUBLE, like ::CATEGORY/::Input) so a string
                // column — a status word such as 'blocked', coloured with
                // ::COLORS as a level map — reaches the renderer intact for
                // a categorical legend, instead of erroring (`Conversion
                // Error: Could not convert string … to DOUBLE`) before it
                // ever gets there. A numeric measure still arrives as a real
                // number (DuckDB's own INTEGER/DOUBLE), just not widened.
                Role::XMin | Role::XMax if gantt_stmt => {
                    format!("{} AS c{i}", trailing_alias(expr).0)
                }
                // #883 / #882: a ::DUMBBELL or ::GANTT column names its items
                // (text), the same way; a ::GANTT's ::XMIN / ::XMAX keep their
                // dates.
                Role::Value(Kind::Heatmap)
                | Role::Value(Kind::Dumbbell)
                | Role::Value(Kind::Gantt) => {
                    let (core, alias) = trailing_alias(expr);
                    if let Some(nm) = alias.or_else(|| lex::simple_ident(core)) {
                        names.push((i, nm));
                    }
                    format!("{core} AS c{i}")
                }
                // #624: `region ::MAP, sales ::CHOROPLETH` — a second,
                // numeric `::MAP`/`::GEOMETRY`/`::GEO`/`::CHOROPLETH`
                // column is the documented shorthand for a map's fill
                // measure (`measure_of`, `src/map/mod.rs`): at Rust level
                // it reclassifies that column from `Role::Geometry` to a
                // real `Role::Value(Kind::Bar)`, keeping `c.name` as-is —
                // by then the original SQL text is long gone, so the
                // human name has to be captured here, at rewrite time, or
                // not at all (a bivariate legend naming both its measures
                // needs this one the same way it already gets the
                // `::BIVARIATE` column's own name, `#606`). The *real*
                // geometry column (`region ::MAP`) gets a captured name
                // too — the two aren't distinguishable until `measure_of`
                // looks at the actual values — but nothing reads a
                // geometry column's own `.name`, so that's inert. Not
                // cast to DOUBLE, unlike the shared `Role::Value(_)` arm
                // below: the real geometry column is WKT text, not a
                // number, and would error on every row if it were.
                // #751: a ::TOOLTIP column keeps its alias (or bare column
                // name): templates name it, and an unnamed one is listed
                // under it.
                Role::Tooltip => {
                    let (core, alias) = trailing_alias(expr);
                    if let Some(nm) = alias.or_else(|| lex::simple_ident(core)) {
                        names.push((i, nm));
                    }
                    format!("{core} AS c{i}")
                }
                Role::Geometry => {
                    let (core, alias) = trailing_alias(expr);
                    if let Some(nm) = alias.or_else(|| lex::simple_ident(core)) {
                        names.push((i, nm));
                    }
                    format!("{core} AS c{i}")
                }
                Role::Value(_)
                | Role::Metric(_)
                | Role::Delta
                | Role::DeltaLowerGood
                | Role::RefLine
                | Role::BandLower
                | Role::BandUpper
                | Role::YMin
                | Role::YMax
                | Role::XMin
                | Role::XMax
                | Role::Rank
                | Role::Censor
                | Role::CooksContour
                | Role::Trend
                | Role::PValue
                | Role::Scientific
                | Role::Reload
                | Role::Bivariate => {
                    // A charted measure remembers a human name (explicit
                    // trailing `AS alias`, else a bare column name) so a combo
                    // legend can read e.g. "observed"/"trend". The output alias
                    // stays `c{i}` so the render side keeps its by-position
                    // column lookup — the name travels as separate metadata.
                    // `::BIVARIATE` (M2d) needs its own name too — the
                    // bivariate legend's "{B} →" caption and tooltip read it
                    // the same way `value_scale` reads a measure's.
                    let (core, alias) = trailing_alias(expr);
                    if matches!(role, Role::Value(_) | Role::Bivariate)
                        || (dumbbell_stmt && matches!(role, Role::XMin | Role::XMax))
                    {
                        if let Some(nm) = alias.or_else(|| lex::simple_ident(core)) {
                            names.push((i, nm));
                        }
                    }
                    format!("CAST({core} AS DOUBLE) AS c{i}")
                }
                // Inputs keep the original column name — it becomes the
                // DuckDB variable name the browser binds the control to.
                // #428: that name is also recorded in `names` (an explicit
                // `AS alias`, else the bare column reference) so the browser
                // can read it from the plan alone, before the statement's
                // own OPTIONS query has ever run — letting it apply a known
                // value (a previous pick, a URL seed) for one input before
                // fetching another's options, regardless of their order in
                // the script. Left out when the column has no simple name
                // (a bare, unaliased expression); the browser falls back to
                // its own, unchanged, run-it-and-read-the-column-name path.
                Role::Input(_) => {
                    let (core, alias) = trailing_alias(expr);
                    // `SELECT DISTINCT channel ::DROPDOWN` (a common way to
                    // list an input's options): DISTINCT is a select-list
                    // modifier, not part of the column's own name.
                    let bare = alias.is_none().then(|| strip_leading_distinct(core));
                    if let Some(nm) = alias.or_else(|| lex::simple_ident(bare.unwrap_or(core))) {
                        names.push((i, nm));
                    }
                    expr.to_string()
                }
                // A `::VIEW` marker's explicit `AS alias` names its group
                // (#214) — kept in `names` (views::assign_views reads it
                // back), the value's own text kept intact (not even
                // re-aliased away) so views::assign_views can tell a literal
                // label from a computed one straight off the rewritten SQL.
                Role::View => {
                    let (core, alias) = trailing_alias(expr);
                    if let Some(nm) = alias {
                        names.push((i, nm));
                    }
                    format!("{core} AS c{i}")
                }
                // #517 S2: the submit id for the audit log ("<submit id>
                // seq=<n>", plan §4.6) is the author's own column name —
                // kept the same way ::VIEW's group name is, instead of
                // being erased into `c{i}` like a plain role.
                Role::Submit => {
                    let (core, alias) = trailing_alias(expr);
                    if let Some(nm) = alias.or_else(|| lex::simple_ident(core)) {
                        names.push((i, nm));
                    }
                    format!("{core} AS c{i}")
                }
                // `::DIAGRAM_MODE` (#682): its explicit `AS alias` names the
                // variable holding the edited graph — kept in `names` so the
                // browser reads it from the plan.
                Role::DiagramMode => {
                    let (core, alias) = trailing_alias(expr);
                    if let Some(nm) = alias {
                        names.push((i, nm));
                    }
                    format!("{core} AS c{i}")
                }
                // A `::GUIDE_STEP` marker's explicit `AS alias` names its
                // group's step variable (#516, decision 4) — kept in
                // `names` (`steps::assign_steps` reads it back), the
                // value's own text kept intact so `steps::scan` can tell a
                // literal label from a computed one, the same as `::VIEW`.
                Role::GuideStep => {
                    let (core, alias) = trailing_alias(expr);
                    if let Some(nm) = alias {
                        names.push((i, nm));
                    }
                    format!("{core} AS c{i}")
                }
                // `::FRAME` (#149, M2e-A): remembers its own display name —
                // a time map's subtitle ("{name}: {label}", D19) and the
                // browser player's bar label (M2f) read it, the same as a
                // measure's own name — but keeps the value's own type
                // (unlike a measure, a frame key is often text or a date,
                // not cast to DOUBLE).
                // #752: the x and ::LABEL columns' names too — a scatter
                // point's tooltip names its x (`stars 350`), and its ::LINK
                // fills `{extension}` from a ::LABEL column of that name.
                Role::Frame | Role::X | Role::Label => {
                    let (core, alias) = trailing_alias(expr);
                    if let Some(nm) = alias.or_else(|| lex::simple_ident(core)) {
                        names.push((i, nm));
                    }
                    format!("{core} AS c{i}")
                }
                // Any other role: an explicit `AS alias` is replaced by c{i}.
                _ => format!("{} AS c{i}", trailing_alias(expr).0),
            };
            roles.push((i, role));
            items.push(rewritten);
            continue;
        }
        if lex::is_star_item(item) {
            items.push(item.to_string()); // `*`, `t.*`, COLUMNS(…) expand in place
        } else if let Some(name) = markdown
            .then(|| {
                let (core, alias) = trailing_alias(item);
                alias.or_else(|| lex::simple_ident(core))
            })
            .flatten()
        {
            // A ::MARKDOWN statement's other columns keep their names for the
            // text's {{name}} placeholders, under a reserved prefix so a user
            // column named `c0` never collides with the positional `c{i}`
            // keys (#138).
            let core = trailing_alias(item).0;
            items.push(format!(
                "{core} AS \"{MD_PREFIX}{}\"",
                name.replace('"', "\"\"")
            ));
        } else {
            items.push(format!("{} AS c{i}", trailing_alias(item).0));
        }
    }
    (items.join(", "), roles, names)
}

/// `Some(s)` if `s` is a bare SQL identifier (so a plain `col ::LINECHART` can
/// carry `col` as its series name); `None` for anything computed.
pub fn simple_ident(s: &str) -> Option<String> {
    lex::simple_ident(s)
}

#[cfg(test)]
mod alias_tests {
    use super::*;
    #[test]
    fn markdown_columns_never_collide_with_positional_keys() {
        // #138: a value column named c0 next to the ::MARKDOWN text (c0)
        let (s, roles, _) =
            rewrite("SELECT 'x {{c0:money}}'::MARKDOWN, 4.5 AS c0, n, \"Q \"\"3\"\"\" FROM t");
        assert!(s.contains("'x {{c0:money}}' AS c0,"), "{s}");
        assert!(s.contains(r#"4.5 AS "md:c0""#), "{s}");
        assert!(s.contains(r#"n AS "md:n""#), "{s}");
        assert!(s.contains(r#""Q ""3""" AS "md:Q ""3""""#), "{s}");
        assert_eq!(roles, vec![(0, Role::Markdown)]);
    }
    #[test]
    fn column_labels_cover_every_role() {
        let l = column_labels(
            "SELECT employee ::CATEGORY, sum(x) AS \"Sales\" ::BARCHART, 'T' ::TITLE, \
             DISTINCT region ::XAXIS FROM t",
        );
        assert_eq!(
            l,
            vec![
                (0, "employee".into()),
                (1, "Sales".into()),
                (3, "region".into())
            ]
        );
        assert!(column_labels("CREATE TABLE t AS SELECT 1").is_empty());
    }

    #[test]
    fn value_columns_keep_names() {
        // Data lookup stays keyed by c{i}; the human name travels as metadata.
        // Explicit quoted alias → name, alias stripped from the DOUBLE cast.
        let (s, _, n) = rewrite(
            r#"SELECT ds ::XAXIS, y AS "sales" ::LINECHART, CASE WHEN prob>0.7 THEN y END AS "changepoint" ::SCATTER FROM cp"#,
        );
        assert!(s.contains("CAST(y AS DOUBLE) AS c1"), "{s}");
        assert!(
            s.contains("CAST(CASE WHEN prob>0.7 THEN y END AS DOUBLE) AS c2"),
            "{s}"
        );
        assert_eq!(
            n,
            vec![
                (0, "ds".to_string()),
                (1, "sales".to_string()),
                (2, "changepoint".to_string())
            ]
        );
        // Bare column name becomes the series name.
        let (_, _, n2) =
            rewrite("SELECT ds ::XAXIS, observed ::LINECHART, trend ::LINECHART FROM d");
        assert_eq!(
            n2,
            vec![
                (0, "ds".to_string()),
                (1, "observed".to_string()),
                (2, "trend".to_string())
            ]
        );
        // A computed expr with no alias has no name (legend falls back to c{i}).
        let (s3, _, n3) = rewrite("SELECT ds ::XAXIS, sum(y) ::BARCHART FROM d");
        assert!(s3.contains("CAST(sum(y) AS DOUBLE) AS c1"), "{s3}");
        assert!(!n3.iter().any(|(i, _)| *i == 1), "{n3:?}");
        // Nested CAST(.. AS ..) must not be mistaken for a trailing alias.
        let (s4, _, _) = rewrite("SELECT ds ::XAXIS, CAST(y AS INT) ::LINECHART FROM d");
        assert!(s4.contains("CAST(CAST(y AS INT) AS DOUBLE) AS c1"), "{s4}");
    }

    // #642: a map's ::SPARKLINE is a per-feature list (DOUBLE[]), its
    // ::SPARKBAR passes through (a list, possibly of structs); off a map a
    // ::SPARKLINE measure still casts to DOUBLE.
    #[test]
    fn a_maps_sparkline_stays_a_list() {
        let (s, _, _) =
            rewrite("SELECT st ::REGION, v ::BARCHART, list(w) AS wk ::SPARKLINE FROM t");
        assert!(s.contains("CAST(v AS DOUBLE) AS c1"), "{s}");
        assert!(s.contains("CAST(list(w) AS DOUBLE[]) AS c2"), "{s}");
        let (s, _, _) = rewrite("SELECT g ::MAP, w ::SPARKBAR FROM t");
        assert!(s.contains("w AS c1") && !s.contains("CAST(w"), "{s}");
        let (s, _, _) = rewrite("SELECT y ::SPARKLINE FROM t");
        assert!(s.contains("CAST(y AS DOUBLE) AS c0"), "{s}");
    }

    // #624: `region ::MAP, sales ::CHOROPLETH` — the documented shorthand
    // for a map's fill measure (`measure_of`, `src/map/mod.rs`) — keeps
    // its own human name too, the same as a `::BIVARIATE` column already
    // does (#606): a bivariate legend naming both its measures needs the
    // *first* one's real name, not just the second's, and by the time
    // `measure_of` reclassifies this column from `Role::Geometry` to the
    // real `Role::Value(Kind::Bar)` the original SQL text is gone, so the
    // name has to survive the rewrite, not be recovered after it.
    #[test]
    fn a_second_geometry_column_used_as_the_fill_measure_keeps_its_name() {
        let (s, roles, n) =
            rewrite("SELECT geo ::MAP, sales ::CHOROPLETH, share ::BIVARIATE FROM t");
        // Neither geometry column is cast to DOUBLE — `sales` may still
        // resolve to real WKT text at Rust level (`measure_of` is the one
        // that checks), and the *other* one always is.
        assert!(s.contains("geo AS c0") && s.contains("sales AS c1"), "{s}");
        assert_eq!(
            roles,
            vec![
                (0, Role::Geometry),
                (1, Role::Geometry),
                (2, Role::Bivariate)
            ]
        );
        assert_eq!(
            n,
            vec![
                (0, "geo".to_string()),
                (1, "sales".to_string()),
                (2, "share".to_string())
            ]
        );
    }
}

#[cfg(test)]
mod decimal_x_tests {
    use super::*;

    #[test]
    fn decimal_strings_on_x_are_numeric() {
        let s = |v: &[&str]| {
            v.iter()
                .map(|x| Value::Str(x.to_string()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            maybe_decimal(s(&["5.0", "5.2", "-1.5"])),
            vec![Value::Float(5.0), Value::Float(5.2), Value::Float(-1.5)]
        );
        assert_eq!(maybe_decimal(s(&["2019", "2020"])), s(&["2019", "2020"]));
        assert_eq!(maybe_decimal(s(&["1.5", "app"])), s(&["1.5", "app"]));
        assert_eq!(maybe_decimal(s(&["1e3", "2.0"])), s(&["1e3", "2.0"]));
    }
}

#[cfg(test)]
mod requires_tests {
    use super::*;

    #[test]
    fn requires_comments_attach_to_their_statement() {
        let p = plan(
            "SELECT 1 ::METRIC;\n-- optional output of the run\n-- @requires 'data/run/x.parquet', data/run/y.csv\n\
             SELECT a ::XAXIS, b ::BARCHART FROM 'data/run/x.parquet';\n-- @requiresnothing\nSELECT 2 ::METRIC",
        );
        assert_eq!(p.len(), 3);
        assert!(p[0].requires.is_empty());
        assert_eq!(
            p[1].requires,
            vec![vec!["data/run/x.parquet"], vec!["data/run/y.csv"]]
        );
        assert!(p[2].requires.is_empty());
        assert!(!p[1].sql.contains("@requires"));
    }

    #[test]
    fn name_attaches_to_its_statement_across_a_blank_line() {
        // `split_statements` splits on `;` alone, so everything between two
        // `;`s — comments, blank lines and all — is one statement's raw
        // text; a `-- @name` line reaches `Panel::name` the same way whether
        // or not a blank line sits between it and the SQL (#518).
        let p = plan(
            "-- @name kpi\n\nSELECT 1 ::METRIC;\n\
             -- @name chart\nSELECT a ::XAXIS, b ::BARCHART FROM t;\n\
             SELECT 2 ::METRIC",
        );
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].name, Some("kpi".to_string()));
        assert_eq!(p[1].name, Some("chart".to_string()));
        assert_eq!(p[2].name, None);
        assert!(!p[0].sql.contains("@name"));
    }

    #[test]
    fn fit_survives_planning_in_its_section() {
        // #400: a `'fit'::FIT` marker is planned as its own (non-setup)
        // directive statement inside its ::TAB's section, and the wire
        // token the browser matches on is "FIT" — like ::HEIGHT / ::TAB.
        let p = plan(
            "SELECT 'Overview'::TAB;
             SELECT 'fit'::FIT;
             SELECT 1 AS x ::XAXIS, 2 AS y ::BARCHART;
             SELECT 'Details'::TAB;
             SELECT 3 ::METRIC",
        );
        assert_eq!(p.len(), 5);
        assert!(!p[1].setup);
        assert_eq!(p[1].roles, vec![(0, Role::Fit)]);
        assert_eq!(p[1].roles[0].1.token(), "FIT");
        assert!(crate::roles::is_directive_panel(&p[1].roles));
        assert_eq!(p[1].tabs, vec![0], "in the Overview tab's section");
        assert_eq!(p[1].sql.trim(), "SELECT 'fit' AS c0");
        let fits = p
            .iter()
            .filter(|q| q.roles.iter().any(|(_, r)| *r == Role::Fit))
            .count();
        assert_eq!(fits, 1);
        // the alias plans to the same role
        let q = plan("SELECT 'fit'::FIT_SCREEN");
        assert_eq!(q[0].roles, vec![(0, Role::Fit)]);
    }

    #[test]
    fn a_tab_passes_its_requires_to_its_section() {
        let p = plan(
            "SELECT 1 ::METRIC;
             -- @requires a.parquet
SELECT 'A'::TAB;
             SELECT 2 ::METRIC;
             CREATE TEMP VIEW v AS SELECT 1;
             SELECT 'dark'::THEME;
             -- @requires b.parquet
SELECT 'B1'::SUBTAB;
             -- @requires c.parquet
SELECT 3 ::METRIC;
             SELECT 'B2'::SUBTAB;
             SELECT 4 ::METRIC;
             SELECT 'Plain'::TAB;
             SELECT 5 ::METRIC",
        );
        let tab: Vec<Vec<Vec<String>>> = p.iter().map(Panel::all_requires).collect();
        let r = |f: &str| vec![f.to_string()];
        let (a, b, c) = (r("a.parquet"), r("b.parquet"), r("c.parquet"));
        assert_eq!(
            tab,
            vec![
                vec![],                     // before the first tab
                vec![a.clone()],            // the tab: its own
                vec![a.clone()],            // its panel
                vec![],                     // setup: only its own
                vec![],                     // chrome: the whole dashboard
                vec![b.clone(), a.clone()], // the sub-tab: its own + the tab's
                vec![c, a.clone(), b],      // its panel: own + tab + sub-tab
                vec![a.clone()],            // the next sub-tab
                vec![a.clone()],
                vec![], // a new tab starts fresh
                vec![],
            ]
        );
        assert_eq!(p[3].tab_requires, vec![vec!["a.parquet".to_string()]]);
        assert_eq!(
            p.iter().map(Panel::tab_kind).collect::<Vec<_>>()[..3],
            [None, Some(false), None]
        );
        assert_eq!(p[5].tab_kind(), Some(true));
        // where they are decided: the tab, then the sub-tab
        assert_eq!(p[6].tabs, [1, 5]);
        assert_eq!(p[5].tabs, [1]);
        assert_eq!(p[2].tabs, [1]);
        assert!(p[1].tabs.is_empty() && p[4].tabs.is_empty() && p[0].tabs.is_empty());
        assert_eq!(p[10].tabs, [9]);
    }

    #[test]
    fn missing_input_errors_are_recognised() {
        assert!(is_missing_input_error(
            r#"IO Error: No files found that match the pattern "x.parquet""#
        ));
        assert!(is_missing_input_error(
            "Catalog Error: Table with name t does not exist!"
        ));
        assert!(!is_missing_input_error(
            "Binder Error: Referenced column \"y\" not found"
        ));
    }
}

#[cfg(test)]
mod xline_date_tests {
    use super::*;

    // #44: a DATE/TIMESTAMP ::XLINE has no DOUBLE cast — it travels as text and
    // becomes an x position in the date axis's units (epoch seconds).
    #[test]
    fn a_date_xline_is_not_cast_to_double() {
        let (s, _, _) =
            rewrite("SELECT d ::XAXIS, v ::LINECHART, DATE '2026-03-15' ::XLINE FROM t");
        assert!(s.contains("DATE '2026-03-15' AS c2"), "{s}");
        assert!(!s.contains("AS DOUBLE) AS c2"), "{s}");
    }

    #[test]
    fn xline_values_become_x_positions() {
        let vals = vec![
            Value::Str("2026-03-15".into()),
            Value::Na,
            Value::Str("2026-03-15 12:00:00".into()),
        ];
        assert_eq!(
            coerce_for_role(Role::VLine, vals),
            vec![
                Value::DateTime(1_773_532_800),
                Value::Na,
                Value::DateTime(1_773_576_000)
            ]
        );
        // Numbers (BIGINT/DECIMAL arrive as strings) stay numbers.
        let vals = vec![
            Value::Str("12".into()),
            Value::Float(3.5),
            Value::Str("1.25".into()),
        ];
        assert_eq!(
            coerce_for_role(Role::VLine, vals),
            vec![Value::Float(12.0), Value::Float(3.5), Value::Float(1.25)]
        );
    }
}

#[cfg(test)]
mod option_label_tests {
    use super::*;
    use crate::{InputKind, Role};
    #[test]
    fn option_label_is_a_positional_column_of_an_input() {
        let p = plan("SELECT run AS run ::DROPDOWN, strftime(w, '%d %b') || ' — ' || run AS run_label ::OPTION_LABEL, 'Run'::LABEL FROM runs;");
        let p = &p[0];
        assert!(
            p.roles.contains(&(0, Role::Input(InputKind::Dropdown))),
            "{:?}",
            p.roles
        );
        assert!(p.roles.contains(&(1, Role::OptionLabel)), "{:?}", p.roles);
        assert!(
            p.sql.contains("run AS run") && p.sql.contains("AS c1"),
            "{}",
            p.sql
        );
        // an input statement still: ::DATE stays the input role next to it
        let p = plan("SELECT DATE '2026-01-01' AS d ::DATE, 'x' ::OPTION_LABEL;");
        assert!(
            p[0].roles.contains(&(0, Role::Input(InputKind::Date))),
            "{:?}",
            p[0].roles
        );
    }
}

#[cfg(test)]
mod union_tests {
    use super::*;

    // #294: a top-level UNION ALL's later branches left their ::ROLE casts
    // unstripped — DuckDB then saw e.g. `week::XAXIS` as a real (nonexistent)
    // type cast and raised a raw SQL error instead of the panel rendering.
    #[test]
    fn roles_are_stripped_from_every_union_all_branch() {
        let (s, roles, names) = rewrite(
            "SELECT week::XAXIS, metric::CATEGORY, n::LINECHART FROM sessions WHERE metric = 'A'\n\
             UNION ALL\n\
             SELECT week::XAXIS, metric::CATEGORY, n::LINECHART FROM sessions WHERE metric = 'B'",
        );
        assert!(
            !s.contains("::XAXIS") && !s.contains("::CATEGORY") && !s.contains("::LINECHART"),
            "{s}"
        );
        // The main (first) branch's roles decide the panel's shape.
        assert_eq!(
            roles,
            vec![
                (0, Role::X),
                (1, Role::Category),
                (2, Role::Value(Kind::Line))
            ]
        );
        assert_eq!(names, vec![(0, "week".to_string()), (2, "n".to_string())]);
        // Both branches keep the same positional aliases and DOUBLE cast on
        // the measure column, so DuckDB can union them without a type error.
        assert_eq!(s.matches("week AS c0").count(), 2, "{s}");
        assert_eq!(s.matches("metric AS c1").count(), 2, "{s}");
        assert_eq!(s.matches("CAST(n AS DOUBLE) AS c2").count(), 2, "{s}");
        assert_eq!(s.matches("UNION ALL").count(), 1, "{s}");
    }

    // A later branch need not repeat the casts: its bare columns just take
    // the same positional aliases as the main branch.
    #[test]
    fn a_later_branch_without_casts_still_gets_positional_aliases() {
        let (s, roles, _) =
            rewrite("SELECT week::XAXIS, n::LINECHART FROM a UNION ALL SELECT week, n FROM b");
        assert_eq!(roles, vec![(0, Role::X), (1, Role::Value(Kind::Line))]);
        assert_eq!(s.matches("week AS c0").count(), 2, "{s}");
        assert!(s.trim_end().ends_with("n AS c1 FROM b"), "{s}");
    }

    // Three-way UNION ALL (and plain UNION / INTERSECT / EXCEPT): every
    // branch gets stripped, not just a second one.
    #[test]
    fn three_way_union_and_other_set_ops_all_strip() {
        for op in ["UNION ALL", "UNION", "INTERSECT", "EXCEPT"] {
            let sql = format!(
                "SELECT week::XAXIS, n::LINECHART FROM a {op} SELECT week::XAXIS, n::LINECHART FROM b {op} SELECT week::XAXIS, n::LINECHART FROM c"
            );
            let (s, roles, _) = rewrite(&sql);
            assert!(
                !s.contains("::XAXIS") && !s.contains("::LINECHART"),
                "{op}: {s}"
            );
            assert_eq!(
                roles,
                vec![(0, Role::X), (1, Role::Value(Kind::Line))],
                "{op}"
            );
            assert_eq!(s.matches("CAST(n AS DOUBLE) AS c1").count(), 3, "{op}: {s}");
        }
    }

    // A trailing ORDER BY/LIMIT on the whole UNION result doesn't confuse the
    // branch-finder into treating it as another branch.
    #[test]
    fn order_by_and_limit_after_the_union_are_left_alone() {
        let (s, roles, _) = rewrite(
            "SELECT week::XAXIS, n::LINECHART FROM a UNION ALL SELECT week::XAXIS, n::LINECHART FROM b ORDER BY 1 LIMIT 10",
        );
        assert_eq!(roles, vec![(0, Role::X), (1, Role::Value(Kind::Line))]);
        assert!(s.trim_end().ends_with("ORDER BY 1 LIMIT 10"), "{s}");
        assert_eq!(s.matches("CAST(n AS DOUBLE) AS c1").count(), 2, "{s}");
    }

    // No UNION at all: unchanged behaviour (single-span path).
    #[test]
    fn a_plain_query_is_unaffected() {
        let (s, roles, names) = rewrite("SELECT d ::XAXIS, v ::LINECHART FROM t");
        assert!(s.contains("CAST(v AS DOUBLE) AS c1"), "{s}");
        assert_eq!(roles, vec![(0, Role::X), (1, Role::Value(Kind::Line))]);
        assert_eq!(names, vec![(0, "d".to_string()), (1, "v".to_string())]);
    }
}

#[cfg(test)]
mod describe_tests {
    use super::*;

    #[test]
    fn describe_summarize_show_are_tables() {
        for (src, q) in [
            ("DESCRIBE sales", "SELECT * FROM (DESCRIBE sales)"),
            (
                "summarize SELECT * FROM t;",
                "SELECT * FROM (summarize SELECT * FROM t)",
            ),
            ("SHOW TABLES", "SELECT * FROM (SHOW TABLES)"),
        ] {
            let p = &plan(src)[0];
            assert!(!p.setup, "{src}");
            assert_eq!(p.sql, q);
            assert_eq!(p.roles, vec![(0, Role::Table)]);
        }
        // #1582: which of them are queries nobody sees
        for q in [
            "SELECT a, b FROM t",
            "SELECT 'web' AS channel, 5 AS revenue",
            "WITH x AS (SELECT 1) SELECT * FROM x",
            "FROM t",
        ] {
            assert!(super::is_undrawn_query(q), "{q}");
        }
        for q in [
            "SELECT setseed(0.5)",
            "WITH x AS (SELECT 1) INSERT INTO t SELECT * FROM x",
            "CREATE TABLE t AS SELECT 1",
            "SET VARIABLE x = 1",
        ] {
            assert!(!super::is_undrawn_query(q), "{q}");
        }
        // anything else without a role stays setup
        assert!(plan("CREATE TEMP VIEW v AS SELECT 1")[0].setup);
        assert!(plan("SET VARIABLE x = 1")[0].setup);
    }
}

#[cfg(test)]
mod role_before_alias_tests {
    use super::*;

    // #1047: `expr::ROLE AS alias`, the cast before the alias (the order a SQL
    // cast usually takes), reached DuckDB as a cast to a type named after the
    // role. It now reads as `expr AS alias ::ROLE`.
    #[test]
    fn a_role_before_the_alias_is_read_as_after_it() {
        let a = plan("SELECT item::XAXIS, sum(units)::BARCHART AS total_units FROM m5 GROUP BY 1 ORDER BY total_units DESC");
        let b = plan("SELECT item::XAXIS, sum(units) AS total_units ::BARCHART FROM m5 GROUP BY 1 ORDER BY total_units DESC");
        assert_eq!(a[0].roles, b[0].roles);
        assert_eq!(a[0].sql, b[0].sql);
        assert!(!a[0].sql.contains("::BARCHART"), "{}", a[0].sql);
        // the alias names the series, as after the cast
        assert_eq!(
            column_labels("SELECT x::XAXIS, (sum(y))::LINECHART AS \"Revenue\" FROM t GROUP BY 1"),
            vec![(0, "x".to_string()), (1, "Revenue".to_string())]
        );
    }

    #[test]
    fn real_casts_and_the_usual_order_stay_as_they_are() {
        // a SQL type (also an input role) before an alias is a cast
        for s in [
            "SELECT d::DATE AS day, n::BARCHART FROM t",
            "SELECT c::TEXT AS name, n::BARCHART FROM t",
        ] {
            assert_eq!(normalize_role_alias(s), s);
        }
        let s = "SELECT x AS a ::XAXIS, y AS b ::BARCHART FROM t";
        assert_eq!(normalize_role_alias(s), s);
        // not a role at all: left for DuckDB
        let s = "SELECT x::DOUBLE AS a FROM t";
        assert_eq!(normalize_role_alias(s), s);
        // every branch of a UNION, and an input
        let n = normalize_role_alias("SELECT region::DROPDOWN AS region FROM a UNION ALL SELECT r::DROPDOWN AS region FROM b");
        assert_eq!(n.matches("AS region ::DROPDOWN").count(), 2, "{n}");
    }
}

#[cfg(test)]
mod order_by_alias_tests {
    use super::*;

    #[test]
    fn a_group_by_alias_error_gets_a_hint() {
        let (sql, _, _) = rewrite(
            "SELECT date_trunc('month', d) AS m ::XAXIS, sum(n)::LINECHART FROM t GROUP BY m",
        );
        let err = "Binder Error: Referenced column \"m\" not found in FROM clause! Candidate bindings: \"d\"";
        assert!(group_by_alias_hint(err, &sql).is_some_and(|h| h.contains("GROUP BY 1")));
        // not in GROUP BY / HAVING: no hint
        assert!(group_by_alias_hint(
            "Binder Error: Referenced column \"zz\" not found in FROM clause!",
            &sql
        )
        .is_none());
    }

    // #1046: every select item is renamed `c{i}`, so an `ORDER BY <alias>`
    // found no such column. DuckDB resolves an ORDER BY name to the select
    // list's alias first, so the alias now points at its `c{i}`.
    #[test]
    fn order_by_an_alias_points_at_its_column() {
        let (s, _, _) = rewrite("SELECT item::XAXIS, sum(units) AS total_units ::BARCHART FROM m5 GROUP BY item ORDER BY total_units DESC LIMIT 5");
        assert!(s.contains("ORDER BY c1 DESC"), "{s}");
        assert!(s.trim_end().ends_with("LIMIT 5"), "{s}");
        // quoted, several items, NULLS LAST, and a plain column left alone
        let (s, _, _) = rewrite("SELECT region::XAXIS, sum(x) AS \"Revenue\" ::BARCHART, count(*) AS n ::LINECHART FROM t GROUP BY 1 ORDER BY \"Revenue\" DESC NULLS LAST, n, region");
        assert!(s.contains("ORDER BY c1 DESC NULLS LAST, c2, region"), "{s}");
        // the role before the alias (#1047) too
        let (s, _, _) = rewrite(
            "SELECT item::XAXIS, sum(units)::BARCHART AS total FROM m5 GROUP BY 1 ORDER BY total",
        );
        assert!(s.contains("ORDER BY c1"), "{s}");
    }

    #[test]
    fn other_order_bys_stay() {
        // an expression, a window's ORDER BY, a subquery's, and a table (which keeps its names)
        for q in [
            "SELECT x::XAXIS, sum(y) AS total ::BARCHART FROM t GROUP BY 1 ORDER BY sum(y) DESC",
            "SELECT x::XAXIS, row_number() OVER (ORDER BY total) AS r ::BARCHART FROM (SELECT x, 1 AS total FROM t ORDER BY total)",
            "SELECT name AS \"Name\" ::TABLE, n AS total FROM t ORDER BY total",
        ] {
            let (s, _, _) = rewrite(q);
            assert!(!s.contains("ORDER BY c"), "{q} → {s}");
        }
    }
}

#[cfg(test)]
mod error_hint_tests {
    use super::*;

    // #1056: three common mistakes whose DuckDB error pointed nowhere.
    #[test]
    fn two_selects_without_a_semicolon_are_spotted() {
        assert!(missing_semicolon(
            "SELECT 1 AS m FROM t\nSELECT m::XAXIS, u::LINECHART FROM s"
        ));
        for ok in [
            "SELECT a::XAXIS, b::BARCHART FROM t UNION ALL SELECT a, b FROM s",
            "WITH x AS (SELECT 1) SELECT * FROM x",
            "SELECT a FROM (SELECT 1 AS a)",
            "CREATE TABLE t AS SELECT 1",
            "SELECT 1 EXCEPT SELECT 2",
        ] {
            assert!(!missing_semicolon(ok), "{ok}");
        }
    }

    #[test]
    fn a_role_reaching_duckdb_as_a_type_gets_a_hint() {
        let h = error_hint(
            "Catalog Error: Type with name MONEY does not exist! Did you mean \"JSON\"?",
            "SELECT m AS c0, CAST(revenue::MONEY AS DOUBLE) AS c1",
        )
        .unwrap();
        assert!(h.contains("one role") && h.contains("YFORMAT"), "{h}");
        let h = error_hint(
            "Catalog Error: Type with name YAXIS does not exist!",
            "SELECT x AS c0, CAST(y::YAXIS AS DOUBLE) AS c1",
        )
        .unwrap();
        assert!(h.contains("one role"), "{h}");
        // a real unknown type is not ours
        assert!(error_hint(
            "Catalog Error: Type with name FOO does not exist!",
            "SELECT x::FOO"
        )
        .is_none());
    }

    #[test]
    fn parser_errors_from_role_syntax_get_a_hint() {
        // #1083: two aliases around a role cast
        let h = error_hint(
            "Parser Error: syntax error at or near \"AS\" LINE 1: SELECT month AS c0, CAST(sum(units) AS \"v\" AS DOUBLE) AS c1",
            "SELECT month AS c0, CAST(sum(units) AS \"v\" AS DOUBLE) AS c1 FROM sales GROUP BY ALL",
        )
        .unwrap();
        assert!(h.contains("one alias per column"), "{h}");
        // a statement without a ';' before it
        let h = error_hint(
            "Parser Error: syntax error at or near \"SELECT\" LINE 4: SELECT month::XAXIS, sum(units)::BARCHART ... ^",
            "CREATE TABLE sales AS SELECT 1 AS a SELECT month::XAXIS FROM sales",
        )
        .unwrap();
        assert!(h.contains("starts at line 4") && h.contains("';'"), "{h}");
        let h = error_hint(
            "Parser Error: syntax error at or near \"s\" LINE 4: WITH s AS (SELECT month ...",
            "x",
        )
        .unwrap();
        assert!(h.contains("`WITH …`"), "{h}");
        // the first line is not a new statement
        assert!(error_hint(
            "Parser Error: syntax error at or near \"SELECT\" LINE 1: SELECT SELECT",
            "x"
        )
        .is_none());
        // a role cast after FROM: in the quoted line, or (cut short) in the statement
        let h = error_hint(
            "Parser Error: syntax error at or near \"::\" LINE 2: ::SCATTER; ^",
            "x",
        )
        .unwrap();
        assert!(h.contains("`n::SCATTER`"), "{h}");
        let h = error_hint(
            "Parser Error: syntax error at or near \"::\" LINE 1: ...2)) t(d, n) ^",
            "SELECT d AS c0 FROM (VALUES ('a', 2)) t(d, n) ::SCATTER",
        )
        .unwrap();
        assert!(h.contains("`n::SCATTER`"), "{h}");
        // a real cast after FROM is not a role
        assert!(error_hint(
            "Parser Error: syntax error at or near \"::\" LINE 1: ... ^",
            "SELECT a AS c0 FROM t WHERE d::DATE"
        )
        .is_none());
        // a chained role in a table: the table's fix
        let h = error_hint_in(
            "Catalog Error: Type with name MONEY does not exist!",
            "SELECT region::MONEY, plan FROM regions",
            true,
        )
        .unwrap();
        assert!(h.contains("in a table") && !h.contains("YFORMAT"), "{h}");
    }

    #[test]
    fn an_alias_of_the_same_select_gets_a_hint() {
        // #1081
        let src = "SELECT strftime(month, '%b') AS mo_name, sum(units) AS \"Units\" ::BARCHART, mo_name::XAXIS FROM sales GROUP BY ALL";
        let h = lateral_alias_hint(
            "Binder Error: Referenced column \"mo_name\" not found in FROM clause! Candidate bindings: \"month\"",
            src,
        )
        .unwrap();
        assert!(h.contains("`strftime(month, '%b')::XAXIS`"), "{h}");
        // defined but not used later: some other cause
        assert!(lateral_alias_hint(
            "Binder Error: Referenced column \"mo_name\" not found",
            "SELECT mo_name::XAXIS, strftime(month, '%b') AS mo_name FROM sales"
        )
        .is_none());
        assert!(
            lateral_alias_hint("Binder Error: Referenced column \"zz\" not found", src).is_none()
        );
    }

    #[test]
    fn cte_names_and_the_first_item_without_a_role() {
        assert_eq!(
            cte_names("WITH recv AS (SELECT 1), \"Agg\" AS MATERIALIZED (SELECT (2)) SELECT 1"),
            ["recv", "agg"]
        );
        assert_eq!(
            cte_names("WITH RECURSIVE r(n) AS (SELECT 1) SELECT * FROM r"),
            ["r"]
        );
        assert!(cte_names("SELECT 1 AS x").is_empty());
        let roles = [(1, Role::Value(Kind::Bar)), (2, Role::Flip)];
        assert_eq!(
            first_unroled_item(
                "SELECT region AS c0, CAST(sum(u) AS DOUBLE) AS c1, 1 AS c2 FROM s",
                &roles
            )
            .as_deref(),
            Some("region")
        );
        assert_eq!(
            first_unroled_item("SELECT 'T' AS c0, x AS c1 FROM s", &[(1, Role::Flip)]),
            None
        );
    }

    #[test]
    fn text_on_a_number_role_gets_a_hint() {
        let h = error_hint("Conversion Error: Could not convert string 'All' to DOUBLE when casting from source column stage", "SELECT CAST(stage AS DOUBLE) AS c0, n AS c1").unwrap();
        assert!(h.contains("`stage`") && h.contains("::XAXIS"), "{h}");
    }
}
