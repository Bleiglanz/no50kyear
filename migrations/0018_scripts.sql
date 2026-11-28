-- SPDX-License-Identifier: MIT OR Apache-2.0
--
-- Browser scripts of an app (plan 5.5, FINAL-project §6.4): ES modules
-- builders write in JavaScript, run in the browser of whoever uses the app.
-- One module of global functions and one "on open" per app, and any number
-- of button scripts, which form layouts and views name by internal name.
--
-- Three tables, so that row-level security can tell what members may read:
--
-- * `meta.js_module`  — what a script is (kind, name, the number of its
--   published version). Members read it, administrators write it.
-- * `meta.js_draft`   — the source being worked on. Administrators only.
-- * `meta.js_version` — every published version, which is what runs.
--   Members read them (their browsers load them anyway), administrators
--   add them; a version is never changed.
--
-- Written to run again on a database that has them.
CREATE TABLE IF NOT EXISTS meta.js_module (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL,
  app_id        bigint NOT NULL,
  kind          text NOT NULL CHECK (kind IN ('globals', 'on_open', 'button')),
  name          text NOT NULL,
  internal_name meta.internal_name NOT NULL,
  -- The number of the version that runs; 0: none yet.
  published     integer NOT NULL DEFAULT 0,
  FOREIGN KEY (workspace_id, app_id) REFERENCES meta.app (workspace_id, id) ON DELETE CASCADE,
  UNIQUE (app_id, internal_name),
  UNIQUE (workspace_id, id)
);
-- One module of global functions and one "on open" per app.
CREATE UNIQUE INDEX IF NOT EXISTS js_module_one_per_app
  ON meta.js_module (app_id, kind) WHERE kind <> 'button';

CREATE TABLE IF NOT EXISTS meta.js_draft (
  module_id     bigint PRIMARY KEY,
  workspace_id  bigint NOT NULL,
  source        text NOT NULL DEFAULT '',
  rev           bigint NOT NULL DEFAULT 1,
  updated_by    uuid REFERENCES meta.usr ON DELETE SET NULL,
  updated_at    timestamptz NOT NULL DEFAULT now(),
  FOREIGN KEY (workspace_id, module_id) REFERENCES meta.js_module (workspace_id, id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS meta.js_version (
  module_id     bigint NOT NULL,
  workspace_id  bigint NOT NULL,
  version       integer NOT NULL CHECK (version > 0),
  source        text NOT NULL,
  published_by  uuid REFERENCES meta.usr ON DELETE SET NULL,
  published_at  timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (module_id, version),
  FOREIGN KEY (workspace_id, module_id) REFERENCES meta.js_module (workspace_id, id) ON DELETE CASCADE
);

ALTER TABLE meta.js_module ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;
ALTER TABLE meta.js_draft ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;
ALTER TABLE meta.js_version ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS ws_read ON meta.js_module;
DROP POLICY IF EXISTS admin_insert ON meta.js_module;
DROP POLICY IF EXISTS admin_update ON meta.js_module;
DROP POLICY IF EXISTS admin_delete ON meta.js_module;
CREATE POLICY ws_read ON meta.js_module FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]));
CREATE POLICY admin_insert ON meta.js_module FOR INSERT TO no50kyear_app
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY admin_update ON meta.js_module FOR UPDATE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY admin_delete ON meta.js_module FOR DELETE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
GRANT SELECT, INSERT, UPDATE, DELETE ON meta.js_module TO no50kyear_app;

DROP POLICY IF EXISTS admin_all ON meta.js_draft;
CREATE POLICY admin_all ON meta.js_draft FOR ALL TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]))
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
GRANT SELECT, INSERT, UPDATE, DELETE ON meta.js_draft TO no50kyear_app;

DROP POLICY IF EXISTS ws_read ON meta.js_version;
DROP POLICY IF EXISTS admin_insert ON meta.js_version;
CREATE POLICY ws_read ON meta.js_version FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]));
CREATE POLICY admin_insert ON meta.js_version FOR INSERT TO no50kyear_app
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
GRANT SELECT, INSERT ON meta.js_version TO no50kyear_app;
