//! #1576: the rows of a constant statement, read from its text. flAPI runs no
//! query for a `::BUTTONS` list or a `::COL`, so the plan carries their rows;
//! the evaluator must agree with DuckDB on every statement it accepts, and
//! refuse the rest.

use anofox_visualization::flapi::literal::rows;
use serde_json::{json, Value as Json};
use std::io::Write;
use std::process::{Command, Stdio};

mod common;

/// Statements the evaluator answers, with their rows.
const ACCEPTED: &[(&str, &str)] = &[
    ("SELECT 12 AS c0", r#"[{"c0":12}]"#),
    ("SELECT  'it''s' AS c0 ;", r#"[{"c0":"it's"}]"#),
    ("SELECT CAST(-1.5 AS DOUBLE) AS c0, TRUE AS c1, NULL AS c2", r#"[{"c0":-1.5,"c1":true,"c2":null}]"#),
    ("SELECT 'a' || 'b' || 'c' AS c0", r#"[{"c0":"abc"}]"#),
    ("SELECT $$x 'y'$$ AS c0", r#"[{"c0":"x 'y'"}]"#),
    ("SELECT DATE '2026-02-28' AS d", r#"[{"d":"2026-02-28"}]"#),
    ("SELECT 'x'::VARCHAR AS c0", r#"[{"c0":"x"}]"#),
    ("SELECT ('x') AS c0", r#"[{"c0":"x"}]"#),
    (
        "SELECT v AS strategy, l AS c1, 'Who?' AS c2 FROM (VALUES (2, 'b', 'B'), (1, 'a', 'A')) t(o, v, l) ORDER BY o",
        r#"[{"strategy":"a","c1":"A","c2":"Who?"},{"strategy":"b","c1":"B","c2":"Who?"}]"#,
    ),
    (
        "SELECT route FROM (VALUES ('EU'), ('DE')) AS t(route)",
        r#"[{"route":"EU"},{"route":"DE"}]"#,
    ),
    (
        "SELECT t.\"My x\" AS c0 FROM (VALUES (1, NULL), (2, 2.5)) t(k, \"My x\") ORDER BY k DESC",
        r#"[{"c0":2.5},{"c0":null}]"#,
    ),
    ("SELECT v AS c0 FROM (VALUES ('b'), ('a')) t(v) ORDER BY 1", r#"[{"c0":"a"},{"c0":"b"}]"#),
];

/// Not constant, or not certain: never guessed.
const REFUSED: &[&str] = &[
    "SELECT route FROM volume",
    "SELECT getvariable('x') AS c0",
    "SELECT current_date AS c0",
    "SELECT 1 + 1 AS c0",
    "SELECT 'a' AS c0 WHERE 1 = 0",
    "SELECT 'a' AS c0 LIMIT 0",
    "SELECT 'a' AS c0 UNION ALL SELECT 'b'",
    "SELECT DISTINCT v AS c0 FROM (VALUES ('a'), ('a')) t(v)",
    "SELECT v AS c0 FROM (VALUES ('a')) t(v), (VALUES ('b')) u(w)",
    "SELECT v AS c0 FROM (VALUES ('a')) t(v) WHERE v = 'b'",
    // the order of equal keys, and of NULLs, is DuckDB's own
    "SELECT v AS c0 FROM (VALUES ('a', 1), ('b', 1)) t(v, o) ORDER BY o",
    "SELECT v AS c0 FROM (VALUES ('a', NULL), ('b', 1)) t(v, o) ORDER BY o",
    // "Ä" is a column, "ä" its alias's neighbour: DuckDB folds ASCII letters only
    "SELECT \"ä\" AS c0 FROM (VALUES ('a', 2), ('b', 1)) t(\"ä\", n) ORDER BY \"Ä\"",
    // mixed types: DuckDB casts to a common one
    "SELECT v AS c0 FROM (VALUES ('a'), (1)) t(v)",
    "SELECT v AS c0 FROM (VALUES (1, 2), (3)) t(v)",
    "SELECT DATE '2026-02-30' AS c0",
    "SELECT E'a\\n' AS c0",
    "SELECT '1' AS a, 2 AS A",
    "SELECT 99999999999999999999 AS c0",
    "SELECT nope AS c0 FROM (VALUES ('a')) t(v)",
    "SELECT u.v AS c0 FROM (VALUES ('a')) t(v)",
    "WITH t(v) AS (VALUES ('a')) SELECT v AS c0 FROM t",
    "SELECT CAST('x' AS DOUBLE) AS c0",
    "SELECT",
    "",
];

#[test]
fn constant_statements_have_rows() {
    for (sql, want) in ACCEPTED {
        let got = rows(sql).unwrap_or_else(|| panic!("refused: {sql}"));
        assert_eq!(
            json!(got),
            serde_json::from_str::<Json>(want).unwrap(),
            "{sql}"
        );
    }
}

#[test]
fn anything_else_is_not_constant() {
    for sql in REFUSED {
        assert!(rows(sql).is_none(), "accepted: {sql} -> {:?}", rows(sql));
    }
}

/// Every example dashboard of the repository.
fn dashboards() -> Vec<(String, String)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut out = Vec::new();
    let mut dirs = vec![
        root.join("web/examples"),
        root.join("examples"),
        root.join("tests/fixtures/flapi"),
    ];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                dirs.push(p);
            } else if p.extension().is_some_and(|x| x == "sql") {
                out.push((
                    p.display().to_string(),
                    std::fs::read_to_string(&p).unwrap(),
                ));
            }
        }
    }
    out.sort();
    out
}

/// Numbers compare by value: DuckDB prints `2.0` where the evaluator has `2`,
/// and its 2.0 CLI prints a DECIMAL as a string.
fn same(a: &Json, b: &Json) -> bool {
    match (a, b) {
        (Json::Number(x), Json::Number(y)) => x.as_f64() == y.as_f64(),
        (Json::Number(x), Json::String(y)) => x.as_f64() == y.parse().ok(),
        (Json::Array(x), Json::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same(x, y))
        }
        (Json::Object(x), Json::Object(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|((k, x), (l, y))| k == l && same(x, y))
        }
        _ => a == b,
    }
}

#[test]
fn agrees_with_duckdb_on_every_constant_statement_of_the_examples() {
    if Command::new("duckdb").arg("-version").output().is_err() {
        return common::skip_without("duckdb", "flapi_literal_1576");
    }
    let mut cases: Vec<(String, String)> = ACCEPTED
        .iter()
        .map(|(s, _)| ("ACCEPTED".into(), s.to_string()))
        .collect();
    for (file, script) in dashboards() {
        for p in anofox_visualization::sql::plan(&script) {
            if !p.setup && p.contract.is_none() && rows(&p.sql).is_some() {
                cases.push((file.clone(), p.sql));
            }
        }
    }
    assert!(
        cases.len() > 300,
        "only {} constant statements found",
        cases.len()
    );
    let mut child = Command::new("duckdb")
        .arg("-json")
        .env_remove("AI_AGENT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let input: String = cases
        .iter()
        .map(|(_, sql)| format!("{};\n.print \u{1}\n", sql.trim().trim_end_matches(';')))
        .collect();
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let answers: Vec<&str> = text.split("\u{1}\n").collect();
    assert_eq!(answers.len(), cases.len() + 1, "one answer per statement");
    for ((file, sql), answer) in cases.iter().zip(answers) {
        let want: Json =
            serde_json::from_str(answer).unwrap_or_else(|e| panic!("{file}: {sql}: {e}: {answer}"));
        let got = json!(rows(sql).unwrap());
        assert!(
            same(&got, &want),
            "{file}: {sql}\n  here   {got}\n  duckdb {want}"
        );
    }
}
