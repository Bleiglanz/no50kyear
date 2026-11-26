-- SPDX-License-Identifier: MIT OR Apache-2.0
--
-- Print layouts (plan 3.7): how the records of a table are printed as PDF.
-- A definition of a table like its views and its form layout (ADR 6 §4):
-- members read them, administrators of the workspace write them. `def` is
-- the versioned document `no50kyear_core::print::PrintDef`; texts written
-- into a layout carry their translations inside it.
--
-- `roles` says who may print with a layout, as the role lists of fields and
-- apps do: no list, everyone who may read the table; an empty list,
-- administrators only. What a print shows of a record is read as the person
-- who prints, under the table's rules, whatever the layout names.
--
-- Written to run again on a database that has it.
CREATE TABLE IF NOT EXISTS meta.print_layout (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL,
  tbl_id        bigint NOT NULL,
  name          text NOT NULL,
  internal_name meta.internal_name NOT NULL,
  position      integer NOT NULL DEFAULT 0,
  roles         meta.role_token[],
  def           jsonb NOT NULL CHECK (def ? 'v' AND jsonb_typeof(def -> 'v') = 'number'),
  rev           bigint NOT NULL DEFAULT 1,
  updated_by    uuid REFERENCES meta.usr ON DELETE SET NULL,
  updated_at    timestamptz NOT NULL DEFAULT now(),
  FOREIGN KEY (workspace_id, tbl_id) REFERENCES meta.tbl (workspace_id, id) ON DELETE CASCADE,
  UNIQUE (tbl_id, internal_name)
);
ALTER TABLE meta.print_layout ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS ws_read ON meta.print_layout;
DROP POLICY IF EXISTS admin_insert ON meta.print_layout;
DROP POLICY IF EXISTS admin_update ON meta.print_layout;
DROP POLICY IF EXISTS admin_delete ON meta.print_layout;
CREATE POLICY ws_read ON meta.print_layout FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]));
CREATE POLICY admin_insert ON meta.print_layout FOR INSERT TO no50kyear_app
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY admin_update ON meta.print_layout FOR UPDATE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY admin_delete ON meta.print_layout FOR DELETE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
GRANT SELECT, INSERT, UPDATE, DELETE ON meta.print_layout TO no50kyear_app;
