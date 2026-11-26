# Spike S3 — htmx grid: result

Date: 2026-11-20. Status: **accepted**. Outcome of the decision rule in `docs/plan/implementation-plan-step0.md` (S3): variant B is stable in what was tested and stays a contained script without its own data model, so **the full grid ships in 0.2 (package 3.6)** and package 5.10 is not needed. Draft ADR: `docs/adr/0004-grid-scope.md`.

Throwaway code. The parts worth carrying over, rewritten: the two-phase keyset query, the batch endpoint contract, `assets/b.js` as the starting point of the controller, and `measure/measure.mjs` as the pattern for browser tests without npm.

## What was built

- `src/main.rs`, `src/value.rs`: axum + maud server over `ws_1.t_1` (10 M rows, 7 editable columns, `rev`), all queries as `no50kyear_app` under row-level security with the session settings of S2.
- Table page: keyset paging with a sentinel row, sort on every column in both directions, one filter (category). The same handler serves the page, the view fragment (sort / filter) and the next rows.
- Variant A (`assets/a.js`, 57 lines): click a cell, the server sends the editor, save on blur, Tab / Enter / Escape.
- Variant B (`assets/b.js`, 266 lines): arrow keys, Shift ranges, mouse ranges, type-to-edit, copy as TSV, paste, fill down (Ctrl+D), clear, undo of the last batch (Ctrl+Z); all writes go as one `PATCH /b/cells`.
- `rev` on every write; stale `rev` gives 409 with the current row, an invalid value gives 422.
- `measure/measure.mjs`: drives headless Chrome 156 over the DevTools protocol with real key and mouse events; 62 functional checks and all timings below.

## Environment

Same workstation as S1 and S2: 8 cores, PostgreSQL 18.7 in podman, browser and server on the same machine. "50 ms" means 50 ms added to every request on the server. Numbers compare the variants; they are not capacity figures.

```
podman start no50kyear-pg18
cd spikes/s3 && ./run.sh        # builds the table (3 min), then measures (5 min); output in out/
./target/release/s3 8733        # then http://127.0.0.1:8733/a and /b
```

## 1. Latency per cell (medians of 10, in ms; min–max in brackets)

| Step | A, 0 ms | A, 50 ms | B, 0 ms | B, 50 ms |
|---|---|---|---|---|
| Click → editor ready | 16 (9–18) | 60 (58–64) | immediate (local) | immediate (local) |
| Save → new value shown | 13 (6–14) | 60 (56–61) | 0.8 (0.7–2.9) | 0.7 (0.6–0.8) |
| Save → confirmed by the server | same | same | 9 (4–13) | 58 (57–59) |
| Tab / Enter → next cell ready for typing | 11–16 | 115–118 | 0.8 | 0.7 |
| Arrow key → next cell active | – | – | 0.2 | 0.3 |
| Typing on without waiting (80 ms per key) | 3 of 5 intact | 0 of 5 intact, first character lost | 3 of 3 intact | 3 of 3 intact |

- **Variant A needs two round trips per step** (save, then fetch the next editor). At 50 ms that is 115–118 ms in which typed characters are lost: "Kategorie 05" arrived as "ategorie 05" in all five tries. The 3 of 5 at 0 ms I cannot explain; it may be a race in my test, not in the page.
- **Variant B shows the value at once** (grey italic until confirmed) and moves on; the server round trip does not block typing. Batches are sent one after the other; the `rev` is read from the row when a batch is sent, so two quick edits in one row do not conflict with each other (checked at 0 and 50 ms).
- htmx waits 20 ms before "settle" by default. That alone made every step of A 20 ms slower in the first run. `defaultSettleDelay` is set to 0.

## 2. Paste of 500 cells (100 rows × 5 columns, German number and date formats)

| | 0 ms | 50 ms |
|---|---|---|
| Paste → all rows confirmed and replaced | 55 ms | 100 ms |
| Undo of that paste | 51 ms | 102 ms |
| Server alone, `PATCH` 100 rows × 5 cells (median of 5) | 26 ms (22–46) | – |

One transaction, one `UPDATE … WHERE id = $1 AND rev = $2` per row, all or nothing.

## 3. Script and page size

| File | Bytes | gzip | Lines |
|---|---|---|---|
| `htmx.min.js` 2.0.11 | 52 182 | 16 897 | – |
| `a.js` | 2 362 | 947 | 57 |
| `b.js` | 9 535 | 3 395 | 266 |
| `grid.css` | 1 930 | 833 | 23 |
| 100 rows as HTML fragment | 38 364 | 3 906 | – |

State held by `b.js`: the two corners of the selection (record id + field), the open editor, the cells and old texts of the last batch, and the batches not yet answered. It keeps no copy of rows; values and `rev` are read from the table, and every answer of the server is a set of `<tr>` that replace rows.

## 4. DOM size after long scrolling

One `<table>`, rows only ever appended (about 31 DOM nodes per row: 313 000 nodes at 10 000 rows, 937 000 at 30 000).

| Rows loaded | Change one cell (write + layout) | Scroll frame, 90th percentile | Arrow key | Load of the next 100 rows |
|---|---|---|---|---|
| 100 | 0.3 ms | 17 ms | 0.4 ms | – |
| 1 000 | 2.6 ms | 18 ms | 0.3 ms | 34 ms |
| 3 000 | 9.0 ms | 17 ms | 0.7 ms | 52 ms |
| 10 000 | 32 ms | 36 ms | 1.6 ms | 123 ms |
| 30 000 | 110 ms | 111 ms | 4.5 ms | 337 ms |

17 ms is one frame at 60 Hz, so scrolling is smooth up to 3 000 rows and drops frames from 10 000. The cost of a cell change grows with the number of rows although the table has a fixed layout. Variant A behaves the same (33 ms per cell change at 10 000 rows).

**Is row recycling needed?** Not up to about 10 000 loaded rows, if the table is split. Experiment with synthetic rows (no controller, `out/results.json` → `dom`):

| Structure | Rows | Change one cell | Append 100 rows | Scroll frame p90 |
|---|---|---|---|---|
| One table | 10 000 | 27 ms | 34 ms | 34 ms |
| One table | 30 000 | 83 ms | 91 ms | 55 ms |
| One table per 100 rows | 10 000 | 0.4 ms | 5 ms | 34 ms |
| One table per 100 rows | 30 000 | 6.5 ms | 55 ms | 59 ms |
| One table per 100 rows, `content-visibility: auto` | 10 000 | 0.3 ms | 6 ms | 20 ms |
| One table per 100 rows, `content-visibility: auto` | 30 000 | 6.8 ms | 64 ms | 34 ms |

With one table per page of rows and `content-visibility: auto`, 10 000 rows behave like 100. Beyond that the grid should stop appending and ask the user to filter or jump, or drop blocks from the top. The spike's controller was **not** converted to block tables; it addresses rows through one `<tbody>`.

## 5. Keyset paging on 10 M rows, as `no50kyear_app` (ms, median of 5 warm requests, full HTTP round trip)

| Request | Median | Range |
|---|---|---|
| Page 1, by id | 2.2 | 1.9–2.7 |
| By name (index on name, id) | 1.5 | 1.5–2.1 |
| By name, cursor near the end | 1.6 | 1.4–2.5 |
| By quantity descending | 2.0 | 1.4–16.5 |
| By quantity, page crossing into the empty values | 11.4 | 8.8–11.8 |
| By quantity, inside the empty values | 8.3 | 7.6–8.9 |
| Filter + sort with a matching index (category, name, id) | 1.4 | 1.3–1.7 |
| Filter + sort without a matching index (category; date) | 48 | 43–63 |
| Filter + sort, filter and sort values correlated (category; quantity) | 111 | 108–114 |
| Sort on a column without index (price) | 2 342 | 2 299–2 485 |

- **Empty values sort last in both directions**, in two phases: first `WHERE col IS NOT NULL AND (col, id) > (…) ORDER BY col, id`, then `WHERE col IS NULL AND id > … ORDER BY id`. One index `(col, id)` serves ascending, descending and the empty rows. The cursor says which phase it is in.
- Page depth does not matter; a missing index does. A sort on an unindexed column of a 10 M-row table takes 2.3 s per page. The product needs a rule for that (index on demand when a view is saved with a sort, or a row-count limit above which sorting an unindexed column is refused).
- The 8–11 ms inside the empty values is higher than expected for an index range; not investigated.
- No total row count is shown. Counting 10 M rows per page view is too slow; S2 measured 1 s and more for aggregates.

## 6. Functional checks (62, all pass)

Variant A (24): Tab saves and opens the next cell at 0 and 50 ms; invalid number keeps the editor with message and input; Escape restores the cell; stale `rev` shows a conflict cell with the other value, nothing overwritten; "use mine" saves with the new `rev`.

Variant B (38): typed value saved (0 and 50 ms); three edits typed without waiting all arrive; two quick edits in one row without self-conflict; paste of 500 cells; "1.099,50" and "28.11.2026" read as German number and date; undo restores all 500 cells; paste with one invalid cell → 422, nothing saved, the cell marked; fill down over 5 rows; copy gives TSV with a quoted multi-line cell; batch with one stale row → 409, no row saved, the fresh row shown and marked; the same paste again is saved; sort; filter keeps the sort; edit after sort and filter.

## 7. Findings that the product has to respect

1. **`revealed` does not fire inside a scrolling container.** htmx documents this; the sentinel needs `hx-trigger="intersect once"`. The plan and `FINAL-project.md` §7.1 say `revealed`.
2. **`ORDER BY f_qty` sorted by text and ignored the index**, because the select list had `f_qty::text` under the same name. First run: 2.2 s per page and a wrong order. `no50kyear-query` must qualify every column with the table alias in `WHERE` and `ORDER BY`, and never reuse a column name for a converted output.
3. **Cell text must be what the user types.** Undo, fill down and copy work on cell text and send it through the same parser as typed input. With canonical text in the cell ("1234.50") and a German parser, undo turned 1234.50 into 123450. The cell shows the locale form; the parser must accept everything the formatter emits. Thousands separators in the display would need a `data-` attribute with the raw value.
4. **The toolbar belongs to the fragment that sort and filter replace.** Otherwise the filter request carries the sort of the first page load.
5. **htmx fires `htmx:afterSwap` on the replaced element.** With `outerHTML` swaps it never reaches a listener on `document`; `htmx:afterSettle` does.
6. **htmx does not swap 4xx answers by default.** 409 and 422 are enabled through `responseHandling`. This belongs in ADR 9 (error format).
7. **A stale "next cell" must be dropped when a save is rejected** (variant A), or Escape opens an unrelated editor.
8. **Variant A's fast path leads to variant B.** Opening the next editor without a round trip means that the saved row must not be replaced under the open editor and that the next save needs the new `rev`. Solving both is the queue and overlay editor of B.

## Not done, not verified

- **Real clipboard.** Paste was a synthetic paste event with the TSV text LibreOffice and Excel produce (tabs, CRLF, quoted cells, trailing line end). No paste from the running programs; HTML clipboard formats ignored.
- **Browsers.** Chrome 156 only. Firefox and Safari not run; no touch device, no input method editor, no screen reader. No ARIA grid roles.
- **Mouse drag selection** is implemented, not covered by a check.
- **Block tables** (section 4) are measured with synthetic rows only.
- **Not built:** column resize / reorder / freeze, adding and deleting rows, paste beyond the loaded rows (it is cut, with a message) or beyond the last row, editors for other field types (link picker, date picker, checkbox, multi-line text), read-only cells, cut, select all, more than one undo step, a size limit for batches.
- **Other users' changes** do not appear until a row is saved or reloaded (SSE is 0.2).
- **Session validation in the database** (ADR 2 §1, decided after S2) is not in these numbers; the spike uses the trusted settings S2 measured.
- No response compression; the 38 KB fragment would be 3.9 KB.
- The spike's two clippy warnings are left.
