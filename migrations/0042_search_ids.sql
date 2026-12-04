-- SPDX-License-Identifier: MIT OR Apache-2.0
--
-- The records of a table that a search finds, by the indexes of the search
-- (PROGRESS Q158 d). Under row-level security PostgreSQL may use an index
-- for a condition only if its functions are LEAKPROOF, and those of `@@`
-- and `ILIKE` are not: a search then reads the table row by row. This
-- function reads the ids by the indexes as the owner, at most `cap` of
-- them, in no order; the statement that uses them keeps every policy of
-- the table on the rows it returns, so it shows nothing the caller could
-- not read. Only for a member of the table's workspace or a public link
-- into it, and only by the columns `search` and `search_text`: the
-- record service asks it only for a caller who may read every searchable
-- field, as it reads those columns directly then. The condition is the
-- one of `no50kyear_query::search_condition`; `parts` are its patterns.

CREATE OR REPLACE FUNCTION meta.search_ids(tbl bigint, words text, parts text[], cap integer)
RETURNS bigint[]
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  target text;
  inside text := '';
  found  bigint[];
BEGIN
  SELECT format('%I.%I', w.schema_name, t.physical_name) INTO target
  FROM meta.tbl t
  JOIN meta.workspace w ON w.id = t.workspace_id AND w.state = 'active'
  WHERE t.id = tbl AND t.state = 'active'
    AND w.schema_name ~ '^ws_[0-9]+$' AND t.physical_name ~ '^t_[0-9]+$'
    AND (meta.ctx_roles(w.id) IS NOT NULL OR meta.ctx_link_workspace() = w.id);
  IF target IS NULL THEN
    RETURN '{}';
  END IF;
  FOR i IN 1 .. coalesce(array_length(parts, 1), 0) LOOP
    inside := inside || CASE WHEN i > 1 THEN ' AND ' ELSE '' END
                     || format('search_text ILIKE $2[%s]', i);
  END LOOP;
  EXECUTE format(
    'SELECT coalesce(array_agg(id), ''{}'') FROM (SELECT id FROM %s '
    'WHERE search @@ (NULLIF(plainto_tsquery(''simple'', $1)::text, '''') || '':*'')::tsquery%s '
    'LIMIT $3) found',
    target,
    CASE WHEN inside <> '' THEN ' OR (' || inside || ')' ELSE '' END)
  INTO found USING words, parts, greatest(cap, 0);
  RETURN found;
END $$;

REVOKE ALL ON FUNCTION meta.search_ids(bigint, text, text[], integer) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION meta.search_ids(bigint, text, text[], integer) TO no50kyear_app;
