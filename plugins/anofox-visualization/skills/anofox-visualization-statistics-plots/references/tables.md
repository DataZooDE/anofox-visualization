# Your own tables and other column names

Any table with the required columns works; add `conf_low, conf_high` for intervals and `model_id` for several models.

```sql
SELECT anofox_plot_terms(c, x_label := 'effect (k€)')
FROM (VALUES ('area', 'ols', 3.3, 2.9, 3.7), ('area', 'huber', 3.1, 2.8, 3.4), ('age', 'ols', -0.9, -1.4, -0.4))
     c(term, model_id, estimate, conf_low, conf_high);
SELECT anofox_plot_curve(r, base_rate := 0.3)
FROM (VALUES ('pr', 0.0, 1.0), ('pr', 0.5, 0.7), ('pr', 1.0, 0.3)) r(curve_type, x, y);
SELECT anofox_plot_tests(t) FROM (VALUES ('b-a', 'a', 'b', 1.2, 0.4, 2.0, 0.003), ('c-a', 'a', 'c', 0.3, -0.5, 1.1, 0.41))
     t(test_id, group1, group2, estimate, conf_low, conf_high, p_adj);
```

Several rows per `term` with a `time`, `t`, `date`, `period`, `week`, … column (event study, coefficient over time) draw a line with a band per term; no reshaping.

Raw statsmodels, broom and pingouin tables need no renaming. Case, `.`, spaces and symbols don't count (`Std. Error` = `std_error`, `.fitted` = `fitted`), and these are read as well:

| Column | Also |
|---|---|
| `estimate` | `coef`, `params`, `coefficient` |
| `std_error` | `std_err`, `bse`, `se` |
| `statistic` | `t`, `z`, `tvalues`, `t value`, `t_stat` |
| `p_value` | `P>\|t\|`, `Pr(>\|t\|)`, `p-val`, `p-unc`, `pval`, `p` |
| `p_adj` | `p-corr`, `padj`, `p_adjusted` |
| `conf_low` / `conf_high` | `[0.025` / `0.975]`, `ci_lower` / `ci_upper`, `lower` / `upper`, with `term` also `lo` / `hi`, `lo_95` / `hi_95`; or one `[low, high]` column `conf_int`, `ci`, `CI95%` |
| `yhat_lower` / `yhat_upper` | the same names, next to a `yhat` |
| `residual`, `std_residual` | `resid`, `residuals`; `std_resid` |
| `leverage`, `cooks_d` | `hat`, `hat_diag`; `cooksd`, `cooks_distance` |
| `row` / `col` | `column_a` / `column_b`, `var1` / `var2` |
| `id`, `model_id` | `unique_id`, `question_id`; `model_name`, `model` |

- statsforecast's wide forecast (`AutoARIMA`, `AutoARIMA-lo-95`, …) draws as it comes. Without `-lo-` columns: `UNPIVOT f ON COLUMNS(* EXCLUDE (unique_id, ds)) INTO NAME model_id VALUE yhat`.
- A statsmodels coefficient frame needs its index: `res.summary2().tables[1].reset_index(names="term")`.
- `anofox_plot_compare` reads its rows as given.
