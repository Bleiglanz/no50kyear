-- SPDX-License-Identifier: MIT OR Apache-2.0

-- Record history (package 1.10): the trigger function every user table
-- gets, and the function that makes the monthly partitions of a
-- workspace's history table. Additive only (ADR 6 §1).
--
-- The history table itself lives in each workspace schema and is created
-- with the workspace: ws_<n>.history (seq, tbl, rec_id, op, at, "by", diff),
-- partitioned by month on `at`.

-- Makes the partition of `month` of the history table in `schema` if it is
-- not there. Called when a workspace is created, by the maintenance job for
-- the month ahead, and by the trigger for a workspace that was not written
-- to for a while (ADR 1 §9: partitions on demand, not ahead for everyone).
CREATE FUNCTION meta.ensure_history_partition(schema text, month date) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  first date := date_trunc('month', month)::date;
  part text := 'history_' || to_char(first, 'YYYY_MM');
BEGIN
  IF schema !~ '^ws_[0-9]+$' THEN
    RAISE EXCEPTION 'not a workspace schema: %', schema;
  END IF;
  IF to_regclass(format('%I.%I', schema, part)) IS NULL THEN
    EXECUTE format(
      'CREATE TABLE IF NOT EXISTS %I.%I PARTITION OF %I.history FOR VALUES FROM (%L) TO (%L)',
      schema, part, schema,
      (first::timestamp AT TIME ZONE 'UTC'),
      ((first + interval '1 month')::timestamp AT TIME ZONE 'UTC'));
  END IF;
END $$;

-- AFTER INSERT OR UPDATE OR DELETE on every user table; its one argument
-- is the catalog id of the table.
--
-- `diff` has the field columns only (f_<n>), each value as text or null:
--   insert  {"f_1": "new"}            fields that got a value
--   update  {"f_1": ["old", "new"]}   fields whose value changed
--   delete  {"f_1": "old"}            fields that had a value
-- An update that changes no field (a new search vector, a backfill) writes
-- nothing. Instants are written in UTC, numbers with every digit.
CREATE FUNCTION meta.record_history() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp SET TimeZone = 'UTC' AS $$
DECLARE
  d jsonb;
  rec bigint;
BEGIN
  IF TG_OP = 'UPDATE' THEN
    SELECT jsonb_object_agg(n.key, jsonb_build_array(o.value, n.value)) INTO d
    FROM jsonb_each_text(to_jsonb(NEW)) n JOIN jsonb_each_text(to_jsonb(OLD)) o USING (key)
    WHERE n.key ~ '^f_[0-9]+$' AND n.value IS DISTINCT FROM o.value;
    rec := NEW.id;
    IF d IS NULL THEN
      RETURN NULL;
    END IF;
  ELSIF TG_OP = 'INSERT' THEN
    SELECT jsonb_object_agg(n.key, n.value) INTO d
    FROM jsonb_each_text(to_jsonb(NEW)) n WHERE n.key ~ '^f_[0-9]+$' AND n.value IS NOT NULL;
    rec := NEW.id;
  ELSE
    SELECT jsonb_object_agg(o.key, o.value) INTO d
    FROM jsonb_each_text(to_jsonb(OLD)) o WHERE o.key ~ '^f_[0-9]+$' AND o.value IS NOT NULL;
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

REVOKE ALL ON FUNCTION meta.ensure_history_partition(text, date), meta.record_history() FROM PUBLIC;
