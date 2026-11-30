-- SPDX-License-Identifier: MIT OR Apache-2.0

-- Whom an automation can mail among the members of a workspace (plan 6.5b,
-- step6-goal.md Q12): the active people, with their address, their
-- language (a mail is written in it) and their roles, the base role and
-- the custom ones as rules name them (`r<id>`). Only for a member of that
-- workspace — what `meta.workspace_members` tells them already, with the
-- language and the custom roles besides. Never a principal that is no
-- person, never one that is disabled.
--
-- Written to run again on a database that has it.
CREATE OR REPLACE FUNCTION meta.member_addresses(ws bigint)
RETURNS TABLE (user_id uuid, email text, locale text, roles text[])
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  SELECT u.id, u.email, u.locale,
         array_prepend(m.base_role,
           coalesce(array_agg('r' || a.role_id ORDER BY a.role_id) FILTER (WHERE a.role_id IS NOT NULL), '{}'))
  FROM meta.membership m
  JOIN meta.usr u ON u.id = m.user_id
  LEFT JOIN meta.role_assignment a ON a.workspace_id = m.workspace_id AND a.user_id = m.user_id
  WHERE m.workspace_id = ws AND ws = ANY (meta.ctx_workspaces())
    AND u.kind = 'person' AND u.state = 'active' AND m.base_role <> 'none'
  GROUP BY u.id, u.email, u.locale, m.base_role
$$;
REVOKE ALL ON FUNCTION meta.member_addresses(bigint) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION meta.member_addresses(bigint) TO no50kyear_app;
