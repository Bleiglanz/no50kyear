-- SPDX-License-Identifier: MIT OR Apache-2.0

-- Account security (plan 5.8). Additive only (ADR 6 §1); runs again
-- without harm on a database that has it.
--
-- Everything here belongs to the login role no50kyear_auth: the
-- application role reads none of it (a second factor is a secret, and a
-- challenge is half a login).

-- A person's second factor: a TOTP secret (RFC 6238). It is in use once
-- confirmed with a first code; until then it is an enrolment that a new
-- one replaces. `last_step` is the time step of the last code accepted:
-- a code is taken once and never again (no replay within its 30 seconds).
CREATE TABLE IF NOT EXISTS meta.second_factor (
  user_id      uuid PRIMARY KEY REFERENCES meta.usr ON DELETE CASCADE,
  secret       bytea NOT NULL CHECK (octet_length(secret) BETWEEN 16 AND 64),
  confirmed_at timestamptz,
  last_step    bigint NOT NULL DEFAULT 0,
  created_at   timestamptz NOT NULL DEFAULT now()
);

-- Codes for when the device is gone: ten per person, each used once, kept
-- only as their SHA-256.
CREATE TABLE IF NOT EXISTS meta.recovery_code (
  user_id    uuid NOT NULL REFERENCES meta.usr ON DELETE CASCADE,
  code_hash  bytea NOT NULL CHECK (octet_length(code_hash) = 32),
  used_at    timestamptz,
  PRIMARY KEY (user_id, code_hash)
);

-- The step between password and code: a token in a cookie for a few
-- minutes, a few attempts. It is no session: nothing accepts it but the
-- page that asks for the code.
CREATE TABLE IF NOT EXISTS meta.login_challenge (
  token_hash  bytea PRIMARY KEY CHECK (octet_length(token_hash) = 32),
  user_id     uuid NOT NULL REFERENCES meta.usr ON DELETE CASCADE,
  expires_at  timestamptz NOT NULL,
  attempts    integer NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS login_challenge_expiry ON meta.login_challenge (expires_at);

DO $$
DECLARE t text;
BEGIN
  FOREACH t IN ARRAY ARRAY['second_factor', 'recovery_code', 'login_challenge'] LOOP
    EXECUTE format('ALTER TABLE meta.%I ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY', t);
    EXECUTE format('DROP POLICY IF EXISTS auth_all ON meta.%I', t);
    EXECUTE format('CREATE POLICY auth_all ON meta.%I TO no50kyear_auth USING (true) WITH CHECK (true)', t);
    EXECUTE format('GRANT SELECT, INSERT, UPDATE, DELETE ON meta.%I TO no50kyear_auth', t);
  END LOOP;
END $$;

-- Where a browser session was opened, so that its owner can tell their
-- sessions apart: the browser as it calls itself (shortened) and the
-- address it came from.
ALTER TABLE meta.session ADD COLUMN IF NOT EXISTS user_agent text;
ALTER TABLE meta.session ADD COLUMN IF NOT EXISTS address inet;
