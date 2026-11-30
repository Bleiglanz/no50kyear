-- SPDX-License-Identifier: MIT OR Apache-2.0

-- The execution log of automations (plan 6.1c, step6-goal.md Q9): one row
-- each time an automation's condition held and it ran its actions, with
-- the version that ran, the record, what it came to and how long it took.
--
-- * A run that was done is written in the write it belongs to and stays
--   only if that write stays.
-- * A run that was refused or failed takes its write back; its row is
--   written afterwards on a connection of its own, with the writer's
--   session (`no50kyear_records::hooks`).
--
-- Who may write a row: a member of the workspace, in their own session.
-- Who may read: the administrators of the workspace. Done runs are kept
-- 30 days, the others 90 (the job `automations.purge_runs`). Not in
-- backups: it is a log, not a part of the workspace.
--
-- Written to run again on a database that has it.
CREATE TABLE IF NOT EXISTS meta.automation_run (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL,
  automation_id bigint NOT NULL,
  version       integer NOT NULL,
  record_id     bigint,
  event         text NOT NULL CHECK (event IN ('create', 'update', 'delete')),
  outcome       text NOT NULL CHECK (outcome IN ('done', 'refused', 'failed')),
  -- For a refusal or a failure: the error code and its parameters, so that
  -- the text is made in the language of whoever reads it.
  code          text,
  params        jsonb,
  duration_ms   integer NOT NULL CHECK (duration_ms >= 0),
  ran_by        uuid REFERENCES meta.usr ON DELETE SET NULL,
  ran_at        timestamptz NOT NULL DEFAULT now(),
  FOREIGN KEY (workspace_id, automation_id) REFERENCES meta.automation (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS automation_run_latest ON meta.automation_run (automation_id, ran_at DESC);
CREATE INDEX IF NOT EXISTS automation_run_age ON meta.automation_run (ran_at);

ALTER TABLE meta.automation_run ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS admin_read ON meta.automation_run;
DROP POLICY IF EXISTS member_insert ON meta.automation_run;
CREATE POLICY admin_read ON meta.automation_run FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY member_insert ON meta.automation_run FOR INSERT TO no50kyear_app
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[])
              AND ran_by IS NOT DISTINCT FROM (SELECT meta.ctx_user()));
GRANT SELECT, INSERT ON meta.automation_run TO no50kyear_app;
