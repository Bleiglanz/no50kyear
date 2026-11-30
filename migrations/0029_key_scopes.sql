-- SPDX-License-Identifier: MIT OR Apache-2.0

-- Scopes of API keys (plan 6.6, step6-goal.md Q19): what a key may do
-- beyond the records its role allows. `structure` lets a key of an
-- administrator change the structure of its workspace through the API.
-- Only the auth role writes sessions; a browser session has no scopes.
--
-- Written to run again on a database that has it.
ALTER TABLE meta.session ADD COLUMN IF NOT EXISTS scopes text[] NOT NULL DEFAULT '{}';
