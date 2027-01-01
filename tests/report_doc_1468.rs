//! #1468 R3b: a script as a document — the one builder the CLI's `out.pdf`,
//! the server's `/api/export/<d>.pdf` and scheduled reports share.

use anofox_visualization::dashboard::{render_dashboard_doc, DashboardOptions, DataProvider};
use anofox_visualization::report_pdf::Block;
use ggplot_rs::prelude::Value;

/// Rows by what the statement asks for: a text for a one-string statement
/// (a tab, a heading, a Markdown text), else three numeric rows.
struct Rows;

impl DataProvider for Rows {
    fn execute(&mut self, _sql: &str) -> Result<(), String> {
        Ok(())
    }
    fn query(&mut self, sql: &str) -> Result<Vec<(String, Vec<Value>)>, String> {
        let text = |t: &str| Ok(vec![("c0".to_string(), vec![Value::Str(t.into())])]);
        if sql.contains("'Results'") {
            return text("Results");
        }
        if sql.contains("'Detail'") {
            return text("Detail");
        }
        if sql.contains("Revenue **grew**") {
            return text("Revenue **grew**, see [Figure 1](#fig-rev).");
        }
        if sql.contains("caption") {
            return Ok(vec![
                (
                    "c0".into(),
                    vec![Value::Str("**Figure 1.** Revenue".into())],
                ),
                ("c1".into(), vec![Value::Str("caption".into())]),
            ]);
        }
        if sql.contains("'Appendix A: Data'") {
            return text("Appendix A: Data");
        }
        if sql.contains("'Careful.'") {
            return Ok(vec![
                ("c0".into(), vec![Value::Str("Careful.".into())]),
                ("c1".into(), vec![Value::Str("warning".into())]),
                ("c2".into(), vec![Value::Str("Mind".into())]),
            ]);
        }
        if sql.contains("customers") {
            return Ok(vec![
                ("c0".into(), vec![Value::Float(6000.0)]),
                ("c1".into(), vec![Value::Str("customers".into())]),
            ]);
        }
        Ok(vec![
            (
                "region".into(),
                ["North", "South", "West"]
                    .map(|s| Value::Str(s.into()))
                    .to_vec(),
            ),
            (
                "revenue".into(),
                vec![Value::Float(1.0), Value::Float(2.0), Value::Float(3.0)],
            ),
        ])
    }
}

const SCRIPT: &str = "\
-- @title Regions
-- @author Sales
-- @abstract Short.
-- @title-notes Welcome.
SELECT 'Results'::TAB;
SELECT 'Revenue **grew**, see [Figure 1](#fig-rev).'::MARKDOWN;
-- @name fig-rev
SELECT region::XAXIS, revenue::BARCHART FROM t;
SELECT '**Figure 1.** Revenue'::MARKDOWN, 'caption'::MARKDOWN_STYLE;
SELECT 6000::METRIC, 'customers'::LABEL;
SELECT 'Detail'::SUBTAB;
-- @name tbl-n
SELECT region, revenue::MONEY, 1::TABLE FROM t;
SELECT 'Careful.'::MARKDOWN, 'warning'::CALLOUT, 'Mind'::TITLE
-- @notes Say it slowly.
;
-- @appendix
SELECT 'Appendix A: Data'::TAB;";

#[test]
fn a_script_reads_as_a_document() {
    let doc = render_dashboard_doc(SCRIPT, &mut Rows, &DashboardOptions::default()).unwrap();
    assert_eq!(doc.title, "Regions");
    assert_eq!(doc.author.as_deref(), Some("Sales"));
    assert_eq!(doc.r#abstract.as_deref(), Some("Short."));
    let kinds: Vec<&str> = doc
        .blocks
        .iter()
        .map(|b| match b {
            Block::Part(_) => "part",
            Block::Section(_) => "section",
            Block::Prose(..) => "prose",
            Block::Figure { kpi: true, .. } => "kpi",
            Block::Figure { .. } => "figure",
            Block::Table { .. } => "table",
            Block::Note(_) => "note",
            Block::Callout { .. } => "callout",
            Block::Appendix(_) => "appendix",
            Block::SpeakerNotes(_) => "notes",
            Block::Slide { .. } => "slide",
        })
        .collect();
    assert_eq!(
        kinds,
        // #1506 P3: the title slide's notes first, a statement's after it
        [
            "notes", "part", "prose", "figure", "kpi", "section", "table", "callout", "notes",
            "appendix"
        ],
        "{:#?}",
        doc.blocks
    );
    // the caption went under its chart, with its name
    let Block::Figure {
        caption, name, svg, ..
    } = &doc.blocks[3]
    else {
        panic!()
    };
    assert_eq!(name.as_deref(), Some("fig-rev"));
    assert!(svg.starts_with("<svg"));
    assert!(serde_json::to_string(caption)
        .unwrap()
        .contains("Figure 1."));
    let Block::Table { text, name } = &doc.blocks[6] else {
        panic!()
    };
    assert_eq!(name.as_deref(), Some("tbl-n"));
    assert_eq!(text.rows.len(), 3);
    assert_eq!(text.numeric.last(), Some(&true));
    // #1468 R5: a ::CALLOUT box keeps its kind and title
    let Block::Callout { kind, title, .. } = &doc.blocks[7] else {
        panic!()
    };
    assert_eq!((kind.as_str(), title.as_deref()), ("warning", Some("Mind")));
}

/// The whole path a server export takes, to the PDF bytes.
#[cfg(feature = "pdf")]
#[test]
fn a_script_typesets() {
    let doc = render_dashboard_doc(SCRIPT, &mut Rows, &DashboardOptions::default()).unwrap();
    let pdf = anofox_visualization::report_pdf::pdf(&doc).unwrap();
    assert!(pdf.starts_with(b"%PDF-"));
}

/// #1520: a caption right after a contract plot call goes under its figure,
/// which keeps the statement's `-- @name`.
#[test]
fn a_contract_plot_takes_its_caption() {
    struct Terms;
    impl DataProvider for Terms {
        fn execute(&mut self, _sql: &str) -> Result<(), String> {
            Ok(())
        }
        fn query(&mut self, sql: &str) -> Result<Vec<(String, Vec<Value>)>, String> {
            if sql.contains("caption") {
                return Ok(vec![
                    ("c0".into(), vec![Value::Str("**Figure 1.** Terms".into())]),
                    ("c1".into(), vec![Value::Str("caption".into())]),
                ]);
            }
            let rows = r#"[{"model_id":"ols","term":"price","estimate":-0.5,"conf_low":-0.7,"conf_high":-0.3},
                {"model_id":"ols","term":"promo","estimate":0.3,"conf_low":0.1,"conf_high":0.5}]"#;
            Ok(vec![
                ("c0".into(), vec![Value::Str(rows.into())]),
                ("c1".into(), vec![Value::Str("{}".into())]),
            ])
        }
    }
    let script = "-- @name fig-terms\nSELECT anofox_plot_terms(c) FROM coefs c;\n\
                  SELECT '**Figure 1.** Terms'::MARKDOWN, 'caption'::MARKDOWN_STYLE;";
    let doc = render_dashboard_doc(script, &mut Terms, &DashboardOptions::default()).unwrap();
    let [Block::Figure {
        caption, name, svg, ..
    }] = &doc.blocks[..]
    else {
        panic!("{:#?}", doc.blocks)
    };
    assert_eq!(name.as_deref(), Some("fig-terms"));
    assert!(svg.starts_with("<svg"));
    assert!(serde_json::to_string(caption)
        .unwrap()
        .contains("Figure 1."));
}

/// A contract plot call's `::TITLE` is drawn above its figure, like a
/// chart's, with the `GROUP BY` key of each plot.
#[test]
fn a_contract_plot_keeps_its_title() {
    struct Terms;
    impl DataProvider for Terms {
        fn execute(&mut self, _sql: &str) -> Result<(), String> {
            Ok(())
        }
        fn query(&mut self, _sql: &str) -> Result<Vec<(String, Vec<Value>)>, String> {
            let t = |v: &str| Value::Str(v.into());
            let rows = t(r#"[{"term":"price","estimate":-0.5,"conf_low":-0.7,"conf_high":-0.3}]"#);
            Ok(vec![
                ("c0".into(), vec![t("north"), t("south")]),
                ("c1".into(), vec![rows.clone(), rows]),
                ("c2".into(), vec![t("{}"), t("{}")]),
                ("c3".into(), vec![t("Effects"), t("Effects")]),
            ])
        }
    }
    let script = "SELECT grp, anofox_plot_terms(c), 'Effects'::TITLE FROM coefs c GROUP BY grp;";
    let doc = render_dashboard_doc(script, &mut Terms, &DashboardOptions::default()).unwrap();
    let svgs: Vec<&str> = doc
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Figure { svg, .. } => Some(svg.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(svgs.len(), 2);
    assert!(svgs[0].contains(">Effects — north</text>"), "{}", svgs[0]);
    assert!(svgs[1].contains(">Effects — south</text>"), "{}", svgs[1]);
}

/// #1516 S4: a columns block reaches the document raw (its own columns), not
/// as the static page's HTML columns (a #1564 regression stacked them).
#[test]
fn columns_reach_the_document_raw() {
    struct Md;
    impl DataProvider for Md {
        fn execute(&mut self, _sql: &str) -> Result<(), String> {
            Ok(())
        }
        fn query(&mut self, _sql: &str) -> Result<Vec<(String, Vec<Value>)>, String> {
            Ok(vec![(
                "c0".into(),
                vec![Value::Str(
                    "```{=columns}\n{\"columns\":[{\"width\":0.4,\"md\":\"Left\"},{\"width\":null,\"md\":\"Right\"}]}\n```".into(),
                )],
            )])
        }
    }
    let script = "SELECT 'Cols'::TAB;\nSELECT 'x'::MARKDOWN;";
    let doc = render_dashboard_doc(script, &mut Md, &DashboardOptions::default()).unwrap();
    let prose = format!("{:?}", doc.blocks);
    assert!(
        prose.contains("columns") && !prose.contains("dp-columns"),
        "{prose}"
    );
}
