//! The builder's PDF typesetter (#1468, #1479): a separate WebAssembly
//! module the page loads only on the first ⤓ PDF (or when the Reports page
//! opens), so the builder's own module carries neither Typst nor the
//! document builder. From what the page already ran it builds the document
//! (`dashboard::render_dashboard_doc`, the one the CLI and the servers use)
//! and typesets it: as a PDF, or as pages of SVG for a live preview.

use anofox_visualization::dashboard::{render_dashboard_doc, DashboardOptions, DataProvider};
use anofox_visualization::report_pdf::Doc;
use anofox_visualization::Value;
use wasm_bindgen::prelude::*;

/// The page's results, replayed: `{"<statement SQL>": [rows…]}`, each row an
/// object as DuckDB-Wasm returns it; a statement without one counts as failed
/// (left out, as on the page). Setup already ran in the page.
struct Replay(serde_json::Map<String, serde_json::Value>);

impl DataProvider for Replay {
    fn execute(&mut self, _sql: &str) -> Result<(), String> {
        Ok(())
    }
    fn query(&mut self, sql: &str) -> Result<Vec<(String, Vec<Value>)>, String> {
        let rows: Vec<serde_json::Map<String, serde_json::Value>> = self
            .0
            .get(sql.trim())
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .ok_or_else(|| "not run in this page".to_string())?;
        Ok(anofox_visualization::sql::result_columns(&rows))
    }
}

/// The document of `script` (a report already compiled to its story) from
/// `results` (see [`Replay`]); `today` (the page's date as its viewer reads
/// it) stands for `-- @date today`.
fn doc_of(script: &str, results: &str, today: &str) -> Result<Doc, String> {
    let results = serde_json::from_str(results).unwrap_or_default();
    let mut doc = render_dashboard_doc(script, &mut Replay(results), &DashboardOptions::default())?;
    if doc
        .date
        .as_deref()
        .is_some_and(|d| d.eq_ignore_ascii_case("today"))
    {
        doc.date = Some(today.to_string());
    }
    Ok(doc)
}

/// `f`, a panic as an error (the page keeps working).
fn guarded<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, JsValue> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .map_err(|_| JsValue::from_str("the typesetter stopped unexpectedly"))?
        .map_err(|e| JsValue::from_str(&e))
}

/// The dashboard or report as a PDF (⤓ PDF, the Reports page's Download).
#[wasm_bindgen]
pub fn typeset(script: &str, results: &str, today: &str) -> Result<Vec<u8>, JsValue> {
    guarded(|| anofox_visualization::report_pdf::pdf(&doc_of(script, results, today)?))
}

/// The same document's pages as SVG and where its headings landed, JSON
/// `{"pages": ["<svg…>", …], "marks": [{"page", "y", "text"}, …]}` (#1479:
/// the Reports page's live preview and its scroll sync). Typst keeps what it laid out last time,
/// so an edit re-lays out only what changed.
#[wasm_bindgen]
pub fn pages(script: &str, results: &str, today: &str) -> Result<String, JsValue> {
    guarded(|| {
        let doc = doc_of(script, results, today)?;
        let pages = anofox_visualization::report_pdf::svg_pages(&doc)?;
        Ok(pages.json().to_string())
    })
}

/// A report compiled to its story (#1468 R4): as the builder's own
/// `report_to_dashboard`, but with its citations formatted and its
/// bibliography listed (this module has hayagriva; the builder's doesn't).
#[wasm_bindgen]
pub fn report_to_dashboard(md: &str) -> String {
    anofox_visualization::report::md_to_dashboard(md).sql
}

/// What in that report didn't resolve, JSON `["report/…", …]`.
#[wasm_bindgen]
pub fn report_warnings(md: &str) -> String {
    serde_json::to_string(&anofox_visualization::report::md_to_dashboard(md).warnings)
        .unwrap_or_default()
}

/// The same document for Word, a `.docx` (#1468 R7: the Reports page's
/// ⤓ Word).
#[wasm_bindgen]
pub fn docx(script: &str, results: &str, today: &str) -> Result<Vec<u8>, JsValue> {
    guarded(|| anofox_visualization::report_docx::docx(&doc_of(script, results, today)?))
}

/// The same document as PowerPoint slides, a `.pptx` (#1506: the Reports
/// page's ⤓ PowerPoint); `template` the bytes of the report's
/// `reference-doc` (P2), chosen by the reader, else the built-in look.
#[wasm_bindgen]
pub fn pptx(
    script: &str,
    results: &str,
    today: &str,
    template: Option<Vec<u8>>,
) -> Result<Vec<u8>, JsValue> {
    guarded(|| {
        anofox_visualization::report_pptx::pptx_with(
            &doc_of(script, results, today)?,
            template.as_deref(),
        )
    })
}
