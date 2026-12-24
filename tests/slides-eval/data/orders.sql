-- orders: one row per month, region and customer type (deterministic)
CREATE TABLE orders AS
SELECT DATE '2026-01-01' + to_months(m::INT) AS month, region, customer,
       CASE customer WHEN 'New' THEN 100 - r * 5 ELSE 80 + m * 12 - r * 8 END AS orders,
       (CASE customer WHEN 'New' THEN 100 - r * 5 ELSE 80 + m * 12 - r * 8 END) * (40 + r * 3) AS revenue
FROM range(6) a(m),
     (VALUES ('South', 0), ('West', 1), ('North', 2), ('East', 3)) b(region, r),
     (VALUES ('New'), ('Repeat')) c(customer);
