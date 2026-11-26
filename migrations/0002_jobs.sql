-- SPDX-License-Identifier: MIT OR Apache-2.0

-- Job queue (package 2.1): what the worker's claim needs besides catalog v1.
-- Additive only (ADR 6 §1).

-- Running jobs: counted per workspace for the concurrency limit, and searched
-- for jobs whose worker went away (lease expired).
CREATE INDEX job_running ON meta.job (workspace_id, locked_at) WHERE state = 'running';

-- The scheduler looks for entries that are due.
CREATE INDEX job_schedule_due ON meta.job_schedule (next_run_at) WHERE enabled;

-- A built-in instance schedule exists once per kind.
CREATE UNIQUE INDEX job_schedule_instance_kind ON meta.job_schedule (kind) WHERE workspace_id IS NULL;
