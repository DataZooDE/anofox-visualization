---
title: We recommend renting the second warehouse
subtitle: Options for the autumn peak
author: Operations
format: slides
---

# Orders outgrow the current warehouse in October
```{sql}
#| label: fig-capacity
#| fig-cap: Orders per day, forecast, against today's capacity of 900
SELECT month ::XAXIS, orders ::BARCHART, 900 ::REFLINE, 'Orders per day' ::YTITLE
FROM (VALUES ('Aug', 720), ('Sep', 850), ('Oct', 980), ('Nov', 1240), ('Dec', 1130)) t(month, orders);
```

# Renting is ready in time and keeps us flexible
::: {.card number=01}
### Rent
Ready in 6 weeks, 14 T€ a month, can end in spring.
:::

::: {.card number=02}
### Build
Ready in 14 months, 900 T€, ours for good.
:::

::: {.card number=03}
### Outsource
Ready in 10 weeks, 2.10 € an order, less control.
:::

::: {.callout-note title="Why not wait"}
In October we are 80 orders a day over capacity, in November 340.
:::

# Renting costs least to start and can end in spring
| Option | Ready in | Cost | Can end |
|:---|---:|---:|:---:|
| **Rent** | 6 weeks | 14 T€ a month | yes |
| Build | 14 months | 900 T€ | no |
| Outsource | 10 weeks | 2.10 € an order | yes |

# From the decision to the first order takes six weeks
```{diagram}
flowchart LR
sign[Sign the lease] --> fit(Fit shelves)
fit --> staff(Train staff)
staff --> test{Trial run ok?}
test -->|yes| go((Open))
```
