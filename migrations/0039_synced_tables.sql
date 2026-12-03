-- SPDX-License-Identifier: MIT OR Apache-2.0

-- Synced tables (plan 8.3, PROGRESS Q155).
--
-- * `meta.sync` — at most one per table: the connection and its action that
--   reads a list, where each field comes from in a remote record, the key,
--   the direction, the schedule (`no50kyear_core::sync::SyncDef`), whether
--   it is on, and how the last run went. Members read it (the record
--   service keeps the fields it fills read-only, from the catalog the
--   writer loads); administrators make and change it. A connection a sync
--   uses cannot be deleted.
-- * `meta.sync_run` — each run: what started it, the page it is at (so a
--   run that stopped goes on from there), the counts and the first
--   problems. Written and read by administrators — a run acts as the
--   administrator who saved the sync last, or who asked for it.
-- * A sync with a schedule that is on has one row of `meta.job_schedule`
--   (kind `sync.run`), kept by a trigger as for scheduled automations
--   (migration 26).
--
-- Written to run again on a database that has them.
CREATE TABLE IF NOT EXISTS meta.sync (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL REFERENCES meta.workspace ON DELETE CASCADE,
  tbl_id        bigint NOT NULL,
  connection_id bigint NOT NULL,
  def           jsonb NOT NULL,
  enabled       boolean NOT NULL DEFAULT true,
  last_status   text CHECK (last_status IN ('ok', 'failed')),
  last_error    text,
  last_run_at   timestamptz,
  -- The start of the last run that went well: what `since` sends.
  last_ok_from  timestamptz,
  created_by    uuid REFERENCES meta.usr ON DELETE SET NULL,
  updated_by    uuid REFERENCES meta.usr ON DELETE SET NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  FOREIGN KEY (workspace_id, tbl_id) REFERENCES meta.tbl (workspace_id, id) ON DELETE CASCADE,
  FOREIGN KEY (workspace_id, connection_id) REFERENCES meta.connection (workspace_id, id),
  UNIQUE (tbl_id),
  UNIQUE (workspace_id, id)
);

CREATE TABLE IF NOT EXISTS meta.sync_run (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL,
  sync_id       bigint NOT NULL,
  trigger       text NOT NULL CHECK (trigger IN ('schedule', 'manual')),
  state         text NOT NULL DEFAULT 'running' CHECK (state IN ('running', 'done', 'failed')),
  -- Where the next page starts; null at the first.
  cursor        jsonb,
  pages         integer NOT NULL DEFAULT 0,
  read          integer NOT NULL DEFAULT 0,
  created       integer NOT NULL DEFAULT 0,
  changed       integer NOT NULL DEFAULT 0,
  unchanged     integer NOT NULL DEFAULT 0,
  rejected      integer NOT NULL DEFAULT 0,
  -- The first problems: [{"key": …, "code": …, "field": …}].
  problems      jsonb NOT NULL DEFAULT '[]',
  error         text,
  created_by    uuid REFERENCES meta.usr ON DELETE SET NULL,
  started_at    timestamptz NOT NULL DEFAULT now(),
  done_at       timestamptz,
  FOREIGN KEY (workspace_id, sync_id) REFERENCES meta.sync (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS sync_run_latest ON meta.sync_run (sync_id, id DESC);

ALTER TABLE meta.sync ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;
ALTER TABLE meta.sync_run ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS ws_read ON meta.sync;
DROP POLICY IF EXISTS link_read ON meta.sync;
DROP POLICY IF EXISTS admin_insert ON meta.sync;
DROP POLICY IF EXISTS admin_update ON meta.sync;
DROP POLICY IF EXISTS admin_delete ON meta.sync;
CREATE POLICY ws_read ON meta.sync FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]));
-- A link session loads the catalog of its workspace like everyone else.
CREATE POLICY link_read ON meta.sync FOR SELECT TO no50kyear_app
  USING (workspace_id = (SELECT meta.ctx_link_workspace()));
CREATE POLICY admin_insert ON meta.sync FOR INSERT TO no50kyear_app
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY admin_update ON meta.sync FOR UPDATE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY admin_delete ON meta.sync FOR DELETE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
GRANT SELECT, INSERT, UPDATE, DELETE ON meta.sync TO no50kyear_app;

DROP POLICY IF EXISTS admin_all ON meta.sync_run;
CREATE POLICY admin_all ON meta.sync_run FOR ALL TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]))
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
GRANT SELECT, INSERT, UPDATE, DELETE ON meta.sync_run TO no50kyear_app;

-- A page read by a sync is logged with its connection's calls.
ALTER TABLE meta.connection_call DROP CONSTRAINT IF EXISTS connection_call_source_check;
ALTER TABLE meta.connection_call ADD CONSTRAINT connection_call_source_check
  CHECK (source IN ('automation', 'script', 'test', 'sync'));

CREATE OR REPLACE FUNCTION meta.sync_schedule() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
BEGIN
  IF TG_OP IN ('UPDATE', 'DELETE') THEN
    DELETE FROM meta.job_schedule
    WHERE workspace_id = OLD.workspace_id AND kind = 'sync.run'
      AND payload ->> 'sync' = OLD.id::text;
  END IF;
  IF TG_OP IN ('INSERT', 'UPDATE') AND NEW.enabled AND NEW.def ? 'schedule' THEN
    INSERT INTO meta.job_schedule (workspace_id, kind, payload, cron, time_zone, created_by)
    VALUES (NEW.workspace_id, 'sync.run', jsonb_build_object('sync', NEW.id),
            NEW.def -> 'schedule' ->> 'cron',
            coalesce(NEW.def -> 'schedule' ->> 'time_zone', 'UTC'),
            coalesce(NEW.updated_by, NEW.created_by, meta.ctx_user()));
  END IF;
  RETURN NULL;
END
$$;
REVOKE ALL ON FUNCTION meta.sync_schedule() FROM PUBLIC;
DROP TRIGGER IF EXISTS sync_schedule ON meta.sync;
CREATE TRIGGER sync_schedule AFTER INSERT OR UPDATE OF def, enabled, updated_by OR DELETE ON meta.sync
  FOR EACH ROW EXECUTE FUNCTION meta.sync_schedule();
