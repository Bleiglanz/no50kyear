-- SPDX-License-Identifier: MIT OR Apache-2.0

-- The documents area of a workspace (plan 7.4): folders of files that
-- belong to no record, a search of the names and of the text found in the
-- files, and links that give one file to whoever has them until they
-- expire.
--
-- * `meta.folder` — a folder, in a folder or at the top. `read_roles` as
--   everywhere: no list is every member, an empty list administrators
--   only. Members read the folders their roles allow; administrators and
--   editors make, rename and remove them.
-- * `meta.document.folder_id` — the folder a file is filed in. A filed
--   file is held by the area: the nightly sweep leaves it.
-- * `meta.document.text_content` — the text found in a file (plain text,
--   a PDF), written by the job `file.text`; for the search only.
-- * `meta.file_share` — a link to one file: the SHA-256 of its token, its
--   end. `meta.shared_document` gives the file of a token that is valid,
--   without a session; nothing else reads the table without one.
--
-- Only adds (ADR 6 §1). Runs again without harm.

CREATE TABLE IF NOT EXISTS meta.folder (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL REFERENCES meta.workspace ON DELETE CASCADE,
  parent_id     bigint,
  name          text NOT NULL CHECK (length(name) BETWEEN 1 AND 200),
  read_roles    text[],
  created_by    uuid REFERENCES meta.usr ON DELETE SET NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  UNIQUE (workspace_id, id),
  FOREIGN KEY (workspace_id, parent_id) REFERENCES meta.folder (workspace_id, id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX IF NOT EXISTS folder_name
  ON meta.folder (workspace_id, coalesce(parent_id, 0), lower(name));

ALTER TABLE meta.document ADD COLUMN IF NOT EXISTS folder_id bigint;
ALTER TABLE meta.document ADD COLUMN IF NOT EXISTS text_content text;
DO $$ BEGIN
  IF NOT EXISTS (SELECT FROM pg_constraint WHERE conname = 'document_folder_fk') THEN
    -- A folder is removed only when it is empty; the key keeps it so.
    ALTER TABLE meta.document ADD CONSTRAINT document_folder_fk
      FOREIGN KEY (workspace_id, folder_id) REFERENCES meta.folder (workspace_id, id);
  END IF;
END $$;
CREATE INDEX IF NOT EXISTS document_folder ON meta.document (workspace_id, folder_id) WHERE folder_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS document_text ON meta.document
  USING gin (to_tsvector('simple', coalesce(text_content, '')));
GRANT UPDATE (folder_id, text_content) ON meta.document TO no50kyear_app;

ALTER TABLE meta.folder ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS ws_read ON meta.folder;
DROP POLICY IF EXISTS writer_insert ON meta.folder;
DROP POLICY IF EXISTS writer_update ON meta.folder;
DROP POLICY IF EXISTS writer_delete ON meta.folder;
CREATE POLICY ws_read ON meta.folder FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[])
         AND meta.ctx_roles(workspace_id) IS NOT NULL
         AND (read_roles IS NULL
              OR workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[])
              OR read_roles && meta.ctx_roles(workspace_id)));
CREATE POLICY writer_insert ON meta.folder FOR INSERT TO no50kyear_app
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[])
              OR 'editor' = ANY (meta.ctx_roles(workspace_id)));
CREATE POLICY writer_update ON meta.folder FOR UPDATE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[])
         OR 'editor' = ANY (meta.ctx_roles(workspace_id)));
CREATE POLICY writer_delete ON meta.folder FOR DELETE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[])
         OR 'editor' = ANY (meta.ctx_roles(workspace_id)));
GRANT SELECT, INSERT, UPDATE, DELETE ON meta.folder TO no50kyear_app;
-- A link session (plan 5.7) has no roles (`ctx_roles` is NULL): it sees
-- no folder.

CREATE TABLE IF NOT EXISTS meta.file_share (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL REFERENCES meta.workspace ON DELETE CASCADE,
  document_id   bigint NOT NULL,
  token_sha     bytea NOT NULL UNIQUE CHECK (octet_length(token_sha) = 32),
  expires_at    timestamptz NOT NULL,
  created_by    uuid REFERENCES meta.usr ON DELETE CASCADE,
  created_at    timestamptz NOT NULL DEFAULT now(),
  FOREIGN KEY (workspace_id, document_id) REFERENCES meta.document (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS file_share_document ON meta.file_share (workspace_id, document_id);

ALTER TABLE meta.file_share ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS own_read ON meta.file_share;
DROP POLICY IF EXISTS own_insert ON meta.file_share;
DROP POLICY IF EXISTS own_delete ON meta.file_share;
-- Members see and end their own links, administrators every link of the
-- workspace; a link is made by whoever may have the file (checked by the
-- service: `Files::find` and the records that hold it).
CREATE POLICY own_read ON meta.file_share FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[])
         AND (created_by = (SELECT meta.ctx_user())
              OR workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[])));
CREATE POLICY own_insert ON meta.file_share FOR INSERT TO no50kyear_app
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[])
              AND created_by = (SELECT meta.ctx_user()));
CREATE POLICY own_delete ON meta.file_share FOR DELETE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[])
         AND (created_by = (SELECT meta.ctx_user())
              OR workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[])));
GRANT SELECT (id, workspace_id, document_id, expires_at, created_by, created_at), INSERT, DELETE
  ON meta.file_share TO no50kyear_app;

-- The file of a link, while it is valid and its maker is still an active
-- member of the workspace; nothing for any other token.
CREATE OR REPLACE FUNCTION meta.shared_document(token_sha bytea)
RETURNS TABLE (workspace_id bigint, id bigint, sha256 bytea, size_bytes bigint, content_type text,
               file_name text, storage_key text, created_at timestamptz)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  SELECT d.workspace_id, d.id, d.sha256, d.size_bytes, d.content_type, d.file_name, d.storage_key, d.created_at
  FROM meta.file_share s
  JOIN meta.document d ON d.workspace_id = s.workspace_id AND d.id = s.document_id AND d.state <> 'deleted'
  JOIN meta.workspace w ON w.id = s.workspace_id AND w.state = 'active'
  JOIN meta.usr u ON u.id = s.created_by AND u.state = 'active'
  JOIN meta.membership m ON m.user_id = s.created_by AND m.workspace_id = s.workspace_id AND m.base_role <> 'none'
  WHERE s.token_sha = shared_document.token_sha AND s.expires_at > now()
$$;
REVOKE ALL ON FUNCTION meta.shared_document(bytea) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION meta.shared_document(bytea) TO no50kyear_app;
