-- SPDX-License-Identifier: MIT OR Apache-2.0

-- The request log of connections (plan 8.2, PROGRESS Q154): of each call
-- the request (method and address — never a header, so never a secret) and
-- the beginning of the answer, for the administrators who read the log.
--
-- Written to run again on a database that has them.
ALTER TABLE meta.connection_call ADD COLUMN IF NOT EXISTS request text;
ALTER TABLE meta.connection_call ADD COLUMN IF NOT EXISTS answer text;
