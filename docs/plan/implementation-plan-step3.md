# No50kyear implementation plan — step 3: MVP additions (release 0.2)

> Previous: [[implementation-plan-step2]] · Next: [[implementation-plan-step4]] · Release: **0.2** (MVP complete)

## Goal

Complete the MVP as chosen in the questionnaire: live updates, kanban and calendar views, rich text and location fields, the grid upgrade, and print layouts with PDF generation.

## Work packages

| ID | Package | Size | Depends on |
|---|---|---|---|
| 3.1 | Live updates over SSE | M | 1.10 |
| 3.2 | Kanban view | M | 2.4 |
| 3.3 | Calendar view on date and date-time fields | M | 2.4 |
| 3.4 | Rich text field | M | 2.2 |
| 3.5 | Location field | M | 2.2 |
| 3.6 | Grid upgrade (scope from spike S3) | L–XL | 1.8 |
| 3.7 | Print layouts and PDF | XL | spike S5, 2.3, 2.6 |
| 3.8 | Tests, docs, release 0.2 | S | all |

## Task breakdown

**3.1 SSE**
- History insert emits `NOTIFY` with workspace, table, record id, sequence.
- One dedicated listener per process fans out to SSE connections, filtered by workspace and by the tables a client currently shows.
- Client: `htmx-ext-sse`; a changed row or card re-fetches its own fragment, so permissions are applied on the fetch, not in the event.
- Reconnect with last sequence; missed events trigger a view refresh.
- Indicator when a record open in the form panel was changed by someone else.

**3.2 Kanban**
- Columns from a single-choice, user or link-one field; cards show configurable fields.
- Position column with fractional index per record; drag with SortableJS → `htmx.ajax('PATCH', …)`.
- Server validates the move against edit permission; rejected moves snap back with a message.
- Column counters and optional sum as OOB fragments.

**3.3 Calendar**
- Month and week grid rendered on the server; start field required, end field optional.
- Navigation and view switch through URL parameters.
- Drag to another day → PATCH; click on an empty day → new record with the date prefilled.
- Colour by a choice field.
- The appointment (range) type is not part of the MVP (J13) and follows in step 5.

**3.4 Rich text**
- Vendored editor as an island (candidate decided in the package; must work without a build step).
- Server-side sanitising with `ammonia` on every write; allow-list documented.
- Plain-text extract into the search vector; truncated rendering in grid cells.

**3.5 Location**
- Columns: address text, latitude, longitude; with PostGIS additionally a `geography` column kept in sync.
- Form control: address field plus coordinate inputs with validation.
- Map picker only when a tile source is configured in the instance settings (keeps air-gapped installs working); Leaflet vendored.
- Filter operators: is set / is empty; "within distance of" only with PostGIS.

**3.6 Grid upgrade**
- If S3 chose the full grid: controller script with arrow-key navigation, range selection, copy as TSV, paste as one batch PATCH with per-cell validation result, fill down, undo of the last batch; server endpoint for batch updates in one transaction.
- If S3 chose click-to-edit: polish only (keyboard shortcuts, sticky first column, row height setting); the full grid moves to step 5 as its own package.
- Either way: column freeze, row selection with Shift, consistent focus handling after fragment swaps.

**3.7 Print layouts**
- Start with spike S5 if not done in step 0.
- Layout model (JSON, versioned): page settings (paper, margins, header / footer height), ordered blocks in header, body and footer.
- Block types: text with field placeholders, image, field, field group in columns, link-many table (columns, filter, sort, aggregates, footer row), spacer, page break.
- Designer v1 is block-based (add, reorder, configure in the settings panel) with a live PDF preview; a free drag canvas follows in step 7.
- `no50kyear-pdf`: layout + record → Typst markup → PDF; fonts embedded in the binary; locale-aware formatting.
- "Generate document" for one record; "generate for all records" of a view as a job, one record per page; optional appending of record attachments with `lopdf`.
- Generated PDFs can be stored as attachments.
- Several layouts per table; permission: who may generate.

**3.8 Release**
- Browser tests for kanban move, calendar move, PDF generation, two-browser live update.
- Reference app extended: stock list and purchase order layouts, kanban on purchase order status, calendar on delivery dates.
- User guide chapters; upgrade test from 0.1.

## Exit criteria (0.2)

- Two users see each other's changes in grid, kanban and calendar without reload.
- A purchase order PDF with paginated order lines and repeating header is generated in German and English.
- The grid behaves as decided in ADR 4.
- Upgrade from 0.1 keeps data, views and layouts intact.

## Risks

- Print designer and grid upgrade are the two largest packages of the MVP; if time is short, release 0.2 without one of them and ship it as 0.2.1 rather than delaying everything.
