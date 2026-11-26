-- SPDX-License-Identifier: MIT OR Apache-2.0

-- A cascading deletion is refused when it would take along records the
-- user could not delete themselves (PROGRESS Q91 c, the owner's answer of
-- 2026-11-23). Additive only (ADR 6 §1).
--
-- To know that, the record service must know how many records link to the
-- one that is to go — all of them, also those the caller's rules hide. It
-- compares that number with the records it can delete as the caller. This
-- function is the only thing that looks past the rules, and it gives away
-- one number: how many records link to a record through one relation of a
-- workspace the caller is a member of. Table and column come from the
-- catalog, never from the caller.
CREATE FUNCTION meta.linking_count(relation bigint, record bigint) RETURNS bigint
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  s text;
  t text;
  c text;
  n bigint;
BEGIN
  SELECT w.schema_name, tb.physical_name, f.physical_column INTO s, t, c
  FROM meta.relation r
  JOIN meta.field f ON f.relation_id = r.id AND f.type = 'link_one' AND f.state = 'active'
  JOIN meta.tbl tb ON tb.id = f.tbl_id AND tb.state = 'active'
  JOIN meta.workspace w ON w.id = tb.workspace_id
  WHERE r.id = relation AND r.workspace_id = ANY (meta.ctx_workspaces());
  IF c IS NULL THEN
    RETURN 0;
  END IF;
  EXECUTE format('SELECT count(*) FROM %I.%I WHERE %I = $1', s, t, c) INTO n USING record;
  RETURN n;
END
$$;
REVOKE ALL ON FUNCTION meta.linking_count(bigint, bigint) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION meta.linking_count(bigint, bigint) TO no50kyear_app;
