-- SPDX-License-Identifier: MIT OR Apache-2.0
-- Release 1.2 (PROGRESS Q166 (6)): what a run of a sync deleted, here or
-- there, because the record was gone on the other side.

ALTER TABLE meta.sync_run ADD COLUMN IF NOT EXISTS deleted integer NOT NULL DEFAULT 0;
