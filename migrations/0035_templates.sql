-- SPDX-License-Identifier: MIT OR Apache-2.0

-- The templates of an organization (plan 7.5): the bundle of an app,
-- published by an administrator of one of its workspaces, that
-- administrators of its workspaces install as a new app.
--
-- The table is read and written only by `no50kyear-ddl::templates` on the
-- owner's connection, which asks who the caller is first: the app role has
-- no privilege on it, and row-level security is forced with no policy.
--
-- Only adds (ADR 6 §1). Runs again without harm.

CREATE TABLE IF NOT EXISTS meta.template (
  id               bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  organization_id  bigint NOT NULL REFERENCES meta.organization ON DELETE CASCADE,
  name             text NOT NULL CHECK (length(name) BETWEEN 1 AND 200),
  description      text NOT NULL DEFAULT '' CHECK (length(description) <= 2000),
  -- The name of the app in the bundle, and whether it holds records.
  app_name         text NOT NULL,
  with_data        boolean NOT NULL DEFAULT false,
  content          bytea NOT NULL,
  size_bytes       bigint NOT NULL,
  made_by          uuid REFERENCES meta.usr ON DELETE SET NULL,
  made_at          timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX IF NOT EXISTS template_name ON meta.template (organization_id, lower(name));

ALTER TABLE meta.template ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;
REVOKE ALL ON meta.template FROM PUBLIC;
