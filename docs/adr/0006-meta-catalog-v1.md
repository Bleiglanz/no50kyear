# ADR 6 — `meta` catalog v1

Status: **accepted and frozen** by the maintainer on 2026-11-21. The schema is `migrations/0001_meta_v1.sql` (draft until package 1.2 adopts it). Checked in `spikes/adr6/` against PostgreSQL 18: the migration applies, and 77 scripted checks on roles, isolation and constraints pass (`spikes/adr6/out.log`).

## Context

Step 0 freezes the catalog that every later package reads. It has to carry the decisions of ADR 1 (stored physical names, structure-change log and follow-ups), ADR 2 (session validation in the database, three roles, policy inputs) and ADR 3 (conditions as versioned JSON), and the needs of steps 1 and 2. S7 (generic Low Code Database reconnaissance) is postponed, so nothing here is shaped by generic Low Code Database ids.

## Decisions

### 1. What "frozen" means

Table and column names and their meaning in v1 do not change. Later migrations add tables, columns, allowed values of a `CHECK` list and indexes. Anything else needs a new ADR.

### 2. Tables (26)

| Group | Tables | Written by |
|---|---|---|
| Instance | `schema_migration`, `setting` | owner |
| People | `organization`, `usr`, `organization_member`, `workspace`, `role`, `membership`, `role_assignment`, `invitation`, `session` | `no50kyear_auth` (workspace and organization rows: owner) |
| Structure | `app`, `tbl`, `field`, `relation`, `choice_option`, `permission_rule`, `translation`, `structure_migration`, `structure_followup` | owner, inside a structure change |
| Definitions | `view`, `form_layout` | `no50kyear_app`, workspace admins only |
| Operations | `job`, `job_schedule`, `document`, `audit_log` | `no50kyear_app` appends; workers (owner) update |

Not in v1, added by the package that needs them: `page`, `component`, `print_layout`, `automation`, `js_module`, `connection`, `sync_config`, `bookmark`, `comment`, `notification`. `api_key` from the list in `FINAL-project.md` §5.3 is not a table (decision 6). Record history lives in each workspace schema, not in `meta`.

### 3. Keys and names

- Catalog objects: `bigint` identity. Choice options: `integer` identity, because user columns store them as `int` / `int[]`.
- Users: `uuid`, generated as UUID v7 (`uuidv7()`, PostgreSQL 18). This settles the point ADR 1 left open.
- The user table is `meta.usr`; `user` is a reserved word. `FINAL-project.md` and the step files say `meta.user`.
- `internal_name` (domain: lower-case letters, digits, underscore; starts with a letter; at most 63 characters) is what readable views, REST paths and expressions use. The display `name` is free text and changes without consequence. Changing an internal name is a structure change that rewrites the expressions naming it.
- Physical names are stored (`tbl.physical_name`, `field.physical_column`, `workspace.schema_name`, `relation.junction_name`) and constrained to `t_<n>`, `f_<n>`, `ws_<n>`, with the `_trash_` prefix for trashed objects. The numbers come from `meta.phys_seq`.

### 4. Workspace integrity inside the catalog

Every structure and definition row carries `workspace_id`, and references between them are composite (`(workspace_id, tbl_id)` → `tbl (workspace_id, id)`). A field cannot belong to a table of another workspace, a link cannot target one, a view cannot show one. Deleting a workspace row removes its catalog by cascade.

### 5. Relations

- `relation` has a kind (`one`, `many_to_many`) and the delete behaviour. Both ends are `field` rows with `relation_id`, `relation_side` (`a` / `b`) and `target_tbl_id`.
- Kind `one`: side `a` is the `link_one` field with the foreign-key column; side `b` is a `link_many` field without a column.
- Kind `many_to_many`: both sides are `link_many`; `relation.junction_name` names the junction table (columns `a_id`, `b_id`).
- `any_linking` of ADR 3 addresses a link-many through the table and link-one field (or junction) behind it.

### 6. Users, tokens, roles

- `usr.kind`: `person`, `api_key`, `public_link`, `system`. Non-person principals exist so that `created_by` and the session functions always have a user.
- **`session` holds every token**: browser sessions, API keys, internal job sessions, public links. Only the SHA-256 is stored. API keys, jobs and public links are bound to one workspace (`session.workspace_id`); the session functions honour that even if the principal is a member elsewhere. There is no separate `api_key` table.
- Two expiries: `expires_at` (idle, moved forward by the auth role) and `absolute_expires_at`.
- Role tokens: the base role of the membership (`admin`, `editor`, `viewer`; `none` means no access) plus `r<id>` for each custom role assigned in that workspace. Custom roles belong to the organization.

### 7. Session functions

`ctx_user()`, `ctx_roles(ws)`, `ctx_workspaces()`, `ctx_admin_workspaces()`, `ctx_time_zone()`, `ctx_today()` as designed in ADR 2 §1, plus `workspace_members(ws)` for pickers. All return nothing for an unknown, expired or absolutely expired token, a disabled user, or a workspace the token is not bound to. `ctx_roles` also returns nothing for an archived workspace; the catalog of an archived workspace stays readable to its members.

### 8. Row-level security on the catalog itself

- Every table in `meta` has row-level security enabled and forced.
- `no50kyear_app` reads structure, definitions, jobs and file records of the session's workspaces: `workspace_id = ANY ((SELECT meta.ctx_workspaces()))`. This is the form ADR 2 left untested; it works and keeps one lookup per statement.
- `no50kyear_app` writes `view` and `form_layout` only in workspaces where the user is admin; it may insert jobs and file records for its own workspaces under its own user id, and append audit entries in its own name.
- `no50kyear_app` has no access to `usr`, `session`, `membership`, `role_assignment`, `invitation`, `organization_member` and cannot read `audit_log`.
- `no50kyear_auth` reads and writes the people tables and nothing of the structure.

### 9. Versioned JSON documents

- Columns: `view.def`, `form_layout.def`, `permission_rule.condition` / `after_condition`, `field.settings`, `tbl.settings`, `workspace.settings`.
- Every document is an object with an integer `"v"`; the database refuses one without it. Conditions are `{"v": 1, "expr": …}` as in ADR 3.
- Each kind of document has its own version counter and its own serde types in `no50kyear-core`.
- Reading: the code accepts the current version and upgrades older ones in memory. Writing: always the current version. `no50kyear migrate` rewrites all stored documents when a version is retired; a version is retired no earlier than one release after its successor.
- Unknown keys are an error on write and are ignored on read, so that a rollback to the previous release still reads documents written by the newer one in the cases where only keys were added.
- The content of `view.def` and `form_layout.def` is defined by packages 1.8, 1.9, 2.4 and 2.10; v1 of the catalog fixes only the envelope.

### 10. Other choices

- `field.type` is a `CHECK` list of the types of steps 1–3; new types extend it.
- `field.state = 'pending'` marks the new column of a running type change; it may share the internal name of the field it replaces.
- `permission_rule`: one row per table and action with the role list and an optional condition; no row means admins only. `after_condition` (edit only) is the optional "must also hold after the change" of plan amendment 4.
- `translation` holds per-language labels of builder-defined objects. Decided 2026-11-21 (Q48): app, table, field, view, form-layout and choice-option names are all translatable, with the main name as fallback; details in ADR 8.
- `job` is the transactional outbox of 2.1; the idempotency key is unique per workspace and kind.
- `document` is one row per stored file; a field for several files holds their ids in an array column (ADR 11, which replaced "multi-file fields use a junction table in the workspace schema" on 2026-11-23).
- `audit_log` records security-relevant events outside record history.
- `workspace.structure_rev` is bumped by every structure change; caches compare it after a `NOTIFY`.

## Consequences

- `no50kyear init` must create the three roles before the first migration runs; the migration contains the grants.
- Restoring a workspace into another instance has to remap choice-option ids, document ids and custom-role ids, and match users by e-mail (unknown users become disabled placeholders). This answers Q8 in principle; it is not built or tested.
- The plan's "key acts with a role" for API keys becomes: a key is a principal with a membership in one workspace.
- Package 1.3 writes sessions through the auth pool; the request extractor sets only `no50kyear.session`.

## Open

- Whether `ctx_workspaces()` and the role lookup should be merged into one function per statement if profiles show the lookups (ADR 2 measured 7–11 µs each).
- Partitioning or pruning of `job`, `audit_log` and `session`.
- Encryption of secrets at rest (`connection`, later) and where TOTP secrets go (not in v1).
- generic Low Code Database ids (S7): if the importer needs original ids, that is an added column or mapping table.
