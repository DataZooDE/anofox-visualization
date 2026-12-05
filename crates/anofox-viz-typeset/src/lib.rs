//! The builder's PDF typesetter (#1468, #1479): a separate WebAssembly
//! module the page loads only on the first ⤓ PDF, so the builder's own
//! module carries neither Typst nor the document builder. From what the page
//! already ran it builds the document (`dashboard::render_dashboard_doc`, the
//! one the CLI and the servers use) and typesets it.

use anofox_visualization::dashboard::{render_dashboard_doc, DashboardOptions, DataProvider};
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

/// The dashboard or report `script` (a report already compiled to its
/// story) as a PDF, from `results` (see [`Replay`]); `today` (the page's
/// date as its viewer reads it) stands for `-- @date today`.
#[wasm_bindgen]
pub fn typeset(script: &str, results: &str, today: &str) -> Result<Vec<u8>, JsValue> {
    let results = serde_json::from_str(results).unwrap_or_default();
    let run = || -> Result<Vec<u8>, String> {
        let mut doc =
            render_dashboard_doc(script, &mut Replay(results), &DashboardOptions::default())?;
        if doc
            .date
            .as_deref()
            .is_some_and(|d| d.eq_ignore_ascii_case("today"))
        {
            doc.date = Some(today.to_string());
        }
        anofox_visualization::report_pdf::pdf(&doc)
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(run))
        .map_err(|_| JsValue::from_str("the typesetter stopped unexpectedly"))?
        .map_err(|e| JsValue::from_str(&e))
}
