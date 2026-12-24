//! #1604 #1605 #1606: editable charts in PowerPoint — native charts with a
//! workbook that holds the plotted numbers and nothing else; what can't be
//! one stays a picture and is said; they come back as SQL, twice the same.
#![cfg(feature = "pdf")]
mod common;

use std::path::Path;
use std::process::{Command, Output};

const DATA: &str = "```{sql}\n#| include: false\nCREATE TABLE sales AS SELECT r AS region, DATE '2026-01-01' + to_months(i::INT) AS month, 1000 * (i + 1) + n AS revenue, 'hush' AS secret FROM range(4) t(i), (VALUES ('West', 7), ('North', 11)) v(r, n);\n```\n\n";

/// Heading, chunk body, the chart element it becomes (`""`: a picture).
const CHARTS: [(&str, &str, &str); 14] = [
    ("Bars", "SELECT region::XAXIS, sum(revenue) AS revenue ::BARCHART, '€'::YFORMAT, 'By region'::TITLE, ''::DATALABELS FROM sales GROUP BY 1 ORDER BY 2 DESC;", "barChart"),
    ("Grouped", "SELECT strftime(month, '%b') AS month ::XAXIS, revenue::BARCHART, region::CATEGORY FROM sales ORDER BY sales.month, region DESC;", "barChart"),
    ("Coloured", "SELECT strftime(month, '%b') AS month ::XAXIS, revenue::BARCHART, region::CATEGORY, 'West:#aa3377; North:#228833'::COLORS FROM sales ORDER BY sales.month, region;", "barChart"),
    ("Stacked", "SELECT strftime(month, '%b') AS month ::XAXIS, revenue::BARCHART_STACKED, region::CATEGORY FROM sales ORDER BY sales.month, region DESC;", "barChart"),
    ("Share", "SELECT strftime(month, '%b') AS month ::XAXIS, revenue::BARCHART_STACKED_PERCENT, region::CATEGORY FROM sales ORDER BY sales.month, region;", "barChart"),
    ("Across", "SELECT region::XAXIS, sum(revenue) AS revenue ::BARCHART, true::FLIP, ' kg'::YFORMAT FROM sales GROUP BY 1 ORDER BY 1;", "barChart"),
    ("Line", "SELECT month::XAXIS, revenue::LINECHART, region::CATEGORY, '$'::YFORMAT, 'K'::MONEY_SCALE FROM sales ORDER BY 1, region;", "lineChart"),
    ("Doses", "SELECT x AS dose ::XAXIS, y AS effect ::LINECHART FROM (VALUES (1, 2.5), (2, 3.5), (10, 4.25)) t(x, y);", "scatterChart"),
    ("Area", "SELECT month::XAXIS, revenue::AREACHART_STACKED, region::CATEGORY FROM sales ORDER BY 1, region;", "areaChart"),
    ("Pie", "SELECT region::CATEGORY, sum(revenue) AS revenue ::PIE FROM sales GROUP BY 1 ORDER BY 1 DESC;", "pieChart"),
    ("Donut", "SELECT region::CATEGORY, sum(revenue) AS revenue ::DONUTCHART FROM sales GROUP BY 1 ORDER BY 1;", "doughnutChart"),
    ("Points", "SELECT i AS spend ::XAXIS, i * i AS sold ::SCATTER, CASE WHEN i % 2 = 0 THEN 'even' ELSE 'odd' END::CATEGORY FROM range(9) t(i);", "scatterChart"),
    ("Goal", "SELECT region::XAXIS, sum(revenue)::BARCHART, 9000::REFLINE FROM sales GROUP BY 1 ORDER BY 1;", ""),
    ("Boxes", "SELECT region::XAXIS, revenue::BOXPLOT FROM sales;", ""),
];

fn dashboard(args: &[&Path], flags: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dashboard"))
        .env("DATAZOO_DISABLE_TELEMETRY", "1")
        .args(flags)
        .args(args)
        .output()
        .unwrap()
}

fn text(o: &[u8]) -> String {
    String::from_utf8_lossy(o).into_owned()
}

/// Every part of a zip, by name.
fn parts(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    anofox_visualization::report_pptx::unzip(bytes).unwrap()
}

fn part(p: &[(String, Vec<u8>)], name: &str) -> String {
    text(
        &p.iter()
            .find(|x| x.0 == name)
            .unwrap_or_else(|| panic!("no {name}"))
            .1,
    )
}

/// The numbers between `open` and `close`, in order.
fn numbers(xml: &str, open: &str, close: &str) -> Vec<f64> {
    xml.split(open)
        .skip(1)
        .filter_map(|s| s.split(close).next()?.parse().ok())
        .collect()
}

#[test]
fn charts_are_editable_and_come_back() {
    if Command::new("duckdb").arg("-v").output().is_err() {
        common::skip_without("duckdb", "charts_are_editable_and_come_back");
        return;
    }
    let d = std::env::temp_dir().join(format!("anofox-1604-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let mut md = format!("---\ntitle: Charts\nformat: slides\ncharts: editable\n---\n{DATA}");
    for (k, (head, sql, _)) in CHARTS.iter().enumerate() {
        let cap = if k == 0 {
            "#| label: fig-one\n#| fig-cap: Money in\n"
        } else {
            ""
        };
        md.push_str(&format!("# {head}\n```{{sql}}\n{cap}{sql}\n```\n\n"));
    }
    let (src, one) = (d.join("deck.md"), d.join("one.pptx"));
    std::fs::write(&src, &md).unwrap();
    let o = dashboard(&[&src, &one], &[]);
    let (out, err) = (text(&o.stdout), text(&o.stderr));
    assert!(o.status.success(), "{err}");
    assert!(
        out.contains("12 editable charts: whoever has the file can read"),
        "{out}"
    );
    for why in ["::REFLINE can't be shown", "::BOXPLOT has no editable form"] {
        assert!(err.contains(why), "{err}");
    }
    // --check and --layout say it too
    let o = dashboard(&[&src], &["--check"]);
    assert_eq!(
        text(&o.stdout).matches("slide/not-editable").count(),
        2,
        "{}",
        text(&o.stdout)
    );
    let o = dashboard(&[&src, &one], &["--layout"]);
    assert_eq!(
        text(&o.stdout).matches("slide/not-editable").count(),
        2,
        "{}",
        text(&o.stdout)
    );

    let bytes = std::fs::read(&one).unwrap();
    let p = parts(&bytes);
    let ct = part(&p, "[Content_Types].xml");
    let mut k = 0;
    for (i, (head, _, kind)) in CHARTS.iter().enumerate() {
        let slide = part(&p, &format!("ppt/slides/slide{}.xml", i + 2));
        assert!(slide.contains(head), "{head}: {slide}");
        assert_eq!(
            slide.contains("<p:graphicFrame>"),
            !kind.is_empty(),
            "{head}"
        );
        if kind.is_empty() {
            assert!(slide.contains("<p:pic>"), "{head}");
            continue;
        }
        k += 1;
        let chart = part(&p, &format!("ppt/charts/anofox-chart{k}.xml"));
        assert!(chart.contains(&format!("<c:{kind}>")), "{head}: {chart}");
        assert!(ct.contains(&format!("/ppt/charts/anofox-chart{k}.xml")));
        // the workbook has the chart's numbers, each where the chart looks
        let book = parts(
            &p.iter()
                .find(|x| x.0 == format!("ppt/embeddings/anofox-data{k}.xlsx"))
                .unwrap()
                .1,
        );
        let sheet = part(&book, "xl/worksheets/sheet1.xml");
        let mut shown: Vec<f64> = Vec::new();
        for r in chart.split("<c:numRef>").skip(1) {
            let r = r.split("</c:numRef>").next().unwrap();
            let v = numbers(r, "<c:v>", "</c:v>");
            let at = r.split("Data!$").nth(1).unwrap();
            let col = at.split('$').next().unwrap();
            for (j, v) in v.iter().enumerate() {
                let cell = format!("<c r=\"{col}{}\"", j + 2);
                let c = sheet
                    .split(&cell)
                    .nth(1)
                    .unwrap_or_else(|| panic!("{head}: no {cell}"));
                assert_eq!(numbers(c, "<v>", "</v>")[0], *v, "{head} {cell}");
            }
            shown.extend(v);
        }
        assert!(!shown.is_empty(), "{head}");
        let all: String = book.iter().map(|b| text(&b.1)).collect();
        assert!(
            !all.contains("hush") && !all.contains("SELECT"),
            "{head}: more than the chart"
        );
    }
    // what the query says is what the workbook holds
    let first = part(&p, "ppt/charts/anofox-chart1.xml");
    assert_eq!(numbers(&first, "<c:v>", "</c:v>"), [10_044.0, 10_028.0]);
    assert!(first.contains("&quot;€&quot;#,##0"), "{first}");
    // stacked: the first level on top, so last in PowerPoint's order
    let stacked = part(&p, "ppt/charts/anofox-chart4.xml");
    assert!(stacked.find("<c:v>North</c:v>") < stacked.find("<c:v>West</c:v>"));
    // no statement in the file
    assert!(!p.iter().any(|x| text(&x.1).contains("FROM sales")));

    // back as SQL, and out again: the same charts, nothing lost
    let back = d.join("back");
    let o = dashboard(&[&one], &["import", "-o", back.to_str().unwrap()]);
    let said = text(&o.stdout) + &text(&o.stderr);
    assert!(
        o.status.success() && !said.contains("came back without"),
        "{said}"
    );
    let deck = std::fs::read_to_string(back.join("deck.md")).unwrap();
    assert_eq!(deck.matches("#| editable: true").count(), 12, "{deck}");
    assert!(deck.contains("#| fig-cap: Figure 1. Money in\n"), "{deck}");
    assert!(deck.contains("'K'::MONEY_SCALE"), "{deck}");
    assert!(deck.contains("true::FLIP"), "{deck}");
    let two = d.join("two.pptx");
    assert!(dashboard(&[&back.join("deck.md"), &two], &[])
        .status
        .success());
    let q = parts(&std::fs::read(&two).unwrap());
    for k in 1..=12 {
        let name = format!("ppt/charts/anofox-chart{k}.xml");
        assert_eq!(part(&p, &name), part(&q, &name), "{name}\n{deck}");
    }
    // the first deck was its template: its charts went with its slides
    let count = q
        .iter()
        .filter(|x| x.0.starts_with("ppt/embeddings/"))
        .count();
    assert_eq!(count, 12);

    // numbers changed in PowerPoint win over a stored source; the rest is
    // the source as written
    let kept = d.join("kept.pptx");
    assert!(dashboard(&[&src, &kept], &["--embed-source"])
        .status
        .success());
    let mut changed = parts(&std::fs::read(&kept).unwrap());
    for (n, b) in &mut changed {
        if n == "ppt/charts/anofox-chart1.xml" {
            *b = text(b)
                .replace("<c:v>10044</c:v>", "<c:v>12345</c:v>")
                .into_bytes();
        }
    }
    std::fs::write(
        &kept,
        anofox_visualization::report_docx::zip(&changed).unwrap(),
    )
    .unwrap();
    let back = d.join("kept");
    assert!(
        dashboard(&[&kept], &["import", "-o", back.to_str().unwrap()])
            .status
            .success()
    );
    let deck = std::fs::read_to_string(back.join("deck.md")).unwrap();
    assert!(deck.contains("12345") && !deck.contains("10044"), "{deck}");
    assert!(deck.contains(CHARTS[1].1), "{deck}");
    std::fs::remove_dir_all(&d).ok();
}
