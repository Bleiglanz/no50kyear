# Current state — handover for 5.4, written 2026-11-28

For the next session. Read `CLAUDE.md` and `docs/PROGRESS.md` as always;
this file is only what is fresh and not obvious from them. Delete it when
5.4 is done.

## Where things stand

- Step 5 (release 0.4): 5.8, 5.1, 5.2, 5.3 and 5.5 are done (Q121–Q125);
  5.9 (AI) is postponed by the owner (plan amendment 6). Order from here:
  **5.4** → 5.6 → 5.7 → 5.11. Step 4 waits for the last iteration.
- Last runs (2026-11-28): 421 Rust tests, 50 browser tests (Chromium and
  Firefox), fmt, clippy, SPDX clean; CI on GitHub green for every push of
  the day. Migrations are at 18 (`meta.js_module`, `js_draft`,
  `js_version`).
- Nothing of 0.3 / 0.4 is deployed; the VM runs 0.2. Ask before deploying.

## Next: 5.4 — pages and components (XL)

What the plan asks (`implementation-plan-step5.md`, 5.4): a page of an app
on a 12-column grid, a tree of components with position and JSON settings,
hidden from navigation if wanted; a builder canvas (an island: add from a
palette, drag, resize, nest in container / tabs / accordion, every move
saved); components text, button, table, kanban, calendar, metric card,
charts, container, tabs, accordion, input; each a lazy fragment that
follows the live updates of its tables; page parameters in the address
for filtering across components; access by role.

What there is to build on:

- **No catalog tables yet.** ADR 6 leaves `page` and `component` to the
  package that needs them: a migration 19 (catalog v1 is frozen; only
  add). Into backup and restore as well (`no50kyear-ddl::backup` /
  `restore`), and skipped there before migration 19, as for scripts.
- **Addresses:** ADR 7 says later features go under `/w/{ws}/…`; pick
  `/w/{ws}/a/{app}/pages/{page}` and a fragment per component, all in
  `ROUTES` of the isolation suite.
- **Components reuse what is there:** a table is a saved view read through
  `Records::page`, a board or calendar is the view's kind, a chart and a
  metric go through `Records::groups` (as `view::chart` / `view::pivot`),
  so rules and filters decide as in a grid. Live updates: `live.js` and
  `GET /w/{ws}/events` (ids only; the fragment is fetched again).
- **Buttons as a page component** were left to 5.4 by 5.5:
  `scripts::button()` renders one; `nx.js` runs any `[data-nx-script]`.
- **Role lists** as on apps and fields (`structure::checked_roles`;
  none = everyone of the app, empty = administrators).
- **Definitions** are JSONB through versioned serde types
  (`no50kyear_core::document`), like `ViewDef` and `FormDef`.
- The canvas must keep to the CSP (nonce on its `<script>`, no inline
  handlers) and hold no data of its own; `assets/vendor/sortable.min.js`
  is vendored already (the board uses it).

Exit criteria of 0.4 that touch it: a dashboard page over several
Inventory tables with metric cards, a chart and a filtered table. Also
owed to 5.11: a button script in the sample app that makes a stock
movement and changes the item — the sample bundle
(`assets/samples/inventory.zip`, ignored test `make_the_inventory_bundle`)
must be made anew then, with the dashboard page.

## Waiting for the owner (not blocking)

Q111–Q125 are decisions taken in the packages, to confirm or overrule.
None stops 5.4.

## Things to remember that are easy to miss

- **Never chain a commit or push behind a test command.** Read the
  summary first. Run `cargo test --workspace --no-fail-fast`: without it
  the run stops at the first failing test binary.
- **A new migration** means: `MIGRATIONS` in `no50kyear-catalog/src/migrate.rs`;
  the count of `meta` tables in `no50kyear-catalog/tests/migrate.rs`; in
  `no50kyear-cli/tests/binary.rs` the lists `[1, …, n]`, `(at n)`,
  `migrations: n pending`, `error: n database migration`,
  `the database is at migration n`, `\"migration\":n`; the lists in
  `no50kyear-web/tests/upgrade.rs` (and the tables it drops);
  `manifest["migration"]` in `no50kyear-web/tests/backup.rs`. It must run
  twice without harm.
- **Pages carry the visitor's e-mail** (`data-nx-user` on the body), so a
  test that checks a page does not contain `example.org` must look for the
  address it means.
- The isolation suite GETs every route of `src/lib.rs` as a member; a
  stream must be left out, a fragment is in the exemption lists, `/_nx/`
  answers JSON 401 to nobody. Routes of `no50kyear_api::browser_router`
  are not in its table: they are tested in `tests/scripts.rs` and
  `tests/api.rs`.
- The first browser run after `cargo clean` is slow (9 minutes) and some
  tests time out; run it again before believing a failure.

## Environment

- Dev database: `podman start no50kyear-pg18`;
  `export DATABASE_URL=postgres://postgres:no50kyear@127.0.0.1:5440/postgres`.
- Browser tests: `cd e2e && npx playwright test` (about 1.5 minutes).
- `target/` was 52 GB at the end of this session (cleaned at the start of
  it); report it, ask before `cargo clean`.
- The owner watches token use: be economical, prefer a fresh session over
  a very long one.
