-- SPDX-License-Identifier: MIT OR Apache-2.0

-- Custom components (plan 7.3, FINAL-project §6.5): a script of an app of
-- the kind `component` is an ES module with an HTML template, CSS and the
-- names of the props it takes, run either as a custom element in a shadow
-- root of the page (trusted) or in a sandboxed frame of its own. The draft
-- and every published version carry all four, so what runs is one version
-- of the whole. A page shows one through a component of the kind `custom`.
--
-- Only widens checks and adds columns with defaults (ADR 6 §1). Runs again
-- without harm.

ALTER TABLE meta.js_module DROP CONSTRAINT IF EXISTS js_module_kind_check;
ALTER TABLE meta.js_module ADD CONSTRAINT js_module_kind_check
  CHECK (kind IN ('globals', 'on_open', 'button', 'server', 'component'));
DROP INDEX IF EXISTS meta.js_module_one_per_app;
CREATE UNIQUE INDEX js_module_one_per_app ON meta.js_module (app_id, kind)
  WHERE kind NOT IN ('button', 'server', 'component');

ALTER TABLE meta.js_draft ADD COLUMN IF NOT EXISTS template text NOT NULL DEFAULT '';
ALTER TABLE meta.js_draft ADD COLUMN IF NOT EXISTS style text NOT NULL DEFAULT '';
ALTER TABLE meta.js_draft ADD COLUMN IF NOT EXISTS props text[] NOT NULL DEFAULT '{}';
ALTER TABLE meta.js_draft ADD COLUMN IF NOT EXISTS sandboxed boolean NOT NULL DEFAULT false;
ALTER TABLE meta.js_version ADD COLUMN IF NOT EXISTS template text NOT NULL DEFAULT '';
ALTER TABLE meta.js_version ADD COLUMN IF NOT EXISTS style text NOT NULL DEFAULT '';
ALTER TABLE meta.js_version ADD COLUMN IF NOT EXISTS props text[] NOT NULL DEFAULT '{}';
ALTER TABLE meta.js_version ADD COLUMN IF NOT EXISTS sandboxed boolean NOT NULL DEFAULT false;

ALTER TABLE meta.component DROP CONSTRAINT IF EXISTS component_kind_check;
ALTER TABLE meta.component ADD CONSTRAINT component_kind_check
  CHECK (kind IN ('text', 'button', 'view', 'metric', 'input', 'container', 'tabs', 'accordion', 'custom'));
