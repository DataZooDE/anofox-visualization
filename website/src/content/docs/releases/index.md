---
title: Releases and upgrades
description: Where the releases are, how versions are numbered, and what to change when upgrading.
---

Releases are on [GitHub](https://github.com/DataZooDE/anofox-visualization/releases): the extension for Linux, macOS and Windows, the `dashboard` and `serve` CLIs, the web build, a signed `SHA256SUMS`. Versions are CalVer, `YYYY.M.D` (`v2026.11.9`). This site follows the latest release; [/next/](https://datazoode.github.io/anofox-visualization/next/) shows master.

## Upgrade notes

| From | Change |
|---|---|
| **v2026.12.25** | Agent skills: slides have a skill of their own, `anofox-visualization-slides`; the reports skill no longer covers them. If you copied single skill folders, copy the new one too. |
| **v2026.12.24** | Lists indented by two or more spaces are nested, and `~~text~~` is struck through, in all Markdown text (dashboards, reports, slides). Lists that used to show flat may now show nested. |
| **v2026.12.16** | `dashboard` exports (HTML, SVG, PDF, Word, PowerPoint) exit 1 when a statement failed, and name it on stderr; the file is still written. They used to exit 0. A missing optional input (`-- @requires`) is no failure. |
| **v2026.11.9** | The website is the main page; the builder moved to `/app/` (old builder links forward there). In the browser, `current_date` is run as `today()`. |
| **v2026.11.7** | Agent mode: an agent config needs `agent.bundle` and `agent.digest` (from `dashboard --publish`). |

Each release's notes list every change and the issues it closes.
