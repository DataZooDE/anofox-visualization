# Contract-shaped tables without anofox_statistics

Part of the `anofox-visualization-statistics-plots` skill — read it when the rows come from your own SQL, another tool or a file, not from anofox_statistics — the columns each macro expects.

## Without anofox_statistics: contract-shaped tables

Any table with the contract columns works, e.g. your own coefficients:

```sql
SELECT anofox_plot_terms(c, title := 'Two models', x_label := 'effect (k€)')
FROM (VALUES ('area', 'ols', 3.3, 2.9, 3.7), ('area', 'huber', 3.1, 2.8, 3.4),
             ('age', 'ols', -0.9, -1.4, -0.4), ('age', 'huber', -0.8, -1.2, -0.4))
     c(term, model_id, estimate, conf_low, conf_high);

SELECT anofox_plot_curve(r, base_rate := 0.3)
FROM (VALUES ('pr', 0.0, 1.0), ('pr', 0.5, 0.7), ('pr', 1.0, 0.3)) r(curve_type, x, y);

SELECT anofox_plot_summary(s, baseline := 'zero')
FROM (VALUES ('ols', 'r_squared', 0.81), ('ridge', 'r_squared', 0.79),
             ('ols', 'aic', 72.4), ('ridge', 'aic', 75.0)) s(model_id, metric, value);

SELECT anofox_plot_tests(t, alpha := 0.01, label := 'stars')
FROM (VALUES ('b-a', 'a', 'b', 1.2, 0.4, 2.0, 0.003), ('c-a', 'a', 'c', 0.3, -0.5, 1.1, 0.41))
     t(test_id, group1, group2, estimate, conf_low, conf_high, p_adj);

SELECT anofox_contract_version();   -- '1'
```

**anofox-tabular's data-quality checks** (`check` schema): `run_checks` /
`agg_check` plot as they come; the other one-row checks need their measure
named `value` and their bounds `lower_threshold` / `upper_threshold`:

```sql
SELECT anofox_plot_checks(c) FROM (VALUES ('rows', 'pass', 120.0, 100.0, NULL),
       ('customer present', 'fail', 0.083, NULL, 0.05))
     c(check_name, status, value, lower_threshold, upper_threshold);
```

**A correlation matrix** (`matrix` schema): `profile_correlations` plots as it
comes, a pair list mirrored to the full matrix with a diagonal of 1:

```sql
SELECT anofox_plot_matrix(m) FROM (VALUES ('amount', 'qty', 0.08, 0.09, 120),
       ('id', 'amount', -0.01, -0.01, 120))
     m(column_a, column_b, pearson, spearman, n);
-- SELECT anofox_plot_matrix(t) FROM anofox_tab_profile_correlations('d') t;  -- as it comes
```

**Events and integer periods** (a digital twin's projection and alarms): `period` is the x when there is no `ds`, one row per level draws a nested fan, and `events :=` puts the alarms on it:

```sql
CREATE TABLE alarms AS SELECT * FROM (VALUES
  (4, 'stockout', 'on hand 0', 'alarm', 0.0, 5.0, 'SKU-1'),
  (9, 'drift', 'CUSUM', 'warning', 4.2, 4.0, 'SKU-1')) t(period, kind, label, severity, value, threshold, series);
SELECT anofox_plot_prediction(p, events := (SELECT list(e) FROM alarms e), y_label := 'on hand')
FROM (SELECT p AS period, CASE WHEN p <= 8 THEN 20.0 - p END AS y, 20.0 - p AS yhat,
             20.0 - p - w AS yhat_lower, 20.0 - p + w AS yhat_upper, l AS level
      FROM range(1, 17) r(p), (VALUES (0.8, 2.0), (0.95, 3.5)) v(l, w)) p;
SELECT anofox_plot_events(e) FROM alarms e;   -- the timeline on its own
```

**A pipeline from a node and an edge table** (`graph` schema; Grafana node-graph names):

```sql
CREATE TABLE stages AS SELECT * FROM (VALUES
  ('ingest', 'Ingest', 10000, 'ok'), ('build', 'Build twin', 9800, 'ok'), ('monitor', 'Monitor', 412, 'alarm')) t(id, title, mainstat, status);
CREATE TABLE flows AS SELECT * FROM (VALUES ('ingest', 'build', 9800), ('build', 'monitor', 412)) t(source, target, value);
SELECT anofox_plot_diagram(n, edges := (SELECT list(e) FROM flows e)) FROM stages n;
```

**An optimizer's bin/wave assignment** (`assignment` schema; anofox-optimize `pack_*` / `wave_*`): items stack per bin, the capacity as a quiet reference line — or, when capacity varies by bin/model, a marker at each bin instead of one misleading shared line:

```sql
SELECT anofox_plot_assignment(a) FROM (VALUES
  (1, 'c01', 4, 10), (1, 'c02', 5, 10), (2, 'c03', 7, 10))
     a(bin, item, size, capacity);
```

With `pack_by`/`wave_by`'s `group_col := '…'` (one packing per instance, e.g. a warehouse), every group's bin numbers restart at 1 — without a facet, group A's bin 1 and group B's bin 1 would stack into one bar and look over capacity. `anofox_plot_assignment` facets by the group column too (alone, or as one `"group · model_id"` title when several `model_id`s are also present), so each group keeps its own panel:

```sql
SELECT anofox_plot_assignment(a) FROM (VALUES
  ('site_a', 1, 'c01', 4, 10), ('site_a', 1, 'c02', 5, 10),
  ('site_b', 1, 'c03', 5, 10), ('site_b', 1, 'c04', 4, 10))
     a(site, bin, item, size, capacity);
```

**Which items an optimizer picked** (`selection` schema, #499; anofox-optimize knapsack `selected`, assortment `listed`): picked items first, in the theme's good colour:

```sql
SELECT anofox_plot_selection(s) FROM (VALUES
  ('a', 10, 5, true, 10), ('b', 40, 4, true, 10), ('c', 30, 6, false, 10))
     s(item, value, weight, selected, capacity);
```

**A categorical distribution** (`distribution` schema; anofox-decide's `decide_choice_distribution` MAP and `decide_table.distribution`): `unnest(map_entries(…))` needs the unnested STRUCT named one level in (`AS u(e)`, then `u.e.key` / `u.e.value` — a bare `u.key` does not parse) to reach `option` / `probability`; `question_id` and `model` (decide's own spellings) are read as `id` / `model_id`, so the bridge can skip renaming those:

```sql
CREATE TABLE decide_table AS SELECT * FROM (VALUES
  ('stub', 'q1', MAP {'yes': 0.7, 'no': 0.3}),
  ('stub', 'q2', MAP {'yes': 0.4, 'no': 0.6}))
     t(model, question_id, distribution);
SELECT anofox_plot_distribution(d) FROM (
  SELECT t.model, t.question_id AS id, u.e.key AS option, u.e.value AS probability
  FROM decide_table t, unnest(map_entries(t.distribution)) AS u(e)) d;
```

**Other producers' column names are read as contract columns**, so raw statsmodels / R / broom / pingouin tables plot without renaming. Names compare with case, `.`, spaces and symbols ignored (`Std. Error` = `std.error` = `std_error`, broom's `.fitted` = `fitted`), plus these spellings (the first present wins; a column the contract name already has, or one an option names, is left alone; `anofox_plot_compare` reads its rows as given):

| Contract column | Also read from |
|---|---|
| `estimate` | `coef`, `params`, `coefficient` |
| `std_error` | `std_err`, `bse`, `std_errors`, `se` |
| `statistic` | `t`, `z`, `tvalues`, `zvalues`, `t value`, `z value`, `t_stat` |
| `p_value` | `P>\|t\|`, `P>\|z\|`, `Pr(>\|t\|)`, `Pr(>\|z\|)`, `p-val`, `p-unc`, `pvalues`, `pval`, `p` |
| `p_adj` | `p-corr`, `padj`, `p_adjusted` |
| `conf_low` / `conf_high` | `[0.025` / `0.975]` (any level), `ci_lower` / `ci_upper`, `lower` / `upper`, `mean_ci_lower` / `mean_ci_upper`, `conf_lower` / `conf_upper` |
| `fitted`, `residual`, `std_residual` | `fittedvalues`; `resid`, `residuals`; `std_resid`, `standard_resid` |
| `leverage`, `cooks_d` | `hat`, `hat_diag`; `cooksd`, `cooks_distance`, `cook_d` |

In a table with `yhat`, the interval columns (`lower` / `upper`, `mean_ci_*`, `ci_*`, `conf_*`, `[0.025` / `0.975]`) become `yhat_lower` / `yhat_upper`. Also read without reshaping:

- an interval in **one** column — a `[low, high]` LIST or two-field STRUCT named `conf_int`, `ci`, `confint` or `CI95%` (pingouin; the level in the name fills `conf_level`);
- `level` / `conf_level` 95 = 0.95;
- **statsforecast's wide forecast** (`unique_id, ds, AutoARIMA, AutoARIMA-lo-95, AutoARIMA-hi-95, …`, also mlforecast / neuralforecast): one row per model and level, so `anofox_plot_prediction(f)` draws a line per model and a nested fan. Without `level=` there are no `-lo-` columns: `UNPIVOT f ON COLUMNS(* EXCLUDE (unique_id, ds)) INTO NAME model_id VALUE yhat` first;
- `unique_id` = `id` (panels).
- **Intervals per level or as quantiles** (`lo_80, hi_80, lo_95, hi_95`, or `q0.05, q0.1, q0.5, q0.9, q0.95`): `anofox_plot_prediction` reads them as a nested fan directly (q0.05 with q0.95 → 90 %; `q0.5` is the line without `yhat`), no UNPIVOT.

`anofox_plot_summary` marks the best model for metrics with a known direction: R², explained variance, AUC, average precision, accuracy, F1, precision, recall, MCC, Cohen's κ, Jaccard (higher); RMSE, MSE, MAE, MAPE, sMAPE, MASE, CRPS, Brier score, log loss, the hinge / pinball / Poisson / gamma / Tweedie losses, max error, AIC, BIC (lower). scikit-learn's long names (`mean_absolute_error`, `roc_auc_score`) work, and a scorer's `neg_` prefix flips the direction. In `anofox_plot_tests` a text column whose values are all numbers (pingouin's `BF10`) is a value, not a panel key. A statsmodels coefficient frame still needs its index as `term`:

```python
tbl = res.summary2().tables[1].reset_index(names="term")   # Coef., Std.Err., t, P>|t|, [0.025, 0.975]
duckdb.sql("SELECT anofox_plot_terms(t) FROM tbl t")
```
