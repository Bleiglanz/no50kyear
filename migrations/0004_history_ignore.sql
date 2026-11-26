-- SPDX-License-Identifier: MIT OR Apache-2.0

-- Type changes on tables with records (package 2.2a, ADR 1 §6).
--
-- While a field changes its type the table has two columns for it: the one
-- people read and write, and the new one, which a trigger keeps in step and
-- a backfill fills. What happens in the new column is no change of a
-- record: the history must not write it down.
--
-- The trigger of a table therefore gets a second argument while such a
-- change runs: the columns to leave out, with commas between them
--   EXECUTE FUNCTION meta.record_history('<table id>', 'f_203')
-- and the function, replaced here, skips them. Nothing else about it
-- changes; triggers with one argument work as before.
CREATE OR REPLACE FUNCTION meta.record_history() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp SET TimeZone = 'UTC' AS $$
DECLARE
  d jsonb;
  rec bigint;
  skip text[] := string_to_array(coalesce(TG_ARGV[1], ''), ',');
BEGIN
  IF TG_OP = 'UPDATE' THEN
    SELECT jsonb_object_agg(n.key, jsonb_build_array(o.value, n.value)) INTO d
    FROM jsonb_each_text(to_jsonb(NEW)) n JOIN jsonb_each_text(to_jsonb(OLD)) o USING (key)
    WHERE n.key ~ '^f_[0-9]+$' AND n.value IS DISTINCT FROM o.value AND NOT (n.key = ANY (skip));
    rec := NEW.id;
    IF d IS NULL THEN
      RETURN NULL;
    END IF;
  ELSIF TG_OP = 'INSERT' THEN
    SELECT jsonb_object_agg(n.key, n.value) INTO d
    FROM jsonb_each_text(to_jsonb(NEW)) n
    WHERE n.key ~ '^f_[0-9]+$' AND n.value IS NOT NULL AND NOT (n.key = ANY (skip));
    rec := NEW.id;
  ELSE
    SELECT jsonb_object_agg(o.key, o.value) INTO d
    FROM jsonb_each_text(to_jsonb(OLD)) o
    WHERE o.key ~ '^f_[0-9]+$' AND o.value IS NOT NULL AND NOT (o.key = ANY (skip));
    rec := OLD.id;
  END IF;
  -- No exception handler here: one would cost a subtransaction per row.
  IF to_regclass(format('%I.%I', TG_TABLE_SCHEMA, 'history_' || to_char(now(), 'YYYY_MM'))) IS NULL THEN
    PERFORM meta.ensure_history_partition(TG_TABLE_SCHEMA::text, now()::date);
  END IF;
  EXECUTE format('INSERT INTO %I.history (tbl, rec_id, op, "by", diff) VALUES ($1, $2, $3, $4, $5)', TG_TABLE_SCHEMA)
    USING TG_ARGV[0]::bigint, rec, lower(TG_OP), meta.ctx_user(), coalesce(d, '{}'::jsonb);
  RETURN NULL;
END $$;
