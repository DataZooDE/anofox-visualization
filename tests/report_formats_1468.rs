//! #1468 R8: one report, every format, through the dashboard CLI on a real
//! DuckDB — the example report (`web/examples/report-sales-review.md`) as a
//! PDF, a Word file, an HTML page and an HTML slide deck, and with a
//! parameter chosen by `-P`.
#![cfg(feature = "pdf")]
mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

fn dashboard(args: &[&Path]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_dashboard"))
        .env("DATAZOO_DISABLE_TELEMETRY", "1")
        .args(args)
        .output()
        .unwrap()
}

fn ok(out: &std::process::Output) {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("anofox-1468-r8-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn a_report_renders_to_every_format() {
    if Command::new("duckdb").arg("-version").output().is_err() {
        common::skip_without("duckdb", "a_report_renders_to_every_format");
        return;
    }
    let d = dir();
    let src = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("web/examples/report-sales-review.md"),
    )
    .unwrap();
    let md = d.join("report.md");
    std::fs::write(&md, &src).unwrap();

    // PDF: a paginated document
    let pdf = d.join("report.pdf");
    ok(&dashboard(&[&md, &pdf]));
    let b = std::fs::read(&pdf).unwrap();
    assert!(b.starts_with(b"%PDF-") && b.len() > 10_000, "{} B", b.len());

    // Word: a zip with the document and the charts as pictures
    let docx = d.join("report.docx");
    ok(&dashboard(&[&md, &docx]));
    let b = std::fs::read(&docx).unwrap();
    let has = |s: &str| b.windows(s.len()).any(|w| w == s.as_bytes());
    assert!(b.starts_with(b"PK\x03\x04"));
    assert!(has("word/document.xml") && has("word/media/fig1.png"));

    // HTML: the story's reading column with its contents list
    let html = d.join("report.html");
    ok(&dashboard(&[&md, &html]));
    let h = std::fs::read_to_string(&html).unwrap();
    assert!(h.contains("dp-story-static") && h.contains("How did the regions do this year?"));
    assert!(h.contains("class=\"dp-toc\"") && !h.contains("dp-slides-on"));

    // slides: the same report as an HTML deck
    let deck_md = d.join("deck.md");
    std::fs::write(&deck_md, src.replacen("---\n", "---\nformat: slides\n", 1)).unwrap();
    let deck = d.join("deck.html");
    ok(&dashboard(&[&deck_md, &deck]));
    let h = std::fs::read_to_string(&deck).unwrap();
    assert!(h.contains("dp-slides-on") && !h.contains("class=\"dp-toc\""));

    // a parameter: -P picks one of its values; another value is refused
    let west = d.join("west.pdf");
    ok(&dashboard(&[
        &md,
        &west,
        Path::new("-P"),
        Path::new("region=West"),
    ]));
    let bad = dashboard(&[&md, &west, Path::new("-P"), Path::new("region=East")]);
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("not one of its values"));
    let _ = std::fs::remove_dir_all(&d);
}
