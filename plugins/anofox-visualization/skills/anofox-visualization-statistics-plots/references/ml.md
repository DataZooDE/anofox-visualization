# Machine learning (anofox_ml, anofox_tabfm, anofox_decide, anofox_similarity)

**Draw as they come**, `anofox_plot(t)`:

- anofox_ml: `ml_learning_curve_agg`, `ml_validation_curve_agg`, `ml_permutation_importance_agg`, `ml_roc_curve`, `ml_precision_recall_curve`, `ml_confusion_matrix`, `ml_classification_report`. They are aggregates: select one in a subquery, no `unnest`.
- anofox_similarity: `bootstrap_ci`.
- anofox_tabfm: `tabfm_roc_curve_by`, `tabfm_calibration_curve_by` (probability column: `MAP(VARCHAR, DOUBLE)`), `tabfm_confusion_matrix_by`, `tabfm_augment_by`, `tabfm_regression_metrics_by`, `tabfm_classification_metrics_by`.
- anofox_decide: `decide_roc_curve_by`, `decide_calibration_curve_by`, `decide_metrics_by`.

**Maps of cases** (PCA, t-SNE, clusters, outliers) are `anofox_plot_embedding`. `ml_fit_transform_by`, `ml_cluster_by` and `ml_outlier_score_by` each return the source table plus one column (`features` LIST, `cluster`, `outlier_score`); chain them and pass the result whole. The macro takes the position from `features`, colours by cluster or score, and names the `label_top := 3` most unusual cases by `label := 'col'`; it knows each score's direction. `color := 'col'` colours by any other column, `dims := [1, 3]` picks components, `facet := 'col'` makes panels.

Score on held-out rows. `SELECT kind FROM ml_estimators()` lists the estimators.

```sql
LOAD anofox_ml;
CREATE TABLE d AS
SELECT i AS id, 'all' AS g, sin(i * 1.3) * 2 AS x1, cos(i * 0.7) AS x2, 3 * x1 - x2 + 0.4 * sin(i * 7.1) AS y,
       (x1 + 0.6 * sin(i * 5.3) > 0)::INT::DOUBLE AS c, i % 2 = 0 AS train, i // 100 AS week
FROM range(300) t(i);
CREATE TABLE reg AS SELECT ml_fit_agg('RandomForestRegressor', y, [x1, x2]) AS m FROM d WHERE train;
CREATE TABLE cls AS SELECT ml_fit_agg('RandomForestClassifier', c, [x1, x2]) AS m FROM d WHERE train;

SELECT anofox_plot(t) FROM (SELECT ml_learning_curve_agg('RandomForestRegressor', y, [x1, x2]) FROM d) t;
SELECT anofox_plot(t) FROM (SELECT ml_roc_curve(c, ml_predict_proba(m, [x1, x2])[2]) FROM d, cls WHERE NOT train) t;
SELECT anofox_plot(t) FROM (SELECT ml_confusion_matrix(c, ml_predict(m, [x1, x2])) FROM d, cls WHERE NOT train) t;

-- importance knows a feature by its position only: a `term` column names it
SELECT anofox_plot(t)
FROM (SELECT ['x1', 'x2'][feature] AS term, *
      FROM (SELECT unnest(ml_permutation_importance_agg(m, y, [x1, x2]), recursive := true)
            FROM d, reg WHERE NOT train)) t;

-- residuals of out-of-fold predictions; anofox_plot_obs(o, kind := 'observed') is actual against predicted alone
SELECT anofox_plot_diagnostics(o)
FROM (SELECT id AS row_id, prediction AS fitted, y - prediction AS residual
      FROM ml_cross_val_predict_by('d', g, id, y, [x1, x2], 'RandomForestRegressor')) o;

-- a map of the cases: project, then cluster (or ml_outlier_score_by) the projected table
CREATE TABLE p AS FROM ml_fit_transform_by('d', g, id, [x1, x2, y], 'Pca');  -- or 'TSne', 'Isomap', 'Mds'
SELECT anofox_plot_embedding(p, color := 'week') FROM p;
SELECT anofox_plot_embedding(t) FROM ml_cluster_by('p', g, id, [x1, x2, y], 'KMeans', '{"n_clusters": 3}') t;
SELECT anofox_plot_embedding(t, label := 'id', label_top := 5) FROM ml_outlier_score_by('p', g, id, [x1, x2, y], 'IsolationForest') t;

-- drift per chunk against its limit
SELECT anofox_plot_checks(k)
FROM (SELECT 'drift (AUC)' AS check_name, chunk AS identifier, auc AS value, threshold AS upper_threshold,
             CASE WHEN drifted THEN 'fail' ELSE 'pass' END AS status
      FROM ml_domain_classifier_drift_by('d', week, id, [x1, x2], 0)) k;
```

More outputs to reshape:

| Output | Columns to build | Macro |
|---|---|---|
| `ml_staged_predict` | stage AS x, the test error AS yhat | `prediction` |
| `ml_permutation_test_agg` | none | `tests` |
| `ml_cluster_by`, `ml_outlier_score_by` without a projection | none; `x := 'x1', y := 'x2'` | `embedding` |
| similarity `eval_ranking` | k, UNPIVOT the scores → model_id, yhat; `x := 'k'` | `prediction` |

**Decide's option probabilities** are a MAP; unnest it one level in:

```sql
CREATE TABLE answers AS SELECT * FROM (VALUES
  ('q1', MAP {'yes': 0.7, 'no': 0.3}), ('q2', MAP {'yes': 0.4, 'no': 0.6})) t(question_id, distribution);
SELECT anofox_plot_distribution(d)
FROM (SELECT t.question_id AS id, u.e.key AS option, u.e.value AS probability
      FROM answers t, unnest(map_entries(t.distribution)) AS u(e)) d;
```
