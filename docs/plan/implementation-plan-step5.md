# No50kyear implementation plan — step 5: views, pages, browser scripting, AI (release 0.4)

> Previous: [[implementation-plan-step4]] · Next: [[implementation-plan-step6]] · Release: **0.4**

## Goal

Move from "tables with forms" to applications: remaining field types and views, pages with components, buttons and browser-side JavaScript, collaboration features, read-only public links, and the AI module.

This is the largest step. Recommended internal order: 5.1 → 5.2 → 5.3 → 5.5 → 5.4 → 5.6 → 5.7 → 5.8 → 5.9.

## Work packages

| ID | Package | Size | Depends on |
|---|---|---|---|
| 5.1 | Field types: appointment, duration, colour, icon, signature, dynamic (multi-)choice | M | 2.2 |
| 5.2 | Gallery, chart, pivot views; calendar on appointments | L | 2.4, 5.1 |
| 5.3 | Declarative logic fields, rollups, conditional formatting, view logic columns, form conditions | L | 2.4 |
| 5.4 | Pages and components | XL | 5.2 |
| 5.5 | Browser `nx` API, buttons, "on open", global functions, script editor | L | 2.9 |
| 5.6 | Bookmarks, comments, mentions, notifications | M | 3.1 |
| 5.7 | Read-only public view links | M | 2.5 |
| 5.8 | TOTP, session management, metrics endpoint | S | 1.3 |
| 5.9 | AI module | L–XL | 5.5 |
| 5.10 | Full grid (only if deferred by S3) | L | 3.6 |
| 5.11 | Tests, docs, release 0.4 | M | all |

## Task breakdown

**5.1 Field types**
- Appointment as `tstzrange` with GiST; optional "no overlap" constraint per field (exclusion constraint, scoped by a chosen field).
- Duration as `interval` with input parsing ("1:30", "90 min").
- Colour and icon pickers; signature pad (canvas) stored as file.
- Dynamic choice: target table + filter AST for the option set, evaluated in the record's context.
- Re-typing assistant for columns imported in step 4 as nearest type.

**5.2 Views**
- Gallery: CSS grid, image field for the cover, card fields.
- Chart: bar, line, pie over a group field and an aggregate; server-rendered SVG, plus a vendored JS chart library for tooltips and zoom (D3 answer: both; SVG remains the print and PDF path).
- Pivot: row and column fields, aggregate, `GROUP BY CUBE`; expand / collapse.
- Calendar extended to appointment ranges with resize.

**5.3 Declarative logic**
- Formula builder on the AST: arithmetic, text concatenation, date arithmetic, conditional.
- Tier 1 as stored generated columns; tier 2 rollups (sum, count, min, max, first, concat over a link-many).
- Dependency graph and cycle detection in the catalog.
- Conditional formatting rules per view (row and cell).
- View-local logic columns (declarative or display-only JS).
- Form: visibility and editability conditions per field and section, evaluated by the JS evaluator on input and re-checked on save.

**5.4 Pages**
- Page model: 12-column grid, component tree with position and JSON config; hide from navigation.
- Builder canvas island: add from palette, drag, resize, nest in container / tabs / accordion; each interaction persists.
- Components: text, button, table, kanban, calendar, metric card, charts, container, tabs, accordion, input.
- Every component is a lazy fragment and subscribes to SSE for its tables.
- Page parameters in the URL for cross-component filtering.
- Role-based page access.

**5.5 Browser scripting**
- `/_nx/*` JSON endpoints backed by the record, file and export services, same session and RLS path.
- `nx` client module: tables, records, UI functions, files, export, print, user, http (through a server proxy with allowlist), log.
- Generated `nx.d.ts` per app with table and field names.
- Buttons as form element, page component and row action; "on open" per app; one global-functions ES module per app.
- Editor: CodeMirror with TypeScript checking, inline errors, drafts vs published version, version history.
- CSP: scripts served from the instance with nonces; no inline event handlers.

**5.6 Collaboration**
- Bookmarks per user; list on workspace home.
- Comments tab per record with mentions; notification centre; mail notification if SMTP is configured.

**5.7 Public links**
- `nx.share.view()` and a UI switch per view: signed token, optional expiry, revoke.
- Synthetic read-only principal with its own RLS identity limited to that view's table, fields and filter.
- Rate limit; no access to attachments unless enabled per link.

**5.8 Account security and metrics**
- TOTP enrolment with recovery codes; list and revoke own sessions.
- Prometheus endpoint: request latency, errors, queue depth, pool usage, SSE connections.

**5.9 AI module (off by default; provider = any OpenAI-compatible endpoint)**
Order of delivery:
1. Provider settings per instance and workspace; request log; hard limits; works with a local endpoint in air-gapped installs.
2. Structure proposals: prompt → JSON change plan validated against the catalog schema → diff preview → apply through the DDL engine (manual approval; auto mode as a setting).
3. Natural-language filter: prompt + table schema → filter AST → shown in the builder before it is applied.
4. Script drafting in the editor against `nx.d.ts`; result is a draft, never auto-published.
5. `nx.ai.text()` and `nx.ai.object(schema)` in browser scripts, proxied by the server.
6. MCP server: tools for schema discovery, record search and CRUD under an API key's identity; confirmation flag for destructive tools; every call in the security log.

Rule for all six: the model never produces SQL and never bypasses services, validation or RLS.

## Exit criteria (0.4)

- A dashboard page over several Inventory tables with metric cards, a chart and a filtered table.
- A button script that creates a stock movement and updates the item, written with completion from `nx.d.ts`.
- A public link shows exactly the view's rows and fields and nothing else (negative tests).
- With AI enabled against a local endpoint: a table is proposed, reviewed and created; a natural-language filter is turned into a visible filter.

## Risks

- Scope: if this step drags, release 0.4 after 5.1–5.8 and ship the AI module as 0.4.x.
- Page builder canvas is client-heavy; keep it an island without its own data model.
