-- SPDX-License-Identifier: MIT OR Apache-2.0
--
-- Automations (plan 6.1, step6-goal.md): when a record of a table is made,
-- changed or deleted and a condition holds, actions run in the transaction
-- of the write. A definition of a table like its print layouts: members
-- read them — the rules run as whoever writes, in their transaction, so the
-- catalog they load must have them — and administrators of the workspace
-- write them. `def` is the versioned document
-- `no50kyear_core::automation::AutomationDef`.
--
-- * `meta.automation` — the automation as it runs: its definition, whether
--   it is on, as whom it acts, and the number of its version.
-- * `meta.automation_version` — every saved definition, with who saved it
--   and when; the execution log names the version that ran. Administrators
--   only; a version is never changed.
--
-- `kind` is 'record' (a trigger on a table) for now; scheduled automations
-- and inbound webhooks (6.4) add theirs.
--
-- Written to run again on a database that has them.
CREATE TABLE IF NOT EXISTS meta.automation (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL,
  tbl_id        bigint NOT NULL,
  kind          text NOT NULL DEFAULT 'record' CHECK (kind IN ('record')),
  name          text NOT NULL,
  internal_name meta.internal_name NOT NULL,
  position      integer NOT NULL DEFAULT 0,
  enabled       boolean NOT NULL DEFAULT true,
  -- 'writer': as whoever made the write, under their rules; 'automation':
  -- as the automation principal of the workspace (6.2).
  run_as        text NOT NULL DEFAULT 'writer' CHECK (run_as IN ('writer', 'automation')),
  def           jsonb NOT NULL CHECK (def ? 'v' AND jsonb_typeof(def -> 'v') = 'number'),
  version       integer NOT NULL DEFAULT 1 CHECK (version > 0),
  rev           bigint NOT NULL DEFAULT 1,
  updated_by    uuid REFERENCES meta.usr ON DELETE SET NULL,
  updated_at    timestamptz NOT NULL DEFAULT now(),
  FOREIGN KEY (workspace_id, tbl_id) REFERENCES meta.tbl (workspace_id, id) ON DELETE CASCADE,
  UNIQUE (tbl_id, internal_name),
  UNIQUE (workspace_id, id)
);

CREATE TABLE IF NOT EXISTS meta.automation_version (
  automation_id bigint NOT NULL,
  workspace_id  bigint NOT NULL,
  version       integer NOT NULL CHECK (version > 0),
  name          text NOT NULL,
  run_as        text NOT NULL,
  def           jsonb NOT NULL,
  saved_by      uuid REFERENCES meta.usr ON DELETE SET NULL,
  saved_at      timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (automation_id, version),
  FOREIGN KEY (workspace_id, automation_id) REFERENCES meta.automation (workspace_id, id) ON DELETE CASCADE
);

ALTER TABLE meta.automation ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;
ALTER TABLE meta.automation_version ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS ws_read ON meta.automation;
DROP POLICY IF EXISTS link_read ON meta.automation;
DROP POLICY IF EXISTS admin_insert ON meta.automation;
DROP POLICY IF EXISTS admin_update ON meta.automation;
DROP POLICY IF EXISTS admin_delete ON meta.automation;
CREATE POLICY ws_read ON meta.automation FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]));
-- A link session loads the catalog of its workspace like everyone else
-- (migration 21); the cache it fills is the one members use.
CREATE POLICY link_read ON meta.automation FOR SELECT TO no50kyear_app
  USING (workspace_id = (SELECT meta.ctx_link_workspace()));
CREATE POLICY admin_insert ON meta.automation FOR INSERT TO no50kyear_app
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY admin_update ON meta.automation FOR UPDATE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY admin_delete ON meta.automation FOR DELETE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
GRANT SELECT, INSERT, UPDATE, DELETE ON meta.automation TO no50kyear_app;

DROP POLICY IF EXISTS admin_read ON meta.automation_version;
DROP POLICY IF EXISTS admin_insert ON meta.automation_version;
CREATE POLICY admin_read ON meta.automation_version FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY admin_insert ON meta.automation_version FOR INSERT TO no50kyear_app
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
GRANT SELECT, INSERT ON meta.automation_version TO no50kyear_app;
