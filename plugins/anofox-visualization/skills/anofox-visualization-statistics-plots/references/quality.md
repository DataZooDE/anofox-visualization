# Data quality (anofox_tabular)

**Draw as they come**, `anofox_plot(t)`: `anofox_tab_run_checks`, `anofox_tab_agg_check` (`checks`); `anofox_tab_profile_correlations` (`matrix`); `anofox_tab_metric_anomaly_iqr_events`, `anofox_tab_rel_count_change_events`, `anofox_tab_rolling_values_in_set_events` (`events`).

The single checks (`null_rate`, `compliance`, `distinct_count`, `freshness`, …) need the measure named `value` and the limits `lower_threshold` / `upper_threshold`.

- **checks**: `kind := 'band'` (value against its limits, a lane per `identifier`) or `'strip'` (status over `run_ts` / `ds`).
- **matrix**: `value := 'spearman'`, `domain := [lo, hi]`, `mirror := false`, `labels := true | false`. A pair list is mirrored, and a correlation runs from −1 to 1.

```sql
LOAD anofox_tabular;
CREATE TABLE d AS SELECT i AS id, 40 + (i * 37) % 60 + 0.5 AS amount, 1 + (i * 7) % 5 AS qty,
  CASE WHEN i % 11 = 0 THEN NULL ELSE 'c' || (i % 40) END AS customer FROM range(120) t(i);

-- columns: column_a, column_b, pearson, spearman, n
SELECT anofox_plot(t) FROM anofox_tab_profile_correlations('d') t WHERE column_a <> 'id' AND column_b <> 'id';

-- a profile: rates per column
SELECT anofox_plot_summary(s)
FROM (SELECT column_name AS model_id, metric, value
      FROM (UNPIVOT (SELECT column_name, null_rate, distinct_rate FROM anofox_tab_profile_table('d'))
            ON null_rate, distinct_rate INTO NAME metric VALUE value)) s;

SELECT anofox_plot_checks(c) FROM (VALUES ('rows', 'pass', 120.0, 100.0, NULL), ('customer present', 'fail', 0.083, NULL, 0.05))
  c(check_name, status, value, lower_threshold, upper_threshold);

-- outliers and clusters carry no position: join them to their table with the *_query functions, name two columns.
-- the flagged cases are large and named by label := (default id); no CASE needed
SELECT anofox_plot_embedding(t, x := 'amount', y := 'qty')   -- dbscan_mv_query(…, output_mode := 'clusters') alike
FROM (SELECT * FROM d JOIN anofox_tab_isolation_forest_mv_query((FROM d), ['amount', 'qty'],
        output_mode := 'scores', id_column := 'id') USING (id)) t;
```

No macro fits these; use dashboard roles:

| Output | Chart |
|---|---|
| `diff_hashdiff`, `diff_joindiff` | bars of `count(*)` per `diff_type`; the rows as a table |
| `pii_scan_table` | `anofox_plot_matrix` with `column_name AS "row"`, `pii_type AS col`, `confidence AS value`, `domain := [0, 1]` |
| `text_dedupe_clusters` | bars of the cluster sizes |
