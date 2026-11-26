# No50kyear implementation plan — step 4: generic Low Code Database importer (release 0.3)

> Previous: [[implementation-plan-step3]] · Next: [[implementation-plan-step5]] · Release: **0.3**

## Goal

Bring an existing generic Low Code Database database into a No50kyear workspace: structure, records, relations, choice options and attachments. Scripts and formulas are not translated; they are listed in a report (J3b).

## Preconditions

Result of spike S7: which formats are readable and what they contain. The generic Low Code Database 3 archive format is not publicly specified as far as I know; if S7 found it unreadable, the generic Low Code Database 3 path is limited to what the generic Low Code Database 3 REST API and CSV exports provide.

## Work packages

| ID | Package | Size | Depends on |
|---|---|---|---|
| 4.1 | Neutral import model | S | S7 |
| 4.2 | Reader: generic Low Code Database 4 through REST | M | 4.1 |
| 4.3 | Reader: generic Low Code Database 3 (archive and / or API) | M–L | 4.1 |
| 4.4 | Type and structure mapping | M | 4.1 |
| 4.5 | Execution: structure, data, relations, attachments | L | 4.4, 2.8 |
| 4.6 | Migration report | S | 4.5 |
| 4.7 | CLI and UI | M | 4.5 |
| 4.8 | Tests with real sample databases, release 0.3 | M | all |

## Task breakdown

**4.1 Import model**
- Rust types for: source database, tables, fields with source type and options, relations, choice options, records as typed values, file references, views, scripts as opaque text.
- Readers produce this model; everything after it is source-independent.

**4.2 generic Low Code Database 4 reader**
- Inputs: base URL, workspace id, API key.
- Modules, tables, fields through the structure endpoints; records paged through the records endpoint; rate limiting and resume.
- Attachments if the API exposes them; otherwise reported as missing.

**4.3 generic Low Code Database 3 reader**
- Archive parser if S7 established the format; otherwise the generic Low Code Database 3 REST API (teams, databases, tables, records, files).
- Same output model.

**4.4 Mapping**
- Table from S7: every generic Low Code Database field type → No50kyear field type available in 0.2.
- Types without equivalent yet (appointment, duration, colour, icon, signature, dynamic choice): imported into the nearest type (text, date-time pair, file) and flagged; re-typing is offered after step 5.
- Formula / logic fields: imported as plain columns with their last computed values, or skipped — per-field choice in the dry run.
- Original generic Low Code Database record ids kept in a hidden column for relation remapping and later re-imports.
- Internal names derived from generic Low Code Database names with collision handling.

**4.5 Execution**
- Dry run: planned tables, fields, row counts, problems.
- Structure through the normal DDL engine as one structure migration.
- Data through staging tables and `COPY`; relations resolved by the original ids in a second pass; n:m tables filled.
- Attachments stored through the blob store; failures listed, not fatal.
- Runs as a resumable job; target is always a new app in a chosen workspace.

**4.6 Report**
- Per table: fields imported, re-typed, skipped; row counts source vs target.
- List of scripts, formulas, triggers, views and print layouts that were not migrated, with their original source text for manual rebuilding.
- Saved with the app and downloadable.

**4.7 Interfaces**
- `no50kyear import generic --source … --workspace …` with `--dry-run`.
- Admin page: connection or upload, dry-run result, per-field choices, start, progress, report.

**4.8 Tests**
- At least one real database per source version, plus synthetic databases covering every field type.
- Round-trip check: record counts, relation counts, sample value comparison.

## Exit criteria (0.3)

- A generic Low Code Database 4 workspace is imported through its API with all tables, relations and records; counts match.
- The generic Low Code Database 3 path works to the extent S7 found possible, and the limits are documented.
- The report lists every element that was not migrated.

## Not in this step

Translation of generic Low Code Database scripts, views, pages or print layouts; continuous synchronisation with generic Low Code Database.
