# ADR 4 — Grid scope for 0.1 and 0.2

Status: **accepted by the maintainer on 2026-11-21**, proposed from spike S3 (`spikes/s3/RESULT.md`), 2026-11-20.

## Context

The decision log wants full spreadsheet behaviour and left release and scope to S3 (D2 / J6). The rule in step 0: if the grid controller is stable and stays a contained script without its own data model, the full grid ships in 0.2; otherwise 0.1 and 0.2 ship click-to-edit and the full grid becomes package 5.10.

S3 built both. The controller is 266 lines (3.4 KB gzip), keeps no copy of rows, passed 38 checks at 0 and 50 ms added latency, and makes cell-to-cell entry independent of the network (under 1 ms against 115 ms for click-to-edit at 50 ms).

## Decisions

### 1. Release scope

- **0.1 (package 1.8):** the controller from the start, in reduced form (decided 2026-11-21): arrow keys, Tab / Enter, editing of text, number and date cells in the overlay, optimistic display, conflict and validation answers. Other field types use the server-rendered editor.
- **0.2 (package 3.6):** the rest of the full grid: range selection, copy as TSV, paste as one batch, fill down, undo of the last batch.
- **Package 5.10 is dropped.**

### 2. One write contract for both

Cell writes of 1.8 already use the batch endpoint with one cell, so 3.6 adds a script and no second write path:

- Request: rows with `id`, `rev` and the changed fields as the text the user typed or pasted, plus the locale.
- One transaction. Every cell is validated, every row is written with `WHERE id = … AND rev = …`. All rows are written or none.
- Answer: the current state of every row of the batch as `<tr>`, with invalid and conflicting cells marked, and a message. 200, 409 (stale `rev`) or 422 (invalid value). REST gets the same service with a JSON answer.
- A server-side limit on cells per batch (number to be set in 3.6).

### 3. The controller holds no data

Its state is: selection corners as record id + field, the open editor, the last batch with the old cell texts, batches not yet answered. Values and `rev` are read from the table when a batch is sent. Batches are sent one at a time. The editor is an overlay, not a child of the cell, so replacing a row does not close it.

### 4. Cell text is the user's form of the value

A cell shows the value as the user would type it in their locale, and the server parser accepts everything the formatter emits. Copy, fill down and undo therefore work on cell text. Where the display differs from what can be typed (thousands separators, links, choices with colours), the cell carries the raw value in a `data-` attribute.

### 5. Editors by field type

Text, number and date are edited in the controller's overlay input. For other types (choice, link, multi-line text, file) the controller fetches the server-rendered editor fragment of 1.8 into the overlay. Click-to-edit is therefore not thrown away in 0.2.

### 6. Paging

- Keyset paging in two phases so that empty values sort last in both directions with one index `(column, id)`: rows with a value in index order, then rows without by id. The cursor is opaque and names the phase.
- Sentinel row with `hx-trigger="intersect once"` (not `revealed`, which does not fire inside a scrolling container).
- One `<table>` per page of rows with fixed column widths and `content-visibility: auto`; at most 10 000 rows are loaded into one view, after that the user filters or jumps. No row recycling.
- No total row count in the grid.

### 7. htmx settings

`defaultSettleDelay` 0. 409 and 422 answers are swapped. Listeners use `htmx:afterSettle`, not `htmx:afterSwap`.

## Consequences

- 3.6 stays L–XL: the controller exists as a pattern, but column freeze / resize, block tables, typed editors, read-only cells, the batch limit and browser coverage are new work.
- 1.8 grows by the reduced controller; typing on after Tab does not lose characters in 0.1 for text, number and date cells. It still can for field types with a server-rendered editor.
- Sorted views: the index `(column, id)` is built in the background as a job when a view is saved with a sort; until it is ready the sort is allowed only below 100 000 rows (decided 2026-11-21).
- Supported browsers: current Chrome, Edge, Firefox and Safari. The list is final.

## Open

- How Firefox and Safari are tested (S3 ran Chrome only).
- Paste that reaches beyond the loaded or existing rows.
