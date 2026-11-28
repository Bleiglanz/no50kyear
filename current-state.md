# Current state — handover for 5.6, written 2026-11-28

For the next session. Read `CLAUDE.md` and `docs/PROGRESS.md` as always;
this file is only what is fresh and not obvious from them. Delete it when
5.6 is done.

## Where things stand

- Step 5 (release 0.4): 5.8, 5.1, 5.2, 5.3, 5.5 and 5.4 are done
  (Q121–Q126); 5.9 (AI) is postponed (plan amendment 6). Order from here:
  **5.6** → 5.7 → 5.11. Step 4 waits for the last iteration.
- Migrations are at 19 (`meta.page`, `meta.component`). The sample bundle
  has the dashboard page (exit criterion of 0.4).
- `server.imprint` (`NO50KYEAR_IMPRINT`) shows who runs the instance under
  the login. The owner wants their contact there on the VM: it goes into
  the VM's configuration at the next deployment, **never into the
  repository**. Nothing of 0.3 / 0.4 is deployed; ask before deploying.

## Next: 5.6 — bookmarks, comments, mentions, notifications (M)

The plan: bookmarks per user, listed on the workspace home; a comments tab
per record with mentions; a notification centre; a mail when SMTP is
configured (`no50kyear-auth::mail` writes mails by hand, see CLAUDE.md).
New tables need a migration 20 (ADR 6 names `bookmark`, `comment`,
`notification`), backup and restore (comments describe a workspace;
bookmarks and notifications belong to accounts — decide and record), the
isolation suite, and the read rule: a comment is seen only by who may read
the record (decide it in the database, not in the page).

## Owed to 5.11

A button script in the sample app that makes a stock movement and changes
the item, then the bundle made anew (ignored test
`make_the_inventory_bundle`).

## Things to remember that are easy to miss

- Never chain a commit or push behind a test command; run
  `cargo test --workspace --no-fail-fast`.
- A new migration: `MIGRATIONS`, the table count in
  `no50kyear-catalog/tests/migrate.rs`, the lists and numbers in
  `no50kyear-cli/tests/binary.rs`, `no50kyear-web/tests/upgrade.rs` (and
  the tables it drops), `manifest["migration"]` in
  `no50kyear-web/tests/backup.rs`.
- The i18n key test reads the sources: a new file with texts fails it
  until both catalogues have them.
- Another project's build sometimes shares the machine: runs are slower
  then, not broken.

## Environment

- Dev database: `podman start no50kyear-pg18`;
  `export DATABASE_URL=postgres://postgres:no50kyear@127.0.0.1:5440/postgres`.
- Browser tests: `cd e2e && npx playwright test`.
- `target/` was about 20 GB at the end of this session; report it, ask
  before `cargo clean`.
