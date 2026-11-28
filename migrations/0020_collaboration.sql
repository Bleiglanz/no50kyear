-- SPDX-License-Identifier: MIT OR Apache-2.0
--
-- Collaboration (plan 5.6): comments on records with mentions, the
-- notifications they give, and bookmarks.
--
-- * `ws_<n>.comment` — in the schema of each workspace, next to its
--   history: a comment names its table (`tbl`) and record (`rec_id`), its
--   author and the members it mentions. Who reads, writes and removes the
--   comments of a table is said by three policies per table, made by the
--   DDL engine with the table (`engine::comment_policies`, which this
--   migration must write alike): whoever can read the record reads its
--   comments and may write one as themselves — the subquery runs under the
--   table's own rules —, and its author or an administrator removes it.
--   New workspaces get the table with their schemas
--   (`structure::schema_statements`); this migration makes it for those
--   that are there, with the policies of their tables.
-- * `meta.notification` — what someone is told (a mention), by ids only:
--   the comment is read again, as them, when it is shown. Each person reads
--   and marks only their own; anyone writes one as themselves, for a
--   member of a workspace they are a member of.
-- * `meta.bookmark` — addresses inside a workspace a person keeps, for
--   themselves only.
--
-- Written to run again on a database that has them.
CREATE TABLE IF NOT EXISTS meta.notification (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  user_id       uuid NOT NULL REFERENCES meta.usr ON DELETE CASCADE,
  workspace_id  bigint NOT NULL REFERENCES meta.workspace ON DELETE CASCADE,
  kind          text NOT NULL CHECK (kind IN ('mention')),
  tbl_id        bigint NOT NULL,
  rec_id        bigint NOT NULL,
  comment_id    bigint NOT NULL,
  actor         uuid REFERENCES meta.usr ON DELETE SET NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  read_at       timestamptz
);
CREATE INDEX IF NOT EXISTS notification_user ON meta.notification (user_id, id DESC);
ALTER TABLE meta.notification ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS own_read ON meta.notification;
DROP POLICY IF EXISTS own_update ON meta.notification;
DROP POLICY IF EXISTS own_delete ON meta.notification;
DROP POLICY IF EXISTS tell_member ON meta.notification;
CREATE POLICY own_read ON meta.notification FOR SELECT TO no50kyear_app
  USING (user_id = (SELECT meta.ctx_user()));
CREATE POLICY own_update ON meta.notification FOR UPDATE TO no50kyear_app
  USING (user_id = (SELECT meta.ctx_user()));
CREATE POLICY own_delete ON meta.notification FOR DELETE TO no50kyear_app
  USING (user_id = (SELECT meta.ctx_user()));
CREATE POLICY tell_member ON meta.notification FOR INSERT TO no50kyear_app
  WITH CHECK (actor = (SELECT meta.ctx_user())
              AND user_id <> actor
              AND workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[])
              AND user_id IN (SELECT m.user_id FROM meta.workspace_members(workspace_id) m
                              WHERE m.kind = 'person' AND m.base_role <> 'none'));
GRANT SELECT, INSERT, DELETE ON meta.notification TO no50kyear_app;
GRANT UPDATE (read_at) ON meta.notification TO no50kyear_app;

CREATE TABLE IF NOT EXISTS meta.bookmark (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  user_id       uuid NOT NULL REFERENCES meta.usr ON DELETE CASCADE,
  workspace_id  bigint NOT NULL REFERENCES meta.workspace ON DELETE CASCADE,
  title         text NOT NULL CHECK (length(title) BETWEEN 1 AND 200),
  path          text NOT NULL CHECK (length(path) BETWEEN 1 AND 2000 AND path LIKE '/w/%'),
  position      integer NOT NULL DEFAULT 0,
  created_at    timestamptz NOT NULL DEFAULT now(),
  UNIQUE (user_id, workspace_id, path)
);
ALTER TABLE meta.bookmark ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS own_all ON meta.bookmark;
CREATE POLICY own_all ON meta.bookmark FOR ALL TO no50kyear_app
  USING (user_id = (SELECT meta.ctx_user()) AND workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]))
  WITH CHECK (user_id = (SELECT meta.ctx_user()) AND workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]));
GRANT SELECT, INSERT, UPDATE, DELETE ON meta.bookmark TO no50kyear_app;

-- The comment table of every workspace there is, and the policies of its tables.
DO $$
DECLARE
  w record;
  t record;
  visible text;
  admin text;
BEGIN
  FOR w IN SELECT id, schema_name FROM meta.workspace
           WHERE to_regnamespace(schema_name) IS NOT NULL ORDER BY id LOOP
    EXECUTE format(
      'CREATE TABLE IF NOT EXISTS %I.comment ( '
      '  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, '
      '  tbl bigint NOT NULL, '
      '  rec_id bigint NOT NULL, '
      '  author uuid NOT NULL, '
      '  body text NOT NULL CHECK (length(body) BETWEEN 1 AND 10000), '
      '  mentions uuid[] NOT NULL DEFAULT ''{}'', '
      '  created_at timestamptz NOT NULL DEFAULT now() '
      ')', w.schema_name);
    EXECUTE format('ALTER TABLE %I.comment ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY', w.schema_name);
    EXECUTE format('CREATE INDEX IF NOT EXISTS comment_record ON %I.comment (tbl, rec_id, id)', w.schema_name);
    EXECUTE format('GRANT SELECT, INSERT, DELETE ON %I.comment TO no50kyear_app', w.schema_name);
    admin := format('((SELECT meta.ctx_roles(%s)) && ARRAY[''admin'']::text[])', w.id);
    FOR t IN SELECT id, physical_name FROM meta.tbl
             WHERE workspace_id = w.id AND physical_name !~ '^_trash_'
               AND to_regclass(format('%I.%I', w.schema_name, physical_name)) IS NOT NULL LOOP
      visible := format('EXISTS (SELECT FROM %I.%I r WHERE r.id = rec_id)', w.schema_name, t.physical_name);
      EXECUTE format('DROP POLICY IF EXISTS %I ON %I.comment', 'nx_comment_read_' || t.physical_name, w.schema_name);
      EXECUTE format('DROP POLICY IF EXISTS %I ON %I.comment', 'nx_comment_add_' || t.physical_name, w.schema_name);
      EXECUTE format('DROP POLICY IF EXISTS %I ON %I.comment', 'nx_comment_del_' || t.physical_name, w.schema_name);
      EXECUTE format('CREATE POLICY %I ON %I.comment FOR SELECT TO no50kyear_app USING (tbl = %s AND %s)',
                     'nx_comment_read_' || t.physical_name, w.schema_name, t.id, visible);
      EXECUTE format('CREATE POLICY %I ON %I.comment FOR INSERT TO no50kyear_app '
                     'WITH CHECK (tbl = %s AND author = (SELECT meta.ctx_user()) AND %s)',
                     'nx_comment_add_' || t.physical_name, w.schema_name, t.id, visible);
      EXECUTE format('CREATE POLICY %I ON %I.comment FOR DELETE TO no50kyear_app '
                     'USING (tbl = %s AND %s AND (author = (SELECT meta.ctx_user()) OR %s))',
                     'nx_comment_del_' || t.physical_name, w.schema_name, t.id, visible, admin);
    END LOOP;
  END LOOP;
END $$;
