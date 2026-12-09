# From Python and R

Part of the `anofox-visualization-statistics-plots` skill — read it when the results come from Python (statsmodels, scikit-learn, lifelines, statsforecast, … through the anofox_viz package) or R (broom tables).

## From Python (and R)

The macros read any contract-shaped table, wherever it was computed (`docs/python-r.md`). In-process, the `duckdb` package scans a pandas / polars / Arrow frame by its variable name; the extension is unsigned, so allow that before `LOAD`:

```python
import duckdb
con = duckdb.connect(config={"allow_unsigned_extensions": "true"})
con.execute("LOAD './anofox_visualization.duckdb_extension'")
svg = con.execute("SELECT anofox_plot_terms(r) FROM coefs AS r").fetchone()[0]   # coefs: a DataFrame
```

The **`anofox_viz` package** (`pip install "git+https://github.com/DataZooDE/anofox-visualization#subdirectory=python"`) does the reshaping and the round trip; `plot()` returns an SVG that Jupyter shows inline (`.save("x.svg")`):

```python
import anofox_viz as av
av.connect("./anofox_visualization.duckdb_extension")   # or $ANOFOX_VIZ_EXTENSION
t = av.from_statsmodels(res)                 # {"terms", "obs", "summary", "prediction"}
av.plot(t, "diagnostics")                    # the plot.lm 2x2; options are macro arguments
c = av.from_sklearn(y_true, y_score, model_id="logistic")   # {"curve", "summary"}
roc = av.plot(c["curve"], "curve", by="curve_type")["roc"]
av.plot(av.from_statsforecast(fc, level=95, history=hist), "prediction")
```

Converters: `from_statsmodels` (OLS, GLM, Logit, linearmodels; Tukey HSD), `from_estimator` (any fitted scikit-learn estimator), `from_sklearn`, `from_scipy` (`scipy.stats` tests), `from_pingouin`, `from_lifelines` (Kaplan–Meier), `from_statsforecast` (`forecast()` / `cross_validation()`), `from_prophet`. Without `chart`, `plot` uses `anofox_plot` (auto). R: `broom::tidy` / `augment` / `glance` tables plot as they are (`std.error`, `.fitted`, `.cooksd` are aliases). For dashboards and locked servers, write the tables to Parquet and read them in the dashboard SQL. End to end: `examples/python/plot-results.ipynb`.
