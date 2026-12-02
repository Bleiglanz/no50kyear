-- SPDX-License-Identifier: MIT OR Apache-2.0

-- The branding of an organization (plan 7.8): the colour of the navigation,
-- the colour of the background and a logo, shown on the pages of its
-- workspaces.
--
-- `branding` is a document (`{"nav": "#rrggbb", "background": "#rrggbb",
-- "logo": "<version>"}`) that every member of a workspace of the
-- organization reads with the organization's row (policy `org_read`); the
-- picture itself is `logo`, served by `/o/{org}/logo` and written only by
-- `no50kyear-ddl::structure` on the owner's connection, which asks who the
-- caller is first.
--
-- Only adds (ADR 6 §1). Runs again without harm.

ALTER TABLE meta.organization ADD COLUMN IF NOT EXISTS branding jsonb NOT NULL DEFAULT '{}';
ALTER TABLE meta.organization ADD COLUMN IF NOT EXISTS logo bytea;
ALTER TABLE meta.organization ADD COLUMN IF NOT EXISTS logo_type text;
