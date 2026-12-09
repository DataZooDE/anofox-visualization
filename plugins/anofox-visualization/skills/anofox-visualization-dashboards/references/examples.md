# Worked examples and panel features

Part of the `anofox-visualization-dashboards` skill — read it for complete dashboards to start from, and for `::FIT`, `::TOOLTIP`, `::SHOW_IF`, guided steps, tours and remembered progress.

<!-- assist:begin (the builder assistant's guide: scripts/gen-assist-guide.mjs) -->
## Worked examples

```sql dashboard
-- Weekly revenue and sessions, KPIs, filterable by channel
CREATE TABLE sales AS
SELECT 'W' || lpad((w + 1)::VARCHAR, 2, '0') AS week, c.channel,
       (40 + 9 * w + 7 * c.k + (hash(w, c.channel) % 15)::INTEGER) AS n,
       round((40 + 9 * w + 7 * c.k) * c.price, 2) AS revenue
FROM range(12) r(w), (VALUES ('app', 1, 2.5), ('web', 2, 3.1), ('store', 3, 4.0)) c(channel, k, price);

SELECT 'Filter'::GROUP;
SELECT DISTINCT channel::MULTISELECT FROM sales ORDER BY channel;
SELECT 1::ENDGROUP;

SELECT 'Weekly performance'::GROUP;
SELECT sum(revenue)::MONEY, 'Revenue'::LABEL FROM sales
WHERE list_contains(getvariable('channel'), channel);
SELECT sum(n)::COMPACT, 'Sessions'::LABEL FROM sales
WHERE list_contains(getvariable('channel'), channel);
SELECT 1::ENDGROUP;

SELECT 12::COL;
SELECT week::XAXIS, channel::CATEGORY, sum(revenue)::BARCHART_STACKED, '€'::YFORMAT,
       'Revenue grows every week'::TITLE
FROM sales WHERE list_contains(getvariable('channel'), channel)
GROUP BY ALL ORDER BY week, channel;
```

```sql dashboard
-- Cross-filter: click a channel bar, the trend narrows to it
CREATE TABLE sessions AS SELECT * FROM (VALUES
  ('W1', 'app', 30), ('W1', 'web', 22), ('W2', 'app', 41), ('W2', 'web', 28), ('W3', 'app', 38), ('W3', 'web', 35)) t(week, channel, n);

SELECT channel::XAXIS, sum(n)::BARCHART, 'App brings most sessions (click a bar)'::TITLE
FROM sessions GROUP BY channel ORDER BY 2 DESC;
SELECT week::XAXIS, sum(n)::LINECHART, 'Sessions per week'::TITLE
FROM sessions WHERE COALESCE(getvariable('selected'), '') IN ('', channel)
GROUP BY ALL ORDER BY week;
```

```sql dashboard
-- A gauge of goal completion and a donut of spend by category
CREATE TABLE tasks AS SELECT 72 AS done;
CREATE TABLE expenses AS SELECT * FROM (VALUES ('rent', 1200), ('travel', 400), ('tools', 250)) t(category, spend);

SELECT 6::COL;
SELECT sum(done)::GAUGE, '0,100'::RANGE, '#e03131,#efc94c,#0ca678'::COLORS, 'Completion at 72%'::TITLE FROM tasks;
SELECT 6::COL;
SELECT category::CATEGORY, sum(spend)::DONUTCHART, 'Rent is two thirds of spend'::TITLE FROM expenses GROUP BY ALL ORDER BY 2 DESC;
```

```sql dashboard
-- Master-detail: click a SKU row, plot its monthly series
CREATE TABLE ts AS
SELECT 'SKU-' || s AS sku, DATE '2024-01-01' + to_months(m::INTEGER) AS month,
       (20 * s + 3 * m + (hash(s, m) % 9)::INTEGER) AS sales
FROM range(1, 6) a(s), range(12) b(m);

SELECT 5::COL;
SELECT 'single'::ROWSELECT;
SELECT sku AS "SKU" ::TABLE, sum(sales) AS "Total" FROM ts GROUP BY sku ORDER BY "Total" DESC;
SELECT 7::COL;
SELECT month::XAXIS, sales::LINECHART, 'Monthly sales of the selected SKU'::TITLE FROM ts
WHERE sku = COALESCE(NULLIF(getvariable('SKU'), ''),
                     (SELECT sku FROM ts GROUP BY sku ORDER BY sum(sales) DESC LIMIT 1))
ORDER BY month;
```

```sql dashboard
-- Model output from roles: coefficient forest, residuals with a GAM trend
CREATE TABLE coefs AS SELECT * FROM (VALUES
  ('area', 'ols', 3.3, 2.9, 3.7), ('area', 'huber', 3.1, 2.8, 3.4),
  ('age', 'ols', -0.9, -1.4, -0.4), ('age', 'huber', -0.8, -1.2, -0.4)) t(term, model_id, estimate, conf_low, conf_high);
CREATE TABLE fit AS SELECT i AS row_id, i::DOUBLE AS fitted, sin(i / 3.0) + (i % 5 - 2) / 4.0 AS residual,
  abs(sin(i / 7.0)) / 4 AS cooks_d FROM range(1, 60) r(i);

SELECT term::XAXIS, model_id::CATEGORY, estimate::SCATTER, conf_low::YMIN, conf_high::YMAX,
       1::FLIP, 0::REFLINE, 'Area raises the price, age lowers it'::TITLE FROM coefs;
SELECT fitted::XAXIS, residual::SMOOTH, 'gam'::SMOOTH_METHOD, 0::REFLINE,
       row_id::LABEL, 3::LABEL_TOP, cooks_d::RANK, 'Residuals vs fitted'::TITLE FROM fit;
```

```sql dashboard
-- Tabs, a 2-up row with equal heights, a formatted detail table
CREATE TABLE orders AS
SELECT DATE '2024-01-01' + INTERVAL (i) DAY AS day, (ARRAY['EU', 'US', 'APAC'])[1 + i % 3] AS region,
       100 + (hash(i) % 50)::INTEGER AS amount, (i % 7 = 0) AS late
FROM range(90) r(i);

SELECT 'Overview'::TAB;
SELECT 6::COL; SELECT 320::HEIGHT;
SELECT region::XAXIS, sum(amount)::BARCHART, 'EU leads on revenue'::TITLE FROM orders GROUP BY 1 ORDER BY 2 DESC;
SELECT 6::COL; SELECT 320::HEIGHT;
SELECT amount::HISTOGRAM, 'Order values cluster at 100–150'::TITLE FROM orders;
SELECT 'Detail'::TAB;
SELECT region AS "Region" ::TABLE, sum(amount) AS "Revenue" ::MONEY,
       round(100 * avg(late::INTEGER), 1) AS "Late share" ::PERCENT, list(amount ORDER BY day) AS "Trend" ::SPARKLINE,
       list(amount ORDER BY day) AS "By day" ::SPARKBAR,
       'Revenue by region'::TITLE
FROM orders GROUP BY region ORDER BY "Revenue" DESC;
```

```sql dashboard
-- Will we run out of stock before Christmas? (history, nested fan from Today, events, strip, story)
CREATE TABLE outlook AS
SELECT DATE '2026-11-01' + INTERVAL (i) DAY AS day,
       CASE WHEN i <= 20 THEN 'Actual' ELSE 'Forecast' END AS series,
       400 - 9 * i + CASE WHEN i <= 20 THEN (hash(i) % 15)::INTEGER ELSE 0 END AS units,
       CASE WHEN i > 20 THEN 400 - 9 * i - 3 * (i - 20) END AS lo95, CASE WHEN i > 20 THEN 400 - 9 * i + 3 * (i - 20) END AS hi95,
       CASE WHEN i > 20 THEN 400 - 9 * i - (i - 20) END AS lo50, CASE WHEN i > 20 THEN 400 - 9 * i + (i - 20) END AS hi50
FROM range(45) r(i);
CREATE TABLE events AS SELECT * FROM (VALUES (DATE '2026-11-27', 'Black Friday')) t(day, note);
CREATE TABLE promos AS SELECT * FROM (VALUES (DATE '2026-11-24'), (DATE '2026-11-27'), (DATE '2026-12-04')) t(day);

SELECT 12::COL;
SELECT o.day::XAXIS, o.series::CATEGORY, o.units::LINECHART,
       o.lo95::BAND_LOWER, o.hi95::BAND_UPPER, o.lo50::BAND_LOWER, o.hi50::BAND_UPPER,
       e.day::XBAND_FROM, e.day + INTERVAL 3 DAY::XBAND_TO, e.note::XBAND_LABEL,
       CASE WHEN o.units < 50 THEN o.day END::MARKAREA,
       DATE '2026-11-21'::XLINE, 'reveal'::ANIMATE,
       CASE WHEN o.series = 'Forecast' THEN 'flow' END::LINESTYLE,
       CASE o.day WHEN DATE '2026-11-21' THEN 'Today: 220 units left'
                  WHEN DATE '2026-12-12' THEN 'Below 50 units from here — reorder now' END::STORY,
       0::REFLINE, 'Stock runs low by mid-December'::TITLE
FROM outlook o LEFT JOIN events e ON e.day = o.day ORDER BY o.day;
SELECT day::XAXIS, 'Promotions'::TRACK FROM promos;
```

```sql dashboard
-- Where did this quarter's profit come from? (as-of chip, switch, KPI with thresholds, bridge, bullet, funnel, drill-down, notes)
CREATE TABLE loads AS SELECT TIMESTAMPTZ '2026-10-17 06:00:00+00' AS loaded_at;
CREATE TABLE bridge AS SELECT * FROM (VALUES
  (1, 'Budget', 1200.0), (2, 'Volume', 180.0), (3, 'Price', -60.0), (4, 'Mix', 25.0)) t(i, step, keur);
CREATE TABLE attain AS SELECT * FROM (VALUES (1, 'North', 92.0), (2, 'South', 71.0), (3, 'West', 104.0)) t(i, region, pct);
CREATE TABLE funnel AS SELECT * FROM (VALUES (1, 'Visits', 48000), (2, 'Sign-ups', 6200), (3, 'Trials', 4600), (4, 'Paid', 1150)) t(i, stage, n);
CREATE TABLE sales AS SELECT * FROM (VALUES
  ('EU', 'DE', 'Berlin', 410.0), ('EU', 'DE', 'Munich', 260.0), ('EU', 'FR', 'Paris', 330.0),
  ('US', 'US', 'Boston', 520.0), ('US', 'US', 'Austin', 300.0)) t(region, country, city, revenue);

SELECT loaded_at::ASOF, 'stale=24h' FROM loads;
SELECT 'Revenue' AS metric ::BUTTONS UNION ALL SELECT 'Orders';
SELECT false AS eu_only ::TOGGLE, 'EU only'::LABEL;

SELECT 'This quarter'::GROUP;
SELECT 1345.0::METRIC, 1200.0::DELTA, 'vs budget'::DELTA_LABEL, '<1200:bad; <1300:warn; good'::THRESHOLDS,
       'Profit (k€)'::LABEL, 'Operating profit before tax, in thousand euros.'::INFO;
SELECT 'Profit beat budget by **{{gap:money}}**; the margin rule is $m = \frac{p}{r}$.'::MARKDOWN,
       'success'::CALLOUT, 145.0 AS gap;
SELECT 1::ENDGROUP;

SELECT 6::COL;
SELECT step::XAXIS, keur::WATERFALL, '€'::YFORMAT, 'Volume carried the quarter'::TITLE FROM bridge ORDER BY i;
SELECT 6::COL;
SELECT region::XAXIS, pct::BULLET, 100::GOAL, '60,85,110'::RANGE, 'South is short of target'::TITLE FROM attain ORDER BY i;
SELECT 6::COL;
SELECT stage::XAXIS, n::FUNNEL, 'A quarter of sign-ups never start a trial'::TITLE FROM funnel ORDER BY i;
SELECT 6::COL;
SELECT 'region > country > city'::DRILL;
SELECT CASE getvariable('drill_level') WHEN 'region' THEN region WHEN 'country' THEN country ELSE city END::XAXIS,
       CASE getvariable('metric') WHEN 'Orders' THEN count(*)::DOUBLE ELSE sum(revenue) END::BARCHART,
       'tween'::TRANSITION,
       'US leads; click to drill into countries and cities'::TITLE
FROM sales
WHERE getvariable('region') IN ('', region) AND getvariable('country') IN ('', country)
  AND (NOT getvariable('eu_only') OR region = 'EU')
GROUP BY ALL ORDER BY 2 DESC;
```

In the browser the Markdown placeholders and formula render, the drill chart drills on click and tweens when the buttons change; the static `--svg` / PNG output draws panels only.

```sql dashboard
-- Alternative views of one panel: lines, bars or a table over the same weekly revenue
CREATE TABLE weekly AS
SELECT 'W' || lpad((w + 1)::VARCHAR, 2, '0') AS week,
       (900 + 40 * w + (hash(w) % 60)::INTEGER) AS revenue
FROM range(10) r(w);

SELECT 'Lines' AS layout ::VIEW;           -- opens the group "layout", view 0 (the default)
SELECT 12::COL; SELECT 320::HEIGHT;
SELECT week::XAXIS, revenue::LINECHART, '€'::YFORMAT, 'Revenue by week'::TITLE FROM weekly ORDER BY week;
SELECT 'Bars' AS layout ::VIEW;            -- next alternative (repeating the alias is optional)
SELECT 12::COL; SELECT 320::HEIGHT;
SELECT week::XAXIS, revenue::BARCHART, '€'::YFORMAT, 'Revenue by week'::TITLE FROM weekly ORDER BY week;
SELECT 'Table' ::VIEW;
SELECT 'none'::TOTALS;
SELECT week AS "Week" ::TABLE, revenue AS "Revenue" ::MONEY FROM weekly ORDER BY week;
SELECT 1::ENDVIEW;                         -- optional here (end of script follows)
```

The three alternatives share one segmented switcher (button labels "Lines" /
"Bars" / "Table") in place of the panel; only the open alternative's query
runs — switching views re-runs just that one, never all three up front. The
group's id for the URL (`?view.layout=Bars`) comes from the `layout` alias on
its first marker.

**Switcher placement (opt-in, `::VIEW_PLACEMENT`)**: by default the switcher
draws its own row above the card (`'row'`, same as leaving it out). Put
`SELECT 'header'::VIEW_PLACEMENT;` directly before the group's first `::VIEW`
marker (it can stack after `::COL`, like any other next-panel modifier) to
move it into the card's own title row instead, right-aligned and compact —
only when every alternative is exactly **one** panel (the three-alternative
example above would not qualify: each alternative is one panel there too, so
it does). With more than one panel in any alternative, `--check` warns
(`view-placement/not-single-panel`) and it falls back to `'row'`. The title
wraps before the buttons do; below a minimum card width the buttons fold
into a labelled `<select>`. Static output (`--svg`, the CLI, the script-free
served page, ⤓ HTML export) is unchanged either way — it always shows just
the default alternative, with no switcher at all.

### Fit to screen (`::FIT`)

For a wall display or a one-screen overview, put `SELECT 'fit'::FIT;` right after the `::TAB` (or `::SUBTAB` / `::VIEW`) that should fill the browser window: its rows of panels share the height under the app and tab bars in their `::HEIGHT` ratio, charts are redrawn at that size, tables / `::PAGED` scroll inside their panel. A KPI-only row (a `::GROUP` of `::METRIC`s, or a row of bare KPI tiles) is the exception: it keeps its own natural height (~96 px plain, ~36 px `'compact'::KPI_SIZE`) instead of sharing — put `::HEIGHT` right before the `::GROUP` to opt it back in, like a chart row. Only that section fits, only while it is shown; tabs without `::FIT` scroll as usual. In a `::SUBTAB` / `::VIEW`, only that pane's own panels fit (under its bar); the parent tab's panels above keep their height and the page may scroll to reach the fitted pane. With no tabs, a `::FIT` anywhere fits the whole dashboard. `?fit=1` fits the shown tab without `::FIT`, `?fit=0` never fits; phones (< 600 px) ignore it. The downloaded HTML fits itself too (scaling its drawn SVGs); a page without the app (`dashboard file.sql out.html`, `serve`'s static page) fits only a dashboard-wide `::FIT` (no tabs), in equal rows, with CSS.

```sql dashboard
-- A one-screen overview tab (no page scroll) beside a detail tab that scrolls
CREATE TABLE sales AS
SELECT DATE '2024-01-01' + INTERVAL (i) DAY AS day, (ARRAY['EU', 'US', 'APAC'])[1 + i % 3] AS region,
       100 + (hash(i) % 50)::INTEGER AS amount
FROM range(90) r(i);

SELECT 'Overview'::TAB;
SELECT 'fit'::FIT;                         -- this tab fills the window; rows keep their ::HEIGHT ratio
SELECT 'Totals'::GROUP;
SELECT sum(amount)::MONEY, 'Revenue'::LABEL FROM sales;
SELECT count(*)::METRIC, 'Orders'::LABEL FROM sales;
SELECT 1::ENDGROUP;
SELECT 6::COL; SELECT 320::HEIGHT;
SELECT region::XAXIS, sum(amount)::BARCHART, 'EU leads on revenue'::TITLE FROM sales GROUP BY 1 ORDER BY 2 DESC;
SELECT 6::COL; SELECT 320::HEIGHT;
SELECT day::XAXIS, sum(amount)::LINECHART, 'Daily revenue holds steady'::TITLE FROM sales GROUP BY 1 ORDER BY 1;
SELECT 'Detail'::TAB;                      -- no ::FIT: scrolls as usual
SELECT region AS "Region" ::TABLE, sum(amount) AS "Revenue" ::MONEY, 'Revenue by region'::TITLE
FROM sales GROUP BY region ORDER BY "Revenue" DESC;
```

Keep a fitted tab small: if a panel would get under ~120 px the tab scrolls instead (with a notice). `dashboard --check` warns ahead of time — `layout/fit-too-many` (more rows than a 1366×768 screen holds — for a sub-tab / view, only its own panels count; aim for ≤ ~4 rows: a KPI strip and two rows of charts) and `layout/fit-ambiguous` (a `::FIT` before the first `::TAB` of a tabbed dashboard, twice for one tab, or cast beside a panel's columns instead of its own statement).

### Tooltips (`::TOOLTIP`, `::TOOLTIP_FORMAT`, `::TOOLTIP_HEADER`, `::TOOLTIP_MODE`)

Extra fields and your own wording in a chart's hover tooltip (bar, column, line, area, scatter):

```sql dashboard
CREATE OR REPLACE TEMP TABLE sales AS
SELECT * FROM (VALUES ('EU', 1200.0, 30), ('US', 1800.0, 41), ('APAC', 900.0, 22)) v(region, revenue, units);
SELECT region ::XAXIS, revenue ::BARCHART, '€'::YFORMAT,
       units AS "Units" ::TOOLTIP,                      -- shown on hover only, never plotted
       '{x}: {y} for {Units} units'::TOOLTIP_FORMAT,    -- the line per point
       'Region {x}'::TOOLTIP_HEADER,                    -- the header
       'US sells the most'::TITLE
FROM sales ORDER BY revenue DESC;
```

Placeholders: `{x}`, `{y}`, `{series}` and a `::TOOLTIP` alias, each with an optional format after `:` — a `::YFORMAT` keyword (`{y:€}`, `{share:percent}`), decimals (`{y:.1f}`) or a strftime pattern for a date (`{x:%d %b %Y}`). `'single'::TOOLTIP_MODE` lists only the hovered mark, `'split'` puts a label beside each series' point on a line chart's crosshair, `'none'` turns the tooltip off (`'shared'`, the default, lists every series at the x). `--check` flags an unknown placeholder (`tooltip/unknown-placeholder`), a bad decimals format and an unknown mode.

### Show a panel only when … (`::SHOW_IF`)

`SELECT cond::SHOW_IF;` is its own preceding statement (like `::COL`/`::EMPTY`): the **next** panel — or whole `::GROUP` box, to its matching `::ENDGROUP` — shows only while `cond` is the BOOLEAN `TRUE` (`FALSE`/`NULL`/no row/a non-boolean/an error all hide it, re-checked on every run). A quiz pattern: give a `::DROPDOWN` an empty first option (it defaults to its first option, so check `<> ''`, not `IS NOT NULL`):

```sql dashboard
SELECT v AS q1 ::DROPDOWN, l ::OPTION_LABEL, 'Which check sees concept drift?' ::LABEL
FROM (VALUES (1, '', '— choose —'), (2, 'input drift', NULL), (3, 'measured error', NULL)) t(o, v, l) ORDER BY o;

SELECT getvariable('q1') <> '' ::SHOW_IF;                -- only after an answer
SELECT CASE getvariable('q1') WHEN 'measured error' THEN '**Right.**'
            ELSE 'Not quite — try again.' END ::MARKDOWN;
```

A hidden panel loses its grid slot (no blank card); a hidden input keeps its variable's value. Stacked `::SHOW_IF`s AND together; modifiers (`::COL`, `::HEIGHT`, `::EMPTY`, `::ROWSELECT`, table options, `::SELECT_AS`, `::DRILL`) right before the condition travel with its target, so they never leak onto the next panel. `::TAB`/`::SUBTAB`/`::VIEW`/`::ENDGROUP`/`::FIT`/`::COLUMNS`/chrome can't be a target (`show_if/bad-target`) — use `-- @requires` for those. **Not access control**: on a locked server the hidden statement still answers `/api/panel`. `--check` also flags a condition beside other roles (`show_if/not-alone`), one that reads no variable (`show_if/constant`), a `getvariable()` this dashboard never sets (`show_if/unknown-variable`), and — under the defaults used while checking — a non-boolean cell or no row at all (`show_if/not-boolean` / `show_if/no-row`).

### Guided steps (`::GUIDE_STEP`)

`SELECT 'Name' AS id ::GUIDE_STEP;` opens the next step of a guided sequence (onboarding, a tutorial): Back/Next, a progress strip ("Step n of N"), and — unlike `::VIEW` — its markers are *not* consecutive: everything after one belongs to that step, up to the next marker or the group's close (the next `::TAB`, a `::SUBTAB`, or end of script). Add `::GATE`/`::GATE_MESSAGE` columns on the marker to hold Next until a condition is met:

```sql dashboard
SELECT 'The three doors' AS lesson ::GUIDE_STEP;
SELECT '**Scenario**: a model''s accuracy drops. Is the *input* drifting, or the *relationship* itself?' ::MARKDOWN;

SELECT 'Check your understanding' ::GUIDE_STEP,         -- the gate lives on the SAME step as its own quiz
       getvariable('q2') = 'measured error' ::GATE,
       'Answer correctly above to continue' ::GATE_MESSAGE;
SELECT v AS q2 ::DROPDOWN, l ::OPTION_LABEL, 'Which check sees concept drift?' ::LABEL
FROM (VALUES (1, '', '— choose —'), (2, 'input drift', NULL), (3, 'measured error', NULL)) t(o, v, l) ORDER BY o;
SELECT getvariable('q2') <> '' ::SHOW_IF;
SELECT CASE getvariable('q2') WHEN 'measured error' THEN '**Right.**' ELSE 'Not quite — try again.' END ::MARKDOWN;

SELECT 'Drift sandbox' ::GUIDE_STEP;
SELECT 'A sandbox you only reach once the quiz is right.'::MARKDOWN;

SELECT 'Wrap-up' ::GUIDE_STEP;
SELECT 'Nice work — you can revisit any step from the list above.' ::MARKDOWN;
```

The step variable (`lesson` above; `step`/`step_2`/… for unnamed groups) is an ordinary `getvariable()` name, readable from any panel and carried in the URL as `?v.lesson=n`; list it in `-- @vars` if the dashboard declares one. The gate uses the same fail-closed rule as `::SHOW_IF` (`FALSE`/`NULL`/no row/non-boolean/an error all hold Next closed). It's common for a gate to read its own step's quiz (the shape above) — both the interactive browser and `dashboard --check` check that reading with the quiz's own input default already bound, so the canonical pattern lints clean. The step list lets a viewer jump to any step up to the furthest one whose gate holds, and clamps a URL/seed asking for one beyond that. **Not access control**: `/api/panel` answers every step's statement whether its gate holds or not. A `::GUIDE_STEP` marker closes an open `::VIEW` group / `::GROUP` box, like a `::TAB` does; it can't open inside a `::SUBTAB` (`step/inside-subtab`) — a sequence is a sibling of `::SUBTAB` under a `::TAB`, never nested in one. Static output (`--svg`, the CLI HTML, the script-free served page, ⤓ HTML export) flattens the sequence: every step draws in order under a "Step n of N · Label" heading, gates ignored.

### Guided tours (`-- @tour`)

A client-side walkthrough over a dashboard's *existing* panels — a spotlight + callout per step, Back/Next/Done — for onboarding and product tours. Unlike `::GUIDE_STEP` it adds no panels; it lives entirely in header comments, next to `-- @title`, and targets statements by their `-- @name`:

```sql skip
-- @tour cockpit_intro Cockpit in three steps
--   page: This page lists every monitored model and what to do next.
--   severity_kpi: This is a model's severity.
--   status_table: Click a model to open its Model Monitoring page.
-- @tour_autostart cockpit_intro
```

`id` matches `^[A-Za-z_][A-Za-z0-9_-]{0,63}$`; its steps are the comment lines *directly following* it (`--` + two spaces or a tab + `target: text`) — a blank line, or any other header line, ends the block. `target` is `page` (a centred callout, no spotlight — for an intro/outro) or a `-- @name` on this dashboard; `text` is up to 400 characters, shown as plain text only (never Markdown/HTML). Up to 20 steps per tour, 10 tours per dashboard. Start it with `?tour=<id>`, the toolbar's **🧭 Tour** button, or once per browser with `-- @tour_autostart <id>` (never during a preview or in the ⤓ HTML export). The tour opens whichever tab/sub-tab/`::VIEW` pane a target sits in, like a click would; a target inside a `::GUIDE_STEP` pane is only opened when that step is reachable (a tour never bypasses a `::GATE`); an unknown or hidden (`::SHOW_IF`/`-- @requires`) target is skipped. **Not access control**: like `::SHOW_IF`, it only changes what the page shows for a moment. `--check` reports `tour/bad-id`, `tour/duplicate-id`, `tour/unknown-panel`, `tour/autostart-unknown` (errors) and `tour/empty`, `tour/long-text`, `tour/too-many-steps`, `tour/too-many`, `tour/stray-step` (warnings).

### Remembering progress for a signed-in viewer (#525)

Both patterns above default to `localStorage` (per browser). On a server with `options.state` (`::SUBMIT`), a signed-in viewer's progress can be remembered across devices instead — no new endpoint, Next still pure navigation. **Tour already seen**: give the done-marking `::SUBMIT` the *same id as the tour* and gate it "record once" (`WHERE NOT EXISTS (SELECT 1 FROM viewer_state WHERE submit = '<tour id>')`); once clicked, that panel's absence (zero rows) tells the browser to skip `-- @tour_autostart` next time — keep that panel out of a hidden tab/step, or "not lazily rendered yet" looks the same as "already done". **Resume a guide step**: record each gated step with its own `::SUBMIT` (`WHERE <the step's own gate> AND NOT EXISTS (SELECT 1 FROM viewer_state WHERE submit = 'step2_done')`), then on the intro show a `::SHOW_IF`-gated `::MARKDOWN` link back to it (`[Resume →](?v.lesson=2)`) — the same `?v.<name>=n` the step strip already writes. See `docs/DOCS.md`'s "Remembering progress" section for the full worked example.
<!-- assist:end -->
