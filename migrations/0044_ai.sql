-- SPDX-License-Identifier: MIT OR Apache-2.0

-- The AI module (plan 5.9, PROGRESS Q164): every request a workspace makes
-- to the language model of the instance, for its administrators to see
-- and for the hourly limit.
--
-- * `meta.ai_request` — what was asked for (`purpose`), by whom, how it
--   went, how long it took, how many tokens it used, and the beginning of
--   the prompt and of the answer (2 000 characters each). A member writes
--   their own requests; administrators of the workspace read and delete
--   them. Of each workspace's requests the newest 1 000 are kept.
-- * `meta.ai_count(ws)` — the requests of the last hour, for any member
--   (the limit counts everyone's, which members may not read).

CREATE TABLE IF NOT EXISTS meta.ai_request (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL REFERENCES meta.workspace ON DELETE CASCADE,
  purpose       text NOT NULL CHECK (purpose IN ('test', 'structure', 'filter', 'script', 'nx')),
  model         text NOT NULL,
  state         text NOT NULL CHECK (state IN ('done', 'failed')),
  prompt        text NOT NULL,
  answer        text,
  error         text,
  tokens_in     integer,
  tokens_out    integer,
  duration_ms   integer NOT NULL,
  created_by    uuid REFERENCES meta.usr ON DELETE SET NULL,
  created_at    timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS ai_request_latest ON meta.ai_request (workspace_id, id DESC);

ALTER TABLE meta.ai_request ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS member_insert ON meta.ai_request;
DROP POLICY IF EXISTS admin_read ON meta.ai_request;
DROP POLICY IF EXISTS admin_delete ON meta.ai_request;
CREATE POLICY member_insert ON meta.ai_request FOR INSERT TO no50kyear_app
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[])
              AND created_by IS NOT DISTINCT FROM (SELECT meta.ctx_user()));
CREATE POLICY admin_read ON meta.ai_request FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY admin_delete ON meta.ai_request FOR DELETE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
GRANT SELECT, INSERT, DELETE ON meta.ai_request TO no50kyear_app;

-- The requests of workspace `ws` in the last hour, for its members; NULL
-- for anyone else.
CREATE OR REPLACE FUNCTION meta.ai_count(ws bigint) RETURNS bigint
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  SELECT count(*) FROM meta.ai_request
  WHERE workspace_id = ws AND ws = ANY (meta.ctx_workspaces())
    AND created_at > now() - interval '1 hour'
  HAVING ws = ANY (meta.ctx_workspaces());
$$;

-- Keeps the newest 1 000 requests of workspace `ws`; for its members.
CREATE OR REPLACE FUNCTION meta.ai_trim(ws bigint) RETURNS void
LANGUAGE sql VOLATILE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  DELETE FROM meta.ai_request
   WHERE workspace_id = ws AND ws = ANY (meta.ctx_workspaces())
     AND id < (SELECT min(id) FROM (SELECT id FROM meta.ai_request WHERE workspace_id = ws
                                    ORDER BY id DESC LIMIT 1000) newest);
$$;

REVOKE ALL ON FUNCTION meta.ai_count(bigint) FROM PUBLIC;
REVOKE ALL ON FUNCTION meta.ai_trim(bigint) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION meta.ai_count(bigint) TO no50kyear_app;
GRANT EXECUTE ON FUNCTION meta.ai_trim(bigint) TO no50kyear_app;
