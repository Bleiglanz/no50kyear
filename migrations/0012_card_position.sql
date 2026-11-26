-- SPDX-License-Identifier: MIT OR Apache-2.0
--
-- Kanban (plan 3.2): where a record stands among the cards of a board is
-- kept per view (PROGRESS Q20), in the column `pos` of its table: an
-- object with the internal name of a view as key and a number as value —
-- a number between those of the card's neighbours. A record that was never
-- moved on a board has no entry for it and stands by its id (the order is
-- `coalesce((pos ->> view)::float8, id)`). The engine makes the column
-- with every new table; this adds it to the tables there are. A nullable
-- column without a default: no rewrite. Setting it writes no history and
-- changes no revision.

DO $nx$
DECLARE
  r record;
BEGIN
  FOR r IN
    SELECT t.physical_name, w.schema_name
    FROM meta.tbl t JOIN meta.workspace w ON w.id = t.workspace_id
    ORDER BY t.id
  LOOP
    -- A catalog row without its table: nothing to do.
    CONTINUE WHEN to_regclass(format('%I.%I', r.schema_name, r.physical_name)) IS NULL;
    EXECUTE format('ALTER TABLE %I.%I ADD COLUMN IF NOT EXISTS pos jsonb', r.schema_name, r.physical_name);
    EXECUTE format('GRANT UPDATE (pos) ON %I.%I TO no50kyear_app', r.schema_name, r.physical_name);
  END LOOP;
END
$nx$;
