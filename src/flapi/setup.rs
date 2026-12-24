//! A dashboard's setup, as flAPI can run it.
//!
//! flAPI runs `setup_sql` for every call, on a new connection to a database
//! that all calls share. So whatever the script creates must live in that
//! connection alone: `CREATE TABLE a` becomes `CREATE OR REPLACE TEMP TABLE a`.
//! What would change the shared database, or needs a right the connection
//! doesn't have, is refused.

use crate::sql::lex::{self, tokenize, TokKind, Token};

/// What a setup statement does, for the caller's checks.
#[derive(Debug, PartialEq, Eq)]
pub enum Setup {
    /// Reads its sources now (a table, a variable, an `INSERT`).
    Now(String),
    /// Defines a view or macro of that name (lower case): read when used.
    Later(String, String),
    /// Nothing to run.
    Skip,
}

/// `stmt` for `setup_sql`. `created`: the tables and views (lower case) that
/// setup statements before it made; it adds its own.
pub fn convert(stmt: &str, created: &mut Vec<String>) -> Result<Setup, String> {
    let toks: Vec<Token> = tokenize(stmt)
        .into_iter()
        .filter(|t| !t.is_trivia())
        .collect();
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
    if crate::sql::is_query_statement(stmt) {
        // `WITH … INSERT INTO t …`
        if lex::find_top_level_any(stmt, &["INSERT", "UPDATE", "DELETE", "MERGE"], 0).is_some() {
            return Err(shared(stmt));
        }
        // rows of a query without a role go nowhere; one run for its effect
        // (`SELECT setseed(0.5)`) stays
        return if crate::sql::is_undrawn_query(stmt) {
            Ok(Setup::Skip)
        } else {
            as_is()
        };
    }
    let target = if (word(0, "insert") && word(1, "into")) || (word(0, "delete") && word(1, "from"))
    {
        Some(2)
    } else if word(0, "update") {
        Some(1)
    } else {
        None
    };
    if let Some(i) = target {
        return match object(stmt, &toks, i) {
            Some((name, _)) if created.contains(&name.to_lowercase()) => as_is(),
            _ => Err(shared(stmt)),
        };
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

/// Refuses a write in brackets, as in `WITH w AS (INSERT INTO t …) SELECT …`.
pub fn no_nested_write(stmt: &str) -> Result<(), String> {
    let toks: Vec<Token> = tokenize(stmt)
        .into_iter()
        .filter(|t| !t.is_trivia())
        .collect();
    let word = |i: usize, w: &str| toks.get(i).is_some_and(|t| t.is_word(stmt, w));
    let writes = (0..toks.len()).any(|i| {
        toks[i].is_punct(stmt, '(')
            && ((word(i + 1, "insert") && (word(i + 2, "into") || word(i + 2, "or")))
                || (word(i + 1, "delete") && word(i + 2, "from"))
                || (word(i + 1, "merge") && word(i + 2, "into"))
                || (word(i + 1, "update")
                    && toks
                        .get(i + 2)
                        .is_some_and(|t| matches!(t.kind, TokKind::Word | TokKind::QuotedIdent))))
    });
    if writes {
        Err(shared(stmt))
    } else {
        Ok(())
    }
}

/// `CREATE [OR REPLACE] [TEMP] TABLE|VIEW|MACRO|FUNCTION [IF NOT EXISTS] name …`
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
        i += 3;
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
