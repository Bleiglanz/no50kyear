# No50kyear implementation plan — step 1: foundation

> Previous: [[implementation-plan-step0]] · Next: [[implementation-plan-step2]] · Release: internal milestone

## Goal

A running instance on all supported platforms in which an administrator can create an organization, workspace, app and table with scalar fields, and enter and edit records in a grid and a form. Every later step builds on these services without restructuring them.

## Inputs

ADRs 1–10 from step 0, `meta` schema v1, AST v1.

## Work packages

| ID | Package | Size | Depends on |
|---|---|---|---|
| 1.1 | Cargo workspace, CI, config, logging, error types | S | — |
| 1.2 | `meta` migrations, catalog types, cache, invalidation | M | 1.1 |
| 1.3 | Users, sessions, CSRF, login | M | 1.1 |
| 1.4 | i18n infrastructure (German, English) | S | 1.1 |
| 1.5 | Organization / workspace / app management, shell and navigation, base CSS | M | 1.2, 1.3, 1.4 |
| 1.6 | DDL engine v1 | L | 1.2 |
| 1.7 | Record service v1 | M | 1.6 |
| 1.8 | Table view v1 | L | 1.7 |
| 1.9 | Form side panel (auto layout) | M | 1.7 |
| 1.10 | History | M | 1.7 |
| 1.11 | Installer v1 and service integration on three platforms | L | 1.2 |
| 1.12 | Test harness | M | 1.7 |

## Task breakdown

**1.1 Workspace**
- Crates as in `FINAL-project.md` §4.1; binary `no50kyear` with clap subcommands (stubs).
- Config: TOML file, environment overrides, validation with clear messages.
- `tracing` to stdout / journald; request id, workspace and actor in every span.
- CI: fmt, clippy, tests against PostgreSQL 18, licence check, build matrix (Linux x86_64 / aarch64 static, Windows, macOS).
- Embedded assets (htmx, CSS) via `rust-embed`; cache headers with content hashes.

**1.2 Catalog**
- Migrations for `meta` v1; migration runner used by `no50kyear migrate`; `serve` refuses to start on pending migrations.
- Typed catalog structs; JSONB definitions with version tag.
- Per-workspace lazy cache; `LISTEN` on a dedicated connection; invalidation on `NOTIFY`.
- Database roles: migrations run as `no50kyear_owner`, pool connects as `no50kyear_app`.

**1.3 Auth**
- `meta.user`, argon2id, login / logout, session table, rotation on login, idle and absolute timeout.
- CSRF token middleware for all unsafe methods; htmx sends it via `hx-headers`.
- Rate limit on login.
- `no50kyear admin create-user`, `reset-password`.
- Request extractor that yields the authenticated principal and opens a transaction with `set_config` for user and roles.

**1.4 i18n**
- Message catalogues for `de` and `en`; language from profile, then `Accept-Language`.
- Locale-aware number and date formatting helpers used by all templates.
- CI check: every key exists in both languages.

**1.5 Structure management**
- CRUD for organization, workspace, app with label, internal name, icon, colour.
- Workspace creation creates the schema `ws_<id>` and its history table.
- Layout: main navigation, app navigation, content area, right-hand settings panel slot; light and dark theme.
- Full page vs fragment rendering through one helper.
- Baseline workspace roles Admin / Editor / Viewer / None stored and checked in services (rules and RLS conditions come in step 2).

**1.6 DDL engine v1**
- Operations: create / rename (metadata only) / delete table; add / rename / change / trash / purge field for text, multi-line, number, yes/no, date, time, date-time.
- Settings: required, unique, indexed, default.
- Plan → classify (instant / rewrite / destructive) → confirm → apply in one transaction → migration log → cache invalidation.
- Index builds as follow-up statements outside the transaction.
- System columns and `search` vector on every table; readable view regenerated.
- RLS enabled and forced on creation with a baseline policy from the workspace role.

**1.7 Record service v1**
- Create, read (single, keyset page), update with `rev`, delete.
- Validation: type, required, unique violation mapped to a field message.
- All SQL through `no50kyear-query` from catalog lookups.
- Typed result model consumed by templates and later by REST.

**1.8 Table view v1**
- Route `/a/{app}/t/{table}/v/{view}`; default view created with the table.
- Keyset paging with sentinel row; sort by one column; one simple filter.
- Click-to-edit cells, Tab / Enter, save on blur, conflict fragment on stale `rev`.
- "+ New column" calling the DDL engine; column header menu (rename, delete).
- Add row, delete row.

**1.9 Form side panel**
- Fields in catalog order; save per field or per form (decide in the first implementation and keep it consistent with the grid).
- Validation errors rendered in place; panel has its own URL.

**1.10 History**
- Generic trigger function; monthly partitions created ahead by a maintenance task.
- History tab in the form panel: who, when, field diffs.
- Restore a previous value of a field.

**1.11 Installer v1**
- `no50kyear init`: PostgreSQL check (version 18, extensions), optional PGDG setup on Debian / Ubuntu, database and roles, config file, secrets, key file, migrations, first organization / workspace / admin.
- `no50kyear doctor`: connectivity, privileges, RLS forced on all user tables, pending migrations, disk space.
- Linux: `.deb` with hardened systemd unit; tarball.
- Windows: service registration, paths under `ProgramData`; macOS: launchd unit.
- Container image with environment bootstrap; compose file with PostgreSQL 18.

**1.12 Test harness**
- Fresh database per test (template database for speed).
- Fixtures: two organizations, three workspaces, users in every baseline role.
- Isolation tests: every service call attempted across workspaces must fail.
- Fragment tests: handler → HTML → assertions on structure.

## Exit criteria

- Clean machine on each platform: install → `init` → log in → create app and table → add fields → enter records.
- Structure change with forced failure leaves catalog and database consistent.
- Isolation suite green; CI green on all four targets.
- First two tables of the reference app (categories, items with scalar fields) exist.

## Not in this step

Relations, choices, files, saved views, grouping, permission rules, import, REST, jobs, SSE.
