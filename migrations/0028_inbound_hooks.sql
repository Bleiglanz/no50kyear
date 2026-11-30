-- SPDX-License-Identifier: MIT OR Apache-2.0

-- Inbound webhooks (plan 6.4c, step6-goal.md Q16): an address
-- `/hooks/<workspace>/<app>/<name>` that another system calls with JSON,
-- which makes or updates one record of a table from places in it.
--
-- * `meta.inbound_hook` — per app: its table, a secret, and what it does
--   (`def`: mode `create` or `upsert`, the key field of an upsert, and for
--   each field the JSON Pointer it is taken from). Administrators make and
--   change them; the secret is never read through the app role. The auth
--   role reads them, with the app's internal name, to check a call — the
--   address carries no session.
-- * `meta.inbound_call` — what each call came to, written in the call
--   (as the automation principal, which the call acts as), read by
--   administrators.
--
-- Not in backups: a backup carries no secrets, and calls are a log.
--
-- Written to run again on a database that has them.
CREATE TABLE IF NOT EXISTS meta.inbound_hook (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL,
  app_id        bigint NOT NULL REFERENCES meta.app ON DELETE CASCADE,
  tbl_id        bigint NOT NULL,
  name          text NOT NULL,
  internal_name meta.internal_name NOT NULL,
  secret        text NOT NULL,
  def           jsonb NOT NULL,
  enabled       boolean NOT NULL DEFAULT true,
  created_by    uuid REFERENCES meta.usr ON DELETE SET NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  FOREIGN KEY (workspace_id, tbl_id) REFERENCES meta.tbl (workspace_id, id) ON DELETE CASCADE,
  UNIQUE (app_id, internal_name),
  UNIQUE (workspace_id, id)
);

CREATE TABLE IF NOT EXISTS meta.inbound_call (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL,
  hook_id       bigint NOT NULL,
  received_at   timestamptz NOT NULL DEFAULT now(),
  outcome       text NOT NULL CHECK (outcome IN ('created', 'changed', 'unchanged', 'refused')),
  code          text,
  params        jsonb,
  FOREIGN KEY (workspace_id, hook_id) REFERENCES meta.inbound_hook (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS inbound_call_latest ON meta.inbound_call (hook_id, id DESC);

ALTER TABLE meta.inbound_hook ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;
ALTER TABLE meta.inbound_call ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS ws_read ON meta.inbound_hook;
DROP POLICY IF EXISTS admin_insert ON meta.inbound_hook;
DROP POLICY IF EXISTS admin_update ON meta.inbound_hook;
DROP POLICY IF EXISTS admin_delete ON meta.inbound_hook;
DROP POLICY IF EXISTS auth_read ON meta.inbound_hook;
CREATE POLICY ws_read ON meta.inbound_hook FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]));
CREATE POLICY admin_insert ON meta.inbound_hook FOR INSERT TO no50kyear_app
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY admin_update ON meta.inbound_hook FOR UPDATE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY admin_delete ON meta.inbound_hook FOR DELETE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY auth_read ON meta.inbound_hook FOR SELECT TO no50kyear_auth USING (true);
REVOKE ALL ON meta.inbound_hook FROM no50kyear_app;
GRANT SELECT (id, workspace_id, app_id, tbl_id, name, internal_name, def, enabled, created_by, created_at)
  ON meta.inbound_hook TO no50kyear_app;
GRANT INSERT (workspace_id, app_id, tbl_id, name, internal_name, secret, def, enabled, created_by)
  ON meta.inbound_hook TO no50kyear_app;
GRANT UPDATE (name, secret, def, enabled) ON meta.inbound_hook TO no50kyear_app;
GRANT DELETE ON meta.inbound_hook TO no50kyear_app;
GRANT SELECT ON meta.inbound_hook TO no50kyear_auth;

-- The auth role finds a hook by the app's internal name.
DROP POLICY IF EXISTS auth_read ON meta.app;
CREATE POLICY auth_read ON meta.app FOR SELECT TO no50kyear_auth USING (true);
GRANT SELECT ON meta.app TO no50kyear_auth;

DROP POLICY IF EXISTS member_insert ON meta.inbound_call;
DROP POLICY IF EXISTS admin_read ON meta.inbound_call;
CREATE POLICY member_insert ON meta.inbound_call FOR INSERT TO no50kyear_app
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]));
CREATE POLICY admin_read ON meta.inbound_call FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
GRANT SELECT, INSERT ON meta.inbound_call TO no50kyear_app;
