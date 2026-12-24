---
name: anofox-visualization-slides
description: >
  Build a slide deck with anofox-visualization: a report.md with
  `format: slides` (Markdown and SQL charts) exported to PowerPoint, PDF or
  HTML by the dashboard CLI. Use when the user asks for slides, a deck, a
  presentation or a .pptx from data; wants charts people can edit in
  PowerPoint; has a company template or an existing .pptx to continue from.
version: 2026.12.25
user-invocable: false
---

# Anofox Visualization — Slides

One `report.md` with `format: slides` is the deck: the front matter makes the title slide, every `#` and `##` starts a slide. Syntax the reports skill already has (front matter, captions, citations, parameters) is there; chart roles are in the dashboards skill.

## Steps

1. **Storyline first.** Query the data, then write only the headings. Each is a **finding**: a full sentence with the number or comparison in it ("Repeat revenue is up 68 % since January"), not a topic ("Revenue"). Done when the headings read in order tell the whole story and every number in them comes from a query you ran.
2. **One exhibit per slide.** Under each heading put the one thing that proves it: a chart, a table, cards, a diagram, or up to five short bullets. Start from the nearest deck in `decks/`: `findings.md` (charts, notes, a decision), `options.md` (cards, table, process), `method.md` (diagram, box plot, columns). Done when removing the exhibit would leave the heading unproven.
3. **Check:** `dashboard --check --strict deck.md` until 0 errors and 0 warnings.
4. **Layout:** `dashboard deck.md deck.pptx --layout --json`, and fix by the table below until `warnings` is empty. It also gives each slide's `fill`.
5. **Look** at every slide: `soffice --headless --convert-to pdf deck.pptx`, then `pdftoppm -r 50 -png deck.pdf s`. For each one: does the exhibit show what the heading says, is every label readable, does nothing overlap? Without LibreOffice, render `dashboard deck.md deck.pdf` instead. Fix and go back to 3. Done when every slide has been looked at after its last change.

Tell the user the file, the number of slides, and what the export printed (charts that stay pictures, numbers stored in the file).

## Which exhibit

| The heading says | Exhibit |
|---|---|
| it rose, fell, turned | `::LINECHART` over a date, at most four series |
| A is larger than B | `::BARCHART` sorted by value; `true ::FLIP` for long names |
| the share of the whole | `::BARCHART_STACKED_PERCENT`; `::DONUTCHART` for two to four parts of one total |
| X goes with Y | `::SCATTER` |
| the spread differs | `::BOXPLOT` |
| these are the options | up to four `::: {.card number=01}` with a `### Title` |
| exact values matter | a Markdown table, up to seven rows, numbers right-aligned (`---:`) |
| this is how it works | ```` ```{diagram} ```` with up to eight boxes; it places itself |
| these two sides differ | `:::: {.columns}` with two `::: {.column width="50%"}` |
| we need a decision | bullets, then `::: {.callout-note title="Decision needed"}` last on the slide |

A chart takes a whole slide. Name the unit in `'Revenue (T€)' ::YTITLE` or with `::YFORMAT`, and put what is measured in `#| fig-cap:`; the heading is the chart's title. Text for the speaker goes into `::: notes`, not on the slide.

## Charts people can edit

`charts: editable` in the front matter (or `#| editable: true` on one chunk) writes PowerPoint charts with their numbers instead of pictures. Use it when the user wants to change charts in PowerPoint or restyle them there. Two consequences to tell them: whoever has the file can read the plotted numbers, and the charts look like PowerPoint's.

It covers bars, lines, areas, pies, donuts and scatters. A chart with `::REFLINE`, a band, `::FACET`, or bars and lines together stays a picture (`slide/not-editable`): either leave it one with `#| editable: false`, or move the extra into the heading ("October passes the 900 we can handle").

## Boxes, arrows and diagrams

For a process, a comparison or a callout drawing, use boxes and arrows instead of a chart:

````markdown
# How a call is handled
::: {#call .box}
Customer **calls**
:::
::: {#fix .box fill=accent color=bg}
We fix it
:::
[2 h]{.arrow from=call to=fix}
````

Boxes without `left=` / `top=` sit side by side in a row (the easy default for a flow); add `left= top= width= height=` (`in`, `cm`, `%`) only for a deliberate layout — a placed box takes no room in the text, so keep the text out from under it. `icon=` adds a Material Symbols icon (`icon=show_chart`, `icon=savings`, `icon=local_shipping`; names from fonts.google.com/icons) above a box's text or in a card's badge row, `icon-color=` its colour; `shape=round|ellipse|diamond`, `fill=`/`line=`/`color=` take theme names (`accent`, `muted`, `card`, `success`, `warning`, `none`) or `#RRGGBB`.

For a flow with more than three or four steps, or branches, write a diagram instead and let it be laid out:

````markdown
```{diagram}
flowchart LR
call[Customer calls] --> triage{Known issue?}
triage -->|yes| fix(Fix it)
triage -.->|no| expert((Expert team))
```
````

`flowchart LR` or `TD`; `[box]`, `(round)`, `((ellipse))`, `{diamond}`; `-->`, `-.->` (dashed), `-->|label|`. Its boxes fill the slide's content area (or `{diagram left= top= width= height=}`) and become ordinary boxes and arrows (ids `d1-call`, … for the first diagram), so `fill=` etc. on the fence style them all.

## What the checks say, and the fix

| Code | Fix |
|---|---|
| `slide/continued` | too much on one slide: split it at a second finding with a heading of its own |
| `slide/shrunk` | text above the chart: move it into the heading or the notes |
| `text/shrunk`, `text/cut` | shorten that text; a heading is at most two lines |
| `slide/not-editable` | see above |
| `slide/layout` | the template has no such layout: take a name from the list it prints |
| `slide/arrow`, `report/arrow` | both boxes must be on that slide, with these ids; a `{diagram}` avoids it |
| `box/overlap`, `box/covers-text`, `box/off-slide` | drop `left=`/`top=` so boxes make a row, or use a `{diagram}` |

## Company template

`reference-doc: brand.potx` in the front matter, the file next to `deck.md`. First `dashboard template check brand.potx`: it lists the layouts. Then `# Heading {layout="Section Header" subtitle="…"}` picks one per slide; without it, the content layout is used. Editable charts take the template's accent colours, so leave `::COLORS` out unless a colour has a meaning. The template's fonts go into `fonts/` beside the deck.

To continue an existing PowerPoint deck: `dashboard import old.pptx -o dir` writes `dir/deck.md`, its pictures and its template. Read every line it prints: each is something it left out, and yours to redraw or to tell the user about. Native charts come back as SQL with their numbers as `VALUES`; replace those with the real query when the data is at hand. Rename generated ids such as `s3-12` when you edit those boxes. `dashboard compare old.pptx new.pptx` ranks the slides by how much they differ.

`dashboard deck.md deck.pptx --embed-source` stores the Markdown and SQL in the file, so `import` gives unchanged slides back as written. Whoever has the file can then read the SQL: use it when the user asks for it.
