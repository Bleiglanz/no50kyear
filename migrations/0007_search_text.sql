-- SPDX-License-Identifier: MIT OR Apache-2.0

-- Search inside words (PROGRESS Q101 a, the owner's answer of 2026-11-23).
--
-- Every user table gets a second system column beside `search`:
-- `search_text`, the text of its searchable fields as it stands, with a
-- trigram index. The search box finds by it what the words alone do not
-- ("olt" finds "bolt"). New tables get the column from the engine; this
-- migration gives it to the tables there are, replaces their search
-- function with the one the engine writes now, and fills the rows.
-- Filling changes no field column, so it writes no history (migration 3).
DO $nx$
DECLARE
  r record;
  parts text;
  fn text;
BEGIN
  FOR r IN
    SELECT t.id, t.physical_name, w.schema_name
    FROM meta.tbl t JOIN meta.workspace w ON w.id = t.workspace_id
    ORDER BY t.id
  LOOP
    -- A catalog row without its table: nothing to do.
    CONTINUE WHEN to_regclass(format('%I.%I', r.schema_name, r.physical_name)) IS NULL;
    SELECT string_agg(format('%I::text', f.physical_column), ', ' ORDER BY f.id) INTO parts
    FROM meta.field f
    WHERE f.tbl_id = r.id AND f.searchable AND f.state = 'active' AND f.physical_column IS NOT NULL;
    -- The function keeps the name it got when the table was made (`t_<n>_search`).
    fn := regexp_replace(r.physical_name, '^_trash_', '') || '_search';
    EXECUTE format('ALTER TABLE %I.%I ADD COLUMN IF NOT EXISTS search_text text', r.schema_name, r.physical_name);
    IF parts IS NULL THEN
      EXECUTE format(
        'CREATE OR REPLACE FUNCTION %I.%I() RETURNS trigger LANGUAGE plpgsql AS $f$ '
        'BEGIN NEW.search := NULL; NEW.search_text := NULL; RETURN NEW; END $f$',
        r.schema_name, fn);
    ELSE
      EXECUTE format(
        'CREATE OR REPLACE FUNCTION %I.%I() RETURNS trigger LANGUAGE plpgsql AS $f$ '
        'BEGIN NEW.search_text := concat_ws('' '', %s); '
        'NEW.search := to_tsvector(''simple'', coalesce(NEW.search_text, '''')); RETURN NEW; END $f$',
        r.schema_name, fn, regexp_replace(parts, '(^|, )', '\1NEW.', 'g'));
      EXECUTE format('ALTER TABLE %I.%I DISABLE TRIGGER USER', r.schema_name, r.physical_name);
      EXECUTE format('UPDATE %I.%I SET search_text = concat_ws('' '', %s)', r.schema_name, r.physical_name, parts);
      EXECUTE format('ALTER TABLE %I.%I ENABLE TRIGGER USER', r.schema_name, r.physical_name);
    END IF;
    EXECUTE format('CREATE INDEX IF NOT EXISTS %I ON %I.%I USING gin (search_text gin_trgm_ops)',
                   fn || '_text', r.schema_name, r.physical_name);
  END LOOP;
END
$nx$;
