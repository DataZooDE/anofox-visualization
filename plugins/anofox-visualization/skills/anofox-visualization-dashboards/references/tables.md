# Tables and heatmaps

Part of the `anofox-visualization-dashboards` skill — read it for `::TABLE` options (totals, column groups, flags, highlights, row selection, paging) and heatmaps.

<!-- assist:begin (the builder assistant's guide: scripts/gen-assist-guide.mjs) -->
## Tables

A `::TABLE` / `::PAGED` panel has a toolbar the viewer drives: row count with filter chips, **search**, **Filters** (a dropdown / `> n` `< n` range / "contains" under each header), **Σ Totals** (over every matching row; each total has a "sum ▾" menu: sum, mean, median, min, max, count), **Columns** (show / hide), **Pages | Scroll** (virtualised), **Stats** (a strip under the header: histogram per number column, top 3 values per text column), **Compact | Comfortable** density and **⤓ Export** (CSV of the raw values, or an Excel `.xlsx` formatted like the table: units, number formats, live subtotal / total formulas). Hovering a header shows min / max / mean, empty and distinct counts.

Formatting is automatic, so do not pre-format numbers as text: raw names become headers (`load_pct` → "Load %", `avg_mae` → "Avg MAE"; an `AS "Header"` alias is kept), each numeric column gets its own decimals and grouping (ids and years ungrouped), a true minus, muted zeros, "—" for NULL, ✓ / ✗ for booleans, and one unit per `::MONEY` / `::COMPACT` column moved into the header ("Revenue ($M)"). Plain numeric columns get a slim in-cell bar (`::PLAIN` turns it off).

Directives for the **next** table (columns named by raw name or header, case-insensitive):

| Directive | Value | Effect |
|---|---|---|
| `::ROWSELECT` | `'none'` (default) \| `'single'` \| `'multi'` | row click → `getvariable('<first column>')` (+ `'selected'` for single); multi = a list |
| `::TOTALS` | `'sum'` \| `'mean'` \| `'median'` \| `'min'` \| `'max'` \| `'count'` \| `'none'`, or `'revenue: sum; per 10k: none'` (`;` or `,`) | totals aggregation (default: sums of amounts / counts, no total for rates and percentages, means of the rest; name distances: 'km: mean'); `'none'` hides the row |
| `::COLGROUP` | `'Money: plan, revenue \| Quality: accuracy, bias'` | a grouped header over adjacent columns |
| `::FLAG` | `'margin < 12, status = breach'` (`>` `>=` `<` `<=` `=` `!=`) | ⚠ + warning tint on matching cells |
| `::HIGHLIGHT` | `'revenue: top 2, margin: bottom 1'` (`'top 3'` = first numeric column) | bold + rank on the top / bottom n (a `::PAGED` table: within the page) |
| `::TREND_NEUTRAL` | `'1'` (\|Δ\| ≤ 1 on every `::TREND` column), `'delta_pct: -2..1'`, `'delta_pct: 1; vs_py: 0,5'` | a `::TREND` value inside the band reads neutral (grey, sign kept) — one column for material and immaterial changes |
| `::STICKY_COLUMNS` | `'1'`, or `'unit, name'` | the first columns stay in view when a wide table scrolls sideways |
| `::HIDDEN_COLUMNS` | `'key_id, a11'` | hidden at first, listed (unchecked) under Columns; exports keep them; needs a toolbar with Columns |
| `::SUBTOTAL` | `'region'` | rows grouped by that column, a subtotal row after each group (each column's total aggregation); `::TABLE` only, not `::PAGED` |
| `::TOOLBAR` | `'none'`, or an allow-list of parts to keep — `'search,filters,totals,stats,columns,density,export'` | `'none'`: drop the whole toolbar — row count and filter chips too (a tiny lookup table that can never need paging, search or column tricks); a `::ROWSELECT 'multi'` table with an active selection keeps just its "N selected" chip. Otherwise keep only the named parts; each kept part still needs its own usual row/column threshold (e.g. `'filters'` on a 3-row table still shows no Filters button). `'totals'` only hides its toggle *button* — the totals row still follows `::TOTALS` / the automatic default either way. `'density'` covers Pages\|Scroll too, not just Compact\|Comfortable. No `::TOOLBAR` at all: every part shows, at its usual threshold — unchanged. Excluding `'export'` (or `'none'`) still gets a small hover ⤓ CSV button (exporting the same matching/sorted/visible rows as the toolbar's own would); add `::DOWNLOAD_CSV` / `_XLSX` / `_PDF` for a bigger, explicit export button beside it |

```sql dashboard
CREATE TABLE regions AS SELECT * FROM (VALUES
  ('North', 1200, 1350.5, 18.2, 0.91, 2.5), ('South', 1100, 980.0, 9.5, 0.84, -4.1),
  ('West', 800, 860.25, 14.0, 0.88, 0.0), ('East', 950, 1010.0, 11.3, 0.79, -1.2)) t(region, plan, revenue, margin, accuracy, bias);

SELECT 'single'::ROWSELECT;
SELECT 'revenue: sum, margin: mean, accuracy: median'::TOTALS;
SELECT 'Money: plan, revenue | Quality: accuracy, bias'::COLGROUP;
SELECT 'margin < 12'::FLAG;
SELECT 'revenue: top 2'::HIGHLIGHT;
SELECT region::TABLE, plan::MONEY, revenue::MONEY, margin,
       accuracy::COLORSCALE_HIGH_GOOD, bias::COLORSCALE_DIVERGING,
       'Revenue against plan by region'::TITLE
FROM regions ORDER BY revenue DESC;
SELECT sum(revenue)::MONEY, 'Revenue of the clicked region'::LABEL FROM regions
WHERE COALESCE(getvariable('region'), '') IN ('', region);
```

`::PAGED` runs everything in DuckDB — page, sort, search, column filters, totals, column statistics and filter values — so it suits Parquet on S3, MotherDuck or a served database; `::TABLE` loads the whole result (up to ~10k rows). A theme's `chrome.negatives` (`"minus"` default, `"red"`, `"parens"`) and `chrome.zero` (`"muted"` default, `"dash"`) set how tables show negatives and zeros.

A couple of rows and columns next to a chart never need the full toolbar — it only reads as "this is a big dataset":

```sql dashboard
SELECT 'none'::TOOLBAR;
SELECT name::TABLE, value FROM (VALUES ('Alpha', 1), ('Beta', 2)) AS t(name, value);
```

## Heatmaps

`x::XAXIS, y::YAXIS, value::HEATMAP` (+ `'$'::YFORMAT`, `''::DATALABELS` to print values in the cells). Text axes keep the **SQL row order** — the first `::YAXIS` level is the top row, so `ORDER BY` the rows you want first. Colour is the theme's sequential ramp; values spanning zero switch to its diverging ramp around 0. When a value is good or bad, colour by status instead: `''::COLORSCALE` (continuous green → yellow → red, low = good; `::COLORSCALE_HIGH_GOOD`, `::COLORSCALE_DIVERGING`) or `'>=50:bad; >=20:warn; good'::THRESHOLDS` (one status colour per band, stepped legend `≥ 50%` / `20%–50%` / `< 20%`; reuse the rules of the tab's KPIs / table so the colours agree; rules in the values' unit — percent vs fraction). Theme status colours, safe in dark mode and the colour-blind theme; also on `::CALENDAR` and `::TRACK` tiles. Cells part with card-coloured gaps; labels flip dark / light for contrast. Tooltip, labels and legend use `::YFORMAT` and the locale. A click cross-filters: `getvariable('selected')` = the cell's **row** (`::YAXIS`) value. `'none'::LEGEND` drops the colourbar on a dense dashboard where the tooltip already gives the value (`'top'`/`'right'`/`'bottom'`/`'left'` move it instead). `::FACET` / `::FACET_FREE` draws one tile grid per distinct value (reference vs. current, a confusion matrix per period) with a shared colour scale/legend across every panel. A `::XAXIS`/`::YAXIS` column's SQL type decides its axis, not whether its values happen to look like numbers — a VARCHAR column of `'0'`/`'1'` class labels stays discrete, same as `'cat'`/`'dog'`. `::IDENTITY`/`::REFLINE` are still dropped on a `::HEATMAP` (`--check` warns).

Chart tooltips and `::DATALABELS` everywhere follow `::YFORMAT` / `::XFORMAT` and the `::LOCALE` (`$1,234.50`, `1.234,50 €`); percent charts read as percent.
<!-- assist:end -->
