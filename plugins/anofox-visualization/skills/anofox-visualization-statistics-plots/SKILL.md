---
name: anofox-visualization-statistics-plots
description: >
  Plot model, test and forecast output (anofox-statistics, anofox-forecast,
  anofox-tabular, anofox-optimize, anofox-decide) with the anofox_plot_*
  contract macros: coefficient forests, residual diagnostics, forecasts with
  bands, ROC / PR / calibration / Kaplan-Meier curves, test brackets,
  correlation and confusion matrices, data-quality checks, decompositions,
  schedules. Use when the user wants to plot a regression, residuals, a
  forecast, a ROC or survival curve, test results or a data-quality check,
  asks "how do I plot ols_tidy_by / ts_forecast_by / run_checks /
  profile_correlations output", a contract plot call errors, or the results
  come from Python or R (the anofox_viz package: from_statsmodels,
  from_sklearn, from_lifelines, from_statsforecast, …; pandas / polars,
  Jupyter, R broom tables).
version: 2026.12.30
user-invocable: false
---

# Anofox Visualization — Statistics Plots (contract macros) Cheat Sheet

**Extension:** `anofox_visualization` (CalVer 2026.12.30) | **Contract:** `anofox_contract_version()` = `'1'` | **Producers:** `anofox_statistics` v0.13, `anofox_forecast`, `anofox_tabular` | **DuckDB:** v2.0.1 or v1.5.6

anofox-statistics and anofox-forecast return plot-ready **long tables** with fixed columns (the anofox integration contract: `terms`, `summary`, `obs`, `prediction`, `curve`, `test`, `events`). One macro per schema renders such a table to SVG. The schemas and their producers are documented in the **anofox-statistics-plotting** skill of the anofox-statistics plugin; this skill is the consumer side.

## Calling convention

The macros are **aggregates over whole rows**: alias the table and pass the alias. DuckDB hands each row over as a STRUCT, so the macro sees the column names.

```sql skip
SELECT anofox_plot_terms(t) FROM ols_tidy_by('d', grp, y, [x1, x2]) t;               -- one SVG
SELECT grp, anofox_plot_terms(t) FROM ols_tidy_by('d', grp, y, [x1, x2]) t GROUP BY grp;  -- one per group
```

- Not `anofox_plot_terms(*)` and not a table-name string.
- `WHERE` / `FILTER` / `GROUP BY` work like for any aggregate; combine models with `UNION ALL BY NAME`.
- Every macro takes `title := NULL, x_label := NULL, y_label := NULL, width := 640, height := 400` (diagnostics 820 × 640). No inner title by default; axes are labelled from the contract's meaning.

## Macros and options

| Macro | Needs (**bold** = required) | Options |
|---|---|---|
| `anofox_plot_terms(t, …)` | **term, estimate**, conf_low, conf_high, model_id, id, index_name, index_value, window_end | `highlight := ['tv', …]` (grey the other path lines), `lambda_min :=` / `lambda_1se :=` (dashed λ marks; else read from `lambda_min` / `is_min` columns), `facet := true` (one panel per term on a λ path), `reference := (SELECT list(r) FROM ols_tidy_by(…) r)` (full-sample reference line on rolling / quantile panels) or a number (`reference := 0` / `reference := 1`: the no-effect value). **The no-effect value** (#962): blue at or above it, red below; 0 by default, **1 for estimates on a ratio scale** — an `odds_ratio`, `hazard_ratio`, `rate_ratio`, `risk_ratio`, `incidence_rate_ratio`, `irr`, `exp_estimate`, `exp_coef` or `exp_b` column (read as the estimate), or an `exponentiate` column that is true; a numeric `reference :=` always wins. So: log-odds / log-hazard / OLS coefficients → leave it (0); exponentiated (odds / hazard / rate ratios) → name the column so (`exp(estimate) AS odds_ratio`) or pass `reference := 1`. A coefficient whose interval contains that value is drawn faded (half opacity, "n.s." in its tooltip, caption "faded = interval crosses …"). Several models keep their series colours |
| `anofox_plot_summary(s, …)` | **metric, value**, model_id \| model_name, id, conf_low, conf_high | `metrics := ['r_squared', 'aic', …]` (panels and their order; `n_observations`, `n_features`, `iterations` only when asked), `baseline := 'range'` (zoom to the values) \| `'zero'` |
| `anofox_plot_obs(o, …)` | **fitted, residual**, row_id, std_residual, leverage, cooks_d, n_params | `kind := 'resid_fitted'` \| `'qq'` \| `'scale_location'` \| `'leverage'` \| `'cooks'`, `label_top := 3` (label the rows with the largest Cook's distance) |
| `anofox_plot_diagnostics(o, …)` | as `obs` | `label_top := 3`; the plot.lm 2×2 in one SVG (`x_label` / `y_label` ignored) |
| `anofox_plot_prediction(p, …)` | **x \| ds \| period, yhat**, y, yhat_lower, yhat_upper, level, split \| is_training, model_id \| model_name, id, focal | `x := '<col>'`, `y := '<col>'` (other columns as x / y), `facet := '<col>'` (default: panels by `id` when there are several), `band := '<model>'` (which model's band; default `ols` or the first), `kind := 'fit'` \| `'difference'` (each model minus the band model), `events := (SELECT list(e) FROM alarms e)` (an `events` table as vertical lines coloured by severity). Several `level`s (one row per x and level) draw a nested fan; an integer `period` is the x when there is no `ds` |
| `anofox_plot_events(e, …)` | **ds \| period, kind**, label, severity (`alarm` / `warning`), value, threshold, model_id, series | `x := '<col>'`; a timeline, one lane per series (else kind), dots coloured by severity, label / value / threshold on hover (default 640 × 260) |
| `anofox_plot_checks(c, …)` | **check_name, status, value**, lower_threshold, upper_threshold, identifier, message, run_ts \| ds | `x := '<col>'` (time column; default `run_ts`, else `ds`), `kind := 'band'` (default: one panel per check, the value against the lower..upper acceptance band, one lane per identifier) \| `'strip'` (a status strip over time, one lane per check). Status colours: fail red, warn amber, pass green |
| `anofox_plot_decomposition(d, …)` *(provisional)* | **ds \| period, component, value** (long); or wide **observed \| y, level, trend, seasonal, seasonal_<period>, remainder \| residual**; or anofox-forecast's list outputs | `x := '<col>'`, `components := ['trend', 'seasonal_7']` (pick and order the panels); stacked panels sharing one x axis, each with its own y scale, remainder/residual as points drawn last; several `model_id` / `model_name` / `method` are coloured. **One series per call** (`GROUP BY id`) |
| `anofox_plot_curve(c, …)` | **curve_type, x, y** (`pit`: one PIT value per row in `pit` or `x`), y_low, y_high, model_id \| series \| id, threshold, weight, n_censor, n_risk, is_min, is_1se, fold, lambda, inner_cv_mean, metric | `base_rate :=` (PR base-rate line), `bins :=` (pit, default 10). Geom by `curve_type`: `roc`, `pr`, `calibration`, `pit` (a forecast's PIT histogram on [0, 1] with the uniform line and its 5–95 % band; the caption hints U-shape = too narrow, hump = too wide, skewed = biased), `calibrate` (`calibrate_by`: bias-corrected vs apparent, square, mean |error| · n in the caption), `km`, `acf`, `pacf`, `lambda_cv`, `nested_cv` (outer-fold points + mean ± SE band, `ridge_nested_cv_by` / `elasticnet_nested_cv_by`), `qq`, `pdp`, `lift`, `null_dist`, `lowess` (`lowess_by`). **One `curve_type` per call** |
| `anofox_plot_tests(t, …)` | **p_value \| p_adj \| statistic**, test_id, group1, group2, estimate, conf_low, conf_high, method | `alpha := 0.05` (significance colour), `value := 'estimate'` \| `'statistic'` \| `'p'` (measure; default estimate, else statistic, else −log10 p), `label := 'p'` (default: p and stars) \| `'stars'`. Several methods (ADF, KPSS) get a panel each — own x, the groups on a shared y — unless the axis is −log10 p (`value := 'p'`: one panel, rows "A · ADF"). A STRUCT / LIST column (`tukey_hsd_agg(y, g) AS r`) is expanded |
| `anofox_plot_compare(r, …)` | the raw rows | **`value := '<numeric col>'`, `factor := '<group col>'`**, `tests :=` a LIST of test STRUCTs (`(SELECT list(t) FROM tukey_hsd_by(…) t WHERE …)`, `tukey_hsd_agg(y, g)`, a two-sample STRUCT such as `t_test_agg(y, g)`), `kind := 'box'` \| `'violin'` \| `'points'`, `hide_ns :=` (drop p > 0.05; default true above 3 groups), `label := 'stars'` (default) \| `'p'` \| a template (`'{p.signif}'`, `'p = {p.adj}'`) |
| `anofox_plot_partial(p, …)` | **term, x, partial_residual** (+ component) or **term, x_residual, y_residual** | `kind := 'component'` \| `'added_variable'` |
| `anofox_plot_cv(f, …)` (provisional) | **fold_id, split** (`train`/`test`), **ds \| period \| x**, id; or **fold_id**, train_start, train_end, test_start, test_end | `x := '<col>'`; one lane per fold, train/test windows as bars, a caption with the fold count and whether test windows overlap or leave gaps. Identical folds across ids drawn once; up to 6 different ones get a panel per id (default 640 × 260) |
| `anofox_plot_schedule(s, …)` | **resource, task, start, end**, model_id, due, status | a Gantt chart: one lane per resource, bars from start to end coloured by status (`on time` green / `late` red, else muted); a late task gets a connector to its `due` date (on-time tasks keep `due` in their tooltip), a caption with the task/resource counts and how many are late. Faceted by `model_id` when there are several algorithms (up to 6, else an error) |
| `anofox_plot_matrix(m, …)` | **row, col, value** — also read: `column_a` / `column_b` (and `var1`/`var2`, `row_name`/`col_name`); value also from `pearson` \| `spearman` \| `kendall` \| `correlation` \| `corr` \| `count` \| `n` | `domain := [lo, hi]` (fill scale; default −1..1 for a correlation measure, else the data range), `mirror := false` (keep a pair list as given; default: mirror to the full matrix with a diagonal of 1), `labels := false` \| `true` (cell values; default: on up to 144 cells), `value := 'spearman'` (another measure). One tile per cell, a diverging scale around 0 (default 520 × 440) |
| `anofox_plot_diagram(n, …)` | **id** (or `stage`), title \| label, mainstat, status, group, lane, story, x, y, sparkline, seq | `edges :=` a LIST of **source, target** (or `from_stage` / `to_stage`), value \| count, label, style, status; `mainstat := '<col>'`, `format := 'compact'`, `direction := 'LR'` \| `'TB'`, `style :=` (default edge style). The `::DIAGRAM` panel from two tables (dashboards skill → *Diagrams*); 800 × 400 |
| `anofox_plot_assignment(a, …)` | one row per item: **bin \| wave, item, size**, capacity, model_id | `x := '<col>'` (names the bin/wave column when both are present); items stacked per bin/wave (`::CATEGORY` = item, `::BARCHART_STACKED` = size), the capacity as a quiet reference line so the fill level is visible; several `model_id`s faceted to compare algorithms; a `group_col` (anofox-optimize `pack_by`/`wave_by`'s own instance split) facets too — alone, or combined into one `"group · model_id"` title when both vary — so two groups' bin 1 never stack into one over-capacity bar (anofox-optimize `pack_*` / `wave_*`) |
| `anofox_plot_selection(s, …)` | one row per item: **item, selected \| listed**, value, weight, capacity, margin, demand, model_id | a bar per item, picked first (good colour) then the rest (neutral); bar = `value`, else margin × demand, else margin, else weight; weight + capacity → the default title says how much capacity the picked items use; model_id / a group column facet |
| `anofox_plot_sequence(s, …)` | one row per position: **position, item**, setup, cumulative_setup, model_id | step line of the cumulative setup over the position, steps labelled position · item; model_id / a group column facet |
| `anofox_plot_weights(w, …)` | one row per item: **item, weight**, expected_return, model_id | bars per item, largest first; several model_id's → one 100 % stacked bar each; expected_return → the default title (weighted expected return) |
| `anofox_plot_distribution(d, …)` | one row per option: **id, option, probability**, model_id | one `id`: a plain bar per option; several `id`s: a 100% stacked bar per id (`::CATEGORY` = option); several `model_id`s faceted to compare models (anofox-decide's `decide_choice_distribution` MAP / `decide_table.distribution`, unnested — see *Without anofox_statistics* below) |
| `anofox_plot(t, …)` | any of the above | picks the chart from the columns: term+estimate → terms, curve_type → curve, yhat → prediction, fitted+residual → diagnostics, metric+value → summary, check_name \| lower_threshold \| upper_threshold + status+value → checks, partial_residual → partial, fold_id + (split \| test_start \| train_end) → cv, resource+start+end → schedule, component+value \| trend → decomposition, p_value / test_id → tests, row+col \| column_a+column_b → matrix, kind \| severity + ds \| period → events, (bin \| wave)+item+size → assignment, option+probability → distribution. Only the common options |

Every macro also takes `theme :=` (a built-in name, `'a+b'`, or theme JSON) and `locale :=` (`'de-DE'`, …); unset they default to `getvariable('anofox_theme')` / `getvariable('anofox_locale')`, so `SET VARIABLE anofox_theme = 'dark';` restyles every plot of a session. Model colours keep their palette *slot* (ols = slot 0) in every theme.

Errors are SQL errors naming the problem (missing column, unknown `kind`, mixed `curve_type`, the contract version); no rows give a "No data" SVG. A missing-column error lists the columns it got, then either the near miss ("did you mean \`estimat\` for estimate?") or the other names the column accepts ("estimate is also read from coef, params, coefficient"); for a table of another schema it adds "the columns follow the prediction schema (anofox_plot_prediction)". `anofox_plot(t)` names the schema it detected ("detected the curve schema"), and when none matches, the closest one and what it misses ("closest: terms, missing estimate") — only from a column that identifies the schema (a short one like `term` only as itself or with a suffix — `team` is no near miss), never from a generic name like `kind` or `value` alone. Tests naming groups that are not in the rows of `anofox_plot_compare` are skipped and reported on the SVG root (`data-warnings`).

## Producer → macro (anofox-statistics v0.11, anofox-forecast)

| Producer | Schema | Macro |
|---|---|---|
| `<model>_tidy_by` | terms | `anofox_plot_terms(t)` — forest; models (`UNION ALL BY NAME`) or groups (`id`) dodged + coloured |
| `ridge_path_by`, `elasticnet_path_by`, `lars_path_by` | terms (`index_name` λ / alpha) | `anofox_plot_terms(t, highlight := […])` — one panel, log-λ axis, direct labels |
| `quantile_process_by`, `<model>_rolling_tidy_by` | terms (`tau` / `window_end`) | `anofox_plot_terms(t, reference := …)` — one panel per term |
| `<model>_glance_by` | summary | `anofox_plot_summary(s, metrics := …)` |
| `ols_augment_by`, `wls_augment_by`, `<glm>_augment_by` | obs | `anofox_plot_diagnostics(o)`, `anofox_plot_obs(o, kind := …)` |
| `<model>_prediction_by`, `<model>_effects_by` | prediction | `anofox_plot_prediction(p)` |
| `<model>_fit_predict_by` | source columns + yhat… | `anofox_plot_prediction(p, x := 'x1', facet := 'grp')` |
| `calibrate_by` (rms::calibrate, `curve_type 'calibrate'`: the bias-corrected and the apparent line against the ideal diagonal) | curve | `anofox_plot_curve(c)` |
| `bootcov_by` (bootstrap SEs) | terms | `anofox_plot_terms(t)` |
| `predict_grid_by` (a predictor's partial effect over a grid, rms Predict; `model` and `terms` columns of the source) | prediction | `anofox_plot_prediction(p)` |
| `roc_curve_by`, `pr_curve_by`, `calibration_curve_by`, `kaplan_meier_by`, `acf_by`, `pacf_by`, `ridge_cv_by`, `elasticnet_cv_by`, `ridge_nested_cv_by`, `elasticnet_nested_cv_by` | curve | `anofox_plot_curve(c)` |
| `tukey_hsd_by`, `pairwise_t_test_by`, `dunn_test_by`, the `*_agg` tests | test | `anofox_plot_tests(t)`; raw values + brackets: `anofox_plot_compare(r, value :=, factor :=, tests :=)` |
| `<model>_partial_residuals_by` | (not a contract schema) | `anofox_plot_partial(p, kind := …)` |
| `ts_forecast_by` (anofox-forecast) | prediction (no `y`) | `anofox_plot_prediction(f)`; union the history to show actuals |
| statsforecast `sf.forecast(…, level=[80, 95])` | prediction (wide, melted on read) | `anofox_plot_prediction(f)` — a line per model, nested fan |
| `ts_cv_folds_by`, `ts_cv_split_by` (anofox-forecast) | cv (provisional, long: `id, ds, fold_id, split`) | `anofox_plot_cv(f)` — as they come |
| `ts_cv_split_folds_by` (anofox-forecast) | cv (provisional, span: `fold_id, train_start, train_end, test_start, test_end`) | `anofox_plot_cv(f)` — as it comes |
| `schedule_*` solvers (anofox-optimize; a long-form `*_by`, DataZooDE/anofox-optimize#6) | schedule | `anofox_plot_schedule(s)` / `anofox_plot(s)` |
| twin alarms / parameter changes (inventory-rs) | events | `anofox_plot_events(e)`, or `anofox_plot_prediction(p, events := (SELECT list(e) FROM alarms e))` |
| `anofox_tab_run_checks`, `anofox_tab_agg_check` (anofox-tabular) | check (as it comes) | `anofox_plot_checks(t)` / `anofox_plot(t)` |
| the other anofox-tabular checks (`null_rate`, `compliance`, `distinct_count`, …) | check (measure → `value`, bounds → `lower_threshold` / `upper_threshold`) | `anofox_plot_checks(t)` over the renamed columns |
| `ts_mstl_decomposition_by`, `ts_forecast_explain_by` (anofox-forecast) | decomposition (provisional, as they come) | `anofox_plot_decomposition(m)` |
| `anofox_tab_profile_correlations` (anofox-tabular) | matrix (as it comes) | `anofox_plot_matrix(t)` / `anofox_plot(t)` |

Discover the producers of the loaded extensions:

```sql
LOAD anofox_statistics;
SELECT DISTINCT function_name, tags['anofox.output'] AS output
FROM duckdb_functions() WHERE tags['anofox.contract'] = '1'
ORDER BY output, function_name LIMIT 10;
```

## In dashboards and the browser builder

A select item `anofox_plot_*(alias, …)` is a dashboard panel: the planner rewrites it to `to_json(list(alias))` and draws it with the same renderer, so the script works with `dashboard --check`, `serve` and in the browser builder (DuckDB-Wasm loads the anofox_statistics wasm extension; the visualization extension is not needed there). Add a `'…'::TITLE` column for the panel title; extra unannotated columns plus `GROUP BY` give one panel per row; named arguments may use `getvariable(…)` and scalar subqueries; `width` / `height` are ignored.

```sql dashboard
LOAD anofox_statistics;
CREATE TABLE d AS
SELECT i AS id, CASE WHEN i % 2 = 0 THEN 'A' ELSE 'B' END AS grp, i::DOUBLE AS x1,
       ((i * 3) % 7)::DOUBLE AS x2, 1.0 + 0.5 * i - 0.3 * ((i * 3) % 7) + sin(i) AS y
FROM range(1, 61) t(i);

SELECT grp AS grp ::DROPDOWN FROM d GROUP BY grp ORDER BY grp;
SELECT 6::COL;
SELECT anofox_plot_terms(t, x_label := 'effect on y'), 'Both features matter'::TITLE
FROM ols_tidy_by('d', grp, y, [x1, x2]) t WHERE grp = getvariable('grp');
SELECT 6::COL;
SELECT anofox_plot_obs(o, kind := 'qq'), 'Residuals are close to normal'::TITLE
FROM ols_augment_by('d', grp, y, [x1, x2]) o WHERE grp = getvariable('grp');
```

A full example of every producer in ten tabs: `web/examples/statistics-showcase.sql` (the live demo's "Statistics showcase"). For a hand-made chart from the same columns, the dashboard roles (`term::XAXIS, estimate::SCATTER, conf_low::YMIN, conf_high::YMAX, 1::FLIP, 0::REFLINE`) are in the dashboards skill.

## Setup

```sh
duckdb -unsigned        # DuckDB v2.0.1 or v1.5.6: get.erpl.io serves stale anofox_statistics builds for v1.5.5 / v1.5.4
```

```sql skip
INSTALL anofox_statistics FROM 'https://get.erpl.io';   -- once
LOAD anofox_statistics;
INSTALL anofox_forecast FROM community;                 -- once
LOAD anofox_forecast;
LOAD '/path/anofox_visualization.duckdb_extension';      -- or INSTALL … FROM community
```

Both the erpl.io build and a local anofox_visualization build are unsigned: without `-unsigned` the `LOAD` fails with "signature is either missing or invalid".

## More, when you need it

Read only the file the task needs (paths relative to this skill):

| File | Read it when |
|---|---|
| `references/tables.md` | when the rows come from your own SQL, another tool or a file, not from anofox_statistics — the columns each macro expects |
| `references/python-r.md` | when the results come from Python (statsmodels, scikit-learn, lifelines, statsforecast, … through the anofox_viz package) or R (broom tables) |
| `references/examples.md` | for complete calls to copy: regressions, forecasts, cross-validation folds, schedules (Gantt) |

## Gotchas

1. **Alias the row**: `SELECT anofox_plot_terms(t) FROM ols_tidy_by(…) t`.
2. **`factor :=`, not `group :=`**: `group` is a reserved word (`group := 'g'` is a syntax error). `value :=` / `factor :=` name columns of the aliased rows.
3. **One `curve_type` per curve plot**: ROC and calibration rows stack with `UNION ALL`, but plot them with `GROUP BY curve_type` (mixing is an error: "rows mix curve_type …").
4. **Combine models with `UNION ALL BY NAME`**; `model_id` tells methods apart, `id` the groups. Filter (`WHERE grp = 'A'`) or `GROUP BY grp` for one SVG per group.
5. **`_augment_by` has no `id`**: filter it to one group for a clean 2×2.
6. **LARS paths are on upstream's alpha scale**, not glmnet's λ: do not overlay `lars_path_by` with `ridge_path_by`.
7. **`*_fit_predict_by` is not the `prediction` schema**: name the x column (`x := 'x1'`) or use `<model>_prediction_by`.
8. **`ts_forecast_by` has no `y`**: union the history, or the plot shows only the forecast.
9. **Bookkeeping metrics** (`n_observations`, `n_features`, `iterations`) are hidden in `anofox_plot_summary` unless `metrics :=` asks for them.
10. **`lambda` is a SQL keyword**: quote `"lambda"` when you select it from CV tables.
11. **Versions**: DuckDB v2.0.1 or v1.5.6, `-unsigned`, `INSTALL anofox_statistics FROM 'https://get.erpl.io'`; `anofox_contract_version()` must be `'1'` (the function is shared: whichever anofox extension loads first registers it).
