-- SPDX-License-Identifier: MIT OR Apache-2.0

-- Large imports and exports as jobs (PROGRESS Q102, the owner's answer of
-- 2026-11-23). Additive only (ADR 6 §1).
--
-- A file with more rows than one request writes is imported by a job, a
-- piece at a time. Its rows wait here: each with what became of it, so
-- that an attempt that ends early is taken up where it stopped, and so
-- that the page of the import can say how far it is and which rows were
-- refused and why. Row 1 is the header of the file. The rows go when
-- their job is purged.
CREATE TABLE meta.import_row (
  job_id  bigint NOT NULL REFERENCES meta.job ON DELETE CASCADE,
  -- The number of the row in the file, the header being row 1.
  row_no  integer NOT NULL,
  cells   text[] NOT NULL,
  state   text NOT NULL DEFAULT 'new'
          CHECK (state IN ('header', 'new', 'created', 'changed', 'unchanged', 'rejected')),
  -- Why a row was refused: the message key with its parameters, and those
  -- of its fields — text is made of it in the language of whoever reads.
  problem jsonb,
  PRIMARY KEY (job_id, row_no)
);
CREATE INDEX import_row_state ON meta.import_row (job_id, state, row_no);
ALTER TABLE meta.import_row ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;
-- The rows of an import are for whoever started it: the job writes them
-- as that user, and the page reads them as that user. (The job row itself
-- is read under `ws_read`, so a workspace left behind is closed.)
CREATE POLICY own_rows ON meta.import_row FOR ALL TO no50kyear_app
  USING (job_id IN (SELECT j.id FROM meta.job j WHERE j.created_by = (SELECT meta.ctx_user())))
  WITH CHECK (job_id IN (SELECT j.id FROM meta.job j WHERE j.created_by = (SELECT meta.ctx_user())));
GRANT SELECT, INSERT, UPDATE ON meta.import_row TO no50kyear_app;

-- What a job made, for the page that waits for it: the document an export
-- wrote. Written by the job as its user, into its own job only.
ALTER TABLE meta.job ADD COLUMN result jsonb;
CREATE POLICY own_result ON meta.job FOR UPDATE TO no50kyear_app
  USING (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]) AND created_by = (SELECT meta.ctx_user()))
  WITH CHECK (workspace_id = ANY ((SELECT meta.ctx_workspaces())::bigint[]) AND created_by = (SELECT meta.ctx_user()));
GRANT UPDATE (result) ON meta.job TO no50kyear_app;
