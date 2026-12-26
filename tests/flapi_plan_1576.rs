//! #1576: `anofox_plan_dashboard(script)`, the contract-v1 plan flAPI serves
//! (its `docs/spec/components/dashboards-contract.md` §3).

use anofox_visualization::flapi::{plan_dashboard, skeleton};
use anofox_visualization::host::serving::parse_dashboard_meta;
use anofox_visualization::sql;
use serde_json::Value as Json;

mod common;

const CARRIER: &str = include_str!("fixtures/flapi/carrier-decision.sql");

fn plan(script: &str) -> Json {
    serde_json::from_str(&plan_dashboard(script).unwrap_or_else(|e| panic!("{e}\n{script}")))
        .unwrap()
}

fn panels(plan: &Json) -> Vec<&Json> {
    plan["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|t| t["panels"].as_array().unwrap())
        .collect()
}

/// The page's own plan: a JSON text in the first panel's `roles`.
fn client(plan: &Json) -> Json {
    let all = panels(plan);
    let with: Vec<&&Json> = all
        .iter()
        .filter(|p| p["roles"]["__anofox"].is_string())
        .collect();
    assert_eq!(with.len(), 1, "one panel carries the page's plan");
    assert_eq!(with[0]["name"], all[0]["name"], "the first one");
    serde_json::from_str(with[0]["roles"]["__anofox"].as_str().unwrap()).unwrap()
}

fn var<'a>(plan: &'a Json, name: &str) -> &'a Json {
    let vars = plan["vars"].as_array().unwrap();
    vars.iter()
        .find(|v| v["name"] == name)
        .unwrap_or_else(|| panic!("no var {name}: {vars:?}"))
}

#[test]
fn carrier_decision_has_its_tabs_and_variables() {
    let p = plan(CARRIER);
    assert_eq!(p["version"], "1");
    let tabs: Vec<(&str, &str)> = p["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["id"].as_str().unwrap(), t["title"].as_str().unwrap()))
        .collect();
    assert_eq!(
        tabs,
        [
            ("decision", "Decision"),
            ("complaints", "Complaints"),
            ("carriers", "Carriers"),
            ("forecast", "Forecast"),
            ("next-quarter", "Next quarter"),
            ("this-week-s-truck", "This week's truck"),
        ]
    );
    let names: Vec<&str> = p["vars"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["finding", "route", "strategy"]);
    assert_eq!(
        *var(&p, "strategy"),
        serde_json::json!({"name": "strategy", "type": "string", "default": "penalties",
                           "options": ["penalties", "loyalty", "profit", "equal fill"]})
    );
    // a click variable takes any text
    assert_eq!(
        *var(&p, "finding"),
        serde_json::json!({"name": "finding", "type": "string", "default": ""})
    );
}

#[test]
fn a_panel_has_the_contracts_fields_and_the_source_column_names() {
    let p = plan(
        "CREATE TABLE t AS SELECT 'a' AS carrier, 1 AS margin;
         -- @name by_carrier
         SELECT carrier::XAXIS, margin::BARCHART, 2 * margin AS \"Twice\" ::LINECHART, margin + 1, 'Margin'::TITLE,
                'per carrier'::SUBTITLE FROM t;",
    );
    let all = panels(&p);
    assert_eq!(all.len(), 1);
    let x = all[0];
    assert_eq!(
        (&x["name"], &x["kind"]),
        (&"by_carrier".into(), &"barchart".into())
    );
    assert_eq!(
        (&x["title"], &x["subtitle"]),
        (&"Margin".into(), &"per carrier".into())
    );
    let mut roles = x["roles"].as_object().unwrap().clone();
    roles.remove("__anofox");
    assert_eq!(
        Json::Object(roles),
        serde_json::json!({"carrier": "XAXIS", "margin": "BARCHART", "Twice": "LINECHART", "c4": "TITLE", "c5": "SUBTITLE"})
    );
    // flAPI's redact-columns matches output names: they must be the author's
    assert!(
        x["sql"]
            .as_str()
            .unwrap()
            .ends_with(r#"AS t("carrier", "margin", "Twice", "c3", "c4", "c5")"#),
        "{}",
        x["sql"]
    );
    // ... and the page's own names are kept by position
    assert_eq!(
        client(&p)["cols"][1],
        serde_json::json!(["c0", "c1", "c2", "c3", "c4", "c5"])
    );
}

#[test]
fn two_columns_of_one_name_get_a_suffix() {
    let p = plan(
        "CREATE TABLE t AS SELECT 1 AS v, 2 AS c4;
                  SELECT v::XAXIS, V::SCATTER, v::RANK, c4::LABEL, 1 + v FROM t;",
    );
    let sql = panels(&p)[0]["sql"].as_str().unwrap().to_string();
    assert!(
        sql.ends_with(r#"AS t("v", "V_1", "v_2", "c4", "c4_1")"#),
        "{sql}"
    );
}

#[test]
fn a_table_keeps_its_own_columns() {
    let p = plan(
        "CREATE TABLE t AS SELECT 1 AS id, 2 AS margin;
         SELECT id AS \"No\" ::TABLE, margin AS \"Margin\" ::MONEY, 'All'::TITLE FROM t;
         SELECT * ::TABLE FROM t;
         SELECT id AS c1 ::TABLE, id + margin ::MONEY FROM t;
         SELECT * EXCLUDE margin ::TABLE, round(margin) AS margin ::MONEY FROM t;",
    );
    let all = panels(&p);
    assert_eq!(all[0]["kind"], "table");
    assert_eq!(all[0]["roles"]["Margin"], "MONEY");
    // the title has no name: DuckDB would send its SQL text as one
    assert_eq!(
        all[0]["sql"],
        "SELECT id AS \"No\", margin AS \"Margin\", 'All' AS \"c2\" FROM t"
    );
    assert_eq!(all[1]["sql"], "SELECT * FROM t");
    assert_eq!(
        all[2]["sql"],
        "SELECT id AS c1, id + margin AS \"c1_1\" FROM t"
    );
    assert_eq!(
        all[2]["roles"],
        serde_json::json!({"c1": "TABLE", "c1_1": "MONEY"})
    );
    assert_eq!(all[3]["roles"]["margin"], "MONEY");
    let cols = client(&p)["cols"].clone();
    assert_eq!(cols, serde_json::json!([null, null, null, null, null]));
}

/// flAPI's redact-columns matches a panel's column names. So a column that
/// DuckDB calls `margin` must be `margin` in the plan too, however it is written.
#[test]
fn a_column_has_the_name_duckdb_gives_it() {
    const SALES: &str = "CREATE TABLE sales(region INTEGER, cost INTEGER, margin INTEGER, \
                         st STRUCT(margin INTEGER), li STRUCT(margin INTEGER)[]);";
    const COLUMNS: &[&str] = &[
        "margin",
        "MARGIN",
        "\"margin\"",
        "s.margin",
        "s . margin",
        "(margin)",
        "((s.margin))",
        "margin /* c */",
        "st.margin",
        "s.st.margin",
        "ALL margin",
        "DISTINCT margin",
        "DISTINCT ON (region, abs(cost)) margin",
        "DISTINCT(margin)",
        "cost AS margin",
        "round(cost, 1) AS \"margin\"",
        "margin::INTEGER AS margin",
        "(cost) AS margin",
        "#2 AS margin",
    ];
    // only a table can have these: a chart's SQL is rewritten, and DuckDB refuses it
    const TABLES: &[&str] = &[
        "cost margin",
        "now()::TIME margin",
        "{'a': cost} margin",
        "round(cost) margin",
        "margin: cost",
        "\"margin\": cost",
        "cost AS 'margin'",
        "#3",
        "COLUMNS('margin')",
        "unnest(st)",
        "unnest(li, recursive := true)",
        "* EXCLUDE (region, cost, st, li)",
        "s.* EXCLUDE (region, cost, st, li)",
        "st.*",
        "(st.*)",
        "(\n\t(st.*)\n)",
    ];
    // … and these have no name of their own: DuckDB takes their text
    const EXPRESSIONS: &[&str] = &[
        "margin + 0",
        "#3 + 0",
        "-margin",
        "margin::DOUBLE",
        "max(margin)",
        "(st).margin",
        "st['margin']",
        "li[1].margin",
        "(SELECT margin FROM sales)",
        "coalesce(margin)",
        "margin IS NULL",
        "margin IS DISTINCT FROM cost",
        "1 IS NOT DISTINCT FROM margin",
        "'a' SIMILAR TO current_schema",
        "'a' GLOB current_schema",
        "margin ISNULL",
        "margin NOTNULL",
        "margin::DOUBLE PRECISION",
        "margin::VARCHAR COLLATE nocase",
        "now()::TIMESTAMP WITH TIME ZONE",
        "INTERVAL (margin) day",
        "now() - INTERVAL 2 WEEKS",
        "sum(margin) OVER win",
        "now() AT TIME ZONE current_schema",
    ];
    let mut queries = Vec::new();
    let mut ask = |sql: &str| queries.push(format!("SELECT column_name FROM (DESCRIBE {sql})"));
    let from = "FROM sales s WINDOW win AS (ORDER BY cost)";
    let both = [COLUMNS, EXPRESSIONS].concat();
    let written: Vec<(&str, &str, String)> = [COLUMNS, TABLES, EXPRESSIONS]
        .concat()
        .iter()
        .map(|c| ("table", *c, format!("SELECT {c} ::TABLE {from}")))
        .chain(both.iter().map(|c| {
            (
                "chart",
                *c,
                format!("SELECT {c} ::XAXIS, 1::BARCHART {from}"),
            )
        }))
        .chain(both.iter().map(|c| {
            (
                "no role",
                *c,
                format!("SELECT {c}, 'a'::XAXIS, 1::BARCHART {from}"),
            )
        }))
        .collect();
    for (_, column, script) in &written {
        ask(&format!("SELECT {column} {from}"));
        let p = plan(&format!("-- @name a\n{script};"));
        ask(panels(&p)[0]["sql"].as_str().unwrap());
    }
    let Some(answers) = common::duckdb_answers(SALES, &queries) else {
        return common::skip_without("duckdb", "flapi_plan_1576");
    };
    for ((place, column, script), a) in written.iter().zip(answers.chunks(2)) {
        let first = |a: &Json| a[0]["column_name"].as_str().unwrap().to_string();
        let (duckdb, planned) = (first(&a[0]), first(&a[1]));
        let want = if EXPRESSIONS.contains(column) {
            "c0"
        } else {
            "margin"
        };
        assert_eq!(planned.to_lowercase(), want, "{place}: {script}");
        assert_eq!(
            duckdb.to_lowercase() == "margin",
            want == "margin",
            "{duckdb}: {script}"
        );
    }
}

#[test]
fn a_column_beside_a_contract_plot_keeps_its_name() {
    let p = plan(
        "-- @name a
         SELECT region, anofox_plot_terms(t), 'All' AS head ::TITLE, margin
         FROM (SELECT 'EU' AS region, 1 AS margin, 'x' AS term, 1.0 AS estimate) t GROUP BY ALL;",
    );
    let sql = panels(&p)[0]["sql"].as_str().unwrap();
    assert!(
        sql.ends_with(r#"AS t("region", "c1", "c2", "head", "margin")"#),
        "{sql}"
    );
}

#[test]
fn setup_comes_as_temp_objects_after_the_input_defaults() {
    let p = plan(
        "-- @param country [DE, FR] = DE
         CREATE TABLE a AS SELECT 1 AS x;
         CREATE OR REPLACE VIEW b AS SELECT * FROM a WHERE x = getvariable('n');
         CREATE TEMPORARY MACRO twice(v) AS v * 2;
         INSERT INTO a VALUES (2);
         SET VARIABLE cut = 5;
         SELECT setseed(0.5);
         SELECT 3 AS n ::NUMBER;
         SELECT 'pick'::SELECT_AS;
         SELECT x::XAXIS, x::BARCHART FROM b WHERE getvariable('pick') = '';",
    );
    assert_eq!(
        p["setup_sql"].as_str().unwrap().lines().collect::<Vec<_>>(),
        [
            "SET VARIABLE \"country\" = 'DE';",
            "SET VARIABLE \"n\" = 3;",
            "SET VARIABLE \"pick\" = '';",
            "SET VARIABLE \"pick_from\" = NULL;",
            "SET VARIABLE \"pick_to\" = NULL;",
            "CREATE OR REPLACE TEMP TABLE a AS SELECT 1 AS x;",
            "CREATE OR REPLACE TEMP VIEW b AS SELECT * FROM a WHERE x = getvariable('n');",
            "CREATE OR REPLACE TEMP MACRO twice(v) AS v * 2;",
            "INSERT INTO a VALUES (2);",
            "SET VARIABLE cut = 5;",
            "SELECT setseed(0.5);",
        ]
    );
    assert_eq!(
        *var(&p, "country"),
        serde_json::json!({"name": "country", "type": "string", "default": "DE", "options": ["DE", "FR"]})
    );
    assert_eq!(
        *var(&p, "n"),
        serde_json::json!({"name": "n", "type": "number", "default": 3})
    );
}

#[test]
fn inputs_become_typed_variables() {
    let p = plan(
        "SELECT v AS size ::DROPDOWN, d::DEFAULT FROM (VALUES (10, false), (20, true)) t(v, d);
         SELECT true AS net ::TOGGLE;
         SELECT 2026 AS q ::TEXT;
         SELECT DATE '2026-01-31' AS day ::DATE;
         SELECT getvariable('size')::METRIC, getvariable('selected')::LABEL;",
    );
    assert_eq!(
        p["vars"],
        serde_json::json!([
            {"name": "size", "type": "integer", "default": 20, "options": [10, 20]},
            {"name": "net", "type": "boolean", "default": true},
            {"name": "q", "type": "string", "default": "2026"},
            {"name": "day", "type": "string", "default": "2026-01-31"},
            // read by a panel, set by a click on any chart
            {"name": "selected", "type": "string", "default": ""},
        ])
    );
}

/// flAPI would run the SET after the input's default.
#[test]
fn a_click_variable_may_have_any_name() {
    let p = plan(
        "SELECT 'ship_to'::SELECT_AS; SELECT 'multi_ev evidence'::SELECT_AS;
         SELECT 1::METRIC WHERE getvariable('ship_to') = '' AND getvariable('multi_ev') = '[]';",
    );
    assert_eq!(var(&p, "ship_to")["default"], "");
    assert_eq!(var(&p, "multi_ev")["default"], "[]");
}

#[test]
fn an_input_wins_over_a_set_variable_of_its_name() {
    let p = plan(
        "SET VARIABLE Region = 'US'; SELECT v AS region ::DROPDOWN FROM (VALUES ('EU'), ('US')) t(v);
         SELECT getvariable('region')::LABEL, 1::METRIC;",
    );
    assert_eq!(p["vars"].as_array().unwrap().len(), 1);
    assert_eq!(
        var(&p, "region")["options"],
        serde_json::json!(["EU", "US"])
    );
    assert_eq!(p["setup_sql"], "SET VARIABLE \"region\" = 'EU';\n");
}

/// `'auto'::MONEY_SCALE` as a statement puts its own SELECT around the table's.
#[test]
fn a_scaled_table_keeps_its_own_columns() {
    let p = plan(
        "SELECT 'auto'::MONEY_SCALE;
         -- @name a
         SELECT upper(region) ::TABLE, margin ::MONEY FROM sales;",
    );
    let panel = &panels(&p)[0];
    let sql = panel["sql"].as_str().unwrap();
    assert!(
        sql.ends_with(" AS c2 FROM (SELECT upper(region) AS \"c0\", margin FROM sales) __ms"),
        "{sql}"
    );
    for (column, role) in [("c0", "TABLE"), ("margin", "MONEY"), ("c2", "MONEY_SCALE")] {
        assert_eq!(panel["roles"][column], role);
    }
}

#[test]
fn at_vars_limits_what_a_viewer_may_set() {
    let p = plan("-- @vars a\nSELECT 'x' AS a ::TEXT; SELECT 'y' AS b ::TEXT; SELECT getvariable('b')::METRIC;");
    assert_eq!(p["vars"].as_array().unwrap().len(), 1);
    assert!(p["setup_sql"]
        .as_str()
        .unwrap()
        .contains("SET VARIABLE \"b\" = 'y'"));
}

#[test]
fn a_dashboard_without_data_has_a_settings_panel() {
    let p = plan("SELECT 'Hello'::DASHBOARD_TITLE; SELECT '# Hi'::MARKDOWN;");
    let all = panels(&p);
    assert_eq!(
        (all.len(), &all[0]["name"], &all[0]["kind"]),
        (1, &"settings".into(), &"settings".into())
    );
    assert_eq!(p["tabs"][0]["id"], "main");
    assert_eq!(client(&p)["rows"][1], serde_json::json!([{"c0": "# Hi"}]));
}

#[test]
fn names_and_tab_ids_are_unique() {
    let p = plan(
        "SELECT 'Übersicht'::TAB; SELECT 1::METRIC;
         SELECT 'A b'::TAB;
         -- @name panel_1
         SELECT 2::METRIC;
         SELECT 'a-B'::TAB; SELECT 3::METRIC; SELECT '→'::TAB; SELECT 4::METRIC;",
    );
    let ids: Vec<&str> = p["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["bersicht", "a-b", "a-b-1", "tab-4"]);
    let names: Vec<&str> = panels(&p)
        .iter()
        .map(|x| x["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["panel_1_1", "panel_1", "panel_3", "panel_4"]);
}

#[test]
fn a_statement_before_the_first_tab_is_in_that_tab() {
    let p = plan("SELECT 1::METRIC; SELECT 'One'::TAB; SELECT 2::METRIC;");
    assert_eq!(p["tabs"].as_array().unwrap().len(), 1);
    assert_eq!(panels(&p).len(), 2);
}

#[test]
fn every_statement_of_the_page_has_an_answer() {
    let p = plan(CARRIER);
    let c = client(&p);
    let own = sql::plan(CARRIER);
    let names: Vec<&str> = panels(&p)
        .iter()
        .map(|x| x["name"].as_str().unwrap())
        .collect();
    for key in ["rows", "panels", "deps", "cols"] {
        assert_eq!(c[key].as_array().unwrap().len(), own.len(), "{key}");
    }
    for (i, st) in own.iter().enumerate() {
        let (rows, panel) = (&c["rows"][i], &c["panels"][i]);
        if st.setup {
            assert!(
                rows.is_null() && panel.is_null(),
                "{i}: setup is never asked for"
            );
        } else {
            assert!(rows.is_array() != panel.is_string(), "{i}: {}", st.sql);
        }
        if let Some(n) = panel.as_str() {
            assert!(names.contains(&n), "{n}");
        }
    }
    // a computed title is a panel too: its data is asked for, not guessed
    assert!(own
        .iter()
        .enumerate()
        .any(|(i, st)| st.sql.contains("exported_at") && !st.setup && c["panels"][i].is_string()));
    // the tab's statement, title and id, for the page's view
    assert_eq!(c["tabs"][1]["id"], "complaints");
    // what a panel reads, through views and macros too
    let deps: Vec<&Json> = own
        .iter()
        .zip(c["deps"].as_array().unwrap())
        .filter(|(st, _)| !st.setup && st.sql.contains("getvariable('strategy')"))
        .map(|(_, d)| d)
        .collect();
    assert!(
        deps.len() > 5 && deps.iter().all(|d| **d == serde_json::json!(["strategy"])),
        "{deps:?}"
    );
}

#[test]
fn deps_see_through_views_and_macros() {
    let p = plan(
        "SELECT 'x' AS a ::TEXT; SELECT 'x' AS b ::TEXT;
         CREATE VIEW v AS SELECT getvariable('a') AS k; CREATE VIEW w AS SELECT * FROM v; CREATE VIEW u AS SELECT 1 AS k;
         SELECT k::XAXIS, 1::BARCHART FROM w; SELECT k::XAXIS, 1::BARCHART FROM u;",
    );
    assert_eq!(
        client(&p)["deps"],
        serde_json::json!([[], [], [], [], [], ["a"], []])
    );
}

/// What the page reads of a statement, apart from its SQL.
fn shape(p: &sql::Panel) -> String {
    let view = p
        .view
        .as_ref()
        .map(|v| (v.group, v.alt, v.marker, v.id.clone(), v.label.clone()));
    let step = p
        .step
        .as_ref()
        .map(|s| (s.group, s.index, s.marker, s.var.clone(), s.label.clone()));
    format!(
        "{} {:?} {:?} {:?} {:?} {view:?} {step:?} {:?} {:?}",
        p.setup, p.roles, p.names, p.name, p.contract, p.show_if, p.figure
    )
}

#[test]
fn the_pages_script_plans_like_the_dashboard_and_holds_no_data_sql() {
    let all = common::dashboards();
    assert!(all.len() > 40);
    std::thread::scope(|scope| {
        for part in all.chunks(all.len().div_ceil(4)) {
            scope.spawn(move || {
                part.iter()
                    .for_each(|(file, script)| same_plan_without_data_sql(file, script))
            });
        }
    });
}

fn same_plan_without_data_sql(file: &str, script: &str) {
    let a = sql::plan(script);
    let no_deps = vec![sql::deps::Deps::default(); a.len()];
    let b = sql::plan(&skeleton::script(
        script,
        &sql::source_statements(script),
        &a,
        &no_deps,
    ));
    assert_eq!(a.len(), b.len(), "{file}");
    for (i, (x, y)) in a.iter().zip(&b).enumerate() {
        assert_eq!(shape(x), shape(y), "{file} #{i}\n{}\n{}", x.sql, y.sql);
    }
    let mut seen = std::collections::HashSet::new();
    for (i, p) in b.iter().enumerate() {
        let words: Vec<String> = sql::lex::tokenize(&p.sql)
            .into_iter()
            .filter(|t| t.kind == sql::lex::TokKind::Word)
            .map(|t| t.text(&p.sql).to_lowercase())
            .collect();
        assert!(
            !words.iter().any(|w| w == "from" || w == "join"),
            "{file} #{i}: {}",
            p.sql
        );
        // the page finds a statement by its SQL (`servedIndex`)
        let constant = anofox_visualization::flapi::literal::rows(&p.sql).is_some();
        assert!(
            p.setup || constant || seen.insert(p.sql.clone()),
            "{file} #{i}: {}",
            p.sql
        );
    }
}

#[test]
fn nothing_of_the_data_sql_reaches_the_page() {
    let p = plan(
        "-- secret_comment
         CREATE TABLE secret_table AS SELECT 'a' AS k, 1 AS secret_col;
         -- secret_comment
         SELECT k::XAXIS, sum(secret_col)::BARCHART, any_value(secret_col) FROM secret_table WHERE k <> 'secret_text' GROUP BY 1;
         SELECT v::BUTTONS FROM (VALUES ('a', 'secret_note')) t(v, secret_name);
         SELECT * EXCLUDE (secret_col) ::TABLE FROM secret_table;",
    );
    let c = client(&p).to_string();
    assert!(!c.contains("secret"), "{c}");
}

#[test]
fn the_plan_runs_in_duckdb_as_flapi_runs_it() {
    let p = plan(CARRIER);
    let setup = p["setup_sql"].as_str().unwrap().to_string();
    let setup = setup + "\nSET VARIABLE \"strategy\" = 'loyalty';\n";
    let all = panels(&p);
    // flAPI's own wrapper (src/dashboard_executor.cpp)
    let wrapped = |x: &&Json| {
        let sql = x["sql"].as_str().unwrap();
        format!("SELECT * FROM (\n{sql}\n) AS _flapi_panel LIMIT 1001")
    };
    let queries: Vec<String> = all.iter().map(wrapped).collect();
    let Some(answers) = common::duckdb_answers(&setup, &queries) else {
        return common::skip_without("duckdb", "flapi_plan_1576");
    };
    for (x, a) in all.iter().zip(answers) {
        let rows = a.as_array().unwrap();
        assert!(!rows.is_empty(), "{x}");
        for col in x["roles"]
            .as_object()
            .unwrap()
            .keys()
            .filter(|k| *k != "__anofox")
        {
            assert!(rows[0].get(col).is_some(), "{col} not in {}", rows[0]);
        }
    }
}

#[test]
fn the_page_gets_the_story_header() {
    let script = "-- @title A story
-- @group Sales
-- @description What happened,
-- @description and why.
-- @author Ann
-- @author Bo
-- @date 2026-03-01
-- @abstract First paragraph.
-- @abstract
-- @abstract Second paragraph.
-- @layout story
-- @owner nobody asks the page for this
SELECT count(*)::METRIC FROM t;";
    let page = client(&plan(script))["script"]
        .as_str()
        .unwrap()
        .to_string();
    let header = |script: &str| {
        let m = parse_dashboard_meta("", script);
        let title = Some(m.title);
        [
            title,
            m.group,
            m.description,
            m.author,
            m.date,
            m.r#abstract,
            m.layout,
        ]
    };
    assert!(
        header(script).iter().all(Option::is_some),
        "{:?}",
        header(script)
    );
    assert_eq!(header(&page), header(script));
    assert!(!page.contains("nobody asks"), "{page}");
}

#[test]
fn a_header_line_inside_a_value_is_no_header() {
    for value in [
        "'x\n-- @title private_payload\n'",
        "$$x\n-- @title private_payload\n$$",
        "1 /*\n-- @title private_payload\n*/",
    ] {
        let script = format!(
            "-- @title Public\nCREATE TABLE t AS SELECT {value} AS a;\nSELECT count(*)::METRIC FROM t;"
        );
        let plan = plan_dashboard(&script).unwrap();
        let mut seen: Json = serde_json::from_str(&plan).unwrap();
        seen["setup_sql"] = Json::Null; // for flAPI only
        assert!(!seen.to_string().contains("private_payload"), "{seen}");
        assert!(seen.to_string().contains("Public"), "{seen}");
    }
}
