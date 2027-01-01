//! `SELECT anofox_plot_prediction(t) FROM forecast t` where the table has a
//! column `t`: DuckDB reads `t` as that column, so the macro gets values, not
//! rows. The error says so and how to fix it.

use anofox_visualization::{render_spec_checked, sql::contract_call::render_call};

fn check(e: &str) {
    assert!(e.contains("got the number 3"), "{e}");
    assert!(e.contains("the alias is also a column's name"), "{e}");
    // early enough for `dashboard --check`, which cuts a long message
    assert!(e.find("use another alias").is_some_and(|i| i < 110), "{e}");
}

#[test]
fn a_column_named_like_the_alias_is_explained() {
    // the dashboard's rewrite
    let e = render_call("anofox_plot_prediction", "[3, 4]", "{}", 640, 400, "").unwrap_err();
    check(&e.to_string());
    // the extension's macro
    let e = render_spec_checked(r#"{"plot":"prediction","rows":[3, 4]}"#).unwrap_err();
    check(&e.to_string());
    let e = render_call("anofox_plot_terms", r#"["a"]"#, "{}", 640, 400, "").unwrap_err();
    assert!(e.to_string().contains("got the text 'a'"), "{e}");
    let e = render_call("anofox_plot_terms", "[null]", "{}", 640, 400, "").unwrap_err();
    assert!(e.to_string().contains("got NULL"), "{e}");
}
