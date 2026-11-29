-- SPDX-License-Identifier: MIT OR Apache-2.0
--
-- Read-only public links to a view (plan 5.7, PROGRESS Q128).
--
-- * `meta.public_link` — one row per link: the table and the view it was
--   made from, the principal it acts as (`user_id`, a `meta.usr` of kind
--   `public_link`, with one session of kind `public_link` that holds the
--   token — catalog v1 has both kinds for this), and what it shows: `def`,
--   a copy of the view's columns (field ids), order and filter taken when
--   the link was made — a later change of the view changes no link.
--   `files`: whether the link's file fields are shown and their files can
--   be downloaded. Written by the DDL engine only (`engine::links`), on
--   the owner's connection; administrators of the workspace read them.
-- * `meta.ctx_link()` — the link of the session, if it is a valid link
--   session (not expired); `meta.ctx_link_workspace()` its workspace;
--   `meta.ctx_link_files()` its workspace if the link shows files.
-- * Each link has a policy of its own on its table, `nx_link_<id>`, made by
--   the engine: SELECT where the session is that link and the copied filter
--   holds. A link session has no role in any workspace (`ctx_roles` is NULL
--   for it), so no other policy of a user table lets it read a row, and it
--   writes nothing.
-- * `link_read` — the definitions of the link's workspace (what the catalog
--   loader reads) for a link session, so that the page is built from the
--   same catalog as every other page. Definitions only: no member, no job,
--   no document unless the link shows files (`link_files`).
--
-- Written to run again on a database that has them.
CREATE TABLE IF NOT EXISTS meta.public_link (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL REFERENCES meta.workspace ON DELETE CASCADE,
  tbl_id        bigint NOT NULL,
  view_id       bigint NOT NULL REFERENCES meta.view ON DELETE CASCADE,
  user_id       uuid NOT NULL UNIQUE REFERENCES meta.usr ON DELETE CASCADE,
  label         text NOT NULL,
  def           jsonb NOT NULL CHECK (def ? 'v' AND jsonb_typeof(def -> 'v') = 'number'),
  files         boolean NOT NULL DEFAULT false,
  expires_at    timestamptz,
  created_by    uuid REFERENCES meta.usr ON DELETE SET NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  FOREIGN KEY (workspace_id, tbl_id) REFERENCES meta.tbl (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS public_link_table ON meta.public_link (tbl_id);
ALTER TABLE meta.public_link ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;

CREATE OR REPLACE FUNCTION meta.ctx_link() RETURNS bigint
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  SELECT l.id
  FROM meta.session s
  JOIN meta.usr u ON u.id = s.user_id AND u.state = 'active' AND u.kind = 'public_link'
  JOIN meta.public_link l ON l.user_id = s.user_id AND l.workspace_id = s.workspace_id
  JOIN meta.workspace w ON w.id = l.workspace_id AND w.state = 'active'
  WHERE s.token_hash = sha256(convert_to(current_setting('no50kyear.session', true), 'UTF8'))
    AND s.kind = 'public_link'
    AND s.expires_at > now() AND s.absolute_expires_at > now()
    AND (l.expires_at IS NULL OR l.expires_at > now())
$$;

CREATE OR REPLACE FUNCTION meta.ctx_link_workspace() RETURNS bigint
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  SELECT l.workspace_id FROM meta.public_link l WHERE l.id = meta.ctx_link()
$$;

CREATE OR REPLACE FUNCTION meta.ctx_link_files() RETURNS bigint
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  SELECT l.workspace_id FROM meta.public_link l WHERE l.id = meta.ctx_link() AND l.files
$$;

REVOKE ALL ON FUNCTION meta.ctx_link(), meta.ctx_link_workspace(), meta.ctx_link_files() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION meta.ctx_link(), meta.ctx_link_workspace(), meta.ctx_link_files() TO no50kyear_app;

DROP POLICY IF EXISTS admin_read ON meta.public_link;
DROP POLICY IF EXISTS own_read ON meta.public_link;
CREATE POLICY admin_read ON meta.public_link FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]));
CREATE POLICY own_read ON meta.public_link FOR SELECT TO no50kyear_app
  USING (id = (SELECT meta.ctx_link()));
GRANT SELECT ON meta.public_link TO no50kyear_app;

DO $$
DECLARE t text;
BEGIN
  FOREACH t IN ARRAY ARRAY['app', 'tbl', 'field', 'relation', 'choice_option', 'permission_rule', 'translation',
                           'view', 'form_layout', 'print_layout', 'js_module', 'page'] LOOP
    EXECUTE format('DROP POLICY IF EXISTS link_read ON meta.%I', t);
    EXECUTE format('CREATE POLICY link_read ON meta.%I FOR SELECT TO no50kyear_app
                    USING (workspace_id = (SELECT meta.ctx_link_workspace()))', t);
  END LOOP;
END $$;
DROP POLICY IF EXISTS link_read ON meta.workspace;
CREATE POLICY link_read ON meta.workspace FOR SELECT TO no50kyear_app
  USING (id = (SELECT meta.ctx_link_workspace()));
DROP POLICY IF EXISTS link_files ON meta.document;
CREATE POLICY link_files ON meta.document FOR SELECT TO no50kyear_app
  USING (workspace_id = (SELECT meta.ctx_link_files()));

-- No history and no comments for a link session, in every workspace there
-- is (`structure::schema_statements` makes the same for new ones).
DO $$
DECLARE s text;
BEGIN
  FOR s IN SELECT w.schema_name FROM meta.workspace w
           WHERE EXISTS (SELECT FROM pg_namespace n WHERE n.nspname = w.schema_name) LOOP
    IF to_regclass(format('%I.history', s)) IS NOT NULL THEN
      EXECUTE format('DROP POLICY IF EXISTS nx_no_link ON %I.history', s);
      EXECUTE format('CREATE POLICY nx_no_link ON %I.history AS RESTRICTIVE FOR SELECT TO no50kyear_app '
                     'USING ((SELECT meta.ctx_link()) IS NULL)', s);
    END IF;
    IF to_regclass(format('%I.comment', s)) IS NOT NULL THEN
      EXECUTE format('DROP POLICY IF EXISTS nx_no_link ON %I.comment', s);
      EXECUTE format('CREATE POLICY nx_no_link ON %I.comment AS RESTRICTIVE FOR ALL TO no50kyear_app '
                     'USING ((SELECT meta.ctx_link()) IS NULL) WITH CHECK ((SELECT meta.ctx_link()) IS NULL)', s);
    END IF;
  END LOOP;
END $$;
