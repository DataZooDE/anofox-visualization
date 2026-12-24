//! The script the page gets.
//!
//! The page plans a dashboard itself (roles, tabs, layout, tours), so it needs
//! a script — but viewers must not see the SQL that reads the data. Every
//! data statement is cut down to its select list: roles and column names stay,
//! expressions become `NULL`, and `FROM` and all behind it is replaced by the
//! variables the statement reads. It never runs: [`crate::sql::plan`] of both
//! scripts is the same but for the SQL.

use crate::host::serving::quote_ident;
use crate::sql::deps::Deps;
use crate::sql::{self, lex, Panel, SelectItem};
use crate::Role;

/// Header and comment lines the page itself reads (`web/app.js`).
const LINES: &[&str] = &[
    "title",
    "group",
    "description",
    "author",
    "date",
    "abstract",
    "name",
    "inputs",
    "layout",
    "markdown_style",
    "astables",
    "term",
    "tour",
    "tour_autostart",
];

/// `script` without its data SQL.
pub fn script(script: &str) -> String {
    let panels = sql::plan(script);
    let deps = super::reads(&panels);
    let mut out = String::new();
    let mut at = 0;
    for raw in sql::split_statements(script) {
        out.push_str(&lines(&raw));
        let own = sql::strip_comments(&raw);
        let stmt = sql::normalize_role_alias(own.trim());
        if stmt.trim().is_empty() {
            continue;
        }
        if let (Some(p), Some(d)) = (panels.get(at), deps.get(at)) {
            out.push_str(&statement(at, stmt.trim(), p, d));
            out.push_str(";\n");
        }
        at += 1;
    }
    out
}

/// `script` with an `x` for all that is not a line comment, line by line: a
/// `-- @title` inside a value is data, not a header.
pub(super) fn comments(script: &str) -> String {
    let mut out = String::new();
    for t in lex::tokenize(script) {
        let text = t.text(script);
        if t.kind == lex::TokKind::LineComment {
            out.push_str(text);
            continue;
        }
        for part in text.split_inclusive('\n') {
            if !part.trim().is_empty() {
                out.push('x');
            }
            if part.ends_with('\n') {
                out.push('\n');
            }
        }
    }
    out
}

/// The comment lines of a statement that the page reads. A `-- @tour` block
/// is its line and the ones after it up to a line that isn't a comment.
fn lines(raw: &str) -> String {
    let mut out = String::new();
    let mut in_tour = false;
    for l in comments(raw).lines().map(str::trim) {
        let Some(c) = l.strip_prefix("--") else {
            in_tour = false;
            continue;
        };
        let key = c.trim().strip_prefix('@').map(|k| {
            k.split(char::is_whitespace)
                .next()
                .unwrap_or("")
                .to_string()
        });
        let keep = match &key {
            Some(k) => {
                in_tour = k == "tour";
                LINES.contains(&k.as_str())
            }
            None => in_tour && !c.trim().is_empty(),
        };
        if keep {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

fn statement(at: usize, stmt: &str, p: &Panel, deps: &Deps) -> String {
    if p.setup && p.roles.is_empty() {
        return if sql::is_undrawn_query(stmt) {
            "SELECT NULL".into()
        } else {
            // the page only asks which variables setup sets
            let name = sql::vars::set_variable_name(stmt).unwrap_or_else(|| "__setup".into());
            format!("SET VARIABLE {} = NULL", quote_ident(&name))
        };
    }
    let no_from = lex::find_top_level_keyword(stmt, "FROM", 0).is_none();
    if no_from && super::literal::rows(&p.sql).is_some() {
        return stmt.to_string();
    }
    let mut items: Vec<String> = match &p.contract {
        Some(c) => contract_items(stmt, &c.macro_name),
        None => sql::select_items(stmt).iter().map(item).collect(),
    };
    if items.is_empty() {
        // `DESCRIBE t`: a table of whatever comes back
        items.push("* ::TABLE".into());
    }
    // the number keeps two statements of one shape apart: the page finds a
    // statement by its SQL
    let mut out = format!("SELECT {} WHERE {at} = {at}", items.join(", "));
    if let Deps::Vars(names) = deps {
        for n in names {
            let n = n.replace('\'', "''");
            out.push_str(&format!(" AND getvariable('{n}') IS NULL"));
        }
    }
    out
}

fn item(it: &SelectItem) -> String {
    let role = it
        .role
        .map(|r| format!(" ::{}", r.token()))
        .unwrap_or_default();
    if it.is_star() {
        return format!("*{role}");
    }
    let alias = it
        .alias
        .as_ref()
        .map(|a| format!(" AS {}", quote_ident(a)))
        .unwrap_or_default();
    let expr = match (&it.alias, lex::simple_ident(&it.expr)) {
        // a value the page's plan reads (a label, a mode), shown to viewers
        _ if it.role.is_some() && is_literal(&it.expr) => it.expr.clone(),
        // a bare column: its name is the column's name
        (None, Some(name)) => quote_ident(&name),
        // (in brackets: a bare word would name the column)
        _ => "(NULL)".into(),
    };
    format!("{expr}{alias}{role}")
}

fn is_literal(expr: &str) -> bool {
    let toks: Vec<lex::Token> = lex::tokenize(expr)
        .into_iter()
        .filter(|t| !t.is_trivia())
        .collect();
    matches!(toks.as_slice(), [t] if matches!(t.kind, lex::TokKind::String | lex::TokKind::Number)
        || t.is_word(expr, "true") || t.is_word(expr, "false") || t.is_word(expr, "null"))
}

/// The select list of a contract plot: the call without its arguments.
fn contract_items(stmt: &str, macro_name: &str) -> Vec<String> {
    let mut called = false;
    sql::select_items(stmt)
        .iter()
        .map(|it| {
            let call = !called && it.role.is_none() && {
                let e = it.expr.to_ascii_lowercase();
                e.strip_prefix(macro_name)
                    .is_some_and(|r| r.trim_start().starts_with('('))
            };
            if call {
                called = true;
                return format!("{macro_name}(t)");
            }
            item(it)
        })
        .collect()
}

/// Is `role` one whose panel shows data (and so is a panel of its own, even
/// when its rows are constant)?
pub(super) fn shows_data(role: Role) -> bool {
    role.category() == "chart"
        || matches!(
            role,
            Role::Metric(_) | Role::Table | Role::Record | Role::PagedTable
        )
}
