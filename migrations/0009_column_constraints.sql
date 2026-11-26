-- SPDX-License-Identifier: MIT OR Apache-2.0

-- What the database itself holds a column to (PROGRESS Q89 a, the owner's
-- answer of 2026-11-23): the form of an e-mail address, a phone number
-- and a web address, and that a choice is an option and a user a user.
-- A multiple choice is an array and cannot have a foreign key.
--
-- New columns get their constraint from the engine (`column_constraint`
-- in `no50kyear-ddl::engine`, whose patterns these are); this migration
-- gives it to the columns there are. Columns in the trash have none.
--
-- The rows there are are looked at. Where one does not pass — written
-- past the pages, with psql — the constraint stays unvalidated: it holds
-- for everything written from now on, and the notice names the column.
DO $nx$
DECLARE
  r record;
  name text;
  def text;
BEGIN
  FOR r IN
    SELECT w.schema_name, t.physical_name, f.physical_column AS c, f.type
    FROM meta.field f
    JOIN meta.tbl t ON t.id = f.tbl_id
    JOIN meta.workspace w ON w.id = t.workspace_id
    WHERE f.state IN ('active', 'pending') AND f.physical_column IS NOT NULL
      AND f.type IN ('email', 'phone', 'url', 'choice', 'user')
    ORDER BY f.id
  LOOP
    -- A catalog row without its table: nothing to do.
    CONTINUE WHEN to_regclass(format('%I.%I', r.schema_name, r.physical_name)) IS NULL;
    IF r.type IN ('choice', 'user') THEN
      name := r.c || '_ref';
      def := format('FOREIGN KEY (%I) REFERENCES %s (id)', r.c,
                    CASE r.type WHEN 'choice' THEN 'meta.choice_option' ELSE 'meta.usr' END);
    ELSE
      name := r.c || '_ck';
      def := format('CHECK (%I ~ %L)', r.c, CASE r.type
        WHEN 'email' THEN '^[^@[:space:]<>",]+@[^@[:space:]<>",]+\.[^@[:space:]<>",]+$'
        WHEN 'phone' THEN '^\+?[0-9 ()/.-]*[0-9][0-9 ()/.-]*$'
        ELSE '^https?://[^[:space:]<>"\\]+$' END);
    END IF;
    CONTINUE WHEN EXISTS (
      SELECT FROM pg_constraint k
      WHERE k.conrelid = to_regclass(format('%I.%I', r.schema_name, r.physical_name)) AND k.conname = name);
    EXECUTE format('ALTER TABLE %I.%I ADD CONSTRAINT %I %s NOT VALID', r.schema_name, r.physical_name, name, def);
    BEGIN
      EXECUTE format('ALTER TABLE %I.%I VALIDATE CONSTRAINT %I', r.schema_name, r.physical_name, name);
    EXCEPTION WHEN check_violation OR foreign_key_violation THEN
      RAISE NOTICE 'no50kyear: %.%.% has values that do not fit its type; constraint % is not validated',
        r.schema_name, r.physical_name, r.c, name;
    END;
  END LOOP;
END
$nx$;
