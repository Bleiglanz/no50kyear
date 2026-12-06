-- SPDX-License-Identifier: MIT OR Apache-2.0
--
-- Release 1.2 (PROGRESS Q166 (3)):
--
-- * `meta.app.nav_hidden` — members who do not build see the app's pages
--   only, not the list of its tables nor the app navigation.
-- * The history trigger leaves out tables whose settings say
--   `"no_history": true`: it writes no entry for them, and still announces
--   the change (with entry number 0) for live updates. The function is the
--   one of migration 11 with that test added.

ALTER TABLE meta.app ADD COLUMN IF NOT EXISTS nav_hidden boolean NOT NULL DEFAULT false;

CREATE OR REPLACE FUNCTION meta.record_history() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp SET TimeZone = 'UTC' AS $$
DECLARE
  d jsonb;
  rec bigint;
  rv bigint := 0;
  s bigint := 0;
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
  IF NOT EXISTS (SELECT FROM meta.tbl t WHERE t.id = TG_ARGV[0]::bigint AND t.settings @> '{"no_history": true}') THEN
    -- No exception handler here: one would cost a subtransaction per row.
    IF to_regclass(format('%I.%I', TG_TABLE_SCHEMA, 'history_' || to_char(now(), 'YYYY_MM'))) IS NULL THEN
      PERFORM meta.ensure_history_partition(TG_TABLE_SCHEMA::text, now()::date);
    END IF;
    EXECUTE format('INSERT INTO %I.history (tbl, rec_id, op, "by", diff) VALUES ($1, $2, $3, $4, $5) RETURNING seq', TG_TABLE_SCHEMA)
      INTO s USING TG_ARGV[0]::bigint, rec, lower(TG_OP), meta.ctx_user(), coalesce(d, '{}'::jsonb);
  END IF;
  -- Ids only (ADR 6): workspace, table, record, what happened, the record's
  -- revision, the entry's number (0: none was written). Who may see the
  -- record is asked when a page fetches it, never here.
  PERFORM pg_notify('no50kyear_records',
    substr(TG_TABLE_SCHEMA, 4) || ':' || TG_ARGV[0] || ':' || rec || ':' || lower(TG_OP) || ':' || rv || ':' || s);
  RETURN NULL;
END $$;
