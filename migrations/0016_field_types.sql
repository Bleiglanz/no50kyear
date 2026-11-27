-- SPDX-License-Identifier: MIT OR Apache-2.0

-- Field types of plan 5.1: duration, colour, icon, appointment, signature
-- and dynamic (multiple) choice. The CHECK of `meta.field.type` is widened
-- to name them: every type it allowed before it still allows, so nothing
-- that was valid becomes invalid (ADR 6 §1 forbids redefining what exists;
-- a longer list of the same column changes no meaning). Runs again
-- without harm: the constraint is replaced by the same one.

ALTER TABLE meta.field DROP CONSTRAINT IF EXISTS field_type_check;
ALTER TABLE meta.field ADD CONSTRAINT field_type_check CHECK (type IN (
  'text', 'multiline', 'number', 'bool', 'date', 'time', 'datetime',
  'choice', 'multi_choice', 'email', 'phone', 'url', 'user',
  'link_one', 'link_many', 'file', 'files', 'rich_text', 'location',
  'duration', 'color', 'icon', 'appointment', 'signature',
  'dynamic_choice', 'dynamic_multi_choice'));
