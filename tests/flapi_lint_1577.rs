//! #1577: `anofox_lint_dashboard(script)`: what flAPI logs, or refuses to load.

use anofox_visualization::flapi::{lint_dashboard, plan_dashboard};
use serde_json::Value as Json;

mod common;

const CARRIER: &str = include_str!("fixtures/flapi/carrier-decision.sql");

fn lint(script: &str) -> Vec<Json> {
    lint_dashboard(script).map_or_else(Vec::new, |j| serde_json::from_str(&j).unwrap())
}

fn errors(script: &str) -> Vec<Json> {
    lint(script)
        .into_iter()
        .filter(|f| f["severity"] == "error")
        .collect()
}

/// A script per finding: `(code, the statement or panel it is on, what the
/// message must name, script)`.
const REFUSED: &[(&str, &str, &str, &str)] = &[
    ("flapi/input-from-data", "statement 2", "region",
     "CREATE TABLE t AS SELECT 'a' AS region; SELECT DISTINCT region ::DROPDOWN FROM t;"),
    ("flapi/variable-name", "statement 1", "my region", "SELECT 'a' AS \"my region\" ::TEXT;"),
    ("flapi/one-value", "statement 1", "::MULTISELECT", "SELECT v AS k ::MULTISELECT FROM (VALUES ('a'), ('b')) t(v);"),
    ("flapi/one-value", "statement 1", "::DATERANGE", "SELECT DATE '2026-01-01' AS a ::DATERANGE, DATE '2026-02-01' AS b;"),
    ("flapi/one-value", "statement 1", "::PERIOD", "SELECT 'last_30d' AS p ::PERIOD;"),
    ("flapi/one-value", "statement 1", "multi", "SELECT 'region multi'::SELECT_AS; SELECT 'a'::XAXIS, 1::BARCHART;"),
    ("flapi/one-value", "statement 1", "::DRILL", "SELECT 'a > b'::DRILL; SELECT 'a'::XAXIS, 1::BARCHART;"),
    ("flapi/one-value", "statement 1", "::ROWSELECT", "SELECT 'multi'::ROWSELECT; SELECT 1 AS a ::TABLE;"),
    ("flapi/one-value", "panel_2", "week_from",
     "SELECT 'week'::SELECT_AS; SELECT 1::XAXIS, 1::LINECHART; SELECT 1::METRIC WHERE getvariable('week_from') IS NULL;"),
    ("flapi/server-only", "statement 1", "::FORM",
     "SELECT 'a' AS f ::FORM, 'text' AS type;"),
    ("flapi/server-only", "panel_1", "::SUBMIT", "SELECT id::SUBMIT, 'a'::SUBMIT_VARS FROM (SELECT 1 AS id);"),
    ("flapi/server-only", "statement 1", "::SAVE", "SELECT 'Save'::SAVE, 'g'::SAVE_FORM;"),
    ("flapi/server-only", "panel_1", "::PAGED", "SELECT i AS a ::PAGED FROM range(3) t(i);"),
    ("flapi/server-only", "statement 1", "::SCENARIO", "SELECT 'base' AS s ::SCENARIO;"),
    ("flapi/server-only", "statement 1", "::MAPTILES", "SELECT 'on'::MAPTILES; SELECT 'POINT(1 1)'::MAP;"),
    ("flapi/server-only", "panel_1", "viewer_state", "SELECT count(*)::METRIC FROM viewer_state;"),
    ("flapi/requires", "panel_1", "@requires", "-- @requires data/x.csv\nSELECT count(*)::METRIC FROM 'data/x.csv';"),
    ("flapi/unknown-variable", "panel_1", "anofox_data", "SELECT getvariable('anofox_data')::METRIC;"),
    ("flapi/unknown-variable", "statement 1", "anofox_data",
     "CREATE TABLE t AS SELECT * FROM read_csv(getvariable('anofox_data') || '/a.csv');"),
    ("flapi/unknown-variable", "panel_1", "__claim_user", "SELECT getvariable('__claim_user')::LABEL, 1::METRIC;"),
    ("flapi/unknown-variable", "panel_1", "regoin", "SELECT 'x' AS region ::TEXT; SELECT 1::METRIC WHERE getvariable('regoin') = 'x';"),
    ("flapi/setup-reads-viewer", "statement 3", "route",
     "SELECT 'x' AS route ::TEXT; CREATE VIEW v AS SELECT getvariable('route') AS r; CREATE TABLE t AS SELECT * FROM v; SELECT r::TABLE FROM t;"),
    // it makes something of the viewer's value, which isn't there yet
    ("flapi/setup-reads-viewer", "statement 2", "region",
     "SELECT '' AS region ::TEXT; SET VARIABLE region = coalesce(nullif(getvariable('region'), ''), 'US'); SELECT 1::METRIC;"),
    ("flapi/setup", "statement 1", "init", "LOAD spatial;"),
    ("flapi/setup", "statement 1", "init", "ATTACH 'x.db' AS x;"),
    ("flapi/setup", "statement 1", "shared", "INSERT INTO other VALUES (1);"),
    ("flapi/setup", "statement 1", "shared", "WITH w AS (SELECT 1) INSERT INTO other SELECT * FROM w;"),
    ("flapi/setup", "statement 1", "shared", "WITH w AS (SELECT 1 AS a) DELETE FROM other USING w WHERE other.a = w.a;"),
    ("flapi/setup", "statement 1", "shared", "CREATE TABLE t AS WITH w AS (INSERT INTO other VALUES (1) RETURNING a) SELECT * FROM w;"),
    ("flapi/setup", "panel_1", "shared", "WITH w AS (DELETE FROM other RETURNING a) SELECT a::METRIC FROM w;"),
    ("flapi/setup", "statement 1", "shared", "CREATE TABLE t AS WITH w AS (TRUNCATE other) SELECT 1 AS a;"),
    ("flapi/setup", "statement 1", "shared", "CREATE TABLE t AS WITH w AS (COPY other TO 'x.csv') SELECT 1 AS a;"),
    ("flapi/setup", "statement 1", "shared",
     "CREATE TABLE t AS WITH w AS (WITH v AS (SELECT 1) DELETE FROM other RETURNING *) SELECT * FROM w;"),
    // DuckDB would name the columns after it by the wrong items: a redacted one could go out as `region`
    ("flapi/many-columns", "panel_1", "unnest(s)", "SELECT unnest(s), region::LABEL, 1::METRIC FROM sales;"),
    ("flapi/many-columns", "panel_1", "UNLIST", "SELECT \"UNLIST\"(s), region::XAXIS, 1::BARCHART FROM sales;"),
    ("flapi/many-columns", "panel_1", "coalesce(COLUMNS", "SELECT coalesce(COLUMNS('m.*'), 0), region::XAXIS, 1::BARCHART FROM sales;"),
    ("flapi/many-columns", "panel_1", "(s.*)", "SELECT (s.*), region::XAXIS, 1::BARCHART FROM sales;"),
    // ... and one with a role beside a `*` would go out as `c1`
    ("flapi/many-columns", "panel_1", "margin", "SELECT *, margin::BARCHART, 'a'::XAXIS FROM sales;"),
    ("flapi/many-columns", "panel_1", "margin", "SELECT margin::METRIC, * EXCLUDE (margin) FROM sales;"),
    ("flapi/many-columns", "panel_1", "COLUMNS", "SELECT COLUMNS('mar.*')::METRIC FROM sales;"),
    ("flapi/many-columns", "panel_1", "margin", "SELECT s.*, margin + 0 AS margin, 'a'::XAXIS, 1::BARCHART FROM sales s;"),
    ("flapi/many-columns", "panel_1", "margin", "SELECT *, margin, '{{region}}'::MARKDOWN FROM sales;"),
    ("flapi/many-columns", "panel_1", "#2", "SELECT region::XAXIS, #2::BARCHART FROM sales;"),
    // the plan's names go by position
    ("flapi/many-columns", "panel_1", "BY NAME",
     "SELECT region::XAXIS, margin::BARCHART FROM a UNION ALL BY NAME SELECT margin, region FROM b;"),
    ("flapi/many-columns", "panel_1", "BY NAME",
     "SELECT region ::TABLE, margin FROM a UNION BY NAME SELECT margin, region FROM b;"),
    ("flapi/null-option", "statement 1", "region",
     "SELECT v AS region ::DROPDOWN, l::LABEL FROM (VALUES (NULL, 'All'), ('EU', 'EU')) t(v, l);"),
    // a table of the connection by that name would be hidden by the script's
    ("flapi/setup", "statement 1", "IF NOT EXISTS", "CREATE TABLE IF NOT EXISTS t AS SELECT 1 AS a;"),
    ("flapi/setup", "statement 1", "schema", "CREATE TABLE main.t AS SELECT 1 AS a;"),
    ("flapi/setup", "statement 1", "CREATE SEQUENCE", "CREATE SEQUENCE s;"),
    ("flapi/setup", "statement 1", "COPY", "COPY (SELECT 1) TO 'x.csv';"),
    ("flapi/load", "dashboard", "init", "-- @load spatial\nSELECT 1::METRIC;"),
    ("flapi/tab", "statement 1", "::TAB", "SELECT 'Week ' || extract(week FROM current_date)::TAB; SELECT 1::METRIC;"),
    ("flapi/tab", "statement 1", "::TAB", "SELECT 'Week'::TAB FROM range(1); SELECT 1::METRIC;"),
    // the page knows a tab by its title
    ("flapi/tab", "statement 3", "`Week`", "SELECT 'Week'::TAB; SELECT 1::METRIC; SELECT 'Week'::TAB; SELECT 2::METRIC;"),
    // an error of `dashboard --check` stays one
    ("silent-setup", "statement 1", "::ROLE", "SELECT a FROM (SELECT 1::METRIC AS a);"),
];

#[test]
fn each_construct_flapi_cannot_serve_is_an_error() {
    for (code, at, names, script) in REFUSED {
        let all = errors(script);
        let hit = all
            .iter()
            .find(|f| f["code"] == *code)
            .unwrap_or_else(|| panic!("no {code} for {script}: {all:?}"));
        assert_eq!(hit["panel"], *at, "{script}: {hit}");
        assert!(
            hit["message"].as_str().unwrap().contains(names),
            "{script}: {hit}"
        );
    }
}

#[test]
fn views_macros_and_table_reads_of_plain_setup_variables_are_fine() {
    for script in [
        "SELECT 'x' AS route ::TEXT; CREATE VIEW v AS SELECT getvariable('route') AS r; CREATE TABLE t AS SELECT 1 AS a;
         -- @name a
         SELECT r::TABLE FROM v;",
        "SET VARIABLE cut = 3; CREATE TABLE t AS SELECT getvariable('cut') AS a;
         -- @name a
         SELECT a::METRIC, getvariable('cut')::LABEL FROM t;",
        "CREATE TABLE t(a INTEGER); INSERT INTO t VALUES (1); DELETE FROM t WHERE a = 2;
         -- @name a
         SELECT a::METRIC FROM t;",
        "-- @name a
         SELECT update AS u ::TABLE, count(*) AS n FROM (SELECT 1 AS update) GROUP BY (update);",
        "-- @name a
         SELECT count(t.*)::METRIC FROM (SELECT 1) t;",
        "-- @name a
         SELECT count(update IS NULL)::METRIC FROM (SELECT 1 AS update);",
        "CREATE TABLE t(a INTEGER); WITH w AS (SELECT 1 AS a) INSERT INTO t SELECT a FROM w;
         -- @name a
         SELECT a::METRIC FROM t;",
        // a subquery is one column, whatever it reads
        "-- @name a
         SELECT 'x'::XAXIS, (SELECT max(b) FROM unnest([1, 2]) u(b))::BARCHART, (SELECT count(t.*) FROM (SELECT 1) t)::RANK;",
        // a template beside a `*` is no data
        "-- @name a
         SELECT *, '{{n}}'::MARKDOWN FROM (SELECT 1 AS n);",
        "SELECT ('Q' || '1')::TAB;
         -- @name a
         SELECT 1::METRIC;",
        "SELECT 'auto'::MONEY_SCALE;
         -- @name a
         SELECT 1::MONEY;",
        // … which is for charts, not for a tab or an input
        "SELECT 'auto'::MONEY_SCALE; SELECT 'One'::TAB; SELECT 'auto'::MONEY_SCALE; SELECT 'x' AS region ::TEXT;
         -- @name a
         SELECT 1::MONEY, getvariable('region')::LABEL;",
        "CREATE TABLE t(a INTEGER PRIMARY KEY); INSERT OR REPLACE INTO t VALUES (1); INSERT OR IGNORE INTO t VALUES (1);
         -- @name a
         SELECT a::METRIC FROM t;",
        "-- @name a
         SELECT region::XAXIS, n::BARCHART FROM (SELECT 1 AS n, 'a' AS region UNION ALL BY NAME SELECT 'b' AS region, 2 AS n);",
        "-- @name a
         WITH w AS ((FROM (SELECT 1 AS n, 'a' AS region)) UNION ALL BY NAME (SELECT 'b' AS region, 2 AS n))
         SELECT region::XAXIS, n::BARCHART FROM w;",
        // columns with the names of statements
        "-- @name a
         SELECT count(*)::METRIC FROM (SELECT 'x' AS copy, 1 AS truncate) WHERE (copy SIMILAR TO 'a.*') AND (truncate IS NULL);",
        "-- @name a
         SELECT name::XAXIS, count(*)::BARCHART FROM (SELECT 'a' AS name) GROUP BY name UNION ALL SELECT 'b', 2 ORDER BY ALL;",
        // the page names it after the first column
        "SELECT 'single'::ROWSELECT;
         -- @name a
         SELECT t.region ::TABLE, n FROM (SELECT 'a' AS region, 1 AS n) t;
         -- @name b
         SELECT 1::METRIC WHERE getvariable('region') = 'a';",
        // a click variable without a ::SELECT_AS
        "-- @name a
         SELECT 1::METRIC WHERE getvariable('selected') = '';",
    ] {
        assert_eq!(lint(script), Vec::<Json>::new(), "{script}");
    }
}

#[test]
fn clean_is_null_not_an_empty_list() {
    assert_eq!(
        lint_dashboard("-- @name a\nSELECT 1::METRIC, 'One'::LABEL;"),
        None
    );
}

#[test]
fn carrier_decision_has_only_the_expected_warnings() {
    let all = lint(CARRIER);
    assert!(!all.is_empty());
    for f in &all {
        assert_eq!(f["severity"], "warning", "{f}");
        assert!(
            matches!(
                f["code"].as_str(),
                Some("flapi/unnamed-panel" | "flapi/duplicate-column")
            ),
            "{f}"
        );
    }
    // saving_eur_quarter is the y and the rank of one scatter plot
    assert!(all.iter().any(|f| f["code"] == "flapi/duplicate-column"
        && f["message"]
            .as_str()
            .unwrap()
            .contains("saving_eur_quarter")));
}

#[test]
fn a_copy_with_a_data_driven_dropdown_has_one_error_naming_it() {
    let script = CARRIER.replace(
        "SELECT route AS route ::BUTTONS, 'Route'::LABEL FROM (VALUES ('EU0002'), ('DE0001'), ('EU0003')) t(route);",
        "SELECT DISTINCT route AS route ::DROPDOWN, 'Route'::LABEL FROM volume;",
    );
    assert_ne!(script, CARRIER);
    let all = errors(&script);
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(all[0]["message"].as_str().unwrap().contains("route"));
}

#[test]
fn a_star_may_bring_a_second_column_of_a_name() {
    for (list, warns) in [
        ("*, margin ::TABLE FROM sales", true),
        ("s.*, s.margin ::TABLE FROM sales s", true),
        ("*, round(margin, 1) AS margin ::TABLE FROM sales", true),
        ("* EXCLUDE (region), margin ::TABLE FROM sales", true),
        ("DISTINCT *, margin ::TABLE FROM sales", true),
        ("* ::TABLE FROM sales JOIN costs USING (region)", true),
        (
            "* ::TABLE FROM sales, costs WHERE sales.id = costs.id",
            true,
        ),
        ("* ::TABLE FROM (sales JOIN costs USING (region))", true),
        ("margin ::TABLE, (sales.*) FROM sales", true),
        ("margin ::TABLE, unnest(s) FROM sales", true),
        ("*, unnest(s) ::TABLE FROM sales", true),
        ("margin ::TABLE, #2 FROM sales", true),
        ("margin ::TABLE, #2 AS q FROM sales", false),
        ("COLUMNS('m.*|r.*') AS q ::TABLE FROM sales", true),
        (
            "* ::TABLE FROM (SELECT a.x, b.y FROM a JOIN b USING (x))",
            false,
        ),
        ("unnest(s) ::TABLE FROM sales", false),
        (
            "*, '{{margin}}'::MARKDOWN FROM sales JOIN costs USING (region)",
            true,
        ),
        (
            "* ::TABLE FROM sales WHERE region IN ('a', 'b') ORDER BY region, margin",
            false,
        ),
        ("* ::TABLE FROM read_csv('a.csv', header = true)", false),
        (
            "* REPLACE (round(margin, 1) AS margin) ::TABLE FROM sales",
            false,
        ),
        (
            "*, 'All sales'::TITLE, '{{margin}}'::MARKDOWN FROM sales",
            false,
        ),
    ] {
        let all = lint(&format!("-- @name a\nSELECT {list};"));
        assert_eq!(all.len(), usize::from(warns), "{list}: {all:?}");
        if warns {
            assert_eq!(all[0]["code"], "flapi/duplicate-column", "{list}");
            assert_eq!(all[0]["severity"], "warning", "{list}");
        }
    }
}

/// flAPI would always show the default, and nobody would know why.
#[test]
fn setup_that_may_read_an_input_is_named() {
    let all = lint(
        "SELECT 'EU' AS region ::TEXT;
         CREATE TABLE t AS SELECT getvariable('reg' || 'ion') AS r;
         -- @name a
         SELECT count(*)::METRIC FROM t;",
    );
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0]["code"], "flapi/setup-reads-viewer");
    assert_eq!(all[0]["severity"], "warning");
}

/// It would take flAPI down with it.
#[test]
fn deep_nesting_is_no_crash() {
    for (open, close) in [("(", ")"), ("CAST(", " AS DOUBLE)")] {
        let (open, close) = (open.repeat(5_000), close.repeat(5_000));
        let script = format!("-- @name a\nSELECT {open}1{close}::METRIC;");
        assert_eq!(errors(&script), Vec::<Json>::new());
        assert!(plan_dashboard(&script).is_ok());
    }
}

#[test]
fn redaction_does_not_reach_into_a_contract_plot() {
    let all = lint(
        "-- @name a\nSELECT anofox_plot_terms(t) FROM (SELECT 'x' AS term, 1.0 AS estimate) t;",
    );
    assert!(
        all.iter()
            .any(|f| f["code"] == "flapi/packed-rows" && f["severity"] == "warning"),
        "{all:?}"
    );
}

/// On all example dashboards: the same rules decide lint and plan (what lints
/// without an error plans, and what doesn't is not planned), and nothing is
/// invented: `dashboard --check` keeps the examples clean, so what only a
/// query can tell must not show up without a database.
#[test]
fn the_examples_plan_exactly_when_they_lint_without_errors() {
    let all = common::dashboards();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let planned = std::sync::atomic::AtomicUsize::new(0);
    let count = std::sync::atomic::Ordering::Relaxed;
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some((file, script)) = all.get(next.fetch_add(1, count)) {
                    let found = lint(script);
                    let clean = !found.iter().any(|f| f["severity"] == "error");
                    let plan = plan_dashboard(script);
                    assert_eq!(clean, plan.is_ok(), "{file}: {found:?} / {:?}", plan.err());
                    planned.fetch_add(usize::from(clean), count);
                    // (load-test's dashboards aren't kept clean)
                    for f in found.iter().filter(|_| !file.contains("load-test")) {
                        let code = f["code"].as_str().unwrap();
                        // the default build has no modules; what reads the
                        // served examples' inputs is outside the script
                        let known = matches!(code, "module/missing" | "input/unused");
                        assert!(code.starts_with("flapi/") || known, "{file}: {f}");
                    }
                }
            });
        }
    });
    let planned = planned.into_inner();
    assert!(planned >= 3, "{planned} of the examples can be served");
}
