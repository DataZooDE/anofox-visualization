# Dashboard header comments

Part of the `anofox-visualization-serving` skill — read it for the `-- @title`, `-- @nav`, `-- @group`, `-- @param`, `-- @requires`, … lines a served dashboard reads.

## Dashboard header comments

```sql skip
-- @title Which regions are behind plan?
-- @nav Regions vs plan
-- @group Sales / EMEA
-- @tags  plan, regions
-- @description Revenue against plan per region, month by month.
-- @owner Sales controlling
-- @certified 2026-10-15
-- @load spatial
-- @param region [EU, US, APAC] = EU
-- @vars region, selected
-- @refresh 300
SELECT month::XAXIS, sum(revenue)::LINECHART, 'Revenue'::TITLE
FROM sales WHERE region = getvariable('region') GROUP BY ALL ORDER BY month;
```

`@question <text?>` (directly above a panel, not in the header) declares a question the dashboard answers as an agent (see *Agent mode*) · `@title` page title (a plain business question; provenance goes in other `--` comments, not on the page) · `@nav` a short label for the nav bar / start-page card in place of `@title` there, when the business-question title would wrap (`--check` warns about an empty or >24-character `@nav`; `@title` stays the page's own heading) · `@group` where it sits (one group, ` / ` for one sub-level; parsed by the servers, shown by the builder's library) · `@tags` labels (lower-cased, ≤10; `--check` warns about an empty or >80-character group and more tags) · `@description` one line under the title on the landing page · `@owner` who looks after it (nav tooltip, `/` list, builder sidebar) · `@certified YYYY-MM-DD` the last check: a ✓ certified badge (a bad date counts as not certified; `--check` warns) · `@load` an extension (identifiers only) · `@param` a static-mode whitelist with its default · `@vars` the variables a locked-server viewer may set · `@refresh` the page refresh interval · `-- @requires <path>` directly above one statement: a missing optional file shows "Not available" instead of an error (above a `::TAB` / `::SUBTAB`: the tab is hidden and the server never runs its panels; above a `::TRACK`: the strip is left out; `a | b` = either; `${name}` = a variable's value; with a data folder the locked server checks it before running: `${name}` only from server-side values — `anofox_data`, `path_vars`, the dashboard's own `SET VARIABLE` — and the expanded path must stay inside the folder: no `..`, `~`, URL or outside absolute path; patterns only in the literal `@requires` text, never from a variable's value; matches through a symlink out of the folder don't count; never guard a setup statement that narrows what a viewer sees with `@requires` — a viewer can skip it).

A served folder groups itself from these headers: `window.__served.nav` items are `{id, title, nav, group, tags, owner, certified}` (only what the viewer's scope allows); the nav shows the ungrouped first, then the groups, and becomes a searchable menu from 9 dashboards on, each entry labelled by `nav` when set, else `title`; the `/` landing page (locked server and `serve --dashboards`) shows them as cards grouped the same way (the `nav`-or-`title` label, description, owner, ✓ certified, updated, tags; search, tag and certified filters from 9 on), headed by `options.app` / `--app-name …` (name, tagline, logo); `options.home` / `--home <id>` makes `/` redirect to one dashboard instead. Lint the whole folder first with `dashboard --check <folder>` (`folder/duplicate-title`, `folder/bad-id`).
