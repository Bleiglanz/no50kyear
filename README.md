<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
# No50kyear

A self-hostable relational database you build without programming: tables,
fields and links between them, views, forms, permissions and printed
documents, made point and click in the browser and used by several people
at once — each seeing and changing what they are allowed to.

One program, one PostgreSQL database, nothing else to run.

> **A hobby project.** It is built for its author and a few friends, for
> fun and to learn; there is no company behind it and no commercial use
> planned. It works and is tested, but it is young: expect rough edges and
> back up your data.

## What it can do

- **Build** — organizations, workspaces and apps; tables with fields of
  twenty-six types (text, rich text, numbers, dates, times, durations,
  appointments, choices — also from another table —, people, e-mail,
  phone, web address, colour, icon, files, signatures, locations, links
  to one or many records, many-to-many), calculated fields and rollups.
  Changes of structure are planned, confirmed when they destroy
  something, logged, and run in the background on large tables. A graph
  of an app's data model shows its tables and links and makes new ones.
- **Work** — a grid that behaves like a spreadsheet (ranges, copy and paste
  from and to other spreadsheets, fill down, undo), a record form in a side
  panel with a form designer and conditions, history of every record with
  putting back an earlier value, search, import and export (CSV, XLSX,
  JSON), a documents area with folders and links to files.
- **Look** — saved views with filters built from a point-and-click
  condition builder (no formula language), sorting, grouping, totals and
  highlighting; boards (kanban), calendars, Gantt charts, maps,
  galleries, charts and pivot tables; pages of components arranged on a
  canvas.
- **Together** — what others change shows on open pages without a reload;
  comments with mentions, notifications, bookmarks, read-only links to a
  view. Roles and rules per table (read, create, edit, delete, with
  conditions on the record), limits on fields and apps — enforced by
  PostgreSQL itself, the same in pages, exports, files and the API.
  Sign-in with an optional second step (an authenticator app), or single
  sign-on through an OpenID Connect provider.
- **Automate** — automations of a table (when a record is made, changed
  or deleted, or on a schedule: set fields, make, change or delete
  records, refuse a change, send mails, attach a PDF, call a webhook, run
  a server script), outbound and inbound webhooks, and
  JavaScript: buttons, scripts in the browser and optionally on the
  server, custom components.
- **Print** — print layouts designed in the browser, with lists that go on
  over pages, totals and page numbers, as PDF, in German or English.
- **Share** — an app as a bundle to take to another workspace or
  instance, templates of an organization and a template gallery.
- **Connect** — a REST API with keys and an OpenAPI description (records,
  structure, scripts, pages, reports), an MCP server for AI assistants,
  connections to other services with tables synced from and to them,
  readable views in the database and an optional read-only database
  login for reporting tools.
- **Ask** (optional) — with a language model of your choice (one that
  speaks the OpenAI API, or Claude): tables and fields proposed from a
  description, a filter from a sentence, scripts written from a request,
  and `nx.ai` in page scripts. Off until a workspace's administrators
  switch it on; what it proposes is checked like your own input.
- **Run** — `setup`, `init`, `doctor`, `migrate`, `backup`, `restore`,
  `bundle` in the same program; nightly backups; on Linux, Windows and
  macOS: a container image, a Debian package, a systemd unit, a Windows
  service and a launchd unit; metrics for Prometheus.

The interface is in German and English. A sample workspace ("Inventory":
items, suppliers, purchase orders, stock movements) can be installed with
one click to look around. `CHANGELOG.md` lists everything per release;
`parity.csv` is the register of features: what is built, the tests that
hold it, and where it differs.

## How it is built

```
browser ── HTML + htmx ──► axum ──► services ──► PostgreSQL 18
   ▲   live updates (SSE)   │          ├─► background jobs (same program)
   └────────────────────────┘          └─► files (directory or S3)
```

- **Rust**, one binary `no50kyear` with subcommands. The web interface is
  rendered on the server (maud) and made dynamic with htmx and a few small
  plain JavaScript islands (the grid, boards, maps, the rich text editor).
  No single-page app, no build step for the frontend: everything is
  embedded in the binary.
- **PostgreSQL is the only store**: data, catalog, sessions, jobs, caches.
  Every user table is a real table and every field a real column, so the
  data stays readable with any SQL tool.
- **Permissions are row-level security.** Requests run as a database role
  that cannot bypass it; rules are compiled into policies. Conditions are
  a JSON expression tree, compiled to SQL and evaluated in Rust and in the
  browser against one shared set of test vectors.
- **PDFs** are made in the process with Typst, from layouts whose texts
  only ever reach it as data.

The decisions behind this are written down in `docs/adr/` (eleven
decision records) and `docs/plan/` (the concept and the plan per step).

## Trying it

With podman or docker, the program and PostgreSQL in two containers:

```
cargo build --release --locked --target x86_64-unknown-linux-musl -p no50kyear-cli
podman build -t no50kyear -f deploy/Containerfile .
mkdir deploy/secrets
head -c 18 /dev/urandom | base64 > deploy/secrets/pg_superuser
echo 'a password of at least ten characters' > deploy/secrets/admin_password
cd deploy && podman-compose up -d        # or: docker compose up -d
```

Then open http://127.0.0.1:8080 and sign in as `admin@example.org`. Make
an organization under "Admin", and install the sample on its page.

Without building anything: every release on GitHub has the program for
Linux (x86_64 and aarch64, also as Debian packages), Windows and macOS.
With a PostgreSQL 18 running, `no50kyear setup` installs it by questions
— configuration file, database, first administrator, and on Windows the
service. On Debian and Ubuntu the package's `setup-local.sh` does all of
it, PostgreSQL included.

Against a PostgreSQL 18 of your own, with the Debian package, or on a VM
behind nginx: see `deploy/README.md`, `deploy/vm/README.md` and the
operator guide.

## Documentation

| | |
|---|---|
| `docs/guide/user.en.md`, `user.de.md` | user guide: building and using a workspace |
| `docs/guide/operator.md` | operator guide: installing, settings, upgrading, backups |
| `docs/guide/api.md` | REST API reference |
| `docs/guide/scripting.md` | scripting reference: `nx` in pages, components and server scripts |
| `docs/versioning.md` | versions, compatibility and deprecation |
| `docs/candidates.md` | what could come after 1.0, not decided |
| `CHANGELOG.md` | what changed per release |
| `parity.csv` | what is built and tested, and the known differences, feature by feature |
| `docs/PROGRESS.md` | the state of the work and every decision taken on the way |
| `docs/adr/`, `docs/spec/` | decision records; the expression format with its test vectors |
| `docs/plan/` | the concept and the plan, step by step up to 1.0 |

## Developing

Needs Rust (the version in `rust-toolchain.toml`) and a PostgreSQL 18
whose superuser the tests may use; every test gets a database of its own.

```
podman run -d --name no50kyear-pg18 -p 127.0.0.1:5440:5432 \
  -e POSTGRES_PASSWORD=no50kyear docker.io/library/postgres:18
export DATABASE_URL=postgres://postgres:no50kyear@127.0.0.1:5440/postgres

cargo test --workspace                     # unit and integration tests, against real PostgreSQL
cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && scripts/check-spdx.sh
cargo run -p no50kyear-cli -- serve        # configuration: NO50KYEAR_* variables or --config FILE
cd e2e && npx playwright test              # browser tests in Chromium and Firefox (see e2e/README.md)
```

`deploy/test.sh` checks the container image, `deploy/test-tls.sh` TLS to
the database, `deploy/test-upgrade.sh` the upgrade from the binaries of
earlier releases, `deploy/test-platforms.sh` the package on Debian and
Ubuntu; the workflow `platforms.yml` runs the service on Windows and
macOS.
`CLAUDE.md` holds the rules of the code base — what is easy to get wrong,
and the layering — and is worth reading before a change. Much of the code
is written with Claude Code, which reads that file.

The crates under `crates/`: `core` (types, expressions, messages, no I/O),
`catalog` (connections, migrations, the catalog and its cache), `auth`,
`jobs`, `files`, `ddl` (the only place that changes structure), `query`
(SQL for user tables), `records` (the record service), `pdf`, `script` (the
scripts of apps), `web` (pages),
`api` (REST and MCP) and `cli` (the binary).

## Licence

Dual-licensed under MIT (`LICENSE-MIT`) or Apache 2.0 (`LICENSE-APACHE`),
at your option. Vendored browser libraries and fonts keep their own
licences, listed in `assets/vendor/THIRD-PARTY.md`.
