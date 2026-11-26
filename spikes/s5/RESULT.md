# Spike S5 — Typst from layout JSON: result

Date: 2026-11-26. Status: **done, decisions open** (see the end). Throwaway code in its own Cargo workspace; what carries over into `no50kyear-pdf` is the world (`src/world.rs`), the rule of how markup is made (`src/layout.rs`), and the numbers below.

```
cd spikes/s5 && cargo run --release      # PDFs into out/
```

## What was built

- `layouts/purchase_order.json`, `layouts/stock_list.json`: two print layouts as JSON — page (paper, margins, header and footer height, font size), blocks in header, body and footer: text with `{field}` placeholders, a field, fields with labels in columns, a picture (a file of the record or an asset of the layout), a table of a list of linked records (columns, widths, alignment, a total per column), columns side by side, spacer, page break, "page x of y".
- `src/layout.rs`: layout → Typst markup. **No text of a user or a builder is ever written into the markup**: the markup is made from the layout's structure only, and reads every label, value and literal text from `/data.json` (`json()`), where Typst shows a string as it is. The injection test (a supplier named `*not bold* #panic("boom") ] [ $x^2$ \ <label> @ref // comment = heading`, also as the document title) prints exactly that text.
- `src/main.rs`: the data step — values formatted by `no50kyear_core::format` in the reader's language (dates `26.11.2026`, amounts `12.281,20` / `12,281.20`), totals summed as exact cents, "Seite 1 von 2" / "Page 1 of 2"; render; a batch of 200 documents; joining PDFs with `lopdf`.
- `src/world.rs`: a Typst `World` with three kinds of file only — `/main.typ`, `/data.json`, `/img/<n>.<ext>`; everything else is `AccessDenied`. No disk, no network, no packages. Fonts are compiled in (`typst-assets`, feature `fonts`); `today` is fixed by the caller.

## Numbers (release build, 8 cores, one thread)

| What | Pages | Size | Time |
|---|---|---|---|
| First document of the process (fonts parsed, library built) | 1 | – | 13 ms |
| Purchase order, 60 lines, logo (SVG) and photo (PNG) | 2 | 154 KB | 21–25 ms |
| Stock list, 300 items | 6 | 230 KB | 75–86 ms |
| 200 purchase orders of 10 lines, one after the other | 200 | 21 MB | 1.4 s (7 ms each) with Typst's cache, 1.7 s (9 ms each) without |
| Joining those 200 PDFs into one with `lopdf` | 200 | 21 MB | 186 ms |

- **Memory:** Typst memoizes across compilations (`comemo`). Without eviction the run peaks at 478 MB; with `comemo::evict(0)` after every document at 200 MB (most of it the 200 PDFs held for joining). A server must evict.
- **Binary:** the spike binary stripped is 50 MB (22 MB gzipped); the release archive of 0.1 is 13 MB gzipped. Of the 50 MB, 9.6 MB are the fonts of `typst-assets` (Libertinus Serif alone: 1.8 MB); the rest is Typst with its hyphenation, ICU and syntax data. **No50kyear grows by roughly 35–40 MB.**
- **Build:** 440 crates in the spike's tree (Typst alone brings most of them); a clean release build of the spike takes about two minutes here.
- **Output:** PDF 1.7, fonts embedded as subsets, tagged (accessibility). `pdftotext` sees the header on every page, the table's head repeated on page 2, the total row at the end only, "Seite 2 von 2". poppler prints "Suspects object is wrong type (boolean)" on Typst's PDFs; `mutool` reads them without complaint.

## Findings for 3.7

1. **Markup from structure, text through data** — the rule above is the whole defence; with it there is nothing to escape.
2. **Formatting stays in Rust** (`no50kyear_core::format`): Typst gets strings. One formatter for pages, export and print.
3. **Texts of a layout need a translation per language**: the German purchase order says "Purchase order PO-2026-0042" because the layout's text is English. A text block carries the text in the main language and translations, as names do.
4. **"Page x of y" per document** is `counter(page).final()`. A whole view as one PDF, one record per page set, is best made as one document per record joined by `lopdf` (the counter then starts at 1 for every record, and one bad record does not spoil the others).
5. **Typst's file ids are interned for the life of the process** (`u16`, it panics at 65 535): the world must use fixed paths (`/main.typ`, `/data.json`, `/img/0.png` …), never one per document.
6. **Compilation is synchronous and CPU-bound**: in the server it runs in `spawn_blocking`, and large documents (a view of 10 000 records) go to a job.
7. **Pictures:** PNG, JPEG, GIF, SVG, WebP are understood by Typst itself; the data step names the file by its kind.

## Decisions this needs (put to the owner)

- **Licences.** The Typst tree has one crate outside ADR 10's list: `roman-numerals-rs` (`0BSD OR CC0-1.0`). The fonts are data under their own licences: Libertinus (SIL OFL 1.1), New Computer Modern (GUST Font License), DejaVu Sans Mono (Bitstream Vera). Embedding OFL fonts in a binary and in PDFs is allowed by the OFL.
- **Which fonts.** `typst-assets` has a serif (Libertinus), a mono and maths fonts — no sans-serif. Business documents usually want a sans (e.g. Noto Sans or Source Sans 3, both OFL, to be downloaded and vendored). Shipping only the fonts we choose instead of all of `typst-assets` also saves about 8 MB.
- **Size.** About +35–40 MB for the binary. Alternatively PDF behind a cargo feature (on in releases).
