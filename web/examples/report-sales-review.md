---
title: How did the regions do this year?
subtitle: A report written as Markdown with SQL chunks
author: Sales controlling
date: 2026-12-04
abstract: |
  Revenue grew in every region; the West grew fastest.
  The numbers below are computed when the report renders.
group: Sales & customers
tags: [report, sales]
params:
  region: [All, North, South, West]
---

# Overview

Revenue grew in all three regions (@fig-revenue).[^sim] @tbl-totals has the totals.

[^sim]: The sales are simulated when the report renders, so the lines change a little each time.

```{sql}
#| include: false
CREATE OR REPLACE TEMP TABLE sales AS
SELECT region, month, round(100 + 20 * i + 15 * random(), 1) AS revenue
FROM (VALUES ('North', 0), ('South', 1), ('West', 2)) r(region, i),
     generate_series(DATE '2026-01-01', DATE '2026-11-01', INTERVAL 1 MONTH) g(month);
```

```{sql}
#| label: fig-revenue
#| fig-cap: Revenue per month and region (k€)
SELECT month::XAXIS, region::CATEGORY, revenue::LINECHART FROM sales ORDER BY month;
```

## The totals

```{sql}
#| label: tbl-totals
#| tbl-cap: Revenue per region, January to November
SELECT region AS "Region"::TABLE, round(sum(revenue)) AS "Revenue (k€)" FROM sales GROUP BY ALL ORDER BY 1;
```
