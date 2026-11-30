-- SPDX-License-Identifier: MIT OR Apache-2.0

-- Scheduled automations (plan 6.4a): an automation of kind 'schedule' runs
-- at the times of a cron expression in a time zone (its definition's
-- trigger), on the records of its table where its condition holds.
--
-- * Each scheduled automation that is on has one row of
--   `meta.job_schedule` (kind `automations.scheduled`, payload
--   `{"automation": id}`), kept in step by a trigger on `meta.automation`:
--   the app role cannot write schedules, and nothing else may make them.
--   The job is created in the name of whoever saved the automation last;
--   it acts as the automation principal of the workspace.
-- * Its runs are logged with the event 'schedule'.
--
-- Written to run again on a database that has it.
ALTER TABLE meta.automation DROP CONSTRAINT IF EXISTS automation_kind_check;
ALTER TABLE meta.automation ADD CONSTRAINT automation_kind_check CHECK (kind IN ('record', 'schedule'));
ALTER TABLE meta.automation_run DROP CONSTRAINT IF EXISTS automation_run_event_check;
ALTER TABLE meta.automation_run ADD CONSTRAINT automation_run_event_check
  CHECK (event IN ('create', 'update', 'delete', 'schedule'));

CREATE OR REPLACE FUNCTION meta.automation_schedule() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
BEGIN
  IF TG_OP IN ('UPDATE', 'DELETE') THEN
    DELETE FROM meta.job_schedule
    WHERE workspace_id = OLD.workspace_id AND kind = 'automations.scheduled'
      AND payload ->> 'automation' = OLD.id::text;
  END IF;
  IF TG_OP IN ('INSERT', 'UPDATE') AND NEW.kind = 'schedule' AND NEW.enabled THEN
    INSERT INTO meta.job_schedule (workspace_id, kind, payload, cron, time_zone, created_by)
    VALUES (NEW.workspace_id, 'automations.scheduled', jsonb_build_object('automation', NEW.id),
            NEW.def -> 'trigger' ->> 'cron',
            coalesce(NEW.def -> 'trigger' ->> 'time_zone', 'UTC'),
            coalesce(NEW.updated_by, meta.ctx_user()));
  END IF;
  RETURN NULL;
END
$$;
REVOKE ALL ON FUNCTION meta.automation_schedule() FROM PUBLIC;
DROP TRIGGER IF EXISTS automation_schedule ON meta.automation;
CREATE TRIGGER automation_schedule AFTER INSERT OR UPDATE OR DELETE ON meta.automation
  FOR EACH ROW EXECUTE FUNCTION meta.automation_schedule();
