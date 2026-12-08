<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
# Where to continue

State of 2026-12-08. This is a short entry point. `docs/PROGRESS.md` stays
the full record (read its first paragraph and "Open questions"), and
`CLAUDE.md` holds the rules of the code base.

## The state

- **Released:** 1.3.1, the latest tag (`v1.3.1`, 2026-12-07). The GitHub
  release has the program for Linux x86_64 and aarch64 (also as Debian
  packages), Windows and macOS, with `SHA256SUMS`. The CI, Release and
  Platforms workflows are green.
- **Deployed:** 1.3.1 runs on the VM at https://no50kyear.bleiglanz.info
  (GCE `bleiglanzinfo`, zone `us-west1-b`). Before each upgrade the
  database was dumped to `/root/no50kyear-before-<version>.dump`. The
  steps, checks and rollback are in the maintainer's notes on the VM
  deployment.
- **Database:** 47 migrations. 1.3.0 and 1.3.1 added none.
- **Unreleased on `main`:** commit 0ebe4c5. It updates serde_json from
  1.0.154 to 1.0.157 because of two security advisories:
  - RUSTSEC-2026-0650: crafted JSON can overflow the stack.
  - RUSTSEC-2026-0649: one rarely used way of reading JSON skips
    validation.

  CI is green on it. The release files and the VM still have 1.0.154.

## What has been done

All steps of the plan in `docs/plan/` but step 4 are built. Each release
is described in `CHANGELOG.md`.

| Release | Contents |
|---|---|
| 0.1, 0.2 | Foundation: catalog, DDL engine, permissions as row-level security, grid, forms, import and export, history, files, PDF printing, live updates, boards, calendars |
| 0.4 – 0.9 | Field types, views (gallery, chart, pivot, Gantt, map), pages, browser scripts, comments, public links; automations, mail, webhooks, server scripts; components, documents area, bundles and templates, the data-model graph, the print canvas, branding |
| 1.0 | Connections, REST and MCP, synced tables, single sign-on, load tests, security review (`docs/security-review.md`), tested upgrades and platforms, the parity audit |
| 1.1 | The AI module (OpenAI API or Claude): proposals of tables and fields, a filter from a sentence, script drafts, `nx.ai` |
| 1.2 | Most of `docs/candidates.md`: release files for every platform, choice option icons, hidden navigation, restoring deleted records, sync deletions, more charts, Gantt critical path, form sections with conditions, more REST endpoints |
| 1.3 | The small gaps of the user guides, among them changing linked records in place and `no50kyear setup` |
| 1.3.1 | Fixes from an independent code review (`/code-review high`) |

The register of what is built and tested is `parity.csv`. What is not
built is listed in the user guides, under "Not built".

## Possible ways to proceed

Sorted by how soon they matter. None of them is decided yet.

1. **Release 1.3.2 with the serde_json update and deploy it.** This is
   small and needs no migration. It takes the same steps as 1.3.1:
   - Set the version and date the CHANGELOG.
   - Add 1.3.2 at migration 47 to `deploy/test-upgrade.sh` and
     `deploy/test-upgrade-all.sh`.
   - Run the upgrade test from 1.3.1. The binary is not kept in
     `~/.cache/no50kyear/` yet: copy it there from the 1.3.1 release
     first.
   - Run `deploy/release.sh` and push the tag.
   - Dump the database on the VM, then run `deploy/vm/deploy.sh`.

   Recommended. The server parses untrusted JSON, and RUSTSEC-2026-0650
   is about exactly that.
2. **Step 4, the importer from the generic Low Code Database** (4.1–4.8
   and spike S7, see `docs/PROGRESS.md`). This is the last part of the
   plan. It needs access to the product: an API key, or an export of
   real sample databases.
3. **The rest of the "Not built" list:**
   - AI: building an app in a conversation, sample data, `nx.ai` in
     server scripts.
   - Print layouts from Office or ODF templates. This needs a dependency
     decision, probably LibreOffice outside the binary.
   - Ready-made connectors.
   - Connections of an organization or of a person.
   - An MSI package. It was judged feasible but was not built.
   - Signed releases. The signing keys would be held by the owner.
4. **Housekeeping:**
   - `docs/candidates.md` is outdated: 1.2 and 1.3 built most of it, so
     it should be trimmed to what is left.
   - Old dumps on the VM (`/root/no50kyear-before-*.dump`) can be
     removed once they are no longer needed.
   - The decisions in `docs/PROGRESS.md` marked "to confirm or
     overrule" are still unconfirmed (Q111, Q129 onwards).

## Working on it

- Dev database: `podman start no50kyear-pg18`, then
  `DATABASE_URL=postgres://postgres:no50kyear@127.0.0.1:5440/postgres`.
- Checks before a commit:
  - `cargo fmt --all --check`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `scripts/check-spdx.sh`
  - `cargo test --workspace`
  - `cd e2e && npx playwright test`, after a change to markup.
- Read every failed test target before committing.
- Clean `target/` when it grows beyond 60 GB. Afterwards, restore the
  assets of v0.1.0 to `target/upgrade/src` for the upgrade test: take
  them from the local history clone in `~/.cache/no50kyear/hist` with
  `git -C ~/.cache/no50kyear/hist archive v0.1.0 assets`.
- Never publish that history or the old tags `v0.1.0` and `v0.2.0`.
- A new route goes into `ROUTES` in
  `crates/no50kyear-web/tests/isolation.rs`.
- A new message key goes into both `assets/i18n/en.toml` and `de.toml`.
- A new dependency outside `FINAL-project.md` §4.2 needs the owner's
  approval.
- `docs/plan/` is not edited.
- Ask the owner before every deployment.
