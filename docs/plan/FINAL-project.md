# No50kyear — final project description

> **Status:** consolidated concept v1, 2026-11-20. Supersedes `project.md`, `LLM2-project.md`, `LLM3-project.md`.
> **Reference product:** generic Low Code Database 4, public documentation as of November 2026.
> **Nature:** concept + plan. Items tagged **[→ A1]** etc. are defaults that depend on an answer in the questionnaire (§14).

Origin of the main parts: storage, permission and scripting design from `project.md`; scope breadth, security baseline, test strategy, parity register and definition of done from `LLM2`; htmx interaction patterns and form designer from `LLM3`. Dropped: unverified performance figures, "1:1 parity" claims, the Go job queue listed as a Rust crate, JS-evaluated permission rules.

---

## 1. Goal and fixed constraints

A self-hostable relational low-code platform covering the generic Low Code Database 4 feature set: users define tables, fields, relations, views, forms, pages, print layouts and logic; teams work on shared data under role and record-level permissions.

| Area | Constraint |
|---|---|
| Storage | PostgreSQL is the only durable store and the source of truth |
| Server | Rust, one binary |
| UI | Server-rendered HTML. htmx only for dynamic content. No SPA, no client router, no client-side data store |
| Scripting | JavaScript is the only language builders write. No proprietary script language, no text formula syntax |
| Deployment | Self-hosted first: one binary + one PostgreSQL |

## 2. Principles

1. Every screen is a URL; every dynamic part is a fragment with its own URL.
2. State lives in PostgreSQL or in the URL, never in browser memory.
3. HTML routes, htmx fragments and REST call the same Rust services and the same authorization path.
4. Authorization is enforced where the data is (row-level security), not where it is displayed.
5. Declarative first (builder UI → JSON), JavaScript as the escape hatch.
6. User data stays in ordinary PostgreSQL tables that psql and BI tools can read.
7. Structure changes are recorded migrations: inspectable, reversible where possible, never silently destructive.
8. No feature is "done" without permission tests through every access path (HTML, fragment, REST, export, file URL).

## 3. Scope and priority tiers

Tiers: **MVP** = phases 1–2, **V1** = phases 3–4, **V2** = phases 5–6, **OPT** = only if decided in §14. This table is the seed of the parity register (§11.3).

| Area | Feature | Tier |
|---|---|---|
| Tenancy | Organization → workspace → app; label + stable internal name on every object | MVP |
| | Members, invitations, workspace roles Admin / Editor / Viewer / None | MVP |
| | Org-level custom roles used in app / table / field permissions | MVP |
| | App settings: icon, colour, allowed roles, hide from home, hide navigation | MVP |
| | Branding (logo, colours) | V2 |
| | Templates: gallery, org-published templates, app bundle export/import | V2 |
| | Quotas / usage screen | OPT |
| Data model | Tables, schema editor, navigation order, hide from navigation | MVP |
| | Fields: text, multi-line, number, yes/no, date, time, date-time, single/multi choice, email, phone, URL, user, file | MVP |
| | Fields: appointment, duration, rich text, colour, icon, signature, location, dynamic (multi-)choice | V1 |
| | Relations: link one, link many, n:m, embedded form for link-one | MVP |
| | Field settings: required, unique, indexed, default, display, per-role permission, visibility condition | MVP |
| | Logic fields (declarative, rollups) | V1 |
| | Logic fields (JS, stored) | V1 **[→ C1]** |
| | Dependency inspection before destructive changes; structure migration log | MVP |
| | Data-model graph editor | V2 |
| | generic Low Code Database 3 extras: composition subtables, barcode, auto-number formats | OPT **[→ A1]** |
| Records | Create, read, update, delete, duplicate; inline edit; form side panel; optimistic locking | MVP |
| | Bulk edit, multi-select actions | MVP |
| | Attachments per record | MVP |
| | History per record and per workspace; restore prior values | MVP |
| | Search (table and workspace), bookmarks | MVP |
| | Comments, mentions, notifications (beyond generic Low Code Database 4 docs) | V1 |
| Views | Table view: filter, sort, group, columns, footer aggregates; saved views | MVP |
| | Conditional formatting, view-local logic columns | V1 |
| | Kanban, calendar, gallery, chart, pivot | V1 |
| | Gantt, map | V2 |
| | View sharing by link | V2 |
| Forms | Auto-generated form; layout designer with sections, columns, tabs, embedded link-many grids | MVP |
| | Visibility / editability conditions, role-specific layouts | V1 |
| Pages | Canvas + components: text, button, table, metric card, charts, container, tabs, accordion, input | V1 |
| | Kanban / calendar / gantt / map components | V1–V2 (follow their views) |
| | Custom component | V2 |
| Logic | Buttons, app "on open", global functions (browser JS) | V1 |
| | Record automations on create / update / delete | V1 **[→ C1, C5]** |
| | Scheduled jobs, inbound and outbound webhooks | V1 |
| Documents | Print layouts, PDF for one record or a whole view | V1 |
| | Workspace documents area | V2 |
| Import/export | CSV, XLSX, JSON; staging, mapping, dry run, append / update / upsert | MVP |
| | Synced tables, connectors | V2 |
| | Importer for generic Low Code Database exports (structure + data, no logic) | OPT |
| Integration | REST records API, API keys, OpenAPI | MVP |
| | Structure API (apps, tables, fields) | V1 |
| | Outbound mail from logic | V1 |
| | Email inbox, linking mails to records | V2 **[→ F7]** |
| AI | Structure proposals, natural-language filter, script drafting, MCP server | OPT **[→ F8]** |
| Operations | Installer, `doctor`, migrations, backup/restore CLI | MVP |
| | TOTP, session management UI, metrics endpoint | V1 |
| | OIDC SSO, backup UI | V2 |

Non-goals: native mobile/desktop apps, offline sync, billing, compatibility with generic Low Code Database Script.

## 4. Architecture

```
browser ── HTML + htmx ──► axum ──► services ──► PostgreSQL
   ▲   SSE (fragments)      │          │
   └────────────────────────┘          ├─► job workers (tokio, same binary)
                                       ├─► JS runtime pool (optional)  [→ C1]
                                       └─► blob store (filesystem / S3)
```

- One binary `no50kyear` with subcommands `serve`, `worker`, `init`, `doctor`, `migrate`, `backup`, `restore`, `admin`.
- Stateless web tier. Sessions, jobs and caches are tables. LISTEN/NOTIFY is the only bus (dedicated connection; payloads carry ids only, since the payload limit is 8000 bytes).
- Static assets (htmx, CSS, JS islands) are embedded in the binary; no CDN.

### 4.1 Cargo workspace

```
no50kyear/
  crates/
    no50kyear-core      domain types, expression AST, validation; no I/O
    no50kyear-catalog   meta schema, in-process cache, invalidation
    no50kyear-ddl       planner: catalog change -> DDL statements
    no50kyear-query     AST -> SQL (sea-query), RLS policy generation
    no50kyear-records   record service: CRUD, rev, history, automation hooks
    no50kyear-auth      users, sessions, roles, API keys
    no50kyear-jobs      queue (FOR UPDATE SKIP LOCKED), scheduler
    no50kyear-files     blob store, thumbnails
    no50kyear-script    QuickJS host + nx bindings (cargo feature)
    no50kyear-pdf       layout JSON -> Typst -> PDF
    no50kyear-web       axum HTML routes, templates, SSE
    no50kyear-api       REST
    no50kyear-cli       the binary
  assets/  migrations/  tests/
```

Rules: `no50kyear-web` and `no50kyear-api` contain no business logic; services never return HTML; only `no50kyear-ddl` and `no50kyear-query` build SQL for user tables, and only from catalog lookups (no identifier ever comes from request input).

### 4.2 Crate candidates

axum, tokio, tower, sqlx (static catalog queries), sea-query (dynamic SQL), maud **[→ B5]**, tower-sessions, argon2, totp-rs, openidconnect, lettre, object_store, calamine, rust_xlsxwriter, csv, typst + typst-pdf, lopdf, image, ammonia, utoipa, rquickjs, rust-embed, tracing, clap. Job queue: own implementation (small, and the transactional-outbox requirement is specific) **[→ B8]**. Versions are pinned when the repository is created, not here.

## 5. PostgreSQL design

### 5.1 Tenancy and naming
- One PG schema per workspace: `ws_<id>` **[→ B1]**. Catalog in schema `meta`.
- One real table per user table, one real column per field. Physical names are opaque and immutable (`t_17`, `f_203`); renames are metadata-only **[→ B2]**.
- For humans and BI tools: generated views `ws_<id>_v.<internal_name>` with readable column names, regenerated on structure change.
- System columns on every table: `id bigint generated always as identity` **[→ B3]**, `created_at`, `created_by`, `updated_at`, `updated_by`, `rev bigint`, `search tsvector`.

### 5.2 Database roles
| Role | Use |
|---|---|
| `no50kyear_owner` | Owns schemas and tables; runs DDL and migrations only |
| `no50kyear_app` | All request traffic; not an owner, therefore subject to RLS |
| `no50kyear_ro_<ws>` | Optional read-only login for BI on the readable views **[→ B14]** |

Tables are created with `ENABLE` and `FORCE ROW LEVEL SECURITY`. Per transaction the app calls `set_config('no50kyear.user_id', $1, true)` and `set_config('no50kyear.roles', $2, true)`; policies read these. Transaction-scoped settings keep this compatible with transaction pooling.

### 5.3 Catalog
`organization, workspace, app, tbl, field, choice_option, relation, view, form_layout, page, component, print_layout, role, role_assignment, permission_rule, automation, js_module, api_key, connection, sync_config, structure_migration, document, bookmark, comment, notification, job, session, user`.

View, form, page, component and print-layout definitions are JSONB, deserialised into versioned serde types. The catalog is cached per process and invalidated via `NOTIFY`.

### 5.4 Structure changes (DDL engine)
1. Builder submits a catalog change (single or batch).
2. Permission and dependency check: which views, forms, pages, rules, scripts reference the object.
3. Planner emits DDL and classifies each step: instant / rewrite / destructive.
4. Destructive or rewriting steps require confirmation; dropped columns are renamed to `_trash_f_n` and purged later, never dropped immediately.
5. Catalog rows + DDL run in one transaction with `lock_timeout`; retry on timeout.
6. Indexes are built afterwards with `CREATE INDEX CONCURRENTLY` (cannot run inside the transaction).
7. `structure_migration` row records statements, actor, before/after catalog snapshot.
8. Dependent definitions are revalidated; readable views regenerated; cache invalidated.

### 5.5 Field type mapping
| Field | PostgreSQL |
|---|---|
| text, multi-line, email, phone, URL | `text`, format via CHECK |
| number | `numeric` **[→ B10]**; currency / percent are display formats, not types |
| yes/no | `boolean` |
| single choice | `int` FK → `meta.choice_option` |
| multi choice | `int[]` with GIN |
| dynamic choice | `bigint` FK to target table + saved filter for the option set |
| date / time / date-time | `date` / `time` / `timestamptz` |
| appointment | `tstzrange` with GiST (overlap queries; exclusion constraints need `btree_gist`) |
| duration | `interval` |
| location | `geography(Point)` with PostGIS, else lat/lon `double precision` + address `text` **[→ B9]** |
| rich text | sanitised HTML in `text` **[→ B11]** |
| colour, icon | `text` |
| signature, file | FK → `meta.document`; multiple files via junction table |
| user | `uuid` FK → `meta.user` |
| link one | `bigint` FK with configurable ON DELETE |
| link many | reverse side of a link-one, or junction table for n:m |
| logic | see §6.2 |

### 5.6 Permissions
- Baseline from the workspace role; app access by role list.
- Table rules: role lists plus conditions ("can read / edit / create / delete if"). Conditions are expression ASTs compiled to SQL and installed as RLS policies (`USING` for read, `WITH CHECK` for create, separate UPDATE and DELETE policies). Workspace admins pass via a role check in the policy.
- Field permissions: the query builder omits unreadable columns; writes to non-writable columns are rejected in the record service.
- Consequence: grid, pivot, export, REST, PDF and server scripts cannot leak rows, because none of them can bypass the policy.
- The builder shows the generated predicate and an `EXPLAIN` warning when a rule forces a sequential scan.

### 5.7 History, search, jobs, backup
- **History:** generic AFTER trigger on history-enabled tables writes `(seq, tbl, rec_id, op, at, by, diff jsonb)` to `ws_<id>.history`, partitioned by month. Feeds the record history tab, workspace history, REST `changes?since=`, restore, and SSE.
- **Search:** generated `tsvector` plus `pg_trgm` index per table; workspace search is a UNION over tables, filtered by RLS automatically.
- **Jobs:** transactional outbox table `meta.job`; workers claim with `FOR UPDATE SKIP LOCKED`; retry with backoff, dead-letter state, idempotency key. Cron expressions on scheduled entries.
- **Backup:** `pg_dump --schema=ws_<id>` + catalog rows + blob manifest into one archive. Restore as new workspace (id remapping) or replace existing (restore to temp schema, swap by rename). Instance-level WAL archiving is documented, not implemented by No50kyear.

## 6. Logic and scripting

### 6.1 Expression AST (not a language)
Filters, visibility conditions, conditional formatting, permission conditions and simple formulas are built in a point-and-click builder and stored as JSON. There is no text syntax and no parser. Three evaluators share one conformance test suite:
- SQL compiler (queries, RLS policies, generated columns),
- Rust evaluator (validation, server-side rules),
- small JS evaluator (instant show/hide in forms; the server re-checks on save).

### 6.2 Logic fields, cheapest tier first
1. Same-row deterministic expression → `GENERATED ALWAYS AS (…) STORED`.
2. Rollup over a relation (sum, count, min, max, first, concat) → subquery in the SELECT, or trigger-maintained column when it must be indexed.
3. JS logic field → computed on the server at write time, stored in a normal column, recomputed by a job when dependencies change **[→ C1]**.
4. Display-only JS → runs in the browser on rendered rows; not sortable or filterable.

### 6.3 Where JavaScript runs
| Hook | Browser | Server |
|---|---|---|
| Button, app "on open", UI behaviour, custom component | yes | — |
| Global functions (one ES module per app) | yes | yes, if server JS exists |
| Record automations, stored logic fields, scheduled jobs, webhook handlers | — | yes **[→ C1]** |

Without server JS, anything running in the browser can be bypassed and does not fire for REST or import writes. Therefore record automations are either server JS or declarative rules ("when <condition> then set field / create record / send mail / call webhook") **[→ C5]**. Recommended: declarative rules always, QuickJS (`rquickjs`) as an optional feature with CPU-time, memory and call-depth limits, no filesystem, network only through `nx.http` with an allowlist.

### 6.4 The `nx` API
Plain JS covers most of the generic Low Code Database function library (`Math`, `String`, `Intl`, `JSON`, `URL`). `nx` covers platform access only:

```js
const open = await nx.table("invoices").where({ status: "open" }).orderBy("-due").limit(50).all();
const rec  = await nx.record("invoices", 42);
await rec.update({ status: "paid" });
await nx.tx(async t => { /* server only: several writes, one transaction */ });

nx.ui.alert / dialog / toast / openRecord / openTable / openPage / openPrintLayout / refresh   // browser only
nx.files.attach / list / remove / share / url        nx.export.csv / xlsx / zip
nx.print.record / table                              nx.user.id / email / roles / hasRole()
nx.http()   nx.mail.send()   nx.connection(name).invoke()   nx.geo.*   nx.ai.*   nx.log()
```

- Browser `nx` is a thin client over `/_nx/*` JSON endpoints with the same session and RLS path as the HTML routes.
- A generated `nx.d.ts` (including table and field names from the catalog) gives completion and inline errors in the editor **[→ C6]**.
- Scripts are versioned in `meta.js_module`; drafts are separate from the published version.

### 6.5 Custom components
HTML template + CSS + ES module, registered as a custom element in a shadow root; receives `record`, declared props and `nx`. Untrusted code runs in `<iframe sandbox>` with a `postMessage` bridge to a reduced `nx` **[→ C7]**. Strict CSP with nonces throughout.

## 7. Frontend

### 7.1 htmx conventions
- Same handler serves full page (plain request) and fragment (`HX-Request`); `hx-boost` and `hx-push-url` keep history and deep links working.
- Validation errors come back as the form fragment with field messages and preserved input.
- `hx-swap-oob` for side effects (footer aggregates, counters, toasts) — sparingly.
- Every write carries the CSRF token and the record `rev`; a stale `rev` returns a 409 fragment showing both versions.
- Live updates: one SSE stream per tab; events carry ids, the affected row or component re-fetches itself.

| Interaction | Mechanism |
|---|---|
| Click cell to edit | `hx-get …/r/{id}/f/{field}/edit`, swap cell |
| Save cell | `hx-patch` on blur / Enter, swap cell, OOB footer |
| Next rows | sentinel row with `hx-trigger="revealed"`, keyset cursor |
| Filter / sort / group | `hx-get` on the view URL with query, `hx-push-url` |
| Open record | `hx-get …/r/{id}` into the side panel |
| Kanban drag | SortableJS `onEnd` → `htmx.ajax('PATCH', …)` |
| Form visibility | JS AST evaluator on input; no round trip |

### 7.2 Views
| View | Approach |
|---|---|
| Table | `<table>`, sticky header, `<tbody>` per group with lazy loading, aggregates via `GROUPING SETS` |
| Kanban | columns from GROUP BY; order column with fractional index |
| Calendar | server-rendered month / week grid from range-overlap query |
| Gallery | CSS grid, thumbnails from worker |
| Chart | server-rendered SVG **[→ D3]** |
| Pivot | `GROUP BY CUBE / ROLLUP`, HTML table with expand / collapse |
| Gantt | server-rendered SVG, JS island for drag / resize, dependency link table |
| Map | Leaflet or MapLibre island on a GeoJSON endpoint |

### 7.3 Form designer
- Layout tree: tabs → sections (1–4 columns, collapsible) → fields, headings, separators, spacers, buttons, embedded link-many grids.
- The designer is the form itself in builder mode: drag handles and a settings panel are extra fragments; each drop is one PATCH to the layout JSON.
- Per field: label override, width, read-only, visibility and editability condition (AST).
- Embedded grids: add child inline or in a nested panel; delete behaviour follows the relation's ON DELETE setting.

### 7.4 JavaScript islands (vanilla, vendored, no framework)
Grid controller (keyboard navigation, column resize / reorder, range paste) **[→ D2]**, page and print-layout canvas, data-model graph, rich text editor, signature pad, code editor, map, drag-and-drop. Each island persists per interaction; none holds authoritative state.

### 7.5 Builder mode
Same routes with a builder flag in the session. No separate admin application.

## 8. Feature notes

- **Pages:** 12-column CSS grid; each component row has position, parent, type and JSONB config; each component is a lazy fragment refreshing independently. Cross-component filtering through URL parameters and `hx-include`.
- **Print layouts:** layout JSON → Typst markup → PDF in-process **[→ F6]**. Flow area plus repeating header / footer, link-many as paginated tables with own columns, filter, sort and aggregates. Batch generation as a job; attachments appended with `lopdf`.
- **Import:** upload → staging table via `COPY` → mapping and type inference → dry-run diff with row-level errors → apply in one transaction (append / update / upsert on a unique field). Large imports run as jobs.
- **Export:** CSV, XLSX, JSON of the current view (filter, sort, visible columns, RLS respected).
- **REST API:** mirrors the generic Low Code Database 4 shape **[→ G4]**: `/api/v1/workspace/{ws}/modules/{app}/tables/{table}/records` with list (fields, filter, sort, limit, offset), create, patch (`_expected`, `override`), delete, single get, `changes?since=`, `upsert`, `import/csv`. Additions: keyset cursors, scoped keys, per-workspace OpenAPI, idempotency keys, signed webhooks with delivery log.
- **Files:** blob store abstraction (filesystem, S3); metadata and SHA-256 in PG; access check on every download; size and type limits; orphan cleanup job.
- **Email:** outbound via SMTP; inbox (IMAP / Microsoft Graph / Gmail), n:m links to records and an "Emails" tab on the record are V2.
- **Auth:** local accounts with argon2id, invitations, TOTP, server-side sessions with revocation; OIDC later. Public shares map to a synthetic read-only principal with its own RLS identity.
- **AI (optional, off by default):** bring-your-own provider. The model returns a change plan as JSON, validated against the catalog and applied through the normal DDL engine after review. Natural-language queries produce a filter AST, never SQL. An MCP server would expose the same services under the caller's identity.

## 9. Security baseline

- Tenant and user context derived on the server only; never from a client-supplied id or hidden field.
- CSRF tokens on all unsafe requests; `SameSite` cookies; session rotation on login.
- Output encoding by the template engine; rich text through `ammonia`; strict CSP.
- Upload validation, size limits, content-type sniffing, optional malware-scan hook.
- Outbound HTTP (scripts, webhooks, connectors): allowlist, private-range blocking, timeouts.
- Rate limiting on login, API and public shares.
- Secrets and connector credentials encrypted at rest with a key outside the database.
- Security event log (logins, role changes, key creation, exports, structure changes).
- No secrets in logs; diagnostics bundle redacts configuration.

## 10. Installer and operations

Defaults pending §14-E:

- **Artefacts:** static `x86_64` / `aarch64` Linux binary; `.deb` with systemd unit; container image with a compose file including PostgreSQL.
- **`no50kyear init`:** interactive or unattended (`--config answers.toml`).
  1. Check PostgreSQL version and required extensions (`pg_trgm`, `btree_gist`; optional PostGIS).
  2. With a superuser connection: create database, `no50kyear_owner`, `no50kyear_app`; otherwise print the SQL to run.
  3. Write `/etc/no50kyear/no50kyear.toml` (environment variables override), generate secrets and the encryption key file.
  4. Run migrations; create the first organization, workspace and admin.
  5. Install and enable the systemd unit; optionally seed a sample app.
- **`no50kyear doctor`:** connectivity, role privileges, RLS active on all user tables, extension versions, disk space, pending migrations, clock skew.
- **Upgrades:** `no50kyear migrate` is explicit; `serve` refuses to start on pending migrations. Optional automatic backup before migrating **[→ E8]**.
- **TLS:** reverse proxy documented for nginx and Caddy; built-in ACME optional **[→ E5]**.
- **Observability:** structured logs to stdout / journald; `/healthz` and `/readyz`; Prometheus metrics endpoint.
- **Account recovery without SMTP:** `no50kyear admin reset-password`.

## 11. Testing and quality

### 11.1 Test levels
- Unit: AST evaluators (shared conformance vectors), DDL planner, validation.
- Integration against real PostgreSQL: record service, generated SQL, RLS policies, migrations from every released catalog version.
- Permission matrix: role × table rule × field rule × access path, including negative cases.
- Tenant isolation: tests that actively try to cross workspaces.
- HTTP contract tests for REST; fragment tests for htmx routes; browser end-to-end for core journeys **[→ I2]**.
- Import / export round trips; backup → restore into a clean instance.
- Load: grid on 1 M rows, concurrent edits, RLS with complex conditions.

### 11.2 Reference application
The invoice management example from the generic Low Code Database quickstart (customers, invoices, line items, products) is rebuilt in every phase and is the standing acceptance test **[→ F4]**.

### 11.3 Parity register
`parity.csv` in the repository: generic Low Code Database feature, doc URL, No50kyear capability, tier, status (`not_started / designed / implemented / tested / verified`), known differences, test reference. A feature is not "implemented" because a similarly named screen exists.

### 11.4 Definition of done (per feature)
Works through HTML, fragment and REST where applicable; permission and isolation tests pass; covered by backup / restore; documented; register updated.

---

## 12. Implementation plan

Sizes are relative (S < M < L < XL), not calendar estimates. Order of magnitude: phases 0–2 are months of full-time work for one experienced developer; phases 3–6 together are a multiple of that. The MVP at the end of phase 2 is the first point where the system is useful.

```mermaid
flowchart LR
  P0[0 Spikes + decisions] --> P1[1 Foundation]
  P1 --> P2[2 Builder + daily use = MVP 0.1]
  P2 --> P3[3 Views + pages]
  P3 --> P4[4 Logic + documents = 0.5]
  P4 --> P5[5 Rich features]
  P5 --> P6[6 Integration + hardening = 1.0]
```

### Phase 0 — Spikes and decisions
Purpose: remove the six largest technical unknowns before any production code. Each spike is throwaway code plus a one-page decision record.

| ID | Spike | Question answered | Needs |
|---|---|---|---|
| S1 | Catalog + DDL round trip | Create / alter / drop tables from catalog changes in one transaction; lock behaviour on a 5 M-row table | B1, B2, B3 |
| S2 | AST → RLS | Compile read / write conditions to policies; measure overhead on 1 M rows with and without supporting indexes | B4, C3 |
| S3 | htmx grid | Inline edit, keyset paging, keyboard navigation on 100 k rows; is per-cell latency acceptable? | D2 |
| S4 | QuickJS host | `nx.table().where()` binding inside a DB transaction; CPU and memory limits; async bridging | C1 |
| S5 | Typst from JSON | Invoice with paginated line items, repeating header, "page x of y" | F6 |
| S6 | Installer | `init` on a clean VM against an existing and a fresh PostgreSQL | E1–E4 |

**Exit:** blocking questions in §14 answered; decision records written; S1–S3 demonstrably work (S4–S6 may be deferred to the phase that needs them).

### Phase 1 — Foundation
| ID | Work package | Size | Depends on |
|---|---|---|---|
| 1.1 | Workspace layout, CI, config loading, logging, error types | S | — |
| 1.2 | `meta` migrations, catalog types, cache + NOTIFY invalidation | M | 1.1 |
| 1.3 | Users, argon2, sessions, CSRF, login / logout | M | 1.1 |
| 1.4 | Organization / workspace / app CRUD, navigation shell, base CSS | M | 1.2, 1.3 |
| 1.5 | DDL engine: tables, scalar fields, migration log, trash columns | L | S1, 1.2 |
| 1.6 | Record service: CRUD, validation, `rev`, system columns | M | 1.5 |
| 1.7 | Table view: keyset paging, sort, simple filter, inline edit | L | S3, 1.6 |
| 1.8 | Auto-generated form side panel | M | 1.6 |
| 1.9 | History trigger, record history tab | M | 1.6 |
| 1.10 | Installer v1: `init`, `doctor`, `migrate`, systemd unit, package | M | S6 |
| 1.11 | Test harness: real PG per test, isolation and permission fixtures | M | 1.6 |

**Exit:** clean machine → install → create app, table and records in the browser; isolation suite green; reference app tables exist with scalar fields.

### Phase 2 — Builder and daily use (MVP)
| ID | Work package | Size | Depends on |
|---|---|---|---|
| 2.1 | Job queue + worker + scheduler core | M | 1.2 |
| 2.2 | Remaining MVP field types, choices, user field | L | 1.5 |
| 2.3 | Relations: link one / many, n:m, record pickers, embedded grids | L | 1.5, 1.7 |
| 2.4 | Expression AST, filter / sort / group builder, saved views, columns, footer aggregates | L | 1.7 |
| 2.5 | Roles, custom roles, invitations, app / table / field permissions, RLS compiler | L | S2, 2.4 |
| 2.6 | Blob store, attachments, file field, thumbnails | M | 2.1 |
| 2.7 | Search, bookmarks, workspace history | M | 1.9 |
| 2.8 | Import / export: CSV, XLSX, JSON with staging and dry run | L | 2.1, 2.2 |
| 2.9 | REST records API, API keys, OpenAPI | M | 2.5 |
| 2.10 | Form layout designer v1 | L | 1.8, 2.3 |
| 2.11 | Bulk edit, duplicate, dependency inspection on delete | M | 2.4 |
| 2.12 | Backup / restore CLI per workspace | M | 2.6 |
| 2.13 | Parity register seeded; user and admin docs for MVP | S | — |

**Exit (release 0.1):** the reference app is built without code, including relations, permissions and import of sample data; a restricted user cannot reach hidden rows or fields through any path; backup restores into a clean instance.

### Phase 3 — Views and pages
| ID | Work package | Size | Depends on |
|---|---|---|---|
| 3.1 | SSE live updates | M | 1.9 |
| 3.2 | Kanban, gallery | M | 2.4 |
| 3.3 | Appointment / duration types, calendar view | M | 2.2 |
| 3.4 | Chart and pivot views | L | 2.4 |
| 3.5 | Pages: grid layout, builder canvas, components (text, button, table, metric, chart, container, tabs, accordion, input) | XL | 3.4 |
| 3.6 | Browser `nx` API, buttons, "on open", global functions, code editor with `nx.d.ts` | L | 2.9 |
| 3.7 | Declarative logic fields (tiers 1–2), conditional formatting, view logic columns, form visibility conditions | L | 2.4 |
| 3.8 | Rich text, colour, icon, signature, location, dynamic choice | M | 2.2 |
| 3.9 | Comments, mentions, notifications | M | 3.1 |
| 3.10 | TOTP, session management UI, metrics endpoint | S | 1.3 |

**Exit:** a dashboard page over several tables; kanban and calendar on the reference app; a button script creating linked records.

### Phase 4 — Logic and documents
| ID | Work package | Size | Depends on |
|---|---|---|---|
| 4.1 | Server JS runtime and `nx` server bindings (if chosen) | L | S4, 3.6 |
| 4.2 | Record automations in the write transaction; declarative rules | L | 2.1, (4.1) |
| 4.3 | Scheduled jobs, inbound / outbound webhooks, job monitor UI | M | 2.1 |
| 4.4 | Stored JS logic fields with dependency recompute | M | 4.1 |
| 4.5 | Print layout designer, Typst PDF, batch generation | XL | S5 |
| 4.6 | Mail sending, templates, PDF attachments | M | 4.5 |
| 4.7 | Structure API (apps, tables, fields) | M | 2.9 |

**Exit (release 0.5):** an invoice PDF generated and mailed by an automation; automations fire identically for UI, REST and import writes.

### Phase 5 — Rich features
Gantt (L), map (M), custom components (L), documents area (M), email inbox (XL), app bundle export / import and template gallery (L), public shares (M), data-model graph editor (L), backup UI and branding (S).

### Phase 6 — Integration and hardening
Connector framework and synced tables (XL), OIDC SSO (M), AI module / MCP (L, optional), load tests and query tuning (L), external security review and fixes (M), upgrade tests across all released versions and operator documentation (M), generic Low Code Database importer (optional).

**Exit (release 1.0):** parity register audited; every MVP–V2 item at least `tested`; known gaps published.

### First ten steps
1. Answer the blocking questions (§14, marked ⛔).
2. Create the repository and the empty Cargo workspace (1.1).
3. Spike S1; write the decision record on naming, keys and tenancy.
4. Spike S2; decide whether RLS is the primary mechanism.
5. Spike S3; decide grid depth for the MVP.
6. Freeze the `meta` schema v1 and the expression AST v1.
7. Build 1.2–1.6 as one vertical slice (one table, three field types, CRUD via a plain HTML form).
8. Add the grid (1.7) and history (1.9).
9. Installer v1 and the test harness (1.10, 1.11).
10. Start the parity register and rebuild the reference app's first table.

## 13. Risks

| Risk | Mitigation |
|---|---|
| Spreadsheet-grade grid without client state | Spike S3 early; accept a grid controller script; define the MVP depth explicitly (D2) |
| Page and print designers are client-heavy | Treat as isolated islands persisting per interaction; schedule late; consider form-based configuration first |
| DDL locks on large tables | `lock_timeout` + retry, nullable adds, concurrent index builds, expand / migrate / contract for type changes |
| RLS performance with complex conditions | Index advice and EXPLAIN linting in the builder; denormalised helper columns for common ownership rules |
| Server JS sandbox escapes or stalls a transaction | Hard CPU / memory limits, no ambient capabilities, statement timeout, feature-gated |
| Three AST evaluators diverge | One conformance suite; no evaluator-specific functions |
| Many schemas × many tables | Catalog cache, lazy loading per workspace, monitor `pg_class` size; database-per-workspace as fallback |
| Scope | Tiering in §3; MVP defined by the reference app, not by the feature list |
| Moving target (generic Low Code Database 4 changes monthly) | Parity register records the doc version each item was checked against |

---

## 14. Decision questionnaire

Tick one box unless marked *(multi)*. **★** = recommended default, used throughout this document. **⛔** = blocks phase 0 or 1. Add free-text notes under any question.

### A. Product and scope

**A1 ⛔ Reference version**
- [x] ★ generic Low Code Database 4 only
- [ ] generic Low Code Database 4 plus selected generic Low Code Database 3 features (composition subtables, barcode, auto-number)
- [ ] Both, full

**A2 ⛔ Deployment target**
- [x] ★ Self-hosted, one or few organizations per instance
- [ ] Self-hosted, many organizations
- [ ] Must be SaaS-capable from the start (quotas, billing hooks, stricter isolation)

**A3 Expected scale**
- Concurrent users:
    - [ ] < 20
    - [x] < 200
    - [ ] more
- Rows in the largest table:
    - [ ] < 100 k
    - [x] < 10 M
    - [ ] more
- Workspaces per instance:
    - [ ] < 10
    - [x] < 500
    - [ ] more

**A4 Hierarchy**
- [x] ★ Organization → workspace → app, as in generic Low Code Database 4
- [ ] Single implicit organization; workspace → app
- [ ] Apps only

**A5 UI language**
- [ ] English only
- [x] ★ German and English, i18n infrastructure from phase 1
- [ ] More: ___

**A6 Licence**
- [ ] AGPL-3.0
- [x] MIT / Apache-2.0
- [ ] Proprietary
- [ ] ★ Undecided until 0.1

**A7 Name** — keep "No50kyear"?
- [x] yes
- [ ] other: ___

**A8 Team**
- [x] ★ Solo
- [ ] 2–4 developers
- [ ] Larger

### B. Architecture and data

**B1 ⛔ Tenant isolation**
- [x] ★ PG schema per workspace
- [ ] PG database per workspace
- [ ] Shared tables with tenant column

**B2 ⛔ Physical naming**
- [x] ★ Opaque names (`t_17.f_203`) + generated readable views
- [ ] Readable names; renames run DDL

**B3 ⛔ Record keys**
- [x] ★ `bigint` identity (compact, matches generic Low Code Database record ids)
- [ ] UUIDv7 (mergeable across instances, larger indexes)

**B4 ⛔ Permission enforcement**
- [x] ★ RLS primary, service checks in addition
- [ ] Rust services primary, RLS as defence in depth
- [ ] Rust services only

**B5 HTML rendering**
- [x] ★ maud (compile-time, fragments are functions)
- [ ] askama (compile-time template files)
- [ ] minijinja (runtime templates, reloadable)

**B6 Process model**
- [x] ★ One process; workers as tasks; `worker` subcommand available for scaling out
- [ ] Always separate web and worker processes

**B7 Live updates (SSE)**
- [x] In the MVP
- [ ] ★ Phase 3
- [ ] Not needed

**B8 Job queue**
- [x] ★ Own implementation on `SKIP LOCKED`
- [ ] Existing crate (to be evaluated in phase 0)

**B9 PostgreSQL baseline**
- Minimum version:
    - [ ] 15
    - [ ] ★ 16
    - [ ] 17
    - [x] 18
- Extensions allowed *(multi)*:
    - [x] ★ pg_trgm
    - [x] ★ btree_gist
    - [x] PostGIS (optional feature)
    - [ ] PostGIS (required)
    - [ ] tablefunc

**B10 Number storage**
- [x] ★ `numeric` by default, `double precision` selectable per field
- [ ] `double precision` everywhere
- [ ] `numeric` everywhere

**B11 Rich text**
- [x] ★ Sanitised HTML
- [ ] Structured JSON document
- [ ] Markdown

**B12 Deletion**
- [x] ★ Hard delete; restore from history
- [ ] Soft delete with trash and retention period

**B13 File storage**
- [ ] Local filesystem only
- [ ] S3-compatible only
- [x] ★ Both behind one abstraction

**B14 Direct SQL access for BI tools**
- [x] ★ Yes: read-only role per workspace on the readable views
- [ ] No

### C. Scripting and logic

**C1 ⛔ Server-side JavaScript**
- [ ] None — browser JS only, as literally specified
- [x] ★ Optional QuickJS runtime (cargo feature, phase 4)
- [ ] V8 / deno_core

**C2 ⛔ Declarative expression builder (JSON AST, no text syntax)**
- [x] ★ Yes, for filters, conditions, permissions and simple formulas
- [ ] Yes, and additionally a typed text formula input (this would be an internal language)
- [ ] No — JavaScript for everything, including filters

**C3 Permission conditions**
- [x] ★ AST only (can be pushed into SQL)
- [ ] JavaScript allowed (evaluated per row; no SQL push-down)

**C4 Logic fields** *(multi)*
- [x] ★ Declarative, same row
- [x] ★ Rollups
- [ ] Stored JS (needs C1)
- [x] ★ Display-only browser JS

**C5 Record automations if there is no server JS**
- [x] ★ Declarative rules + outbound webhooks
- [ ] Webhooks only
- [ ] None

**C6 Script editor**
- [x] ★ CodeMirror with generated TypeScript types
- [ ] Plain textarea with syntax check on save

**C7 Custom components**
- [x] ★ Trusted builders: shadow DOM; third-party: sandboxed iframe
- [ ] Always sandboxed iframe
- [ ] Not needed

**C8 Third-party browser libraries**
- [x] ★ Allowed if vendored and small (SortableJS, Leaflet, CodeMirror, a rich text editor)
- [ ] Strictly none besides htmx

**C9 Frontend build step**
- [x] ★ None: plain ES modules and CSS, embedded in the binary
- [ ] Bundler allowed

### D. Frontend

**D1 CSS**
- [x] ★ Handwritten, custom properties, light and dark theme
- [ ] Classless or small framework (Pico, Bulma)
- [ ] Tailwind (requires a build step)

**D2 ⛔ Grid depth in the MVP**
- [ ] ★ Click-to-edit cells, Tab / Enter navigation
- [x] Full spreadsheet behaviour: arrow keys, range selection, copy / paste

**D3 Charts**
- [ ] ★ Server-rendered SVG
- [ ] JS chart library
- [x] Both

**D4 Behaviour without JavaScript**
- [ ] ★ Read paths and simple forms must work
- [x] Not a goal

**D5 Mobile**
- [x] ★ Responsive web is sufficient
- [ ] Installable PWA shell
- [x] Low priority

**D6 Accessibility target**
- [ ] WCAG 2.1 AA
- [x] ★ Best effort, keyboard-operable

### E. Installer and deployment

**E1 ⛔ Distribution format** *(multi)*
- [x] ★ Static binary tarball
- [x] ★ `.deb` package
- [x] Container image + compose file
- [ ] `.rpm`
- [ ] apt repository

**E2 Target platforms** *(multi)*
- [x] ★ Linux x86_64
- [x] ★ Linux aarch64
- [x] Windows
- [x] macOS

**E3 ⛔ PostgreSQL provisioning**
- [x] ★ Use an existing server; installer creates database and roles (or prints the SQL)
- [ ] Installer installs PostgreSQL through the system package manager
- [x] Only via the compose file
- [ ] Embedded / bundled PostgreSQL

**E4 Setup interface** *(multi)*
- [x] ★ Interactive CLI `no50kyear init`
- [ ] ★ Unattended via answers file
- [ ] Web first-run wizard with one-time token

**E5 TLS**
- [x] ★ Reverse proxy, documented for nginx and Caddy
- [ ] Built-in ACME
- [ ] Both

**E6 Configuration**
- [ ] TOML file
- [ ] Environment variables
- [x] ★ TOML with environment overrides

**E7 Service management**
- [x] ★ Installer writes and enables a hardened systemd unit
- [ ] Left to the operator

**E8 Upgrades**
- [ ] Migrations run automatically on start
- [x] ★ Explicit `no50kyear migrate`, with automatic backup beforehand
- [ ] Explicit, no automatic backup

**E9 Sample content**
- [x] ★ Installer offers the reference app
- [ ] Empty instance only

**E10 Backups after install**
- [x] ★ Nightly per workspace to a local directory, retention configurable
- [ ] To S3
- [ ] Not configured by the installer

**E11 Air-gapped installation**
- [x] ★ Must work without internet access (all assets vendored)
- [ ] Not required

**E12 Update check / telemetry**
- [x] ★ None
- [ ] Opt-in update check

**E13 SMTP**
- [ ] Required during setup
- [x] ★ Optional; CLI password reset as fallback

**E14 Uninstall**
- [x] ★ `no50kyear admin purge` with explicit confirmation
- [ ] Manual

### F. Basic features

**F1 Field types required in the MVP** *(multi; all ★ are in §3)*
- [x] ★ text
- [x] ★ multi-line
- [x] ★ number
- [x] ★ yes/no
- [x] ★ date
- [x] ★ time
- [x] ★ date-time
- [x] ★ single choice
- [x] ★ multi choice
- [x] ★ email / phone / URL
- [x] ★ user
- [x] ★ file
- [x] ★ link one / link many
- [ ] appointment
- [ ] duration
- [x] rich text
- [x] location
- [ ] signature
- [ ] logic

**F2 Views required in the MVP** *(multi)*
- [x] ★ table
- [x] ★ form
- [x] kanban
- [x] calendar
- [ ] gallery
- [ ] chart
- [ ] pivot

**F3 Must be in the MVP** *(multi)*
- [x] ★ history
- [x] ★ search
- [x] ★ attachments
- [x] ★ CSV / XLSX import and export
- [x] ★ REST API
- [x] ★ form layout designer
- [x] ★ role and record-level permissions
- [ ] bookmarks
- [ ] comments
- [ ] print layouts / PDF
- [ ] dashboards
- [ ] buttons with JS

**F4 ⛔ Reference application for acceptance**
- [ ] ★ Invoice management (customers, invoices, line items, products)
- [ ] CRM
- [x] Inventory
- [ ] An existing real application of yours: ___

**F5 Data to import first**
- [x] ★ CSV / XLSX only
- [x] An existing generic Low Code Database database
- [ ] Another database: ___

**F6 Print layouts / PDF**
- [x] MVP
- [x] ★ Phase 4
- [ ] Not needed
- Engine:
    - [x] ★ Typst
    - [ ] HTML + print CSS

**F7 Email**
- [ ] Not needed
- [x] ★ Sending only
- [ ] Full inbox with record linking

**F8 AI module**
- [ ] ★ Not planned; keep extension points
- [ ] Phase 6
- [x] Early

**F9 First connectors** *(multi)*
- [x] Generic REST
- [ ] Another PostgreSQL / MySQL
- [ ] Spreadsheet sync
- [ ] CalDAV / CardDAV
- [ ] ★ None before 1.0

**F10 Pages / dashboards**
- [x] ★ Phase 3 as planned
- [ ] Earlier, before additional views
- [ ] Later

### G. Security and API

**G1 Authentication in the MVP** *(multi)*
- [x] ★ Local password
- [ ] TOTP
- [ ] OIDC
- [ ] LDAP

**G2 Registration**
- [x] ★ Invitation only
- [ ] Open self-registration

**G3 Public shares (views, forms)**
- [ ] ★ Phase 5
- [x] Earlier
- [ ] Never

**G4 REST API shape**
- [x] ★ Mirror the generic Low Code Database 4 paths and semantics
- [ ] Own design

**G5 History retention**
- [x] ★ Unlimited, partitioned
- [ ] Configurable per workspace
- [ ] Fixed: ___ months

### H. Operations

**H1 Backup strategy** *(multi)*
- [x] ★ Logical per workspace (built in)
- [x] ★ Instance-level WAL / PITR (documented only)
- [ ] PITR managed by No50kyear

**H2 Observability** *(multi)*
- [x] ★ Structured logs
- [x] ★ Prometheus metrics
- [ ] OpenTelemetry traces

**H3 Availability**
- [x] ★ Single node
- [ ] Several web nodes behind a load balancer

### I. Process

**I1 End-to-end browser tests**
- [x] ★ Yes, for core journeys from phase 2
- [ ] Later
- [ ] No

**I2 Parity register**
- [x] ★ Maintained from phase 2
- [ ] Not needed

**I3 Documentation language**
- [ ] English
- [ ] German
- [x] ★ English for developers, both for users

**I4 Release cadence**
- [x] ★ Per phase exit
- [ ] Time-boxed

### J. Follow-ups from the first round

**J1 Print layouts / PDF (F6 has two ticks, F3 leaves it out of the MVP)**
- [x] MVP
- [ ] Phase 4

**J2 PostgreSQL provisioning (E3 has two ticks)**
- [x] Both: tarball / `.deb` use an existing server; the compose file ships its own PostgreSQL
- [ ] Compose only; no support for an existing server

**J3 generic Low Code Database import (F5) — source**
- [ ] generic Low Code Database 3 export / backup archive
- [ ] generic Low Code Database 4 workspace, read through its REST API
- [x] Both

**J3b generic Low Code Database import — when and how much**
- When:
    - [ ] MVP
    - [x] Right after the MVP
    - [ ] Phase 6
- Scope:
    - [x] Structure + data + attachments; logic listed in a report, not translated
    - [ ] Also attempt to translate scripts to JS

**J4 Windows and macOS (E2)**
- [ ] Builds and runs there for development / evaluation; installer, service and packages are Linux only
- [x] Fully supported server platforms (Windows service, launchd, native paths, CI on all three)

**J5 Non-interactive setup (E4 has only the interactive CLI, but a container cannot prompt)**
- [x] Environment-variable bootstrap for the container only
- [ ] Answers file / environment bootstrap everywhere

**J6 Full spreadsheet grid in the MVP (D2) with a solo developer**
- [ ] Keep in 0.1
- [ ] 0.1 with click-to-edit, full grid as 0.2
- [x] Decide after spike S3

**J7 AI "early" (F8)**
- Capabilities *(multi)*:
    - [x] Structure proposals (tables, fields) from a prompt
    - [x] Natural-language filter
    - [x] Script drafting in the editor
    - [x] `nx.ai.*` in scripts
    - [x] MCP server
- When:
    - [ ] Phase 2 (MVP)
    - [x] Phase 3
- Provider:
    - [x] Any OpenAI-compatible endpoint (covers local models; fits air-gapped E11)
    - [ ] Specific hosted vendors: ___

**J8 Public shares "earlier" (G3)**
- What *(multi)*:
    - [x] Read-only link to a view
    - [ ] Public form that creates records
- When:
    - [ ] MVP
    - [x] Phase 3

**J9 Generic REST connector (F9)**
- Scope:
    - [ ] Callable from scripts and rules only
    - [x] Also synced tables (mapping, schedule, direction)
- When:
    - [ ] Phase 4, together with webhooks
    - [x] Phase 6

**J10 Reference app "Inventory" (F4) — tables**
- [x] Proposal: items, categories, storage locations, stock movements, suppliers, purchase orders, order lines
- [ ] Own list: ___

**J11 PostgreSQL 18 as minimum (B9); distributions may ship an older version**
- [x] Document the PGDG repository; `no50kyear doctor` refuses older servers
- [x] `no50kyear init` offers to add the repository and install PostgreSQL 18
- [ ] Lower the minimum to 17

**J12 Location field in the MVP (F1), map view is V2, instance may be air-gapped**
- [x] Address text + latitude / longitude entry only
- [x] Plus map picker (tiles need internet or a local tile server)
- [ ] Plus geocoding through a configurable external service

**J13 Calendar in the MVP (F2) without the appointment type (F1)**
- [x] Calendar on date and date-time fields is enough
- [ ] Pull appointment (range) into the MVP

**J14 MVP size — the first round added SSE, kanban, calendar, rich text, location and the full grid**
- [ ] One larger MVP (0.1)
- [x] Split: 0.1 = core (tables, relations, permissions, import, REST, form designer); 0.2 = the additions above

### Blocking set
Needed before phase 0 can end: **A1, A2, B1, B2, B3, B4, C1, C2, D2, E1, E3, F4**.

---

## 15. Sources

- The public documentation of the reference product — Getting started, User Hub, Builder Hub, generic Low Code Database Scripting, generic Low Code Database API, Release Notes
- Predecessor drafts in this folder: `project.md`, `LLM2-project.md`, `LLM3-project.md`
