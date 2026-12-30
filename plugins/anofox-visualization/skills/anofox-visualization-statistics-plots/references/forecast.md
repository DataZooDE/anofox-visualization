# Forecasts (anofox_forecast)

| Producer | Macro |
|---|---|
| `ts_forecast_by` | `prediction`; it has no `y`, so union the history to show actuals |
| `ts_mstl_decomposition_by`, `ts_forecast_explain_by` | `decomposition`, one series per call |
| `ts_cv_folds_by`, `ts_cv_split_by`, `ts_cv_split_folds_by` | `cv` |
| forecast errors, one `metric, value` row per model | `summary` |
| PIT values, `curve_type = 'pit'` | `curve` |

- **Name the first three columns by position**, `ts_forecast_by(…) AS f(id, step, ds)`: older builds call the date `ds`, newer ones keep your column name. After them come `yhat, yhat_lower, yhat_upper, model_name`.
- **prediction**: several `level`s (one row per x and level) or `lo_80, hi_80, lo_95, hi_95` or `q0.05 … q0.95` draw a nested fan. `events := (SELECT list(e) FROM alarms e)` adds alarm lines. An integer `period` is the x when there is no `ds`.
- **decomposition**: `components := ['trend', 'seasonal_7']` picks and orders the panels.
- **events**: optional label, `severity` (`alarm` / `warning`), value, threshold, series (a lane each).

```sql
LOAD anofox_forecast;
CREATE TABLE sales AS
SELECT store AS id, (DATE '2024-01-01' + INTERVAL (i) DAY)::TIMESTAMP AS ds,
       base + 0.4 * i + 6 * sin(i * 2 * pi() / 7) AS y
FROM (VALUES ('north', 50.0), ('south', 80.0)) s(store, base), range(70) r(i);

-- history and forecast, a panel per id
SELECT anofox_plot_prediction(p, y_label := 'units')
FROM (SELECT id, ds, y FROM sales WHERE ds >= TIMESTAMP '2024-02-15'
      UNION ALL BY NAME
      SELECT id, ds, yhat, yhat_lower, yhat_upper, model_name
      FROM ts_forecast_by('sales', id, ds, y, 'AutoETS', 14, '1d') AS f(id, step, ds)) p;

SELECT anofox_plot_decomposition(m)
FROM ts_mstl_decomposition_by('sales', id, ds, y, MAP{'seasonal_periods': '[7]'}) m WHERE id = 'north';

SELECT anofox_plot_cv(f) FROM ts_cv_folds_by('sales', id, ds, y, 3, 7, MAP{}) f WHERE id = 'north';
```

Alarms on a projection over integer periods:

```sql
CREATE TABLE alarms AS SELECT * FROM (VALUES (4, 'stockout', 'alarm', 'SKU-1'), (9, 'drift', 'warning', 'SKU-1'))
  t(period, kind, severity, series);
SELECT anofox_plot_prediction(p, events := (SELECT list(e) FROM alarms e), y_label := 'on hand')
FROM (SELECT i AS period, 20.0 - i AS yhat, 18.0 - i AS yhat_lower, 22.0 - i AS yhat_upper FROM range(1, 17) r(i)) p;
SELECT anofox_plot_events(e) FROM alarms e;
```
