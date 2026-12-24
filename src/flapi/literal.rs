//! Rows of a constant statement, without a database.

use serde_json::{Map, Value as Json};

/// The rows of `sql` when they can be read from its text alone, else `None`.
pub fn rows(_sql: &str) -> Option<Vec<Map<String, Json>>> {
    None
}
