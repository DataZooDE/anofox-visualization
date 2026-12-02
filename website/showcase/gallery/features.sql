-- @page Interactions and special features
-- @lead Beyond single charts: clicks that filter and drill, switchable views, composed figures, guided steps, annotations from data, diagrams, factor graphs, Bayesian networks and their automatic analysis — each a few lines of SQL.
CREATE TABLE geo AS SELECT * FROM (VALUES
  ('EU','Germany','Berlin'),('EU','Germany','Munich'),('EU','France','Paris'),('EU','France','Lyon'),
  ('Americas','USA','New York'),('Americas','USA','Chicago'),('Americas','Canada','Toronto'),
  ('APAC','Japan','Tokyo'),('APAC','Japan','Osaka'),('APAC','Australia','Sydney')) t(region, country, city);
CREATE TABLE orders AS
SELECT DATE '2026-01-05' + (7 * w)::INT AS week, g.region, g.country, g.city, c.channel,
       (abs(hash(g.city || c.channel || w)) % 60 + 20 + 2 * w) AS revenue
FROM geo g, (VALUES ('web'), ('app'), ('store')) c(channel), range(26) r(w);
SELECT 2::COLUMNS;

-- @tile Drill-down | `::DRILL` walks a hierarchy on a click — here after a click on EU; a breadcrumb leads back. | click: .dash svg [data-x="EU"]
SELECT 'region > country > city'::DRILL;
SELECT CASE getvariable('drill_level') WHEN 'region' THEN region WHEN 'country' THEN country ELSE city END AS place ::XAXIS,
       sum(revenue) ::BARCHART, ('Revenue by ' || getvariable('drill_level'))::TITLE
FROM orders WHERE getvariable('region') IN ('', region) AND getvariable('country') IN ('', country)
GROUP BY 1 ORDER BY 2 DESC;
SELECT week ::XAXIS, sum(revenue) ::AREACHART, ('Weekly — ' || coalesce(nullif(getvariable('region'), ''), 'all regions'))::TITLE
FROM orders WHERE getvariable('region') IN ('', region) AND getvariable('country') IN ('', country) GROUP BY 1 ORDER BY 1;

-- @tile Named selections | `::SELECT_AS` makes a click set a variable of its own; selections combine. | click: .dash svg [data-x="APAC"]
SELECT 'regions multi'::SELECT_AS;
SELECT region ::XAXIS, sum(revenue) ::BARCHART, 'Regions — click to select'::TITLE FROM orders GROUP BY 1 ORDER BY 2 DESC;
SELECT channel ::CATEGORY, sum(revenue) ::DONUTCHART, 'Channels in the selection'::TITLE FROM orders
WHERE len(getvariable('regions')) = 0 OR list_contains(getvariable('regions'), region) GROUP BY 1 ORDER BY 2 DESC;

-- @tile Treemap | Part-to-whole tiles nested by `::CATEGORY`; with a `::DRILL` they drill like bars.
SELECT 12::COL;
SELECT country ::XAXIS, region ::CATEGORY, sum(revenue) ::TREEMAP, 'Revenue by region and country'::TITLE FROM orders GROUP BY ALL;

-- @tile Alternative views | Consecutive `::VIEW` sections share a switcher: the same numbers as lines, bars or a table.
SELECT 12::COL;
SELECT 'Lines' AS shape ::VIEW;
SELECT week ::XAXIS, region ::CATEGORY, sum(revenue) ::LINECHART, 'Revenue by region'::TITLE FROM orders GROUP BY ALL ORDER BY 1;
SELECT 'Bars' ::VIEW;
SELECT week ::XAXIS, region ::CATEGORY, sum(revenue) ::BARCHART_STACKED, 'Revenue by region'::TITLE FROM orders GROUP BY ALL ORDER BY 1;
SELECT 'Table' ::VIEW;
SELECT region ::TABLE, sum(revenue) AS "Revenue" ::MONEY FROM orders GROUP BY 1 ORDER BY 2 DESC;
SELECT 1::ENDVIEW;

-- @tile A composed figure | `::FIGURE` lays several charts out as one picture with aligned axes and panel tags.
SELECT 12::COL;
SELECT 'Revenue, three ways' ::FIGURE, '(hist / weekly) | regions' ::LAYOUT, '2,1' ::WIDTHS, 'A' ::TAG_LEVELS;
-- @name hist
SELECT revenue ::HISTOGRAM FROM orders;
-- @name weekly
SELECT week ::XAXIS, sum(revenue) ::LINECHART FROM orders GROUP BY 1 ORDER BY 1;
-- @name regions
SELECT region ::XAXIS, sum(revenue) ::BARCHART FROM orders GROUP BY 1 ORDER BY 2 DESC;
SELECT 1 ::ENDFIGURE;

-- @tile Annotations from data | Event lines, shaded ranges, callouts and a target line, read per row from SQL.
SELECT 12::COL;
SELECT week ::XAXIS, sum(revenue) ::LINECHART,
       CASE WHEN week = DATE '2026-03-02' THEN week END ::XLINE, CASE WHEN week = DATE '2026-03-02' THEN 'launch' END ::XLINE_LABEL,
       CASE WHEN week = DATE '2026-05-04' THEN week END ::XBAND_FROM, CASE WHEN week = DATE '2026-05-04' THEN DATE '2026-05-25' END ::XBAND_TO,
       CASE WHEN week = DATE '2026-05-04' THEN 'promotion' END ::XBAND_LABEL,
       CASE WHEN sum(revenue) = max(sum(revenue)) OVER () THEN 'record week' END ::ANNOTATE,
       2400 ::REFLINE, 'target' ::REFLINE_LABEL, 'The launch lifted revenue; the promotion held it'::TITLE
FROM orders GROUP BY week ORDER BY week;

-- @tile Above and below a line | `::SIGN_SPLIT` colours one line, area or density red below a threshold and green above, cut exactly where it crosses — gains and losses, above or below a target.
SELECT 12::COL;
SELECT week ::XAXIS, sum(revenue) - 2400 AS "Revenue against the 2,400 target" ::AREACHART, 0 ::SIGN_SPLIT,
       'Weeks above and below target'::TITLE
FROM orders GROUP BY week ORDER BY week;

-- @tile Small multiples | `::FACET` draws one panel per value on shared axes.
SELECT 12::COL;
SELECT week ::XAXIS, channel ::CATEGORY, sum(revenue) ::AREACHART_STACKED, region ::FACET, 'Revenue by channel, per region'::TITLE
FROM orders GROUP BY ALL ORDER BY 1;

-- @tile A strip under a chart | `::TRACK` draws ticks, lanes or a small line under the chart above, on its x axis.
SELECT 12::COL;
SELECT week ::XAXIS, sum(revenue) ::LINECHART, 'Revenue with campaign weeks underneath'::TITLE FROM orders GROUP BY 1 ORDER BY 1;
SELECT week ::XAXIS, 'Campaigns' ::TRACK, 'campaign' ::LABEL FROM orders WHERE week IN (DATE '2026-02-02', DATE '2026-03-16', DATE '2026-05-11', DATE '2026-06-08') GROUP BY 1;

-- @tile Guided steps | `::GUIDE_STEP` turns sections into a sequence with Back / Next — onboarding, tutorials, wizards.
SELECT 12::COL;
SELECT 'Where the revenue comes from' AS tour ::GUIDE_STEP;
SELECT 'Step one looks at **regions**. Next shows the channels, then the trend.'::MARKDOWN;
SELECT region ::XAXIS, sum(revenue) ::BARCHART, 'Revenue by region'::TITLE FROM orders GROUP BY 1 ORDER BY 2 DESC;
SELECT 'Channels' ::GUIDE_STEP;
SELECT channel ::XAXIS, sum(revenue) ::BARCHART FROM orders GROUP BY 1 ORDER BY 2 DESC;

-- @tile Show a panel only when … | `::SHOW_IF` hides the next panel until a condition holds — here a toggle.
SELECT true AS details ::TOGGLE, 'Show the detail table'::LABEL;
SELECT getvariable('details') ::SHOW_IF;
SELECT city ::TABLE, sum(revenue) AS "Revenue" ::MONEY FROM orders GROUP BY 1 ORDER BY 2 DESC LIMIT 6;

-- @tile Text with live values | `::MARKDOWN` fills `{{col:fmt}}` from its own row, renders formulas and callouts.
SELECT 12::COL;
SELECT 'Revenue so far is **{{total:money}}**, {{share:percent}} of it from the web. Growth follows $r_t = \frac{y_t}{y_{t-1}} - 1$.' ::MARKDOWN,
       'note' ::CALLOUT, sum(revenue) AS total, round(100 * sum(revenue) FILTER (WHERE channel = 'web') / sum(revenue), 1) AS share FROM orders;

-- @tile A process diagram | `::DIAGRAM` draws nodes and edges from rows: a pipeline, a lineage, a process in swimlanes.
SELECT 12::COL;
SELECT id ::DIAGRAM, label ::LABEL, up ::UPSTREAM, lane ::LANE, 'From the order feed to the dashboard'::TITLE
FROM (VALUES ('feed', 'Order feed', []::VARCHAR[], 'Ingest'), ('clean', 'Clean and dedupe', ['feed'], 'Ingest'),
             ('fx', 'FX rates', []::VARCHAR[], 'Ingest'), ('model', 'Revenue model', ['clean', 'fx'], 'Model'),
             ('fc', 'Forecast', ['model'], 'Model'), ('dash', 'Dashboard', ['model', 'fc'], 'Serve')) t(id, label, up, lane);

-- @tile A factor graph | `anofox_plot_factor_graph` draws a Bayesian model as a Forney-style factor graph — factors as boxes, variables as circles, observations filled — with what the model learned. Hover θ; Step walks the messages.
SELECT 'factor-graph'::REQUIRES;
SELECT 12::COL;
CREATE TABLE fg_nodes AS
SELECT * FROM (VALUES ('th', 'variable', 'theta', '\theta', NULL, 'param', NULL), ('eq', 'equality', '=', '=', NULL, 'param', NULL),
                      ('pr', 'factor', 'Beta', 'Beta', NULL, 'param', NULL), ('a', 'constant', '2', '2', NULL, 'param', NULL),
                      ('b', 'constant', '3', '3', NULL, 'param', NULL)) t(id, kind, name, label, slice, layer, plate)
UNION ALL SELECT 'y' || i, 'data', 'y[' || i || ']', 'y_{' || i || '}', i::VARCHAR, 'obs', 'y' FROM range(4) r(i)
UNION ALL SELECT 'f' || i, 'factor', 'Bernoulli', 'Bernoulli', i::VARCHAR, 'obs', 'y' FROM range(4) r(i);
CREATE TABLE fg_edges AS
SELECT * FROM (VALUES ('th', 'eq', NULL, 0), ('eq', 'pr', 'out', 0), ('a', 'pr', 'a', 1), ('b', 'pr', 'b', 2)) t(variable, factor, interface, seq)
UNION ALL SELECT 'y' || i, 'f' || i, 'out', 0 FROM range(4) r(i)
UNION ALL SELECT 'eq', 'f' || i, 'p', 1 FROM range(4) r(i);
-- θ ~ Beta(2, 3); three of four returns defective → Beta(5, 4)
SELECT anofox_plot_factor_graph(n,
         edges := (SELECT list(e) FROM fg_edges e),
         marginals := [{'variable': 'th', 'iteration': 1, 'mean': 5 / 9, 'sd': 0.1571, 'family': 'Beta'}],
         schedule := (SELECT list({'iteration': 1, 'step': i + 1, 'variable': 'eq', 'factor': f, 'interface': 'p', 'direction': 'to_variable'})
                      FROM (SELECT 'pr' AS f, 0 AS i UNION ALL SELECT 'f' || i, i + 1 FROM range(4) r(i))))
       AS "What share of returned units is defective?"
FROM fg_nodes n;

-- @tile What drives a target | A Bayesian network's automatic analysis: how common each state is among churners and the rest, as a `::DUMBBELL` named by its two columns, the lift as a `::LABEL`.
SELECT 12::COL;
SELECT node || ' = ' || state ::DUMBBELL, 100 * p_not AS "stayed" ::XMIN, 100 * p_churn AS "churned" ::XMAX,
       '×' || printf('%.1f', p_churn / (0.18 * p_churn + 0.82 * p_not)) ::LABEL, 'percent'::YFORMAT,
       'What sets churners apart'::TITLE
FROM (VALUES ('payment failed', 'yes', 0.21, 0.05), ('support tickets', '3 or more', 0.45, 0.12),
             ('usage', 'falling', 0.58, 0.17), ('tenure', 'under 1 year', 0.52, 0.21),
             ('contract', 'monthly', 0.86, 0.47), ('onboarded', 'yes', 0.51, 0.73),
             ('usage', 'rising', 0.11, 0.28), ('contract', 'annual', 0.14, 0.53)) t(node, state, p_churn, p_not)
ORDER BY p_churn / (0.18 * p_churn + 0.82 * p_not) DESC;

-- @tile Variables that hang together | `anofox_plot_matrix(…, cluster := true)` orders a heatmap by hierarchical clustering: related variables sit side by side.
SELECT 12::COL;
SELECT anofox_plot_matrix(t, row := 'a', col := 'b', value := 'mi', cluster := true, domain := [0, 1]),
       'Which variables hang together'::TITLE
FROM (VALUES ('churned', 'usage', 0.57), ('churned', 'tickets', 0.47), ('churned', 'contract', 0.35),
             ('churned', 'tenure', 0.24), ('churned', 'plan', 0.02), ('usage', 'tickets', 0.66),
             ('usage', 'contract', 0.07), ('usage', 'tenure', 0.05), ('usage', 'plan', 0.04),
             ('tickets', 'contract', 0.04), ('tickets', 'tenure', 0.03), ('tickets', 'plan', 0.16),
             ('contract', 'tenure', 0.82), ('contract', 'plan', 0.52), ('tenure', 'plan', 0.38)) t(a, b, mi);

-- @tile The next question | Information against cost: a `::LINECHART` over a `::SCATTER` joins the rows that have a value — the efficient frontier.
SELECT 12::COL;
WITH v AS (
    SELECT *, mi > coalesce(max(mi) OVER (ORDER BY cost, mi DESC ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING), -1) AS efficient
    FROM (VALUES ('usage', 0.142, 2.0), ('support tickets', 0.118, 1.0), ('contract', 0.087, 0.5), ('tenure', 0.061, 0.5),
                 ('payment failed', 0.032, 1.0), ('onboarded', 0.024, 5.0), ('plan', 0.006, 0.5),
                 ('exit survey', 0.171, 15.0), ('review call', 0.158, 30.0)) t(test, mi, cost))
SELECT cost ::XAXIS, mi AS "question" ::SCATTER, CASE WHEN efficient THEN mi END AS "efficient frontier" ::LINECHART,
       CASE WHEN efficient THEN test END ::LABEL, 'log10'::XSCALE, 'cost (minutes)'::XTITLE, 'information (bits)'::YTITLE,
       'Which question to ask next'::TITLE
FROM v ORDER BY cost;

-- @tile A Bayesian network | `anofox_plot_bayes_net` draws a Bayesian network from an engine's tables — a bar per state, the prior faint behind it, the observed node shaded. Hover a node for its beliefs; Rain, whose table the query passes, also shows its probability table.
SELECT 'bayes-net'::REQUIRES;
SELECT 12::COL;
CREATE TABLE bn_nodes AS
SELECT * FROM (VALUES ('cloudy', 'Cloudy', 'chance'), ('sprinkler', 'Sprinkler on', 'chance'),
                      ('rain', 'Rain', 'chance'), ('grass', 'Wet grass', 'observed')) t(id, label, kind), (SELECT ['yes', 'no'] AS states);
-- exact beliefs with the grass seen wet, and before (prior)
CREATE TABLE bn_beliefs AS
SELECT node, s.state, CASE s.state WHEN 'yes' THEN p ELSE 1 - p END AS probability, CASE s.state WHEN 'yes' THEN q ELSE 1 - q END AS prior
FROM (VALUES ('cloudy', 0.5758, 0.5), ('sprinkler', 0.4298, 0.3), ('rain', 0.7079, 0.5), ('grass', 1.0, 0.6471)) t(node, p, q),
     (VALUES ('yes'), ('no')) s(state);
SELECT anofox_plot_bayes_net(n,
         arcs := [{'from': 'cloudy', 'to': 'sprinkler'}, {'from': 'cloudy', 'to': 'rain'},
                  {'from': 'sprinkler', 'to': 'grass'}, {'from': 'rain', 'to': 'grass'}],
         beliefs := (SELECT list(b) FROM bn_beliefs b),
         evidence := [{'node': 'grass', 'state': 'yes'}],
         tables := [{'node': 'rain', 'parent_states': ['yes'], 'state': 'yes', 'probability': 0.8},
                    {'node': 'rain', 'parent_states': ['yes'], 'state': 'no', 'probability': 0.2},
                    {'node': 'rain', 'parent_states': ['no'], 'state': 'yes', 'probability': 0.2},
                    {'node': 'rain', 'parent_states': ['no'], 'state': 'no', 'probability': 0.8}])
       AS "The grass is wet: did it rain?"
FROM bn_nodes n;

-- @tile Seeing or doing | Click a state to observe it (`'ev evidence'::SELECT_AS`) and the query recomputes the beliefs; alt-click or the chip switches it to do(). Turning the sprinkler on yourself cuts its arc from the clouds (the hand), so Cloudy is back at 50 %, and each bar shows how far that click moved it. | click: .dash svg [data-of="sprinkler"] text[data-state="yes"] | alt-click: .dash svg [data-of="sprinkler"] text[data-state="yes"]
SELECT 'bayes-net'::REQUIRES;
SELECT 12::COL;
CREATE TABLE sd_nodes AS
SELECT * FROM (VALUES ('cloudy', 'Cloudy'), ('sprinkler', 'Sprinkler on'), ('rain', 'Rain'), ('grass', 'Wet grass')) t(id, label),
              (SELECT 'chance' AS kind, ['yes', 'no'] AS states);
-- each node's table: P(state | its parents' states)
CREATE TABLE sd_tables AS
SELECT node, parent_states, s.state, CASE s.state WHEN 'yes' THEN p ELSE 1 - p END AS probability
FROM (VALUES ('cloudy', []::VARCHAR[], 0.5), ('sprinkler', ['yes'], 0.1), ('sprinkler', ['no'], 0.5),
             ('rain', ['yes'], 0.8), ('rain', ['no'], 0.2), ('grass', ['yes', 'yes'], 0.99),
             ('grass', ['yes', 'no'], 0.9), ('grass', ['no', 'yes'], 0.9), ('grass', ['no', 'no'], 0.0)) t(node, parent_states, p),
     (VALUES ('yes'), ('no')) s(state);
-- every case of the network (2^4), a row per node with its factor
CREATE TABLE sd_cases AS
SELECT k, node, state, probability AS f
FROM (SELECT c || s || r || g AS k, unnest(['cloudy', 'sprinkler', 'rain', 'grass']) AS node, unnest([c, s, r, g]) AS state,
             unnest([[], [c], [c], [s, r]]) AS parent_states
      FROM (VALUES ('yes'), ('no')) t1(c), (VALUES ('yes'), ('no')) t2(s), (VALUES ('yes'), ('no')) t3(r), (VALUES ('yes'), ('no')) t4(g))
JOIN sd_tables USING (node, parent_states, state);
SELECT 'ev evidence'::SELECT_AS;
-- the evidence now, before the last click, and none (the prior)
WITH v AS (SELECT * FROM (VALUES ('now', getvariable('ev')), ('before', getvariable('ev_prev')), ('prior', '[]')) v(which, j)),
ev AS (
  SELECT which, unnest(from_json(coalesce(nullif(j, ''), '[]'),
           '[{"node": "VARCHAR", "state": "VARCHAR", "likelihood": "DOUBLE", "mode": "VARCHAR"}]')) AS e FROM v),
-- a case weighs the product of its factors; evidence keeps its state's cases, do() also drops the node's own factor
w AS (
  SELECT v.which, c.k, product(CASE WHEN o.is_do THEN 1 ELSE c.f END * CASE WHEN o.node IS NULL THEN 1 ELSE coalesce(l.lik, 0) END) AS w
  FROM sd_cases c CROSS JOIN v
  LEFT JOIN (SELECT which, e.node, bool_or(e.mode = 'do') AS is_do FROM ev GROUP BY ALL) o ON o.which = v.which AND o.node = c.node
  LEFT JOIN (SELECT which, e.node, e.state, sum(coalesce(e.likelihood, 1)) AS lik FROM ev GROUP BY ALL) l ON l.which = v.which AND l.node = c.node AND l.state = c.state
  GROUP BY ALL),
m AS (
  SELECT w.which, c.node, c.state, sum(w.w) / nullif(sum(sum(w.w)) OVER (PARTITION BY w.which, c.node), 0) AS p
  FROM w JOIN sd_cases c USING (k) GROUP BY w.which, c.node, c.state),
b AS (
  SELECT node, state, any_value(p) FILTER (which = 'now') AS probability, any_value(p) FILTER (which = 'prior') AS prior,
         any_value(p) FILTER (which = 'before') AS previous
  FROM m GROUP BY ALL)
SELECT anofox_plot_bayes_net(n,
         arcs := [{'from': 'cloudy', 'to': 'sprinkler'}, {'from': 'cloudy', 'to': 'rain'},
                  {'from': 'sprinkler', 'to': 'grass'}, {'from': 'rain', 'to': 'grass'}],
         beliefs := (SELECT list(b) FROM b),
         evidence := (SELECT list(e) FROM ev WHERE which = 'now'),
         tables := (SELECT list(t) FROM sd_tables t))
       AS "Turning the sprinkler on: the clouds stay at 50 %"
FROM sd_nodes n;

-- @tile A decision's policy | An influence diagram: `policy :=` draws each decision's policy as a table in its box — a row per thing known when deciding, a column per option with its expected payoff, the best one marked. Arcs into a decision are dotted (what is known), the payoff's expected value sits in its diamond.
SELECT 'bayes-net'::REQUIRES;
SELECT 12::COL;
CREATE TABLE id_nodes AS
SELECT * FROM (VALUES ('test', 'Test?', 'decision', ['test', 'no test']), ('oil', 'Oil', 'chance', ['dry', 'wet', 'soaking']),
                      ('seismic', 'Seismic', 'chance', ['closed', 'open', 'diffuse', 'none']),
                      ('drill', 'Drill?', 'decision', ['drill', 'walk away']), ('payoff', 'Payoff', 'utility', []::VARCHAR[])) t(id, label, kind, states);
CREATE TABLE id_policy AS
SELECT d AS decision, ps AS parent_states, o AS option, eu AS expected_utility, c AS chosen
FROM (VALUES ('test', []::VARCHAR[], 'test', 22.5, true), ('test', [], 'no test', 20, false),
             ('drill', ['no test', 'none'], 'drill', 20, true), ('drill', ['no test', 'none'], 'walk away', 0, false),
             ('drill', ['test', 'closed'], 'drill', 77.5, true), ('drill', ['test', 'closed'], 'walk away', -10, false),
             ('drill', ['test', 'open'], 'drill', 22.9, true), ('drill', ['test', 'open'], 'walk away', -10, false),
             ('drill', ['test', 'diffuse'], 'drill', -40.5, false), ('drill', ['test', 'diffuse'], 'walk away', -10, true)) t(d, ps, o, eu, c);
SELECT anofox_plot_bayes_net(n,
         arcs := [{'from': 'oil', 'to': 'seismic'}, {'from': 'test', 'to': 'seismic'}, {'from': 'test', 'to': 'drill'},
                  {'from': 'seismic', 'to': 'drill'}, {'from': 'oil', 'to': 'payoff'}, {'from': 'drill', 'to': 'payoff'}],
         beliefs := [{'node': 'oil', 'state': 'dry', 'probability': 0.5}, {'node': 'oil', 'state': 'wet', 'probability': 0.3},
                     {'node': 'oil', 'state': 'soaking', 'probability': 0.2},
                     {'node': 'seismic', 'state': 'closed', 'probability': 0.24}, {'node': 'seismic', 'state': 'open', 'probability': 0.35},
                     {'node': 'seismic', 'state': 'diffuse', 'probability': 0.41}, {'node': 'seismic', 'state': 'none', 'probability': 0},
                     {'node': 'payoff', 'state': NULL, 'probability': NULL, 'expected_utility': 32.5}],
         policy := (SELECT list(p) FROM id_policy p))
       AS "Drill unless the test reads diffuse; test first"
FROM id_nodes n;

-- @tile Which paths to block | `adjust :=` marks a causal question on the network: the treatment X, the outcome Y, the adjustment set ringed. The back-door path through Engaged is dashed, with a bar where adjusting for it blocks it; the causal paths are in the accent colour.
SELECT 'bayes-net'::REQUIRES;
SELECT 12::COL;
CREATE TABLE cz_tile_nodes AS
SELECT * FROM (VALUES ('engaged', 'Engaged'), ('discount', 'Got the discount'), ('usage', 'Uses it weekly'), ('stay', 'Renewed')) t(id, label),
              (SELECT 'chance' AS kind, ['yes', 'no'] AS states);
SELECT anofox_plot_bayes_net(n,
         arcs := [{'from': 'engaged', 'to': 'discount'}, {'from': 'engaged', 'to': 'stay'},
                  {'from': 'discount', 'to': 'usage'}, {'from': 'usage', 'to': 'stay'}, {'from': 'discount', 'to': 'stay'}],
         adjust := [{'treatment': 'discount', 'outcome': 'stay', 'set_id': 'minimal', 'node': 'engaged', 'kind': 'minimal'}])
       AS "From the discount to renewal: adjust for engagement"
FROM cz_tile_nodes n;

-- @tile Did a learner find it | `reference :=` compares a learned network with the true or expert one: matching arcs grey, a reversed one in the accent colour, an extra one amber, a missed one dashed red; the legend counts them and ends with the structural Hamming distance. A number input drives `threshold :=`: arcs found less often are left out.
SELECT 'bayes-net'::REQUIRES;
SELECT 12::COL;
SELECT 50 AS min_strength ::NUMBER, 'Least arc strength (%)'::LABEL;
SELECT anofox_plot_bayes_net(n,
         arcs := [{'from': 'size', 'to': 'engaged', 'strength': 0.97}, {'from': 'engaged', 'to': 'discount', 'strength': 0.94},
                  {'from': 'stay', 'to': 'usage', 'strength': 0.66}, {'from': 'price', 'to': 'usage', 'strength': 0.55},
                  {'from': 'discount', 'to': 'stay', 'strength': 0.31}],
         reference := [{'from': 'size', 'to': 'engaged'}, {'from': 'engaged', 'to': 'discount'},
                       {'from': 'usage', 'to': 'stay'}, {'from': 'discount', 'to': 'stay'}],
         threshold := getvariable('min_strength') / 100)
       AS "Learned against the true network"
FROM (VALUES ('size', 'Large account'), ('engaged', 'Engaged'), ('discount', 'Got the discount'),
             ('price', 'Price rose'), ('usage', 'Uses it weekly'), ('stay', 'Renewed')) n(id, label);

-- @tile Clarifying a learned graph | An arc the data can't orient (`status` `'undirected'`) has no arrowheads and takes the colour of the bootstrap's lean; one an expert's answer set (`'expert'`) carries a ✓ badge with who, and who, when and why on hover. Here the statuses are typed in; in a served dashboard experts answer through a `::FORM` and `::SAVE` into an `answers` table.
SELECT 'bayes-net'::REQUIRES;
SELECT 12::COL;
CREATE TABLE cg_nodes AS
SELECT * FROM (VALUES ('smoke', 'Smoker'), ('lung', 'Lung cancer'), ('bronc', 'Bronchitis'), ('dysp', 'Short of breath')) t(id, label),
              (SELECT 'chance' AS kind, ['yes', 'no'] AS states);
CREATE TABLE cg_beliefs AS
SELECT node, s.state, CASE s.state WHEN 'yes' THEN p ELSE 1 - p END AS probability, CASE s.state WHEN 'yes' THEN p ELSE 1 - p END AS prior
FROM (VALUES ('smoke', 0.5), ('lung', 0.055), ('bronc', 0.45), ('dysp', 0.436)) t(node, p), (VALUES ('yes'), ('no')) s(state);
SELECT anofox_plot_bayes_net(n,
         arcs := [{'from': 'smoke', 'to': 'lung', 'status': 'expert', 'who': 'dr-a', 'when': '2026-11-12',
                   'rationale': 'the smoking comes first'},
                  {'from': 'smoke', 'to': 'bronc', 'status': 'undirected', 'lean': 0.52},
                  {'from': 'lung', 'to': 'dysp', 'status': 'directed'}, {'from': 'bronc', 'to': 'dysp', 'status': 'directed'}],
         beliefs := (SELECT list(b) FROM cg_beliefs b))
       AS "Smoking and bronchitis: which way? The data can't tell"
FROM cg_nodes n;

-- @tile Continuous nodes | A node of kind `continuous` is a number, not a state: its beliefs carry `mean, sd` (several rows a mixture), its prior `prior_mean, prior_sd`, evidence on it a `value`. Its box shows the density over the prior, the 90 % interval darker, the observed value marked, and the mean with its interval. Observed at 25 minutes, the wait fits both seasons, so the calls are a mixture of two.
SELECT 'bayes-net'::REQUIRES;
SELECT 12::COL;
-- calls ~ Normal per season; wait = 2 + 0.15 · calls + Normal(0, 3), observed at 25
CREATE TABLE cn_post AS
WITH m AS (SELECT *, 2 + 0.15 * mu AS wmu, sqrt(0.0225 * sd * sd + 9) AS wsd, 25.0 AS w
           FROM (VALUES ('summer', 0.6, 120.0, 15.0), ('winter', 0.4, 180.0, 20.0)) t(season, p, mu, sd)),
l AS (SELECT *, p * exp(-0.5 * ((w - wmu) / wsd) ^ 2) / wsd AS joint FROM m)
SELECT *, joint / sum(joint) OVER () AS post,
       mu + 0.15 * sd * sd / (wsd * wsd) * (w - wmu) AS cmu, sd * sqrt(1 - 0.0225 * sd * sd / (wsd * wsd)) AS csd
FROM l;
SELECT anofox_plot_bayes_net(n,
         arcs := [{'from': 'season', 'to': 'calls'}, {'from': 'calls', 'to': 'wait'}],
         beliefs := (SELECT list(b) FROM (
           SELECT 'season' AS node, season AS state, post AS probability, p AS prior, NULL::DOUBLE AS mean, NULL::DOUBLE AS sd,
                  NULL::DOUBLE AS weight, NULL::DOUBLE AS prior_mean, NULL::DOUBLE AS prior_sd, NULL::DOUBLE AS prior_weight FROM cn_post
           UNION ALL SELECT 'calls', NULL, NULL, NULL, cmu, csd, post, mu, sd, p FROM cn_post
           UNION ALL SELECT 'wait', NULL, NULL, NULL, NULL, NULL, NULL, wmu, wsd, p FROM cn_post) b),
         evidence := [{'node': 'wait', 'value': 25.0, 'mode': 'observe'}])
       AS "A 25-minute wait: summer or winter, how many calls?"
FROM (VALUES ('season', 'Season', 'chance', ['summer', 'winter']),
             ('calls', 'Calls per hour', 'continuous', []::VARCHAR[]),
             ('wait', 'Wait (minutes)', 'continuous', []::VARCHAR[])) n(id, label, kind, states);
