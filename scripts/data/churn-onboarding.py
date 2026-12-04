"""#1332: the churn case's customers (simulated, with a planted truth).

A B2B software company, 6,000 customers who signed up between 2024-12 and
2026-10, followed until the data cut 2026-11-30. Time to churn is Weibull
with proportional hazards (shape 1.3): the truth the dashboard checks against.

  hazard ratio  onboarding call 0.65 · Pro plan 0.55 · large company 0.75

Two traps for the usual charts:
- censoring: onboarding calls only started 2025-10-01, so every customer who
  had one is newer, and most customers of any age haven't left yet;
- confounding: the call is offered to 75 % of new Pro customers but 30 % of
  Basic ones, and Pro customers stay longer anyway.

  python3 scripts/data/churn-onboarding.py > customers.csv
  duckdb -c "COPY (FROM read_csv('customers.csv') ORDER BY customer_id)
             TO 'web/data/churn/customers.parquet' (FORMAT parquet, COMPRESSION zstd)"
"""
import sys
from datetime import date, timedelta

import numpy as np

rng = np.random.default_rng(1332)
n = 6000
start, cut, calls_from = date(2024, 12, 1), date(2026, 11, 30), date(2025, 10, 1)
last_signup = date(2026, 10, 31)
span = (last_signup - start).days
# a growing business: signups from the first month on, more of them lately
signup_day = (span * rng.uniform(0.0, 1.0, n) ** 0.75).astype(int)
signup = np.array([start + timedelta(days=int(d)) for d in signup_day])
pro = rng.uniform(size=n) < 0.35
large = rng.uniform(size=n) < np.where(pro, 0.45, 0.20)
after = signup >= calls_from
call = after & (rng.uniform(size=n) < np.where(pro, 0.75, 0.30))

TRUE_HR = {"onboarding_call": 0.65, "plan_pro": 0.55, "company_large": 0.75}
shape = 1.3
scale_months = 14.0  # Basic, small, no call: S(t) = exp(-(t/14)^1.3)
lp = (np.log(TRUE_HR["onboarding_call"]) * call + np.log(TRUE_HR["plan_pro"]) * pro
      + np.log(TRUE_HR["company_large"]) * large)
# Weibull PH: S(t | x) = exp(-(t / scale)^shape * exp(lp))
u = rng.uniform(size=n)
t_churn = scale_months * (-np.log(u) / np.exp(lp)) ** (1 / shape)
follow = np.array([(cut - s).days for s in signup]) / (365.25 / 12)
churned = t_churn <= follow
months = np.round(np.where(churned, t_churn, follow), 2)

w = sys.stdout.write
w("customer_id,signup,plan,company_size,onboarding_call,months,churned\n")
for i in range(n):
    w(f"C{i + 1:05d},{signup[i]},{'Pro' if pro[i] else 'Basic'},{'large' if large[i] else 'small'},"
      f"{str(bool(call[i])).lower()},{months[i]:.2f},{str(bool(churned[i])).lower()}\n")
