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
