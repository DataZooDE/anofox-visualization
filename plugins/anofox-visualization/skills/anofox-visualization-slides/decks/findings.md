---
title: Repeat customers now carry our growth
subtitle: Sales review, second quarter
author: Sales team
format: slides
charts: editable
---
```{sql}
#| include: false
CREATE TABLE sales AS SELECT * FROM (VALUES
  (DATE '2026-01-01', 'New', 410), (DATE '2026-01-01', 'Repeat', 380),
  (DATE '2026-02-01', 'New', 405), (DATE '2026-02-01', 'Repeat', 420),
  (DATE '2026-03-01', 'New', 398), (DATE '2026-03-01', 'Repeat', 465),
  (DATE '2026-04-01', 'New', 402), (DATE '2026-04-01', 'Repeat', 520),
  (DATE '2026-05-01', 'New', 391), (DATE '2026-05-01', 'Repeat', 575),
  (DATE '2026-06-01', 'New', 396), (DATE '2026-06-01', 'Repeat', 640)
) t(month, customer, revenue);
CREATE TABLE regions AS SELECT * FROM (VALUES
  ('South', 312), ('West', 268), ('North', 241), ('East', 215)
) t(region, revenue);
```

# Repeat revenue is up 68 % since January, new business is flat
```{sql}
#| label: fig-growth
#| fig-cap: Monthly revenue by customer type, thousand euros
SELECT month ::XAXIS, revenue ::LINECHART, customer ::CATEGORY, 'Revenue (T€)' ::YTITLE
FROM sales ORDER BY month, customer DESC;
```

::: notes
Start with the gap that opens in March: that is when the reorder reminder went live.
:::

# The South brings in almost a third of June revenue
```{sql}
#| label: fig-regions
#| fig-cap: June revenue by region, thousand euros
SELECT region ::XAXIS, revenue ::BARCHART, true ::FLIP, 'outside' ::DATALABELS, 'Revenue (T€)' ::YTITLE
FROM regions ORDER BY revenue DESC;
```

# Next: bring the reminder to the other three regions
- **July:** switch it on in the West and the North
- **August:** switch it on in the East
- **September:** compare repeat revenue with this quarter

::: {.callout-note title="Decision needed today"}
Approve 12 T€ for the roll-out.
:::
