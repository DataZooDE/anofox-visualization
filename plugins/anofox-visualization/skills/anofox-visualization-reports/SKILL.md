---
name: anofox-visualization-reports
description: >
  Write a report with anofox-visualization, as Quarto does but with SQL: a
  report.md (YAML front matter, Markdown prose, ```{sql} chunks with #|
  options) rendered to PDF, Word (.docx), HTML or slides by the dashboard CLI
  or on the Reports page (reports.html). Covers numbered figures and tables
  with @fig-/@tbl- cross-references, footnotes, citations and a bibliography
  (BibTeX, CSL styles), callouts, appendices, parameters, raw Typst for the
  PDF, paper and slides. Use when the user asks for a "report", a "PDF", a
  "Word document", "slides" or "a deck" from data, wants a document with
  prose around charts, or mentions report.md, .qmd or Quarto.
version: 2026.12.25
user-invocable: false
---

# Anofox Visualization — Reports

**Source:** one `report.md` | **Renders:** `dashboard report.md out.pdf | out.docx | deck.pptx | out.html` (the dashboard CLI, built with `pdf`), `--layout` for where things land, the Reports page `reports.html` (⤓ PDF, ⤓ Word) | **Docs:** `docs/DOCS.md` (search "Reports") | **Charts and roles:** the dashboards skill

A report compiles to a story dashboard: each `{sql}` chunk is the same annotated SQL a dashboard uses (`::XAXIS`, `::LINECHART`, `::TABLE`, `::METRIC`, …), so every chart the dashboards skill knows works in a chunk. The prose around the chunks carries the argument.

## Steps

1. **Write the source** (shape below): front matter, a `#` part per question the reader has, prose that states each finding before the chart that shows it, one `{sql}` chunk per figure or table, labelled when the prose refers to it.
2. **Check it**: `dashboard --check report.md` until it prints `clean — every panel plans, runs, and renders`. The report's own warnings (an `@fig-x` with no chunk, an unknown chunk option, a footnote without its definition, a citation key in no bibliography) appear on the Reports page under the pages, each at its line.
3. **Check the layout** (#1507), before any image: `dashboard report.md --layout` (pages, or slides with `format: slides`) or `dashboard report.md deck.pptx --layout` (PowerPoint's slides) prints each page or slide — what is on it, how full it is — and warnings: `page/widow-figure` (a figure pushed to the next page, leaving a gap), `table/split`, `page/near-empty`, `slide/overfull` / `slide/continued` (too much for one slide), `slide/shrunk` (a chart drawn small to fit). Fix what it reports in the `.md` (a smaller figure, a top-N table, a `##` section to split a slide, a raw ```` ```{=typst} ```` `#pagebreak()`) and run it again until it prints `no layout warnings`. `--json` gives the same as data. Look at a rendered page only when the text isn't enough.
4. **Render** the format asked for: `dashboard report.md out.pdf` (`--paper us-letter`), `out.docx`, `deck.pptx` (PowerPoint, its look from the report's `::THEME`, or from a company template: `reference-doc: brand.potx` in the front matter, the file next to the report; `# Intro {layout="Section Header" subtitle="…"}` puts that slide on the template layout of that name (`picture=` / `background-image=` take files from `assets/`); `::: {.card number=01 picture="assets/x.png"}` with a `### Title` line makes cards; a company deck as a starting point: `dashboard template check deck.pptx` (are its layouts usable?), `dashboard import deck.pptx -o dir [--template brand.potx --map layouts.txt]` (deck.md + assets/); `::: notes` … `:::` divs become the slides' speaker notes), or `out.html` (a reading column; a slide deck with `format: slides`). Done when the file is written and opens: the CLI prints `wrote out.pdf (N blocks, … KB)`.

## Boxes and arrows on slides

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

Boxes without `left=` / `top=` sit side by side in a row (the easy default for a flow); add `left= top= width= height=` (`in`, `cm`, `%`) only for a deliberate layout — a placed box takes no room in the text, so keep the text out from under it. `icon=` adds a Material Symbols icon (`icon=show_chart`, `icon=savings`, `icon=local_shipping`; names from fonts.google.com/icons) above a box's text or in a card's badge row, `icon-color=` its colour; `shape=round|ellipse|diamond`, `fill=`/`line=`/`color=` take theme names (`accent`, `muted`, `card`, `success`, `warning`, `none`) or `#RRGGBB`. Check with `dashboard report.md --layout`: it warns about `box/overlap`, `box/off-slide` and `box/covers-text`.

For a flow with more than three or four steps, or branches, write a diagram instead and let it be laid out:

````markdown
```{diagram}
flowchart LR
call[Customer calls] --> triage{Known issue?}
triage -->|yes| fix(Fix it)
triage -.->|no| expert((Expert team))
```
````

`flowchart LR` or `TD`; `[box]`, `(round)`, `((ellipse))`, `{diamond}`; `-->`, `-.->` (dashed), `-->|label|`. Its boxes fill the slide's content area (or `{diagram left= top= width= height=}`) and become ordinary boxes and arrows (ids `d1-call`, … for the first diagram), so `fill=` etc. on the fence style them all. Keep it to about eight boxes a slide; `--layout`/the warnings say when it had to shrink.

## Working with the author live

When the author has `dashboard edit report.md` open (or asks for it: they run it, it prints a URL and opens the browser), they see the report as you edit the file: every change you write to `report.md` shows in their page within a second, typeset. Edit the file in small steps, run `dashboard --check report.md` after each, and tell them what changed; they may type in the page too (it saves to the same file), so re-read the file before each edit rather than writing from memory.

## The source

````markdown
---
title: Does the onboarding call keep customers longer?
subtitle: Churn review, Q4
author: Customer team
date: today
abstract: |
  Customers who had the call cancel a third less often.
params:
  region: [All, North, South]
bibliography: refs.bib
csl: apa
---
# Findings
Churn fell after the call was introduced (@fig-churn), most in the South
[@smith2020, p. 12].[^1]

[^1]: Monthly churn, customers with at least one order.

```{sql}
#| include: false
CREATE OR REPLACE TEMP TABLE c AS SELECT * FROM read_parquet('customers.parquet')
WHERE getvariable('region') = 'All' OR region = getvariable('region');
```

```{sql}
#| label: fig-churn
#| fig-cap: Monthly churn rate, by onboarding call
SELECT month::XAXIS, churn::LINECHART, arm::CATEGORY FROM c ORDER BY month;
```

::: {.callout-warning title="Small sample"}
Only 400 customers had the call before March.
:::

## By region
```{sql}
#| label: tbl-region
#| tbl-cap: Customers and churn by region
SELECT region ::TABLE, count(*) AS customers, 100 * avg(churned) AS churn ::PERCENT
FROM c GROUP BY ALL ORDER BY 1;
```

# Data {.appendix}
How the table was built.
````

### Front matter

| Key | What it does |
|---|---|
| `title`, `subtitle`, `author`, `date`, `abstract` | the title block; `date: today` is the day it renders; `abstract: \|` keeps paragraphs |
| `params: {name: [a, b]}` | an input; the first value is the default; read it as `getvariable('name')`. The Reports page shows a choice per parameter |
| `format: slides` | 16:9 slides: a title slide, then a slide per `#` and `##` (PDF, and the CLI's HTML as a deck) |
| `paper: us-letter` (or under `format:`) | the paper: `a4` (default), `a5`, `us-letter`, `us-legal` |
| `bibliography: refs.bib` (or a list) | BibTeX or hayagriva YAML, read from the report's own folder |
| `csl: ieee` | a citation style by name (`apa` default, `ieee`, `chicago-author-date`, `harvard-cite-them-right`, …) |
| `lang`, `reference-section-title` | the citation locale; the References part's title |
| `echo: true` (or `execute: {echo: true}`) | every chunk shows its SQL |
| `group`, `tags`, `owner` | where it is listed, as for a dashboard |

### Chunk options (`#|` lines at the top of a `{sql}` chunk)

| Option | Effect |
|---|---|
| `label: fig-x` / `label: tbl-x` | numbers it ("Figure 1", "Table 1") and makes `@fig-x` / `@tbl-x` a link to it |
| `fig-cap:` / `tbl-cap:` | the caption, under a figure, above a table |
| `include: false` | runs it, shows nothing: setup |
| `eval: false` | neither runs nor shows it |
| `echo: true` | shows its SQL above its output, as a code block (a document default: `echo: true` or `execute: {echo: true}` in the front matter; a chunk's `echo: false` wins) |
| `lst-label: lst-x` / `lst-cap:` | with `echo`: numbers the code block ("Listing 1") with its caption; `@lst-x` refers to it |

A Markdown table's caption goes on the line under it: `: Caption {#tbl-x}` (numbered, `@tbl-x` refers to it). Nest lists with four spaces a level; `~~struck~~` works. On slides, a list longer than a slide goes on over *(cont.)* slides: split it with `##` instead. `slide/arrow` in `--layout` means an arrow's boxes are not both on its slide. `dashboard import` prints a line for each kind of thing it left out of a PowerPoint deck: read them and redraw what matters. Drawn shapes with text come back as `::: {.box}` and the connectors between them as `[]{.arrow from=a to=b}`; rename generated ids such as `s3-12` when you edit them. `dashboard report.md deck.pptx --embed-source` stores the Markdown and SQL in the deck, so `import` gives unchanged slides back as written; only use it when the user asks for it, since whoever has the file can read the SQL.

### In the prose

- **Parts and sections:** `#` is a numbered part, `##` a section in it; deeper headings stay in the prose.
- **Footnotes:** `[^key]` in the text, `[^key]: text` on a line of its own; they are collected in a last *Notes* part.
- **Citations** (Pandoc's syntax): `[@key]`, `[@key, p. 12]`, `[see @a; @b]`, `[-@key]` (the year only), `@key` in a sentence. Entries come from `bibliography:` files or a ```` ```{=bibtex} ```` block in the report. The works cited form a *References* part.
- **Callouts:** `::: {.callout-note}` … `:::` (also `-tip`, `-important`, `-warning`, `-caution`), with `title="…"` or a first `## Title` line inside.
- **Appendices:** `# Data {.appendix}` becomes *Appendix A: Data*, unnumbered, placed after the References and Notes.
- **Raw Typst:** a ```` ```{=typst} ```` block is passed to the PDF as written (`#pagebreak()`, `#columns(2)[…]`); the HTML and Word outputs leave it out.

## Where each feature shows

The PDF and Word come from one document model, so they match. Citations are formatted wherever the PDF typesetter runs (CLI, Reports page, servers); the dashboard builder's own story view shows them as written, by design. Reports are a separate tool from the dashboard builder: the builder shows report examples only when the installation sets `"reports": true`, so point the user at `reports.html` for editing with live pages.

A `.sql` story can carry the same title block as header lines (`-- @layout story`, `-- @author`, `-- @date`, `-- @abstract`, `-- @format slides`, `-- @paper`, `-- @appendix` above a `::TAB`), and renders to the same formats.
