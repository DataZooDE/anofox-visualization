---
title: Export and share
description: Get a dashboard out as PNG, SVG, PDF, Word, CSV, JSON or a standalone HTML file — from the page, the CLI or a locked server's export API — and share a view by link.
---

A dashboard leaves the page in four ways: a viewer downloads a chart or the whole page, a link carries the exact view, the CLI renders it without a browser, and a locked server exports it by URL.

## From the page

| What | How |
|---|---|
| A chart as **PNG**, a table as **CSV** | the **⤓** button on the panel (on hover) |
| The whole dashboard as **HTML** | **⤓ HTML**: one self-contained file, no server — hover, tabs and `::VIEW` switchers keep working offline, and a story keeps its contents and inputs (see [Layout and tabs](../layout/)) |
| A link to this exact view | **Share**: the dashboard's SQL in the URL (no server), with the open tab and the viewer state (inputs, selections, brushed ranges, `?v.*`) |
| Named views | **Views**: save the page as it is now under a name — in this browser, or per login on a locked server with `options.views` |
| Notes on a chart | **✎ Add a note** on a locked server with `options.notes`: a rule or band with text, author and day, seen by every viewer |

## From the CLI

```sh
dashboard sales.sql sales.html            # interactive HTML, one file
dashboard --svg sales.sql sales.svg --width 1200 [--dark] [--theme T]
dashboard report.md report.pdf            # a report or story, paginated (--paper, -P name=value)
dashboard report.md report.docx           # the same document for Word
dashboard --site dashboards/ public/      # a whole folder as a static site
```

`--svg` draws every panel headless into one SVG, the same picture a locked server exports. A report (`report.md`) or a story also renders as a PDF, a Word file or slides — see [Reports and documents](../reports/). See [CLI, HTML and CI](../../deploy/cli/) and [A static website](../../deploy/static-site/).

## From a locked server

With an API key or a session, `GET /api/export/…` returns pictures and rows for reports, chat cards and other tools:

| Request | Returns |
|---|---|
| `/api/export/<dashboard>.svg` | the whole dashboard; `?tab=<label>` one tab, `?width=480…4000` (default 1200), `?dark=1` |
| `/api/export/<dashboard>.png` · `.pdf` | the same as PNG (`?scale=1…4`, default 2) or a one-page vector PDF |
| `/api/export/<dashboard>/<name>.svg` · `.png` | one panel alone — the one under `-- @name <name>` — for a chat card or a report (`?width=320…4000`, default 640) |
| `/api/export/<dashboard>/<name>.csv` · `.json` | that panel's rows, without the chart-only columns (`::COLORS`, `::TITLE`, …) |

`?v.<variable>=…` sets an input, as on the page. Exports draw with the bundled fonts, so Greek, arrows and symbols such as ▲ ▼ ✓ ⚠ come out on any server.

```sh
curl -H "Authorization: Bearer $KEY" \
  "https://dash.example.com/api/export/sales/totals.png?v.region=EU&width=640" -o totals.png
```

[Exports reference →](https://github.com/DataZooDE/anofox-visualization/blob/master/docs/secure-serving.md#exports-get-apiexport-764) · [The locked server](../../deploy/locked-server/)
