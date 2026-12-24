//! #1597: slides to PowerPoint and back — links, list levels, struck text,
//! captions and column alignment reach the .pptx, a long list goes on over
//! slides, what can't be drawn is said, and the deck's own text comes back.
#![cfg(feature = "pdf")]
mod common;

use std::path::Path;
use std::process::{Command, Output};

const DECK: &str = "---\ntitle: Probe\nsubtitle: Every feature\nformat: slides\n---\n\n\
# Text\n\nA ~~struck~~ word and a [link](https://duckdb.org/?a=1&b=2), see @tbl-rev.\n\n\
# Lists\n\n- one\n    - deeper\n        - deepest\n- two\n\n1. first\n    1. inner\n2. second\n\n\
# Table\n\n| Region | Revenue | Share |\n|:---|---:|:---:|\n| *North* | 120 | 60 % |\n\n: Revenue by region {#tbl-rev}\n\n\
# Boxes\n\n::: {#a .box}\nA\n:::\n::: {#b .box}\nB\n:::\n[]{.arrow from=a to=b}\n[]{.arrow from=a to=gone}\n\n\
::: notes\nSay this.\n:::\n\n# Long\n\n";

fn dashboard(args: &[&Path], flags: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dashboard"))
        .env("DATAZOO_DISABLE_TELEMETRY", "1")
        .args(flags)
        .args(args)
        .output()
        .unwrap()
}

fn unzip(p: &Path, part: &str) -> String {
    let o = Command::new("unzip")
        .arg("-p")
        .arg(p)
        .arg(part)
        .output()
        .unwrap();
    String::from_utf8(o.stdout).unwrap()
}

#[test]
fn slides_reach_powerpoint_and_come_back() {
    for tool in ["duckdb", "unzip"] {
        if Command::new(tool).arg("-v").output().is_err() {
            common::skip_without(tool, "slides_reach_powerpoint_and_come_back");
            return;
        }
    }
    let d = std::env::temp_dir().join(format!("anofox-1597-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let (md, pptx) = (d.join("deck.md"), d.join("deck.pptx"));
    let long: String = (1..=40).map(|k| format!("{k}. Item {k}\n")).collect();
    std::fs::write(&md, format!("{DECK}{long}")).unwrap();

    // the arrow to no box is said on export and by --check
    let o = dashboard(&[&md, &pptx], &[]);
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(o.status.success(), "{err}");
    assert!(err.contains("warning: report/arrow: no box #gone"), "{err}");
    let o = dashboard(&[&md], &["--check"]);
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(
        o.status.success() && out.contains("report/arrow") && out.contains("no box #gone"),
        "{out}"
    );

    let slide = |k: usize| unzip(&pptx, &format!("ppt/slides/slide{k}.xml"));
    // real title placeholders on named layouts, the text in the body one
    assert!(slide(1).contains("type=\"ctrTitle\"") && slide(1).contains("type=\"subTitle\""));
    let text = slide(2);
    assert!(
        text.contains("<p:ph type=\"title\"/>") && text.contains("<p:ph type=\"body\" idx=\"1\"/>")
    );
    assert!(
        text.contains("strike=\"sngStrike\"") && text.contains("<a:hlinkClick r:id=\"rIdLink1\"/>")
    );
    assert!(text.contains("Table 1") && !text.contains("~~"), "{text}");
    assert!(unzip(&pptx, "ppt/slides/_rels/slide2.xml.rels")
        .contains("Target=\"https://duckdb.org/?a=1&amp;b=2\" TargetMode=\"External\""));
    assert!(slide(3).contains(" lvl=\"1\"") && slide(3).contains(" lvl=\"2\""));
    let table = slide(4);
    assert!(
        table.contains("algn=\"ctr\"") && table.contains("algn=\"r\"") && table.contains("i=\"1\"")
    );
    assert!(
        table.contains("Revenue by region") && !table.contains("{#tbl"),
        "{table}"
    );
    // the long list goes on, and counts on
    let more = slide(7);
    assert!(
        more.contains("Long (cont.)") && more.contains("startAt="),
        "{more}"
    );

    let back = d.join("back");
    let o = dashboard(&[&pptx], &["import", "-o", back.to_str().unwrap()]);
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(
        o.status.success(),
        "{out}{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let deck = std::fs::read_to_string(back.join("deck.md")).unwrap();
    for want in [
        "title: \"Probe\"\nsubtitle: \"Every feature\"",
        "~~struck~~",
        "[link](https://duckdb.org/?a=1&b=2)",
        "- one\n    - deeper\n        - deepest\n- two",
        "1. first\n    1. inner\n2. second",
        "---:|:---:|",
        "*North*",
        "::: notes\nSay this.\n:::",
        "19. Item 19\n20. Item 20\n",
        "40. Item 40",
    ] {
        assert!(deck.contains(want), "{want:?} is not in\n{deck}");
    }
    assert!(
        out.contains("1 line or arrow") && out.contains("2 boxes"),
        "{out}"
    );
    std::fs::remove_dir_all(&d).ok();
}
