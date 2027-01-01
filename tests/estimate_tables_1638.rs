//! Long estimate tables (#1638): an interval named `lo` / `hi`, one estimate
//! per point in time, numbered terms, and lines beyond the series cap.

use anofox_visualization::sql::contract_call::render_call;

fn terms(rows: &str) -> String {
    render_call("anofox_plot_terms", rows, "{}", 640, 400, "").expect("renders")
}

fn auto(rows: &str) -> String {
    render_call("anofox_plot", rows, "{}", 640, 400, "").expect("renders")
}

/// `{"term": …}` rows of two terms over `times`.
fn over_time(col: &str, times: &[&str]) -> String {
    let mut out = Vec::new();
    for (term, base) in [("dose", 0.5), ("age", -0.2)] {
        for (i, t) in times.iter().enumerate() {
            let e = base + i as f64 * 0.1;
            out.push(format!(
                r#"{{"term":"{term}","{col}":{t},"estimate":{e},"lo":{},"hi":{}}}"#,
                e - 0.3,
                e + 0.3
            ));
        }
    }
    format!("[{}]", out.join(","))
}

/// Where the texts sit in the SVG, top to bottom.
fn top_to_bottom(svg: &str, texts: &[&str]) -> Vec<String> {
    let mut at: Vec<(f64, String)> = texts
        .iter()
        .map(|t| {
            let i = svg
                .find(&format!(">{t}</text>"))
                .unwrap_or_else(|| panic!("no text {t}: {svg}"));
            let tag = &svg[svg[..i].rfind("<text").unwrap()..i];
            let k = tag.find(" y=\"").expect("y") + 4;
            let y = tag[k..k + tag[k..].find('"').unwrap()].parse().unwrap();
            (y, t.to_string())
        })
        .collect();
    at.sort_by(|a, b| a.0.total_cmp(&b.0));
    at.into_iter().map(|a| a.1).collect()
}

#[test]
fn short_interval_names_are_the_interval() {
    for (lo, hi) in [("lo", "hi"), ("low", "high"), ("lcl", "ucl")] {
        let svg = terms(&format!(
            r#"[{{"term":"x1","estimate":0.5,"{lo}":0.2,"{hi}":0.8}},
                {{"term":"x2","estimate":-0.3,"{lo}":-0.7,"{hi}":0.1}}]"#
        ));
        assert!(svg.contains("x1: 0.5 [0.2, 0.8]"), "{lo}: {svg}");
        assert!(svg.contains("estimate (CI)"), "{lo}: {svg}");
    }
    // the widest level, which names the axis
    let svg =
        terms(r#"[{"term":"x1","estimate":0.5,"lo_80":0.3,"hi_80":0.7,"lo_95":0.2,"hi_95":0.8}]"#);
    assert!(svg.contains("x1: 0.5 [0.2, 0.8]"), "{svg}");
    assert!(svg.contains("estimate (95% CI)"), "{svg}");
    // the contract's own columns win
    let svg =
        terms(r#"[{"term":"x1","estimate":0.5,"lo":0,"hi":1,"conf_low":0.2,"conf_high":0.8}]"#);
    assert!(svg.contains("x1: 0.5 [0.2, 0.8]"), "{svg}");
}

#[test]
fn estimates_over_time_are_lines_with_a_band() {
    let numbers = ["-2", "-1", "0", "1", "2"];
    let dates = ["\"2026-01-01\"", "\"2026-02-01\"", "\"2026-03-01\""];
    for (col, times) in [("t", &numbers[..]), ("time", &numbers), ("ds", &dates)] {
        let rows = over_time(col, times);
        for svg in [terms(&rows), auto(&rows)] {
            // a panel per term, its line and its band
            assert!(
                svg.contains(">dose</text>") && svg.contains(">age</text>"),
                "{svg}"
            );
            assert!(svg.contains("<polygon") || svg.contains("<path"), "{svg}");
            assert!(!svg.contains("dose: 0.5"), "{col} still a forest: {svg}");
            let x = if col == "ds" { "date" } else { col };
            assert!(svg.contains(&format!(">{x}</text>")), "{col}: {svg}");
        }
    }
}

#[test]
fn a_t_statistic_is_not_a_time() {
    // one row per term
    let svg =
        terms(r#"[{"term":"x1","estimate":0.5,"t":2.5},{"term":"x2","estimate":-0.3,"t":-1.5}]"#);
    assert!(svg.contains("x1: 0.5"), "{svg}");
    // two models in a column the contract doesn't know
    let svg = terms(
        r#"[{"term":"x1","estimate":0.5,"t":2.5,"spec":"a"},{"term":"x1","estimate":0.6,"t":2.7,"spec":"b"},
            {"term":"x2","estimate":-0.3,"t":-1.5,"spec":"a"},{"term":"x2","estimate":-0.2,"t":-1.1,"spec":"b"}]"#,
    );
    assert!(svg.contains("x1: 0.5"), "{svg}");
    let svg = terms(
        r#"[{"term":"x1","estimate":0.5,"std_error":0.2,"t":2.5},{"term":"x1","estimate":0.6,"std_error":0.2,"t":3}]"#,
    );
    assert!(svg.contains("x1: 0.5"), "{svg}");
    // a time that doesn't tell the rows apart (two regions)
    let svg = terms(
        r#"[{"term":"x1","estimate":0.5,"year":2025,"region":"n"},{"term":"x1","estimate":0.6,"year":2025,"region":"s"},
            {"term":"x1","estimate":0.7,"year":2026,"region":"n"},{"term":"x1","estimate":0.8,"year":2026,"region":"s"}]"#,
    );
    assert!(svg.contains("x1: 0.5"), "{svg}");
}

#[test]
fn numbered_terms_count_up() {
    // as `list(tbl ORDER BY tbl)` hands them over: in text order
    let row = |t: &str| format!(r#"{{"term":"{t}","estimate":0.1}}"#);
    let of = |ts: &[&str]| {
        let rows: Vec<String> = ts.iter().map(|t| row(t)).collect();
        terms(&format!("[{}]", rows.join(",")))
    };
    let svg = of(&[
        "(Intercept)",
        "week -1",
        "week -2",
        "week 0",
        "week 1",
        "week 10",
        "week 2",
    ]);
    let want = [
        "(Intercept)",
        "week -2",
        "week -1",
        "week 0",
        "week 1",
        "week 2",
        "week 10",
    ];
    assert_eq!(top_to_bottom(&svg, &want), want);
    let svg = of(&["age 10-19", "age 5-9", "sex", "x1.5", "x1.25"]);
    let want = ["age 5-9", "age 10-19", "sex", "x1.25", "x1.5"];
    assert_eq!(top_to_bottom(&svg, &want), want);
    // the producer's own order stays
    let svg = terms(
        r#"[{"term":"x1","estimate":1,"row_order":2},{"term":"x2","estimate":1,"row_order":1}]"#,
    );
    assert_eq!(top_to_bottom(&svg, &["x1", "x2"]), ["x2", "x1"]);
    // and so does the order of importance
    let svg = terms(
        r#"[{"feature":1,"importance_mean":0.1,"importance_std":0.01},
            {"feature":2,"importance_mean":0.9,"importance_std":0.1}]"#,
    );
    assert_eq!(
        top_to_bottom(&svg, &["feature 1", "feature 2"]),
        ["feature 2", "feature 1"]
    );
}

#[test]
fn lines_beyond_the_cap_are_left_out_and_counted() {
    let spec = |kind: &str, n: usize| {
        let rows: Vec<String> = (0..n)
            .flat_map(|s| {
                (0..3).map(move |x| {
                    format!(r#"{{"c0":{x},"c1":{},"c2":"s{s}"}}"#, 5.0 + s as f64 * 0.01)
                })
            })
            .collect();
        format!(
            r#"{{"rows":[{}],"roles":[[0,"XAXIS"],[1,"{kind}"],[2,"CATEGORY"]]}}"#,
            rows.join(",")
        )
    };
    let svg = anofox_visualization::render_spec(&spec("LINECHART", 40));
    assert!(!svg.contains("Other"), "{svg}");
    assert!(svg.contains("30 of 40 series drawn"), "{svg}");
    let svg = anofox_visualization::render_spec(&spec("LINECHART", 30));
    assert!(!svg.contains("series drawn"), "{svg}");
    // amounts still add up
    let svg = anofox_visualization::render_spec(&spec("BARCHART_STACKED", 40));
    assert!(
        svg.contains("Other") && !svg.contains("series drawn"),
        "{svg}"
    );
}
