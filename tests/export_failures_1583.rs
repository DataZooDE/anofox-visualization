//! #1582–#1585: an export says what failed and exits non-zero, a query without
//! a `::ROLE` is reported, a mistyped role gets a suggestion, and a missing
//! file is one line instead of a panic.
mod common;

use std::path::PathBuf;
use std::process::{Command, Output};

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dir(tag: &str) -> Option<Dir> {
    if Command::new("duckdb").arg("-version").output().is_err() {
        common::skip_without("duckdb", tag);
        return None;
    }
    let d = std::env::temp_dir().join(format!("anofox-1583-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    Some(Dir(d))
}

fn dashboard(d: &Dir, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dashboard"))
        .env("DATAZOO_DISABLE_TELEMETRY", "1")
        .current_dir(&d.0)
        .args(args)
        .output()
        .unwrap()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

const BAD: &str = "CREATE TABLE sales AS SELECT 1 AS a, 'x' AS b;
SELECT b::XAXIS, a::BARCHART FROM sales;
SELECT b::XAXIS, a::BARCHRT FROM sales;
SELECT b::XAXIS, aa::BARCHART FROM sales;
SELECT b::XAXIS FROM sales;
";

#[test]
fn an_html_export_names_what_failed_and_exits_1() {
    let Some(d) = dir("html") else { return };
    std::fs::write(d.0.join("bad.sql"), BAD).unwrap();
    let o = dashboard(&d, &["bad.sql", "bad.html"]);
    let err = text(&o.stderr);
    assert_eq!(o.status.code(), Some(1), "{err}");
    for n in [3, 4, 5] {
        assert!(
            err.contains(&format!("bad.sql: statement {n}: ")),
            "{n}: {err}"
        );
    }
    assert!(!err.contains("statement 2:"), "{err}");
    assert!(err.contains("did you mean `::BARCHART`?"), "{err}");
    assert!(err.contains("3 statements failed"), "{err}");
    // the file is there, and says the same in the panel's place
    let html = std::fs::read_to_string(d.0.join("bad.html")).unwrap();
    assert!(html.contains("did you mean `::BARCHART`?"));
}

#[test]
fn every_other_format_exits_1_too() {
    let Some(d) = dir("formats") else { return };
    std::fs::write(d.0.join("bad.sql"), BAD).unwrap();
    let mut runs = vec![vec!["--svg", "bad.sql", "bad.svg"]];
    // Word and PowerPoint come with the PDF feature
    if cfg!(feature = "pdf") {
        runs.push(vec!["bad.sql", "bad.pdf"]);
        runs.push(vec!["bad.sql", "bad.docx"]);
        runs.push(vec!["bad.sql", "bad.pptx"]);
    }
    for args in runs {
        let out = args[args.len() - 1];
        let o = dashboard(&d, &args);
        let err = text(&o.stderr);
        assert_eq!(o.status.code(), Some(1), "{out}: {err}");
        assert!(err.contains("bad.sql: statement 4: "), "{out}: {err}");
        assert!(d.0.join(out).is_file(), "{out}: {err}");
    }
}

#[test]
fn failed_setup_exits_1_and_a_missing_optional_input_does_not() {
    let Some(d) = dir("setup") else { return };
    std::fs::write(
        d.0.join("setup.sql"),
        "CREATE TABLE t AS SELECT * FROM read_csv('nope.csv');",
    )
    .unwrap();
    let o = dashboard(&d, &["setup.sql", "o.html"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o.stderr).contains("setup.sql: statement 1: "));

    std::fs::write(
        d.0.join("optional.sql"),
        "SELECT 'a'::XAXIS, 1::BARCHART;
-- @requires nope.csv
SELECT a::XAXIS, b::BARCHART FROM read_csv('nope.csv');",
    )
    .unwrap();
    for args in [
        &["optional.sql", "o.html"][..],
        &["--svg", "optional.sql", "o.svg"],
    ] {
        let o = dashboard(&d, args);
        assert!(o.status.success(), "{args:?}: {}", text(&o.stderr));
    }
}

#[test]
fn a_file_that_cannot_be_read_or_written_is_one_line() {
    let Some(d) = dir("io") else { return };
    std::fs::write(d.0.join("ok.sql"), "SELECT 'a'::XAXIS, 1::BARCHART;").unwrap();
    for args in [
        &["missing.sql", "o.html"][..],
        &["--svg", "missing.sql", "o.svg"],
        &["ok.sql", "no/such/dir/o.html"],
        &["--svg", "ok.sql", "no/such/dir/o.svg"],
    ] {
        let o = dashboard(&d, args);
        // (another DuckDB major on PATH, as in CI's 2.0 job, adds a warning)
        let err: String = text(&o.stderr)
            .lines()
            .filter(|l| !l.starts_with("anofox_visualization: warning: "))
            .map(|l| format!("{l}\n"))
            .collect();
        assert_eq!(o.status.code(), Some(1), "{args:?}: {err}");
        assert!(err.starts_with("error: "), "{args:?}: {err}");
        assert_eq!(err.lines().count(), 1, "{args:?}: {err}");
    }
}

#[test]
fn check_reports_a_query_without_a_role() {
    let Some(d) = dir("check") else { return };
    std::fs::write(
        d.0.join("plain.sql"),
        "CREATE TABLE t AS SELECT 'web' AS channel, 5 AS revenue;
SELECT setseed(0.5);
SELECT channel, revenue FROM t;",
    )
    .unwrap();
    let o = dashboard(&d, &["--check", "plain.sql"]);
    let all = text(&o.stdout) + &text(&o.stderr);
    assert!(all.contains("[stmt 3] undrawn-query"), "{all}");
    assert_eq!(all.matches("undrawn-query").count(), 1, "{all}");
    assert!(!all.contains("clean — "), "{all}");
}
