-- SPDX-License-Identifier: MIT OR Apache-2.0

-- Connections of a workspace to other systems (plan 8.1, PROGRESS Q153).
--
-- * `meta.connection` — a named connection: its kind (`rest`), its
--   definition (`no50kyear_core::connection::ConnectionDef`: base address,
--   how it authenticates, its actions), its credentials sealed with the
--   instance key (`no50kyear_core::seal`; the database alone opens none),
--   who may call it from the scripts of a page (`roles`: no list is every
--   member, an empty list administrators only), and how the last call went.
--   Administrators make and change them; members read them (automations
--   that name one are checked from the writer's catalog) — but no one
--   reads the credentials through the app role: they are written, never
--   read back, except through `meta.connection_secret`, which gives them
--   only to whom may call the connection.
-- * `meta.connection_call` — each call: the action, where it came from
--   (an automation, a script, the test of the connection's page), what an
--   automation sends (made in the write, as the writer reads the record),
--   how it went. Written by the member whose write or script made it, read
--   by administrators.
--
-- Written to run again on a database that has them.
CREATE TABLE IF NOT EXISTS meta.connection (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL REFERENCES meta.workspace ON DELETE CASCADE,
  name          text NOT NULL,
  internal_name meta.internal_name NOT NULL,
  kind          text NOT NULL DEFAULT 'rest' CHECK (kind IN ('rest')),
  definition    jsonb NOT NULL,
  credentials   text,
  -- Whether there are credentials, for the pages that may not read them.
  has_credentials boolean GENERATED ALWAYS AS (credentials IS NOT NULL) STORED,
  roles         meta.role_token[] DEFAULT '{}',
  status        text NOT NULL DEFAULT 'new' CHECK (status IN ('new', 'ok', 'failed')),
  last_error    text,
  last_used_at  timestamptz,
  created_by    uuid REFERENCES meta.usr ON DELETE SET NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  UNIQUE (workspace_id, internal_name),
  UNIQUE (workspace_id, id)
);

CREATE TABLE IF NOT EXISTS meta.connection_call (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL,
  connection_id bigint NOT NULL,
  action        text NOT NULL,
  source        text NOT NULL CHECK (source IN ('automation', 'script', 'test')),
  automation_id bigint,
  record_id     bigint,
  input         jsonb,
  state         text NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting', 'done', 'failed')),
  status        integer,
  error         text,
  duration_ms   integer,
  created_by    uuid REFERENCES meta.usr ON DELETE SET NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  done_at       timestamptz,
  FOREIGN KEY (workspace_id, connection_id) REFERENCES meta.connection (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS connection_call_latest ON meta.connection_call (connection_id, id DESC);

ALTER TABLE meta.connection ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;
ALTER TABLE meta.connection_call ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS ws_read ON meta.connection;
DROP POLICY IF EXISTS link_read ON meta.connection;
DROP POLICY IF EXISTS admin_insert ON meta.connection;
DROP POLICY IF EXISTS admin_update ON meta.connection;
DROP POLICY IF EXISTS admin_delete ON meta.connection;
CREATE POLICY ws_read ON meta.connection FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]));
-- A link session loads the catalog of its workspace like everyone else
-- (migration 21); the cache it fills is the one members use.
CREATE POLICY link_read ON meta.connection FOR SELECT TO no50kyear_app
  USING (workspace_id = (SELECT meta.ctx_link_workspace()));
CREATE POLICY admin_insert ON meta.connection FOR INSERT TO no50kyear_app
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY admin_update ON meta.connection FOR UPDATE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY admin_delete ON meta.connection FOR DELETE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
-- Every column but the credentials to read; the credentials only to write.
REVOKE ALL ON meta.connection FROM no50kyear_app;
GRANT SELECT (id, workspace_id, name, internal_name, kind, definition, has_credentials, roles, status, last_error, last_used_at, created_by, created_at)
  ON meta.connection TO no50kyear_app;
GRANT INSERT (workspace_id, name, internal_name, kind, definition, credentials, roles, created_by) ON meta.connection TO no50kyear_app;
GRANT UPDATE (name, definition, credentials, roles, status, last_error) ON meta.connection TO no50kyear_app;
GRANT DELETE ON meta.connection TO no50kyear_app;

DROP POLICY IF EXISTS member_insert ON meta.connection_call;
DROP POLICY IF EXISTS admin_read ON meta.connection_call;
DROP POLICY IF EXISTS admin_delete ON meta.connection_call;
CREATE POLICY member_insert ON meta.connection_call FOR INSERT TO no50kyear_app
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[])
              AND created_by IS NOT DISTINCT FROM (SELECT meta.ctx_user()));
CREATE POLICY admin_read ON meta.connection_call FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY admin_delete ON meta.connection_call FOR DELETE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
GRANT SELECT, INSERT, DELETE ON meta.connection_call TO no50kyear_app;

-- Whether the caller may call connection `conn` from a page script: a
-- member of its workspace who is an administrator there or holds one of
-- its roles (no list: every member).
CREATE OR REPLACE FUNCTION meta.connection_may_call(conn bigint) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  SELECT coalesce((
    SELECT 'admin' = ANY (r.roles) OR c.roles IS NULL OR c.roles::text[] && r.roles
    FROM meta.connection c
    CROSS JOIN LATERAL (SELECT meta.ctx_roles(c.workspace_id) AS roles) r
    WHERE c.id = conn
      AND c.workspace_id = ANY (meta.ctx_workspaces())
      AND r.roles IS NOT NULL
  ), false);
$$;

-- The sealed credentials of connection `conn`, to whom may call it; NULL
-- otherwise, and when it has none.
CREATE OR REPLACE FUNCTION meta.connection_secret(conn bigint) RETURNS text
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  SELECT c.credentials FROM meta.connection c
  WHERE c.id = conn AND meta.connection_may_call(conn);
$$;

-- How the last call of connection `conn` went, written by whom may call it;
-- of its calls the newest 1000 are kept.
CREATE OR REPLACE FUNCTION meta.connection_used(conn bigint, ok boolean, error text) RETURNS void
LANGUAGE sql VOLATILE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  UPDATE meta.connection
     SET status = CASE WHEN ok THEN 'ok' ELSE 'failed' END,
         last_error = CASE WHEN ok THEN NULL ELSE left(error, 500) END,
         last_used_at = now()
   WHERE id = conn AND meta.connection_may_call(conn);
  -- The newest calls are kept.
  DELETE FROM meta.connection_call
   WHERE connection_id = conn AND meta.connection_may_call(conn)
     AND id < (SELECT min(id) FROM (SELECT id FROM meta.connection_call WHERE connection_id = conn
                                    ORDER BY id DESC LIMIT 1000) newest);
$$;

REVOKE ALL ON FUNCTION meta.connection_may_call(bigint) FROM PUBLIC;
REVOKE ALL ON FUNCTION meta.connection_secret(bigint) FROM PUBLIC;
REVOKE ALL ON FUNCTION meta.connection_used(bigint, boolean, text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION meta.connection_may_call(bigint) TO no50kyear_app;
GRANT EXECUTE ON FUNCTION meta.connection_secret(bigint) TO no50kyear_app;
GRANT EXECUTE ON FUNCTION meta.connection_used(bigint, boolean, text) TO no50kyear_app;
