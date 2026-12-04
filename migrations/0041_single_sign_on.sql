-- SPDX-License-Identifier: MIT OR Apache-2.0

-- Single sign-on by OpenID Connect (plan 8.4, PROGRESS Q157).
--
-- * `meta.usr_identity` — which account a person of the provider is: the
--   issuer and the subject (`sub`) the provider gives, linked once by a
--   verified address and from then on by the subject alone.
-- * `meta.oidc_login` — a login on its way to the provider and back: the
--   SHA-256 of a token in a cookie of the browser that started it, the
--   state, nonce and PKCE verifier sent with it, and where to go after.
--   Ten minutes, used once.
-- * `meta.sso_group` — what a group of the provider gives in a workspace:
--   a base role and custom roles, set by its administrators.
-- * `meta.membership.by_group` — a membership a group gave: kept in step
--   with the groups at every login through the provider, and left alone
--   once an administrator changes it by hand.
--
-- All of it belongs to the login role no50kyear_auth, like the sessions.
-- Written to run again on a database that has them.
CREATE TABLE IF NOT EXISTS meta.usr_identity (
  issuer        text NOT NULL,
  subject       text NOT NULL CHECK (length(subject) BETWEEN 1 AND 255),
  user_id       uuid NOT NULL REFERENCES meta.usr ON DELETE CASCADE,
  email         text,
  linked_at     timestamptz NOT NULL DEFAULT now(),
  last_login_at timestamptz,
  PRIMARY KEY (issuer, subject)
);
CREATE INDEX IF NOT EXISTS usr_identity_user ON meta.usr_identity (user_id);

CREATE TABLE IF NOT EXISTS meta.oidc_login (
  token_hash  bytea PRIMARY KEY CHECK (octet_length(token_hash) = 32),
  state       text NOT NULL,
  nonce       text NOT NULL,
  verifier    text NOT NULL,
  next        text NOT NULL,
  expires_at  timestamptz NOT NULL
);
CREATE INDEX IF NOT EXISTS oidc_login_expiry ON meta.oidc_login (expires_at);

CREATE TABLE IF NOT EXISTS meta.sso_group (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id  bigint NOT NULL REFERENCES meta.workspace ON DELETE CASCADE,
  group_name    text NOT NULL CHECK (length(group_name) BETWEEN 1 AND 200),
  base_role     text NOT NULL CHECK (base_role IN ('admin', 'editor', 'viewer', 'none')),
  roles         bigint[] NOT NULL DEFAULT '{}',
  UNIQUE (workspace_id, group_name)
);

DO $$
DECLARE t text;
BEGIN
  FOREACH t IN ARRAY ARRAY['usr_identity', 'oidc_login', 'sso_group'] LOOP
    EXECUTE format('ALTER TABLE meta.%I ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY', t);
    EXECUTE format('DROP POLICY IF EXISTS auth_all ON meta.%I', t);
    EXECUTE format('CREATE POLICY auth_all ON meta.%I TO no50kyear_auth USING (true) WITH CHECK (true)', t);
    EXECUTE format('GRANT SELECT, INSERT, UPDATE, DELETE ON meta.%I TO no50kyear_auth', t);
  END LOOP;
END $$;

ALTER TABLE meta.membership ADD COLUMN IF NOT EXISTS by_group boolean NOT NULL DEFAULT false;
