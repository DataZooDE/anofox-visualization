---
title: The new check finds faults two days earlier
subtitle: Results of the pilot
author: Quality team
format: slides
---
```{sql}
#| include: false
CREATE TABLE pilot AS SELECT
  CASE WHEN i % 2 = 0 THEN 'New check' ELSE 'Old check' END AS method,
  CASE WHEN i % 2 = 0 THEN 3 ELSE 5 END + ((i * 7) % 11) / 5.0 - 1 AS days
FROM range(80) t(i);
```

# Every second part went through the new check
```{diagram}
flowchart LR
parts[80 parts] --> digit{Last digit}
digit -->|even| new(New check: 40)
digit -->|odd| old(Old check: 40)
```

# Faults show after 3 days instead of 5
```{sql}
#| label: fig-days
#| fig-cap: Days until a fault is found, 40 parts per check
SELECT method ::XAXIS, days ::BOXPLOT, 'Days' ::YTITLE FROM pilot;
```

# What the pilot can and cannot say
:::: {.columns}
::: {.column width="50%"}
### It can
- Compare both checks on the same line
- Show the spread, not only the average
:::
::: {.column width="50%"}
### It cannot
- Say anything about the second line
- Show effects beyond six weeks
:::
::::
