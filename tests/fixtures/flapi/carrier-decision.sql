-- @title Which carrier costs us contract penalties, and what do we move?
-- @nav Carrier decision
-- @description Customer complaints from ServiceNow checked against SAP, with the proposal for next quarter and this week's free truck.
-- @owner Logistics planning
-- @group Logistics
-- @tags carriers, penalties, servicenow, sap
--
-- The dashboard of DataZooDE/duckdb-servicenow examples/shipment-ncr (demo company erpl-sap-demo), with small
-- made-up tables in place of its Parquet files: the numbers in its titles don't match them. Fixture of #1580.
--   carrier late    proof of delivery after goods issue plus the route's transit days
--   penalty caused  contract penalty of a delivery the carrier alone made late (goods issue on time)

SELECT 'Which carrier costs us contract penalties, and what do we move?'::DASHBOARD_TITLE;
-- the ERPL design system (erpl.io): ERPL green for actions, ERPL yellow for what is chosen, black ink and hard black
-- lines, Courier headings;
-- the same theme as erpl-theme.json, inline so the static site needs no extra file
SELECT '{"name":"erpl","extends":"light","mode":"light","palette":["#1a9988","#000000","#fff100","#6c757d","#0d5c52","#dc3545"],"sequential":["#fffcc2","#1a9988"],"colors":{"bg":"#f5f5f5","bg2":"#f5f5f5","card":"#ffffff","ink":"#000000","muted":"#6c757d","line":"#000000","heading":"#000000","accent":"#1a9988","accent2":"#1a9988","positive":"#1a9988","negative":"#dc3545","warning":"#e6a100","link":"#147a6c"},"chart":{"grid":"#e9ecef","axis":"#000000"},"font":{"family":"Inter, ''SF Pro Display'', system-ui, sans-serif","display":"''Courier New'', Courier, monospace"},"radius":4,"chrome":{"gradient":false,"background":"plain","kpi_value":"ink","table_zebra":false,"shadow":"none"}}'::THEME;
SELECT 'ERPL · DuckDB meets SAP and ServiceNow'::BRAND;
SELECT 'en-IE'::LOCALE;

CREATE OR REPLACE TEMP TABLE complaints AS
SELECT 'INC' || lpad(CAST(i AS VARCHAR), 4, '0') AS number,
       CASE WHEN i % 10 < 6 THEN 'late: carrier' WHEN i % 10 < 8 THEN 'on time per SAP' ELSE 'damage confirmed' END AS finding,
       CAST(80000000 + i AS VARCHAR) AS delivery, 'Customer ' || chr(CAST(65 + i % 5 AS INTEGER)) AS customer_name,
       ['PLAT', 'GOLD', 'SILV'][1 + i % 3] AS tier, ['EU0002', 'DE0001', 'EU0003'][1 + i % 3] AS route,
       ['Łyczek Trans', 'Kašpar Logistik', 'Röhricht Spedition'][1 + i % 3] AS carrier_name,
       CAST(i % 6 AS BIGINT) AS days_late, CAST(i % 4 AS BIGINT) AS carrier_delay_days,
       CASE WHEN i % 10 < 6 THEN 100.5 * i END::DOUBLE AS penalty_eur,
       CASE WHEN i % 10 < 6 THEN 'PRB0001' END AS problem
FROM range(1, 21) r(i);
CREATE OR REPLACE TEMP TABLE carrier_week AS
SELECT CAST(DATE '2026-03-02' + INTERVAL (7 * w) DAY AS DATE) AS week, c.route, c.carrier_name,
       CAST(20 + w % 5 AS BIGINT) AS deliveries,
       CAST(CASE WHEN c.carrier_name LIKE 'Łyczek%' THEN 6 + w % 3 ELSE 1 END AS BIGINT) AS carrier_late
FROM range(0, 30) r(w), (VALUES ('EU0002', 'Łyczek Trans'), ('EU0003', 'Łyczek Trans'), ('DE0001', 'Röhricht Spedition'),
                                ('DE0001', 'Kašpar Logistik')) c(route, carrier_name);
CREATE OR REPLACE TEMP TABLE carrier_risk AS
SELECT * FROM (VALUES
    ('C1', 'Łyczek Trans', 200::BIGINT, 90000::DECIMAL(38,0), 11700.0::DOUBLE, 0.13::DOUBLE, 60::BIGINT, 3::BIGINT),
    ('C2', 'Kašpar Logistik', 150, 70000, 700.0, 0.01, 6, 1),
    ('C3', 'Röhricht Spedition', 120, 50000, NULL, NULL, 4, 0))
    t(carrier, carrier_name, deliveries, freight_eur, penalties_caused_eur, penalty_per_freight_eur, confirmed_late, damage_claims);
CREATE OR REPLACE TEMP TABLE carrier_late_rate AS
SELECT * FROM (VALUES
    ('C1', 'Łyczek Trans', 400::BIGINT, 160::BIGINT, 0.4::DOUBLE), ('C2', 'Kašpar Logistik', 300, 12, 0.04),
    ('C3', 'Röhricht Spedition', 250, 10, 0.04)) t(carrier, carrier_name, deliveries_26w, late_26w, late_share);
CREATE OR REPLACE TEMP TABLE carrier_capacity AS
SELECT * FROM (VALUES
    ('C1', 'Łyczek Trans', 60.0::DOUBLE, 55.0::DOUBLE, 5.0::DOUBLE, 0.4::DOUBLE, true),
    ('C2', 'Kašpar Logistik', 80.0, 50.0, 30.0, 0.04, false), ('C3', 'Röhricht Spedition', 40.0, 40.0, 0.0, 0.04, false))
    t(carrier, carrier_name, capacity_per_week, load_per_week, spare_per_week, late_share, unreliable);
CREATE OR REPLACE TEMP TABLE volume AS
SELECT v.route, CAST(DATE '2026-01-12' + INTERVAL (7 * w) DAY AS DATE) AS week, (v.base + w % 4)::DOUBLE AS deliveries,
       CASE WHEN w >= 20 THEN v.base - 5 END::DOUBLE AS deliveries_low,
       CASE WHEN w >= 20 THEN v.base + 9 END::DOUBLE AS deliveries_high,
       CASE WHEN w >= 20 THEN 'Forecast' ELSE 'Actual' END AS series
FROM range(0, 33) r(w), (VALUES ('EU0002', 40), ('DE0001', 60), ('EU0003', 25)) v(route, base);
CREATE OR REPLACE TEMP TABLE volume_check AS
SELECT * FROM (VALUES ('EU0002', 0.08::DOUBLE, 0.12::DOUBLE), ('DE0001', 0.07, 0.11), ('EU0003', 0.1, 0.15))
    t(route, wape_autoets, wape_last_13_mean);
CREATE OR REPLACE TEMP TABLE flows AS
SELECT 'F' || i AS flow_id, 'K' || i AS customer, 'Customer ' || chr(CAST(64 + i AS INTEGER)) AS customer_name,
       CASE WHEN i % 4 = 0 THEN NULL ELSE ['PLAT', 'GOLD', 'SILV'][1 + i % 3] END AS tier,
       ['EU0002', 'EU0003'][1 + i % 2] AS route, 'C1' AS carrier, (1.5 * i)::DOUBLE AS per_week,
       (1200.0 - 100 * i)::DOUBLE AS saving_eur_quarter, i <= 5 AS selected, 'C2' AS to_carrier,
       'Kašpar Logistik' AS to_carrier_name, ['PRB0001', 'PRB0002'][1 + i % 2] AS problem
FROM range(1, 11) r(i);
CREATE OR REPLACE TEMP TABLE open_deliveries AS
SELECT CAST(80010000 + i AS VARCHAR) AS delivery, 'K' || (i % 6) AS customer,
       'Customer ' || chr(CAST(65 + i % 6 AS INTEGER)) AS customer_name, ['PLAT', 'GOLD', 'SILV'][1 + i % 3] AS tier,
       ['EU0002', 'EU0003'][1 + i % 2] AS route, (300.0 + 10 * i)::DOUBLE AS weight_kg, DATE '2026-11-10' AS requested,
       (1000.0 * i)::DOUBLE AS value_eur, (50.0 * (13 - i))::DOUBLE AS penalty_avoided_eur,
       list_filter(['penalties', 'loyalty', 'profit', 'equal fill'], lambda s: CASE s WHEN 'penalties' THEN i <= 4
           WHEN 'loyalty' THEN i % 3 < 2 WHEN 'profit' THEN i >= 9 ELSE true END) AS strategies
FROM range(1, 13) r(i);
CREATE OR REPLACE TEMP TABLE planner_input AS
SELECT 0.2::DECIMAL(2,1) AS unreliable_share, 12000 AS spare_truck_kg;
CREATE OR REPLACE TEMP TABLE run AS
SELECT DATE '2026-11-02' AS data_today, DATE '2026-06-01' AS cut_week, TIMESTAMP '2026-11-02 08:30:00' AS exported_at;

-- short carrier names for axes and legends
CREATE OR REPLACE TEMP TABLE carrier_short AS
SELECT DISTINCT carrier_name, split_part(carrier_name, ' ', 1) AS carrier FROM carrier_week;

SELECT exported_at::ASOF, 'stale=30d' FROM run;

-- ───────────────────────────────────────────── Decision
SELECT 'Decision'::TAB;
SELECT 'fit'::FIT;

SELECT 'The case in numbers'::GROUP;
SELECT count(*)::METRIC, 'Complaints checked against SAP'::LABEL,
       'Customer complaints recorded as incidents in ServiceNow, each matched to its SAP delivery.'::INFO
FROM complaints;
SELECT count(*) FILTER (finding LIKE 'late: carrier%')::METRIC, 'Late because of the carrier'::LABEL,
       'Delivered after goods issue plus the route''s transit days, with the goods issue on time.'::INFO
FROM complaints;
SELECT count(*) FILTER (finding = 'on time per SAP')::METRIC, 'Disproved by SAP, resolved'::LABEL FROM complaints;
SELECT penalties_caused_eur::MONEY, 'Penalties caused by Łyczek, 12 weeks'::LABEL, '>10000:bad; >3000:warn; good'::THRESHOLDS,
       'Contract penalties (ZFFD_SLA) of deliveries Łyczek alone made late, last twelve weeks, road routes.'::INFO
FROM carrier_risk WHERE carrier_name LIKE 'Łyczek%';
SELECT sum(saving_eur_quarter) FILTER (selected)::MONEY, 'Saving next quarter if signed off'::LABEL,
       'Penalties and freight saved over 13 weeks by the flows the knapsack moves.'::INFO
FROM flows;
SELECT 1::ENDGROUP;

SELECT 12::COL; SELECT 230::HEIGHT;
SELECT stage::DIAGRAM, title::LABEL, n::COMPACT, status::BADGE,
       (SELECT list(e) FROM (VALUES
           ({'from': 'sn', 'to': 'sap', 'value': 40, 'style': 'flow'}),
           ({'from': 'sap', 'to': 'rank', 'value': 36, 'style': 'flow'}),
           ({'from': 'rank', 'to': 'forecast', 'value': 4, 'style': 'solid'}),
           ({'from': 'forecast', 'to': 'optimize', 'value': 3, 'style': 'solid'}),
           ({'from': 'optimize', 'to': 'problem', 'value': 18, 'style': 'flow'}),
           ({'from': 'problem', 'to': 'sn', 'value': 17, 'style': 'dashed'})) t(e))::EDGES,
       CASE stage WHEN 'sap' THEN 'SAP proves 23 complaints against the carrier and disproves 3'
                  WHEN 'optimize' THEN '18 customer flows are worth moving to Kašpar'
                  WHEN 'problem' THEN 'Two problems wait for sign-off, with 17 incidents as evidence' END::STORY,
       'From the complaint in ServiceNow to a decision in ServiceNow'::TITLE
FROM (VALUES
    (1, 'sn', 'ServiceNow incidents', 40, 'ok'),
    (2, 'sap', 'SAP check (OData + RFC)', 39, 'ok'),
    (3, 'rank', 'Carriers in euros', 4, 'alarm'),
    (4, 'forecast', 'Volume, next 13 weeks', 2326, 'ok'),
    (5, 'optimize', 'Knapsack: flows to move', 18, 'ok'),
    (6, 'problem', 'Problems to sign off', 2, 'warn')) t(seq, stage, title, n, status)
ORDER BY seq;

SELECT 6::COL; SELECT 300::HEIGHT;
SELECT s.carrier::XAXIS, coalesce(r.penalty_per_freight_eur, 0) * 100::BARCHART, 'percent'::YFORMAT, ''::DATALABELS,
       CASE WHEN coalesce(r.penalty_per_freight_eur, 0) > 0.1 THEN 'penalties above 10 % of freight' ELSE 'below 10 %' END::CATEGORY,
       'penalties above 10 % of freight:bad; below 10 %:#adb5bd'::COLORS, 'none'::LEGEND,
       'Łyczek pays 13 cents in penalties per euro of freight'::TITLE,
       'Penalties caused per euro of freight paid, last 12 weeks'::SUBTITLE
FROM carrier_risk r JOIN carrier_short s USING (carrier_name)
ORDER BY 2 DESC;

SELECT 6::COL; SELECT 300::HEIGHT;
SELECT route || ' → ' || split_part(to_carrier_name, ' ', 1) || ' (' || problem || ')'::XAXIS,
       sum(saving_eur_quarter)::BARCHART, '€'::YFORMAT, ''::DATALABELS, 1::FLIP,
       'EU0002 carries 87 % of the saving'::TITLE,
       'Penalties and freight saved next quarter, per proposed change'::SUBTITLE
FROM flows WHERE selected GROUP BY ALL ORDER BY 2 DESC;

-- ───────────────────────────────────────────── Complaints
SELECT 'Complaints'::TAB;

SELECT 12::COL; SELECT 250::HEIGHT;
SELECT 'finding'::SELECT_AS;
SELECT finding::XAXIS, count(*)::BARCHART, ''::DATALABELS, 1::FLIP,
       CASE WHEN finding LIKE 'late: carrier%' THEN 'carrier' WHEN finding = 'on time per SAP' THEN 'disproved'
            WHEN finding LIKE 'damage%' THEN 'damage' ELSE 'other' END::CATEGORY,
       'carrier:bad; damage:warn; disproved:good; other:#adb5bd'::COLORS, 'none'::LEGEND,
       '23 of 40 complaints are the carrier''s fault'::TITLE, 'Click a bar to list its complaints'::SUBTITLE
FROM complaints GROUP BY ALL ORDER BY 2 DESC;

SELECT 12::COL;
SELECT 'days_late > 3'::FLAG;
SELECT 'Penalty: sum; days_late: none; Carrier delay: none'::TOTALS;
SELECT number AS "Incident" ::TABLE, customer_name AS "Customer", tier AS "Tier" ::BADGE, delivery AS "Delivery number",
       route AS "Route", split_part(carrier_name, ' ', 1) AS "Carrier", days_late, carrier_delay_days AS "Carrier delay",
       penalty_eur AS "Penalty" ::MONEY, finding AS "SAP finding" ::BADGE, problem AS "Problem",
       CASE WHEN getvariable('finding') IN ('', NULL) THEN 'All 40 complaints' ELSE 'Complaints: ' || getvariable('finding') END::TITLE
FROM complaints
-- a click on a bar sets its ::CATEGORY (the original compares with the finding alone, which lists nothing)
WHERE COALESCE(getvariable('finding'), '') IN ('', finding, CASE WHEN finding LIKE 'late: carrier%' THEN 'carrier'
      WHEN finding = 'on time per SAP' THEN 'disproved' WHEN finding LIKE 'damage%' THEN 'damage' ELSE 'other' END)
ORDER BY penalty_eur DESC NULLS LAST, days_late DESC NULLS LAST;

-- ───────────────────────────────────────────── Carriers
SELECT 'Carriers'::TAB;

SELECT 12::COL; SELECT 330::HEIGHT;
WITH w AS (
    SELECT week, CASE WHEN carrier_name LIKE 'Łyczek%' THEN 'Łyczek' ELSE 'Röhricht, Kašpar, Hendriks' END AS carrier,
           sum(deliveries) AS n, sum(carrier_late) AS late
    FROM carrier_week GROUP BY ALL
), r AS (
    SELECT week, carrier,
           sum(late) OVER (PARTITION BY carrier ORDER BY week RANGE BETWEEN INTERVAL 21 DAY PRECEDING AND CURRENT ROW) AS late4,
           sum(n) OVER (PARTITION BY carrier ORDER BY week RANGE BETWEEN INTERVAL 21 DAY PRECEDING AND CURRENT ROW) AS n4
    FROM w
)
SELECT week::XAXIS, carrier::CATEGORY, 100.0 * late4 / n4::LINECHART, 'percent'::YFORMAT,
       CASE WHEN week = DATE '2026-09-07' AND carrier = 'Łyczek' THEN DATE '2026-09-07' END::XLINE,
       CASE WHEN week = DATE '2026-09-07' AND carrier = 'Łyczek' THEN 'DE0001 moves to Röhricht' END::XLINE_LABEL,
       '{series}: {y:.1f} % late (4 weeks to {x:%d %b %Y})'::TOOLTIP_FORMAT, 'series'::HOVER_FOCUS, 'bottom'::LEGEND,
       'Łyczek is late on four of ten loads, month after month'::TITLE,
       'Carrier-late share of the road routes, rolling four weeks, by goods issue week'::SUBTITLE
FROM r WHERE n4 >= 10 ORDER BY week, carrier;

SELECT 6::COL; SELECT 320::HEIGHT;
WITH w AS (
    SELECT week, CASE WHEN route = 'DE0001' THEN 'DE0001 (changed carrier)' ELSE 'EU0002, EU0003 (kept)' END AS routes,
           sum(deliveries) AS n, sum(carrier_late) AS late
    FROM carrier_week WHERE week >= DATE '2026-03-09' GROUP BY ALL
), r AS (
    SELECT week, routes,
           sum(late) OVER (PARTITION BY routes ORDER BY week RANGE BETWEEN INTERVAL 21 DAY PRECEDING AND CURRENT ROW) AS late4,
           sum(n) OVER (PARTITION BY routes ORDER BY week RANGE BETWEEN INTERVAL 21 DAY PRECEDING AND CURRENT ROW) AS n4
    FROM w
)
SELECT week::XAXIS, routes::CATEGORY, 100.0 * late4 / n4::LINECHART, 'percent'::YFORMAT,
       CASE WHEN week = DATE '2026-09-07' AND routes LIKE 'DE%' THEN DATE '2026-09-07' END::XBAND_FROM,
       CASE WHEN week = DATE '2026-09-07' AND routes LIKE 'DE%' THEN DATE '2026-11-02' END::XBAND_TO,
       CASE WHEN week = DATE '2026-09-07' AND routes LIKE 'DE%' THEN 'after the change' END::XBAND_LABEL,
       'bottom'::LEGEND,
       'Changing the carrier cut DE0001''s late share from 31 % to 7 %'::TITLE,
       'The routes that kept Łyczek stayed near 30 %'::SUBTITLE
FROM r ORDER BY week, routes;

SELECT 6::COL; SELECT 320::HEIGHT;
SELECT 'none'::TOOLBAR;
SELECT 'Late share, 26 weeks: <5:good; <20:warn; bad'::THRESHOLDS;
SELECT split_part(r.carrier_name, ' ', 1) AS "Carrier" ::TABLE, r.deliveries AS "Deliveries",
       round(100 * l.late_share, 1) AS "Late share, 26 weeks" ::PERCENT, r.freight_eur AS "Freight" ::MONEY,
       coalesce(r.penalties_caused_eur, 0) AS "Penalties caused" ::MONEY,
       r.confirmed_late AS "Confirmed late", r.damage_claims AS "Damage claims",
       'What each carrier costs, last 12 weeks'::TITLE,
       'Late share over 26 weeks, as used for planning'::SUBTITLE
FROM carrier_risk r JOIN carrier_late_rate l USING (carrier)
ORDER BY "Penalties caused" DESC;

-- ───────────────────────────────────────────── Forecast
SELECT 'Forecast'::TAB;

SELECT route AS route ::BUTTONS, 'Route'::LABEL FROM (VALUES ('EU0002'), ('DE0001'), ('EU0003')) t(route);

SELECT 12::COL; SELECT 360::HEIGHT;
SELECT week::XAXIS, series::CATEGORY, deliveries::LINECHART, deliveries_low::BAND_LOWER, deliveries_high::BAND_UPPER,
       (SELECT cut_week FROM run)::XLINE, 'reveal'::ANIMATE,
       CASE WHEN series = 'Forecast' THEN 'flow' END::LINESTYLE,
       '{series}: {y:.0f} deliveries in the week of {x:%d %b %Y}'::TOOLTIP_FORMAT,
       'Route ' || getvariable('route') || ': ' || (SELECT round(sum(deliveries))::BIGINT FROM volume
           WHERE route = getvariable('route') AND series = 'Forecast') || ' deliveries in the next 13 weeks'::TITLE,
       'Deliveries per week by goods issue; AutoETS forecast with its 90 % interval'::SUBTITLE
FROM volume
WHERE route = getvariable('route') AND week >= DATE '2026-01-12'
ORDER BY week, series;

SELECT 6::COL; SELECT 250::HEIGHT;
SELECT route::XAXIS, 100 * wape_autoets AS "AutoETS" ::BARCHART, 100 * wape_last_13_mean AS "Mean of last 13 weeks" ::BARCHART,
       'percent'::YFORMAT, ''::DATALABELS,
       'The forecast beats the 13-week mean on every route'::TITLE,
       'Error on the 13 held-out weeks (WAPE, lower is better)'::SUBTITLE
FROM volume_check ORDER BY route;

SELECT 6::COL; SELECT 250::HEIGHT;
SELECT split_part(carrier_name, ' ', 1)::XAXIS, 100 * late_share::BARCHART, 'percent'::YFORMAT, ''::DATALABELS,
       CASE WHEN late_share > 0.2 THEN 'unreliable' ELSE 'reliable' END::CATEGORY,
       'unreliable:bad; reliable:good'::COLORS, 'none'::LEGEND,
       late_26w AS "Late" ::TOOLTIP, deliveries_26w AS "Deliveries" ::TOOLTIP,
       '{x}: {y:.1f} % ({Late} of {Deliveries} deliveries)'::TOOLTIP_FORMAT,
       'Late shares for planning: counted over 26 weeks, not forecast'::TITLE,
       'Lateness comes in bursts; a weekly model settles on the last weeks'::SUBTITLE
FROM carrier_late_rate ORDER BY late_share DESC;

-- ───────────────────────────────────────────── Next quarter
SELECT 'Next quarter'::TAB;

SELECT 'The proposal (knapsack over customer flows)'::GROUP;
SELECT count(*) FILTER (selected)::METRIC, ('Flows moved, of ' || count(*) || ' Łyczek carries')::LABEL FROM flows;
SELECT round(sum(per_week) FILTER (selected), 1)::METRIC, 'Deliveries per week moved'::LABEL FROM flows;
SELECT round(sum(spare_per_week) FILTER (NOT unreliable), 1)::METRIC, 'Spare capacity per week'::LABEL,
       '90th-percentile week of the last 52, minus the load each reliable carrier carries now.'::INFO
FROM carrier_capacity;
SELECT sum(saving_eur_quarter) FILTER (selected)::MONEY, 'Saving over 13 weeks'::LABEL FROM flows;
SELECT 1::ENDGROUP;

SELECT 6::COL; SELECT 360::HEIGHT;
WITH moved AS (
    SELECT carrier AS c, -sum(per_week) AS d FROM flows WHERE selected GROUP BY ALL
    UNION ALL SELECT to_carrier, sum(per_week) FROM flows WHERE selected GROUP BY ALL
), cap AS (
    SELECT c.carrier, split_part(c.carrier_name, ' ', 1) AS name, c.capacity_per_week, c.load_per_week,
           coalesce(sum(m.d), 0) AS delta
    FROM carrier_capacity c LEFT JOIN moved m ON m.c = c.carrier GROUP BY ALL
)
SELECT name::XAXIS, part::CATEGORY, v::BARCHART_STACKED, 1::FLIP,
       'Spare:#e9ecef; Moved in:#1a9988; Moved out:#dc3545; Today''s load:#6c757d'::COLORS, 'bottom'::LEGEND,
       '{series}: {y:.1f} deliveries per week'::TOOLTIP_FORMAT,
       'Kašpar takes 23 deliveries a week; Röhricht has no room left'::TITLE,
       'Deliveries per week against each carrier''s proven capacity'::SUBTITLE
FROM (
    SELECT 1 AS o, name, 'Today''s load' AS part, load_per_week - greatest(-delta, 0) AS v, capacity_per_week AS cap FROM cap
    UNION ALL SELECT 2, name, 'Moved out', greatest(-delta, 0), capacity_per_week FROM cap
    UNION ALL SELECT 3, name, 'Moved in', greatest(delta, 0), capacity_per_week FROM cap
    UNION ALL SELECT 4, name, 'Spare', greatest(capacity_per_week - load_per_week - greatest(delta, 0), 0), capacity_per_week FROM cap
)
ORDER BY o, cap DESC;

SELECT 6::COL; SELECT 360::HEIGHT;
SELECT per_week::XAXIS, saving_eur_quarter::SCATTER,
       CASE WHEN selected THEN 'moves to Kašpar' WHEN tier IS NULL THEN 'stays: no contract'
            ELSE 'stays: saving too small' END::CATEGORY,
       'moves to Kašpar:#1a9988; stays: no contract:#adb5bd; stays: saving too small:#e6a100'::COLORS,
       customer_name::LABEL, 4::LABEL_TOP, saving_eur_quarter::RANK, 0::REFLINE, '€'::YFORMAT, 'bottom'::LEGEND,
       customer_name AS "Customer" ::TOOLTIP, route AS "Route" ::TOOLTIP,
       '{Customer} ({Route}): {y:€} over the quarter, {x:.1f} deliveries a week'::TOOLTIP_FORMAT, 'single'::TOOLTIP_MODE,
       'Only flows with a contract penalty pay for the move'::TITLE,
       'Each dot is a customer flow Łyczek carries today'::SUBTITLE
FROM flows ORDER BY saving_eur_quarter DESC;

SELECT 12::COL;
SELECT 'Deliveries per week: sum; Saving next quarter: sum'::TOTALS;
SELECT 'Saving next quarter: top 3'::HIGHLIGHT;
SELECT customer_name AS "Customer" ::TABLE, tier AS "Tier" ::BADGE, route AS "Route", per_week AS "Deliveries per week",
       saving_eur_quarter AS "Saving next quarter" ::MONEY, split_part(to_carrier_name, ' ', 1) AS "New carrier",
       problem AS "Sign off in",
       'The 18 flows to move, by saving'::TITLE
FROM flows WHERE selected ORDER BY saving_eur_quarter DESC;

-- ───────────────────────────────────────────── This week's truck
SELECT 'This week''s truck'::TAB;

SELECT v AS strategy ::BUTTONS, l::OPTION_LABEL, 'Who rides on the free 12 t truck?'::LABEL
FROM (VALUES (1, 'penalties', 'Avoid penalties'), (2, 'loyalty', 'Best customers first'),
             (3, 'profit', 'Most goods value'), (4, 'equal fill', 'Equal fill')) t(o, v, l)
ORDER BY o;

SELECT 'On the truck with this strategy'::GROUP;
SELECT count(*)::METRIC, ('Deliveries, of ' || (SELECT count(*) FROM open_deliveries) || ' open')::LABEL
FROM open_deliveries WHERE list_contains(strategies, getvariable('strategy'));
SELECT count(DISTINCT customer)::METRIC, 'Customers'::LABEL
FROM open_deliveries WHERE list_contains(strategies, getvariable('strategy'));
SELECT sum(penalty_avoided_eur)::MONEY, 'Penalties avoided'::LABEL,
       'Expected: (Łyczek''s late share − Kašpar''s) × the customer''s average penalty per late delivery.'::INFO
FROM open_deliveries WHERE list_contains(strategies, getvariable('strategy'));
SELECT sum(value_eur)::MONEY, 'Goods value on the truck'::LABEL
FROM open_deliveries WHERE list_contains(strategies, getvariable('strategy'));
SELECT count(*) FILTER (tier IN ('PLAT', 'GOLD'))::METRIC, 'For platinum or gold customers'::LABEL
FROM open_deliveries WHERE list_contains(strategies, getvariable('strategy'));
SELECT 1::ENDGROUP;

SELECT 6::COL; SELECT 300::HEIGHT;
SELECT s.label::XAXIS, coalesce(sum(o.penalty_avoided_eur), 0)::BARCHART, '€'::YFORMAT, ''::DATALABELS,
       CASE WHEN s.v = getvariable('strategy') THEN 'chosen' ELSE 'other' END::CATEGORY,
       'chosen:#fff100; other:#dee2e6'::COLORS, 'none'::LEGEND, 'tween'::TRANSITION,
       'Avoiding penalties saves 3.7 times what the profit view does'::TITLE,
       'Penalties avoided by each strategy on the same truck'::SUBTITLE
FROM (VALUES ('penalties', 'Avoid penalties'), ('loyalty', 'Best customers first'), ('profit', 'Most goods value'),
             ('equal fill', 'Equal fill')) s(v, label)
LEFT JOIN open_deliveries o ON list_contains(o.strategies, s.v)
GROUP BY ALL ORDER BY 2 DESC;

SELECT 6::COL; SELECT 300::HEIGHT;
SELECT s.label::XAXIS, count(o.delivery) FILTER (o.tier IN ('PLAT', 'GOLD'))::BARCHART, ''::DATALABELS,
       CASE WHEN s.v = getvariable('strategy') THEN 'chosen' ELSE 'other' END::CATEGORY,
       'chosen:#fff100; other:#dee2e6'::COLORS, 'none'::LEGEND, 'tween'::TRANSITION,
       'The profit view leaves the best customers behind'::TITLE,
       'Deliveries for platinum or gold customers on the truck'::SUBTITLE
FROM (VALUES ('penalties', 'Avoid penalties'), ('loyalty', 'Best customers first'), ('profit', 'Most goods value'),
             ('equal fill', 'Equal fill')) s(v, label)
LEFT JOIN open_deliveries o ON list_contains(o.strategies, s.v)
GROUP BY ALL ORDER BY 2 DESC;

SELECT 12::COL;
SELECT 'Weight (kg): sum; Goods value: sum; Penalty avoided: sum'::TOTALS;
SELECT delivery AS "Delivery number" ::TABLE, customer_name AS "Customer", tier AS "Tier" ::BADGE, route AS "Route",
       requested AS "Requested", round(weight_kg)::BIGINT AS "Weight (kg)", value_eur AS "Goods value" ::MONEY,
       penalty_avoided_eur AS "Penalty avoided" ::MONEY,
       'The deliveries on the truck'::TITLE
FROM open_deliveries WHERE list_contains(strategies, getvariable('strategy'))
ORDER BY penalty_avoided_eur DESC, value_eur DESC;
