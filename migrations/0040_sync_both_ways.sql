-- SPDX-License-Identifier: MIT OR Apache-2.0

-- Synced tables both ways (plan 8.3b, PROGRESS Q156).
--
-- * `meta.sync_record` — what a sync knows of each record it has met: its
--   key in the other system, the revision the record had when the two
--   sides last agreed (null: changed here since, or never agreed), and the
--   values the other system gave last (the texts at the sync's places, in
--   the order of its fields). A record changed here has another revision; a
--   record changed there gives other values. Written and read by
--   administrators, as the runs are.
-- * `meta.sync_run` gets the phase it is in (`pull` reads the other
--   system, `push` sends what changed here) and the counts of records sent
--   and of conflicts.
--
-- Written to run again on a database that has them.
CREATE TABLE IF NOT EXISTS meta.sync_record (
  workspace_id  bigint NOT NULL,
  sync_id       bigint NOT NULL,
  record_id     bigint NOT NULL,
  key           text NOT NULL,
  rev           bigint,
  remote        jsonb,
  seen_at       timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (sync_id, record_id),
  UNIQUE (sync_id, key),
  FOREIGN KEY (workspace_id, sync_id) REFERENCES meta.sync (workspace_id, id) ON DELETE CASCADE
);

ALTER TABLE meta.sync_record ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS admin_all ON meta.sync_record;
CREATE POLICY admin_all ON meta.sync_record FOR ALL TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]))
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
GRANT SELECT, INSERT, UPDATE, DELETE ON meta.sync_record TO no50kyear_app;

ALTER TABLE meta.sync_run ADD COLUMN IF NOT EXISTS phase text NOT NULL DEFAULT 'pull';
ALTER TABLE meta.sync_run DROP CONSTRAINT IF EXISTS sync_run_phase_check;
ALTER TABLE meta.sync_run ADD CONSTRAINT sync_run_phase_check CHECK (phase IN ('pull', 'push'));
ALTER TABLE meta.sync_run ADD COLUMN IF NOT EXISTS sent integer NOT NULL DEFAULT 0;
ALTER TABLE meta.sync_run ADD COLUMN IF NOT EXISTS conflicts integer NOT NULL DEFAULT 0;
