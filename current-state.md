# Current state — handover for 5.7, written 2026-11-28

For the next session. Read `CLAUDE.md` and `docs/PROGRESS.md` as always;
this file is only what is fresh and not obvious from them. Delete it when
5.7 is done.

## Where things stand

- Step 5 (release 0.4): 5.8, 5.1, 5.2, 5.3, 5.5, 5.4 and 5.6 are done
  (Q121–Q127); 5.9 (AI) is postponed (plan amendment 6). Order from here:
  **5.7** → 5.11. Step 4 waits for the last iteration.
- Migrations are at 20 (notifications, bookmarks, `ws_<n>.comment` with
  policies per table made by the engine).
- `server.imprint` (`NO50KYEAR_IMPRINT`) shows who runs the instance under
  the login. The owner wants their contact there on the VM: it goes into
  the VM's configuration at the next deployment, **never into the
  repository**. Nothing of 0.3 / 0.4 is deployed; ask before deploying.

## Next: 5.7 — read-only public view links (M)

The plan: `nx.share.view()` and a switch per view — a signed token,
optional expiry, revoke; a **synthetic read-only principal** with its own
RLS identity limited to that view's table, fields and filter; a rate
limit; attachments only if enabled per link. Exit criterion of 0.4: a
public link shows exactly the view's rows and fields and nothing else
(negative tests). `meta.usr.kind` already allows `public_link`, and
`meta.session.kind` too (catalog v1) — that is the place to start.
Everything a link answers must go through the same services as the pages,
with that principal; think about the isolation suite and the CSP first.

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
