//! Outputs that carry no contract schema but have a fixed column signature,
//! read as the schema that draws them (#1631): anofox_ml's
//! `ml_learning_curve_agg` / `ml_validation_curve_agg` → `prediction`,
//! `ml_permutation_importance_agg` → `terms`, `ml_roc_curve` /
//! `ml_precision_recall_curve` → `curve`, `ml_confusion_matrix` /
//! `ml_classification_report` → `matrix`, and
//! anofox_similarity's `bootstrap_ci` → `summary`; anofox_tabular's
//! `profile_table` → `matrix` and `diff_joindiff` / `diff_hashdiff` →
//! `summary`. The nested form (the
//! aggregate's STRUCT or LIST in one column) and the unnested one both work.
//! Options the caller gives win over the defaults set here.

use super::{flatten, Row};
use serde_json::Value as J;

/// Rows of a contract schema, the plot that draws them and its options.
pub(super) struct Adapted {
    pub(super) plot: &'static str,
    pub(super) rows: Vec<Row>,
    pub(super) options: Row,
}

/// Read `rows` for `plot` (`"auto"`, or the plot the output maps to); `None`
/// when they are no output known here.
pub(super) fn read(plot: &str, rows: &[Row], options: &Row) -> Option<Adapted> {
    let mut found = signature(rows).or_else(|| signature(&flatten(rows)?))?;
    if plot != "auto" && plot != found.plot {
        return None;
    }
    for (k, v) in options {
        if !v.is_null() {
            found.options.insert(k.clone(), v.clone());
        }
    }
    Some(found)
}

/// A row that already carries the contract's own column is left alone.
fn signature(rows: &[Row]) -> Option<Adapted> {
    let first = rows.first()?;
    let has = |keys: &[&str]| keys.iter().all(|k| first.contains_key(*k));
    if has(&["train_score", "test_score"]) && (has(&["train_size"]) || has(&["params"])) {
        score_curve(rows)
    } else if !has(&["estimate"])
        && has(&["importance_mean"])
        && (has(&["feature"]) || has(&["term"]))
    {
        importance(rows)
    } else if !has(&["curve_type"]) && has(&["fpr", "tpr"]) {
        curve(rows, "roc", ("fpr", "tpr"))
    } else if !has(&["curve_type"])
        && !has(&["label"])
        && has(&["threshold", "precision", "recall"])
    {
        curve(rows, "pr", ("recall", "precision"))
    } else if has(&["labels", "matrix"]) {
        confusion(rows)
    } else if !has(&["value"]) && has(&["label", "precision", "recall", "f1"]) {
        report(rows)
    } else if !has(&["value"]) && has(&["metric", "estimate", "lo", "hi"]) {
        intervals(rows)
    } else if !has(&["value"]) && has(&["column_name", "null_rate", "distinct_rate"]) {
        profile(rows)
    } else if !has(&["value"]) && has(&["diff_type", "changed_columns"]) {
        diff(rows)
    } else {
        None
    }
}

fn num(r: &Row, k: &str) -> Option<f64> {
    r.get(k).and_then(J::as_f64)
}

/// A row of `keys` and `values`. Out of line, like the helpers below: this
/// module ships in the browser bundle.
#[inline(never)]
fn row(keys: &[&str], values: Vec<J>) -> Row {
    keys.iter().map(|k| k.to_string()).zip(values).collect()
}

fn opt(v: Option<f64>) -> J {
    v.map_or(J::Null, J::from)
}

fn adapted(plot: &'static str, rows: Vec<Row>, options: &[(&str, &str)]) -> Option<Adapted> {
    let options = options
        .iter()
        .map(|(k, v)| (k.to_string(), J::from(*v)))
        .collect();
    Some(Adapted {
        plot,
        rows,
        options,
    })
}

/// The rows with some columns under the contract's names.
#[inline(never)]
fn renamed(rows: &[Row], names: &[(&str, &str)]) -> Vec<Row> {
    let mut out = rows.to_vec();
    for r in &mut out {
        for (from, to) in names {
            let v = r.remove(*from).unwrap_or(J::Null);
            r.insert(to.to_string(), v);
        }
    }
    out
}

/// Train and test score over the training size, or over the one parameter
/// that varies; the test score's band is ± one standard deviation.
fn score_curve(rows: &[Row]) -> Option<Adapted> {
    let (label, xs) = if rows[0].contains_key("train_size") {
        ("training rows".to_string(), column(rows, "train_size")?)
    } else {
        varying_param(rows)?
    };
    let mut order: Vec<usize> = (0..rows.len()).collect();
    order.sort_by(|&a, &b| xs[a].total_cmp(&xs[b]));
    let mut out = Vec::new();
    for series in ["test", "train"] {
        let score = format!("{series}_score");
        let std = format!("{score}_std");
        for &i in &order {
            let Some(y) = num(&rows[i], &score) else {
                continue;
            };
            let sd = num(&rows[i], &std);
            out.push(row(
                &["x", "model_id", "yhat", "yhat_lower", "yhat_upper"],
                vec![
                    xs[i].into(),
                    series.into(),
                    y.into(),
                    opt(sd.map(|s| y - s)),
                    opt(sd.map(|s| y + s)),
                ],
            ));
        }
    }
    adapted(
        "prediction",
        out,
        &[("band", "test"), ("x_label", &label), ("y_label", "score")],
    )
}

/// A column's numbers; `None` when one is missing.
fn column(rows: &[Row], k: &str) -> Option<Vec<f64>> {
    rows.iter().map(|r| num(r, k)).collect()
}

/// The parameter of `params` (JSON text or an object) whose value differs
/// between the rows, with its values: exactly one, and numeric.
fn varying_param(rows: &[Row]) -> Option<(String, Vec<f64>)> {
    let mut parsed: Vec<Row> = Vec::new();
    for r in rows {
        let v = match r.get("params")? {
            J::String(s) => serde_json::from_str::<J>(s).ok()?,
            v => v.clone(),
        };
        parsed.push(v.as_object()?.clone());
    }
    let mut varying = parsed[0]
        .keys()
        .filter(|k| parsed.iter().any(|p| p.get(*k) != parsed[0].get(*k)));
    let name = varying.next()?.clone();
    if varying.next().is_some() {
        return None;
    }
    let xs = column(&parsed, &name)?;
    Some((name, xs))
}

/// Permutation importance, the most important feature first; the interval is
/// ± two standard deviations of the shuffles. `term` names a feature, else
/// its position in the feature list.
fn importance(rows: &[Row]) -> Option<Adapted> {
    let mut out = Vec::new();
    for r in rows {
        let m = num(r, "importance_mean");
        let sd = num(r, "importance_std");
        let term = match r.get("term").or_else(|| r.get("feature"))? {
            J::String(s) => s.clone(),
            n => format!("feature {n}"),
        };
        let mut o = row(
            &["term", "estimate", "conf_low", "conf_high"],
            vec![
                term.into(),
                opt(m),
                opt(m.zip(sd).map(|(m, s)| m - 2.0 * s)),
                opt(m.zip(sd).map(|(m, s)| m + 2.0 * s)),
            ],
        );
        if let Some(id) = r.get("model_id") {
            o.insert("model_id".into(), id.clone());
        }
        out.push(o);
    }
    let mean = |r: &Row| num(r, "estimate").unwrap_or(f64::NEG_INFINITY);
    out.sort_by(|a, b| mean(b).total_cmp(&mean(a)));
    // this order stays: "feature 9" may matter more than "feature 1"
    for (i, r) in out.iter_mut().enumerate() {
        r.insert("row_order".into(), i.into());
    }
    adapted(
        "terms",
        out,
        &[("x_label", "drop in score when shuffled (± 2 SD)")],
    )
}

fn curve(rows: &[Row], kind: &str, (x, y): (&str, &str)) -> Option<Adapted> {
    let mut out = renamed(rows, &[(x, "x"), (y, "y")]);
    for r in &mut out {
        r.insert("curve_type".into(), kind.into());
    }
    adapted("curve", out, &[])
}

const CELL: &[&str] = &["row", "col", "value"];

/// `{labels, matrix}`: rows are the actual classes, columns the predicted.
/// Several matrices need a plot each, so only one is read.
fn confusion(rows: &[Row]) -> Option<Adapted> {
    let [r] = rows else { return None };
    let labels = r.get("labels")?.as_array()?;
    let mut out = Vec::new();
    for (actual, line) in labels.iter().zip(r.get("matrix")?.as_array()?) {
        for (predicted, v) in labels.iter().zip(line.as_array()?) {
            out.push(row(
                CELL,
                vec![actual.clone(), predicted.clone(), v.clone()],
            ));
        }
    }
    adapted(
        "matrix",
        out,
        &[("x_label", "predicted"), ("y_label", "actual")],
    )
}

/// Cells on a 0–1 scale.
fn rates(cells: Vec<Row>) -> Option<Adapted> {
    let mut a = adapted("matrix", cells, &[])?;
    a.options
        .insert("domain".into(), J::Array(vec![0.into(), 1.into()]));
    Some(a)
}

fn report(rows: &[Row]) -> Option<Adapted> {
    let mut out = Vec::new();
    for r in rows {
        for metric in ["precision", "recall", "f1"] {
            out.push(row(
                CELL,
                vec![
                    r.get("label")?.clone(),
                    metric.into(),
                    r.get(metric)?.clone(),
                ],
            ));
        }
    }
    rates(out)
}

fn intervals(rows: &[Row]) -> Option<Adapted> {
    let names = [
        ("estimate", "value"),
        ("lo", "conf_low"),
        ("hi", "conf_high"),
    ];
    adapted("summary", renamed(rows, &names), &[])
}

/// Column × share of missing and of distinct values.
fn profile(rows: &[Row]) -> Option<Adapted> {
    let mut out = Vec::new();
    for r in rows {
        for (name, k) in [("missing", "null_rate"), ("distinct", "distinct_rate")] {
            out.push(row(
                CELL,
                vec![
                    r.get("column_name")?.clone(),
                    name.into(),
                    r.get(k)?.clone(),
                ],
            ));
        }
    }
    rates(out)
}

/// How many rows were added and removed, and changed per column.
fn diff(rows: &[Row]) -> Option<Adapted> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    let mut add = |what: String| match counts.iter_mut().find(|c| c.0 == what) {
        Some(c) => c.1 += 1,
        None => counts.push((what, 1)),
    };
    for r in rows {
        let columns = r.get("changed_columns").and_then(J::as_array);
        match columns.filter(|c| !c.is_empty()) {
            Some(c) => c
                .iter()
                .filter_map(J::as_str)
                .for_each(|c| add(format!("{c} changed"))),
            None => add(format!("row {}", r.get("diff_type")?.as_str()?)),
        }
    }
    let out = counts
        .into_iter()
        .map(|(what, n)| {
            row(
                &["model_id", "metric", "value"],
                vec![what.into(), "rows".into(), n.into()],
            )
        })
        .collect();
    adapted("summary", out, &[("baseline", "zero")])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn object(v: J) -> Row {
        serde_json::from_value(v).unwrap()
    }

    fn rows(v: J) -> Vec<Row> {
        serde_json::from_value(v).unwrap()
    }

    fn auto(v: J) -> Option<Adapted> {
        read("auto", &rows(v), &Row::new())
    }

    #[test]
    fn a_learning_curve_is_two_series_with_a_band() {
        let a = auto(json!([
            {"train_size": 200, "train_score": 0.9, "train_score_std": 0.01, "test_score": 0.8, "test_score_std": 0.1},
            {"train_size": 50, "train_score": 0.95, "train_score_std": 0.01, "test_score": 0.6, "test_score_std": 0.2}
        ]))
        .unwrap();
        assert_eq!((a.plot, a.rows.len()), ("prediction", 4));
        assert_eq!(a.rows[0]["x"], json!(50.0), "sorted by size");
        assert_eq!(a.rows[0]["model_id"], json!("test"));
        assert!((a.rows[0]["yhat_lower"].as_f64().unwrap() - 0.4).abs() < 1e-9);
        assert_eq!(a.options["band"], json!("test"));
    }

    #[test]
    fn a_validation_curve_runs_over_the_parameter_that_varies() {
        let one = |d: f64, seed: i32| json!({"params": format!(r#"{{"max_depth": {d}, "seed": {seed}}}"#), "train_score": 1.0, "test_score": 0.5});
        let a = auto(json!([one(8.0, 1), one(1.0, 1)])).unwrap();
        assert_eq!(a.options["x_label"], json!("max_depth"));
        assert_eq!(a.rows[0]["x"], json!(1.0));
        assert!(
            auto(json!([one(8.0, 1), one(1.0, 2)])).is_none(),
            "two parameters vary: no single x"
        );
    }

    #[test]
    fn importance_is_sorted_and_named() {
        let a = auto(json!([
            {"feature": 1, "importance_mean": 0.1, "importance_std": 0.01},
            {"feature": 2, "importance_mean": 0.9, "importance_std": 0.1}
        ]))
        .unwrap();
        assert_eq!(a.plot, "terms");
        assert_eq!(a.rows[0]["term"], json!("feature 2"));
        assert!((a.rows[0]["conf_high"].as_f64().unwrap() - 1.1).abs() < 1e-9);
        let named = auto(json!([{"term": "price", "feature": 1, "importance_mean": 0.1, "importance_std": null}])).unwrap();
        assert_eq!(named.rows[0]["term"], json!("price"));
        assert_eq!(named.rows[0]["conf_low"], J::Null);
    }

    #[test]
    fn a_confusion_matrix_reads_nested_and_unnested() {
        let cm = json!({"labels": ["no", "yes"], "matrix": [[8.0, 2.0], [1.0, 9.0]]});
        for v in [json!([{"cm": cm}]), json!([cm])] {
            let a = auto(v).unwrap();
            assert_eq!((a.plot, a.rows.len()), ("matrix", 4));
            assert_eq!(
                a.rows[1],
                object(json!({"row": "no", "col": "yes", "value": 2.0}))
            );
            assert_eq!(a.options["y_label"], json!("actual"));
        }
    }

    #[test]
    fn a_profile_and_a_diff_plot_as_they_come() {
        let a = auto(json!([{"column_name": "amount", "null_rate": 0.1, "distinct_rate": 0.5}]))
            .unwrap();
        assert_eq!((a.plot, a.rows.len()), ("matrix", 2));
        assert_eq!(a.rows[0]["value"], json!(0.1));
        let a = auto(json!([
            {"diff_type": "changed", "id": 1, "changed_columns": ["amount", "note"]},
            {"diff_type": "changed", "id": 2, "changed_columns": ["amount"]},
            {"diff_type": "added", "id": 3, "changed_columns": null}
        ]))
        .unwrap();
        let counts: Vec<(&J, &J)> = a
            .rows
            .iter()
            .map(|r| (&r["model_id"], &r["value"]))
            .collect();
        assert_eq!(a.plot, "summary");
        assert_eq!(counts[0], (&json!("amount changed"), &json!(2)));
        assert_eq!(counts[2], (&json!("row added"), &json!(1)));
    }

    #[test]
    fn only_the_matching_plot_reads_them_and_the_callers_options_win() {
        let r = rows(
            json!([{"threshold": 0.5, "fpr": 0.0, "tpr": 0.4}, {"threshold": 0.1, "fpr": 1.0, "tpr": 1.0}]),
        );
        assert!(read("terms", &r, &Row::new()).is_none());
        assert_eq!(
            read("curve", &r, &Row::new()).unwrap().rows[0]["curve_type"],
            json!("roc")
        );
        let pr = auto(json!([{"threshold": 0.1, "precision": 0.5, "recall": 1.0}])).unwrap();
        assert_eq!(
            (&pr.rows[0]["curve_type"], &pr.rows[0]["x"]),
            (&json!("pr"), &json!(1.0))
        );
        let r =
            rows(json!([{"label": "a", "precision": 0.5, "recall": 1.0, "f1": 0.7, "support": 3}]));
        let a = read(
            "auto",
            &r,
            &object(json!({"domain": [0.5, 1], "title": null})),
        )
        .unwrap();
        assert_eq!(a.options["domain"], json!([0.5, 1]));
        assert!(!a.options.contains_key("title"));
        assert!(auto(json!([{"a": 1}])).is_none());
        assert!(auto(json!([])).is_none());
    }
}
