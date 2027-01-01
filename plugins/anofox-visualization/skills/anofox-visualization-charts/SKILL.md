---
name: anofox-visualization-charts
description: >
  Charts from SQL columns in DuckDB with the anofox_visualization extension:
  anofox_bar / _line / _scatter / _area, anofox_xy, anofox_xyc and
  anofox_render, one SVG per GROUP BY group; installing and loading the
  extension. Use for "a chart from this query", "render an SVG in DuckDB", or
  when such a call fails. Model, forecast, check and optimizer results: the
  statistics-plots skill; ::ROLE dashboards: the dashboards skill.
version: 2027.1.1
user-invocable: false
---

# Charts in SQL

Every chart is an SVG string.

## Install

- `INSTALL anofox_visualization FROM community; LOAD anofox_visualization;` renders (DuckDB v2.0.1 or v1.5.6).
- **Serving** (`anofox_serve*`) needs the full toolkit: the release file `anofox_visualization.<tag>.duckdb-v2.0.1.<platform>.duckdb_extension` (keep the name: DuckDB takes the entry point from it), or `duckext/scripts/build-native.sh --release`. It is unsigned: `duckdb -unsigned`, then `LOAD '/path/…';` (Python: `duckdb.connect(config={"allow_unsigned_extensions": "true"})`).

## Functions

| Function | Notes |
|---|---|
| `anofox_bar`, `anofox_line`, `anofox_scatter`, `anofox_area` `(x, y)` | no named options |
| `anofox_xy(x, y, kind := 'BARCHART', width := 640, height := 400)` | any kind below |
| `anofox_xyc(x, y, series, kind := 'BARCHART_STACKED', …)` | `series` = colour |
| `anofox_render(spec VARCHAR)` | a JSON spec; NULL → NULL |

The macros are aggregates over the rows, so `GROUP BY` gives one SVG per group.

### `kind :=` values

| Works with `anofox_xy` | `BARCHART`, `BARCHART_PERCENT`, `LINECHART`, `LINECHART_PERCENT`, `AREACHART`, `STEP`, `SCATTER`, `BUBBLE`, `JITTER`, `SMOOTH` (needs a numeric x), `HISTOGRAM`, `DENSITY`, `BOXPLOT`, `VIOLIN`, `QQ`, `SPARKLINE`, `RADAR`, `GAUGE`, `CALENDAR` (date x) |
| Also with `anofox_xyc` (needs the series) | `BARCHART_STACKED`, `BARCHART_STACKED_PERCENT`, `AREACHART_STACKED`, `PIE`, `DONUTCHART` (slices = `series`) |
| Needs `anofox_render` | `HEATMAP` (`::YAXIS`), `CANDLESTICK` (`::OPEN/HIGH/LOW`), `MAP` (WKT), combo charts (several measures), intervals (`::YMIN/YMAX`), facets, scales, reference lines |

## `anofox_render` spec

```json
{"rows":  [{"c0": "W1", "c1": 30, "c2": 4.5}, …],
 "roles": [[0, "XAXIS"], [1, "BARCHART", "sessions"], [2, "LINECHART", "revenue"]],
 "width": 640, "height": 400, "primary": "2563eb",
 "theme": "dark", "locale": "de-DE",
 "max_categories": 30, "max_line_points": 5000}
```

| Key | Meaning |
|---|---|
| `rows` | array of objects; role `[i, …]` reads key `c{i}` |
| `roles` | `[column_index, "ROLE"(, "legend name")]` — any `::ROLE` of the registry (case-insensitive, aliases allowed) |
| `width`, `height` | integers in 16–8192 (default 640 × 400) |
| `primary` | brand colour `rrggbb` for single-series marks (default: the theme's) |
| `theme` | `light` (default), `dark`, `print`, `colorblind`, `high-contrast`, `'a+b'`, or a theme JSON object |
| `locale` | `en-US` (default), `de-DE`, `fr-FR`, … (most European ones): numbers, currency, month names; an unknown region falls back to its language |
| `max_categories` | discrete axis / colour cap (default 30: the largest 29 + "Other", lines: the largest 30; `0` = off) |
| `max_line_points` | LTTB downsampling threshold per line series (default 5,000) |

A `[i, "TITLE"]` role draws a title bar above the chart — its first non-NULL value, as on a dashboard card (the panel keeps `height`; the chart gets 26 px less). A KPI tile (`METRIC`, `MONEY`, …) has no title bar: its caption is `LABEL`.

Limits: 200,000 rows and 64 MiB per spec. Build the spec with `json_object` / `to_json(list({c0: …, c1: …}))` so values are quoted correctly.

## Themes and locale

Every chart macro except the shorthands (`anofox_bar` / `_line` / `_scatter` / `_area`) takes `theme :=` and `locale :=`; unset, they read the session variables `anofox_theme` / `anofox_locale`:

```sql
SET VARIABLE anofox_theme = 'dark';
SET VARIABLE anofox_locale = 'de-DE';
SELECT anofox_bar(x, y) FROM (VALUES ('Q1', 1200.5), ('Q2', 3400.25)) t(x, y);
SELECT anofox_xy(x, y, kind := 'LINECHART', theme := 'colorblind', locale := 'en-US')
FROM (VALUES (1, 10.5), (2, 12.0), (3, 9.75)) t(x, y);
```

**Heatmaps** keep the row order of the spec (first `YAXIS` level on top). The ramp diverges around 0 when the values span it; `[k, "DATALABELS"]` prints the values.

**Dense scatter**: `[k, "HEXBIN"]` (`'auto'` or a bin count) shows counts instead of thousands of points; `CATEGORY` is ignored then.

## Worked examples

```sql
CREATE TABLE sales AS SELECT * FROM (VALUES
  ('2024-01', 'app', 30), ('2024-01', 'web', 22), ('2024-02', 'app', 41),
  ('2024-02', 'web', 28), ('2024-03', 'app', 38), ('2024-03', 'web', 35)) t(month, channel, n);

-- One chart over the table
SELECT anofox_bar(channel, n) FROM sales;

-- Size and kind via anofox_xy (anofox_bar/_line/... take no options)
SELECT anofox_xy(month, n, kind := 'LINECHART', width := 480, height := 300) FROM sales;

-- Coloured by a third column; one SVG per channel with GROUP BY
SELECT anofox_xyc(month, n, channel, kind := 'BARCHART_STACKED') FROM sales;
SELECT channel, anofox_line(month, n) AS svg FROM sales GROUP BY channel ORDER BY channel;

-- Distribution kinds take raw rows
SELECT anofox_xy(channel, n, kind := 'BOXPLOT') FROM sales;
SELECT anofox_xyc(channel, n, channel, kind := 'DONUTCHART') FROM sales;
```

```sql
-- anofox_render: a combo chart (bars + line) and a heatmap
SELECT anofox_render(json_object(
         'rows', to_json(list({c0: week, c1: sessions, c2: revenue} ORDER BY week)),
         'roles', json('[[0,"XAXIS"],[1,"BARCHART","sessions"],[2,"LINECHART","revenue"]]'),
         'width', 640, 'height', 360))
FROM (VALUES ('W1', 30, 12.5), ('W2', 41, 18.0), ('W3', 35, 15.2)) t(week, sessions, revenue);

SELECT anofox_render(json_object(
         'rows', to_json(list({c0: d, c1: h, c2: n})),
         'roles', json('[[0,"XAXIS"],[1,"YAXIS"],[2,"HEATMAP"]]')))
FROM (SELECT d, h, (d * 7 + h * 3) % 11 AS n FROM range(7) a(d), range(24) b(h));

-- a diverging heatmap (values span 0) with dollar labels in the cells; rows top-down in SQL order
SELECT anofox_render(json_object(
         'rows', to_json(list({c0: q, c1: region, c2: delta, c3: '$', c4: ''} ORDER BY r, q)),
         'roles', json('[[0,"XAXIS"],[1,"YAXIS"],[2,"HEATMAP"],[3,"YFORMAT"],[4,"DATALABELS"]]')))
FROM (VALUES (1, 'North', 'Q1', 120.5), (1, 'North', 'Q2', -40.0), (2, 'South', 'Q1', -15.25),
             (2, 'South', 'Q2', 80.0)) t(r, region, q, delta);
```

```sql
-- Save an SVG to a file from SQL (no quoting, no header)
COPY (SELECT anofox_bar(ch, n) FROM (VALUES ('app', 30), ('web', 22)) t(ch, n))
TO 'chart.svg' (FORMAT csv, HEADER false, QUOTE '', ESCAPE '', DELIMITER E'\x01');
```

PNG: `rsvg-convert -o chart.png chart.svg`.

## Errors

| Message (`Invalid Input Error: anofox_render: …`) | Cause / fix |
|---|---|
| `pie needs a CATEGORY column` | `PIE` / `DONUTCHART` with `anofox_xy`: use `anofox_xyc(x, y, series, kind := 'PIE')` |
| `heatmap needs a YAXIS column` | `HEATMAP` needs `anofox_render` with `[i, "YAXIS"]` |
| `N rows exceed the limit of 200000` | aggregate first (or sample) |
| `ORDER BY non-integer literal has no effect` (Binder) | column macros over constants (`anofox_xy('a', 1)`): pass columns of a table or `VALUES` |

## Gotchas

1. `NaN` / `±Inf` count as missing and are reported on the SVG root as `data-warnings`.
2. No rows → a "No data" SVG, not an error.
3. More than 30 levels on an axis or colour fold into "Other" (lines: are left out, with a note; `anofox_xyc(…, kind := 'line', highlight := ['s3'])` draws them all, the others grey): `max_categories` in a spec changes that.
4. `SMOOTH` needs a numeric x for its trend.
