-- SPDX-License-Identifier: MIT OR Apache-2.0
--
-- The automation principal of a workspace (plan 6.2, step6-goal.md Q5): an
-- automation that runs "as automation" acts as a user of its own — a
-- `meta.usr` of kind 'system', a member of the workspace with the role an
-- administrator chose — instead of as whoever made the write. Its changes
-- name it in the history.
--
-- * `meta.automation_principal` — which user that is, per workspace. Made
--   and given its role by the auth role (`no50kyear-auth`), like every
--   membership; members read it.
-- * `meta.automation_session(automation)` — for a write that triggers an
--   automation that runs as automation: a session of the principal, valid
--   for five minutes in that workspace, whose token the caller then sets
--   in its transaction for the actions and sets back afterwards. Only for
--   a caller who is a member of the workspace, and only for an automation
--   that is on and runs as automation: the token is never more than what
--   the administrator allowed that automation.
-- * `meta.automation_session_end()` — removes the session of the token in
--   use if it is one of those; called before the caller's token is set
--   back, in the same transaction, so that none outlives its write.
--
-- Written to run again on a database that has them.
CREATE TABLE IF NOT EXISTS meta.automation_principal (
  workspace_id bigint PRIMARY KEY REFERENCES meta.workspace ON DELETE CASCADE,
  user_id      uuid NOT NULL UNIQUE REFERENCES meta.usr ON DELETE CASCADE
);

ALTER TABLE meta.automation_principal ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS auth_all ON meta.automation_principal;
DROP POLICY IF EXISTS ws_read ON meta.automation_principal;
CREATE POLICY auth_all ON meta.automation_principal TO no50kyear_auth USING (true) WITH CHECK (true);
CREATE POLICY ws_read ON meta.automation_principal FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]));
GRANT SELECT, INSERT, UPDATE, DELETE ON meta.automation_principal TO no50kyear_auth;
GRANT SELECT ON meta.automation_principal TO no50kyear_app;

CREATE OR REPLACE FUNCTION meta.automation_session(automation bigint) RETURNS text
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  ws        bigint;
  principal uuid;
  caller    uuid := meta.ctx_user();
  secret    text;
BEGIN
  SELECT a.workspace_id INTO ws
  FROM meta.automation a
  WHERE a.id = automation AND a.enabled AND a.run_as = 'automation'
    AND a.workspace_id = ANY (meta.ctx_workspaces());
  IF ws IS NULL OR caller IS NULL THEN
    RETURN NULL;
  END IF;
  SELECT p.user_id INTO principal
  FROM meta.automation_principal p
  JOIN meta.usr u ON u.id = p.user_id AND u.kind = 'system' AND u.state = 'active'
  JOIN meta.membership m ON m.user_id = p.user_id AND m.workspace_id = p.workspace_id AND m.base_role <> 'none'
  WHERE p.workspace_id = ws;
  IF principal IS NULL THEN
    RETURN NULL;
  END IF;
  -- 244 random bits: two version-4 UUIDs.
  secret := 'nxa' || replace(gen_random_uuid()::text || gen_random_uuid()::text, '-', '');
  INSERT INTO meta.session (token_hash, user_id, kind, workspace_id, label, expires_at, absolute_expires_at, created_by)
  VALUES (sha256(convert_to(secret, 'UTF8')), principal, 'job', ws, 'automation',
          now() + interval '5 minutes', now() + interval '5 minutes', caller);
  RETURN secret;
END $$;

CREATE OR REPLACE FUNCTION meta.automation_session_end() RETURNS void
LANGUAGE sql VOLATILE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  DELETE FROM meta.session s
  USING meta.automation_principal p
  WHERE s.token_hash = sha256(convert_to(current_setting('no50kyear.session', true), 'UTF8'))
    AND s.kind = 'job' AND s.label = 'automation'
    AND s.user_id = p.user_id AND s.workspace_id = p.workspace_id;
$$;

REVOKE ALL ON FUNCTION meta.automation_session(bigint), meta.automation_session_end() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION meta.automation_session(bigint), meta.automation_session_end() TO no50kyear_app;
