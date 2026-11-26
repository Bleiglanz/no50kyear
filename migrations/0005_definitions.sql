-- SPDX-License-Identifier: MIT OR Apache-2.0

-- Saved views (package 2.4). Additive only (ADR 6 §1).
--
-- Views and form layouts are written by the request role, by workspace
-- administrators only (ADR 6 §4). They are part of the catalog every
-- process caches, and a cache drops a workspace when its `structure_rev`
-- moves — which the request role cannot do itself: it only reads
-- `meta.workspace`.
--
-- After writing a definition the service calls this function in the same
-- transaction. It moves the revision and announces the change, for an
-- administrator of the workspace and nobody else.
CREATE FUNCTION meta.announce_definitions(ws bigint) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
BEGIN
  IF NOT coalesce(ws = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]), false) THEN
    RAISE EXCEPTION 'not an administrator of workspace %', ws USING ERRCODE = '42501';
  END IF;
  UPDATE meta.workspace SET structure_rev = structure_rev + 1 WHERE id = ws;
  PERFORM pg_notify('no50kyear_catalog', ws::text);
END $$;

REVOKE ALL ON FUNCTION meta.announce_definitions(bigint) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION meta.announce_definitions(bigint) TO no50kyear_app;
