//! Column names: a producer's spelling of a contract column (statsmodels'
//! `coef` / `P>|t|` / `[0.025`, broom's `.fitted`, R's `Std. Error`, …) is
//! renamed once, before the schema lookup, so raw result tables plot without
//! a reshaping step. A missing-column error names the near misses ("did you
//! mean …") and the spellings that would have matched.

use super::Row;
use serde_json::{Map, Value as J};

/// Every column a contract schema reads (`docs/plans/integration-contract.md`).
/// A key that normalises onto one of these is renamed to it (`Estimate`,
/// `conf.low`, `.fitted`).
pub(super) const COLUMNS: &[&str] = &[
    "term",
    "estimate",
    "std_error",
    "statistic",
    "p_value",
    "p_adj",
    "conf_low",
    "conf_high",
    "conf_level",
    "model_id",
    "model_name",
    "id",
    "index_name",
    "index_value",
    "window_end",
    "ds",
    "yhat",
    "yhat_lower",
    "yhat_upper",
    "level",
    "period",
    "split",
    "is_training",
    "focal",
    "focal_name",
    "curve_type",
    "y_low",
    "y_high",
    "series",
    "threshold",
    "weight",
    "auc",
    "n_censor",
    "censored",
    "n_risk",
    "n_event",
    "is_min",
    "is_1se",
    "lambda_min",
    "metric",
    "value",
    "test_id",
    "group1",
    "group2",
    "method",
    "partial_residual",
    "component",
    "x_residual",
    "y_residual",
    "fitted",
    "residual",
    "row_id",
    "std_residual",
    "leverage",
    "cooks_d",
    "n_params",
    "kind",
    "label",
    "severity",
    "check_name",
    "status",
    "lower_threshold",
    "upper_threshold",
    "message",
    "identifier",
    "run_ts",
    "fold_id",
    "train_start",
    "train_end",
    "test_start",
    "test_end",
    "observed",
    "trend",
    "seasonal",
    "remainder",
    "row",
    "col",
    "resource",
    "task",
    "start",
    "end",
    "due",
];

/// Estimate columns on a ratio scale (exponentiated coefficients).
pub(super) const RATIO_ESTIMATES: &[&str] = &[
    "odds_ratio",
    "hazard_ratio",
    "rate_ratio",
    "risk_ratio",
    "incidence_rate_ratio",
    "irr",
    "exp_estimate",
    "exp_coef",
    "exp_b",
];

/// Other common spellings of a contract column, as [`norm`] writes them
/// (lowercase, any run of other characters → `_`). statsmodels' `[0.025` /
/// `0.975]` interval columns are matched by their brackets.
pub(super) const ALIASES: &[(&str, &[&str])] = &[
    (
        "estimate",
        &[
            "coef",
            "params",
            "coefficient",
            // ratio scales (their no-effect value is 1: RATIO_ESTIMATES)
            "odds_ratio",
            "hazard_ratio",
            "rate_ratio",
            "risk_ratio",
            "incidence_rate_ratio",
            "irr",
            "exp_estimate",
            "exp_coef",
            "exp_b",
        ],
    ),
    ("std_error", &["std_err", "bse", "std_errors", "se"]),
    (
        "statistic",
        &[
            "t", "z", "tvalues", "zvalues", "t_value", "z_value", "t_stat",
        ],
    ),
    (
        "p_value",
        &[
            "p_t", "p_z", "pr_t", "pr_z", "p_val", "p_unc", "pvalues", "pval", "p",
        ],
    ),
    ("p_adj", &["p_corr", "padj", "p_adjusted"]),
    (
        "conf_low",
        &["ci_lower", "lower", "mean_ci_lower", "conf_lower"],
    ),
    (
        "conf_high",
        &["ci_upper", "upper", "mean_ci_upper", "conf_upper"],
    ),
    ("fitted", &["fittedvalues", "fitted_values"]),
    ("residual", &["resid", "residuals"]),
    ("std_residual", &["std_resid", "standard_resid"]),
    ("leverage", &["hat", "hat_diag"]),
    ("cooks_d", &["cooksd", "cooks_distance", "cook_d"]),
    // `question_id`: anofox-decide's distribution bridge (`decide_table`
    // unnested through `unnest(map_entries(distribution))`).
    ("id", &["unique_id", "question_id"]),
    // `model` is NOT a global `model_id` alias (#375 review): it is too
    // generic a name — a table that already has `model_name` (forecast's
    // own facet key) and happens to carry an unrelated `model` column would
    // have that column rename onto `model_id` and collide with the real
    // facet. anofox-decide's own `model` spelling is read by the
    // `distribution` schema's own model key instead (see
    // `contract::distribution`), after `model_id` / `model_name`.
];

/// In a prediction table (one with `yhat`) an interval bounds the forecast.
const PREDICTION: &[(&str, &[&str])] = &[
    (
        "yhat_lower",
        &["lower", "mean_ci_lower", "ci_lower", "conf_low"],
    ),
    (
        "yhat_upper",
        &["upper", "mean_ci_upper", "ci_upper", "conf_high"],
    ),
];

/// Lowercase, every run of non-alphanumerics → `_`, no leading / trailing
/// `_`: `Std. Error` → `std_error`, `P>|t|` → `p_t`, `.fitted` → `fitted`.
pub(super) fn norm(k: &str) -> String {
    let mut s = String::with_capacity(k.len());
    for c in k.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            s.push(c);
        } else if !s.is_empty() && !s.ends_with('_') {
            s.push('_');
        }
    }
    while s.ends_with('_') {
        s.pop();
    }
    s
}

/// The contract column `k` is read as, if any.
fn target(k: &str, prediction: bool) -> Option<&'static str> {
    let n = norm(k);
    let side = |lo: &'static str, hi: &'static str| {
        let k = k.trim();
        if k.starts_with('[') {
            Some(lo)
        } else if k.ends_with(']') {
            Some(hi)
        } else {
            None
        }
    };
    let find = |table: &[(&'static str, &[&str])]| {
        table
            .iter()
            .find(|(_, a)| a.contains(&n.as_str()))
            .map(|(c, _)| *c)
    };
    if prediction {
        if let Some(c) = side("yhat_lower", "yhat_upper").or_else(|| find(PREDICTION)) {
            return Some(c);
        }
    }
    COLUMNS
        .iter()
        .find(|c| **c == n)
        .copied()
        .or_else(|| side("conf_low", "conf_high"))
        .or_else(|| find(ALIASES))
}

/// Read a producer's table as the contract's: statsforecast's wide forecast
/// columns are melted ([`melt_wide`]), an interval held as one `[low, high]`
/// column is split ([`split_intervals`]), the producer spellings are renamed
/// ([`rename`]) and `level` / `conf_level` read 95 as 0.95
/// ([`scale_levels`]). `(original, contract)` pairs go onto `renamed`;
/// `None` when nothing changes.
pub(super) fn normalize(
    rows: &[Row],
    options: &Row,
    renamed: &mut Vec<(String, String)>,
) -> Option<Vec<Row>> {
    let mut out = melt_wide(rows, renamed);
    if let Some(next) = split_intervals(out.as_deref().unwrap_or(rows), options, renamed) {
        out = Some(next);
    }
    if let Some(next) = rename(out.as_deref().unwrap_or(rows), options, renamed) {
        out = Some(next);
    }
    if let Some(next) = scale_levels(out.as_deref().unwrap_or(rows)) {
        out = Some(next);
    }
    out
}

/// Every key of `rows`, in first-seen order.
fn all_keys(rows: &[Row]) -> Vec<&String> {
    let mut keys: Vec<&String> = Vec::new();
    for r in rows {
        for k in r.keys() {
            if !keys.contains(&k) {
                keys.push(k);
            }
        }
    }
    keys
}

/// Does an option name the column `k` (`x := 'Price'`)?
fn named(options: &Row, k: &str) -> bool {
    options.values().any(|v| match v {
        J::String(s) => s == k,
        J::Array(a) => a.iter().any(|v| v.as_str() == Some(k)),
        _ => false,
    })
}

/// statsforecast / mlforecast / neuralforecast's wide forecast (`ds,
/// unique_id, AutoARIMA, AutoARIMA-lo-95, AutoARIMA-hi-95, AutoETS, …`) as the
/// long `prediction` schema: one row per model and level with `model_id`,
/// `yhat`, `yhat_lower`, `yhat_upper` and `level`. A model is a column with
/// `<model>-lo-<L>` / `<model>-hi-<L>` siblings; tables that already have
/// `yhat` or `model_id` are left alone.
fn melt_wide(rows: &[Row], renamed: &mut Vec<(String, String)>) -> Option<Vec<Row>> {
    let keys = all_keys(rows);
    if keys
        .iter()
        .any(|k| matches!(norm(k).as_str(), "yhat" | "model_id"))
    {
        return None;
    }
    // (model, level text, lo key, hi key)
    let mut bands: Vec<(&str, &str, String, String)> = Vec::new();
    for k in &keys {
        let Some((model, lvl)) = k.rsplit_once("-lo-") else {
            continue;
        };
        let hi = format!("{model}-hi-{lvl}");
        let model_col = keys.iter().find(|m| m.as_str() == model);
        if lvl.parse::<f64>().is_ok()
            && keys.iter().any(|m| **m == hi)
            && model_col.is_some_and(|m| !COLUMNS.contains(&norm(m).as_str()))
        {
            bands.push((model, lvl, k.to_string(), hi));
        }
    }
    let mut models: Vec<&str> = Vec::new();
    for (m, ..) in &bands {
        if !models.contains(m) {
            models.push(m);
        }
    }
    let first = bands.first()?;
    let wide = |k: &str| {
        models.contains(&k)
            || bands
                .iter()
                .any(|(_, _, lo, hi)| lo.as_str() == k || hi.as_str() == k)
    };
    let mut out = Vec::new();
    for r in rows {
        let base: Row = r
            .iter()
            .filter(|(k, _)| !wide(k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for m in &models {
            for (_, lvl, lo, hi) in bands.iter().filter(|b| b.0 == *m) {
                let mut row = base.clone();
                row.insert("model_id".into(), J::String(m.to_string()));
                row.insert("yhat".into(), r.get(*m).cloned().unwrap_or(J::Null));
                row.insert("yhat_lower".into(), r.get(lo).cloned().unwrap_or(J::Null));
                row.insert("yhat_upper".into(), r.get(hi).cloned().unwrap_or(J::Null));
                row.insert(
                    "level".into(),
                    serde_json::Number::from_f64(lvl.parse().unwrap_or(f64::NAN))
                        .map_or(J::Null, J::Number),
                );
                out.push(row);
            }
        }
    }
    renamed.push((first.0.to_string(), "yhat".into()));
    renamed.push((first.2.clone(), "yhat_lower".into()));
    renamed.push((first.3.clone(), "yhat_upper".into()));
    Some(out)
}

/// The level of a `lo_<L>` / `hi_<L>` column (`lo_80`, `lower-95`, `hi_99_5`):
/// `(true for low, L)`.
fn level_side(k: &str) -> Option<(bool, f64)> {
    let n = norm(k);
    let (lo, rest) = [
        ("lo_", true),
        ("lower_", true),
        ("hi_", false),
        ("upper_", false),
    ]
    .iter()
    .find_map(|(p, lo)| n.strip_prefix(p).map(|r| (*lo, r)))?;
    let l = rest.replace('_', ".").parse::<f64>().ok()?;
    (l > 0.0 && l < 100.0).then_some((lo, l))
}

/// The probability of a quantile column (`q0.05`, `q_0.95`, `q5`, `q95`).
fn quantile_of(k: &str) -> Option<f64> {
    let n = norm(k);
    let d = n.strip_prefix('q')?.trim_start_matches('_');
    let p = d.replace('_', ".").parse::<f64>().ok()?;
    let p = if d.contains('_') || p < 1.0 {
        p
    } else {
        p / 100.0
    };
    (p > 0.0 && p < 1.0).then_some(p)
}

/// #1444: a forecast's intervals as one column pair per level (`lo_80, hi_80,
/// lo_95, hi_95`) or as quantile columns (`q0.05 … q0.95`, paired
/// symmetrically: q0.05 with q0.95 → 90 %) as the long `prediction` schema:
/// one row per level with `yhat_lower`, `yhat_upper` and `level`; `q0.5` is
/// the line when there is no `yhat`. Tables that already have
/// `yhat_lower` / `level` are left alone. Only for `anofox_plot_prediction`
/// (a distribution's `q25` / `q75` are no forecast).
pub(super) fn melt_levels(
    rows: &[Row],
    options: &Row,
    renamed: &mut Vec<(String, String)>,
) -> Option<Vec<Row>> {
    let keys = all_keys(rows);
    if keys
        .iter()
        .any(|k| matches!(norm(k).as_str(), "yhat_lower" | "yhat_upper" | "level"))
    {
        return None;
    }
    // the SQL macro always sends `bands`, NULL when it isn't given
    let given = options.get("bands").is_some_and(|b| !b.is_null());
    // (level %, lo key, hi key)
    let mut bands: Vec<(f64, String, String)> = Vec::new();
    // #1450: `bands := [['p10', 'p90', 80], ['lo_a', 'hi_a']]` names the pairs;
    // a pair without a level takes the number its low column ends in (else 90)
    if let Some(J::Array(list)) = options.get("bands") {
        for b in list {
            let J::Array(p) = b else { continue };
            let (Some(lo), Some(hi)) =
                (p.first().and_then(J::as_str), p.get(1).and_then(J::as_str))
            else {
                continue;
            };
            if !keys.iter().any(|k| *k == lo) || !keys.iter().any(|k| *k == hi) {
                continue;
            }
            let trailing = lo
                .rsplit(|c: char| !c.is_ascii_digit() && c != '.')
                .next()
                .and_then(|d| d.parse::<f64>().ok())
                .filter(|l| *l > 0.0 && *l < 100.0);
            let level = p
                .get(2)
                .and_then(|v| {
                    v.as_f64()
                        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                })
                .or(trailing)
                .unwrap_or(90.0);
            bands.push((level, lo.to_string(), hi.to_string()));
        }
        if bands.is_empty() {
            return None;
        }
    }
    for k in keys.iter().filter(|_| !given) {
        if let Some((true, l)) = level_side(k) {
            if let Some(hi) = keys.iter().find(|h| level_side(h) == Some((false, l))) {
                bands.push((l, k.to_string(), hi.to_string()));
            }
        }
    }
    let qs: Vec<(f64, &String)> = keys
        .iter()
        .filter_map(|k| quantile_of(k).map(|p| (p, *k)))
        .collect();
    let mut median = None;
    if bands.is_empty() && !given {
        for &(p, k) in &qs {
            if (p - 0.5).abs() < 1e-9 {
                median = Some(k.to_string());
            } else if p < 0.5 {
                if let Some((_, hi)) = qs.iter().find(|(q, _)| (p + q - 1.0).abs() < 1e-9) {
                    let l = ((1.0 - 2.0 * p) * 1000.0).round() / 10.0;
                    bands.push((l, k.to_string(), hi.to_string()));
                }
            }
        }
    }
    if bands.is_empty() {
        return None;
    }
    // the widest band first: a nested fan is drawn from the outside in
    bands.sort_by(|a, b| b.0.total_cmp(&a.0));
    let add_line = median.is_some() && !keys.iter().any(|k| norm(k) == "yhat");
    let wide = |k: &str| bands.iter().any(|(_, lo, hi)| lo == k || hi == k);
    let mut out = Vec::new();
    for r in rows {
        let base: Row = r
            .iter()
            .filter(|(k, _)| !wide(k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (l, lo, hi) in &bands {
            let mut row = base.clone();
            if add_line {
                let m = median.as_deref().unwrap_or_default();
                row.insert("yhat".into(), r.get(m).cloned().unwrap_or(J::Null));
            }
            row.insert("yhat_lower".into(), r.get(lo).cloned().unwrap_or(J::Null));
            row.insert("yhat_upper".into(), r.get(hi).cloned().unwrap_or(J::Null));
            row.insert(
                "level".into(),
                serde_json::Number::from_f64(*l).map_or(J::Null, J::Number),
            );
            out.push(row);
        }
    }
    if let (true, Some(m)) = (add_line, &median) {
        renamed.push((m.clone(), "yhat".into()));
    }
    renamed.push((bands[0].1.clone(), "yhat_lower".into()));
    renamed.push((bands[0].2.clone(), "yhat_upper".into()));
    Some(out)
}

/// The widest symmetric pair of quantile columns (`q05` with `q95`): (level %,
/// low, high).
fn quantile_band(keys: &[&String]) -> Option<(f64, String, String)> {
    let qs: Vec<(f64, &String)> = keys
        .iter()
        .filter_map(|k| quantile_of(k).map(|p| (p, *k)))
        .collect();
    qs.iter()
        .filter(|(p, _)| *p < 0.5)
        .filter_map(|(p, lo)| {
            let (_, hi) = qs.iter().find(|(q, _)| (p + q - 1.0).abs() < 1e-9)?;
            let level = ((1.0 - 2.0 * p) * 1000.0).round() / 10.0;
            Some((level, lo.to_string(), hi.to_string()))
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
}

/// The rows with some columns renamed, in their order; each pair goes onto
/// `renamed`.
fn rename_columns(
    rows: &[Row],
    map: &[(String, &'static str)],
    renamed: &mut Vec<(String, String)>,
) -> Vec<Row> {
    renamed.extend(map.iter().map(|(o, c)| (o.clone(), c.to_string())));
    rows.iter()
        .map(|r| {
            r.iter()
                .map(|(k, v)| {
                    let to = map.iter().find(|(o, _)| o == k).map(|(_, c)| *c);
                    (to.unwrap_or(k).to_string(), v.clone())
                })
                .collect()
        })
        .collect()
}

/// A posterior summary as a `terms` table: `mean` (else `median`, `q50`) is
/// the estimate and the widest symmetric pair of quantile columns (`q05`,
/// `q95`) its interval, at the level their names carry. Only without an
/// estimate under a contract spelling: those columns win as a set. An interval
/// under a contract spelling wins over the quantiles.
pub(super) fn posterior_terms(
    rows: &[Row],
    renamed: &mut Vec<(String, String)>,
) -> Option<Vec<Row>> {
    let keys = all_keys(rows);
    let present = |c: &str| keys.iter().any(|k| target(k, false) == Some(c));
    if present("estimate") {
        return None;
    }
    let center = keys
        .iter()
        .find(|k| norm(k) == "mean")
        .or_else(|| keys.iter().find(|k| norm(k) == "median"))
        .or_else(|| keys.iter().find(|k| quantile_of(k) == Some(0.5)))?;
    let mut map = vec![(center.to_string(), "estimate")];
    let interval = present("conf_low")
        || present("conf_high")
        || keys.iter().any(|k| interval_name(k).is_some());
    let band = quantile_band(&keys).filter(|_| !interval);
    if let Some((_, lo, hi)) = &band {
        map.push((lo.clone(), "conf_low"));
        map.push((hi.clone(), "conf_high"));
    }
    let mut out = rename_columns(rows, &map, renamed);
    if let Some((level, ..)) = band.filter(|_| !present("conf_level")) {
        for r in &mut out {
            r.insert("conf_level".into(), J::from(level / 100.0));
        }
    }
    Some(out)
}

/// Column names that place an estimate in time. `t` is also a t statistic:
/// see [`estimate_index`].
const TIMES: &[&str] = &[
    "time", "t", "ds", "date", "period", "day", "week", "month", "year",
];

/// #1638: the interval of a coefficient table under a short name: `lo` /
/// `hi`, `low` / `high`, `lcl` / `ucl`, or the widest level's pair (`lo_95`,
/// `hi_95`, which also gives `conf_level`), as `conf_low` / `conf_high`. An
/// interval under a contract spelling wins.
pub(super) fn estimate_interval(
    rows: &[Row],
    renamed: &mut Vec<(String, String)>,
) -> Option<Vec<Row>> {
    let keys = all_keys(rows);
    let present = |c: &str| keys.iter().any(|k| target(k, false) == Some(c));
    if !present("term")
        || present("conf_low")
        || present("conf_high")
        || keys.iter().any(|k| interval_name(k).is_some())
    {
        return None;
    }
    let key = |n: &str| keys.iter().find(|k| norm(k) == n).map(|k| k.to_string());
    let plain = [("lo", "hi"), ("low", "high"), ("lcl", "ucl")]
        .iter()
        .find_map(|(lo, hi)| key(lo).zip(key(hi)))
        .map(|(lo, hi)| (lo, hi, None));
    let (lo, hi, level) = plain.or_else(|| {
        keys.iter()
            .filter_map(|k| {
                let (_, l) = level_side(k).filter(|(low, _)| *low)?;
                let hi = keys.iter().find(|h| level_side(h) == Some((false, l)))?;
                Some((k.to_string(), hi.to_string(), Some(l)))
            })
            .max_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal))
    })?;
    let mut out = rename_columns(rows, &[(lo, "conf_low"), (hi, "conf_high")], renamed);
    if let Some(l) = level.filter(|_| !present("conf_level")) {
        for r in &mut out {
            r.insert("conf_level".into(), J::from(l / 100.0));
        }
    }
    Some(out)
}

/// #1638: one estimate per point in time (a coefficient function, an event
/// study): the time column ([`TIMES`]: numbers or dates) as `index_value`,
/// which draws a line with a band per term instead of a forest. Only when a
/// term has several rows and the time tells them apart. `t` may be a t
/// statistic: several terms must share their times, and a single term's table
/// must not carry a standard error or a p-value.
pub(super) fn estimate_index(
    rows: &[Row],
    renamed: &mut Vec<(String, String)>,
) -> Option<Vec<Row>> {
    let keys = all_keys(rows);
    let present = |c: &str| keys.iter().any(|k| target(k, false) == Some(c));
    if !present("term") || !present("estimate") || present("index_value") || present("window_end") {
        return None;
    }
    let by: Vec<&&String> = keys
        .iter()
        .filter(|k| {
            matches!(
                target(k, false),
                Some("term" | "model_id" | "model_name" | "id")
            )
        })
        .collect();
    let key = TIMES.iter().find_map(|n| {
        let k = keys.iter().find(|k| norm(k) == *n)?;
        let t = super::Table { rows, renamed: &[] };
        let mut groups = std::collections::HashSet::new();
        let mut times = std::collections::HashSet::new();
        let mut cells = std::collections::HashSet::new();
        let mut placed = 0;
        for (r, x) in rows.iter().zip(t.xpos(k)) {
            if x == ggplot_rs::prelude::Value::Na {
                continue;
            }
            let x = super::stats::fin(&x)?.to_bits();
            let g: String = by
                .iter()
                .map(|k| format!("{:?}\u{1}", r.get(k.as_str())))
                .collect();
            placed += 1;
            groups.insert(g.clone());
            times.insert(x);
            if !cells.insert((g, x)) {
                return None; // two rows at one time: something else splits them
            }
        }
        let shared = if groups.len() > 1 {
            times.len() < placed
        } else {
            *n != "t" || !(present("std_error") || present("p_value"))
        };
        (placed > groups.len() && shared).then(|| k.to_string())
    })?;
    let name = if norm(&key) == "ds" {
        "date".to_string()
    } else {
        key.clone()
    };
    let mut out = rename_columns(rows, &[(key, "index_value")], renamed);
    if !present("index_name") {
        for r in &mut out {
            r.insert("index_name".into(), J::String(name.clone()));
        }
    }
    Some(out)
}

/// A survival curve's band under another name as `y_low` / `y_high`: the
/// interval spellings [`rename`] reads as `conf_low` / `conf_high`, `lcl` /
/// `ucl`, `low` / `high`, `lo` / `hi`, a level's pair (`lo_95`, `hi_95`) or
/// the widest quantile pair (`q05`, `q95`). The contract's own columns win.
pub(super) fn survival_band(rows: &[Row], renamed: &mut Vec<(String, String)>) -> Option<Vec<Row>> {
    let km = |r: &Row| {
        r.get("curve_type")
            .and_then(J::as_str)
            .is_some_and(|t| t.eq_ignore_ascii_case("km"))
    };
    let keys = all_keys(rows);
    if !rows.first().is_some_and(km)
        || keys
            .iter()
            .any(|k| matches!(k.as_str(), "y_low" | "y_high"))
    {
        return None;
    }
    let key = |n: &str| keys.iter().find(|k| norm(k) == n).map(|k| k.to_string());
    let (lo, hi) = [
        ("conf_low", "conf_high"),
        ("lcl", "ucl"),
        ("low", "high"),
        ("lo", "hi"),
    ]
    .iter()
    .find_map(|(lo, hi)| key(lo).zip(key(hi)))
    .or_else(|| {
        keys.iter().find_map(|k| match level_side(k) {
            Some((true, l)) => {
                let hi = keys.iter().find(|h| level_side(h) == Some((false, l)))?;
                Some((k.to_string(), hi.to_string()))
            }
            _ => None,
        })
    })
    .or_else(|| quantile_band(&keys).map(|(_, lo, hi)| (lo, hi)))?;
    let map = [(lo, "y_low"), (hi, "y_high")];
    // `lower` → `conf_low` → `y_low`: an error names the column as given
    let given: Vec<(String, String)> = map
        .iter()
        .map(|(o, c)| {
            let first = renamed.iter().position(|(_, t)| t == o);
            let from = first.map_or(o.clone(), |i| renamed.remove(i).0);
            (from, c.to_string())
        })
        .collect();
    let out = rename_columns(rows, &map, &mut Vec::new());
    renamed.extend(given);
    Some(out)
}

/// Does a column's name read as one side of a band (`surv_lo`, `upper_ci`)?
pub(super) fn is_bound(k: &str) -> bool {
    !(COLUMNS.contains(&k) && !matches!(k, "y_low" | "y_high" | "conf_low" | "conf_high"))
        && norm(k).split('_').any(|w| {
            matches!(
                w,
                "lo" | "low" | "lower" | "lcl" | "hi" | "high" | "upper" | "ucl"
            )
        })
}

/// The level a single-column interval's name carries: `ci95` (pingouin's
/// `CI95%`) → `Some(Some(95))`, `conf_int` → `Some(None)`, other names
/// `None`.
fn interval_name(k: &str) -> Option<Option<f64>> {
    let n = norm(k);
    if matches!(
        n.as_str(),
        "conf_int" | "confint" | "ci" | "conf_interval" | "confidence_interval"
    ) {
        return Some(None);
    }
    let digits = n.strip_prefix("ci")?.trim_start_matches('_');
    digits.parse::<f64>().ok().filter(|l| *l > 0.0).map(Some)
}

/// The (low, high) of one interval cell: a two-element LIST (`[0.3, 0.7]`)
/// or a two-field STRUCT (`{lower: …, upper: …}`, `{0: …, 1: …}`).
fn pair(v: &J) -> Option<(J, J)> {
    match v {
        J::Array(a) if a.len() == 2 => Some((a[0].clone(), a[1].clone())),
        J::Object(o) if o.len() == 2 => {
            let side = |names: &[&str]| {
                o.iter()
                    .find(|(k, _)| names.contains(&norm(k).as_str()))
                    .map(|(_, v)| v.clone())
            };
            match (
                side(&["lower", "low", "lo", "conf_low", "0"]),
                side(&["upper", "high", "hi", "conf_high", "1"]),
            ) {
                (Some(l), Some(h)) => Some((l, h)),
                _ => {
                    let mut it = o.values().cloned();
                    Some((it.next()?, it.next()?))
                }
            }
        }
        _ => None,
    }
}

/// An interval held in one column — pingouin's `CI95%` LIST, statsmodels'
/// `conf_int()` as a STRUCT or LIST, a `conf_int` column — becomes
/// `conf_low` / `conf_high` (`yhat_lower` / `yhat_upper` next to `yhat`); a
/// level in the name (`CI95%`) fills `conf_level` / `level` when absent.
fn split_intervals(
    rows: &[Row],
    options: &Row,
    renamed: &mut Vec<(String, String)>,
) -> Option<Vec<Row>> {
    let keys = all_keys(rows);
    let prediction = keys.iter().any(|k| norm(k) == "yhat");
    let (lo, hi, lvl) = if prediction {
        ("yhat_lower", "yhat_upper", "level")
    } else {
        ("conf_low", "conf_high", "conf_level")
    };
    let present = |c: &str| keys.iter().any(|k| target(k, prediction) == Some(c));
    if present(lo) || present(hi) {
        return None;
    }
    let (key, level) = keys.iter().find_map(|k| {
        let level = interval_name(k)?;
        let cells: Vec<&J> = rows
            .iter()
            .filter_map(|r| r.get(k.as_str()))
            .filter(|v| !v.is_null())
            .collect();
        (!cells.is_empty() && cells.iter().all(|v| pair(v).is_some()) && !named(options, k))
            .then_some((k.to_string(), level))
    })?;
    let fill_level = level.filter(|_| !present(lvl));
    let out = rows
        .iter()
        .map(|r| {
            let mut m = Row::new();
            for (k, v) in r {
                if *k != key {
                    m.insert(k.clone(), v.clone());
                    continue;
                }
                let (l, h) = pair(v).unwrap_or((J::Null, J::Null));
                m.insert(lo.into(), l);
                m.insert(hi.into(), h);
                if let Some(level) = fill_level {
                    m.insert(
                        lvl.into(),
                        serde_json::Number::from_f64(level).map_or(J::Null, J::Number),
                    );
                }
            }
            m
        })
        .collect();
    renamed.push((key.clone(), lo.into()));
    renamed.push((key, hi.into()));
    Some(out)
}

/// `level` / `conf_level` as a fraction: 95 and 0.95 are the same level.
fn scale_levels(rows: &[Row]) -> Option<Vec<Row>> {
    let pct = |v: &J| {
        match v {
            J::Number(n) => n.as_f64(),
            J::String(s) => s.trim().parse().ok(),
            _ => None,
        }
        .filter(|f: &f64| *f > 1.0 && *f <= 100.0)
    };
    let hit = |r: &Row| {
        ["level", "conf_level"]
            .iter()
            .any(|k| r.get(*k).and_then(pct).is_some())
    };
    if !rows.iter().any(hit) {
        return None;
    }
    Some(
        rows.iter()
            .map(|r| {
                let mut m = r.clone();
                for k in ["level", "conf_level"] {
                    if let Some(f) = m.get(k).and_then(pct) {
                        m.insert(
                            k.into(),
                            serde_json::Number::from_f64(f / 100.0).map_or(J::Null, J::Number),
                        );
                    }
                }
                m
            })
            .collect(),
    )
}

/// Rename the producer spellings of contract columns (`coef` → `estimate`,
/// …), pushing `(original, contract)` onto `renamed`; `None` when nothing
/// changes. A column is kept as it is when the contract name is already
/// present (or claimed by an earlier column), and when an option names it
/// (`x := 'Price'`).
fn rename(rows: &[Row], options: &Row, renamed: &mut Vec<(String, String)>) -> Option<Vec<Row>> {
    let keys = all_keys(rows);
    let named = |k: &str| named(options, k);
    let prediction = keys.iter().any(|k| norm(k) == "yhat");
    let mut map: Vec<(&String, &'static str)> = Vec::new();
    for k in &keys {
        let Some(c) = target(k, prediction) else {
            continue;
        };
        let taken = keys.iter().any(|o| o.as_str() == c) || map.iter().any(|(_, t)| *t == c);
        if k.as_str() != c && !taken && !named(k) {
            map.push((k, c));
        }
    }
    if map.is_empty() {
        return None;
    }
    let out: Vec<Row> = rows
        .iter()
        .map(|r| {
            r.iter()
                .map(|(k, v)| {
                    let k = map
                        .iter()
                        .find(|(o, _)| *o == k)
                        .map_or(k.as_str(), |(_, c)| c);
                    (k.to_string(), v.clone())
                })
                .collect::<Map<_, _>>()
        })
        .collect();
    // An estimate on a ratio scale (odds / hazard / rate ratios): the
    // coefficient plot's no-effect value is then 1, not 0.
    let ratio = map
        .iter()
        .any(|(o, c)| *c == "estimate" && RATIO_ESTIMATES.contains(&norm(o).as_str()));
    let out: Vec<Row> = if ratio {
        out.into_iter()
            .map(|mut r: Row| {
                r.entry("estimate_scale".to_string())
                    .or_insert_with(|| serde_json::Value::String("ratio".into()));
                r
            })
            .collect()
    } else {
        out
    };
    for (o, c) in map {
        if !renamed.iter().any(|(_, t)| t == c) {
            renamed.push((o.clone(), c.to_string()));
        }
    }
    Some(out)
}

/// Edit distance (insertions, deletions, substitutions).
pub(crate) fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            cur.push(
                (prev[j] + (ca != *cb) as usize)
                    .min(prev[j + 1] + 1)
                    .min(cur[j] + 1),
            );
        }
        prev = cur;
    }
    prev[b.len()]
}

/// The present column that looks like a misspelling of the contract column
/// `want` (or of one of its aliases of four letters or more): a small edit
/// distance, or `want` plus a suffix (`estimate_1`). Contract columns
/// themselves are not suggested.
pub(super) fn near<'a>(want: &str, keys: &[&'a str]) -> Option<&'a str> {
    let spellings: Vec<&str> = std::iter::once(want)
        .chain(
            ALIASES
                .iter()
                .filter(|(c, _)| *c == want)
                .flat_map(|(_, a)| a.iter().copied())
                .filter(|a| a.len() >= 4),
        )
        .collect();
    keys.iter()
        .copied()
        .filter(|k| !COLUMNS.contains(k))
        .filter_map(|k| {
            let n = norm(k);
            spellings
                .iter()
                .filter_map(|s| {
                    let d = distance(&n, s);
                    let close = s.len() >= 4 && d <= if s.len() >= 6 { 2 } else { 1 };
                    let prefix = s.len() >= 4 && n.starts_with(s);
                    (close || prefix).then_some(d)
                })
                .min()
                .map(|d| (d, k))
        })
        .min_by_key(|(d, _)| *d)
        .map(|(_, k)| k)
}

/// The other spellings read as `want`, for an error message.
pub(super) fn also(want: &str) -> Option<String> {
    let mut a: Vec<String> = ALIASES
        .iter()
        .filter(|(c, _)| *c == want)
        .flat_map(|(_, a)| a.iter().map(|s| s.to_string()))
        .collect();
    match want {
        "conf_low" => a.push("[0.025".into()),
        "conf_high" => a.push("0.975]".into()),
        _ => {}
    }
    (!a.is_empty()).then(|| a.join(", "))
}

/// The alias table of `docs/DOCS.md` (between the `contract-aliases`
/// markers).
#[cfg(test)]
pub(super) fn markdown_table() -> String {
    let mut s = String::from(
        "| Contract column | Also read from (case, `.`, spaces and symbols ignored) |\n|---|---|\n",
    );
    for (c, _) in ALIASES {
        let a = also(c).unwrap_or_default();
        let a: Vec<String> = a.split(", ").map(|x| format!("`{x}`")).collect();
        s.push_str(&format!("| `{c}` | {} |\n", a.join(", ")));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rename(json: &str, opts: &str) -> (Vec<String>, Vec<(String, String)>) {
        let rows: Vec<Row> = serde_json::from_str(json).unwrap();
        let o: Row = serde_json::from_str(opts).unwrap();
        let mut renamed = Vec::new();
        let out = normalize(&rows, &o, &mut renamed).unwrap_or(rows);
        (out[0].keys().cloned().collect(), renamed)
    }

    #[test]
    fn normalises_spellings() {
        assert_eq!(norm("Std. Error"), "std_error");
        assert_eq!(norm("P>|t|"), "p_t");
        assert_eq!(norm("Pr(>|t|)"), "pr_t");
        assert_eq!(norm(".fitted"), "fitted");
        assert_eq!(norm("std.err."), "std_err");
        assert_eq!(norm("p-unc"), "p_unc");
        assert_eq!(norm("conf.low"), "conf_low");
    }

    #[test]
    fn every_alias_is_read() {
        // Each alias, alone with the columns its schema needs, is renamed.
        for (c, aliases) in ALIASES {
            for a in *aliases {
                let (keys, renamed) = rename(&format!(r#"[{{"term":"x","{a}":1}}]"#), "{}");
                assert!(keys.contains(&c.to_string()), "{a} → {c}: {keys:?}");
                assert_eq!(renamed, vec![(a.to_string(), c.to_string())]);
            }
        }
    }

    #[test]
    fn producer_tables() {
        // statsmodels summary2().tables[1].reset_index()
        let (k, _) = rename(
            r#"[{"index":"x1","Coef.":0.5,"Std.Err.":0.1,"t":5.0,"P>|t|":0.001,"[0.025":0.3,"0.975]":0.7}]"#,
            "{}",
        );
        assert_eq!(
            k,
            [
                "index",
                "estimate",
                "std_error",
                "statistic",
                "p_value",
                "conf_low",
                "conf_high"
            ]
        );
        // statsmodels summary_frame() / params / bse / tvalues / pvalues
        let (k, _) = rename(
            r#"[{"term":"x1","params":0.5,"bse":0.1,"tvalues":5,"pvalues":0.01}]"#,
            "{}",
        );
        assert_eq!(k, ["term", "estimate", "std_error", "statistic", "p_value"]);
        // R summary(lm)$coefficients
        let (k, _) = rename(
            r#"[{"term":"x1","Estimate":0.5,"Std. Error":0.1,"t value":5,"Pr(>|t|)":0.01}]"#,
            "{}",
        );
        assert_eq!(k, ["term", "estimate", "std_error", "statistic", "p_value"]);
        // broom::tidy / augment
        let (k, _) = rename(
            r#"[{"term":"x1","estimate":0.5,"std.error":0.1,"p.value":0.01,"conf.low":0.3,"conf.high":0.7}]"#,
            "{}",
        );
        assert_eq!(
            k,
            [
                "term",
                "estimate",
                "std_error",
                "p_value",
                "conf_low",
                "conf_high"
            ]
        );
        let (k, _) = rename(
            r#"[{".fitted":1,".resid":0.1,".hat":0.2,".cooksd":0.01,".std.resid":0.3}]"#,
            "{}",
        );
        assert_eq!(
            k,
            ["fitted", "residual", "leverage", "cooks_d", "std_residual"]
        );
        // pingouin
        let (k, _) = rename(r#"[{"T":2.1,"p-val":0.04,"p-corr":0.08}]"#, "{}");
        assert_eq!(k, ["statistic", "p_value", "p_adj"]);
        // A prediction: the interval bounds the forecast.
        let (k, _) = rename(
            r#"[{"ds":"2024-01-01","yhat":1,"mean_ci_lower":0,"mean_ci_upper":2}]"#,
            "{}",
        );
        assert_eq!(k, ["ds", "yhat", "yhat_lower", "yhat_upper"]);
    }

    #[test]
    fn interval_lists_are_split() {
        // pingouin's CI95% LIST: the bounds, and the level from the name.
        let rows: Vec<Row> =
            serde_json::from_str(r#"[{"Contrast":"g","T":2.1,"p-unc":0.04,"CI95%":[0.1,0.9]}]"#)
                .unwrap();
        let mut renamed = Vec::new();
        let out = normalize(&rows, &Row::new(), &mut renamed).unwrap();
        assert_eq!(out[0]["conf_low"], 0.1);
        assert_eq!(out[0]["conf_high"], 0.9);
        assert_eq!(out[0]["conf_level"], 0.95);
        assert!(renamed.contains(&("CI95%".into(), "conf_low".into())));
        // statsmodels conf_int() as a STRUCT; next to yhat it bounds the forecast.
        let (k, _) = rename(
            r#"[{"term":"x","coef":1,"conf_int":{"0":0.5,"1":1.5}}]"#,
            "{}",
        );
        assert_eq!(k, ["term", "estimate", "conf_low", "conf_high"]);
        let (k, _) = rename(r#"[{"ds":1,"yhat":1,"ci":{"lower":0,"upper":2}}]"#, "{}");
        assert_eq!(k, ["ds", "yhat", "yhat_lower", "yhat_upper"]);
        // Bounds already present, or not pairs: left alone.
        let (k, _) = rename(
            r#"[{"term":"x","conf_low":0,"conf_high":1,"ci":[0,1]}]"#,
            "{}",
        );
        assert_eq!(k, ["term", "conf_low", "conf_high", "ci"]);
        let (k, _) = rename(r#"[{"term":"x","ci":[0,1,2]}]"#, "{}");
        assert_eq!(k, ["term", "ci"]);
    }

    #[test]
    fn levels_read_as_fractions() {
        let rows: Vec<Row> = serde_json::from_str(
            r#"[{"yhat":1,"level":95},{"yhat":1,"level":0.8},{"conf_level":"90"}]"#,
        )
        .unwrap();
        let out = normalize(&rows, &Row::new(), &mut Vec::new()).unwrap();
        assert_eq!(out[0]["level"], 0.95);
        assert_eq!(out[1]["level"], 0.8);
        assert_eq!(out[2]["conf_level"], 0.9);
    }

    /// #1444: interval columns per level, and quantile columns.
    #[test]
    fn interval_columns_by_level_are_melted() {
        let rows: Vec<Row> = serde_json::from_str(
            r#"[{"ds":1,"y":10,"yhat":10,"lo_80":8,"hi_80":12,"lo_95":7,"hi_95":13}]"#,
        )
        .unwrap();
        let mut renamed = Vec::new();
        // as the SQL macro calls it: every option there, NULL
        let null: Row = [("bands".to_string(), J::Null)].into_iter().collect();
        let out = melt_levels(&rows, &null, &mut renamed).unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0]["level"], 95.0);
        assert_eq!(
            (out[0]["yhat_lower"].as_f64(), out[0]["yhat_upper"].as_f64()),
            (Some(7.0), Some(13.0))
        );
        assert_eq!(out[1]["level"], 80.0);
        assert!(out[0].get("lo_80").is_none() && out[0]["yhat"] == 10);
        // quantiles: symmetric pairs, the median as the line
        let rows: Vec<Row> =
            serde_json::from_str(r#"[{"ds":1,"q0.05":5,"q0.1":6,"q0.5":9,"q0.9":12,"q0.95":13}]"#)
                .unwrap();
        let out = melt_levels(&rows, &Row::new(), &mut Vec::new()).unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(
            (out[0]["level"].as_f64(), out[0]["yhat"].as_f64()),
            (Some(90.0), Some(9.0))
        );
        assert_eq!(
            (out[1]["level"].as_f64(), out[1]["yhat_lower"].as_f64()),
            (Some(80.0), Some(6.0))
        );
        // percent-style names, and a table already in the long form is left alone
        assert!(quantile_of("q95") == Some(0.95) && quantile_of("q_0_05") == Some(0.05));
        let long: Vec<Row> = serde_json::from_str(
            r#"[{"yhat":1,"yhat_lower":0,"yhat_upper":2,"level":95,"lo_80":0}]"#,
        )
        .unwrap();
        assert!(melt_levels(&long, &Row::new(), &mut Vec::new()).is_none());
        // #1450: explicit pairs, a level given or read from the name
        let rows: Vec<Row> =
            serde_json::from_str(r#"[{"ds":1,"yhat":9,"p10":6,"p90":12,"low_95":5,"high_95":13}]"#)
                .unwrap();
        let o: Row =
            serde_json::from_str(r#"{"bands":[["p10","p90",80],["low_95","high_95"]]}"#).unwrap();
        let out = melt_levels(&rows, &o, &mut Vec::new()).unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(
            (out[0]["level"].as_f64(), out[0]["yhat_lower"].as_f64()),
            (Some(95.0), Some(5.0))
        );
        assert_eq!(
            (out[1]["level"].as_f64(), out[1]["yhat_upper"].as_f64()),
            (Some(80.0), Some(12.0))
        );
        let bad: Row = serde_json::from_str(r#"{"bands":[["nope","p90"]]}"#).unwrap();
        assert!(melt_levels(&rows, &bad, &mut Vec::new()).is_none());
    }

    #[test]
    fn statsforecast_wide_is_melted() {
        let rows: Vec<Row> = serde_json::from_str(
            r#"[{"unique_id":"A","ds":"2024-01-01","AutoARIMA":10,"AutoARIMA-lo-80":8,"AutoARIMA-hi-80":12,
                 "AutoARIMA-lo-95":7,"AutoARIMA-hi-95":13,"AutoETS":11,"AutoETS-lo-95":9,"AutoETS-hi-95":14}]"#,
        )
        .unwrap();
        let mut renamed = Vec::new();
        let out = normalize(&rows, &Row::new(), &mut renamed).unwrap();
        assert_eq!(out.len(), 3, "{out:?}");
        let keys: Vec<&String> = out[0].keys().collect();
        assert_eq!(
            keys,
            [
                "id",
                "ds",
                "model_id",
                "yhat",
                "yhat_lower",
                "yhat_upper",
                "level"
            ]
        );
        assert_eq!(out[0]["model_id"], "AutoARIMA");
        assert_eq!(out[0]["level"], 0.8);
        assert_eq!(out[1]["yhat_lower"], 7);
        assert_eq!(out[2]["model_id"], "AutoETS");
        assert_eq!(out[2]["yhat"], 11);
        assert!(renamed.contains(&("AutoARIMA".into(), "yhat".into())));
        // A table with yhat already, or bands without a model column: kept.
        let (k, _) = rename(r#"[{"yhat":1,"m-lo-95":0,"m-hi-95":2}]"#, "{}");
        assert_eq!(k, ["yhat", "m-lo-95", "m-hi-95"]);
        let (k, _) = rename(r#"[{"ds":1,"m-lo-95":0,"m-hi-95":2}]"#, "{}");
        assert_eq!(k, ["ds", "m-lo-95", "m-hi-95"]);
    }

    #[test]
    fn keeps_what_it_must() {
        // The contract name already present wins; the alias stays as it is.
        let (k, r) = rename(r#"[{"term":"a","estimate":1,"coef":2}]"#, "{}");
        assert_eq!(k, ["term", "estimate", "coef"]);
        assert!(r.is_empty());
        // Two aliases of one column: the first is read.
        let (k, _) = rename(r#"[{"t":1,"z":2}]"#, "{}");
        assert_eq!(k, ["statistic", "z"]);
        // A column an option names is not renamed.
        let (k, _) = rename(r#"[{"Fitted":1,"yhat":1}]"#, r#"{"x":"Fitted"}"#);
        assert_eq!(k, ["Fitted", "yhat"]);
        // Other columns keep their spelling.
        let (k, _) = rename(r#"[{"Price":1,"yhat":1}]"#, "{}");
        assert_eq!(k, ["Price", "yhat"]);
    }

    #[test]
    fn suggests_near_misses() {
        assert_eq!(near("estimate", &["term", "estimat"]), Some("estimat"));
        assert_eq!(
            near("estimate", &["term", "estimate_1"]),
            Some("estimate_1")
        );
        assert_eq!(near("p_value", &["p_values", "x"]), Some("p_values"));
        assert_eq!(near("estimate", &["coeff"]), Some("coeff"));
        assert_eq!(near("estimate", &["term", "beta"]), None);
        // A contract column is not a misspelling of another.
        assert_eq!(near("fitted", &["residual"]), None);
        // Short names are not guessed at.
        assert_eq!(near("x", &["a"]), None);
    }
}
