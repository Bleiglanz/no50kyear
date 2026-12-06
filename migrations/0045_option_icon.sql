-- SPDX-License-Identifier: MIT OR Apache-2.0

-- Choice options with an icon (release 1.2, PROGRESS Q166 (2)): a short
-- piece of text, usually one emoji, shown before the label wherever the
-- option is shown. Written by the DDL engine like the rest of an option.

ALTER TABLE meta.choice_option ADD COLUMN IF NOT EXISTS icon text;
