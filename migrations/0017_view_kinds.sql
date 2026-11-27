-- SPDX-License-Identifier: MIT OR Apache-2.0

-- Views of plan 5.2: a chart and a pivot table are kinds of view, beside
-- table, board (kanban), calendar and gallery. The CHECK of `meta.view.kind`
-- is widened to name them; every kind it allowed it still allows (ADR 6
-- §1, as migration 16 did for field types). Runs again without harm.

ALTER TABLE meta.view DROP CONSTRAINT IF EXISTS view_kind_check;
ALTER TABLE meta.view ADD CONSTRAINT view_kind_check
  CHECK (kind IN ('table', 'kanban', 'calendar', 'gallery', 'chart', 'pivot'));
