# Decisions (anofox_optimize)

Plot the `opt_*_by` long forms, not the solver STRUCTs. Several `algorithms := […]` become a panel each.

| Producer | Macro |
|---|---|
| `opt_schedule_by` | `schedule` |
| `opt_pack_by`, `opt_wave_by`, `opt_pack_vector_by` | `assignment` |
| `opt_knapsack_by`, `opt_knapsack_md_by`, `opt_assortment_by` | `selection` |
| `opt_sequence_by` | `sequence` |
| `opt_portfolio_by` | `weights` |
| every `opt_*_objectives_by` | `summary` |
| `opt_mckp_by` | `choice`: a row per unit, the chosen option named, budget use below |
| `opt_lotsize_by` | `plan`: a panel per item, production bars, inventory and demand lines, backlog below zero |
| `opt_transport_by` | `flow`: source × sink heatmap, underserved sinks marked |

- `opt_pack_vector_by` and `opt_knapsack_md_by` return a row per item **and** `dim`: filter to one `dim`.
- Say "optimal" only where `guarantee = 'exact'`.
- A Gantt from your own table: `resource, task, start, end`, optional `due`, `status` (`on time` / `late`), `model_id` (up to 6). A capacity is a line, or a mark per bin when it varies.

```sql
LOAD anofox_optimize;
CREATE TABLE cartons AS SELECT 'c' || i AS carton, 120 + (i * 97) % 400 AS size FROM range(12) t(i);
SELECT anofox_plot(t) FROM opt_pack_by('cartons', 'carton', 'size', 1000.0, algorithms := ['next_fit', 'bin_completion']) t;

CREATE TABLE levers AS SELECT 'w' || u AS site, 'plan ' || o AS lever, (o * 20 + u)::DOUBLE AS cash, (o * 30 + u * 3)::DOUBLE AS saving
FROM range(4) a(u), range(3) b(o);
SELECT anofox_plot(t) FROM opt_mckp_by('levers', 'site', 'lever', 'saving', ['cash'], budget := [90]) t;
```

A process or pipeline is a **diagram** from two tables. Nodes: `id`, optional title, mainstat, status, lane; edges: `source, target`, optional value, label. Options `direction := 'LR' | 'TB'`, `edge_routing := 'orthogonal'`, `format := 'compact'`.

```sql
CREATE TABLE stages AS SELECT * FROM (VALUES ('in', 'Ingest', 10000, 'ok'), ('mon', 'Monitor', 412, 'alarm')) t(id, title, mainstat, status);
CREATE TABLE links AS SELECT * FROM (VALUES ('in', 'mon', 412)) t(source, target, value);
SELECT anofox_plot_diagram(n, edges := (SELECT list(e) FROM links e)) FROM stages n;
```
