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
| `opt_mckp_by`, `opt_lotsize_by`, `opt_transport_by` | no macro yet: the recipes below |

- `opt_pack_vector_by` and `opt_knapsack_md_by` return a row per item **and** `dim`: filter to one `dim`.
- Say "optimal" only where `guarantee = 'exact'`.
- A Gantt from your own table: `resource, task, start, end`, optional `due`, `status` (`on time` / `late`), `model_id` (up to 6). A capacity is a line, or a mark per bin when it varies.

```sql
LOAD anofox_optimize;
CREATE TABLE cartons AS SELECT 'c' || i AS carton, 120 + (i * 97) % 400 AS size FROM range(12) t(i);
SELECT anofox_plot(t) FROM opt_pack_by('cartons', 'carton', 'size', 1000.0, algorithms := ['next_fit', 'bin_completion']) t;

-- choice: one option per unit
CREATE TABLE levers AS SELECT 'w' || u AS site, 'plan ' || o AS lever, (o * 20 + u)::DOUBLE AS cash, (o * 30 + u * 3)::DOUBLE AS saving
FROM range(4) a(u), range(3) b(o);
SELECT anofox_plot_selection(s)
FROM (SELECT model_id, unit || ' · ' || option AS item, selected, value
      FROM opt_mckp_by('levers', 'site', 'lever', 'saving', ['cash'], budget := [90]) WHERE value > 0) s;
```

```sql
-- plan (opt_lotsize_by): one item, a panel per quantity
CREATE TABLE plan AS SELECT * FROM (VALUES (1, 10, 10, 0), (2, 10, 40, 30), (3, 20, 0, 10), (4, 10, 0, 0))
  t(period, demand, production, inventory);
SELECT anofox_plot_decomposition(l, components := ['demand', 'production', 'inventory'])
FROM (UNPIVOT plan ON demand, production, inventory INTO NAME component VALUE value) l;

-- flow (opt_transport_by): supply by customer
CREATE TABLE flows AS SELECT * FROM (VALUES ('Brno', 'Axle', 125), ('Brno', 'Bolt', 26), ('Lyon', 'Bolt', 40), ('Lyon', 'Axle', 0))
  t(source, sink, flow);
SELECT anofox_plot_matrix(m) FROM (SELECT source AS "row", sink AS col, flow AS value FROM flows) m;
```

A process or pipeline is a **diagram** from two tables. Nodes: `id`, optional title, mainstat, status, lane; edges: `source, target`, optional value, label. Options `direction := 'LR' | 'TB'`, `edge_routing := 'orthogonal'`, `format := 'compact'`.

```sql
CREATE TABLE stages AS SELECT * FROM (VALUES ('in', 'Ingest', 10000, 'ok'), ('mon', 'Monitor', 412, 'alarm')) t(id, title, mainstat, status);
CREATE TABLE links AS SELECT * FROM (VALUES ('in', 'mon', 412)) t(source, target, value);
SELECT anofox_plot_diagram(n, edges := (SELECT list(e) FROM links e)) FROM stages n;
```
