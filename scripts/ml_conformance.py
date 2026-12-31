#!/usr/bin/env python3
"""Conformance harness: results of the machine-learning extensions → our plots.

anofox_ml and anofox_similarity do not tag their functions, and anofox_ml's
aggregates return a STRUCT or a LIST of them. `src/contract/adapt.rs` reads
those by their column names, so they plot without reshaping; an upstream
rename fails here. anofox_tabfm tags its `*_by` macros `anofox.contract`.

Per producer in `DIRECT`:
  auto      `anofox_plot(t)` on the output as it comes
  specific  the schema's macro on the same table
  nested    `anofox_plot(t)` on the aggregate's value in one column (ml only)
Per recipe in `RESHAPED` (outputs that need a rename or a pivot): the macro.
Every call must return an SVG that holds the expected texts, with no SQL error
and no render warning. A tagged anofox_tabfm producer without a case fails.

    python3 scripts/ml_conformance.py \\
        --duckdb ./duckdb --ext ./anofox_visualization.duckdb_extension --out /tmp/ml-viz

The DuckDB CLI must be able to LOAD anofox_ml, anofox_similarity and
anofox_tabfm (`INSTALL … FROM community`). No model is downloaded.
"""

from __future__ import annotations

import os
import sys

from conformance_lib import check, ext_path, parser, run_all, run_duckdb, svg_names, write_montage

EXTENSIONS = ["anofox_ml", "anofox_similarity", "anofox_tabfm"]

SETUP = {
    "anofox_ml": """
CREATE TABLE d AS
SELECT i AS id, 'all' AS g, sin(i * 1.3) * 2 AS x1, cos(i * 0.7) AS x2, 3 * x1 - x2 + 0.4 * sin(i * 7.1) AS y,
       (x1 + 0.6 * sin(i * 5.3) > 0)::INT::DOUBLE AS c, i % 2 = 0 AS train, i // 100 AS week
FROM range(300) t(i);
CREATE TABLE reg AS SELECT ml_fit_agg('GradientBoostingRegressor', y, [x1, x2]) AS m FROM d WHERE train;
CREATE TABLE cls AS SELECT ml_fit_agg('RandomForestClassifier', c, [x1, x2]) AS m FROM d WHERE train;
-- three groups of customers and one (100) far from all of them
CREATE TABLE customers AS
SELECT i AS id, 'all' AS g, 4 * (i % 3 = 1)::INT + sin(i * 1.3) * cos(i * 0.37) * 1.6 + 9 * (i = 100)::INT AS orders,
       5 * (i % 3 = 2)::INT + cos(i * 0.7) * sin(i * 2.9) * 1.6 + 7 * (i = 100)::INT AS basket, sin(i * 2.1) * 0.5 AS returns
FROM range(1, 211) t(i);
CREATE TABLE p AS FROM ml_fit_transform_by('customers', g, id, [orders, basket, returns], 'Pca');
""",
    "anofox_similarity": """
CREATE TABLE per_request AS SELECT 'm' || (i % 8) AS maker, (i % 3 = 0)::INT::DOUBLE AS hit, (i % 5) * (i % 8) / 40.0 AS regret
FROM range(80) t(i);
CREATE TABLE results AS SELECT 'q' || q AS query_id, 'c' || c AS candidate_id, 1 - abs(sin(q * 3 + c)) * 0.6 AS coverage
FROM range(5) a(q), range(8) b(c);
CREATE TABLE gold AS SELECT query_id, candidate_id, least(1, coverage + 0.05 * sin(rowid)) AS true_coverage FROM results;
""",
    "anofox_tabfm": """
CREATE TABLE p AS
SELECT i AS id, 'all' AS g, CASE WHEN sin(i * 1.3) + 0.5 * sin(i * 3.1) > 0 THEN 'yes' ELSE 'no' END AS a,
       CASE WHEN sin(i * 1.3) > 0 THEN 'yes' ELSE 'no' END AS pr, (1 + sin(i * 1.3)) / 2 AS yes,
       MAP {'yes': yes, 'no': 1 - yes} AS pb, 10 + sin(i * 1.3) * 3 AS y, y + cos(i * 2.2) AS yh
FROM range(200) t(i);
""",
}

HELD_OUT = "FROM d, cls WHERE NOT train"
PROBA = "ml_predict_proba(m, [x1, x2])[2]"

# (extension, producer, schema, call, texts the SVG must hold). An anofox_ml
# aggregate is the call and its FROM; the others are a table.
DIRECT = [
    ("anofox_ml", "ml_learning_curve_agg", "prediction",
     ("ml_learning_curve_agg('RandomForestRegressor', y, [x1, x2])", "FROM d"), ["training rows", "score", "train", "test"]),
    ("anofox_ml", "ml_validation_curve_agg", "prediction",
     ("""ml_validation_curve_agg('DecisionTreeRegressor', y, [x1, x2], '{"seed": 1}', '{"param_grid": {"max_depth": [1, 2, 3, 5, 8]}}')""",
      "FROM d"), ["max_depth", "score", "train", "test"]),
    ("anofox_ml", "ml_permutation_importance_agg", "terms",
     ("ml_permutation_importance_agg(m, y, [x1, x2])", "FROM d, reg WHERE NOT train"), ["feature 1", "feature 2", "drop in score"]),
    ("anofox_ml", "ml_roc_curve", "curve", (f"ml_roc_curve(c, {PROBA})", HELD_OUT), ["AUC"]),
    ("anofox_ml", "ml_precision_recall_curve", "curve", (f"ml_precision_recall_curve(c, {PROBA})", HELD_OUT), ["recall", "precision"]),
    ("anofox_ml", "ml_confusion_matrix", "matrix", ("ml_confusion_matrix(c, ml_predict(m, [x1, x2]))", HELD_OUT),
     ["predicted", "actual"]),
    ("anofox_ml", "ml_classification_report", "matrix", ("ml_classification_report(c, ml_predict(m, [x1, x2]))", HELD_OUT),
     ["precision", "recall", "f1"]),
    ("anofox_ml", "ml_fit_transform_by", "embedding", "ml_fit_transform_by('customers', g, id, [orders, basket, returns], 'TSne')",
     ["component 1", "component 2"]),
    ("anofox_ml", "ml_cluster_by", "embedding", """ml_cluster_by('p', g, id, [orders, basket, returns], 'KMeans', '{"n_clusters": 3}')""",
     ["component 1", "cluster"]),
    ("anofox_ml", "ml_cluster_by_noise", "embedding",
     """ml_cluster_by('p', g, id, [orders, basket, returns], 'Dbscan', '{"eps": 1.0, "min_samples": 5}')""", ["noise"]),
    ("anofox_ml", "ml_outlier_score_by", "embedding", "ml_outlier_score_by('p', g, id, [orders, basket, returns], 'IsolationForest')",
     [">100</text>", "outlier score", "the 3 most unusual", "lower = more unusual"]),
    ("anofox_similarity", "bootstrap_ci", "summary", "bootstrap_ci('per_request', 'maker', metrics := ['hit', 'regret'])",
     ["hit", "regret"]),
    ("anofox_tabfm", "tabfm_roc_curve_by", "curve", "tabfm_roc_curve_by('p', g, a, pb, 'yes')", ["AUC"]),
    ("anofox_tabfm", "tabfm_calibration_curve_by", "curve", "tabfm_calibration_curve_by('p', g, a, pb, 'yes')", []),
    ("anofox_tabfm", "tabfm_confusion_matrix_by", "matrix", "tabfm_confusion_matrix_by('p', g, a, pr)", ["yes", "no"]),
    ("anofox_tabfm", "tabfm_augment_by", "obs", "tabfm_augment_by('p', g, y, yh, id)", []),
    ("anofox_tabfm", "tabfm_regression_metrics_by", "summary", "tabfm_regression_metrics_by('p', g, y, yh)", ["RMSE"]),
    ("anofox_tabfm", "tabfm_classification_metrics_by", "summary", "tabfm_classification_metrics_by('p', g, a, pr, pb)",
     ["accuracy"]),
]

# (extension, case, SQL): the reshapes of the skill's ml reference.
RESHAPED = [
    ("anofox_ml", "cross_val_predict", """SELECT anofox_plot_diagnostics(o)
FROM (SELECT id AS row_id, prediction AS fitted, y - prediction AS residual
      FROM ml_cross_val_predict_by('d', g, id, y, [x1, x2], 'RandomForestRegressor')) o"""),
    ("anofox_ml", "domain_classifier_drift", """SELECT anofox_plot_checks(k)
FROM (SELECT 'drift (AUC)' AS check_name, chunk AS identifier, auc AS value, threshold AS upper_threshold,
             CASE WHEN drifted THEN 'fail' ELSE 'pass' END AS status
      FROM ml_domain_classifier_drift_by('d', week, id, [x1, x2], 0)) k"""),
    ("anofox_ml", "staged_predict", """SELECT anofox_plot_prediction(e, x_label := 'boosting stage', y_label := 'RMSE')
FROM (SELECT k AS x, sqrt(avg((y - p[k]) ** 2)) AS yhat
      FROM (SELECT y, ml_staged_predict(m, [x1, x2]) AS p FROM d, reg WHERE NOT train), range(1, 101) r(k) GROUP BY k) e"""),
    ("anofox_similarity", "eval_ranking", """SELECT anofox_plot_prediction(e, x := 'k', y_label := 'score')
FROM (UNPIVOT (SELECT k, top_k_accuracy, recall_at_k, mrr FROM eval_ranking('results', 'gold', k := [1, 2, 3, 5]))
      ON top_k_accuracy, recall_at_k, mrr INTO NAME model_id VALUE yhat) e"""),
]


def cases() -> list[dict]:
    out = []

    def add(ext, name, which, sql, expect=()):
        out.append({"ext": ext, "name": name, "which": which, "sql": sql, "expect": list(expect)})

    for ext, name, schema, call, expect in DIRECT:
        if isinstance(call, tuple):
            value, source = call
            table = f"(SELECT unnest({value}, recursive := true) {source})"
            add(ext, name, "nested", f"SELECT anofox_plot(t) FROM (SELECT {value} AS result {source}) t", expect)
        else:
            table = call
        add(ext, name, "auto", f"SELECT anofox_plot(t) FROM {table} t", expect)
        add(ext, name, "specific", f"SELECT anofox_plot_{schema}(t) FROM {table} t", expect)
    for ext, name, sql in RESHAPED:
        # a model without leverage: the fourth panel is the fit itself
        add(ext, name, "reshaped", sql, ["Observed vs fitted"] if name == "cross_val_predict" else [])
    return out


def main() -> int:
    a = parser(__doc__, "ml-viz").parse_args()
    ext = ext_path(a.ext)
    if ext is None:
        return 2
    os.makedirs(a.out, exist_ok=True)

    def q(name: str, sql: str, mode: str = "-list", setup: bool = True) -> tuple[bool, str]:
        return run_duckdb(a.duckdb, f"LOAD {name}; LOAD '{ext}';\n{SETUP[name] if setup else ''}\n{sql};", mode)

    missing = []
    for name in EXTENSIONS:
        ok, out = q(name, f"SELECT extension_version FROM duckdb_extensions() WHERE extension_name = '{name}'", setup=False)
        print(f"{name}={out.strip()[:300]}")
        if not ok:
            print(f"FAIL: cannot LOAD {name} and the visualization extension")
            return 1
        ok, out = q(name, "SELECT DISTINCT function_name FROM duckdb_functions() WHERE tags['anofox.contract'] = '1' "
                          "AND function_name NOT LIKE 'anofox_plot%'", setup=False)
        # anofox_tabfm registers each macro under an `anofox_` alias too
        missing += sorted({f.removeprefix("anofox_") for f in out.split()} - {d[1] for d in DIRECT})

    def one(c):
        ok, out = q(c["ext"], c["sql"], "-json")
        status, svgs, msg = check(ok, out, no_data=True)
        gone = [t for t in c["expect"] if not any(t in s for s in svgs)]
        if status == "OK" and gone:
            status, msg = "FAIL", f"not in the SVG: {', '.join(gone)}"
        return c, (status, svgs, msg)

    runs = [c for c in cases() if not a.only or a.only in f"{c['name']}.{c['which']}"]
    results = run_all(runs, one, a.jobs, a.out)
    for key, status, msg, _, _ in results:
        print(f"{status:4s} {key:48s} {msg}")
    for m in missing:
        print(f"MISS {m}: tagged anofox.contract, no case in the harness")
    good = sum(r[1] == "OK" for r in results)
    print(f"\n{good}/{len(results)} plot calls OK, {len(missing)} producers without a case")
    if not a.no_montage:
        write_montage(a.out, svg_names(results), lambda n: n.endswith((".auto", ".reshaped")), cols=4)
    return 0 if results and good == len(results) and not missing else 1


if __name__ == "__main__":
    sys.exit(main())
