---
name: anofox-visualization-statistics-plots
description: >
  Plot the output of the anofox extensions (statistics, forecast, ml, tabfm,
  decide, tabular, optimize, similarity) and of Python / R models with the
  anofox_plot_* macros: coefficient forests, residual diagnostics, forecasts,
  ROC / calibration / survival / learning curves, feature importance, PCA /
  t-SNE / cluster / outlier maps, test results, confusion and correlation matrices, data-quality checks, Gantt
  charts, packing and allocation plans. Use to plot a model, forecast, test,
  check or optimizer result, or when an anofox_plot_* call fails.
version: 2026.12.30
user-invocable: false
---

# Plotting anofox results

One macro per table shape. Each is an **aggregate over whole rows**: alias the table, pass the alias.

```sql skip
SELECT anofox_plot(t) FROM ols_tidy_by('d', grp, y, [x1, x2]) t;                     -- one SVG, chart picked from the columns
SELECT grp, anofox_plot_terms(t) FROM ols_tidy_by('d', grp, y, [x1, x2]) t GROUP BY grp;  -- one SVG per group
```

1. Read the one reference file for the producer (table below); it has the calls, options and reshapes.
2. Draws as it comes → `anofox_plot(t)`, or the specific macro when you need its options.
3. Otherwise reshape to the required columns with the recipe there.

| Rows come from | Read |
|---|---|
| anofox_statistics; any regression, test, ROC, survival | `references/models.md` |
| anofox_forecast; any forecast, decomposition, folds, alarms | `references/forecast.md` |
| anofox_ml, anofox_tabfm, anofox_decide, anofox_similarity | `references/ml.md` |
| anofox_tabular; checks, profiles, correlations | `references/quality.md` |
| anofox_optimize; schedules, packings, plans, flows | `references/decisions.md` |
| your own SQL, a file, other column names | `references/tables.md` |
| Python or R | `references/python-r.md` |

## Macros

| `anofox_plot_…` | Required columns | Draws |
|---|---|---|
| `terms` | term, estimate | coefficient forest, λ path, rolling coefficients |
| `summary` | metric, value | models compared, a panel per metric |
| `obs`, `diagnostics` | fitted, residual | one residual plot; the 2×2 |
| `prediction` | x \| ds \| period, yhat | line + band, forecast fan, actuals from `y` |
| `curve` | curve_type, x, y | ROC, PR, calibration, KM, ACF, CV error, … |
| `tests` | p_value \| p_adj \| statistic | test results as a forest |
| `compare` | raw rows + `value :=`, `factor :=` | boxes with significance brackets |
| `partial` | term, x, partial_residual | partial residuals |
| `matrix` | row, col, value | heatmap: correlation, confusion |
| `checks` | check_name, status, value | value against its limits |
| `events` | ds \| period, kind | alarm timeline |
| `decomposition` | ds \| period, component, value | stacked panels, one series per call |
| `cv` | fold_id, split, ds | fold timeline |
| `schedule` | resource, task, start, end | Gantt |
| `assignment` | bin \| wave, item, size | stacked load per bin |
| `selection` | item, selected | picked and not picked |
| `sequence` | position, item, setup | cumulative setup |
| `weights` | item, weight | shares |
| `distribution` | id, option, probability | option probabilities |
| `embedding` | features (a LIST) \| x, y | map of points: PCA, t-SNE, clusters, outliers |
| `diagram` | id (+ `edges :=` source, target) | nodes and arrows |

- `model_id` colours or facets models, `id` makes panels. Combine tables with `UNION ALL BY NAME`.
- Every macro: `title`, `x_label`, `y_label`, `width := 640`, `height := 400`, `theme`, `locale` (default: `getvariable('anofox_theme')` / `('anofox_locale')`).
- No rows → a "No data" SVG. A missing column → an error naming it and the nearest one you have.

## In a dashboard

The same call is a panel. Give it a title column; `width` / `height` are ignored; the browser builder needs no visualization extension.

```sql dashboard
SELECT anofox_plot_terms(t, x_label := 'effect on sales'), 'Price costs sales'::TITLE
FROM (VALUES ('price', -0.8, -1.1, -0.5), ('promo', 0.4, 0.1, 0.7)) t(term, estimate, conf_low, conf_high);
```

## Setup

`duckdb -unsigned` (DuckDB v2.0.1 or v1.5.6), then `INSTALL anofox_visualization FROM community; LOAD anofox_visualization;`. The producers install `FROM community` too, except `anofox_statistics`: `FROM 'https://get.erpl.io'`.

What the loaded extensions label as plottable:

```sql
SELECT DISTINCT function_name, tags['anofox.output'] AS schema
FROM duckdb_functions() WHERE tags['anofox.contract'] IS NOT NULL ORDER BY ALL;
```

A label is no promise: `profile`, `diff`, `findings` and `mapping` have no macro yet, `scores` and `clusters` need a join; use the recipes. `anofox_forecast`, `anofox_ml` and `anofox_similarity` label nothing; their references list what draws anyway.
