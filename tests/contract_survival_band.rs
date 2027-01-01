//! A survival curve's confidence band under the names producers give it; a
//! band that can't be read is named under the plot, never dropped silently.

use anofox_visualization::sql::contract_call::render_call;

fn km(lo: &str, hi: &str) -> String {
    let rows = format!(
        r#"[{{"curve_type":"km","x":1,"y":0.9,"{lo}":0.8,"{hi}":0.97}},
            {{"curve_type":"km","x":2,"y":0.7,"{lo}":0.55,"{hi}":0.84}}]"#
    );
    render_call("anofox_plot_curve", &rows, "{}", 640, 400, "").expect("renders")
}

#[test]
fn the_usual_band_names_draw_the_contracts_band() {
    let want = km("y_low", "y_high");
    for (lo, hi) in [
        ("conf_low", "conf_high"),
        ("conf.low", "conf.high"),
        ("lower", "upper"),
        ("ci_lower", "ci_upper"),
        ("lcl", "ucl"),
        ("low", "high"),
        ("lo", "hi"),
        ("lo_95", "hi_95"),
        ("q05", "q95"),
    ] {
        assert_eq!(km(lo, hi), want, "{lo} / {hi}");
    }
}

#[test]
fn a_band_that_is_not_read_is_named() {
    let svg = km("surv_lo", "surv_hi");
    assert!(
        svg.contains("band not drawn") && svg.contains("surv_lo, surv_hi"),
        "{svg}"
    );
    assert!(svg.contains("y_low and y_high"), "{svg}");
    // one side only
    let svg = km("y_low", "note");
    assert!(svg.contains("band not drawn: y_low"), "{svg}");
    // the contract's own band, and a curve without any: no note
    for svg in [km("y_low", "y_high"), km("a", "b")] {
        assert!(!svg.contains("band not drawn"), "{svg}");
    }
}

#[test]
fn the_contracts_band_wins() {
    let rows = r#"[{"curve_type":"km","x":1,"y":0.9,"y_low":0.8,"y_high":0.97,"conf_low":0.1,"conf_high":0.2},
                   {"curve_type":"km","x":2,"y":0.7,"y_low":0.55,"y_high":0.84,"conf_low":0.1,"conf_high":0.2}]"#;
    let svg = render_call("anofox_plot_curve", rows, "{}", 640, 400, "").unwrap();
    assert_eq!(svg, km("y_low", "y_high"));
}
