# Machine learning (anofox_ml, anofox_tabfm, anofox_decide, anofox_similarity)

**Draw as they come**, `anofox_plot(t)`: `tabfm_roc_curve_by`, `tabfm_calibration_curve_by` (probability column: `MAP(VARCHAR, DOUBLE)`), `tabfm_confusion_matrix_by`, `tabfm_augment_by`, `tabfm_regression_metrics_by`, `tabfm_classification_metrics_by`; `decide_roc_curve_by`, `decide_calibration_curve_by`, `decide_metrics_by`.

**anofox_ml labels nothing**, so reshape. Its aggregates return STRUCTs or LISTs of them: `unnest(…, recursive := true)` first. Score on held-out rows. `SELECT kind FROM ml_estimators()` lists the estimators.

```sql
LOAD anofox_ml;
CREATE TABLE d AS
SELECT i AS id, 'all' AS g, sin(i * 1.3) * 2 AS x1, cos(i * 0.7) AS x2, 3 * x1 - x2 + 0.4 * sin(i * 7.1) AS y,
       (x1 + 0.6 * sin(i * 5.3) > 0)::INT::DOUBLE AS c, i % 2 = 0 AS train, i // 100 AS week
FROM range(300) t(i);
CREATE TABLE reg AS SELECT ml_fit_agg('RandomForestRegressor', y, [x1, x2]) AS m FROM d WHERE train;
CREATE TABLE cls AS SELECT ml_fit_agg('RandomForestClassifier', c, [x1, x2]) AS m FROM d WHERE train;

-- learning curve; ml_validation_curve_agg is the same with (params->>'max_depth')::DOUBLE AS x
SELECT anofox_plot_prediction(p, band := 'test', x_label := 'training rows', y_label := 'score')
FROM (WITH l AS (SELECT unnest(ml_learning_curve_agg('RandomForestRegressor', y, [x1, x2]), recursive := true) FROM d)
      SELECT train_size AS x, 'test' AS model_id, test_score AS yhat,
             test_score - test_score_std AS yhat_lower, test_score + test_score_std AS yhat_upper FROM l
      UNION ALL BY NAME SELECT train_size AS x, 'train' AS model_id, train_score AS yhat FROM l) p;

-- feature importance: `feature` is the position in the list
SELECT anofox_plot_terms(t, x_label := 'drop in score when shuffled')
FROM (SELECT ['x1', 'x2'][feature] AS term, importance_mean AS estimate,
             importance_mean - 2 * importance_std AS conf_low, importance_mean + 2 * importance_std AS conf_high
      FROM (SELECT unnest(ml_permutation_importance_agg(m, y, [x1, x2]), recursive := true)
            FROM d, reg WHERE NOT train)) t;

SELECT anofox_plot_curve(r)
FROM (SELECT 'roc' AS curve_type, fpr AS x, tpr AS y
      FROM (SELECT unnest(ml_roc_curve(c, ml_predict_proba(m, [x1, x2])[2]), recursive := true)
            FROM d, cls WHERE NOT train)) r;

-- confusion matrix
SELECT anofox_plot_matrix(t, x_label := 'predicted', y_label := 'actual')
FROM (SELECT cm.labels[i] AS "row", cm.labels[j] AS col, cm.matrix[i][j] AS value
      FROM (SELECT ml_confusion_matrix(c, ml_predict(m, [x1, x2])) AS cm FROM d, cls WHERE NOT train),
           range(1, len(cm.labels) + 1) a(i), range(1, len(cm.labels) + 1) b(j)) t;

-- residuals of out-of-fold predictions
SELECT anofox_plot_obs(o)
FROM (SELECT id AS row_id, prediction AS fitted, y - prediction AS residual
      FROM ml_cross_val_predict_by('d', g, id, y, [x1, x2], 'RandomForestRegressor')) o;

-- drift per chunk against its limit
SELECT anofox_plot_checks(k)
FROM (SELECT 'drift (AUC)' AS check_name, chunk AS identifier, auc AS value, threshold AS upper_threshold,
             CASE WHEN drifted THEN 'fail' ELSE 'pass' END AS status
      FROM ml_domain_classifier_drift_by('d', week, id, [x1, x2], 0)) k;
```

More reshapes of the same kind:

| Output | Columns to build | Macro |
|---|---|---|
| `ml_classification_report` | `label AS "row"`, UNPIVOT precision, recall, f1 → col, value; `domain := [0, 1]` | `matrix` |
| `ml_staged_predict` | stage AS x, the test error AS yhat | `prediction` |
| `ml_permutation_test_agg` | none | `tests` |
| `ml_cluster_by`, `ml_fit_transform_by` (PCA, t-SNE), `ml_outlier_score_by` | none fits: a scatter with dashboard roles (`features[1]::XAXIS, features[2]::SCATTER, cluster::CATEGORY`) | – |
| similarity `bootstrap_ci` | metric, `estimate AS value`, `lo AS conf_low`, `hi AS conf_high` | `summary` |
| similarity `eval_ranking` | k, UNPIVOT the scores → model_id, yhat; `x := 'k'` | `prediction` |

**Decide's option probabilities** are a MAP; unnest it one level in:

```sql
CREATE TABLE answers AS SELECT * FROM (VALUES
  ('q1', MAP {'yes': 0.7, 'no': 0.3}), ('q2', MAP {'yes': 0.4, 'no': 0.6})) t(question_id, distribution);
SELECT anofox_plot_distribution(d)
FROM (SELECT t.question_id AS id, u.e.key AS option, u.e.value AS probability
      FROM answers t, unnest(map_entries(t.distribution)) AS u(e)) d;
```
