-- @title Does the onboarding call keep customers longer?
-- @group Sales & customers
-- @tags  statistics, churn, survival, censoring, cox, story, anofox_statistics
-- @description Two usual charts disagree about the onboarding call; a survival model that counts the customers still active finds its true effect.
-- @layout story
-- @term still active: A customer who hasn't cancelled by the day the data was read. We don't know how long they'll stay, only that it is at least as long as so far. Statisticians call this censored.
-- @term Kaplan–Meier curve: The share of customers still with us after each month, counted from everyone who was a customer at that month — the ones who left and the ones still active.
-- @term hazard ratio: How much more (above 1) or less (below 1) likely a customer is to cancel in any given month, compared with a customer without the thing in question. 0.65 means 35 % less likely, month after month.
-- @term Cox model: The standard model for time until something happens. It estimates a hazard ratio for each factor at once, so the call is compared between customers of the same plan and size.
-- @term confounder: Something that drives both who gets the call and who stays — here the plan: Pro customers got the call more often and cancel less anyway.
--
-- A use case (#1332, anofox_statistics): a B2B software company started
-- onboarding calls on 1 October 2025 and wants to know whether they keep
-- customers longer. The customer table (data/churn/customers.parquet: 6,000
-- customers who signed up from December 2024 to October 2026, read on
-- 30 November 2026) is simulated with a planted truth — the call cuts the
-- monthly chance of cancelling to 0.65 times, a Pro plan to 0.55, a large
-- company to 0.75 (Weibull, proportional hazards; scripts/data/
-- churn-onboarding.py) — so every estimate below is checked against it.
-- Everything is computed live by the anofox_statistics extension: the
-- Kaplan–Meier curves (kaplan_meier_by), the log-rank test, the Cox models
-- (cox_fit_agg / cox_tidy_by), their proportional-hazards check
-- (cox_zph_agg) and the predicted curves (cox_survival).

LOAD anofox_statistics;

CREATE OR REPLACE TEMP TABLE ch AS
SELECT *, churned::DOUBLE AS ev, onboarding_call::DOUBLE AS oc,
       (plan = 'Pro')::DOUBLE AS pro, (company_size = 'large')::DOUBLE AS big,
       CASE WHEN onboarding_call THEN 'with call' ELSE 'without call' END AS call_group,
       'all' AS everyone
FROM read_parquet('data/churn/customers.parquet');

-- The planted truth (the simulation's hazard ratios).
CREATE OR REPLACE TEMP TABLE ch_truth AS
FROM (VALUES ('Onboarding call', 0.65, 1), ('Pro plan', 0.55, 2), ('Large company', 0.75, 3)) t(term, truth, row_order);

-- Two Cox models: the call alone (what a comparison of the two groups sees)
-- and the call next to plan and company size.
CREATE OR REPLACE TEMP TABLE ch_models AS
SELECT cox_fit_agg(months, [oc], ev) AS raw,
       cox_fit_agg(months, [oc, pro, big], ev) AS adj
FROM ch;

-- One row of numbers for the text.
CREATE OR REPLACE TEMP TABLE ch_n AS
WITH g AS (
  SELECT count(*) AS n, count(*) FILTER (churned) AS churned_n,
         round(100 * avg((NOT churned)::INT)) AS active_pct,
         round(avg(months) FILTER (churned AND onboarding_call), 1) AS ten_call,
         round(avg(months) FILTER (churned AND NOT onboarding_call), 1) AS ten_nocall,
         round(100 * avg(churned::INT) FILTER (onboarding_call), 1) AS churn_call,
         round(100 * avg(churned::INT) FILTER (NOT onboarding_call), 1) AS churn_nocall,
         round(100 * (1 - avg(churned::INT) FILTER (onboarding_call) / avg(churned::INT) FILTER (NOT onboarding_call))) AS churn_cut,
         round(100 * avg(pro) FILTER (onboarding_call)) AS pro_call,
         round(100 * avg(pro) FILTER (NOT onboarding_call)) AS pro_nocall,
         round(avg(months) FILTER (onboarding_call), 1) AS follow_call,
         round(avg(months) FILTER (NOT onboarding_call), 1) AS follow_nocall
  FROM ch),
lr AS (SELECT (log_rank_test_agg(months, ev, oc::INT)).p_value AS p FROM ch),
zph AS (SELECT (list_filter(cox_zph_agg(months, [oc, pro, big], ev), lambda z: z.term = 'GLOBAL')[1]).p_value AS p FROM ch)
SELECT g.*,
       round(m.raw.hazard_ratios[1], 2) AS hr_raw,
       round(m.adj.hazard_ratios[1], 2) AS hr_adj,
       round(m.adj.hr_conf_low[1], 2) AS hr_lo, round(m.adj.hr_conf_high[1], 2) AS hr_hi,
       round(100 * (1 - m.raw.hazard_ratios[1])) AS cut_raw,
       round(100 * (1 - m.adj.hazard_ratios[1])) AS cut_adj,
       CASE WHEN lr.p < 0.001 THEN '< 0.001' ELSE printf('%.3f', lr.p) END AS logrank_p,
       printf('%.2f', zph.p) AS zph_p
FROM g, ch_models m, lr, zph;

SELECT 'Does the onboarding call keep customers longer?'::DASHBOARD_TITLE;

SELECT '**In short.** Two usual charts disagree: one says the call makes customers leave sooner, the other that it cuts churn by {{churn_cut}} %. Both are fooled by customers who haven''t left yet, and by who got the call. A survival model that counts every customer finds the call cuts the monthly chance of cancelling by about **{{cut_adj}} %**; the truth planted in the data is 35 %.'::MARKDOWN,
       'card'::MARKDOWN_STYLE, 'tip: The answer in 30 seconds'::MARKDOWN_TONE, * FROM ch_n;

SELECT 'The question'::TAB;
SELECT 'A software company started **onboarding calls** on 1 October 2025: a 45-minute call in a new customer''s first week. A year on, the customer team wants to know whether to keep paying for them. The data: every customer since December 2024, read on 30 November 2026.'::MARKDOWN;
SELECT 'The customers'::GROUP;
SELECT n::METRIC, 'customers'::LABEL FROM ch_n;
SELECT churned_n::METRIC, 'have cancelled'::LABEL FROM ch_n;
SELECT active_pct::PERCENT, 'are still active'::LABEL FROM ch_n;
SELECT 1::ENDGROUP;
SELECT '> {{active_pct}} % of the customers haven''t left yet. That is the whole difficulty.'::MARKDOWN, * FROM ch_n;

SELECT 'What the usual charts say'::TAB;
SELECT 'Two charts from any customer report:'::MARKDOWN;
SELECT 6::COL;
SELECT call_group::XAXIS, call_group::CATEGORY, round(avg(months), 1) ::BARCHART, 'Months before cancelling (customers who left)'::TITLE,
       'with call:#2563eb; without call:neutral'::COLORS, 'none'::LEGEND
FROM ch WHERE churned GROUP BY ALL ORDER BY 1;
SELECT 6::COL;
SELECT call_group::XAXIS, call_group::CATEGORY, round(100 * avg(churned::INT), 1) ::BARCHART, 'Share of customers who cancelled, %'::TITLE,
       'with call:#2563eb; without call:neutral'::COLORS, 'none'::LEGEND
FROM ch GROUP BY ALL ORDER BY 1;
SELECT 'The first says customers with a call leave **sooner**: {{ten_call}} months against {{ten_nocall}}. The second says the call cuts churn by **{{churn_cut}} %**: {{churn_call}} % of them cancelled against {{churn_nocall}} %. They can''t both be right — and in fact neither is.'::MARKDOWN, * FROM ch_n;

SELECT 'Most customers haven''t left yet'::TAB;
SELECT 'The calls only started in October 2025, so every customer who had one is fairly new: on average {{follow_call}} months with us, against {{follow_nocall}} for the others. A new customer can only have left early — so the customers with a call *who left* left early, and the first chart blames the call. And a new customer has had little time to leave at all — so the second chart credits the call with churn it simply hasn''t had time to see.'::MARKDOWN, * FROM ch_n;
SELECT date_trunc('month', signup)::XAXIS, call_group::CATEGORY, count(*) ::BARCHART_STACKED,
       'New customers per month, with and without a call'::TITLE,
       'with call:#2563eb; without call:neutral'::COLORS, 'end'::LEGEND
FROM ch GROUP BY ALL ORDER BY 1;
SELECT date_trunc('month', signup)::XAXIS, round(100 * avg((NOT churned)::INT)) ::LINECHART,
       'Still active today, % of each month''s new customers'::TITLE, 'none'::POINTS
FROM ch GROUP BY ALL ORDER BY 1;
SELECT '> A customer who is still active isn''t missing data. They tell us they stayed *at least* this long — and a fair comparison has to use that.'::MARKDOWN;

SELECT 'Counting everyone: Kaplan–Meier'::TAB;
SELECT 'The **Kaplan–Meier curve** uses every customer for as long as we have seen them: month by month, of the customers still with us, how many cancel. A customer still active after 3 months counts for those 3 months and then simply leaves the count.'::MARKDOWN;
-- @name km
SELECT anofox_plot_curve(k, x_label := 'months since signing up', y_label := 'still a customer'),
       'Share of customers still with us, by month since signing up'::TITLE
FROM kaplan_meier_by('ch', call_group, months, ev) k;
SELECT 'With the call the curve stays higher, and the log-rank test says the gap is no accident (p {{logrank_p}}). Compared this way, the call cuts the monthly chance of cancelling by **{{cut_raw}} %** (hazard ratio {{hr_raw}}). That is closer — but still too good: the calls went mostly to **Pro** customers ({{pro_call}} % of those with a call against {{pro_nocall}} % of the others), and Pro customers stay longer anyway.'::MARKDOWN, * FROM ch_n;

SELECT 'The call''s own effect'::TAB;
SELECT 'A **Cox model** compares customers who differ only in the call: same plan, same company size. It gives each factor its own hazard ratio — below 1 means fewer cancellations, month after month.'::MARKDOWN;
-- @name cox
SELECT anofox_plot_terms(t), 'Hazard ratio of each factor (95 % interval)'::TITLE
FROM (
  SELECT CASE term WHEN 'x1' THEN 'Onboarding call' WHEN 'x2' THEN 'Pro plan' ELSE 'Large company' END AS term,
         exp(estimate) AS estimate, exp(conf_low) AS conf_low, exp(conf_high) AS conf_high,
         true AS exponentiate, row_order
  FROM cox_tidy_by('ch', everyone, months, [oc, pro, big], ev)) t;
SELECT 'With plan and size held equal, the call cuts the monthly chance of cancelling by **{{cut_adj}} %** (hazard ratio {{hr_adj}}, 95 % interval {{hr_lo}}–{{hr_hi}}). The model''s main assumption — that each factor''s effect is the same in month 2 as in month 12 — holds up (proportional-hazards check, p = {{zph_p}}).'::MARKDOWN, * FROM ch_n;

SELECT 'Against the truth'::TAB;
SELECT 'The customers are simulated, so we know what the call really does. Every way of looking at the data, next to the truth:'::MARKDOWN;
SELECT anofox_plot_terms(t), 'Hazard ratio of the onboarding call: three answers and the truth'::TITLE
FROM (
  SELECT 'Truth' AS model_id, 'Onboarding call' AS term, truth AS estimate, NULL::DOUBLE AS conf_low, NULL::DOUBLE AS conf_high, true AS exponentiate
  FROM ch_truth WHERE term = 'Onboarding call'
  UNION ALL
  SELECT 'Cox: call, plan and size', 'Onboarding call', m.adj.hazard_ratios[1], m.adj.hr_conf_low[1], m.adj.hr_conf_high[1], true FROM ch_models m
  UNION ALL
  SELECT 'Kaplan–Meier / Cox: call only', 'Onboarding call', m.raw.hazard_ratios[1], m.raw.hr_conf_low[1], m.raw.hr_conf_high[1], true FROM ch_models m) t;
-- @name truth
SELECT t.term AS "Factor" ::TABLE, t.truth AS "True hazard ratio" ::NOBAR,
       round(m.adj.hazard_ratios[t.row_order], 2) AS "Cox estimate" ::NOBAR,
       printf('%.2f–%.2f', m.adj.hr_conf_low[t.row_order], m.adj.hr_conf_high[t.row_order]) AS "95 % interval"
FROM ch_truth t, ch_models m ORDER BY t.row_order;
SELECT 'The Cox model lands on the truth for every factor, each truth inside its interval. The two group charts didn''t even agree on the direction; the comparison that ignores the plan credits the call with {{cut_raw}} % instead of {{cut_adj}} %.'::MARKDOWN, * FROM ch_n;

SELECT 'What a call is worth'::TAB;
SELECT 'Pick a customer, and the model draws their chance of still being with us, with and without the call:'::MARKDOWN;
SELECT plan_pick::BUTTONS, 'Plan'::LABEL FROM (VALUES ('Basic'), ('Pro')) t(plan_pick);
SELECT size_pick::BUTTONS, 'Company'::LABEL FROM (VALUES ('small'), ('large')) t(size_pick);
SELECT s.time::XAXIS, s.who::CATEGORY, round(100 * s.surv, 1) ::LINECHART,
       'Still a customer, % (Cox model, the customer you picked)'::TITLE,
       'with call:#2563eb; without call:neutral'::COLORS, 'end'::LEGEND, 'none'::POINTS, 'months since signing up'::XTITLE
FROM (
  SELECT who, unnest(cox_survival(m.adj, [c, (coalesce(getvariable('plan_pick'), 'Basic') = 'Pro')::DOUBLE,
                                          (coalesce(getvariable('size_pick'), 'small') = 'large')::DOUBLE],
                                  range(0, 25)::DOUBLE[]), recursive := true)
  FROM ch_models m, (VALUES ('with call', 1.0), ('without call', 0.0)) w(who, c)) s
ORDER BY 1;
-- @name worth
WITH s AS (
  SELECT c, unnest(cox_survival(m.adj, [c, (coalesce(getvariable('plan_pick'), 'Basic') = 'Pro')::DOUBLE,
                                        (coalesce(getvariable('size_pick'), 'small') = 'large')::DOUBLE], [12]), recursive := true)
  FROM ch_models m, (VALUES (1.0), (0.0)) w(c))
SELECT round(100 * (max(surv) FILTER (c = 1) - max(surv) FILTER (c = 0)))::METRIC,
       'more of every 100 such customers still with us after a year'::LABEL FROM s;
SELECT 'The gain is largest where churn is highest — small Basic customers — because the call cuts the same share of a bigger risk. Multiply by what a year of such a customer is worth, and set it against 45 minutes of a customer success manager.'::MARKDOWN;

SELECT 'What to do'::TAB;
SELECT '- **Keep the calls.** They cut the monthly chance of cancelling by about {{cut_adj}} % (interval {{hr_lo}}–{{hr_hi}} as a hazard ratio), for any plan and size.
- **Offer them to Basic customers first.** They got the call least often and gain the most from it.
- **Don''t judge retention by the customers who left, or by the share who left.** With most customers still active, both mislead. Count everyone for as long as you''ve seen them, and compare like with like.'::MARKDOWN, 'card'::MARKDOWN_STYLE, * FROM ch_n;
SELECT '*The customer table is simulated (scripts/data/churn-onboarding.py), with the call''s true effect planted, so the answer can be checked. Every number on this page is computed when it opens.*'::MARKDOWN;
