-- Spike S3: 10 M-row table for the grid. Run as superuser against database postgres:
--   podman exec -i no50kyear-pg18 psql -U postgres -v rows=10000000 < setup.sql
DROP DATABASE IF EXISTS no50kyear_s3 WITH (FORCE);
CREATE DATABASE no50kyear_s3 OWNER no50kyear_owner;
REVOKE TEMPORARY ON DATABASE no50kyear_s3 FROM PUBLIC;
\c no50kyear_s3
REVOKE CREATE ON SCHEMA public FROM PUBLIC;
SET ROLE no50kyear_owner;
CREATE SCHEMA ws_1;
GRANT USAGE ON SCHEMA ws_1 TO no50kyear_app;
CREATE TABLE ws_1.t_1 (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  rev integer NOT NULL DEFAULT 1,
  updated_at timestamptz NOT NULL DEFAULT now(),
  f_name text, f_sku text, f_cat text, f_qty integer,
  f_price numeric(12,2), f_date date, f_note text
);
INSERT INTO ws_1.t_1 (f_name, f_sku, f_cat, f_qty, f_price, f_date, f_note)
SELECT 'Artikel ' || substr(md5(i::text), 1, 8),
       'SKU-' || lpad((i % 1000000)::text, 6, '0'),
       'Kategorie ' || lpad((1 + (i * 7919) % 20)::text, 2, '0'),
       CASE WHEN i % 20 = 0 THEN NULL ELSE (i * 2654435761 % 1000)::int END,
       ((i * 40503 % 1000000) / 100.0)::numeric(12,2),
       CASE WHEN i % 33 = 0 THEN NULL ELSE date '2020-01-01' + (i * 97 % 2500)::int END,
       CASE WHEN i % 10 = 0 THEN 'Notiz ' || i ELSE NULL END
FROM generate_series(1::bigint, :rows) AS i;
CREATE INDEX ix_name ON ws_1.t_1 (f_name, id);
CREATE INDEX ix_qty ON ws_1.t_1 (f_qty, id);
CREATE INDEX ix_date ON ws_1.t_1 (f_date, id);
CREATE INDEX ix_cat ON ws_1.t_1 (f_cat, id);
CREATE INDEX ix_cat_name ON ws_1.t_1 (f_cat, f_name, id);
-- no index for price: the unindexed sort is measured on purpose
ALTER TABLE ws_1.t_1 ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;
GRANT SELECT, UPDATE ON ws_1.t_1 TO no50kyear_app;
CREATE POLICY p_select ON ws_1.t_1 FOR SELECT TO no50kyear_app USING (
  (SELECT current_setting('no50kyear.ws', true)) = '1');
CREATE POLICY p_update ON ws_1.t_1 FOR UPDATE TO no50kyear_app USING (
  (SELECT current_setting('no50kyear.ws', true)) = '1'
  AND (SELECT 'editor' = ANY (string_to_array(current_setting('no50kyear.roles', true), ','))));
VACUUM ANALYZE ws_1.t_1;
