# Worked examples

Part of the `anofox-visualization-statistics-plots` skill — read it for complete calls to copy: regressions, forecasts, cross-validation folds, schedules (Gantt).

## Worked examples (anofox_statistics)

```sql
LOAD anofox_statistics;
CREATE TABLE d AS
SELECT i AS id, CASE WHEN i % 2 = 0 THEN 'A' ELSE 'B' END AS grp, i::DOUBLE AS x1,
       ((i * 3) % 7)::DOUBLE AS x2, 1.0 + 0.5 * i - 0.3 * ((i * 3) % 7) + sin(i) AS y,
       round(exp(0.2 + 0.05 * i))::DOUBLE AS y_count, (sin(i) + 0.05 * i > 0.5) AS label,
       1.0 / (1.0 + exp(-(sin(i) + 0.05 * i - 0.5))) AS prob,
       (ARRAY['a', 'b', 'c'])[1 + i % 3] AS level3, 2.0 + (i % 3) + cos(i) AS score
FROM range(1, 61) t(i);

-- terms: OLS vs Huber for group A
SELECT anofox_plot_terms(t)
FROM (SELECT * FROM ols_tidy_by('d', grp, y, [x1, x2], names := ['trend', 'cycle'])
      UNION ALL BY NAME
      SELECT * FROM huber_tidy_by('d', grp, y, [x1, x2], names := ['trend', 'cycle'])) t
WHERE grp = 'A';

-- summary: two models, chosen metrics
SELECT anofox_plot_summary(s, metrics := ['r_squared', 'aic'])
FROM (SELECT * FROM ols_glance_by('d', grp, y, [x1, x2])
      UNION ALL BY NAME SELECT * FROM huber_glance_by('d', grp, y, [x1, x2])) s
WHERE grp = 'A';

-- obs: plot.lm 2x2 and one panel per group
SELECT anofox_plot_diagnostics(o) FROM ols_augment_by('d', grp, y, [x1, x2]) o WHERE grp = 'A';
SELECT grp, anofox_plot_obs(o, kind := 'cooks', label_top := 5)
FROM ols_augment_by('d', grp, y, [x1, x2]) o GROUP BY grp ORDER BY grp;

-- prediction: 90% band, the last rows held out; two models' difference; effect plot
SELECT anofox_plot_prediction(p)
FROM ols_prediction_by('d', grp, id, y, [x1, x2], level := 0.9,
                       split := CASE WHEN id > 50 THEN 'test' ELSE 'train' END) p;
SELECT anofox_plot_prediction(p, kind := 'difference', band := 'ols')
FROM (SELECT * FROM ols_prediction_by('d', grp, id, y_count, [x1, x2])
      UNION ALL BY NAME SELECT * FROM poisson_prediction_by('d', grp, id, y_count, [x1, x2])) p
WHERE grp = 'A';
SELECT anofox_plot_prediction(p) FROM poisson_effects_by('d', grp, y_count, [x1, x2], focal := 1) p;
SELECT anofox_plot_prediction(p, x := 'x1', facet := 'grp')
FROM ols_fit_predict_by('d', grp, y, [x1, x2]) p;

-- curve: one plot per curve_type; CV error with lambda.min / lambda.1se
SELECT curve_type, anofox_plot_curve(c)
FROM (SELECT * FROM roc_curve_by('d', grp, label, prob)
      UNION ALL SELECT * FROM calibration_curve_by('d', grp, label, prob, n_bins := 4)) c
GROUP BY curve_type ORDER BY curve_type;
SELECT anofox_plot_curve(c) FROM ridge_cv_by('d', grp, y, [x1, x2]) c WHERE grp = 'A';

-- paths: ridge lambda path with highlighted terms
SELECT anofox_plot_terms(t, highlight := ['x1'])
FROM ridge_path_by('d', grp, y, [x1, x2], names := ['x1', 'x2']) t WHERE grp = 'A';

-- tests: comparison forest per group; one-row tests per group; brackets on raw values
SELECT anofox_plot_tests(t) FROM tukey_hsd_by('d', grp, score, level3) t;
SELECT anofox_plot_tests(t, value := 'p')
FROM (SELECT grp, unnest(shapiro_wilk_agg(y)) FROM d GROUP BY grp) t;
SELECT anofox_plot_compare(r, value := 'score', factor := 'level3', kind := 'violin',
         tests := (SELECT list(t) FROM tukey_hsd_by('d', grp, score, level3) t WHERE t.grp = 'A'))
FROM d r WHERE grp = 'A';
SELECT grp, anofox_plot_compare(r, value := 'score', factor := 'level3', kind := 'points',
         label := 'p = {p.adj}', tests := (SELECT list(t) FROM dunn_test_by('d', grp, score, level3) t WHERE t.grp = r.grp))
FROM d r GROUP BY grp ORDER BY grp;

-- partial residuals
SELECT anofox_plot_partial(p, kind := 'added_variable')
FROM ols_partial_residuals_by('d', grp, y, [x1, x2]) p WHERE grp = 'A';

-- auto
SELECT anofox_plot(t) FROM ols_tidy_by('d', grp, y, [x1, x2]) t WHERE grp = 'B';
```

## Forecasts (anofox_forecast)

`ts_forecast_by(table, id, ds, y, model, horizon, freq)` returns `id, forecast_step, ds, yhat, yhat_lower, yhat_upper, model_name` (no `y`). Key and date keep your column names since anofox_forecast 2026.12.11; before, the date was always `ds`. A query for both names them by position: `… AS f(id, step, ds)`. Union the history so the plot shows actuals, then the forecast fan; several ids become panels, `GROUP BY id` gives one SVG each.

```sql
LOAD anofox_forecast;
CREATE TABLE sales AS
SELECT store AS id, (DATE '2024-01-01' + INTERVAL (i) DAY)::TIMESTAMP AS ds,
       base + 0.4 * i + 6 * sin(i * 2 * pi() / 7) AS y
FROM (VALUES ('north', 50.0), ('south', 80.0)) s(store, base), range(70) r(i);

SELECT anofox_plot_prediction(p, y_label := 'units')
FROM (SELECT id, ds, y, NULL::DOUBLE AS yhat, NULL::DOUBLE AS yhat_lower,
             NULL::DOUBLE AS yhat_upper, NULL AS model_name
      FROM sales WHERE ds >= TIMESTAMP '2024-02-15'
      UNION ALL
      SELECT id, ds, NULL, yhat, yhat_lower, yhat_upper, model_name
      FROM ts_forecast_by('sales', id, ds, y, 'AutoETS', 14, '1d')) p;

SELECT id, anofox_plot_prediction(f) FROM ts_forecast_by('sales', id, ds, y, 'AutoETS', 14, '1d') f
GROUP BY id ORDER BY id;

-- decomposition (provisional): ts_mstl_decomposition_by's LIST output as it comes
LOAD anofox_forecast;
SELECT anofox_plot_decomposition(m)
FROM ts_mstl_decomposition_by('sales', id, ds, y, MAP{'seasonal_periods': '[7]'}) m
WHERE id = 'north';
```

## Cross-validation folds (anofox_forecast, provisional)

`ts_cv_folds_by(table, id, ds, y, n_folds, horizon, params)` returns one row per `(id, ds)` tagged with its `fold_id` and `split` (`train`/`test`); training windows expand. `anofox_plot_cv(f)` draws one lane per fold, the train and test windows as bars, with a caption on fold count, overlap and gaps. This schema is provisional (DataZooDE/anofox-orchestration#539 is not settled yet).

```sql
LOAD anofox_forecast;
CREATE TABLE sales AS
SELECT store AS id, (DATE '2024-01-01' + INTERVAL (i) DAY)::TIMESTAMP AS ds,
       base + 0.4 * i + 6 * sin(i * 2 * pi() / 7) AS y
FROM (VALUES ('north', 50.0)) s(store, base), range(70) r(i);

SELECT anofox_plot_cv(f) FROM ts_cv_folds_by('sales', id, ds, y, 3, 7, MAP{}) f WHERE id = 'north';
```

## Schedules (Gantt, anofox-optimize)

`anofox_plot_schedule(s)` draws one row-per-task `schedule` table (**resource, task, start, end**, optional `model_id`, `due`, `status`) as a real Gantt: one lane per resource (natural order: `L2` before `L10`), bars coloured by status (`on time`/`late`, else muted); a late task gets a connector from where it finished to its `due` date (an on-time task keeps `due` in its tooltip only — a dot for every task on a lane several tasks share couldn't be matched back to one), faceted by `model_id` when there are several algorithms to compare (up to 6). NULL start/end is dropped, `end` before `start` is dropped, `start = end` is widened to a minimum visible bar — each warned about; a NULL `resource` draws on its own "(unassigned)" lane. anofox-optimize's `schedule_*` solvers (e.g. `opt_schedule_atcs`) return only `STRUCT("order" UBIGINT[], total_weighted_tardiness DOUBLE, makespan DOUBLE)` today — build start/end from the job order plus your own processing times and setups (a long-form `*_by` producer emitting this shape directly is proposed upstream, DataZooDE/anofox-optimize#6). This replaces drawing a schedule as a scatter with xmin/xmax ("error bars").

```sql
-- start/end built from a solved job order (processing_min, cumulative)
CREATE TABLE sched AS SELECT * FROM (VALUES
    ('line 1', 'job 1', 0, 40, 'on time'),
    ('line 1', 'job 2', 40, 65, 'on time'),
    ('line 1', 'job 3', 65, 130, 'late')
) s(resource, task, start, "end", status);

SELECT anofox_plot_schedule(s) FROM sched s;
```
