-- SPDX-License-Identifier: MIT OR Apache-2.0

-- Outbound webhooks (plan 6.4b, step6-goal.md Q14, Q15).
--
-- * `meta.webhook` — an address of a workspace that automations can call,
--   with the secret its calls are signed with. Administrators make and
--   change them; members read them (an automation that calls one runs in
--   the writer's transaction) — but no one reads the secret through the
--   app role: it is shown once when it is made or renewed, and the job
--   that delivers reads it as the owner.
-- * `meta.webhook_delivery` — each call: what is sent (made in the write
--   that set it going, as the writer reads the record), its state, how
--   often it was tried and what the other side answered last. Written by
--   the member whose write made it, read and sent again by administrators.
--
-- Not in backups: a backup carries no secrets, and deliveries are a log.
--
-- Written to run again on a database that has them.
CREATE TABLE IF NOT EXISTS meta.webhook (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL REFERENCES meta.workspace ON DELETE CASCADE,
  name          text NOT NULL,
  internal_name meta.internal_name NOT NULL,
  url           text NOT NULL,
  secret        text NOT NULL,
  created_by    uuid REFERENCES meta.usr ON DELETE SET NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  UNIQUE (workspace_id, internal_name),
  UNIQUE (workspace_id, id)
);

CREATE TABLE IF NOT EXISTS meta.webhook_delivery (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL,
  webhook_id    bigint NOT NULL,
  automation_id bigint,
  record_id     bigint,
  event         text NOT NULL,
  payload       jsonb NOT NULL,
  state         text NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting', 'delivered', 'failed')),
  attempts      integer NOT NULL DEFAULT 0,
  last_status   integer,
  last_error    text,
  created_by    uuid REFERENCES meta.usr ON DELETE SET NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  delivered_at  timestamptz,
  FOREIGN KEY (workspace_id, webhook_id) REFERENCES meta.webhook (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS webhook_delivery_latest ON meta.webhook_delivery (webhook_id, id DESC);

ALTER TABLE meta.webhook ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;
ALTER TABLE meta.webhook_delivery ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS ws_read ON meta.webhook;
DROP POLICY IF EXISTS link_read ON meta.webhook;
DROP POLICY IF EXISTS admin_insert ON meta.webhook;
DROP POLICY IF EXISTS admin_update ON meta.webhook;
DROP POLICY IF EXISTS admin_delete ON meta.webhook;
CREATE POLICY ws_read ON meta.webhook FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]));
-- A link session loads the catalog of its workspace like everyone else
-- (migration 21); the cache it fills is the one members use.
CREATE POLICY link_read ON meta.webhook FOR SELECT TO no50kyear_app
  USING (workspace_id = (SELECT meta.ctx_link_workspace()));
CREATE POLICY admin_insert ON meta.webhook FOR INSERT TO no50kyear_app
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY admin_update ON meta.webhook FOR UPDATE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY admin_delete ON meta.webhook FOR DELETE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
-- Every column but the secret to read; the secret only to write.
REVOKE ALL ON meta.webhook FROM no50kyear_app;
GRANT SELECT (id, workspace_id, name, internal_name, url, created_by, created_at) ON meta.webhook TO no50kyear_app;
GRANT INSERT (workspace_id, name, internal_name, url, secret, created_by) ON meta.webhook TO no50kyear_app;
GRANT UPDATE (name, url, secret) ON meta.webhook TO no50kyear_app;
GRANT DELETE ON meta.webhook TO no50kyear_app;

DROP POLICY IF EXISTS member_insert ON meta.webhook_delivery;
DROP POLICY IF EXISTS admin_read ON meta.webhook_delivery;
DROP POLICY IF EXISTS admin_update ON meta.webhook_delivery;
CREATE POLICY member_insert ON meta.webhook_delivery FOR INSERT TO no50kyear_app
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[])
              AND created_by IS NOT DISTINCT FROM (SELECT meta.ctx_user()));
CREATE POLICY admin_read ON meta.webhook_delivery FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY admin_update ON meta.webhook_delivery FOR UPDATE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
GRANT SELECT, INSERT, UPDATE ON meta.webhook_delivery TO no50kyear_app;
