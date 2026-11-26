-- SPDX-License-Identifier: MIT OR Apache-2.0
--
-- Live updates (plan 3.1): the history trigger announces every entry it
-- writes on the channel `no50kyear_records`. A web process listens there
-- and tells the pages that show the table (no50kyear-web::live). The
-- function is the one of migration 4 with the announcement added; an update
-- that changes no field still writes no entry and announces nothing.

CREATE OR REPLACE FUNCTION meta.record_history() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp SET TimeZone = 'UTC' AS $$
DECLARE
  d jsonb;
  rec bigint;
  rv bigint := 0;
  s bigint;
  skip text[] := string_to_array(coalesce(TG_ARGV[1], ''), ',');
BEGIN
  IF TG_OP = 'UPDATE' THEN
    SELECT jsonb_object_agg(n.key, jsonb_build_array(o.value, n.value)) INTO d
    FROM jsonb_each_text(to_jsonb(NEW)) n JOIN jsonb_each_text(to_jsonb(OLD)) o USING (key)
    WHERE n.key ~ '^f_[0-9]+$' AND n.value IS DISTINCT FROM o.value AND NOT (n.key = ANY (skip));
    rec := NEW.id;
    rv := NEW.rev;
    IF d IS NULL THEN
      RETURN NULL;
    END IF;
  ELSIF TG_OP = 'INSERT' THEN
    SELECT jsonb_object_agg(n.key, n.value) INTO d
    FROM jsonb_each_text(to_jsonb(NEW)) n
    WHERE n.key ~ '^f_[0-9]+$' AND n.value IS NOT NULL AND NOT (n.key = ANY (skip));
    rec := NEW.id;
    rv := NEW.rev;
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
  EXECUTE format('INSERT INTO %I.history (tbl, rec_id, op, "by", diff) VALUES ($1, $2, $3, $4, $5) RETURNING seq', TG_TABLE_SCHEMA)
    INTO s USING TG_ARGV[0]::bigint, rec, lower(TG_OP), meta.ctx_user(), coalesce(d, '{}'::jsonb);
  -- Ids only (ADR 6): workspace, table, record, what happened, the record's
  -- revision, the entry's number. Who may see the record is asked when a
  -- page fetches it, never here.
  PERFORM pg_notify('no50kyear_records',
    substr(TG_TABLE_SCHEMA, 4) || ':' || TG_ARGV[0] || ':' || rec || ':' || lower(TG_OP) || ':' || rv || ':' || s);
  RETURN NULL;
END $$;
