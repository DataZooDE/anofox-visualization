//! `anofox_plot_terms` keeps the producer's term order (`row_order`, #445)
//! through its aggregation (`list(tbl ORDER BY tbl)`, which otherwise
//! alphabetises by `term`); on a `mediation_by` output (#409)
//! `prop_mediated` — a ratio, not an outcome-unit effect — gets its own
//! small panel.

use anofox_visualization::sql::contract_call::render_call;

/// `mediation_by`'s rows, as `anofox_plot_terms`'s own aggregation macro
/// would hand them to the renderer: alphabetised by the whole row struct
/// (`term` being the first field that varies) — `acme, ade, prop_mediated,
/// total` — with the producer's own order in `row_order`.
const MEDIATION_ROWS: &str = r#"[
    {"row_order": 1, "term": "acme", "estimate": 1.2, "conf_low": -0.4, "conf_high": 2.8, "conf_level": 0.95, "model_id": "mediation"},
    {"row_order": 2, "term": "ade", "estimate": -0.6, "conf_low": -2.6, "conf_high": 1.4, "conf_level": 0.95, "model_id": "mediation"},
    {"row_order": 4, "term": "prop_mediated", "estimate": 0.22, "conf_low": -0.05, "conf_high": 0.49, "conf_level": 0.95, "model_id": "mediation"},
    {"row_order": 3, "term": "total", "estimate": 0.6, "conf_low": -1.4, "conf_high": 2.6, "conf_level": 0.95, "model_id": "mediation"}
]"#;

fn render(rows: &str) -> String {
    render_call("anofox_plot_terms", rows, "{}", 640, 400, "").expect("renders")
}

/// Each term's y-position (SVG pixels): the `cy` of the `<circle>` right
/// before its tooltip `<title>term: …</title>`.
fn y_of(svg: &str, term: &str) -> f64 {
    let marker = format!("<title>{term}:");
    let at = svg
        .find(&marker)
        .unwrap_or_else(|| panic!("no mark for {term}: {svg}"));
    let before = &svg[..at];
    let circle_start = before.rfind("<circle ").expect("a circle before the title");
    let tag = &before[circle_start..];
    let k = tag.find(" cy=\"").expect("cy attr") + 5;
    tag[k..k + tag[k..].find('"').unwrap()]
        .parse()
        .expect("numeric cy")
}

#[test]
fn terms_keep_the_producers_order() {
    let svg = render(MEDIATION_ROWS);
    // acme above ade above total (smaller SVG y = higher on the chart) —
    // the producer's own order, not alphabetical (which would put
    // `prop_mediated` between `ade` and `total`).
    let (acme, ade, total) = (y_of(&svg, "acme"), y_of(&svg, "ade"), y_of(&svg, "total"));
    assert!(acme < ade, "acme should sit above ade: {acme} vs {ade}");
    assert!(ade < total, "ade should sit above total: {ade} vs {total}");
}

#[test]
fn mediation_prop_mediated_gets_its_own_panel() {
    let svg = render(MEDIATION_ROWS);
    // Two small panels, not one: the ratio's own axis, named for what it
    // is, and an "effect" panel for the three outcome-unit terms.
    assert!(svg.contains(">effect<"), "{svg}");
    assert!(svg.contains(">share mediated<"), "{svg}");
    assert!(
        svg.contains("proportion mediated"),
        "prop_mediated's own axis label missing: {svg}"
    );
    // The three effects keep their own CI-labelled estimate axis — the two
    // axis labels are genuinely different, not one panel's bleeding into
    // the other's.
    assert!(svg.contains("estimate (95% CI)"), "{svg}");
}

#[test]
fn non_mediation_terms_are_unaffected() {
    // A plain (non-mediation) terms table keeps today's single-panel
    // behaviour — no "effect"/"share mediated" split.
    let rows = r#"[
        {"term": "x1", "estimate": 0.5, "conf_low": 0.2, "conf_high": 0.8, "model_id": "ols"},
        {"term": "x2", "estimate": -0.3, "conf_low": -0.7, "conf_high": 0.1, "model_id": "ols"}
    ]"#;
    let svg = render(rows);
    assert!(!svg.contains(">effect<"), "{svg}");
    assert!(!svg.contains(">share mediated<"), "{svg}");
    assert!(svg.contains(">x1<") && svg.contains(">x2<"), "{svg}");
}

#[test]
fn row_order_beats_alphabetical_for_any_producer() {
    // Coefficient order, (Intercept) first, then x2 before x1 — for two
    // models, rows alphabetised by the struct (model_id first).
    let rows = r#"[
        {"model_id": "a", "row_order": 1, "term": "(Intercept)", "estimate": 1.0},
        {"model_id": "a", "row_order": 3, "term": "x1", "estimate": 2.0},
        {"model_id": "a", "row_order": 2, "term": "x2", "estimate": 3.0},
        {"model_id": "b", "row_order": 1, "term": "(Intercept)", "estimate": 1.5},
        {"model_id": "b", "row_order": 3, "term": "x1", "estimate": 2.5},
        {"model_id": "b", "row_order": 2, "term": "x2", "estimate": 3.5}
    ]"#;
    let svg = render(rows);
    let (i, x2, x1) = (
        y_of(&svg, "(Intercept) · a"),
        y_of(&svg, "x2 · a"),
        y_of(&svg, "x1 · a"),
    );
    assert!(
        i < x2 && x2 < x1,
        "(Intercept), x2, x1 top to bottom: {i} {x2} {x1}"
    );
}

/// The fill of each term's point (the `<circle>` before its tooltip).
fn fill_of(svg: &str, term: &str) -> String {
    let at = svg
        .find(&format!("<title>{term}:"))
        .unwrap_or_else(|| panic!("no mark for {term}"));
    let tag = &svg[svg[..at].rfind("<circle").expect("a point")..at];
    tag.split(" fill=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_string()
}

fn render_opts(rows: &str, opts: &str) -> String {
    render_call("anofox_plot_terms", rows, opts, 640, 400, "").expect("renders")
}

/// Coefficients at or above the no-effect value are blue, below it red; the
/// value is 0, or 1 for estimates on a ratio scale, or the user's
/// `reference :=`.
#[test]
fn the_no_effect_value_follows_the_scale_and_the_user() {
    let ratios = r#"[{"term": "a", "odds_ratio": 0.6, "conf_low": 0.4, "conf_high": 0.9},
                     {"term": "b", "odds_ratio": 1.4, "conf_low": 1.1, "conf_high": 1.8}]"#;
    let svg = render(ratios);
    assert_ne!(
        fill_of(&svg, "a"),
        fill_of(&svg, "b"),
        "an odds ratio below 1 is red, above it blue"
    );
    let logs = r#"[{"term": "a", "estimate": 0.6, "conf_low": 0.4, "conf_high": 0.9},
                   {"term": "b", "estimate": 1.4, "conf_low": 1.1, "conf_high": 1.8}]"#;
    let svg = render(logs);
    assert_eq!(
        fill_of(&svg, "a"),
        fill_of(&svg, "b"),
        "plain estimates: both ≥ 0, both blue"
    );
    // the user's value wins
    let svg = render_opts(ratios, r#"{"reference": 0}"#);
    assert_eq!(
        fill_of(&svg, "a"),
        fill_of(&svg, "b"),
        "reference := 0 on ratios: both blue"
    );
    let svg = render_opts(logs, r#"{"reference": 1}"#);
    assert_ne!(
        fill_of(&svg, "a"),
        fill_of(&svg, "b"),
        "reference := 1: 0.6 red, 1.4 blue"
    );
    // an `exponentiate` flag means ratios too
    let flagged = r#"[{"term": "a", "estimate": 0.6, "exponentiate": true},
                      {"term": "b", "estimate": 1.4, "exponentiate": true}]"#;
    let svg = render(flagged);
    assert_ne!(fill_of(&svg, "a"), fill_of(&svg, "b"));
}

/// Ratios lie on a log axis (0.5 and 2 equally far from 1), so one wide
/// interval leaves room for the others; a value ≤ 0 keeps the axis linear.
#[test]
fn ratios_are_drawn_on_a_log_axis() {
    let x = |svg: &str, term: &str| -> f64 {
        let i = svg
            .find(&format!(">{term}: "))
            .unwrap_or_else(|| panic!("no point for {term}: {svg}"));
        let tag = &svg[svg[..i].rfind("<circle").expect("a circle")..i];
        let at = tag.find("cx=\"").expect("cx") + 4;
        tag[at..].split('"').next().unwrap().parse().unwrap()
    };
    let rows = |low: &str| {
        format!(
            r#"[{{"term": "half", "odds_ratio": 0.5, "conf_low": {low}, "conf_high": 0.9}},
                {{"term": "one", "odds_ratio": 1.0, "conf_low": 0.8, "conf_high": 1.3}},
                {{"term": "two", "odds_ratio": 2.0, "conf_low": 1.1, "conf_high": 200}}]"#
        )
    };
    let svg = render(&rows("0.3"));
    let (l, r) = (
        x(&svg, "one") - x(&svg, "half"),
        x(&svg, "two") - x(&svg, "one"),
    );
    assert!((l - r).abs() < 1.0, "log: {l} vs {r}");
    assert!(l > 30.0, "room around 1: {l}");
    for tick in ["1", "10", "100"] {
        assert!(svg.contains(&format!(">{tick}<")), "tick {tick}: {svg}");
    }
    let svg = render(&rows("0"));
    let (l, r) = (
        x(&svg, "one") - x(&svg, "half"),
        x(&svg, "two") - x(&svg, "one"),
    );
    assert!((r / l - 2.0).abs() < 0.2, "linear: {l} vs {r}");
}

/// A posterior summary names its columns `mean`, `q05`, `q95`: read as the
/// estimate and its interval, with the level the names carry.
#[test]
fn a_posterior_summary_is_a_terms_table() {
    let svg = render(
        r#"[{"term":"price","mean":-0.8,"q05":-1.1,"q95":-0.5},
            {"term":"season","mean":0.4,"q05":0.1,"q95":0.7}]"#,
    );
    assert!(svg.contains("price: -0.8 [-1.1, -0.5]"), "{svg}");
    assert!(svg.contains("90% CI"), "{svg}");
    // no mean: the median; the widest pair of quantiles
    let svg = render(
        r#"[{"term":"price","q50":-0.8,"q25":-0.9,"q75":-0.7,"q05":-1.1,"q95":-0.5},
            {"term":"season","q50":0.4,"q25":0.3,"q75":0.5,"q05":0.1,"q95":0.7}]"#,
    );
    assert!(svg.contains("price: -0.8 [-1.1, -0.5]"), "{svg}");
    // a mean with a contract interval keeps that interval
    let svg = render(
        r#"[{"term":"price","mean":-0.8,"conf_low":-1.2,"conf_high":-0.4,"q05":-1.1,"q95":-0.5}]"#,
    );
    assert!(svg.contains("price: -0.8 [-1.2, -0.4]"), "{svg}");
}

/// Both namings in one table: the contract's columns win, as a set.
#[test]
fn an_estimate_wins_over_a_mean() {
    let plain = render(r#"[{"term":"price","estimate":-0.8,"conf_low":-1.1,"conf_high":-0.5}]"#);
    let both = render(
        r#"[{"term":"price","estimate":-0.8,"conf_low":-1.1,"conf_high":-0.5,"mean":9,"q05":8,"q95":10}]"#,
    );
    assert_eq!(plain, both);
    let coef = render(r#"[{"term":"price","coef":-0.8,"mean":9,"q05":8,"q95":10}]"#);
    assert!(coef.contains("price: -0.8 (no CI)"), "{coef}");
}

/// A term without an estimate (a dropped, collinear coefficient) says so.
#[test]
fn a_term_without_an_estimate_is_marked() {
    let svg = render(
        r#"[{"term":"price","estimate":-0.8,"conf_low":-1.1,"conf_high":-0.5},
            {"term":"dropped","estimate":null,"conf_low":null,"conf_high":null}]"#,
    );
    assert_eq!(svg.matches(">no estimate<").count(), 1, "{svg}");
    assert!(
        !svg.contains("no interval reported"),
        "no ring is drawn, so none is explained: {svg}"
    );
    let full = render(r#"[{"term":"price","estimate":-0.8,"conf_low":-1.1,"conf_high":-0.5}]"#);
    assert!(!full.contains("no estimate"));
    // several models: in the slot of the model that lacks it
    let svg = render(
        r#"[{"model_id":"a","term":"price","estimate":-0.8},{"model_id":"b","term":"price","estimate":null},
            {"model_id":"a","term":"age","estimate":-0.3},{"model_id":"b","term":"age","estimate":-0.2}]"#,
    );
    assert_eq!(svg.matches(">no estimate<").count(), 1, "{svg}");
}
