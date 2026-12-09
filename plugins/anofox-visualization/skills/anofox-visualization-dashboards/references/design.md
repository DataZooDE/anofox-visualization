# Design contract and templates

Part of the `anofox-visualization-dashboards` skill — read it before finishing a dashboard (step 7 of the workflow): the rules the self-critique checks, and the templates.

<!-- assist:begin (the builder assistant's guide: scripts/gen-assist-guide.mjs) -->
## Design contract

Full rationale: `docs/dashboard-design.md`. **[lint]** = checked by `--check` (`design/*`).

| You have | Use |
|---|---|
| one headline number | `::METRIC` / `::MONEY` / `::PERCENT` + a `::LABEL` caption |
| a number over time | `::LINECHART` (+ `::SMOOTH` for a trend); ≤ ~6 series |
| a number by a discrete category | `::BARCHART` sorted by value; part of whole → `::BARCHART_STACKED` or `::DONUTCHART` (≤ 6 slices) |
| how concentrated: the top N of many items (products, customers) | `::PARETO` over every item only (its line is the share of the rows it gets, so after a `LIMIT` it ends at 100 %); for a top N: `::BARCHART` + the share of the **total** from SQL, `100 * sum(v) OVER (ORDER BY v DESC) / sum(v) OVER ()`, as a `::LINECHART` on `::Y2` with `'percent'::Y2FORMAT`, then `LIMIT` |
| several measures per item (on-time %, lead days, order count per supplier) | a `::TABLE`: one row per item, a format per column (`::PERCENT`, `::METRIC`, `::MONEY`), `::COLORSCALE` on the one to compare — a chart shows one measure (two on `::Y2`), so it would drop the others |
| a distribution | `::HISTOGRAM`, or `::BOXPLOT` / `::VIOLIN` by a category; too many rows to send → a box from statistics (`::Q1` `::MEDIAN` `::Q3`, computed in SQL) |
| some bars must stand out (below a target, the top 3) | a status column from SQL as `::CATEGORY` with a `::COLORS` level map: `CASE WHEN rate < 50 THEN 'below 50 %' ELSE '50 % or more' END::CATEGORY, 'below 50 %:bad; 50 % or more:#9aa3af'::COLORS` (`::THRESHOLDS` on a chart only draws lines) |
| two numbers | `::SCATTER` (third as `::BUBBLE` / `::SIZE`) |
| two categories + a measure | `::HEATMAP` |
| a forecast with its uncertainty | `::LINECHART` + one `::BAND_LOWER` / `::BAND_UPPER` pair per level (pivot long quantiles with `max(lower) FILTER (WHERE level = 0.95)`) |
| events / features to read against a time chart (promotions, alarms, price) | `::TRACK` strips right after the chart, not a separate panel |
| progress toward a goal | `::GAUGE` + `::RANGE`; several rows vs their targets → `::BULLET` + `::GOAL` + `::RANGE 'poor,ok,good edges'` |
| how a total moved (budget → actual, last year → this year) | `::WATERFALL`: first row = start, then signed steps (NULL row = subtotal) |
| conversion through ordered stages | `::FUNNEL` (stages in SQL order, first on top) |
| where it happens: by country / state / district code | `code::REGION` + the measure (`'quantile 5'::CLASSES`, `8::LABEL_TOP`); built-in countries, German states and districts — no geodata needed |
| where it happens: by location | `lat::LAT, lon::LON` points over `'world'::BASEMAP` (or `'de-states'`) |
| any other geography (WKT) | `::MAP` |
| how much, where (counts at places) | `lat::LAT, lon::LON` (or `code::REGION`) + `n::SIZE`: graduated symbols, area ∝ n; colour by a measure or `::CATEGORY` |
| many points (thousands of customers, events) | `lat::LAT, lon::LON, 'auto'::HEXBIN` (+ a measure to sum) — density in equal-area hexagons |
| two measures by region (sales vs margin, distance vs coverage) | `code::REGION, a::BARCHART, b::BIVARIATE` — a 3×3 palette |
| how a map changes over time (on-time share per state by week) | `week::FRAME` next to any map: one result, shared classes; Play steps through it |
| each region's trend, on hover | `list(v ORDER BY week)::SPARKLINE` next to the map's measure: a mini chart in each feature's tooltip |
| a map that will be printed or exported | `'print'::NORTH_ARROW` (`'always'` to show it on screen too): a north arrow turned to true north |
| a few periods or groups side by side (four weeks, two channels) | `week::FACET` next to the map's input: one map per value, shared classes and legend (at most 12; not with `::FRAME`) |
| what moves between places (shipments, migration) | `src::ORIGIN, dst::DEST, volume::SIZE` (codes, WKT POINTs or `{'lon','lat','name'}` structs); `'flow'::LINESTYLE` animates |
| a process, pipeline or lineage: steps and what flows between them | `::DIAGRAM` (one row per step; edges from `::UPSTREAM` or `::EDGES`) |
| row-level detail | `::TABLE` (`::PAGED` if large / remote); flag / rank with `::FLAG` / `::HIGHLIGHT`, not colour alone |

- **Inverted pyramid**: KPI strip of 2–6 tiles inside `::GROUP … ::ENDGROUP` **[lint: ungrouped-kpis]** → the primary full-width chart → 2-up breakdowns → a detail table.
- **Title every chart with the takeaway** (`'Revenue up 12% YoY'`, not `'Revenue'`) **[lint: untitled-chart]**; format money / percent axes (`'€'::YFORMAT`).
- **Annotate the answer** when the reader needs the exact numbers, e.g. bars of nearly the same length: label the marks (`''::DATALABELS`, formatted by `::YFORMAT`) and put the key figure or gap in a `::SUBTITLE` (`'US leads APAC by $14.8k (0.5 %)'`). Shares get `'percent'::YFORMAT` (values 0–100).
- **Sort bars by value** unless x is time **[lint: unsorted-bars]**; long labels → `1::FLIP`.
- **No pie / donut past ~6 slices** **[lint: pie-slices]**; ≤ ~7 colour series (top-N + "Other") **[lint: many-series]**.
- **≤ ~7 panels per view**, split topics with `::TAB` **[lint: too-many-panels]**.
- **Don't dump raw rows**: aggregate or top-N a big detail table **[lint: raw-table]**.
- **Placement** (`docs/dashboard-design.md` §7): default to 2-up (`6::COL`), full width for time series and tables; equalise a 2-up row with `::HEIGHT`; title 2-up panels with a `::TITLE` column (a lone `::LABEL` heading forces a new row); a `::GROUP` is always full width (use it for KPI strips and filter boxes, not for side by side); keep the top to one slim row (a bare `::DROPDOWN` filter, no banner repeating the KPIs).
- **Colour is discrete**: band a continuous value with `CASE` before `::COLOR`.
- **Say which definition you used** when it changes the answer (what counts as stock, which period, gross or net revenue, what is on time, the top N or all): name it in one short clause of the answer and in the measure's `::INFO` — "Stock here is on hand plus on order: 1,240 units." Ask first only when the choices give very different answers and nothing in the data or the request decides it.
- **Name a dashboard by the business question it answers** (`'Which regions are behind plan?'::DASHBOARD_TITLE`, `-- @title`), never by method or technology. When that question is too long for a nav bar / start-page card, give it a short `-- @nav <label>` too (`@title` stays the page's own heading). Place it with `-- @group <area>` (` / ` for one sub-level), find it with `-- @tags a, b` (≤10), describe it in one line with `-- @description`, and say who looks after it with `-- @owner <team>` and, once checked, `-- @certified YYYY-MM-DD` (a ✓ badge) header lines. Where the numbers come from (stored model runs, the ETL job) goes in `--` header comments and the README, not as a note or banner on the page; freshness goes in an `::ASOF` chip. For a dashboard a screen-reader or keyboard-only audience will rely on, add `-- @astables on` so the "▦ Charts as tables" bar is there without the viewer having to find it in the menu first — leave it off (the default) otherwise, since every viewer can still switch to tables from the toolbar's **⋯ → Charts as tables** menu item.
- **Default look**: the built-in graphite theme (`light`); add a `::THEME` only for a real brand.

Complete references: `examples/dashboards/sales-overview.sql` (self-contained, lints clean), `examples/sp500-dashboard/sp500.sql` (cross-filtered), `web/examples/statistics-showcase.sql` (contract plots in ten tabs).

## Templates

Fill the `<placeholders>` from `--describe`, then `--check`.

```sql skip
-- Overview: filter → KPIs → trend → breakdown → table
SELECT <cat> AS <cat> ::DROPDOWN FROM <t> GROUP BY <cat> ORDER BY 1;
SELECT 'Totals'::GROUP;
SELECT sum(<measure>)::MONEY, 'Total'::LABEL FROM <t> WHERE <cat> = getvariable('<cat>');
SELECT count(*)::COMPACT, 'Rows'::LABEL FROM <t> WHERE <cat> = getvariable('<cat>');
SELECT 1::ENDGROUP;
SELECT 12::COL;
SELECT <date>::XAXIS, sum(<measure>)::LINECHART, '€'::YFORMAT, '<takeaway>'::TITLE
FROM <t> WHERE <cat> = getvariable('<cat>') GROUP BY <date> ORDER BY <date>;
SELECT <cat2>::XAXIS, sum(<measure>)::BARCHART, '<takeaway>'::TITLE
FROM <t> WHERE <cat> = getvariable('<cat>') GROUP BY <cat2> ORDER BY 2 DESC;
SELECT 12::COL;
SELECT <cat2> AS "<Cat2>" ::TABLE, sum(<measure>) AS "Total"
FROM <t> WHERE <cat> = getvariable('<cat>') GROUP BY <cat2> ORDER BY "Total" DESC;

-- Distribution: multiselect → histogram + boxplot
SELECT DISTINCT <cat>::MULTISELECT FROM <t> ORDER BY 1;
SELECT <measure>::HISTOGRAM, '<takeaway>'::TITLE FROM <t>
WHERE (len(getvariable('<cat>')) = 0 OR list_contains(getvariable('<cat>'), <cat>));
SELECT <cat>::XAXIS, <measure>::BOXPLOT, '<takeaway>'::TITLE FROM <t>
WHERE (len(getvariable('<cat>')) = 0 OR list_contains(getvariable('<cat>'), <cat>));
```
<!-- assist:end -->
