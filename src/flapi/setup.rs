//! A dashboard's setup, as flAPI can run it.
//!
//! flAPI runs `setup_sql` for every call, on a new connection to a database
//! that all calls share. So whatever the script creates must live in that
//! connection alone: `CREATE TABLE a` becomes `CREATE OR REPLACE TEMP TABLE a`.
//! What would change the shared database, or needs a right the connection
//! doesn't have, is refused.

use crate::sql::lex::{self, code_tokens, TokKind, Token};

/// What a setup statement does, for the caller's checks.
pub enum Setup {
    /// Reads its sources now (a table, a variable, an `INSERT`).
    Now(String),
    /// Defines a view or macro of that name (lower case): read when used.
    Later(String, String),
    /// Nothing to run.
    Skip,
}

/// `stmt` for `setup_sql`. `created`: the tables (lower case) that
/// setup statements before it made; it adds its own.
pub fn convert(stmt: &str, created: &mut Vec<String>) -> Result<Setup, String> {
    let toks = code_tokens(stmt);
    let end = toks
        .iter()
        .rev()
        .find(|t| !t.is_punct(stmt, ';'))
        .map_or(0, |t| t.end);
    let word = |i: usize, w: &str| toks.get(i).is_some_and(|t| t.is_word(stmt, w));
    let as_is = || Ok(Setup::Now(stmt[..end].to_string()));
    if word(0, "create") {
        return create(&stmt[..end], &toks, created);
    }
    if (word(0, "set") || word(0, "reset")) && word(1, "variable") {
        return as_is();
    }
    if word(0, "set") && (word(1, "timezone") || word(1, "calendar")) {
        return as_is();
    }
    // where a write starts: `WITH … INSERT INTO t …` is one too
    let query = crate::sql::is_query_statement(stmt);
    let write = if query {
        lex::find_top_level_any(stmt, &["INSERT", "UPDATE", "DELETE", "MERGE"], 0)
            .and_then(|(at, _)| toks.iter().position(|t| t.start == at))
    } else {
        Some(0)
    };
    let Some(at) = write else {
        // rows of a query without a role go nowhere; one run for its effect
        // (`SELECT setseed(0.5)`) stays
        return if crate::sql::is_undrawn_query(stmt) {
            Ok(Setup::Skip)
        } else {
            as_is()
        };
    };
    let target = if word(at, "insert") {
        // `INSERT OR REPLACE INTO t`
        let into = (at + 1..at + 4).find(|&i| word(i, "into"));
        into.and_then(|i| object(stmt, &toks, i + 1))
    } else if word(at, "delete") && word(at + 1, "from") {
        object(stmt, &toks, at + 2)
    } else if word(at, "update") {
        object(stmt, &toks, at + 1)
    } else {
        None
    };
    if target.is_some_and(|(name, _)| created.contains(&name.to_lowercase())) {
        return as_is();
    }
    if query || ["insert", "delete", "update"].iter().any(|w| word(0, w)) {
        return Err(shared(stmt));
    }
    if word(0, "load") || word(0, "install") || word(0, "attach") || word(0, "use") {
        return Err(format!(
            "`{}` can't run per request: put it in the `init` of the flAPI connection",
            head(stmt)
        ));
    }
    Err(format!(
        "`{}` can't be part of a dashboard that flAPI serves: setup may create tables, views and macros and set variables",
        head(stmt)
    ))
}

fn shared(stmt: &str) -> String {
    format!(
        "`{}` changes a table that this script did not create: flAPI's database is shared by all viewers",
        head(stmt)
    )
}

/// Refuses a write inside a `WITH`, as in `WITH w AS (INSERT INTO t …) SELECT …`:
/// each statement that DuckDB takes there but a query.
pub fn no_nested_write(stmt: &str) -> Result<(), String> {
    let toks = code_tokens(stmt);
    let word = |i: usize, w: &str| toks.get(i).is_some_and(|t| t.is_word(stmt, w));
    let named = |i: usize| {
        let kind = toks.get(i).map(|t| t.kind);
        matches!(kind, Some(TokKind::Word | TokKind::QuotedIdent))
    };
    let later = |i: usize, w: &str| (i..toks.len()).any(|j| word(j, w));
    let mut depth = 0;
    let writes = (0..toks.len()).any(|i| {
        let (open, close) = (toks[i].is_punct(stmt, '('), toks[i].is_punct(stmt, ')'));
        depth += i32::from(open) - i32::from(close);
        let body = open && i > 0 && (word(i - 1, "as") || word(i - 1, "materialized"));
        // (behind a `)`: one with a WITH of its own)
        let next = i + 1;
        depth > 0
            && (body || close)
            && ((word(next, "insert") && (word(next + 1, "into") || word(next + 1, "or")))
                || (word(next, "delete") && word(next + 1, "from"))
                || (word(next, "truncate") && named(next + 1))
                || (word(next, "update") && named(next + 1) && later(next + 2, "set"))
                || (word(next, "copy") && later(next + 2, "to")))
    });
    if writes {
        Err(shared(stmt))
    } else {
        Ok(())
    }
}

/// `CREATE [OR REPLACE] [TEMP] TABLE|VIEW|MACRO|FUNCTION name …`
fn create(stmt: &str, toks: &[Token], created: &mut Vec<String>) -> Result<Setup, String> {
    let word = |i: usize, w: &str| toks.get(i).is_some_and(|t| t.is_word(stmt, w));
    let mut i = 1;
    if word(i, "or") && word(i + 1, "replace") {
        i += 2;
    }
    if word(i, "local") {
        i += 1;
    }
    if word(i, "temp") || word(i, "temporary") {
        i += 1;
    }
    let kind = ["TABLE", "VIEW", "MACRO", "FUNCTION"]
        .into_iter()
        .find(|k| word(i, k))
        .ok_or_else(|| {
            format!(
                "`{}`: a dashboard that flAPI serves may create tables, views and macros only",
                head(stmt)
            )
        })?;
    i += 1;
    if word(i, "if") && word(i + 1, "not") && word(i + 2, "exists") {
        return Err(format!(
            "`{}`: every request makes its own, which would hide one of that name in the connection. Leave out \
             IF NOT EXISTS, or the statement if the connection has it",
            head(stmt)
        ));
    }
    let (name, start) = object(stmt, toks, i).ok_or_else(|| {
        format!(
            "`{}`: write the name without a schema or database, so it belongs to one request only",
            head(stmt)
        )
    })?;
    let sql = format!("CREATE OR REPLACE TEMP {kind} {}", &stmt[start..]);
    let name = name.to_lowercase();
    Ok(match kind {
        "TABLE" => {
            created.push(name);
            Setup::Now(sql)
        }
        _ => Setup::Later(name, sql),
    })
}

/// The unqualified object name at token `i` (`temp.x` is `x`) and where it
/// starts.
fn object(stmt: &str, toks: &[Token], mut i: usize) -> Option<(String, usize)> {
    let dot = |i: usize| toks.get(i).is_some_and(|t| t.is_punct(stmt, '.'));
    if toks.get(i)?.is_word(stmt, "temp") && dot(i + 1) {
        i += 2;
        if toks.get(i)?.is_word(stmt, "main") && dot(i + 1) {
            i += 2;
        }
    }
    let t = toks.get(i)?;
    if !matches!(t.kind, TokKind::Word | TokKind::QuotedIdent) || dot(i + 1) {
        return None;
    }
    Some((crate::sql::simple_ident(t.text(stmt))?, t.start))
}

/// The start of a statement, for a message.
pub fn head(stmt: &str) -> String {
    let one = stmt.split_whitespace().collect::<Vec<_>>().join(" ");
    match one.char_indices().nth(60) {
        Some((at, _)) => format!("{}…", &one[..at]),
        None => one,
    }
}
