---
title: "Churn review: does the onboarding call keep customers longer?"
subtitle: Survival models in a report — Markdown with SQL chunks
author: Customer success team
date: today
abstract: |
  Two usual charts disagree about the onboarding call. A survival model that
  counts the customers still active, and compares like with like, finds that
  the call cuts the monthly chance of cancelling by about a third.
group: Sales & customers
tags: [report, statistics, churn, survival, anofox_statistics]
params:
  plan: [Basic, Pro]
  size: [small, large]
---

```{sql}
#| include: false
-- The customer table (6,000 customers, read on 30 November 2026), and the
-- numbers the text quotes. Computed live by anofox_statistics.
LOAD anofox_statistics;
CREATE OR REPLACE TEMP TABLE ch AS
SELECT *, churned::DOUBLE AS ev, onboarding_call::DOUBLE AS oc,
       (plan = 'Pro')::DOUBLE AS pro, (company_size = 'large')::DOUBLE AS big,
       CASE WHEN onboarding_call THEN 'with call' ELSE 'without call' END AS call_group
FROM read_parquet('data/churn/customers.parquet');
CREATE OR REPLACE TEMP TABLE ch_truth AS
FROM (VALUES ('Onboarding call', 0.65, 1), ('Pro plan', 0.55, 2), ('Large company', 0.75, 3)) t(term, truth, row_order);
CREATE OR REPLACE TEMP TABLE ch_models AS
SELECT cox_fit_agg(months, [oc], ev) AS raw,
       cox_fit_agg(months, [oc, pro, big], ev) AS adj
FROM ch;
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
```

```{sql}
SELECT '**In short.** The call cuts the monthly chance of cancelling by about **{{cut_adj}} %** — once every customer is counted for as long as we have seen them, and customers of the same plan and size are compared. The two charts a customer report would show get it wrong in opposite directions.'::MARKDOWN,
       'card'::MARKDOWN_STYLE, 'tip: The answer'::MARKDOWN_TONE, * FROM ch_n;
```

# The question

A software company started **onboarding calls** on 1 October 2025: a 45-minute call in a new customer's first week. A year on, the customer team wants to know whether to keep paying for them. The data is every customer since December 2024, read on 30 November 2026.[^sim]

[^sim]: The customer table is simulated (scripts/data/churn-onboarding.py) with the call's true effect planted — it cuts the monthly chance of cancelling to 0.65 times — so every estimate here can be checked against the truth.

```{sql}
SELECT n::METRIC, 'customers'::LABEL FROM ch_n;
SELECT churned_n::METRIC, 'have cancelled'::LABEL FROM ch_n;
SELECT active_pct::PERCENT, 'are still active'::LABEL FROM ch_n;
```

# What the usual charts say

Two charts from any customer report: how long the customers who left had stayed (@fig-tenure), and the share who cancelled (@fig-share).

```{sql}
#| label: fig-tenure
#| fig-cap: Months before cancelling, customers who left
SELECT call_group::XAXIS, call_group::CATEGORY, round(avg(months), 1) ::BARCHART,
       'with call:#2563eb; without call:neutral'::COLORS, 'none'::LEGEND
FROM ch WHERE churned GROUP BY ALL ORDER BY 1;
```

```{sql}
#| label: fig-share
#| fig-cap: Share of customers who cancelled, %
SELECT call_group::XAXIS, call_group::CATEGORY, round(100 * avg(churned::INT), 1) ::BARCHART,
       'with call:#2563eb; without call:neutral'::COLORS, 'none'::LEGEND
FROM ch GROUP BY ALL ORDER BY 1;
```

```{sql}
SELECT 'The first says customers with a call leave **sooner**: {{ten_call}} months against {{ten_nocall}}. The second says the call cuts churn by **{{churn_cut}} %**: {{churn_call}} % of them cancelled against {{churn_nocall}} %. They can''t both be right — and neither is.'::MARKDOWN, * FROM ch_n;
```

# Most customers haven't left yet

```{sql}
SELECT 'The calls only started in October 2025, so every customer who had one is fairly new: on average {{follow_call}} months with us, against {{follow_nocall}} for the others. A new customer can only have left early — so the customers with a call *who left* left early, and the first chart blames the call. And a new customer has had little time to leave at all — so the second chart credits the call with churn it simply hasn''t had time to see.'::MARKDOWN, * FROM ch_n;
```

```{sql}
#| label: fig-signups
#| fig-cap: New customers per month, with and without a call
SELECT date_trunc('month', signup)::XAXIS, call_group::CATEGORY, count(*) ::BARCHART_STACKED,
       'with call:#2563eb; without call:neutral'::COLORS, 'end'::LEGEND
FROM ch GROUP BY ALL ORDER BY 1;
```

::: {.callout-important title="Censored, not missing"}
A customer who is still active isn't missing data. They tell us they stayed *at least* this long — and a fair comparison has to use that.
:::

# Counting everyone

The **Kaplan–Meier curve** [@kaplan1958] uses every customer for as long as we have seen them: month by month, of the customers still with us, how many cancel. A customer still active after 3 months counts for those 3 months and then leaves the count (@fig-km).

```{sql}
#| label: fig-km
#| fig-cap: Share of customers still with us, by month since signing up
SELECT anofox_plot_curve(k, x_label := 'months since signing up', y_label := 'still a customer')
FROM kaplan_meier_by('ch', call_group, months, ev) k;
```

```{sql}
SELECT 'With the call the curve stays higher, and the log-rank test says the gap is no accident (p {{logrank_p}}). Compared this way, the call cuts the monthly chance of cancelling by **{{cut_raw}} %** (hazard ratio {{hr_raw}}). That is closer — but still too good: the calls went mostly to **Pro** customers ({{pro_call}} % of those with a call against {{pro_nocall}} % of the others), and Pro customers stay longer anyway.'::MARKDOWN, * FROM ch_n;
```

# The call's own effect

A **Cox model** [@cox1972] compares customers who differ only in the call: same plan, same company size. It gives each factor its own hazard ratio — below 1 means fewer cancellations, month after month (@fig-cox). The customers are simulated, so @tbl-truth sets each estimate next to the truth.

```{sql}
#| label: fig-cox
#| fig-cap: Hazard ratio of each factor, with its 95 % interval
SELECT anofox_plot_terms(t)
FROM (
  SELECT f.term, m.adj.hazard_ratios[f.row_order] AS estimate,
         m.adj.hr_conf_low[f.row_order] AS conf_low, m.adj.hr_conf_high[f.row_order] AS conf_high,
         true AS exponentiate
  FROM ch_truth f, ch_models m) t;
```

```{sql}
#| label: tbl-truth
#| tbl-cap: The Cox model's estimates and the truth planted in the data
SELECT t.term AS "Factor" ::TABLE, t.truth AS "True hazard ratio" ::NOBAR,
       round(m.adj.hazard_ratios[t.row_order], 2) AS "Cox estimate" ::NOBAR,
       printf('%.2f–%.2f', m.adj.hr_conf_low[t.row_order], m.adj.hr_conf_high[t.row_order]) AS "95 % interval"
FROM ch_truth t, ch_models m ORDER BY t.row_order;
```

```{sql}
SELECT 'With plan and size held equal, the call cuts the monthly chance of cancelling by **{{cut_adj}} %** (hazard ratio {{hr_adj}}, 95 % interval {{hr_lo}}–{{hr_hi}}), and every truth lies inside its interval. The model''s main assumption — that each factor''s effect is the same in month 2 as in month 12 — holds up (proportional-hazards check, p = {{zph_p}}).'::MARKDOWN, * FROM ch_n;
```

# What a call is worth

The model draws one kind of customer's chance of still being with us, with and without the call (@fig-worth). The report's parameters pick the customer: `plan` and `size`.

```{sql}
#| label: fig-worth
#| fig-cap: Still a customer, %, by month since signing up (Cox model, the customer the parameters pick)
SELECT s.time::XAXIS, s.who::CATEGORY, round(100 * s.surv, 1) ::LINECHART,
       'with call:#2563eb; without call:neutral'::COLORS, 'end'::LEGEND, 'none'::POINTS, 'months since signing up'::XTITLE
FROM (
  SELECT who, unnest(cox_survival(m.adj, [c, (coalesce(getvariable('plan'), 'Basic') = 'Pro')::DOUBLE,
                                          (coalesce(getvariable('size'), 'small') = 'large')::DOUBLE],
                                  range(0, 25)::DOUBLE[]), recursive := true)
  FROM ch_models m, (VALUES ('with call', 1.0), ('without call', 0.0)) w(who, c)) s
ORDER BY 1;
```

```{sql}
WITH s AS (
  SELECT c, unnest(cox_survival(m.adj, [c, (coalesce(getvariable('plan'), 'Basic') = 'Pro')::DOUBLE,
                                        (coalesce(getvariable('size'), 'small') = 'large')::DOUBLE], [12]), recursive := true)
  FROM ch_models m, (VALUES (1.0), (0.0)) w(c))
SELECT round(100 * (max(surv) FILTER (c = 1) - max(surv) FILTER (c = 0)))::METRIC,
       'more of every 100 such customers still with us after a year'::LABEL FROM s;
```

The gain is largest where churn is highest — small Basic customers — because the call cuts the same share of a bigger risk.

# What to do

```{sql}
SELECT '- **Keep the calls.** They cut the monthly chance of cancelling by about {{cut_adj}} %, for any plan and size.
- **Offer them to Basic customers first.** They got the call least often and gain the most from it.
- **Judge retention by everyone, for as long as you''ve seen them.** With most customers still active, the customers who left and the share who left both mislead; compare like with like.'::MARKDOWN, * FROM ch_n;
```

# How the data was made {.appendix}

The table holds 6,000 customers of a B2B software company who signed up between December 2024 and October 2026. Time to cancelling follows a Weibull distribution with proportional hazards: the call multiplies the monthly chance of cancelling by 0.65, a Pro plan by 0.55, a large company by 0.75. Calls started on 1 October 2025 and went more often to Pro customers. Customers still active on 30 November 2026 are censored there. The script is `scripts/data/churn-onboarding.py` (seed 1332).

```{=bibtex}
@article{kaplan1958,
  author = {Kaplan, Edward L. and Meier, Paul},
  title = {Nonparametric Estimation from Incomplete Observations},
  journal = {Journal of the American Statistical Association},
  volume = {53}, number = {282}, pages = {457--481}, year = {1958}
}
@article{cox1972,
  author = {Cox, David R.},
  title = {Regression Models and Life-Tables},
  journal = {Journal of the Royal Statistical Society: Series B},
  volume = {34}, number = {2}, pages = {187--220}, year = {1972}
}
```
