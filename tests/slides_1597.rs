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
        deck.contains("::: {#a .box left=") && deck.contains("[]{.arrow from=a to=b}"),
        "{deck}"
    );
    std::fs::remove_dir_all(&d).ok();
}

/// Boxes, arrows and a callout to PowerPoint and back, twice: the second
/// deck says what the first one said.
#[test]
fn boxes_and_arrows_come_back() {
    if Command::new("duckdb").arg("-v").output().is_err() {
        common::skip_without("duckdb", "boxes_and_arrows_come_back");
        return;
    }
    let d = std::env::temp_dir().join(format!("anofox-1597-boxes-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let round = |md: &Path, name: &str| -> (String, String) {
        let pptx = d.join(format!("{name}.pptx"));
        let o = dashboard(&[md, &pptx], &[]);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let back = d.join(name);
        let o = dashboard(&[&pptx], &["import", "-o", back.to_str().unwrap()]);
        assert!(o.status.success());
        (
            std::fs::read_to_string(back.join("deck.md")).unwrap(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
        )
    };
    let md = d.join("deck.md");
    std::fs::write(
        &md,
        "---\ntitle: Boxes\nformat: slides\n---\n\n# Flow\n\n\
::: {#call .box .absolute left=1in top=2in width=3in height=1in fill=accent color=bg}\nCustomers **call** us\n:::\n\
::: {#fix .box .absolute left=7in top=2in width=3in height=1in shape=ellipse fill=none line=#FF0000}\nWe fix it\n:::\n\
::: {#dec .box .absolute left=4in top=4.5in width=2.5in height=1.5in shape=diamond fill=#FDE68A size=14}\nCheck?\n:::\n\
[]{.arrow from=call to=fix label=\"2 h\"}\n[]{.arrow from=fix to=dec .dashed color=#00AA00}\n\n\
# Icon\n\n::: {#ic .box icon=show_chart}\nAlpha\n:::\n::: {#pl .box}\nBeta\n:::\n[]{.arrow from=ic to=pl}\n\n\
# Told\n\n::: {.callout-warning title=\"Mind\"}\nThe gap.\n:::\n\n::: {.callout-tip}\nA hint.\n:::\n",
    )
    .unwrap();
    let (one, said) = round(&md, "one");
    for want in [
        "::: {#call .box left=1in top=2in width=3in height=1in fill=accent",
        "Customers **call** us",
        "::: {#fix .box left=7in top=2in width=3in height=1in shape=ellipse fill=none line=#FF0000",
        "::: {#dec .box left=4in top=4.5in width=2.5in height=1.5in shape=diamond fill=#FDE68A size=14}",
        "[2 h]{.arrow from=call to=fix}",
        " fill=card line=accent icon=show_chart}\nAlpha\n:::",
        "[]{.arrow from=ic to=pl}",
        "[]{.arrow from=fix to=dec .dashed color=#00AA00}",
        "::: {.callout-warning title=\"Mind\"}\nThe gap.\n:::",
        "::: {.callout-tip}\nA hint.\n:::",
    ] {
        assert!(one.contains(want), "{want:?} is not in\n{one}");
    }
    assert!(!said.contains("left out"), "{said}");
    let (two, _) = round(&d.join("one/deck.md"), "two");
    let body = |s: &str| s[s.find("# Flow").unwrap()..].to_string();
    assert_eq!(body(&one), body(&two));
    std::fs::remove_dir_all(&d).ok();
}

/// `--embed-source`: the report comes back byte for byte, only when asked
/// for, and only for a report in a PowerPoint deck.
#[test]
fn the_source_comes_back_when_stored() {
    if Command::new("duckdb").arg("-v").output().is_err() {
        common::skip_without("duckdb", "the_source_comes_back_when_stored");
        return;
    }
    let d = std::env::temp_dir().join(format!("anofox-1597-src-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let md = d.join("deck.md");
    let text = "---\ntitle: Stored\nformat: slides\n---\n\n```{sql}\n#| include: false\nCREATE TABLE t AS SELECT range AS x, range * 2 AS y FROM range(5);\n```\n\n\
# Chart\n\n```{sql}\n#| label: fig-a\n#| fig-cap: \"Growth\"\nSELECT x::XAXIS, y::LINECHART FROM t;\n```\n\n## Words\n\nSee @fig-a, and a note.[^1]\n\n[^1]: Said here.\n";
    std::fs::write(&md, text).unwrap();
    let import = |deck: &Path, to: &str| {
        let back = d.join(to);
        let o = dashboard(&[deck], &["import", "-o", back.to_str().unwrap()]);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        std::fs::read_to_string(back.join("deck.md")).unwrap()
    };
    let (plain, stored) = (d.join("plain.pptx"), d.join("stored.pptx"));
    let o = dashboard(&[&md, &plain], &[]);
    assert!(o.status.success());
    assert!(!import(&plain, "a").contains("LINECHART"));
    let o = dashboard(&[&md, &stored], &["--embed-source"]);
    let (out, err) = (
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    );
    assert!(o.status.success(), "{err}");
    assert!(out.contains("whoever has it can read them"), "{out}");
    assert!(!err.contains("could not be matched"), "{err}");
    assert_eq!(import(&stored, "b"), text);
    let o = dashboard(&[&md, &d.join("x.pdf")], &["--embed-source"]);
    assert_eq!(o.status.code(), Some(2));
    std::fs::remove_dir_all(&d).ok();
}

/// Text beside a picture is two columns again, and a picture's caption
/// comes back once.
#[test]
fn columns_and_captions_come_back() {
    if Command::new("duckdb").arg("-v").output().is_err() {
        common::skip_without("duckdb", "columns_and_captions_come_back");
        return;
    }
    let d = std::env::temp_dir().join(format!("anofox-1597-cols-{}", std::process::id()));
    std::fs::create_dir_all(d.join("assets")).unwrap();
    // a picture of 300 × 200 px
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='300' height='200'><rect width='300' height='200' fill='#2563eb'/></svg>";
    let tree = resvg::usvg::Tree::from_str(svg, &Default::default()).unwrap();
    let mut px = resvg::tiny_skia::Pixmap::new(300, 200).unwrap();
    resvg::render(&tree, Default::default(), &mut px.as_mut());
    std::fs::write(d.join("assets/p.png"), px.encode_png().unwrap()).unwrap();
    let body = "# Columns\n\n:::: {.columns}\n::: {.column width=\"40%\"}\nLeft text\n:::\n::: {.column width=\"60%\"}\n![A picture](assets/p.png)\n:::\n::::\n\n\
# Turned\n\n:::: {.columns}\n::: {.column width=\"55%\"}\n![Other](assets/p.png)\n:::\n::: {.column width=\"45%\"}\n- one\n- two\n:::\n::::\n\n\
# Alone\n\n![Said once](assets/p.png)\n";
    let md = d.join("deck.md");
    std::fs::write(&md, format!("---\ntitle: C\nformat: slides\n---\n\n{body}")).unwrap();
    let pptx = d.join("deck.pptx");
    assert!(dashboard(&[&md, &pptx], &[]).status.success());
    let back = d.join("back");
    let o = dashboard(&[&pptx], &["import", "-o", back.to_str().unwrap()]);
    assert!(o.status.success());
    let deck = std::fs::read_to_string(back.join("deck.md")).unwrap();
    for want in [
        ":::: {.columns}\n::: {.column width=\"40%\"}\nLeft text\n:::\n::: {.column width=\"60%\"}\n![A picture](assets/",
        ":::: {.columns}\n::: {.column width=\"55%\"}\n![Other](assets/",
        "::: {.column width=\"45%\"}\n- one\n- two\n:::\n::::",
    ] {
        assert!(deck.contains(want), "{want:?} is not in\n{deck}");
    }
    for once in ["A picture", "Other", "Said once"] {
        assert_eq!(deck.matches(once).count(), 1, "{once}\n{deck}");
    }
    assert!(!deck.contains("(cont.)"), "{deck}");
    std::fs::remove_dir_all(&d).ok();
}
