# Models and tests (anofox_statistics)

All producers draw as they come. Pattern: `<model>_tidy_by('table', group_col, y, [x1, x2])`; tables are strings, columns are not.

| Producer | Macro |
|---|---|
| `<model>_tidy_by`, `bootcov_by`, `quantile_process_by`, `<model>_rolling_tidy_by`, `ridge_` / `elasticnet_` / `lars_path_by` | `terms` |
| `<model>_glance_by` | `summary` |
| `<model>_augment_by` | `diagnostics`, `obs` |
| `<model>_prediction_by`, `<model>_effects_by`, `predict_grid_by` | `prediction` |
| `<model>_fit_predict_by` | `prediction` with `x := 'x1', facet := 'grp'` |
| `roc_curve_by`, `pr_curve_by`, `calibration_curve_by`, `calibrate_by`, `kaplan_meier_by`, `acf_by`, `pacf_by`, `lowess_by`, `ridge_` / `elasticnet_cv_by`, `…_nested_cv_by` | `curve` |
| `tukey_hsd_by`, `pairwise_t_test_by`, `dunn_test_by`, every test `*_agg` | `tests`, or `compare` over the raw rows |
| `<model>_partial_residuals_by` | `partial` |

## Options

- **terms**: `highlight := ['x1']` greys the other paths; `lambda_min :=`, `lambda_1se :=`; `facet := true` (a panel per term on a path); `reference := 0` or a LIST of full-sample rows. Blue is above the no-effect value, red below, faded when the interval contains it. That value is 0, and 1 when the estimate column is named as a ratio: write `exp(estimate) AS odds_ratio` (or `hazard_ratio`, `rate_ratio`). A ratio is drawn on a log axis (linear when a value is ≤ 0). `reference := 1` alone moves only the line.
- **summary**: `metrics := ['r_squared', 'aic']` (panels and order; `n_observations`, `n_features`, `iterations` only when named), `baseline := 'range' | 'zero'`. The best model is marked where the metric has a direction.
- **obs**: `kind := 'resid_fitted' | 'qq' | 'scale_location' | 'leverage' | 'cooks' | 'observed'`, `label_top := 3`. The fourth panel of `diagnostics` is `leverage`, else `cooks`, else `observed` against fitted.
- **prediction**: `band := '<model>'`, `kind := 'fit' | 'difference'`, `x :=`, `y :=`, `facet :=`.
- **curve**: one `curve_type` per call (`GROUP BY curve_type`). `base_rate :=` for PR, `bins :=` for `pit`. Types: `roc pr calibration calibrate km acf pacf lambda_cv nested_cv qq pit pdp lift null_dist lowess`.
- **tests**: `alpha := 0.05`, `value := 'estimate' | 'statistic' | 'p'`, `label := 'p' | 'stars'`.
- **compare**: `value := 'score', factor := 'level3'` (never `group :=`, a reserved word), `tests :=` a LIST of test rows, `kind := 'box' | 'violin' | 'points'`, `hide_ns :=`, `label := 'stars' | 'p' | 'p = {p.adj}'`.
- **partial**: `kind := 'component' | 'added_variable'`.

## Traps

- `_augment_by` has no `id`: filter to one group for one 2×2.
- LARS paths use alpha, the others λ: don't overlay them.
- `"lambda"` is a keyword: quote it.
- Cox and logistic estimates are on the log scale: exponentiate for a ratio forest.

## Calls

```sql
LOAD anofox_statistics;
CREATE TABLE d AS
SELECT i AS id, CASE WHEN i % 2 = 0 THEN 'A' ELSE 'B' END AS grp, i::DOUBLE AS x1,
       ((i * 3) % 7)::DOUBLE AS x2, 1.0 + 0.5 * i - 0.3 * ((i * 3) % 7) + sin(i) AS y,
       (sin(i) + 0.05 * i > 0.5) AS label, 1.0 / (1.0 + exp(-(sin(i) + 0.05 * i - 0.5))) AS prob,
       (ARRAY['a', 'b', 'c'])[1 + i % 3] AS level3, 2.0 + (i % 3) + cos(i) AS score
FROM range(1, 61) t(i);

-- two models in one forest
SELECT anofox_plot_terms(t)
FROM (SELECT * FROM ols_tidy_by('d', grp, y, [x1, x2], names := ['trend', 'cycle'])
      UNION ALL BY NAME
      SELECT * FROM huber_tidy_by('d', grp, y, [x1, x2], names := ['trend', 'cycle'])) t WHERE grp = 'A';

SELECT anofox_plot_diagnostics(o) FROM ols_augment_by('d', grp, y, [x1, x2]) o WHERE grp = 'A';

-- 90 % band, the last rows held out
SELECT anofox_plot_prediction(p)
FROM ols_prediction_by('d', grp, id, y, [x1, x2], level := 0.9,
                       split := CASE WHEN id > 50 THEN 'test' ELSE 'train' END) p;

SELECT curve_type, anofox_plot_curve(c)
FROM (SELECT * FROM roc_curve_by('d', grp, label, prob)
      UNION ALL SELECT * FROM calibration_curve_by('d', grp, label, prob, n_bins := 4)) c
GROUP BY curve_type;

SELECT anofox_plot_terms(t, highlight := ['x1'])
FROM ridge_path_by('d', grp, y, [x1, x2], names := ['x1', 'x2']) t WHERE grp = 'A';

-- raw values with brackets
SELECT anofox_plot_compare(r, value := 'score', factor := 'level3',
         tests := (SELECT list(t) FROM tukey_hsd_by('d', grp, score, level3) t WHERE t.grp = 'A'))
FROM d r WHERE grp = 'A';

-- one-row tests, one per group
SELECT anofox_plot_tests(t, value := 'p')
FROM (SELECT grp, unnest(shapiro_wilk_agg(y)) FROM d GROUP BY grp) t;
```
