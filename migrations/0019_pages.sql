-- SPDX-License-Identifier: MIT OR Apache-2.0
--
-- Pages of an app (plan 5.4, FINAL-project §7.3): a page is a 12-column
-- grid of components — texts, buttons, saved views, metric cards, inputs
-- and the containers, tabs and accordions that hold other components.
--
-- * `meta.page`      — what a page is: its name, its place among the pages
--   of the app, whether the navigation lists it, and who may open it
--   (`roles` as on apps and print layouts: no list, everyone of the app; an
--   empty list, administrators only).
-- * `meta.component` — one row per component: the page, the component that
--   holds it (`parent_id`) and in which of its tabs or sections (`slot`),
--   its place there (`position`), how many of the twelve columns it takes
--   (`width`), its kind and its settings, the versioned document
--   `no50kyear_core::page::ComponentDef`. Settings name tables, views,
--   fields and scripts by internal name.
--
-- Definitions like views (ADR 6 §4): members read them, administrators of
-- the workspace write them. What a component shows of records is read as
-- the visitor, under the rules of its table.
--
-- Written to run again on a database that has them.
CREATE TABLE IF NOT EXISTS meta.page (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL,
  app_id        bigint NOT NULL,
  name          text NOT NULL,
  internal_name meta.internal_name NOT NULL,
  position      integer NOT NULL DEFAULT 0,
  hidden        boolean NOT NULL DEFAULT false,
  roles         meta.role_token[],
  rev           bigint NOT NULL DEFAULT 1,
  updated_by    uuid REFERENCES meta.usr ON DELETE SET NULL,
  updated_at    timestamptz NOT NULL DEFAULT now(),
  FOREIGN KEY (workspace_id, app_id) REFERENCES meta.app (workspace_id, id) ON DELETE CASCADE,
  UNIQUE (app_id, internal_name),
  UNIQUE (workspace_id, id)
);

CREATE TABLE IF NOT EXISTS meta.component (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL,
  page_id       bigint NOT NULL,
  parent_id     bigint REFERENCES meta.component ON DELETE CASCADE,
  slot          integer NOT NULL DEFAULT 0 CHECK (slot >= 0),
  position      integer NOT NULL DEFAULT 0,
  width         integer NOT NULL DEFAULT 12 CHECK (width BETWEEN 1 AND 12),
  kind          text NOT NULL CHECK (kind IN ('text', 'button', 'view', 'metric', 'input', 'container', 'tabs', 'accordion')),
  def           jsonb NOT NULL CHECK (def ? 'v' AND jsonb_typeof(def -> 'v') = 'number'),
  rev           bigint NOT NULL DEFAULT 1,
  updated_by    uuid REFERENCES meta.usr ON DELETE SET NULL,
  updated_at    timestamptz NOT NULL DEFAULT now(),
  FOREIGN KEY (workspace_id, page_id) REFERENCES meta.page (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS component_page ON meta.component (page_id, parent_id, slot, position);

ALTER TABLE meta.page ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;
ALTER TABLE meta.component ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS ws_read ON meta.page;
DROP POLICY IF EXISTS admin_insert ON meta.page;
DROP POLICY IF EXISTS admin_update ON meta.page;
DROP POLICY IF EXISTS admin_delete ON meta.page;
CREATE POLICY ws_read ON meta.page FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]));
CREATE POLICY admin_insert ON meta.page FOR INSERT TO no50kyear_app
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY admin_update ON meta.page FOR UPDATE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY admin_delete ON meta.page FOR DELETE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
GRANT SELECT, INSERT, UPDATE, DELETE ON meta.page TO no50kyear_app;

DROP POLICY IF EXISTS ws_read ON meta.component;
DROP POLICY IF EXISTS admin_insert ON meta.component;
DROP POLICY IF EXISTS admin_update ON meta.component;
DROP POLICY IF EXISTS admin_delete ON meta.component;
CREATE POLICY ws_read ON meta.component FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]));
CREATE POLICY admin_insert ON meta.component FOR INSERT TO no50kyear_app
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY admin_update ON meta.component FOR UPDATE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY admin_delete ON meta.component FOR DELETE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
GRANT SELECT, INSERT, UPDATE, DELETE ON meta.component TO no50kyear_app;
