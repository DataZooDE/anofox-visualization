# Per-viewer state and agent mode

Part of the `anofox-visualization-serving` skill — read it for answers recorded by ::SUBMIT (`options.state`, viewer_state, export / erase) or serving a dashboard as an agent (`options.agent`).

## Per-viewer state (`options.state`, #517)

The one write path on an otherwise read-only server: a dashboard with a
`::SUBMIT` button (dashboards skill) and `options.state` naming it gets
`POST /api/submit`, append-only, one JSON-Lines record per click (never a
new table, never SQL doing the writing). Requires `auth`; neither an API
key nor an embed link without its own `user` can submit (`403`, a shared
identity can't be held individually accountable). A dashboard in
`dashboards`/`read`/`trainers.dashboards` additionally gets
`viewer_state`/`viewer_state_latest` temps at query time — the signed-in
viewer's own rows, or every viewer's for a named trainer group — scoped by
what's inserted into that connection, never a `WHERE` filter.

Retention and data-subject requests are the operator's job, offline (both
refuse while a server still has the file's `flock`):

```sh
dashboard state export state.jsonl --user alice@example.com --format csv --out alice.csv
dashboard state erase  --user alice@example.com state.jsonl              # dry run
dashboard state erase  --user alice@example.com state.jsonl --yes        # actually erase, audited
```

`export`/a dry-run `erase` open the store read-only (never mutate it); `--out`
refuses to overwrite a file that already exists (`--force` to allow it) and
never follows a symlink. `--user` matches `claims.user` exactly and
case-sensitively, and must not be empty.

Full contract, limits and threat model: `docs/secure-serving.md` →
"Per-viewer state"; the `::SUBMIT`/`viewer_state` SQL side is the
dashboards skill's "Recording a viewer's answers".

## Agent mode (`options.agent`, #863, #194)

A locked server can answer only a dashboard's declared questions — no UI, no `/api/panel`, no model. Routes: `GET /api/agent` (the questions and slots), `POST /api/agent/answer`, `/healthz`, and with `agent.mcp` an MCP server at `POST /mcp`.

```sql skip
-- @vars supplier
SELECT name AS supplier ::DROPDOWN FROM suppliers ORDER BY 1;
-- @question How reliable is {supplier} on delivery?
SELECT name AS "Supplier" ::TABLE, on_time AS "On time %" FROM suppliers WHERE name = getvariable('supplier');
```

1. `dashboard --check --agent file.sql` — the `question/*` and `agent/*` checks: the question text ends in `?`, holds no link or instruction-like phrasing, the panel lists its columns, every slot is in `-- @vars`.
2. `dashboard --publish file.sql --out /srv/agent/<id> [--mapping views.sql --contract contract.sql]` writes the bundle (`agent.json`, `mcp-tools.json`, `capabilities.md`, `questions.jsonl`, a copy of the `.sql`, the mapping) and prints its `sha256:` digest.
3. Options: `{"auth": {…}, "policy": "/etc/anofox/policy.json", "agent": {"dashboard": "<id>", "bundle": "/srv/agent/<id>", "digest": "sha256:…", "max_rows": 50, "mcp": {"resource": "https://…/mcp"}, "mapping": {…}, "drift": {"principal": {"user": "drift-job", "claims": {…}}, "ranges": "/var/lib/anofox/<id>-ranges.json"}}}`.

The start is refused without `auth`, with `ask` on, with `log_vars: "values"`, with telemetry on, without an explicit `options.policy` (outside the bundle) or `"policy": "none"`, and when the bundle isn't the served dashboard's: a hand-edited `agent.json`, a `policy.json` in it, another mapping, or a digest other than the pinned one. A reload serving another `.sql` text answers 503 until a new bundle is published, pinned and started. `agent.drift` runs every question after each snapshot build as `principal` (aggregates only, compared with the release ranges; `"record": true` writes them once) and switches off a drifted one. `dashboard --conform contract.sql --views views.sql --db source.duckdb` checks a customer mapping onto a canonical contract (`-- @schema <contract>` on the dashboard). See `docs/secure-serving.md`, *Agent mode*.
