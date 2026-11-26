-- SPDX-License-Identifier: MIT OR Apache-2.0

-- No50kyear catalog `meta`, version 1. Frozen on 2026-11-21 (ADR 6).
--
-- Run as no50kyear_owner in the application database. The roles no50kyear_owner
-- (BYPASSRLS), no50kyear_app and no50kyear_auth and the extensions pg_trgm and
-- btree_gist exist already (no50kyear init, ADR 5).
--
-- Who may do what (ADR 1, ADR 2):
--   no50kyear_owner  owns everything; structure changes, migrations, maintenance, job workers.
--   no50kyear_app    request traffic. Reads the catalog of the session's workspaces,
--                writes views, form layouts, jobs and file records. Never sees
--                users, sessions or memberships.
--   no50kyear_auth   login, logout, invitations, membership and role changes, API keys.
--
-- Frozen with v1: table and column names and meanings below. Later migrations
-- add tables and columns; they do not rename or redefine these.

CREATE SCHEMA meta;
REVOKE ALL ON SCHEMA meta FROM PUBLIC;

-- Physical names t_<n> / f_<n> for user tables and columns come from here (ADR 1).
CREATE SEQUENCE meta.phys_seq;

CREATE DOMAIN meta.internal_name AS text
  CHECK (VALUE ~ '^[a-z][a-z0-9_]{0,62}$');
COMMENT ON DOMAIN meta.internal_name IS
  'Stable name used in readable views, REST paths and expressions. Changing one is a structure change.';

CREATE DOMAIN meta.role_token AS text
  CHECK (VALUE ~ '^(admin|editor|viewer|r[0-9]+)$');

-- ===================================================================== instance

CREATE TABLE meta.schema_migration (
  version     integer PRIMARY KEY,
  name        text NOT NULL,
  checksum    bytea NOT NULL,
  applied_at  timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE meta.setting (
  key         text PRIMARY KEY,
  value       jsonb NOT NULL,
  updated_at  timestamptz NOT NULL DEFAULT now()
);

-- ===================================================================== people

CREATE TABLE meta.organization (
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  name        text NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now()
);

-- Named usr: "user" is a reserved word.
CREATE TABLE meta.usr (
  id             uuid PRIMARY KEY DEFAULT uuidv7(),
  -- person: logs in. api_key / public_link / system: principals without a password,
  -- so that created_by and the session functions always have a user to name.
  kind           text NOT NULL DEFAULT 'person' CHECK (kind IN ('person', 'api_key', 'public_link', 'system')),
  email          text,
  display_name   text NOT NULL,
  password_hash  text,
  locale         text NOT NULL DEFAULT 'en' CHECK (locale IN ('de', 'en')),
  time_zone      text NOT NULL DEFAULT 'UTC',
  state          text NOT NULL DEFAULT 'active' CHECK (state IN ('active', 'disabled')),
  is_instance_admin boolean NOT NULL DEFAULT false,
  created_at     timestamptz NOT NULL DEFAULT now(),
  last_login_at  timestamptz,
  CHECK ((kind = 'person') = (email IS NOT NULL))
);
CREATE UNIQUE INDEX usr_email ON meta.usr (lower(email));

-- An invalid zone would make every policy of that user fail with an error.
CREATE FUNCTION meta.check_time_zone() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NOT EXISTS (SELECT FROM pg_catalog.pg_timezone_names WHERE name = NEW.time_zone) THEN
    RAISE EXCEPTION 'unknown time zone %', NEW.time_zone USING ERRCODE = 'check_violation';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER usr_time_zone BEFORE INSERT OR UPDATE OF time_zone ON meta.usr
  FOR EACH ROW EXECUTE FUNCTION meta.check_time_zone();

CREATE TABLE meta.organization_member (
  organization_id bigint NOT NULL REFERENCES meta.organization ON DELETE CASCADE,
  user_id         uuid   NOT NULL REFERENCES meta.usr ON DELETE CASCADE,
  is_org_admin    boolean NOT NULL DEFAULT false,
  PRIMARY KEY (organization_id, user_id)
);
CREATE INDEX organization_member_user ON meta.organization_member (user_id);

CREATE TABLE meta.workspace (
  id              bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  organization_id bigint NOT NULL REFERENCES meta.organization,
  name            text NOT NULL,
  internal_name   meta.internal_name NOT NULL,
  -- Stored, not derived (ADR 1): ws_<n>; the readable views live in <schema_name>_v.
  schema_name     text NOT NULL UNIQUE CHECK (schema_name ~ '^ws_[0-9]+$'),
  state           text NOT NULL DEFAULT 'active' CHECK (state IN ('active', 'restoring', 'archived')),
  -- Bumped by every structure change; caches compare it.
  structure_rev   bigint NOT NULL DEFAULT 1,
  settings        jsonb NOT NULL DEFAULT '{"v": 1}' CHECK (settings ? 'v'),
  created_at      timestamptz NOT NULL DEFAULT now(),
  UNIQUE (organization_id, internal_name)
);

-- Custom roles belong to the organization; their token in policies is r<id>.
CREATE TABLE meta.role (
  id              bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  organization_id bigint NOT NULL REFERENCES meta.organization ON DELETE CASCADE,
  name            text NOT NULL,
  UNIQUE (organization_id, name)
);

CREATE TABLE meta.membership (
  workspace_id bigint NOT NULL REFERENCES meta.workspace ON DELETE CASCADE,
  user_id      uuid   NOT NULL REFERENCES meta.usr ON DELETE CASCADE,
  base_role    text   NOT NULL CHECK (base_role IN ('admin', 'editor', 'viewer', 'none')),
  PRIMARY KEY (workspace_id, user_id)
);
CREATE INDEX membership_user ON meta.membership (user_id);

CREATE TABLE meta.role_assignment (
  workspace_id bigint NOT NULL,
  user_id      uuid   NOT NULL,
  role_id      bigint NOT NULL REFERENCES meta.role ON DELETE CASCADE,
  PRIMARY KEY (workspace_id, user_id, role_id),
  FOREIGN KEY (workspace_id, user_id) REFERENCES meta.membership ON DELETE CASCADE
);

CREATE TABLE meta.invitation (
  id           bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id bigint NOT NULL REFERENCES meta.workspace ON DELETE CASCADE,
  email        text NOT NULL,
  base_role    text NOT NULL CHECK (base_role IN ('admin', 'editor', 'viewer', 'none')),
  role_ids     bigint[] NOT NULL DEFAULT '{}',
  token_hash   bytea NOT NULL UNIQUE,
  invited_by   uuid NOT NULL REFERENCES meta.usr,
  created_at   timestamptz NOT NULL DEFAULT now(),
  expires_at   timestamptz NOT NULL,
  accepted_at  timestamptz
);

-- Every token a request can carry: browser session, API key, internal session
-- of a job, public link. Only the SHA-256 of the token is stored (ADR 2).
CREATE TABLE meta.session (
  token_hash   bytea PRIMARY KEY CHECK (octet_length(token_hash) = 32),
  user_id      uuid NOT NULL REFERENCES meta.usr ON DELETE CASCADE,
  kind         text NOT NULL CHECK (kind IN ('browser', 'api_key', 'job', 'public_link')),
  -- Set for API keys, jobs and public links: the token is valid in this workspace only.
  workspace_id bigint REFERENCES meta.workspace ON DELETE CASCADE,
  label        text,
  created_at   timestamptz NOT NULL DEFAULT now(),
  last_seen_at timestamptz NOT NULL DEFAULT now(),
  -- Idle timeout: moved forward by the auth role. Absolute timeout: never moved.
  expires_at   timestamptz NOT NULL,
  absolute_expires_at timestamptz NOT NULL DEFAULT 'infinity',
  created_by   uuid REFERENCES meta.usr,
  CHECK (kind = 'browser' OR workspace_id IS NOT NULL)
);
CREATE INDEX session_by_user ON meta.session (user_id);
CREATE INDEX session_expiry ON meta.session (expires_at);

-- ===================================================================== structure
-- Written only by no50kyear_owner inside a structure change (ADR 1 §5).
-- Every row carries workspace_id; references inside a workspace are composite,
-- so a row cannot point into another workspace.

CREATE TABLE meta.app (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL REFERENCES meta.workspace ON DELETE CASCADE,
  name          text NOT NULL,
  internal_name meta.internal_name NOT NULL,
  icon          text,
  color         text,
  position      integer NOT NULL DEFAULT 0,
  hidden        boolean NOT NULL DEFAULT false,
  -- NULL: every member. Otherwise the roles that see the app.
  access_roles  meta.role_token[],
  UNIQUE (workspace_id, internal_name),
  UNIQUE (workspace_id, id)
);

CREATE TABLE meta.tbl (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL,
  app_id        bigint NOT NULL,
  name          text NOT NULL,
  internal_name meta.internal_name NOT NULL,
  physical_name text NOT NULL CHECK (physical_name ~ '^(_trash_)?t_[0-9]+$'),
  icon          text,
  position      integer NOT NULL DEFAULT 0,
  state         text NOT NULL DEFAULT 'active' CHECK (state IN ('active', 'trash')),
  -- Field shown when a record of this table is referred to (pickers, links).
  display_field_id bigint,
  settings      jsonb NOT NULL DEFAULT '{"v": 1}' CHECK (settings ? 'v'),
  trashed_at    timestamptz,
  FOREIGN KEY (workspace_id, app_id) REFERENCES meta.app (workspace_id, id) ON DELETE CASCADE,
  UNIQUE (workspace_id, internal_name),
  UNIQUE (workspace_id, physical_name),
  UNIQUE (workspace_id, id)
);

CREATE TABLE meta.relation (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL REFERENCES meta.workspace ON DELETE CASCADE,
  -- one: a link-one field with a foreign key; its reverse side is a link-many field.
  -- many_to_many: two link-many fields over a junction table.
  kind          text NOT NULL CHECK (kind IN ('one', 'many_to_many')),
  on_delete     text NOT NULL DEFAULT 'restrict' CHECK (on_delete IN ('restrict', 'set_null', 'cascade')),
  -- many_to_many only: physical name of the junction table (columns a_id, b_id).
  junction_name text CHECK (junction_name ~ '^t_[0-9]+$'),
  CHECK ((kind = 'many_to_many') = (junction_name IS NOT NULL)),
  UNIQUE (workspace_id, id)
);

CREATE TABLE meta.field (
  id              bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id    bigint NOT NULL,
  tbl_id          bigint NOT NULL,
  name            text NOT NULL,
  internal_name   meta.internal_name NOT NULL,
  -- NULL for link_many: it has no column of its own.
  physical_column text CHECK (physical_column ~ '^(_trash_)?f_[0-9]+$'),
  type            text NOT NULL CHECK (type IN (
                    'text', 'multiline', 'number', 'bool', 'date', 'time', 'datetime',
                    'choice', 'multi_choice', 'email', 'phone', 'url', 'user',
                    'link_one', 'link_many', 'file', 'files', 'rich_text', 'location')),
  position        integer NOT NULL DEFAULT 0,
  -- pending: the new column of a running type change; not shown, not addressable.
  state           text NOT NULL DEFAULT 'active' CHECK (state IN ('active', 'pending', 'trash')),
  required        boolean NOT NULL DEFAULT false,
  unique_values   boolean NOT NULL DEFAULT false,
  indexed         boolean NOT NULL DEFAULT false,
  searchable      boolean NOT NULL DEFAULT false,
  default_value   jsonb,
  -- Type-specific settings (number format, multi-line height, …), versioned.
  settings        jsonb NOT NULL DEFAULT '{"v": 1}' CHECK (settings ? 'v'),
  -- NULL: as the table rule allows. Otherwise the roles that may read / write the field.
  readable_roles  meta.role_token[],
  writable_roles  meta.role_token[],
  -- Links: the relation, the side (a holds the foreign key of a 'one' relation) and the other table.
  relation_id     bigint,
  relation_side   "char" CHECK (relation_side IN ('a', 'b')),
  target_tbl_id   bigint,
  -- state = pending: the field this column will replace.
  replaces_field_id bigint REFERENCES meta.field ON DELETE CASCADE,
  trashed_at      timestamptz,
  FOREIGN KEY (workspace_id, tbl_id) REFERENCES meta.tbl (workspace_id, id) ON DELETE CASCADE,
  FOREIGN KEY (workspace_id, relation_id) REFERENCES meta.relation (workspace_id, id) ON DELETE CASCADE,
  FOREIGN KEY (workspace_id, target_tbl_id) REFERENCES meta.tbl (workspace_id, id) ON DELETE CASCADE,
  CHECK ((type IN ('link_one', 'link_many')) = (relation_id IS NOT NULL AND relation_side IS NOT NULL AND target_tbl_id IS NOT NULL)),
  CHECK ((type = 'link_many') = (physical_column IS NULL)),
  CHECK ((state = 'pending') = (replaces_field_id IS NOT NULL)),
  UNIQUE (tbl_id, physical_column),
  UNIQUE (relation_id, relation_side),
  UNIQUE (workspace_id, id)
);
-- One query loads the fields of a workspace (ADR 1 §3).
CREATE INDEX field_workspace ON meta.field (workspace_id, tbl_id, position);
-- Names are unique among the fields that can be addressed.
CREATE UNIQUE INDEX field_internal_name ON meta.field (tbl_id, internal_name) WHERE state <> 'pending';

ALTER TABLE meta.tbl ADD FOREIGN KEY (workspace_id, display_field_id)
  REFERENCES meta.field (workspace_id, id) DEFERRABLE INITIALLY DEFERRED;

-- Ids are instance-wide; user columns hold them as int (choice) or int[] (multi_choice).
CREATE TABLE meta.choice_option (
  id            integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL,
  field_id      bigint NOT NULL,
  label         text NOT NULL,
  color         text,
  position      integer NOT NULL DEFAULT 0,
  -- Archived options stay valid in existing records and are not offered for new ones.
  archived      boolean NOT NULL DEFAULT false,
  FOREIGN KEY (workspace_id, field_id) REFERENCES meta.field (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX choice_option_field ON meta.choice_option (field_id, position);

-- Table rules (ADR 2 §2). Absent row: only workspace admins.
CREATE TABLE meta.permission_rule (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL,
  tbl_id        bigint NOT NULL,
  action        text NOT NULL CHECK (action IN ('read', 'create', 'edit', 'delete')),
  roles         meta.role_token[] NOT NULL,
  -- Expression AST v1, {"v": 1, "expr": …}. NULL: no condition.
  condition     jsonb CHECK (condition ? 'v' AND condition ? 'expr'),
  -- edit only: must also hold after the change (plan amendment 4).
  after_condition jsonb CHECK (after_condition ? 'v' AND after_condition ? 'expr'),
  FOREIGN KEY (workspace_id, tbl_id) REFERENCES meta.tbl (workspace_id, id) ON DELETE CASCADE,
  CHECK (after_condition IS NULL OR action = 'edit'),
  UNIQUE (tbl_id, action)
);

-- Translations of builder-given labels; the main name is the fallback (ADR 6 §10, ADR 8).
CREATE TABLE meta.translation (
  workspace_id  bigint NOT NULL REFERENCES meta.workspace ON DELETE CASCADE,
  object_kind   text NOT NULL CHECK (object_kind IN ('app', 'tbl', 'field', 'choice_option', 'view', 'form_layout')),
  object_id     bigint NOT NULL,
  locale        text NOT NULL CHECK (locale IN ('de', 'en')),
  label         text NOT NULL,
  PRIMARY KEY (workspace_id, object_kind, object_id, locale)
);

CREATE TABLE meta.structure_migration (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL REFERENCES meta.workspace ON DELETE CASCADE,
  actor         uuid REFERENCES meta.usr ON DELETE SET NULL,
  applied_at    timestamptz NOT NULL DEFAULT now(),
  -- Highest class of its steps.
  class         text NOT NULL CHECK (class IN ('instant', 'scan', 'rewrite', 'destructive')),
  statements    jsonb NOT NULL,
  before        jsonb NOT NULL,
  after         jsonb NOT NULL
);
CREATE INDEX structure_migration_workspace ON meta.structure_migration (workspace_id, id DESC);

-- Statements that cannot run inside the structure transaction (ADR 1 §5.7).
CREATE TABLE meta.structure_followup (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL REFERENCES meta.workspace ON DELETE CASCADE,
  migration_id  bigint NOT NULL REFERENCES meta.structure_migration ON DELETE CASCADE,
  position      integer NOT NULL,
  kind          text NOT NULL CHECK (kind IN ('index', 'validate', 'set_not_null', 'backfill', 'contract', 'purge')),
  statement     text NOT NULL,
  state         text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'ready', 'failed')),
  attempts      integer NOT NULL DEFAULT 0,
  error         text,
  finished_at   timestamptz
);
CREATE INDEX structure_followup_open ON meta.structure_followup (workspace_id) WHERE state <> 'ready';

-- ===================================================================== definitions
-- Written by no50kyear_app for workspace admins. `def` is a versioned JSON document.

CREATE TABLE meta.view (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL,
  tbl_id        bigint NOT NULL,
  name          text NOT NULL,
  internal_name meta.internal_name NOT NULL,
  kind          text NOT NULL DEFAULT 'table' CHECK (kind IN ('table', 'kanban', 'calendar', 'gallery')),
  position      integer NOT NULL DEFAULT 0,
  is_default    boolean NOT NULL DEFAULT false,
  def           jsonb NOT NULL CHECK (def ? 'v' AND jsonb_typeof(def -> 'v') = 'number'),
  rev           bigint NOT NULL DEFAULT 1,
  updated_by    uuid REFERENCES meta.usr ON DELETE SET NULL,
  updated_at    timestamptz NOT NULL DEFAULT now(),
  FOREIGN KEY (workspace_id, tbl_id) REFERENCES meta.tbl (workspace_id, id) ON DELETE CASCADE,
  UNIQUE (tbl_id, internal_name)
);
CREATE UNIQUE INDEX view_default ON meta.view (tbl_id) WHERE is_default;

CREATE TABLE meta.form_layout (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL,
  tbl_id        bigint NOT NULL,
  name          text NOT NULL,
  is_default    boolean NOT NULL DEFAULT false,
  def           jsonb NOT NULL CHECK (def ? 'v' AND jsonb_typeof(def -> 'v') = 'number'),
  rev           bigint NOT NULL DEFAULT 1,
  updated_by    uuid REFERENCES meta.usr ON DELETE SET NULL,
  updated_at    timestamptz NOT NULL DEFAULT now(),
  FOREIGN KEY (workspace_id, tbl_id) REFERENCES meta.tbl (workspace_id, id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX form_layout_default ON meta.form_layout (tbl_id) WHERE is_default;

-- ===================================================================== operations

CREATE TABLE meta.job (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  -- NULL: instance job (maintenance).
  workspace_id  bigint REFERENCES meta.workspace ON DELETE CASCADE,
  kind          text NOT NULL,
  payload       jsonb NOT NULL DEFAULT '{}',
  state         text NOT NULL DEFAULT 'queued' CHECK (state IN ('queued', 'running', 'done', 'failed', 'dead')),
  attempts      integer NOT NULL DEFAULT 0,
  max_attempts  integer NOT NULL DEFAULT 5,
  run_at        timestamptz NOT NULL DEFAULT now(),
  locked_by     text,
  locked_at     timestamptz,
  idempotency_key text,
  last_error    text,
  -- The user the job runs as; the worker issues a session for it (ADR 2 §1).
  created_by    uuid REFERENCES meta.usr ON DELETE SET NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  finished_at   timestamptz
);
CREATE INDEX job_queue ON meta.job (run_at, id) WHERE state = 'queued';
CREATE INDEX job_workspace ON meta.job (workspace_id, id DESC);
CREATE UNIQUE INDEX job_idempotency ON meta.job (workspace_id, kind, idempotency_key) NULLS NOT DISTINCT
  WHERE idempotency_key IS NOT NULL;

CREATE TABLE meta.job_schedule (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint REFERENCES meta.workspace ON DELETE CASCADE,
  kind          text NOT NULL,
  payload       jsonb NOT NULL DEFAULT '{}',
  cron          text NOT NULL,
  time_zone     text NOT NULL DEFAULT 'UTC',
  enabled       boolean NOT NULL DEFAULT true,
  next_run_at   timestamptz,
  last_run_at   timestamptz,
  created_by    uuid REFERENCES meta.usr ON DELETE SET NULL
);

-- One row per stored file. User columns of type file hold the id; `files` uses a
-- junction table in the workspace schema.
CREATE TABLE meta.document (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL REFERENCES meta.workspace ON DELETE CASCADE,
  sha256        bytea NOT NULL CHECK (octet_length(sha256) = 32),
  size_bytes    bigint NOT NULL CHECK (size_bytes >= 0),
  content_type  text NOT NULL,
  file_name     text NOT NULL,
  storage_key   text NOT NULL,
  -- uploaded: stored, not yet attached to a record (orphan cleanup looks at these).
  state         text NOT NULL DEFAULT 'uploaded' CHECK (state IN ('uploaded', 'attached', 'deleted')),
  created_by    uuid REFERENCES meta.usr ON DELETE SET NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  UNIQUE (workspace_id, id)
);
CREATE INDEX document_sha ON meta.document (workspace_id, sha256);

-- Security-relevant events outside record history: logins, role changes, key
-- creation, structure changes, exports. Append only.
CREATE TABLE meta.audit_log (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  at            timestamptz NOT NULL DEFAULT now(),
  actor         uuid,
  organization_id bigint,
  workspace_id  bigint,
  action        text NOT NULL,
  detail        jsonb NOT NULL DEFAULT '{}'
);
CREATE INDEX audit_log_workspace ON meta.audit_log (workspace_id, id DESC);

-- ===================================================================== session context
-- The only way policies learn who is asking (ADR 2 §1). SQL functions, STABLE,
-- SECURITY DEFINER, fixed search_path; called through scalar subqueries, so each
-- runs once per statement. An unknown, empty or expired token yields NULL.

CREATE FUNCTION meta.ctx_user() RETURNS uuid
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  SELECT s.user_id
  FROM meta.session s JOIN meta.usr u ON u.id = s.user_id AND u.state = 'active'
  WHERE s.token_hash = sha256(convert_to(current_setting('no50kyear.session', true), 'UTF8'))
    AND s.expires_at > now() AND s.absolute_expires_at > now()
$$;

-- Role tokens of the session's user in one workspace: the base role and r<id>
-- for each custom role. NULL if not a member, base role 'none', or the token
-- is bound to another workspace.
CREATE FUNCTION meta.ctx_roles(ws bigint) RETURNS text[]
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  SELECT ARRAY[m.base_role] || ARRAY(SELECT 'r' || a.role_id FROM meta.role_assignment a
                                     WHERE a.workspace_id = m.workspace_id AND a.user_id = m.user_id)
  FROM meta.session s
  JOIN meta.usr u ON u.id = s.user_id AND u.state = 'active'
  JOIN meta.membership m ON m.user_id = s.user_id AND m.workspace_id = ws AND m.base_role <> 'none'
  JOIN meta.workspace w ON w.id = m.workspace_id AND w.state = 'active'
  WHERE s.token_hash = sha256(convert_to(current_setting('no50kyear.session', true), 'UTF8'))
    AND s.expires_at > now() AND s.absolute_expires_at > now()
    AND (s.workspace_id IS NULL OR s.workspace_id = ws)
$$;

-- Workspaces the session may read the catalog of.
CREATE FUNCTION meta.ctx_workspaces() RETURNS bigint[]
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  SELECT coalesce(array_agg(m.workspace_id), '{}')
  FROM meta.session s
  JOIN meta.usr u ON u.id = s.user_id AND u.state = 'active'
  JOIN meta.membership m ON m.user_id = s.user_id AND m.base_role <> 'none'
  WHERE s.token_hash = sha256(convert_to(current_setting('no50kyear.session', true), 'UTF8'))
    AND s.expires_at > now() AND s.absolute_expires_at > now()
    AND (s.workspace_id IS NULL OR s.workspace_id = m.workspace_id)
$$;

-- Workspaces in which the session's user is admin (may write definitions).
CREATE FUNCTION meta.ctx_admin_workspaces() RETURNS bigint[]
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  SELECT coalesce(array_agg(m.workspace_id), '{}')
  FROM meta.session s
  JOIN meta.usr u ON u.id = s.user_id AND u.state = 'active'
  JOIN meta.membership m ON m.user_id = s.user_id AND m.base_role = 'admin'
  WHERE s.token_hash = sha256(convert_to(current_setting('no50kyear.session', true), 'UTF8'))
    AND s.expires_at > now() AND s.absolute_expires_at > now()
    AND (s.workspace_id IS NULL OR s.workspace_id = m.workspace_id)
$$;

CREATE FUNCTION meta.ctx_time_zone() RETURNS text
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  SELECT u.time_zone FROM meta.usr u WHERE u.id = meta.ctx_user()
$$;

CREATE FUNCTION meta.ctx_today() RETURNS date
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  SELECT (now() AT TIME ZONE u.time_zone)::date FROM meta.usr u WHERE u.id = meta.ctx_user()
$$;

-- What a member may know about the other members of a workspace: no e-mail of
-- service principals, never a password hash.
CREATE FUNCTION meta.workspace_members(ws bigint)
RETURNS TABLE (user_id uuid, display_name text, email text, kind text, base_role text)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  SELECT u.id, u.display_name, u.email, u.kind, m.base_role
  FROM meta.membership m JOIN meta.usr u ON u.id = m.user_id
  WHERE m.workspace_id = ws AND ws = ANY (meta.ctx_workspaces())
$$;

-- ===================================================================== row-level security
-- Every table of meta has row-level security enabled and forced. A table
-- without a policy for a role is closed to that role whatever is granted.

DO $$
DECLARE t text;
BEGIN
  FOR t IN SELECT tablename FROM pg_tables WHERE schemaname = 'meta' LOOP
    EXECUTE format('ALTER TABLE meta.%I ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY', t);
  END LOOP;
  -- Catalog of the session's workspaces, read-only.
  FOREACH t IN ARRAY ARRAY['app', 'tbl', 'field', 'relation', 'choice_option', 'permission_rule', 'translation',
                           'structure_migration', 'structure_followup'] LOOP
    EXECUTE format('CREATE POLICY ws_read ON meta.%I FOR SELECT TO no50kyear_app
                    USING (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]))', t);
  END LOOP;
  -- Definitions: members read, admins write.
  FOREACH t IN ARRAY ARRAY['view', 'form_layout'] LOOP
    EXECUTE format('CREATE POLICY ws_read ON meta.%I FOR SELECT TO no50kyear_app
                    USING (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]))', t);
    EXECUTE format('CREATE POLICY admin_insert ON meta.%I FOR INSERT TO no50kyear_app
                    WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]))', t);
    EXECUTE format('CREATE POLICY admin_update ON meta.%I FOR UPDATE TO no50kyear_app
                    USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]))', t);
    EXECUTE format('CREATE POLICY admin_delete ON meta.%I FOR DELETE TO no50kyear_app
                    USING (workspace_id = ANY ((SELECT meta.ctx_admin_workspaces())::bigint[]))', t);
  END LOOP;
  -- The auth role works on its tables without restriction by row.
  FOREACH t IN ARRAY ARRAY['usr', 'organization', 'organization_member', 'workspace', 'role', 'membership',
                           'role_assignment', 'invitation', 'session', 'audit_log'] LOOP
    EXECUTE format('CREATE POLICY auth_all ON meta.%I TO no50kyear_auth USING (true) WITH CHECK (true)', t);
  END LOOP;
END $$;

CREATE POLICY ws_read ON meta.workspace FOR SELECT TO no50kyear_app
  USING (id = ANY ((SELECT meta.ctx_workspaces())::bigint[]));
CREATE POLICY org_read ON meta.organization FOR SELECT TO no50kyear_app
  USING (id IN (SELECT w.organization_id FROM meta.workspace w));
CREATE POLICY org_read ON meta.role FOR SELECT TO no50kyear_app
  USING (organization_id IN (SELECT w.organization_id FROM meta.workspace w));

-- Jobs: enqueue in the caller's transaction, see the workspace's jobs. Claiming
-- and finishing is the worker's business (owner).
CREATE POLICY ws_read ON meta.job FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]));
CREATE POLICY ws_enqueue ON meta.job FOR INSERT TO no50kyear_app
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[])
              AND created_by = (SELECT meta.ctx_user()) AND state = 'queued' AND attempts = 0);
CREATE POLICY ws_read ON meta.job_schedule FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]));

CREATE POLICY ws_read ON meta.document FOR SELECT TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]));
CREATE POLICY ws_upload ON meta.document FOR INSERT TO no50kyear_app
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]) AND created_by = (SELECT meta.ctx_user()));
CREATE POLICY ws_update ON meta.document FOR UPDATE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]));

CREATE POLICY app_append ON meta.audit_log FOR INSERT TO no50kyear_app
  WITH CHECK (actor = (SELECT meta.ctx_user()));

-- ===================================================================== grants

GRANT USAGE ON SCHEMA meta TO no50kyear_app, no50kyear_auth;
REVOKE ALL ON ALL FUNCTIONS IN SCHEMA meta FROM PUBLIC;
GRANT EXECUTE ON FUNCTION meta.ctx_user(), meta.ctx_roles(bigint), meta.ctx_workspaces(), meta.ctx_admin_workspaces(),
  meta.ctx_time_zone(), meta.ctx_today(), meta.workspace_members(bigint) TO no50kyear_app;

GRANT SELECT ON meta.organization, meta.workspace, meta.role, meta.app, meta.tbl, meta.field, meta.relation,
  meta.choice_option, meta.permission_rule, meta.translation, meta.structure_migration, meta.structure_followup,
  meta.job_schedule, meta.schema_migration TO no50kyear_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON meta.view, meta.form_layout TO no50kyear_app;
GRANT SELECT, INSERT ON meta.job TO no50kyear_app;
GRANT SELECT, INSERT ON meta.document TO no50kyear_app;
GRANT UPDATE (state, file_name) ON meta.document TO no50kyear_app;
GRANT INSERT ON meta.audit_log TO no50kyear_app;

GRANT SELECT, INSERT, UPDATE, DELETE ON meta.usr, meta.organization_member, meta.membership, meta.role_assignment,
  meta.invitation, meta.session, meta.role TO no50kyear_auth;
GRANT SELECT ON meta.organization, meta.workspace, meta.schema_migration TO no50kyear_auth;
GRANT SELECT, INSERT ON meta.audit_log TO no50kyear_auth;

-- schema_migration has no workspace; everyone may see which version is installed.
CREATE POLICY all_read ON meta.schema_migration FOR SELECT TO no50kyear_app, no50kyear_auth USING (true);
