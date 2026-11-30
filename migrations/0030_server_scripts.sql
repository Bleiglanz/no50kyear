-- SPDX-License-Identifier: MIT OR Apache-2.0

-- Server scripts (plan 6.3b): a module of an app of the kind `server` runs
-- on the server — as the action "run a script" of an automation, on a
-- schedule, or for the calls of an inbound webhook — not in the browser.
-- An app has as many as it likes, like buttons. A call of an inbound
-- webhook handed to a script is logged as `ran`.
--
-- Written to run again on a database that has it.
ALTER TABLE meta.js_module DROP CONSTRAINT IF EXISTS js_module_kind_check;
ALTER TABLE meta.js_module ADD CONSTRAINT js_module_kind_check
  CHECK (kind IN ('globals', 'on_open', 'button', 'server'));
DROP INDEX IF EXISTS meta.js_module_one_per_app;
CREATE UNIQUE INDEX js_module_one_per_app ON meta.js_module (app_id, kind)
  WHERE kind NOT IN ('button', 'server');

ALTER TABLE meta.inbound_call DROP CONSTRAINT IF EXISTS inbound_call_outcome_check;
ALTER TABLE meta.inbound_call ADD CONSTRAINT inbound_call_outcome_check
  CHECK (outcome IN ('created', 'changed', 'unchanged', 'refused', 'ran'));
