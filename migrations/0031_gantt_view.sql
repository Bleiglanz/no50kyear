-- SPDX-License-Identifier: MIT OR Apache-2.0

-- The Gantt chart of plan 7.1 is a kind of view: the CHECK of
-- `meta.view.kind` is widened to name it; every kind it allowed it still
-- allows (ADR 6 §1, as migration 17 did). Runs again without harm.

ALTER TABLE meta.view DROP CONSTRAINT IF EXISTS view_kind_check;
ALTER TABLE meta.view ADD CONSTRAINT view_kind_check
  CHECK (kind IN ('table', 'kanban', 'calendar', 'gallery', 'chart', 'pivot', 'gantt'));
