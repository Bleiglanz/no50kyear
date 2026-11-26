-- SPDX-License-Identifier: MIT OR Apache-2.0

-- Thumbnails of uploaded pictures (package 2.6). Additive only (ADR 6 §1).
--
-- The thumbnail is an object of its own in the store, made by a job after
-- the upload. This column says that it is there, so that a page shows a
-- picture only where one can be had.
ALTER TABLE meta.document ADD COLUMN thumbnail boolean NOT NULL DEFAULT false;

-- The job runs as the user who uploaded the file, on the request role.
GRANT UPDATE (thumbnail) ON meta.document TO no50kyear_app;
