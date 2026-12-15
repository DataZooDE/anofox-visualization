//! #1516: an HTML slide deck (`dashboard deck.md deck.html`, `format:
//! slides`) draws a report's boxes and arrows; the same report as a page
//! keeps them hidden, as the PDF document does.
mod common;

use std::process::Command;

const REPORT: &str = "---\ntitle: Flow\n---\n\n# How a ticket moves\n\n\
::: {#call .box .absolute left=1in top=2in width=3in height=1in fill=accent}\n\
Customers **call**\n:::\n\n\
::: {#fix .box .absolute left=8in top=2in width=3in height=1in shape=round}\n\
We fix it\n:::\n\n\
[]{.arrow from=call to=fix label=\"2 h\" .dashed}\n\n\
::: {.card number=1}\n### Faster\nHalf the time.\n:::\n";

fn render(md: &str, name: &str) -> String {
    let d = std::env::temp_dir().join(format!("anofox-1516-deck-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let (src, out) = (d.join(format!("{name}.md")), d.join(format!("{name}.html")));
    std::fs::write(&src, md).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_dashboard"))
        .env("DATAZOO_DISABLE_TELEMETRY", "1")
        .args([&src, &out])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    std::fs::read_to_string(&out).unwrap()
}

#[test]
fn a_deck_draws_its_boxes_and_arrows() {
    if Command::new("duckdb").arg("-version").output().is_err() {
        common::skip_without("duckdb", "a_deck_draws_its_boxes_and_arrows");
        return;
    }
    let deck = render(
        &REPORT.replacen("---\n", "---\nformat: slides\n", 1),
        "deck",
    );
    assert!(deck.contains("dp-slides-on"));
    assert!(
        !deck.contains("data-raw=\"shapes\""),
        "the raw block is drawn"
    );
    assert!(
        deck.contains("class=\"dp-shape dp-shape-rect dp-shape-at\" data-id=\"call\"")
            && deck.contains("Customers <strong>call</strong>")
            && deck.contains("class=\"dp-shape dp-shape-round dp-shape-at\" data-id=\"fix\""),
        "{deck}"
    );
    assert!(
        deck.contains("<b class=\"dp-shape-t\">Faster</b>"),
        "{deck}"
    );
    assert!(
        deck.contains("data-from=\"call\" data-to=\"fix\" data-label=\"2 h\"")
            && deck.contains("data-dashed"),
        "{deck}"
    );
    // a page (no slides): hidden, as before
    let page = render(REPORT, "page");
    assert!(page.contains("data-raw=\"shapes\" hidden") && !page.contains("dp-shape-at"));
}

/// #1516 S4: `.columns` side by side in the HTML pages and decks, each at
/// its width, a picture inlined from the report's `assets/`.
#[test]
fn columns_show_side_by_side() {
    if Command::new("duckdb").arg("-version").output().is_err() {
        common::skip_without("duckdb", "columns_show_side_by_side");
        return;
    }
    let d = std::env::temp_dir().join(format!("anofox-1516-cols-{}", std::process::id()));
    std::fs::create_dir_all(d.join("assets")).unwrap();
    // a 1 × 1 PNG
    let png: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0x0D, 0x49, 0x48, 0x44, 0x52, 0,
        0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1F, 0x15, 0xC4, 0x89, 0, 0, 0, 0x0D, 0x49, 0x44,
        0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0x0F, 0, 0, 0x01, 0x01, 0x01, 0, 0x1B, 0xB6, 0xEE,
        0x56, 0, 0, 0, 0, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    std::fs::write(d.join("assets/x.png"), png).unwrap();
    let md = "---\ntitle: Cols\n---\n\n# Side by side\n\n:::: {.columns}\n\
::: {.column width=\"40%\"}\nLeft **text**\n:::\n::: {.column}\n![a picture](assets/x.png)\n:::\n::::\n\nAfter.\n";
    for slides in [false, true] {
        let src = if slides {
            md.replacen("---\n", "---\nformat: slides\n", 1)
        } else {
            md.to_string()
        };
        let (f, out) = (d.join("r.md"), d.join("r.html"));
        std::fs::write(&f, src).unwrap();
        let o = Command::new(env!("CARGO_BIN_EXE_dashboard"))
            .env("DATAZOO_DISABLE_TELEMETRY", "1")
            .args([&f, &out])
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let h = std::fs::read_to_string(&out).unwrap();
        assert!(
            !h.contains("data-raw=\"columns\""),
            "slides={slides}: drawn"
        );
        assert!(
            h.contains("<div class=\"dp-columns\"><div class=\"dp-column\" style=\"flex:0 0 40.00%\"><p>Left <strong>text</strong></p></div><div class=\"dp-column\"><p><img class=\"md-img\" src=\"data:image/png;base64,"),
            "slides={slides}: {h}"
        );
    }
    let _ = std::fs::remove_dir_all(&d);
}
