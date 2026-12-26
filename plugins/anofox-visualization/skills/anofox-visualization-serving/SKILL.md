---
name: anofox-visualization-serving
description: >
  Serve and deploy anofox-visualization dashboards: anofox_serve (the
  authoring builder on the live session), anofox_serve_dashboards (locked,
  read-only serving of a folder of .sql dashboards), the standalone `serve`
  binary, their options, refresh, header comments (-- @title, -- @param, …),
  per-viewer answers (options.state) and deployment (systemd, Docker,
  reverse proxy with TLS, replicas). Use when the user wants to "share /
  publish / host / deploy a dashboard", "serve it to my team", "put it
  behind nginx / Caddy", "run it in Docker / Kubernetes", "open the builder
  on my data", asks whether serving is safe or how to refresh served data,
  or gets "nothing is serving on port", "already serving", 421 / 503 / 413.
  Login, row-level security and embedding: the access-control skill.
version: 2026.12.26
user-invocable: false
---

# Anofox Visualization — Serving and Deployment

**Extension:** `anofox_visualization` C-API build (a release file, or `duckext/scripts/build-native.sh --release`; the community build has no serving functions) | **Binaries:** `serve`, `dashboard` | **Docs:** `docs/secure-serving.md`, `docs/deployment.md` | **Login / policies:** the access-control skill

## Which mode

| | Authoring | Locked, full UI (A) | Static render (B) |
|---|---|---|---|
| Start | `SELECT anofox_serve(port);` or `serve <db>` | `SELECT anofox_serve_dashboards(dir, port[, options]);` | `serve --dashboards <dir> [--init setup.sql]` |
| For | you, on this machine | consumers, interactive | consumers, static |
| UI | full builder, SQL editor, **Explore data** | the real client, no editor, no Explore | server-side SVG pages |
| Client sends | SQL (`POST /query`) | `{dashboard, panel, vars, page}` (`POST /api/panel`) — **no SQL** | dashboard id + whitelisted `?param=` values |
| Data | the live read-write session / file | a private read-only snapshot (refreshable); optionally one read-only data folder | `duckdb -readonly` |
| Login, policies | loopback + per-server token only | `auth` + row / column `policy` (access-control skill) | `--auth` (no policies) |

Rule of thumb: explore your own data → authoring; hand a dashboard to others → A (interactive) or B (no data API at all). Never expose authoring beyond loopback.

**In an MCP host (Claude, ChatGPT):** [flAPI](https://flapi.io) serves the dashboard as an MCP App, with this extension (also the community build) and the release's `anofox-visualization-flapi-v<version>.tar.gz` of the same version as `dashboards.ui-assets-dir`. `SELECT anofox_lint_dashboard(script)` lists what flAPI can't serve (`NULL`: nothing): inputs need constant options and one value (`::DROPDOWN`, `::BUTTONS`), setup that reads an input must be a view or macro, `-- @load` goes to the connection's `init`; name panels with `-- @name`. Guide: `docs/flapi.md`.

## Functions (extension)

| Function | Behaviour |
|---|---|
| `anofox_serve(port[, options])` | the builder on `http://127.0.0.1:<port>/?token=…` over the **current session** (its tables, attached databases, loaded extensions); opens the browser. `options`: the app bar's JSON — `name`, `tagline` (`""` hides it), `logo`, `logo_dark` (dark-theme variant; needs `logo`), `link`, `favicon`, `name_visible` (`false` = wordmark logo alone; needs a logo); images as `https://` or `data:image/…` (a file: `'data:image/svg+xml;base64,' \|\| to_base64(content) FROM read_blob('logo.svg')`). The assistant's `/assist` proxy (#740) is **opt-in**: off unless `"assist": true` (then it needs a key: `ANTHROPIC_API_KEY` or `assist_key_file`); `assist_models`, `assist_base_url`, `assist_provider` (`"openai"`: an OpenAI-compatible endpoint, a local model or a gateway; key optional, `OPENAI_API_KEY`), `assist_max_tokens`, `assist_budget_tokens_per_hour`, `assist_log`, `assist_log_content` only with it — same as `serve`'s `--assist` / `--assist-*`; needs `enable_external_access` |
| `anofox_serve_dashboards(dir, port[, options])` | every `.sql` file of `dir`: `/` lists them, `/d/<id>` opens one; snapshots the session, checks every statement, then binds |
| `anofox_serve_refresh(port)` | rebuilds the snapshot from the session's committed data and swaps it in atomically; returns `… now serves snapshot epoch N` |
| `anofox_serve_report(port, name)` | checks alert `name` now, or sends report `name` (`options.reports`, #768) now, as its fixed `report:` principal; returns `report '<name>' sent to N recipient(s)` |
| `anofox_serve_stop(port)` | stops that server, deletes its snapshot; `nothing is serving on port N` if none |

A second server on a used port: `already serving on port N`; another process on it: `could not bind …`.

```sql skip
LOAD '/opt/anofox/anofox_visualization.duckdb_extension';      -- duckdb -unsigned
ATTACH '/data/warehouse.duckdb' AS warehouse (READ_ONLY);
SELECT anofox_serve_dashboards('/etc/anofox/dashboards', 8095, '{
  "search_path": "warehouse", "hosts": ["dash.example.com"],
  "threads": 16, "duckdb_threads": 4, "memory_limit": "2GB",
  "cache_mb": 256, "timeout_ms": 10000, "refresh_s": 300}');
SELECT anofox_serve_refresh(8095);   -- fresh data now, no restart
SELECT anofox_serve_stop(8095);
```

## How a locked server behaves

- **Server-owned SQL.** Dashboards are planned at start; each statement is checked with DuckDB's parser. `vars` become typed literals (`SET VARIABLE name = 'EU'`); objects, nested lists and oversize values are `400`. `::PAGED` requests are structural (page, sort, search, column filters); the server builds the SQL with bound parameters. No `/query` (`410`).
- **Read-only snapshot.** The session's DuckDB databases are copied into a private `0700` temp directory and opened `READ_ONLY` in a separate instance with external access, extension loading and configuration locked. Foreign catalogs (Postgres, SQLite, MotherDuck) are not snapshotted: copy what the dashboards need into DuckDB tables first.
- **Per request**: a fresh connection (setup statements re-run; only `TEMP` objects), row cap, timeout. A warm connection (`warm`) skips the setup when the viewer and the variables the setup reads are the same as for an earlier request. Still prefer `CREATE TEMP VIEW` to `CREATE TEMP TABLE … AS` in setup: a table is rebuilt whenever no warm connection fits (first requests, a changed variable it reads) and each kept connection holds it in memory (`dashboard --check <folder>` warns: `folder/setup-table`).
- **Cache and single-flight**: results are cached per snapshot, keyed by dashboard, panel, every variable and the page (and the viewer's claims with `auth`); identical concurrent requests run once. `now()` / `random()` panels are cached too — `cache_mb: 0` for those.
- **Cancelled requests**: paging or scrolling a `::PAGED` table quickly cancels the superseded query (`409`, `X-Anofox-Supersede`), unless another viewer waits for it.
- **Refresh** (`refresh_s` / `anofox_serve_refresh`): atomic swap, running requests finish on the old snapshot, a new empty cache; a failed rebuild keeps the old one. Needs the snapshot's disk and memory twice while it runs. No HTTP endpoint can trigger it.
- **Reports** (`options.notify` + `options.reports`, #768): a dashboard or tab rendered on a schedule (`every monday 07:00 Europe/Berlin`, `every 15 minutes`, `init`, or SQL) as PNG/PDF and `csv:<panel>`/`json:<panel>`, sent by e-mail (SMTP, STARTTLS required, recipients in Bcc), to an HMAC-signed webhook, a Slack channel id (bot token; files uploaded as bytes; Slack Connect refused unless `allow_external`) or a Teams Workflows webhook (Adaptive Card); each report runs as one fixed `report:*` principal (reserved: no login can claim it); secrets only from env vars; `notify.run: true` on one replica. **Alerts** (`options.alerts`): a `-- @name`d panel's rows → `FIRING`/`CHANGED`/`RESOLVED` messages (once per change, `repeat_after`), state in `notify.state`; `tasks.on_failure: {"to": […]}` for failing tasks. See docs/secure-serving.md.
- **`GET /healthz`**: `{"status":"ok","dashboards":3,"epoch":1,"snapshot_age_s":4,…, "limits":{…}}` once the snapshot is ready (with `auth`: only `status` without a login).
- **URL state**: `/d/<id>?tab=<name>&v.region=EU` opens a tab with inputs / selections pre-set (values validated like input changes), so other apps and dashboards can link in.

## Deployment (`docs/deployment.md`)

- **Process**: put the start SQL in a file and run `DUCKDB=/opt/anofox/duckdb deploy/run-locked.sh /etc/anofox/serve.sql` — it keeps the DuckDB CLI's stdin open, passes `-unsigned`, exits 1 on a SERVE_SQL error; `ANOFOX_CONTROL=/run/anofox/control` makes a private FIFO for SQL such as `SELECT anofox_serve_refresh(8080);`. The CLI must be the extension's DuckDB version (1.5.6).
- **systemd**: `deploy/anofox-dashboards.service` (DynamicUser, PrivateTmp with `TMPDIR=/var/tmp` — the snapshot belongs on disk, `MemoryMax`, sandboxing).
- **Docker**: `docker build -f deploy/Dockerfile -t anofox-dashboards .`; run with `-p 127.0.0.1:8080:8080 --read-only -v /tmp`, data and dashboards mounted `:ro`, `"bind": "0.0.0.0"`; keep host and container port equal or add the host port to `hosts`.
- **Reverse proxy**: TLS and login at Caddy / nginx in front of a loopback-bound server; forward `Host` and list it in `hosts`.
- **Replicas**: requests are stateless, so N identical servers work behind a load balancer; prefer sticky routing (cancellation, cache and snapshot are per replica); health-check `/healthz` with an accepted `Host`.
- **Checklist**: attach only what the dashboards need; `memory_limit`, `duckdb_threads`, `cache_mb`, `threads`, `max_queries` set and the container / unit memory above them; `$TMPDIR` on disk; every locked dashboard has an `::ASOF` chip.

## Binaries

```sh
serve mydata.duckdb [--port 8080] [--no-open] [--theme dark]          # authoring on a database file
      [--app-name "Acme Insights"] [--app-tagline TEXT] [--app-logo logo.svg|URL] [--app-logo-dark FILE|URL] [--app-link URL] [--app-favicon FILE|URL] [--app-hide-name]
serve --dashboards dash/ --init init.sql [--db data.duckdb] [--bind 127.0.0.1] [--port 8080] \
      [--max-rows 100000] [--timeout 30] [--threads 4] [--cache 60] [--theme T] \
      [--allow-host dash.example.com] [--auth @auth.json] [--log stderr] [--audit audit.jsonl]   # static render (B)
dashboard file.sql [out.html] [--theme T] [--dark]                    # one static HTML file, no server
dashboard --svg file.sql [out.svg]                                    # the whole dashboard as one SVG
dashboard --site dash/ out-dir --data data/ --options locked.json \
      [--app web/]                                                    # publish a mode-A folder as a static DuckDB-Wasm site (#417), no server at all
```

`--init` runs once, read-write, before serving; `--cache <seconds>` is the shared render cache and the freshness knob. Try: `serve --dashboards examples/serve-dashboards/dash --init examples/serve-dashboards/init.sql`, or `examples/served/` for a locked server with cache, refresh and a data folder.

`dashboard --site` turns a mode-A folder into files any static host (GitHub Pages, S3, …) can serve: the dashboards run in the browser's own DuckDB-Wasm, looking and behaving like the locked server, but with no login and no row/column policy (`--options` takes `path_vars`/`nav_picker`/`app`/`home`/`theme`/`site_ask` only; `site_ask: {endpoint: "/api/llm", model}` offers Ask on `-- @ask on` dashboards through the operator's own same-origin model proxy, which holds the key — #941) — the data is public to anyone with the URL. With `--data <dir>` each data file is fetched once, the first time a statement names it, and kept in memory (up to 192 MB), so `TEMP VIEW`s over `read_parquet(getvariable('anofox_data') || '/x.parquet')` are fast there too; with `--data <url>` every read goes over HTTP, so read each file once into a `TEMP TABLE` instead (#830). See docs/secure-serving.md, "C. Publish as a static site".

## More, when you need it

Read only the file the task needs (paths relative to this skill):

| File | Read it when |
|---|---|
| `references/options.md` | to set or explain an option of anofox_serve_dashboards / `serve --dashboards` (limits, cache, threads, hosts, refresh, data, theme, …) |
| `references/state-and-agent.md` | for answers recorded by ::SUBMIT (`options.state`, viewer_state, export / erase) or serving a dashboard as an agent (`options.agent`) |
| `references/headers.md` | for the `-- @title`, `-- @nav`, `-- @group`, `-- @param`, `-- @requires`, … lines a served dashboard reads |

## Gotchas

1. **Community build = no serving.** Use the release / from-source C-API build (`duckdb -unsigned`).
2. **The snapshot is taken at start** (committed data only) and changes only on refresh. Heavy setup belongs in tables before serving (setup statements re-run per request). Files under `data` are read live, cached results are not: refresh or `cache_mb: 0` if files change in place.
3. **`421 Misdirected`** behind a proxy: add its public name to `hosts` (`--allow-host` for `serve`). **`503`**: `max_queries` / `max_inflight_mb` reached (the browser retries twice). **`413`**: raise `max_response_mb` or aggregate.
4. **Unqualified names don't resolve** after `USE warehouse`: pass `search_path`, qualify the tables, or create views in the main database.
5. **Inputs, tabs, cross-filter, `::PAGED` and downloads** work in authoring and A; the static `dashboard` HTML and mode B render panels only.
6. **Themes**: `--theme` / `options.theme` is only a default; a dashboard's `::THEME` wins. A `read_text` theme file must be readable when the snapshot is taken.
   **App bar** (the builder's name / tagline / logo per installation, not a dashboard's `::BRAND`): `--app-*` flags, `anofox_serve(port, options)`, or `app-config.json` next to `index.html` for static hosting (`web/app-config.example.json`). `--app-logo` files must be PNG/JPEG/GIF/WebP/SVG ≤ 512 KB; `--app-hide-name` needs `--app-logo`; `--app-logo-dark` (same rules) needs `--app-logo`. Binaries never serve a `web/app-config.json` (flags / options only). Locked servers have no app bar, so `serve --dashboards` refuses `--app-*`.
7. **Lint before serving**: `dashboard --check dir/file.sql` (dashboards skill), plus `--policy policy.json` with an access policy.
8. **Telemetry of the anofox extensions is off by default.** Any anofox extension (anofox_statistics, anofox_forecast, anofox_tabular, anofox_optimize, anofox_decide) a dashboard's `-- @load` brings in, or that `serve`/`anofox_serve_dashboards` loads for it, stays silent — `anofox_visualization` defaults `DATAZOO_DISABLE_TELEMETRY` to `1` for the process before anything else can load. To opt in, set `DATAZOO_DISABLE_TELEMETRY=0` yourself, before anofox_visualization loads.
