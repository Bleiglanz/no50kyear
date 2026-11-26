# No50kyear implementation plan — step 2: MVP core (release 0.1)

> Previous: [[implementation-plan-step1]] · Next: [[implementation-plan-step3]] · Release: **0.1**

## Goal

The reference app "Inventory" can be built completely without code, used by several people under role and record-level permissions, filled by import, read and written through REST, and backed up and restored.

## Work packages

| ID | Package | Size | Depends on |
|---|---|---|---|
| 2.1 | Job queue, worker, scheduler core | M | 1.2 |
| 2.2 | Field types: single / multi choice, email, phone, URL, user | L | 1.6 |
| 2.3 | Relations: link one, link many, n:m | L | 1.6, 1.8 |
| 2.4 | Expression builder, filter / sort / group, saved views, columns, footer aggregates | L | 1.8 |
| 2.5 | Members, invitations, custom roles, app / table / field permissions, RLS compiler | L | 2.4 |
| 2.6 | Blob store, file field, attachments, thumbnails | M | 2.1 |
| 2.7 | Search, workspace history | M | 1.10 |
| 2.8 | Import / export: CSV, XLSX, JSON | L | 2.1, 2.2, 2.3 |
| 2.9 | REST records API, API keys, OpenAPI | M | 2.5 |
| 2.10 | Form layout designer v1 | L | 1.9, 2.3 |
| 2.11 | Bulk edit, duplicate, dependency inspection | M | 2.4 |
| 2.12 | Backup / restore, nightly schedule, pre-migration backup | M | 2.1, 2.6 |
| 2.13 | Reference app as installable sample | S | 2.3, 2.10 |
| 2.14 | End-to-end tests, parity register, docs | M | all |
| 2.15 | Release packaging 0.1 | S | all |

## Task breakdown

**2.1 Jobs**
- `meta.job`: kind, payload, state, attempts, run-at, idempotency key, workspace.
- Enqueue inside the caller's transaction; claim with `FOR UPDATE SKIP LOCKED`; wake by `NOTIFY`.
- Retry with backoff, dead state, per-workspace concurrency limit.
- Cron-style schedule entries; `no50kyear worker` subcommand.
- Minimal job list page for admins (state, error, retry).

**2.2 Field types**
- Choice options table with label per language, colour, order; option editor in the field settings panel.
- Multi choice as `int[]` with GIN; filter operators "contains any / all".
- Email / phone / URL with validation and clickable display.
- User field with picker limited to workspace members.
- Per-type cell editor and form control.

**2.3 Relations**
- Link one: FK column, ON DELETE setting, record picker with search, display field per target table.
- Link many: reverse side shown as embedded grid; n:m through generated junction table.
- Creating a relation from either side creates both catalog entries.
- Navigation from a linked value to the target record; embedded form option for link one.

**2.4 Views**
- AST v1 builder UI: field → operator → value, nested groups with and / or.
- Sort by several columns; group by one or more fields with collapsible groups loaded lazily.
- Column show / hide / reorder / resize persisted in the view.
- Footer aggregates per column (count, sum, avg, min, max) with `GROUPING SETS`.
- Several saved views per table; view state in the URL while unsaved.
- Only workspace admins create and change saved views.

**2.5 Permissions**
- Invitations by link (mail if SMTP is configured, otherwise the link is shown to the admin); pending state.
- Custom roles at organization level; assignment per workspace.
- App: "allow access to" roles, hide from home.
- Table: role lists for read / edit / create / delete; conditions via the AST builder; compiled to RLS policies on save, with the generated predicate shown.
- Field: readable-by and writable-by role lists; projection filter in `no50kyear-query`; write rejection in the record service.
- `EXPLAIN` warning when a condition forces a sequential scan.
- Permission matrix tests: role × rule × access path.

**2.6 Files**
- `object_store` backends: filesystem and S3.
- Upload with size / type limits and content sniffing; SHA-256; streaming download with permission check.
- File field (single / multiple); attachments tab per record when enabled for the table.
- Thumbnail job for images; orphan cleanup job.

**2.7 Search and history**
- Table search box (trigram + full text); workspace-wide search over readable tables.
- Workspace history page with filters by table, user, time.

**2.8 Import / export**
- Upload → staging table by `COPY` → column mapping with type inference → dry-run report (new, changed, rejected rows with reasons) → apply as one transaction.
- Modes: append, update, upsert on a unique field; relation matching by a chosen display or unique field.
- Number and date format options (German / US).
- Export of the current view as CSV, XLSX, JSON; large exports as jobs.

**2.9 REST**
- Paths and semantics as in generic Low Code Database 4: list (fields, filter, sort, limit, offset), create, patch with `_expected` / `override`, delete, single get, `changes?since=`, `upsert`, `import/csv`.
- Workspace API keys: create, show once, revoke; stored hashed; key acts with a role.
- OpenAPI document generated per workspace from the catalog.
- Rate limit, request ids, error shape `{error: {message}}`.

**2.10 Form designer v1**
- Layout tree: tabs → sections with 1–4 columns → fields, headings, separators, embedded link-many grids.
- Editing in builder mode on the form itself; each change is one PATCH on the layout JSON.
- Per field: label override, width, read-only.

**2.11 Record operations**
- Bulk edit of all records in the current view; multi-select delete.
- Duplicate record (with or without link-many children — setting).
- Before deleting a table or field: list of views, forms, rules and relations that reference it.

**2.12 Backup**
- `no50kyear backup <workspace>`: schema dump, catalog rows, blob manifest and blobs into one archive.
- `no50kyear restore`: as new workspace (id remapping) or replace existing (temp schema, swap).
- Nightly job with retention setting; automatic backup before `no50kyear migrate`.

**2.13 Reference app**
- Inventory: items, categories, storage locations, stock movements, suppliers, purchase orders, order lines; sample data in both languages.
- Stored as a bundle the installer can load; also the fixture for end-to-end tests.

**2.14 Quality**
- Browser tests for: install to first record, build a table with relation, filter and group, permission denial, import, backup and restore.
- `parity.csv` seeded from `FINAL-project.md` §3 with doc URLs.
- User guide (German, English) for 0.1; operator guide for install, upgrade, backup.

**2.15 Packaging**
- Signed tarballs for four targets, `.deb`, container image, Windows and macOS archives with service scripts; changelog; upgrade test from the step 1 milestone.

## Exit criteria (0.1)

- Inventory is built from an empty instance without code, including relations, views and form layouts.
- A restricted user cannot reach hidden rows or fields through HTML, fragments, REST, export or file URLs.
- An import of 100 k rows with relation matching completes as a job with a usable error report.
- Backup restores into a clean instance on another machine.
- All platform packages install and pass the smoke test.

## Not in this release

SSE, kanban, calendar, rich text, location, spreadsheet grid, print layouts (all 0.2); bookmarks, comments, buttons, pages (step 5).
