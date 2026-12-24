-- tickets: one row per support ticket (deterministic)
CREATE TABLE tickets AS
SELECT i AS ticket, DATE '2026-04-01' + (i % 90)::INT AS opened,
       CASE WHEN i % 10 < 5 THEN 'Login' WHEN i % 10 < 8 THEN 'Billing' ELSE 'Delivery' END AS topic,
       CASE WHEN i % 2 = 0 THEN 'Chat' ELSE 'Mail' END AS channel,
       (CASE WHEN i % 2 = 0 THEN 4 ELSE 20 END) + (i * 7) % 13 AS hours_to_close
FROM range(600) t(i);
