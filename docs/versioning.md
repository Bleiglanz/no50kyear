# Versions, compatibility and deprecation

What a release of No50kyear promises to keep, from 1.0 on, for the people
and programs that depend on it: the REST API, the `nx` API of scripts, the
formats of bundles and backups, stored definitions, settings and the
command line. Plan 8.8; the decisions are in `docs/PROGRESS.md`.

## Release numbers

Releases are numbered `MAJOR.MINOR.PATCH`.

- **PATCH** (1.0.1): fixes only. No migration that changes what is stored,
  nothing new to learn. Upgrade without reading more than the changelog.
- **MINOR** (1.1.0): new features. Migrations may add tables, columns and
  kinds of definitions. Everything this document lists as stable keeps
  working; something may be marked deprecated (below).
- **MAJOR** (2.0.0): may remove what was deprecated before, and may change
  what this document lists as stable. The changelog and the operator guide
  say what to do before the upgrade.

Before 1.0 (releases 0.1 to 0.9) none of this was promised; every one of
them can still be upgraded to 1.0 (operator guide, “Tested upgrades and
platforms”).

## Upgrades

- Every release migrates a database of every earlier release from 0.1.0
  on, in one `no50kyear migrate`. You never have to install the releases
  in between. `deploy/test-upgrade-all.sh` tests this for every release.
- Migrations only go forward. An older program refuses a database a newer
  one has migrated. The way back is the dump taken before, or the
  workspace backups `migrate` writes first (operator guide, “Going back”).
- A release may require a newer PostgreSQL only in a MAJOR release. 1.x
  needs PostgreSQL 18 or newer.

## What is stable

| What | Version mark | Kept within a major release |
|---|---|---|
| REST API (`docs/guide/api.md`) | `/api/v1/` in the path | paths, methods, parameters, fields of answers, error codes, how values of each field type are written |
| Inbound webhooks (`/hooks/…`) | — | path, signature, body, modes |
| Outbound webhooks | — | the JSON body sent and its signature header |
| `nx` in scripts (`docs/guide/scripting.md`) | the generated `nx.d.ts` | names, arguments and results of every function there, in the places it is offered (page, server, sandboxed component) |
| Bundles of an app and backups of a workspace | `format` in `manifest.json` (1) | a bundle or backup of any 1.x release is read by every later 1.x release |
| Stored definitions (views, forms, pages, print layouts, automations, syncs) | `v` in each document | read and upgraded in memory by every later release |
| Filter and condition expressions | ADR 3, `v` 1 | the node set and its meaning; the test vectors in `docs/spec` |
| Settings (`NO50KYEAR_…`, the TOML file) | — | names and meaning |
| Command line (`no50kyear …`) | — | subcommands, options, exit codes |
| Database roles and the readable views (`ws_<n>_v`) | — | role names; view and column names follow the internal names of tables and fields |

**Additions are not changes.** A minor release may add endpoints, optional
parameters, fields in answers, `nx` functions, keys in documents, settings
and subcommands. A client must ignore fields it does not know. A bundle or
backup written by a newer release may hold what an older one does not
understand; the older one refuses it (`restore.from_newer_release`) rather
than read it half.

**Not stable:** the HTML of the pages and their addresses below a
workspace (they may change in any release; link to records with the REST
API or with saved views), the `/_nx/…` endpoints that page scripts use
through `nx` (use `nx`, not the endpoints), the physical names `t_<n>` and
`f_<n>`, the schema `meta`, log lines, metrics other than those the
operator guide lists, and the look of the pages.

## Deprecation

Something stable is removed only like this:

1. A minor release marks it deprecated: in the changelog, in the guide
   where it is described, and where possible where it is used — the REST
   API answers with a `Deprecation` header, `nx.d.ts` marks the function
   `@deprecated` (the editor shows it struck through), a setting or option
   makes `doctor` and the start-up log say so.
2. It keeps working for the rest of that major release, and at least six
   months after the release that deprecated it.
3. The next major release may remove it. The changelog of that release
   lists what is gone and what replaces it.

A security fix may change behaviour in a patch release without this
notice, when keeping it would leave people exposed. The changelog says so.

## Versions of the REST API

A second version of the REST API (`/api/v2/`) would come only with a
major release, and `/api/v1/` would then stay for at least that major
release beside it, deprecated.
