# Themes, branding and locale

Part of the `anofox-visualization-dashboards` skill — read it for `::THEME`, brand colours and logo, `::LOCALE`, number and date formats, `-- @name`.

<!-- assist:begin (the builder assistant's guide: scripts/gen-assist-guide.mjs) -->
## Themes, branding and locale

One theme styles the whole dashboard — charts, cards, tabs, KPI tiles, tables, inputs, tooltips — in every output (browser, `serve`, locked pages, `dashboard` HTML / `--svg`, exports). Directives are dashboard-level: put them at the top; the last one of each kind wins.

```sql dashboard
SELECT 'Sales cockpit'::DASHBOARD_TITLE;
SELECT 'ACME Analytics'::BRAND;
SELECT 'colorblind+dark'::THEME;   -- Okabe-Ito palette; dark when the viewer prefers dark
SELECT 'de-DE'::LOCALE;            -- 1.234,5 · 12.400 € · 12,5 % · Okt. 2026

CREATE OR REPLACE TABLE sales AS SELECT * FROM (VALUES
  ('North', 1200.5), ('South', 950.25), ('West', 610.0)) t(region, revenue);

SELECT 'Revenue'::SECTION;
SELECT 'Totals'::GROUP;
SELECT sum(revenue)::MONEY, 'Revenue'::LABEL FROM sales;
SELECT count(*)::METRIC, 'Regions'::LABEL FROM sales;
SELECT 1::ENDGROUP;
SELECT region::XAXIS, sum(revenue)::BARCHART, 'Revenue by region'::TITLE
FROM sales GROUP BY ALL ORDER BY 2 DESC;
```

- **Default look**: graphite + electric blue (cool grey page, flat white cards) — the built-in `light` (aliases `default`, `datazoo`). `colorblind` (Okabe-Ito palette) is a built-in theme too, never implied.
- **Variant.** No `::THEME`, or `'x+dark'`, follows the viewer (OS setting, the 🌙 toggle, `?theme=dark`); `'light'` / `'dark'` / `'print'` alone pin it. Charts are re-rendered dark, not just the cards.
- **A corporate theme** is a JSON object (`{"extends":"light","palette":[…],"colors":{"accent":"#0b5fff",…},"chrome":{"negatives":"parens","zero":"dash",…},"brand":{…},"dark":{…}}`) — from a file (`SELECT content::THEME FROM read_text('acme.json')`), a table (`SELECT to_json(t)::THEME FROM themes t WHERE name = 'acme'`) or inline. Colours must be `#rrggbb`; unknown keys are an error. Full key list: `docs/DOCS.md` → *Themes*.
- **Another currency than the locale's** (euro amounts on an English dashboard, CHF beside EUR): `SELECT sum(amount_eur)::MONEY, 'Revenue'::LABEL, 'EUR'::CURRENCY_CODE FROM sales;` → `€889,560`; the same on a `::TABLE` (its `::MONEY` columns) or a chart (its y axis, when it has no `::YFORMAT`). One code per panel, beside the value — a statement of its own formats nothing.
- `dashboard --check` reports `theme/unknown`, `theme/multiple`, `locale/unknown`, `currency/unknown`, `currency/alone`, `money_scale/bad-value`, `period/bad-spec`, `kpi/bad-delta-format`, `kpi/no-delta`, `kpi/sparkline-not-list`, `chrome/bad-url` (logos: relative, `https:` or `data:image/`).
- For interactions it reports `interaction/bad-value` (a malformed `::SELECT_AS` / `::DRILL` value), `interaction/evidence-no-network` (an `'… evidence'::SELECT_AS` with no Bayesian network right after it), `interaction/name-clash` (an input, a `::SELECT_AS` and a `::DRILL` level writing the same variable — rename one), `interaction/rowselect-shared-name` (two `::ROWSELECT` tables whose first column ends up with the same name — a click in either toggles both) and `link/bad-url` (a `::LINK` that is not `#tab`, `?…`, a path or http(s)); it primes `::SELECT_AS` / `::DRILL` variables to "nothing selected / top level" like the browser. When the sharing is deliberate (several registers fanning in to one detail panel, or a dropdown and a `::ROWSELECT` meant to hand a selection to each other), put `-- @shared <name>` directly above the `::ROWSELECT` / `::SELECT_AS` / `::DRILL` / input statement that would otherwise be flagged — `--check --strict` then skips both lints for just that name, everything else still checked. A `-- @shared` name the statement doesn't itself set (a typo) is flagged on its own: `interaction/shared-unused`.
- `dashboard --themes` lists the built-ins; `dashboard file.sql --theme dark` / `serve … --theme T` set a default the script's `::THEME` overrides.
- **Stable names**: `-- @name <name>` directly above any statement that draws something (a panel, an input, a `::GROUP` box, a `::TAB`/`::SUBTAB` button, a `::VIEW` switcher, a `::LABEL`/`::SECTION` heading) tags its element `data-dp-name="<name>"` — a stable e2e selector and a guided tour's target (`-- @tour`, below). `name` matches `^[A-Za-z_][A-Za-z0-9_-]{0,63}$`, unique per dashboard; `page` is reserved. `--check` reports `name/bad`, `name/reserved`, `name/duplicate` (errors) and `name/not-drawn` (a name on setup or an invisible directive).
<!-- assist:end -->
