//! `'…'::TITLE` on a contract plot call reaches the static HTML page, as the
//! browser draws it (the typeset document: `report_doc_1468.rs`). Needs the `duckdb` CLI (skips without it locally).
mod common;

use std::process::Command;

const ROWS: &str = "(VALUES ('north','price',-0.8,-1.1,-0.5),('south','price',0.4,0.1,0.7)) \
                    c(grp,term,estimate,conf_low,conf_high)";

fn page(tag: &str, script: &str) -> Option<String> {
    if Command::new("duckdb").arg("-version").output().is_err() {
        common::skip_without("duckdb", tag);
        return None;
    }
    let d = std::env::temp_dir().join(format!("anofox_ctitle_{tag}_{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let (sql, html) = (d.join("a.sql"), d.join("a.html"));
    std::fs::write(&sql, script).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_dashboard"))
        .args([&sql, &html])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let page = std::fs::read_to_string(&html).unwrap();
    let _ = std::fs::remove_dir_all(&d);
    Some(page)
}

/// Desktop and phone drawings of one panel.
const DRAWN: usize = 2;

#[test]
fn a_page_titles_a_contract_plot() {
    let script = format!("SELECT anofox_plot_terms(c), 'Effects & more'::TITLE FROM {ROWS};");
    let Some(html) = page("one", &script) else {
        return;
    };
    assert_eq!(
        html.matches(">Effects &amp; more</text>").count(),
        DRAWN,
        "{html}"
    );
}

#[test]
fn a_grouped_plot_names_its_group() {
    let script = format!(
        "SELECT grp, anofox_plot_terms(c), 'Effects'::TITLE FROM {ROWS} GROUP BY grp ORDER BY grp;"
    );
    let Some(html) = page("group", &script) else {
        return;
    };
    for t in [">Effects — north</text>", ">Effects — south</text>"] {
        assert_eq!(html.matches(t).count(), DRAWN, "{t}");
    }
}

/// `title :=` already titles the plot: no second title on the page.
#[test]
fn the_macros_own_title_stays_the_only_one() {
    let script = format!("SELECT anofox_plot_terms(c, title := 'Own'), 'Role'::TITLE FROM {ROWS};");
    let Some(html) = page("own", &script) else {
        return;
    };
    assert!(html.contains(">Own<") && !html.contains(">Role<"), "{html}");
}
