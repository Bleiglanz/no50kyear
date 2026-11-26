# No50kyear implementation plan — step 0: spikes and decision records

> Based on `FINAL-project.md` and the answered questionnaire (groups A–J), 2026-11-20.
> Sizes are relative (S < M < L < XL). No calendar estimates.

## Overview of all steps

| Step | Content | Release |
|---|---|---|
| [[implementation-plan-step0]] | Spikes, decision records, frozen v1 schemas | — |
| [[implementation-plan-step1]] | Foundation: catalog, auth, DDL engine, records, grid, installer, three platforms | internal |
| [[implementation-plan-step2]] | MVP core: field types, relations, views, permissions, import, REST, form designer | **0.1** |
| [[implementation-plan-step3]] | MVP additions: SSE, kanban, calendar, rich text, location, grid upgrade, print layouts / PDF | **0.2** |
| [[implementation-plan-step4]] | generic Low Code Database importer (generic Low Code Database 3 and 4; structure, data, attachments) | **0.3** |
| [[implementation-plan-step5]] | Views, pages, browser scripting, collaboration, public view links, AI | **0.4** |
| [[implementation-plan-step6]] | Server logic: rules, automations, optional QuickJS, webhooks, mail, structure API | **0.5** |
| [[implementation-plan-step7]] | Rich features: gantt, map, custom components, documents, templates, designers | 0.6–0.9 |
| [[implementation-plan-step8]] | Connectors and synced tables, SSO, load and security hardening, parity audit | **1.0** |

Changes against `FINAL-project.md` §12, caused by the answers:
- Phase 2 is split into 0.1 (core) and 0.2 (additions) — J14.
- Print layouts / PDF move from phase 4 into 0.2 — J1 (assumption: 0.2, not 0.1).
- SSE, kanban, calendar, rich text and location move into 0.2 — B7, F1, F2.
- A generic Low Code Database importer is inserted directly after the MVP — F5, J3.
- AI (all five capabilities) and read-only public view links move into step 5 — J7, J8.
- Windows and macOS are full server platforms from step 1 — J4.
- Dropped: stored JS logic fields (C4), email inbox (F7), public forms (J8), soft delete (B12), generic Low Code Database 3 extras (A1), quotas.

## Decision log (binding for all steps)

| Area | Decision |
|---|---|
| Product | generic Low Code Database 4 only as reference; self-hosted, few organizations per instance; organization → workspace → app; UI in German and English; MIT / Apache-2.0; solo developer |
| Scale targets | < 200 concurrent users, < 10 M rows per table, < 500 workspaces per instance, single node |
| Storage | PostgreSQL 18 minimum; schema per workspace; opaque physical names + readable views; `bigint` identity keys; `numeric` default; hard delete with restore from history; history unlimited and partitioned |
| Extensions | `pg_trgm`, `btree_gist` required; PostGIS optional |
| Permissions | RLS primary, service checks in addition; conditions as AST only |
| Server | One process, workers as tasks, `worker` subcommand; own job queue; maud templates |
| Logic | JSON expression AST (no text syntax); declarative logic fields and rollups; display-only browser JS; declarative rules + webhooks; QuickJS optional as cargo feature |
| Frontend | htmx; handwritten CSS, light and dark; no build step; vendored small libraries; charts as server SVG and JS library; no-JS operation is not a goal |
| Grid | Full spreadsheet behaviour wanted; scope and release decided by spike S3 |
| Installer | Tarball, `.deb`, container + compose; Linux x86_64 / aarch64, Windows, macOS fully supported; existing PostgreSQL for packages, bundled PostgreSQL in compose; interactive `no50kyear init`, environment bootstrap in the container only; reverse proxy for TLS; TOML + environment; explicit `migrate` with prior backup; nightly local backups; air-gapped capable; no telemetry; SMTP optional |
| PostgreSQL 18 | `init` offers to add the PGDG repository and install; `doctor` refuses older servers |
| Auth / API | Local password, invitation only; REST mirrors generic Low Code Database 4 |
| Reference app | Inventory: items, categories, storage locations, stock movements, suppliers, purchase orders, order lines |
| Process | End-to-end browser tests from 0.1; parity register; developer docs in English, user docs in both languages; one release per step |

## Goal of step 0

Remove the technical unknowns that would be expensive to discover later, and freeze the two schemas everything else depends on: the `meta` catalog v1 and the expression AST v1. All spike code is throwaway and lives in `spikes/`.

## Spikes

Order: S1 → S2 → S3 → S6 → S7. S5 runs before step 3, S4 before step 6.

### S1 — Catalog and DDL round trip (L)
Tasks:
- Minimal `meta` schema: workspace, tbl, field, structure_migration.
- Planner for: create table, add / alter / trash / drop column, add unique / index, add link (FK).
- Catalog rows and DDL in one transaction with `lock_timeout`; forced failure mid-way must roll back both.
- Roles `no50kyear_owner` / `no50kyear_app`; tables created with `ENABLE` + `FORCE ROW LEVEL SECURITY`.
- Readable view generation per table.
- Data generator: one table with 10 M rows; 500 schemas with 30 tables each.

Measure and record:
- Add nullable column, add column with default, type change, index build (`CONCURRENTLY`) on 10 M rows: duration and lock wait under concurrent reads and writes.
- Catalog load time and memory for 500 workspaces; lazy per-workspace loading.
- `pg_dump --schema` and restore-as-new for one workspace among 500.

Accept when: atomic rollback is proven; adding a nullable column does not block readers measurably; a type change has a documented expand / migrate / contract path; numbers are written down.

### S2 — Expression AST to RLS (L)
Tasks:
- AST v0 nodes: and / or / not, comparisons, in-list, is-empty, field reference, literal, current user, has-role, one-hop link traversal, date arithmetic (today ± n).
- SQL compiler to a predicate; policy generator for SELECT / INSERT / UPDATE / DELETE.
- Session context through `set_config(..., true)` per transaction on a pooled connection.
- Rules to test: owner (`created_by = current user`), role list, field value, one-hop relation (`EXISTS`), combination of all.
- Rust evaluator and JS evaluator for the same nodes; shared JSON test vectors.

Measure and record: keyset page of 50 rows on 10 M rows with and without each policy, with and without a supporting index; `count(*)` and a grouped aggregate under the policy.

Accept when: `no50kyear_app` cannot read or write outside the policy by any statement; with a supporting index the page query stays in the same order of magnitude as without the policy; the three evaluators agree on all vectors. If relation rules are too slow: record the fallback (denormalised helper column maintained by trigger).

### S3 — htmx grid (L)
Tasks:
- maud + htmx table over the 10 M-row table: keyset paging with a `revealed` sentinel, sort, one filter.
- Variant A: click-to-edit cell, Tab / Enter navigation, save on blur.
- Variant B: grid controller script: arrow-key navigation, range selection, copy as TSV, paste from LibreOffice / Excel as one batch PATCH, fill down, undo of the last batch.
- Optimistic concurrency with `rev`; conflict fragment.
- Test with 0 ms and 50 ms added latency.

Measure and record: perceived latency per cell save, script size, DOM size after long scrolling (row recycling needed?), paste of 500 cells.

Decision rule for D2 / J6:
- B is stable and stays a contained script without its own data model → full grid ships in 0.2.
- Otherwise → 0.1 and 0.2 ship variant A; the full grid becomes its own package in step 5.

### S6 — Installer and platforms (M)
Tasks:
- `no50kyear init` prototype on a clean Debian system: existing PostgreSQL 18, and "add PGDG repository and install".
- Role and database creation with a superuser connection; printed SQL without one.
- Container: bootstrap from environment variables; compose with PostgreSQL 18.
- Windows: run as a service, config and data paths, event log or file logging. macOS: launchd unit.
- CI matrix: build and smoke test on Linux x86_64 / aarch64, Windows, macOS; static Linux binary.
- Check that all assets embed and nothing is fetched at runtime (air-gapped).

Accept when: the same binary source produces a running service on all three systems, and the effort for Windows / macOS service integration is known.

### S7 — generic Low Code Database import reconnaissance (S, time-boxed)
Tasks:
- Obtain one generic Low Code Database 3 export / backup and read one generic Low Code Database 4 workspace through its REST API.
- List what is recoverable: tables, field types, relations, choice options, records, attachments, views, scripts.
- Draft the type mapping to No50kyear field types; note every generic Low Code Database type without a No50kyear equivalent in 0.2.

Accept when: a mapping table exists and any impact on the catalog v1 (for example original ids to keep) is known before the catalog is frozen. I have not verified the generic Low Code Database 3 archive format; this spike establishes it.

### S5 — Typst from layout JSON (M) — before step 3
Stock list and purchase order from the reference app: paginated line items, repeating header and footer, "page x of y", embedded image, German and English number / date formats, fonts embedded for air-gapped use.

### S4 — QuickJS host (M) — before step 6
`nx.table().where()` bound to the record service inside one transaction; CPU-time and memory limits; async bridging; behaviour on timeout mid-transaction.

## Decision records to write (`docs/adr/`)

1. Tenancy, naming, keys, roles (from S1).
2. Permission model and RLS compilation, fallback for relation rules (S2).
3. Expression AST v1: node list, JSON shape, versioning, conformance vectors (S2).
4. Grid scope for 0.1 / 0.2 (S3).
5. Installer flows per platform, PostgreSQL 18 provisioning (S6).
6. `meta` catalog v1: tables, JSONB definition types and their versioning.
7. URL scheme for pages, fragments, `/_nx/*` and REST.
8. i18n: message catalogue format, language selection, translatable labels of user-defined objects (yes / no).
9. Error and validation message format shared by HTML and REST.
10. Licensing: dual MIT / Apache-2.0 headers, dependency licence check in CI.

## Deliverables

- `spikes/s1 … s7` with a short result note each (numbers included).
- ADRs 1–10.
- `meta` schema v1 as SQL migration draft; AST v1 as JSON schema plus test vectors.
- Repository skeleton with CI on the four targets.

## Exit criteria

- S1, S2, S3, S6 accepted; S7 mapping table written.
- ADRs 1–7 written; 8–10 at least drafted.
- Grid decision (J6) made and entered in steps 2, 3 and 5.

## Risks

| Risk | Reaction |
|---|---|
| RLS with relation rules too slow at 10 M rows | Helper columns; restrict relation depth to one hop in v1 |
| Full grid needs a real client-side model | Ship click-to-edit; revisit as isolated island in step 5 |
| Windows / macOS service work larger than expected | Keep them supported for `serve` in the foreground first; service integration as a follow-up package in step 2 |
| generic Low Code Database 3 format not readable without generic Low Code Database | Restrict the importer to what the generic Low Code Database API and CSV exports provide |
