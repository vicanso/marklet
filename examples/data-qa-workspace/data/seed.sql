DROP TABLE IF EXISTS refunds;
DROP TABLE IF EXISTS orders;
DROP TABLE IF EXISTS customers_summary;
DROP TABLE IF EXISTS internal_audit_logs;

CREATE TABLE orders (
  order_id TEXT PRIMARY KEY,
  customer_name TEXT NOT NULL,
  status TEXT NOT NULL,
  total_cents INTEGER NOT NULL,
  channel TEXT NOT NULL,
  created_at TEXT NOT NULL,
  internal_fraud_note TEXT
);

CREATE TABLE refunds (
  refund_id TEXT PRIMARY KEY,
  order_id TEXT NOT NULL,
  reason TEXT NOT NULL,
  amount_cents INTEGER NOT NULL,
  status TEXT NOT NULL,
  requested_at TEXT NOT NULL,
  FOREIGN KEY (order_id) REFERENCES orders(order_id)
);

CREATE TABLE customers_summary (
  customer_name TEXT PRIMARY KEY,
  tier TEXT NOT NULL,
  lifetime_orders INTEGER NOT NULL,
  city TEXT NOT NULL
);

CREATE TABLE internal_audit_logs (
  log_id INTEGER PRIMARY KEY AUTOINCREMENT,
  operator TEXT NOT NULL,
  action TEXT NOT NULL,
  note TEXT NOT NULL,
  logged_at TEXT NOT NULL
);

INSERT INTO customers_summary (customer_name, tier, lifetime_orders, city) VALUES
  ('Alice Zhang', 'vip', 18, 'Shanghai'),
  ('Bob Lin', 'gold', 7, 'Hangzhou'),
  ('Carol Wu', 'standard', 2, 'Shenzhen'),
  ('David Chen', 'vip', 24, 'Beijing');

INSERT INTO orders (order_id, customer_name, status, total_cents, channel, created_at, internal_fraud_note) VALUES
  ('ORD-2026001', 'Alice Zhang', 'refund_requested', 49900, 'app', '2026-11-28T09:15:00Z', 'verified_buyer'),
  ('ORD-2026002', 'Bob Lin', 'delivered', 18900, 'web', '2026-11-29T14:20:00Z', 'clean'),
  ('ORD-2026003', 'Carol Wu', 'refund_requested', 129900, 'web', '2026-11-30T11:05:00Z', 'high_value_check'),
  ('ORD-2026004', 'David Chen', 'shipped', 8400, 'vip', '2026-12-01T16:40:00Z', 'clean'),
  ('ORD-2026005', 'Alice Zhang', 'refunded', 25900, 'app', '2026-12-02T08:10:00Z', 'approved_by_lead'),
  ('ORD-2026006', 'Bob Lin', 'delivered', 32900, 'app', '2026-12-02T19:30:00Z', 'clean');

INSERT INTO refunds (refund_id, order_id, reason, amount_cents, status, requested_at) VALUES
  ('REF-9001', 'ORD-2026001', 'Keycap rattle on mechanical keyboard', 49900, 'pending_review', '2026-11-29T10:00:00Z'),
  ('REF-9002', 'ORD-2026003', 'Monitor arrived with dead pixels', 129900, 'pending_review', '2026-12-01T09:30:00Z'),
  ('REF-9003', 'ORD-2026005', 'Size exchange out of stock', 25900, 'approved', '2026-12-02T10:15:00Z');

INSERT INTO internal_audit_logs (operator, action, note, logged_at) VALUES
  ('sec-bot', 'flag_check', 'Manual audit marker — never expose via ad-hoc SQL', '2026-12-01T00:00:00Z');
