# Current state — handover written 2026-11-25, updated 2026-11-26

For the next session. Read `CLAUDE.md` and `docs/PROGRESS.md` as always;
this file is only what is fresh and not obvious from them. Delete it when
its points are done.

## Where things stand

- Updated 2026-11-26: release 0.2.0 is done (step 3 done,
  Q120). Next is step 5; step 4 waits for the last iteration.
- Last local runs: 381 Rust tests, 40 browser tests (Chromium and
  Firefox), `deploy/test-upgrade.sh` (31 checks from the 0.1.0 binary),
  fmt, clippy, SPDX clean.
- Migrations are at 14 (14: `meta.print_layout`).

## Do first

1. **CI does not run:** since the 3.4 commit GitHub refuses to start the
   jobs ("recent account payments have failed or your spending limit
   needs to be increased"). The owner has to settle the billing; until
   then everything is checked locally only. `cargo-deny` is not installed
   for good: `cargo install cargo-deny --locked --root <scratch dir>` and
   run it from there (about two minutes to build).
2. **An unexplained browser failure, seen once:** in one full run
   `05-live-updates` failed in Firefox (and `06-board` after it, which
   needs the record 05 makes). Many later full runs passed. If it comes
   back, keep `e2e/.state/results` of that run before running anything
   else.
3. The flake of `one_workspace_cannot_take_all_workers` (no50kyear-jobs)
   is fixed in the test (its jobs wait for each other now, Q117 h). If it
   fails again, the limit itself may be wrong.

## Waiting for the owner (not blocking)

- **Q112** — licence exception for `webpki-root-certs`
  (`CDLA-Permissive-2.0`, only with the `s3` feature).
- **Q113** — decisions of 3.1; the one that changes behaviour most: new
  records are announced above the grid, not pushed into it.
- **Q114** — decisions of 3.2; the one that changes behaviour most: a move
  within a column is not a record change, so other pages do not see a
  reorder until something else changes.
- **Q116** — decisions of 3.4; the editor (own script) is confirmed; open:
  a field becomes rich text only while its table is empty.
- **Q117** — decisions of 3.5; the ones that change behaviour most: the
  text form `address (lat, lon)` for cells, export and import, and type
  changes to or from location only on empty tables. PostGIS (spatial
  index, "within distance") is deferred by the owner's choice.
- **Q115** — decisions of 3.3; the ones that change behaviour most: a
  record of several days is an entry on each day (no bar across), and
  the week has no hour grid.

## Things to remember that are easy to miss

- **Never chain a commit or push behind a test command.** Run the tests,
  read the summary, then commit in a separate command. It went wrong
  twice (memory note `read-test-results-before-commit`).
- A new migration means: `MIGRATIONS` in `no50kyear-catalog/src/migrate.rs`;
  in `crates/no50kyear-cli/tests/binary.rs` the lists `[1, …, n]`,
  `(at n)`, `migrations: n pending`, `error: n database migration`,
  `the database is at migration n`, `\"migration\":n`; the lists in
  `crates/no50kyear-web/tests/upgrade.rs`; `manifest["migration"]` in
  `crates/no50kyear-web/tests/backup.rs`. And the migration must run
  twice without harm (the upgrade test re-applies 7…n): `IF NOT EXISTS`,
  or a `DO` block that looks first.
- A new system column on user tables also touches: `engine` (CREATE TABLE,
  `table_grants`), a migration for the tables there are, `backup.rs`
  (column list), `restore.rs` (the `match column` arms), and the helpers
  in `crates/no50kyear-ddl/tests/engine.rs` (`attnum > 9`, the shape
  string) and the `len() > 8` in the backup test.
- The isolation suite GETs every route as a member: a route that streams
  (`/w/{ws}/events`) must be left out there (`EVENTS`), a route that
  answers a fragment is in the two exemption lists, and a route that needs
  special data needs it in `world()` (the board view `board` is made
  there).
- Scripts under `assets/js` cannot import each other (each has its own
  hashed address); they talk through events on `document`.
- A browser test that drags must keep the target in sight (07 uses the
  week span for that: in a month the last row is below the window).
- 3.8 owes: a kanban view and a calendar in the sample app, which means
  making `assets/samples/inventory.zip` anew (ignored test
  `make_the_inventory_bundle`).
- Moved to 0.2 earlier and still open: help boxes on the builder pages for
  rules, filter builder, view settings, import; a `doctor` line for
  read-only database logins; the slow permissions test with 20 000 users.

## Environment

- Dev database: `podman start no50kyear-pg18`;
  `export DATABASE_URL=postgres://postgres:no50kyear@127.0.0.1:5440/postgres`.
- Browser tests: `cd e2e && npx playwright test` (about a minute; they
  drop and remake the database `no50kyear_e2e`).
- `target/` was 47 GB at the end of this session; report it, ask before
  `cargo clean`.
- The owner watches token use: be economical, and prefer a fresh session
  over a very long one. `/restart` could not save the last session
  (60 MB transcript); cause unknown.
