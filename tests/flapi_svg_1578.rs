//! #1578: `anofox_render_dashboard_svg(script, tab, view)`, what flAPI shows
//! where the host blocks WebAssembly: one tab as a picture, with the viewer's
//! choices and without the columns flAPI redacts. The database is a mock here;
//! `test/sql/flapi_dashboard.test` runs it in DuckDB.

use anofox_visualization::flapi::{literal, svg::render_dashboard_svg};
use serde_json::json;

const SCRIPT: &str = "
CREATE TABLE sales AS SELECT 'EU' AS region, 1 AS amount, 2 AS margin;
SELECT v AS region ::DROPDOWN FROM (VALUES ('EU'), ('US')) t(v);
SELECT 'First'::TAB;
-- @name by_region
SELECT region::XAXIS, amount::BARCHART, 'Amount by region'::TITLE FROM sales WHERE region = getvariable('region');
-- @name margins
SELECT region::XAXIS, \"Margin\"::BARCHART, 'What we earn'::TITLE FROM sales;
-- @name rows
SELECT region, amount ::TABLE FROM sales;
SELECT 'Second'::TAB;
-- @name other
SELECT region::XAXIS, amount::LINECHART, 'On the other tab'::TITLE FROM sales AS other_tab;
";

const EU: &str = r#"{"tab": "first", "vars": {"region": "EU"}, "redact": []}"#;

/// Renders with a database that answers every query with two bars; returns the
/// SQL it was asked as well.
fn render_with(
    script: &str,
    tab: &str,
    view: &str,
    answer: impl Fn(&str) -> Result<String, String>,
) -> (Result<String, String>, Vec<String>) {
    let mut log = Vec::new();
    let svg = render_dashboard_svg(script, tab, view, &mut |sql| {
        log.push(sql.to_string());
        answer(sql)
    });
    (svg, log)
}

/// Two bars; a constant statement has its own rows, as in a database.
fn bars(sql: &str) -> Result<String, String> {
    let title = sql.split('\'').nth(1).unwrap_or("");
    let rows = match literal::rows(sql) {
        Some(rows) => json!(rows),
        None => json!([{"c0": "a", "c1": 1, "c2": title}, {"c0": "b", "c1": 2, "c2": title}]),
    };
    let types = json!({"c0": "VARCHAR", "c1": "BIGINT", "c2": "VARCHAR"});
    Ok(json!({"types": types, "rows": rows}).to_string())
}

fn render(tab: &str, view: &str) -> (String, Vec<String>) {
    let (svg, log) = render_with(SCRIPT, tab, view, bars);
    (svg.unwrap(), log)
}

#[test]
fn setup_runs_once_then_the_viewers_choice_then_the_panels() {
    let view = r#"{"tab": "first", "vars": {"region": "U'S"}, "selection": {}, "redact": []}"#;
    let (svg, log) = render("first", view);
    let at = |what: &str| {
        let hits: Vec<usize> = (0..log.len()).filter(|&i| log[i].contains(what)).collect();
        assert!(!hits.is_empty(), "{what}: {log:#?}");
        hits
    };
    let setup = at("TABLE sales");
    assert_eq!(setup.len(), 1, "{log:#?}");
    assert!(
        log[setup[0]].contains("CREATE OR REPLACE TEMP TABLE sales"),
        "{log:#?}"
    );
    let chosen = at("'U''S'");
    assert!(
        setup[0] <= chosen[0] && chosen[0] < at("FROM sales")[0],
        "{log:#?}"
    );
    // the input's own default must not come back after the viewer's choice
    let last = log
        .iter()
        .rposition(|s| s.contains("SET VARIABLE \"region\""))
        .unwrap();
    assert!(log[last].contains("'U''S'"), "{log:#?}");
    assert!(svg.contains("Filtered: region = U"), "{svg}");
}

#[test]
fn draws_the_charts_of_the_active_tab_only() {
    let (svg, log) = render("first", EU);
    assert!(svg.starts_with("<svg"), "{svg}");
    assert!(svg.contains("Amount by region") && svg.contains("What we earn"));
    assert!(!svg.contains("On the other tab"));
    assert!(!log.iter().any(|s| s.contains("other_tab")), "{log:#?}");
    // flAPI shows the tables itself, as HTML
    assert!(
        !log.iter().any(|s| s.contains("region, amount")),
        "{log:#?}"
    );

    let (svg, _) = render("second", r#"{"tab": "second", "vars": {}, "redact": []}"#);
    assert!(svg.contains("On the other tab") && !svg.contains("Amount by region"));
}

#[test]
fn refuses_to_draw_without_the_redaction_list() {
    for view in [
        r#"{"tab": "first", "vars": {}}"#,
        r#"{"tab": "first", "vars": {}, "redact": "margin"}"#,
        r#"{"tab": "first", "vars": {}, "redact": [1]}"#,
    ] {
        let (svg, log) = render_with(SCRIPT, "first", view, bars);
        let e = svg.unwrap_err();
        assert!(e.contains("redact") && e.contains("flAPI"), "{e}");
        assert!(log.is_empty(), "{log:#?}");
    }
}

#[test]
fn a_redacted_column_is_never_asked_for() {
    let view = r#"{"tab": "first", "vars": {}, "redact": ["margin"]}"#;
    let (svg, log) = render("first", view);
    assert!(svg.contains("Amount by region"));
    assert!(svg.contains("not shown to you"), "{svg}");
    assert!(!svg.contains("What we earn"));
    let asked = log
        .iter()
        .filter(|s| !s.contains("CREATE"))
        .any(|s| s.to_lowercase().contains("margin"));
    assert!(!asked, "{log:#?}");
}

#[test]
fn only_a_panel_gets_a_card() {
    // the setup names the column too, and so does the table that flAPI shows
    let script = SCRIPT.replace(
        "SELECT region, amount ::TABLE",
        "SELECT margin, amount ::TABLE",
    );
    let view = r#"{"tab": "first", "vars": {}, "redact": ["margin"]}"#;
    let (svg, _) = render_with(&script, "first", view, bars);
    let svg = svg.unwrap();
    assert_eq!(svg.matches("not shown to you").count(), 1, "{svg}");
}

#[test]
fn the_picture_fits_the_width_it_is_given() {
    let (svg, _) = render("first", EU);
    let root = &svg[..svg.find('>').unwrap()];
    assert!(root.contains("viewBox=\"0 0 "), "{root}");
    assert!(root.contains(" width=\"100%\""), "{root}");
    assert!(!root.contains(" height="), "{root}");
}

#[test]
fn redaction_sees_aliases_plot_arguments_and_directives() {
    let view = r#"{"tab": "main", "vars": {}, "redact": ["margin"]}"#;
    for stmt in [
        "SELECT region::XAXIS, amount AS margin ::BARCHART FROM sales;",
        "SELECT * FROM anofox_bar('sales', x := 'region', y := 'margin');",
        "SELECT 'We earn ' || margin ::MARKDOWN FROM sales;",
        "SELECT 'Margin: ' || margin ::SECTION FROM sales;",
        "SELECT max(margin)::METRIC, 'Best'::LABEL FROM sales;",
        "SELECT region::XAXIS, struct_extract(sales, 'margin')::BARCHART FROM sales;",
        "SELECT region::XAXIS, a::BARCHART, 'By position: margin'::TITLE FROM (SELECT region, #2 AS a FROM sales);",
        "SELECT region::XAXIS, struct_extract(sales, $$margin$$)::BARCHART FROM sales;",
        "SELECT region::XAXIS, struct_extract(sales, $x$margin$x$)::BARCHART FROM sales;",
        "SELECT region::XAXIS, struct_extract(sales, E'margin')::BARCHART FROM sales;",
        "SELECT region::XAXIS, struct_extract(sales, E'\\x6dargin')::BARCHART FROM sales;",
    ] {
        let script = format!("CREATE TABLE sales AS SELECT 1 AS amount;\n-- @name a\n{stmt}\n-- @name b\nSELECT amount::METRIC, 'Fine'::LABEL FROM sales;");
        let (svg, log) = render_with(&script, "main", view, bars);
        svg.unwrap_or_else(|e| panic!("{stmt}: {e}"));
        assert!(
            !log.iter().any(|s| s.contains("margin")),
            "{stmt}: {log:#?}"
        );
    }
    // a title may say the word
    let titled = "-- @name a\nSELECT region::XAXIS, amount::BARCHART, 'Margin'::TITLE FROM sales;";
    let (svg, _) = render_with(titled, "main", view, bars);
    assert!(!svg.unwrap().contains("not shown to you"));
}

#[test]
fn a_number_reads_as_the_viewer_typed_it() {
    let script = "SELECT 5 AS n ::NUMBER;\n-- @name a\nSELECT region::XAXIS, amount::BARCHART FROM sales WHERE amount > getvariable('n');";
    let view = r#"{"vars": {"n": 3}, "redact": []}"#;
    let (svg, _) = render_with(script, "main", view, bars);
    let svg = svg.unwrap();
    assert!(svg.contains("n = 3") && !svg.contains("CAST"), "{svg}");
}

#[test]
fn a_star_loses_the_redacted_columns_values() {
    let script = "-- @name a\nSELECT *, 'note {{margin}}'::MARKDOWN FROM sales;";
    let view = r#"{"tab": "main", "vars": {}, "redact": ["margin"]}"#;
    let answer = |_: &str| {
        Ok(json!({"types": {}, "rows": [
        {"Margin": "SECRET-1", "row": {"margin": "SECRET-2", "a": 1}, "c1": "note {{margin}} {{Margin}} {{row}}"}]}).to_string())
    };
    let (svg, _) = render_with(script, "main", view, answer);
    let svg = svg.unwrap();
    assert!(!svg.contains("SECRET"), "{svg}");
}

#[test]
fn a_failing_panel_is_a_card_without_the_databases_words() {
    let (svg, log) = render_with(SCRIPT, "first", EU, |sql| {
        if sql.contains("Margin") && !sql.contains("CREATE") {
            return Err("IO Error: cannot open /srv/secret/file.parquet".into());
        }
        bars(sql)
    });
    let svg = svg.unwrap();
    assert!(svg.contains("Amount by region"));
    assert!(svg.contains("could not be loaded"), "{svg}");
    assert!(!svg.contains("secret") && !svg.contains("IO Error"));
    let asked = log.iter().filter(|s| s.contains("What we earn")).count();
    assert_eq!(asked, 1, "nothing is asked twice: {log:#?}");
}

#[test]
fn a_failing_setup_is_an_error() {
    let (svg, _) = render_with(SCRIPT, "first", EU, |sql| {
        if sql.contains("CREATE") {
            return Err("Catalog Error: no such table".into());
        }
        bars(sql)
    });
    assert!(svg.unwrap_err().contains("Catalog Error"));
}

#[test]
fn a_wrong_call_runs_nothing() {
    for (script, tab, view, says) in [
        (SCRIPT, "third", EU, "third"),
        (SCRIPT, "first", "not json", "view"),
        (
            SCRIPT,
            "first",
            r#"{"vars": {"nope": 1}, "redact": []}"#,
            "nope",
        ),
        (
            SCRIPT,
            "first",
            r#"{"vars": {"region": ["EU"]}, "redact": []}"#,
            "region",
        ),
        ("SELECT region ::DROPDOWN FROM sales;", "main", EU, "region"),
    ] {
        let (svg, log) = render_with(script, tab, view, bars);
        let e = svg.unwrap_err();
        assert!(e.contains(says), "{says}: {e}");
        assert!(log.is_empty(), "{log:#?}");
    }
}

/// flAPI drops every other element (`isAllowedSvgTag` in its
/// `src/dashboard_fallback.cpp`).
#[test]
fn draws_with_the_elements_flapi_lets_through() {
    const ALLOWED: &[&str] = &[
        "svg",
        "g",
        "defs",
        "clippath",
        "mask",
        "pattern",
        "lineargradient",
        "radialgradient",
        "stop",
        "symbol",
        "marker",
        "title",
        "desc",
        "rect",
        "circle",
        "ellipse",
        "line",
        "polyline",
        "polygon",
        "path",
        "text",
        "tspan",
        "a",
        "image",
        "use",
        "style",
    ];
    let script = "
SELECT 'erpl'::BRAND;
-- @name a
SELECT region::XAXIS, amount::BARCHART, 'A'::TITLE FROM sales;
-- @name b
SELECT region::XAXIS, amount::LINECHART FROM sales;
-- @name c
SELECT amount::METRIC, 'K'::LABEL FROM sales;
-- @name d
SELECT '**bold** [link](https://example.com)'::MARKDOWN FROM sales;
";
    let (svg, _) = render_with(script, "main", r#"{"vars": {}, "redact": []}"#, bars);
    let svg = svg.unwrap();
    for part in svg.split('<').skip(1) {
        let name: String = part
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        assert!(ALLOWED.contains(&name.to_lowercase().as_str()), "<{name}>");
    }
}
