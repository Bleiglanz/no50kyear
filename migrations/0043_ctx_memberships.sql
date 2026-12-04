-- SPDX-License-Identifier: MIT OR Apache-2.0
--
-- The role tokens of the session's user in every workspace at once
-- (PROGRESS Q158 f): what `meta.ctx_roles(ws)` answers for each of them,
-- in one pass. The list of a visitor's workspaces (every page reads it)
-- called `ctx_roles` once per workspace; for someone in 500 workspaces
-- that was 25 ms a page. Same conditions as `ctx_roles`: an active user,
-- a membership that is not `none`, an active workspace, the session's
-- workspace if it is bound to one.

CREATE OR REPLACE FUNCTION meta.ctx_memberships()
RETURNS TABLE (workspace_id bigint, roles text[])
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  SELECT m.workspace_id,
         ARRAY[m.base_role] || ARRAY(SELECT 'r' || a.role_id FROM meta.role_assignment a
                                     WHERE a.workspace_id = m.workspace_id AND a.user_id = m.user_id)
  FROM meta.session s
  JOIN meta.usr u ON u.id = s.user_id AND u.state = 'active'
  JOIN meta.membership m ON m.user_id = s.user_id AND m.base_role <> 'none'
  JOIN meta.workspace w ON w.id = m.workspace_id AND w.state = 'active'
  WHERE s.token_hash = sha256(convert_to(current_setting('no50kyear.session', true), 'UTF8'))
    AND s.expires_at > now() AND s.absolute_expires_at > now()
    AND (s.workspace_id IS NULL OR s.workspace_id = m.workspace_id)
$$;

REVOKE ALL ON FUNCTION meta.ctx_memberships() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION meta.ctx_memberships() TO no50kyear_app;
