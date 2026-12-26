# Dashboards in an MCP host, through flAPI

[flAPI](https://github.com/DataZooDE/flapi) serves SQL as REST APIs and MCP tools. Since v26.12.20 it also serves
dashboards as MCP Apps: a host such as Claude or ChatGPT shows the dashboard in the chat, the viewer uses its tabs and
inputs, and the model can open it, change its view and read its panels. flAPI does the serving, the login and the queries;
anofox-visualization plans the dashboard and draws it (#1580).

## Set up

You need three things of one release, all with the same version:

1. **flAPI** v26.12.20.1 or newer.
2. The **extension** `anofox_visualization` for flAPI's DuckDB (2.0.1): the community build, or the full toolkit. Only the
   community build has the SVG fallback.
3. The **renderer bundle** `anofox-visualization-flapi-v<version>.tar.gz` from the
   [release](https://github.com/DataZooDE/anofox-visualization/releases) (from source:
   `scripts/release/build-flapi.sh`), unpacked: `tar -xzf … --strip-components=1 -C ui-assets`.

flAPI refuses to start when the version in the bundle's `manifest.json` is not that of the extension
(`SELECT anofox_visualization_version()`).

```yaml
# flapi.yaml
dashboards:
  ui-assets-dir: ./ui-assets
connections:
  sales:
    init: |
      INSTALL anofox_visualization FROM community;
      LOAD anofox_visualization;
    properties:
      path: ./sales.duckdb
mcp:
  enabled: true
```

```yaml
# dashboards/sales.yaml, next to the dashboard sales.sql
dashboard:
  id: sales
  source: sales.sql
  connection: [sales]
  redact-columns: [margin]
```

`flapi --config flapi.yaml --validate-config` runs the check below on every dashboard and names what it can't serve.

## What a dashboard may use

Charts, KPIs, tables, tabs, text, themes and layout work as elsewhere. flAPI runs each panel by itself in a new
session: first the setup, then the viewer's choices, then the panel. It knows variables of one value only. So
`anofox_lint_dashboard` refuses, with the panel's name:

| Code | What | Instead |
|---|---|---|
| `flapi/input-from-data` | an input whose options come from a table | `FROM (VALUES ('north'), ('south')) t(region)` |
| `flapi/one-value` | inputs of several values: `::MULTISELECT`, date ranges, a brush, `multi` selections | `::DROPDOWN`, `::BUTTONS`, one variable per bound |
| `flapi/setup-reads-viewer` | a `CREATE TABLE … AS` or `SET VARIABLE` that reads an input: it runs before the viewer's choice is set | a view or a macro, which read it later |
| `flapi/null-option` | an input with the option `NULL`, which a view can't carry | `''` or `'all'` |
| `flapi/unknown-variable` | a `getvariable('x')` that no input, click, `-- @param` or `SET VARIABLE` sets | declare it |
| `flapi/variable-name` | a variable name that flAPI can't set | at most 64 letters, digits and `_` |
| `flapi/load` | `-- @load <ext>` | `LOAD <ext>` in the connection's `init` |
| `flapi/requires` | `-- @requires` | leave it out |
| `flapi/server-only` | what needs anofox's own server: `::SUBMIT`, `viewer_state`, … | [the locked server](secure-serving.md) |
| `flapi/setup` | setup that can't run for every request (`CREATE … IF NOT EXISTS`, `ATTACH`, …), or writes to a table the script did not create | the message says what |
| `flapi/many-columns` | a chart's columns whose names the plan can't tell: `*` next to a named column, `COLUMNS(…)`, `unnest(…)`, `#2`; any `UNION … BY NAME` | select them by name, from a subquery or view if need be |
| `flapi/tab` | a tab whose title comes from data, or is that of another tab | a constant title of its own |

A `SET VARIABLE x = 'south'` for an input `x` is left out: the input's own default counts.

Errors of `dashboard --check` that show without the data are reported too. Warnings don't stop flAPI:
`flapi/unnamed-panel` (name panels with `-- @name`, else the model sees `panel_7` and the number moves),
`flapi/duplicate-column` and `flapi/packed-rows` (columns `redact-columns` can't match), `flapi/setup-reads-viewer`
(when the variable's name is computed).

## What the viewer gets

- **Never the SQL.** The page gets the layout, the constant texts and the rows flAPI answers with; not a query, a table
  name or a path. Tab titles, option lists and other constants are in the page for everyone who may open the dashboard.
- **`redact-columns`** match a column by the name in your `SELECT` (its alias). So an expression needs an alias (without
  one it goes out as `c0`, `c1`, …), and a column that a view renames is matched by its new name only. What you make of a
  redacted column shows it: a text, a sum, a struct, a list, `SUMMARIZE`. A constant you write into the `SELECT` is
  layout, not data, and stays in the page under any name.
- **Row limit.** flAPI cuts a panel at `max-rows` (default 1000); a line under the page names the panels.
- **Whole numbers beyond 2^53** lose their last digits, as everywhere in JSON: cast them to `VARCHAR`.
- **Maps** load their boundaries from the bundle; tile backgrounds are off.

## Without WebAssembly

When the host blocks WebAssembly, flAPI shows its own plain controls, the tab as an SVG
(`anofox_render_dashboard_svg`) and its tables as HTML. The extension runs the tab's queries for the picture itself, so
it must know which columns are redacted. flAPI v26.12.20.1 doesn't say so yet, and the function then refuses to draw; it
needs a newer flAPI. A chart that uses a redacted column is replaced by a note.

## The functions

| Function | Returns |
|---|---|
| `anofox_lint_dashboard(script)` | what flAPI can't serve, as a JSON list of `severity`, `panel`, `message`, `code`; `NULL` when nothing |
| `anofox_plan_dashboard(script)` | tabs, panels with their SQL, variables and setup, as JSON (flAPI's contract 1.0) |
| `anofox_render_dashboard_svg(script, tab, view)` | one tab as SVG; community build only |
| `anofox_visualization_version()` | the version, as in the bundle's `manifest.json` |

The layout travels in the first panel's `roles` as `__anofox`. That key is the renderer's own; don't build on it.

## Test

`scripts/flapi-e2e.mjs` runs a real flAPI, the extension and the bundle, with Chromium as the host; CI runs it on every
pull request (job *web e2e*).
