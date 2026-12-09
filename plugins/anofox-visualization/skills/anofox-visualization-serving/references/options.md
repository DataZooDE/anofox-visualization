# Locked-server options

Part of the `anofox-visualization-serving` skill — read it to set or explain an option of anofox_serve_dashboards / `serve --dashboards` (limits, cache, threads, hosts, refresh, data, theme, …).

## Locked-server options (JSON, third argument)

Unknown keys and bad values fail the start, naming the valid ones.

| Key | Default | Meaning |
|---|---|---|
| `max_rows` | 100,000 | rows per panel; exceeding it is an **error**, not truncation |
| `timeout_ms` | 30,000 | per request (query interrupted); keep the proxy's timeout above it |
| `max_body_bytes` | 64 KiB | request body |
| `threads` | 4 | HTTP workers = requests at once (16–32 is fine: cache hits are cheap) |
| `max_queries` | 4 | panel queries running at once; others wait up to `timeout_ms`, then `503` + `Retry-After` |
| `max_inflight_mb` / `max_response_mb` | 256 / 32 | results held outside DuckDB at once (`503` over it) / one response (`413` over it) |
| `cache_mb` | 64 | per-snapshot result cache; `0` = off (single-flight stays) |
| `frame_ancestors` | `'none'` (none sent with an `embed` login) | sites that may frame the pages, e.g. `["https://app.example.com"]` — set it with embed links. Pages also carry a CSP header (#252) |
| `warm` | `threads` | idle connections kept with a dashboard's setup already run, reused by requests with the same setup inputs and viewer (#388); `0` = off. Each holds its setup's TEMP tables in memory |
| `memory_limit`, `duckdb_threads` | 80 % RAM, cores | DuckDB settings of the snapshot instance, shared by all queries |
| `bind` | `127.0.0.1` | `"0.0.0.0"` in a container / behind a load balancer on another host (warns without `auth`) |
| `hosts` | loopback names | public names the proxy forwards in `Host` (else `421`); `"*"` disables the check |
| `search_path` | serving default database | where unqualified names resolve: `"warehouse"`, `"warehouse.sales"`, comma-separated. A `USE` before starting does **not** reach the server |
| `app` | none | the landing page's header: `{"name", "tagline", "logo", "favicon"}` (the app-bar settings; logo an https:// or data:image/ URL) |
| `home` | none | a dashboard id: `/` redirects to it instead of the landing page (refuses to start if it doesn't exist) |
| `attach` | `true` | snapshot every attached DuckDB database; `false` = only the current one |
| `load` | `[]` | extensions for the snapshot (`["spatial"]`) |
| `refresh_s` | — | rebuild the snapshot every *n* s |
| `data` | — | one folder the panels may read in place, as `getvariable('anofox_data')`; statements must then be queries, `SET VARIABLE` or `CREATE TEMP TABLE\|VIEW … AS <query>`; mount it read-only |
| `path_vars` | `[]` | variables used as path segments under `data` (plain names `[A-Za-z0-9_.-]`, no leading `.`, else `400`) |
| `theme` | — | default theme for dashboards without `::THEME` |
| `auth`, `policy`, `policy_key_env`, `log`, `log_vars`, `audit` | — | login, access policy and logs: access-control skill |
| `state` | — | per-viewer, append-only answers from a `::SUBMIT` button (#517); `{"path", "dashboards", "read", "trainers": {"dashboards", "groups", "users"}, "text_max_chars", "rate": {"per_minute", "burst"}, "max_per_viewer", "max_mb"}`. Requires `auth`. See "Per-viewer state" below |

```sql skip
-- a data folder: one parquet directory per forecast run, picked by a ::DROPDOWN or ?v.run=
SELECT anofox_serve_dashboards('dashboards', 8095, '{"data": "/srv/runs", "path_vars": ["run"]}');
-- in a panel:
SELECT ds::XAXIS, yhat::LINECHART, 'Forecast of the picked run'::TITLE
FROM read_parquet(getvariable('anofox_data') || '/' || getvariable('run') || '/forecast.parquet');
```
