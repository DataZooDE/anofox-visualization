//! Dashboards served by flAPI (#1580).

pub mod literal;
pub mod skeleton;

/// The contract-v1 plan of `script`.
pub fn plan_dashboard(_script: &str) -> Result<String, String> {
    Err("not implemented".into())
}
