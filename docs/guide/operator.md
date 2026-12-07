# Operator guide (0.9)

For whoever installs and runs No50kyear. What people do inside it is in
the user guide (`user.en.md`, `user.de.md`). What is built and what is
not is in `parity.csv`; `docs/PROGRESS.md` has the decisions behind it.

No50kyear is one program, `no50kyear`, and one PostgreSQL database.
There is nothing else to run: no cache, no queue, no search server.

## What you need

- PostgreSQL 18 or newer. `no50kyear doctor` refuses older servers.
- The extensions `pg_trgm` and `btree_gist` (both come with PostgreSQL).
- A directory for uploaded files and for backups.
- For mails (invitations, mentions in comments): an SMTP server. Without
  one, invitations are links that the page shows, and mentions are told
  only on the notifications page.

## Install

### In containers

`deploy/README.md` has the commands: build the image, write two secrets,
`podman-compose up -d` (or `docker compose up -d`). The image runs
`no50kyear serve --init`, which prepares the database on every start and
then serves. `deploy/test.sh` does the same and checks the result.

### From the archive or the Debian package

A release (from 1.2 on GitHub, attached to the release of its tag) has
the program for Linux on x86_64 and aarch64, Windows on x86_64 and macOS
on Apple silicon, each able to keep files in a directory or an S3 bucket,
with their SHA-256 checksums in `SHA256SUMS` (the files are not signed).
`no50kyear doctor` names what a program was built with in its line
`build`. For Linux on x86_64 (aarch64 alike, `arm64` for the package):

- `no50kyear-<version>-x86_64-unknown-linux-musl.tar.gz`: the static
  program, which needs nothing installed, with the systemd unit, the
  container files and the guides.
- `no50kyear_<version>-1_amd64.deb`: the same program as `/usr/bin/no50kyear`,
  the unit, a configuration file `/etc/no50kyear/no50kyear.toml` to fill
  in, the guides under `/usr/share/doc/no50kyear`, and a system user
  `no50kyear`. Installing it starts nothing: prepare the database
  (below), then `systemctl enable --now no50kyear`. Removing it leaves
  the data in `/var/lib/no50kyear` and the database alone.

On Debian 12 or 13 and Ubuntu 22.04 or 24.04, with PostgreSQL 18 on the
same machine, the package carries a script that does all of it:

    sudo dpkg -i no50kyear_<version>-1_amd64.deb
    sudo ADMIN_EMAIL=you@example.org /usr/share/no50kyear/setup-local.sh

It installs PostgreSQL 18 from apt.postgresql.org if it is not there,
makes the three role passwords (files in `/etc/no50kyear` that only the
group `no50kyear` reads), writes the configuration, makes roles and
database through the local socket as `postgres` (no superuser password
anywhere), runs `init` as the service's user, and enables and starts the
service. The first administrator's password is in
`/etc/no50kyear/admin-password`, readable by root only: sign in with it
and change it. `PUBLIC_URL` and `LISTEN` set those two settings. It can
run again without harm. Then put a reverse proxy with TLS in front
(“Settings” below).

**Without a network** (air-gapped): install `postgresql-18` from your own
mirror first, copy the package over, and run the same two commands. Nothing
else is fetched, neither while installing nor while it runs: the pages
load their scripts, styles, fonts and the editor from the program itself.
A map needs a tile source you name (“Maps”).

**By questions** (since 1.3, every platform): with PostgreSQL 18 running
and the program in place, `no50kyear setup` asks for the data directory,
the address to listen on, the database server and name, a superuser for
that one run and the first administrator's address. It writes the
configuration file (no password in it; `--config` names where, else it
asks, defaulting to `/etc/no50kyear/no50kyear.toml`,
`/usr/local/etc/no50kyear/no50kyear.toml` or
`C:\ProgramData\no50kyear\no50kyear.toml`), runs `init` (the role
passwords are made and kept in the data directory), prints the first
administrator's generated password once, and on Windows offers to
install the service. The superuser's password is typed visibly; set
`NO50KYEAR_DB_SUPERUSER_PASSWORD` before to avoid that. It refuses to
write over a configuration file that is there. The answers can come
from a pipe, one line each.

Releases before 1.2 have the Linux x86_64 files only; to build the
program yourself: `cargo build --release --locked -p no50kyear-cli --features s3`
(without the feature: no S3) with the
Rust version `rust-toolchain.toml` names.

#### macOS

With PostgreSQL 18 (for example `brew install postgresql@18`), the program
in `/usr/local/bin`, and the launchd unit of `deploy/launchd`:

    sudo dscl . -create /Groups/_no50kyear PrimaryGroupID 450
    sudo dscl . -create /Users/_no50kyear UniqueID 450
    sudo dscl . -create /Users/_no50kyear PrimaryGroupID 450
    sudo dscl . -create /Users/_no50kyear UserShell /usr/bin/false
    sudo dscl . -create /Users/_no50kyear NFSHomeDirectory /usr/local/var/no50kyear
    sudo install -d -o _no50kyear -g _no50kyear -m 700 /usr/local/var/no50kyear
    sudo install -d -o _no50kyear -g _no50kyear -m 750 /usr/local/var/log/no50kyear

Write `/usr/local/etc/no50kyear/no50kyear.toml` (owned by root, group
`_no50kyear`, mode 640) with `server.data_dir = "/usr/local/var/no50kyear"`
and the database, run `no50kyear --config … init` once as `_no50kyear`
with a superuser for that one run (`NO50KYEAR_DB_SUPERUSER`,
`…_PASSWORD`): it makes the role passwords and keeps them in the data
directory, where the service finds them without the superuser. Then

    sudo install -m 644 org.no50kyear.server.plist /Library/LaunchDaemons/
    sudo launchctl bootstrap system /Library/LaunchDaemons/org.no50kyear.server.plist

The log is `/usr/local/var/log/no50kyear/no50kyear.log` (launchd opens it
as `_no50kyear`, hence the directory of its own); `launchctl kickstart -k
system/org.no50kyear.server` restarts it. The workflow “Platforms” of the
repository does exactly this on a Mac of GitHub's.

#### Windows

PostgreSQL 18 from its Windows installer, then the program from a
configuration file like the one above (paths in single quotes, so that
backslashes stay as they are): `no50kyear --config … init` once. Then,
in a console run as administrator, make it a service:

    no50kyear --config C:\ProgramData\no50kyear\no50kyear.toml service install
    icacls C:\ProgramData\no50kyear /grant "NT SERVICE\no50kyear:(OI)(CI)M"
    sc.exe start no50kyear

`install` registers the program where it is, with that configuration:
started at boot, restarted after a failure, running as the virtual
account `NT SERVICE\no50kyear` (`--account` names another). That account
must read the configuration and the password files and write the data
directory — the `icacls` line gives it that when they are all below one
directory, as here. The service migrates the database, then serves, like
the systemd unit; its log is appended to `no50kyear.log` in the data
directory. `sc.exe stop no50kyear` stops it; `no50kyear --config …
service uninstall` stops and removes it and leaves the data and the
database. To upgrade, stop it, replace the program at the same path and
start it. In a console, `no50kyear --config … serve` runs it as before.
The workflow “Platforms” installs, starts, uses, stops and removes the
service on Windows.

### Against a PostgreSQL of your own

No50kyear uses three roles and never a superuser while it runs:

| Role | Used for |
|---|---|
| `no50kyear_owner` | owns the tables; changes of structure, migrations, maintenance |
| `no50kyear_app` | every request of a user; bound by row-level security |
| `no50kyear_auth` | logins, sessions, memberships, invitations |

Either give `no50kyear init` a superuser once (`NO50KYEAR_DB_SUPERUSER`,
`NO50KYEAR_DB_SUPERUSER_PASSWORD`), or let a database administrator run
what `no50kyear init --print-sql` prints and then run `no50kyear init`
without one. `init` creates the first administrator from
`NO50KYEAR_ADMIN_EMAIL` and `NO50KYEAR_ADMIN_PASSWORD` while there is no
user.

Then:

    no50kyear doctor     # configuration, database, migrations, privileges, disk
    no50kyear serve      # the web server and the job workers

`deploy/systemd/no50kyear.service` and
`deploy/launchd/org.no50kyear.server.plist` run it as a service; both are
tested on clean systems (“Tested upgrades and platforms”).

### Settings

Settings are environment variables (`NO50KYEAR_…`) or the same names in
a TOML file (`--config`, `NO50KYEAR_CONFIG`, or
`/etc/no50kyear/no50kyear.toml`). Every secret can be given as
`NAME_FILE` with a path instead. The table of all settings is in
`deploy/README.md`; `no50kyear doctor` prints what is in effect, without
secrets.

The ones to decide on a real installation:

- `NO50KYEAR_PUBLIC_URL` — the address people use. Needed for links in
  mails and for single sign-on.
- `NO50KYEAR_LISTEN` — default `127.0.0.1:8080`. Put a reverse proxy with
  TLS in front and name it in `NO50KYEAR_TRUSTED_PROXIES`. Open pages keep
  a stream of events (`/w/…/events`, live updates): the proxy must not
  buffer it (nginx: `proxy_buffering off;` for that path, or it honours the
  answer's `X-Accel-Buffering: no`) and should let a silent connection
  live at least 30 seconds — the server writes every 20. With HTTP/2
  between browser and proxy, many open tabs share one connection.
- `NO50KYEAR_DB_TLS` — `verify` for a database on another machine.
- `NO50KYEAR_FILES_DIR`, `NO50KYEAR_FILES_MAX_MB` — where uploads go and how
  large one may be. An import file is an upload too.
- `NO50KYEAR_BACKUP_DIR`, `NO50KYEAR_BACKUP_KEEP` — see "Backup".
- `NO50KYEAR_MAP_TILES`, `NO50KYEAR_MAP_ATTRIBUTION` — see "Maps".
- `NO50KYEAR_METRICS_LISTEN` — see "Metrics".
- `NO50KYEAR_IMPRINT` (`server.imprint`) — who runs the instance and how
  to reach them, shown under the login as written (up to 1 000 characters;
  line breaks are kept). Some laws want a site to say so — in Germany the
  imprint duty of § 5 DDG, which usually asks for a postal address as
  well as a name and an e-mail address. Without it nothing is shown.

## Running it

- `no50kyear serve` runs the web server and the job workers in one
  process. `no50kyear worker` runs workers only, for a second machine or
  process; both can run side by side.
- `GET /healthz` answers while the server is up. `no50kyear doctor
  --alive` is the health check of the container.
- Logs go to standard output, one JSON object a line. A request has an
  id that also stands in the error page a user sees ("Reference: …").
- Jobs (index builds after a change of structure, thumbnails, large
  imports and exports, the nightly backup and cleanup) are rows of the
  database. Administrators of a workspace see theirs under "Background jobs",
  counted by state, can start a failed one again and take one that waits
  out of the queue (written into the audit log). Scheduled automations
  are schedules of the job queue too (`automations.scheduled`): the
  scheduler of each worker process puts them in the queue at their time.

## Metrics

With `NO50KYEAR_METRICS_LISTEN` (for example `127.0.0.1:9187`),
`no50kyear serve` answers `GET /metrics` there in the text format of
Prometheus: requests by route pattern, method and status class with how
long they took (`no50kyear_http_request_duration_seconds`), connections
of the three database pools (`no50kyear_db_pool_connections`), jobs by
state (`no50kyear_jobs`), open streams of live updates
(`no50kyear_sse_connections`), whether the database answered
(`no50kyear_up`) and the version (`no50kyear_build_info`). It is never on
the address of the pages and has no login: keep it on an address that only
the collector reaches. A `no50kyear worker` process has no metrics of its
own.

## Upgrade

0. Take a dump of the database (`pg_dump -Fc`, see “Backup”): it is the
   way back (below).
1. Stop the server.
2. Replace the program.
3. `no50kyear migrate`. It writes a backup of every workspace first
   (into the backup directory) and then applies the migrations that are
   pending. `--no-backup` skips the backup; `--check` only says what is
   pending.
4. Start the server. It refuses to start while migrations are pending.

`no50kyear serve --init` (the container) migrates on start, without a
backup: take one before you change the image.

Migration 7 of 0.1 adds a search column to every table and fills it, and
migration 9 adds constraints to existing columns: on a large installation
`migrate` takes as long as that takes. Where existing values do not fit
the type of their column (written past the pages, with SQL), migration 9
says so in a notice and leaves that one constraint unvalidated.

### Going back

A migration is not undone by a newer program, and an older program
refuses a database a newer one has migrated (“the database is at
migration …, this release knows only up to …”). Two ways back, both
tested for every release by `deploy/test-upgrade-all.sh`:

- **The whole instance:** stop the server, drop the database and restore
  the dump taken before (`pg_restore --create -d postgres before.dump`,
  as a superuser), put the old program back and start it. Everything is as
  it was before the upgrade; what was done since is lost.
- **One workspace:** `migrate` wrote a backup of every workspace before it
  changed anything (`before-migration-<n>-<time>/` in the backup
  directory). The old program reads them: `no50kyear restore FILE
  --organization N --as ADMIN` on an instance of the old release.

### Tested upgrades and platforms

`deploy/test-upgrade-all.sh` takes a database made by the program of each
release — 0.1.0, 0.2.0, 0.4.0, 0.5.0, 0.6.0, 0.7.0, 0.8.0, 0.8.1, 0.9.0 —
with the sample and 20 000 more items with history, migrates it with this
program, checks that records, views, forms, translations, history and rules
are unchanged and that what later releases bring works on it, and goes back
both ways above.

| Platform | How it is tested | Service |
|---|---|---|
| Debian 12, 13; Ubuntu 22.04, 24.04 (x86_64) | `deploy/test-platforms.sh`: the package and `setup-local.sh` in a container that boots systemd and has no network | systemd, restart and reboot |
| Container (podman, Docker) | `deploy/test.sh`, `deploy/test-tls.sh` | the container's |
| macOS (Apple silicon) | workflow “Platforms”, a GitHub Mac | launchd |
| Windows | workflow “Platforms”, a GitHub Windows machine | none yet (Q160) |
| Linux aarch64 | built by CI, not run | — |

A Debian VM runs an instance with the package and the systemd unit since
0.4.

### From 0.1 to 0.2

The steps are the same. Migrations 11 to 14 add a trigger for live
updates, a column for the places of cards on boards (to every table; it
starts empty), the type of a location and the table of print layouts;
none of them rewrites a table. Records, views, form layouts, rules and
history stay as they were (`deploy/test-upgrade.sh` checks that with the
binary of 0.1.0).

Two things are new for operators. Pages follow changes through a stream
(`/w/<n>/events`) that a reverse proxy must not buffer (see "Settings"
above). And PDFs are made inside the program with the fonts it carries,
which makes it about 40 MB larger; nothing is installed for it.

### From 0.2 to 0.4

The steps are the same. Migrations 15 to 21 add tables — second factors
and recovery codes, scripts and their versions, pages and components,
notifications, bookmarks, public links — and, in the schema of every
workspace, the table of comments with a policy per table; none of them
rewrites a table of records. `deploy/test-upgrade.sh` migrates a database
made by the binary of 0.1.0 to this one and checks the records, views,
rules and history before and after.

New for operators, all optional: who runs the instance under the login
(`server.imprint`), metrics on an address of their own
(`server.metrics_listen`), the addresses scripts may call
(`http.allow`, nothing by default), and public links under `/p/…`,
whose secret is the address — see "Public links" below for what a reverse
proxy should not log.

### From 0.4 to 0.5

The steps are the same. Migrations 22 to 30 add tables — automations and
their versions, the automation principal of each workspace, the log of
their runs, webhooks out and in and their logs, the addresses of members
for mail — a column of scopes on sessions (API keys), a trigger on
automations that keeps their schedules, and the script kind “server”;
none of them rewrites a table of records. `deploy/test-upgrade.sh`
migrates a database made by the binary of 0.1.0 to this one, and one made
by 0.4.0, and checks what was there before and after.

New for operators, all optional:

- Mail (`[mail]`, see “Mail” below) is now also used by automations;
  `mail.per_hour` limits it per workspace. Administration → Mail server
  sends a test mail.
- `http.allow` (`NO50KYEAR_HTTP_ALLOW`) is the new name of
  `scripts.http_allow`, which still works; outbound webhooks call only
  those addresses.
- Inbound webhooks are calls to `/hooks/…` on the public address.
- Server scripts are built in and off; `scripts.server` switches them on
  (see “Server scripts”). The release archive's binary still needs no
  library.
- `[automations] depth` and `actions` bound what one write sets going.

### From 0.5 to 0.6

The steps are the same. Migrations 31 and 32 widen the list of view kinds
by the Gantt chart and the map; nothing else changes in the database.
`deploy/test-upgrade.sh` migrates databases made by the binaries of
0.1.0, 0.4.0 and 0.5.0 to this one.

Map views draw with the tiles of `[map]` (see “Maps”), like the map in
the record form; without them a map view lists the places in a table.
`no50kyear restore` has `--adopt` for a sample or template.

### From 0.6 to 0.7

The steps are the same. Migration 33 widens the kinds of scripts and of
page components by custom components and adds their template, CSS, props
and sandbox to drafts and versions; migration 34 adds the documents
area: the tables `meta.folder` and `meta.file_share`, two columns of
`meta.document` (its folder and the text found in it) with an index on
that text, which is built while the migration runs — on an instance with
very many files, run `no50kyear migrate` by hand before the service
starts. `deploy/test-upgrade.sh` migrates databases made by the binaries
of 0.1.0, 0.4.0, 0.5.0 and 0.6.0 to this one.

Files uploaded before 0.7 have no text to search until they are restored
or uploaded again; their names are searched. A link to a file
(`/f/…`) works without a session: keep the address out of logs of a
proxy in front of No50kyear, as for `/p/…`. A sandboxed custom component
is served with its own Content Security Policy; a proxy must pass it on
unchanged.

### From 0.7 to 0.8

The steps are the same. Migration 35 adds the table `meta.template`, the
templates of an organization; nothing else changes in the database, and
where a table stands in the data-model graph is kept in its settings.
`deploy/test-upgrade.sh` migrates databases made by the binaries of
0.1.0, 0.4.0, 0.5.0, 0.6.0 and 0.7.0 to this one.

`no50kyear bundle export` and `bundle import` are new (see “App bundles”
below). A template is a bundle kept in the database; a template with
records and files can be large, and it is in no workspace's backup — the
backup of the whole instance has it. A sample installed before 0.8
looked at its automation's choice options by the numbers of the backup:
install it again or restore it once to have them right.

### From 0.8 to 0.9

The steps are the same. Migration 36 adds three columns to
`meta.organization` (its branding and logo); nothing else changes in the
database. `deploy/test-upgrade.sh` migrates databases made by the
binaries of every release to this one (“Tested upgrades and platforms”).

New for operators: the administrators of a workspace see its backups on
the page “Backups” (see “Backup” below) and can restore one from there;
the page needs the backup directory the nightly job uses
(`backup.dir`). An organization's logo is kept in the database, at most
200 KB, and is not in a workspace's backup. The pages look new (liquid
glass); a proxy needs no change.

### From 1.1 to 1.2

The steps are the same. Migrations 45 to 47 add an icon to choice
options, a switch to hide an app's navigation, a count of deletions to
the runs of synced tables, and let the history trigger leave out tables
whose history an administrator switched off; nothing is rewritten, and
the history kept so far stays. The release files now include Windows,
macOS and Linux on aarch64, all with S3 support.

### From 1.2 to 1.3

The steps are the same; there is no migration. New for operators:
`no50kyear setup` installs by questions (“Install”), and server scripts
can make HTTP requests (`nx.http`, through the queue and
`http.allow` like page scripts).

1.3.1 has fixes only and no migration.

## Backup

There are two kinds, and you want both.

**The whole instance** is PostgreSQL's business: `pg_dump`, base backups
and WAL archiving work as for any database. Add the directory of uploaded
files. This is the backup for a lost machine.

**One workspace** is what No50kyear writes itself: structure, records,
history and files in one archive.

    no50kyear backup <workspace> [--out FILE]

Without `--out` it goes into the backup directory. A job writes every
workspace there each night (02:53 UTC) and keeps the newest
`NO50KYEAR_BACKUP_KEEP` of each. Since 0.9 the administrators of a
workspace see these archives on its page “Backups”, where they write one
at once, download one, restore one as a new workspace or put it in the
place of the workspace — the same restore as the command's, in their name.
A backup written there counts towards the newest that are kept.

### Restore

As a new workspace, beside what is there:

    no50kyear restore FILE --organization <n> --as <address> [--name NAME] [--adopt]

In the place of what a workspace holds:

    no50kyear restore FILE --replace <workspace> --as <address>

`--as` names the person in whose name it happens: an administrator of the
organization for a new workspace, an administrator of the workspace for
a replacement. The same checks apply as in the pages, and the logs name
that person.

`--adopt` makes the new workspace the restoring person's, as the button
that installs a sample does: everything the backup attributes to
someone is attributed to them, and nobody else becomes a member or a
placeholder. Use it for a sample or a template, not to move a workspace
with its people.

A replacement keeps the workspace's number and name, its members with
their roles, its API keys and its database login. Its apps, tables,
records, history, views, forms, rules and files are those of the backup
afterwards. It is one transaction: a restore that fails leaves the
workspace as it was.

What a restore does with what it finds:

- Records keep their numbers. Tables and fields get new internal numbers;
  addresses use names and stay.
- People are matched by their account, then by their e-mail address. A
  person the instance does not know becomes a placeholder that cannot
  log in (with `--adopt`: everything is the restoring person's).
- A custom role that the organization does not have is left out of rules
  and field permissions; the command says which.
- What was in the trash comes back in the trash.
- Not restored: memberships of a replaced workspace (they stay as they
  are), custom role assignments, API keys, thumbnails.

Restoring into another instance follows the same code and has not been
run on a second machine yet.

### App bundles (since 0.8)

The bundle of one app — its definitions, and with `--data` its records
and their files — is the same kind of archive, with `"kind": "app"` in
its `manifest.json` and the scripts once more as files under `scripts/`
to be read. It names nobody (see the user guide).

    no50kyear bundle export <workspace> <app> --out FILE [--data] --as <address>
    no50kyear bundle import FILE --workspace <n> [--name NAME] --as <address>
    no50kyear bundle import FILE --workspace <n> --into <app> --as <address>

Both for an administrator of the workspace. An import makes a new app
and attributes everything to the importing person; it is refused if a
table of the bundle has the internal name of a table that is there.
`no50kyear restore FILE --organization <n> --as <address> --adopt`
makes a bundle a workspace of its own, named after the app; a bundle
replaces no workspace (`--replace` refuses it). With `--into` the bundle
is written over an app that is there, as the page does after its
comparison (new tables and fields, definitions of the same names; nothing
removed, no records); the command prints what it added and changed.

## Large imports and exports

An import of more than 20 000 rows and an export of more than 20 000
records are done by a job; the page shows how far it is. They need a
running worker (`serve` has one). Limits: 500 000 rows or records, an
import file of 100 MB and within `NO50KYEAR_FILES_MAX_MB`. An export file
is kept for one day. Whatever its size, a file may give at most 10 million
cells and 256 MB of text, and a workbook may hold at most 1 GB unpacked; a
process reads at most two files at a time.

## Size and measured numbers

Measured for 0.9 with `scripts/load-test.sh` (the tool
`crates/no50kyear-load`) on one machine with 8 cores and 32 GB, the
database, the server and the tool together (PostgreSQL 18 in a
container, `shared_buffers` 4 GB, the server's defaults otherwise). The
data set: 500 workspaces from the Inventory sample, one of them with
10 million items and 20 000 purchase orders, and a table of 120 fields
with 1 million records; 8.4 GB of database.

200 people at work at once, each with a pause of 2 seconds between
steps and a live-update stream open (about 110 requests a second; ms):

| step | median | 95 % | 99 % |
|---|---|---|---|
| open the grid of the 10 million items | 3 | 10 | 300 |
| next page | 4 | 17 | 28 |
| filter, sort by an indexed field | 4 | 10 | 66 |
| search (words in 10 million records) | 20 | 44 | 79 |
| record in the panel | 5 | 13 | 60 |
| cell edit | 7 | 16 | 176 |
| board of 20 000 orders, move a card | 32 / 42 | 51 / 67 | 179 / 154 |
| table of 120 fields | 7 | 16 | 172 |
| an edit reaching the other 199 pages | 8 | 17 | 176 |

Without pauses the same machine served about 375 requests a second;
then every step took about half a second, the machine being out of
processor time (the database used about 4½ of its 8 cores). More
connections in the pool (`NO50KYEAR_DB_POOL` 40 instead of 10) changed
nothing there: raise it only when the database has cores to spare and
pages wait for connections (`no50kyear_db_pool_connections` in the
metrics). With read rules that have conditions the numbers stay the same.

Jobs: an export of 400 000 records as CSV took 5 s, of 200 000 as XLSX
5 s; an import of 100 000 rows 73 s (about 1 400 rows a second, with
history and automations); 487 purchase orders as one PDF 1.5 s. Making
next month's history partitions for 500 workspaces takes 2 seconds.
The first page of a workspace after a start (its catalog loaded) takes
20 ms, later ones 7 ms; with 500 catalogs loaded the server used
120 MB of memory.

What follows from it:

- A search finds rare words through its indexes (up to 1 000 records)
  and common ones by reading the table in its order. Words that just
  over a thousand of ten million records have are the slowest case:
  0.3 seconds for 1 600 of them, about half a second at the limit.
- Sorting or grouping a large table by a field without an index is
  refused; mark the field "indexed" in its settings (an index build in
  the background, two minutes for 10 million rows).
- A board is for hundreds or a few thousand cards. A column of 5 000
  cards costs 13 ms of database time each time it is opened.
- `NO50KYEAR_DB_STATEMENT_TIMEOUT` (off by default) ends a statement of
  a request or job that runs longer: a guard against a request that
  would hold a connection for minutes. Large exports and imports read
  and write in steps and are not affected by 30 seconds.

## Maps

A location field (since 0.2) is typed: an address and coordinates. A map
to set the point by a click is there only when the instance has a tile
source, because the browsers fetch the map pictures from it — not the
server. Without one, nothing goes out, and an installation without
internet works as it is.

- `NO50KYEAR_MAP_TILES` (`[map] tiles`) — the address of one tile with
  `{z}`, `{x}` and `{y}` in it, for example a tile server of your own, or
  `https://tile.openstreetmap.org/{z}/{x}/{y}.png` (mind the tile usage
  policy of a public server).
- `NO50KYEAR_MAP_ATTRIBUTION` (`[map] attribution`) — the text the tile
  source asks to be shown with its map, such as
  `© OpenStreetMap contributors`.

The map script (Leaflet) is part of the binary; only the tiles come from
outside. In a reporting tool, a location column is one value with three
parts: `(place).address`, `(place).lat`, `(place).lon`.

## Server scripts

Scripts of apps can also run on the server (since 0.5): QuickJS, built
into the binary, **off** until you switch it on (`[scripts] server =
true` or `NO50KYEAR_SCRIPTS_SERVER=true`). A server script has no file,
no process, no network of its own and no timers — only what the
application gives it.

- `scripts.pool` (2) — how many scripts run at once in one process. Each
  may take up to `scripts.memory_mb`, so a pool of 2 with 32 MB may use
  64 MB; on a machine with 1 GB keep the default.
- The limits of one run: `scripts.cpu_ms` (1000, time spent running
  JavaScript), `scripts.wall_ms` (5000, the whole run including what it
  waits for), `scripts.memory_mb` (32), `scripts.stack_kb` (512). A script
  over one is stopped and what it did is taken back.
- `no50kyear doctor` runs a script of one line when they are on, and says
  so (`server scripts: ok …`).

## Requests to other servers

`nx.http` in a script of an app (since 0.4), outbound webhooks of
automations (since 0.5) and connections make requests from this server to
another one.
By default no address is allowed and nothing goes out.

- `NO50KYEAR_HTTP_ALLOW` (`[http] allow`, a list in the file, commas in
  the environment; the 0.4 names `NO50KYEAR_SCRIPTS_HTTP_ALLOW` and
  `[scripts] http_allow` still work, the new ones win) — the beginnings
  of the addresses that may be called: scheme, host, a port if it is not the usual one, and
  a path, for example `https://api.example.org/v2`. An address is allowed
  if it has the same scheme, host and port and its path is that path or
  goes on below it at a `/` (`/v2/items`, not `/v20`). Names are compared
  as written: `localhost` is not `127.0.0.1`.
- `NO50KYEAR_HTTP_ALLOW_PRIVATE` (`[http] allow_private`, default false,
  since step 8.2) — whether a **host name** of the list may lead to a
  private address. Off, the server checks what a name resolves to when
  it connects and refuses the loopback, private networks (10/8,
  172.16/12, 192.168/16, fc00::/7), shared address space (100.64/10),
  link-local addresses (169.254/16 — where cloud metadata services
  answer — and fe80::/10) and the other ranges that are not on the
  internet (`script.http_private`); so a name in the list cannot be made
  to point into your network later. An address the list names by its
  **number** (`http://10.0.0.5:8080`) is taken as written and always
  reached. Switch it on to reach internal services by name
  (`http://erp.internal`). Before 8.2 names were not checked: a list that
  reaches an internal service by name needs this setting after the
  upgrade.

The request is made from the server, so an allowed address can be inside
your network: allow only what every user of every app may reach. The
server follows no redirects, sends and keeps no cookies, sends no header
of the visitor's request, takes at most 2 MB each way and gives up after
15 seconds (a connection may set 1 to 60). A request is made for a member of the workspace who can see
the app, and is counted against the same per-user limit as the other
requests of scripts; the log has the host, the status and the size of
each.

**Webhooks.** Administrators of a workspace make webhooks (settings,
“Webhooks”): an address and a secret, shown once. An automation that
calls one makes the body in its write — the record as the REST API shows
it, as the writer reads it — and a job (`webhooks.deliver`) sends it once
the write is saved: a POST with `Content-Type: application/json`,
`X-No50kyear-Event`, `X-No50kyear-Delivery` (the same for every attempt),
`X-No50kyear-Timestamp` (seconds since 1970) and
`X-No50kyear-Signature: sha256=<hex>`, the HMAC-SHA256 of
`<timestamp>.<body>` under the secret. A receiver checks the signature and
that the timestamp is recent. Any answer but 2xx, or none, is tried again
with the queue's pauses for about a day; an address the list does not
allow fails at once. The secret is never readable through the
application's database role; the delivering job reads it as the owner.
Webhooks and their deliveries are not in backups.

**Connections.** Administrators of a workspace make connections
(settings, “Connections”, since step 8.1): a base address under
`NO50KYEAR_HTTP_ALLOW`, an authentication and named actions. They are
called by automations (a job, `connections.call`, once the write is
saved; tried again only when there is no answer at all), by page scripts
(`nx.connection`, for the roles the connection names) and from the
connection's page. Since 8.2 a connection can authenticate with OAuth 2
client credentials (the token address must be allowed too; tokens are
kept in the memory of each process until shortly before they run out),
set its own time limit, and read lists page by page. Every call is
logged in `meta.connection_call` with its request line (method and
address, never a header) and the first 2 000 characters of the answer;
the newest 1 000 per connection are kept. The credentials are sealed
with the instance key (see below) and never readable through the
application's database role. A backup of a workspace carries its
connections without credentials.

**Synced tables** (since step 8.3) read the list of a connection page by
page in the job `sync.run`, on their schedule (a row of
`meta.job_schedule` per synced table that has one) or when an
administrator asks. A run acts as the administrator who saved the sync
last (scheduled) or who started it; it holds no database transaction
while it waits for a page, imports each page in a transaction of its
own, and keeps where the next page starts in `meta.sync_run`, so a run
that a restart interrupts goes on from there. A job reads at most 20
pages and hands on to the next; a run reads at most 10 000. Runs are in
`meta.sync_run` (the newest 200 per sync). A sync that sends (since
step 8.3b) goes on, in the same run and job, through the table 50
records at a time and calls the connection once per changed record, again
with no transaction held; what each side had when they last agreed is in
`meta.sync_record` (one row per record a sync has met; not in backups —
a restored sync starts without it).

**The instance key** (`NO50KYEAR_KEY_FILE`, `[instance] key_file`;
default `instance.key` in the data directory) is 32 random bytes as 64
hexadecimal digits. The server makes it at its first start if the file
is not there, readable by its user only; `no50kyear doctor` says whether
it is there. It seals what must be kept secret in the database — today
the credentials of connections — so the database alone gives none of
them away. **Keep a copy of it with the backups of the database:**
without it, credentials are lost and must be typed again (they are
then simply not there; nothing else breaks). A file that does not hold a
key stops the start. Without a key file name and data directory there is
no key, and connections keep no credentials.

**Inbound webhooks.** Other systems call `POST /hooks/{workspace}/{app}/{name}`
on the public address with a JSON body of at most 1 MB and the hook's
secret (`Authorization: Bearer …`, or a signature as above). Let a
reverse proxy pass bodies of that size. Each hook takes 60 calls a
minute. A call acts as the automation principal of its workspace and
ends its session when it ends. Inbound webhooks and their log are not in
backups.

## Public links

Administrators of a workspace can make read-only links to a view (since
0.4): an address under `/p/…` that anyone who has it can open without an
account. There is nothing to set up. What to know:

- The secret is the address itself. The log of requests writes `/p/…`
  without it (and `/invite/…` without the secret of an invitation); a
  reverse proxy in front of the server may log the full address — leave
  it out there too if its log is read by more people than the data.
- Each link answers 60 requests in a row, then one more per second;
  wrong addresses count against the same limit per client as wrong API
  keys. The answers are not cached and send no referrer.
- A link reads as a principal of its own (`meta.usr` of kind
  `public_link`, a session of that kind), whose rows a policy of its own on
  the view's table decides; in the database it reads nothing else. Links
  are not in backups.

## Mail

With a mail server configured (`[mail]` or `NO50KYEAR_SMTP_*`, see
`deploy/README.md`), invitations are sent while the page waits, and every
other mail — of automations and scripts — goes through the job queue as
a job `mail.send`: it is put there in the transaction of what sends it,
so nothing goes out for a change that was not saved, and it is tried
again if the server cannot be reached (about a day long).

- Every mail comes from the address of `mail.from`. A workspace has only a
  sender name and an address for answers of its own (its settings,
  “Mail”).
- One workspace sends at most `mail.per_hour` mails an hour (500 unless
  set); the others wait in the queue.
- **Administration → Mail server** shows the server mails go through and
  sends a test mail at once, with what the server answered.
- Without a mail server a mail job fails at once and says so on the job
  page.
- A mail job holds the recipient and the text; it is purged with the
  other finished jobs after 30 days.

## Automations

Automations of tables (since 0.5) run inside the write that sets them
going, in the web or worker process that makes it; there is no service
of their own. Two limits in the configuration bound what one write may
set going:

    [automations]
    depth = 3      # automations setting one another going (1–10)
    actions = 200  # changes for one write and all it sets going (1–10000)

or `NO50KYEAR_AUTOMATIONS_DEPTH` / `NO50KYEAR_AUTOMATIONS_ACTIONS`. An
automation that runs “as automation” acts as a principal of its
workspace (`meta.usr` of kind `system`, `meta.automation_principal`,
migration 23) through a session of five minutes that ends with the
write. Its role is not in backups: set it again after a restore.

Each run of an automation is logged in `meta.automation_run` (not in
backups). The nightly maintenance job `automations.purge_runs` (03:37 UTC)
keeps runs 30 days and refused or failed ones 90. A refused or failed run
is also a line `automation did not complete` in the server log.

## Database access for reporting tools

An administrator of a workspace can make a read-only login to the
database for it ("Database access" in the workspace's settings): the
role `<database>_ro_<workspace>`. It reads the tables of that workspace
under their names, in the schema `ws_<n>_v` — every record and field,
past the permission rules — and nothing else, and it cannot write.

It is off until you allow the application to create database roles:

    ALTER ROLE no50kyear_owner CREATEROLE;

You also decide whether the database can be reached at all: the address
PostgreSQL listens on, `pg_hba.conf`, the firewall. No50kyear changes
none of that. To take the possibility away again, remove the logins in
the pages first and then:

    ALTER ROLE no50kyear_owner NOCREATEROLE;

## Single sign-on

People can sign in through one OpenID Connect provider of the instance
(Keycloak, Entra ID, Google, Authentik, …), besides or instead of
passwords:

    [oidc]
    issuer = "https://login.example.org/realms/staff"
    client_id = "no50kyear"
    client_secret_file = "/etc/no50kyear/oidc-secret"   # none: a public client
    name = "Staff login"            # the button says “Sign in with Staff login”
    scopes = ["groups"]             # asked for besides openid, email, profile
    groups_claim = "groups"         # the claim of the ID token with the groups
    create_accounts = false         # make accounts for unknown people
    require_verified_email = true   # the address counts only if verified
    password_login = "everyone"     # or "admins"

or `NO50KYEAR_OIDC_*` (`deploy/README.md`). `server.public_url` must be
set: register `<public_url>/login/sso/back` as the redirect address at the
provider. The provider's discovery document
(`<issuer>/.well-known/openid-configuration`) is read at the first sign-in
and every hour, its keys again at once when a token does not verify.
Calls to the provider do not go through `http.allow`: its address is
yours.

- **Linking.** A sign-in is matched to an account by the provider's
  subject (`sub`) once it was linked (`meta.usr_identity`); the first time,
  by the e-mail address of the ID token (or of the user info endpoint)
  if the provider says it is verified. An account linked to one subject
  is not opened by another subject with the same address. With
  `create_accounts`, someone without an account gets one without a
  password, in the provider's language if it is German or English.
  Disabled accounts stay closed.
- **The second factor** of an account is not asked on this way in: the
  provider is responsible for it.
- **Groups.** With `groups_claim`, the administrators of each workspace
  say on its members page what a group gives there (a base role and
  custom roles, `meta.sso_group`). At every sign-in through the provider
  the memberships these groups gave are set again: the strongest base
  role of the person's groups and all their custom roles, and a
  membership a group gave and none gives any more ends — except that of
  the last administrator of a workspace. Memberships made by hand are
  left alone. The groups of a workspace are not in backups.
- **Break glass.** `password_login = "admins"` keeps passwords for the
  administrators of the instance only; everyone else signs in through
  the provider. Keep at least one such administrator with a password
  (`no50kyear admin create-user --admin`), for when the provider is
  down.

## AI

The AI functions (since 1.1) ask a language model: any endpoint that
speaks the OpenAI chat completions API — a hosted service, or a model on
your own machine (Ollama, llama.cpp, vLLM), which works without internet.
Without an `[ai]` section there is none, and nothing is ever sent.

```toml
[ai]
base_url = "http://127.0.0.1:11434/v1"   # up to and with /v1
model = "qwen3:8b"
# api_key_file = "/etc/no50kyear/ai.key" # if the endpoint wants a key
# timeout_s = 120                        # a request may take this long
# max_output_tokens = 4000
# per_hour = 100                         # requests of one workspace in an hour
# reasoning_effort = "none"              # none | minimal | low | medium | high
```

or `NO50KYEAR_AI_BASE_URL`, `NO50KYEAR_AI_MODEL`, `NO50KYEAR_AI_API_KEY`
(`_FILE`), `NO50KYEAR_AI_TIMEOUT_S`, `NO50KYEAR_AI_MAX_OUTPUT_TOKENS`,
`NO50KYEAR_AI_PER_HOUR`, `NO50KYEAR_AI_REASONING_EFFORT`. A model that
thinks before it answers (Qwen 3, DeepSeek R1, gpt-oss) may think for
minutes on a machine without a graphics card; `reasoning_effort = "none"`
(or `"low"`) asks it not to — with Qwen 3 4B on such a machine a proposal
took 8 minutes with thinking and 10 seconds without, and was the same.
Left out, nothing is sent and the endpoint decides. The address is yours, so it may be a private one;
the server goes there directly, never through a proxy of the environment.

### Claude

With Anthropic's Claude (since 1.1) the key is enough: when the variable
`ANTHROPIC_API_KEY` (or `CLAUDE_API_KEY`) is set and no other endpoint is
configured, the server asks Claude through Anthropic's own Messages API at
`https://api.anthropic.com`, with the model `claude-opus-5-5`. Under
systemd the variable goes into `/etc/no50kyear/no50kyear.env`, which the
unit reads if it is there (one `KEY=value` a line; any `NO50KYEAR_…`
setting may stand there too):

```sh
printf 'ANTHROPIC_API_KEY=%s\n' 'sk-ant-…' | sudo tee /etc/no50kyear/no50kyear.env >/dev/null
sudo chown root:no50kyear /etc/no50kyear/no50kyear.env && sudo chmod 640 /etc/no50kyear/no50kyear.env
sudo systemctl restart no50kyear
sudo -u no50kyear sh -c 'set -a; . /etc/no50kyear/no50kyear.env; no50kyear doctor' | grep '  ai'
```

Running it by hand (`no50kyear serve` in a shell), the same file is read
with `set -a; . ./.env; set +a` first. The same in the file, with the rest
as for any endpoint:

```toml
[ai]
provider = "anthropic"
api_key_file = "/etc/no50kyear/claude.key"
# model = "claude-opus-5-5"        # or claude-sonnet-5-5, claude-haiku-5-5
# reasoning_effort = "low"          # low | medium | high | xhigh | max
# max_output_tokens = 16000         # its thinking counts within this
```

Claude always thinks a little before it answers; `reasoning_effort`
(Anthropic's `effort`) says how much — left out, the model's own default
(`medium` for Opus 5.5), `low` answers faster. When Claude declines a
request, Anthropic's API lets another Claude model answer it in the same
call; if that declines too, the request is a failed one in the log.
`doctor` shows which model is asked (`ai` line), never the key. Requests
are billed to the key's Anthropic account; the per-workspace limit
(`per_hour`) is the brake on that.

Even then the functions are **off** in every workspace until one of its
administrators switches them on (settings, “AI”), and may set fewer
requests an hour there. That page also lists the workspace's requests:
who asked, for what, the beginning of the prompt and of the answer, how
long it took — the newest 1 000 are kept. What goes to the model: what the
person typed, and the names and types of the tables and fields the
function needs (never records, unless a script sends them through
`nx.ai`). What comes back is checked like anything a person enters — a
proposed table goes through the same engine and confirmation, a filter
through the same compiler — the model never writes SQL and never reaches
the database.

## Administrator accounts

    no50kyear admin create-user --email <address> --name <name> [--admin]
    no50kyear admin reset-password --email <address>
    no50kyear admin reset-second-factor --email <address>
    no50kyear admin audit

for when nobody can log in any more. The first two make a password and
print it once, or read one from standard input with `--password-stdin`. A
new password ends the sessions of that person. The third turns off the
second step of signing in of someone who lost both their authenticator app
and their recovery codes, and ends their sessions; they can set it up
again on their account page. Make sure first that it is really them who
asks.

## The security event log

Sign-ins and failed sign-ins of existing accounts, sign-outs, second steps,
passwords set, members, roles and invitations, API keys, public links,
exports, backups, workspaces and organizations, connection credentials,
and the secrets of webhooks and inbound hooks are written to
`meta.audit_log`. No secret goes into it. Read it with

    no50kyear admin audit [--limit 100] [--workspace N] [--action auth.] [--since 2026-12-01]

one JSON object per line, newest first (`at`, `action`, `actor`,
`actor_email`, `organization`, `workspace`, `detail`). The log is never
cleaned up by the program.

## Security

What has been checked, and what is left, is in `docs/security-review.md`;
`SECURITY.md` says how to report a vulnerability.

- **Behind a proxy with TLS**, set `NO50KYEAR_PUBLIC_URL` to the `https://`
  address: cookies then always carry `Secure`, whatever the proxy sends.
  Answers over https carry `Strict-Transport-Security` (one year). Set a
  timeout for request bodies at the proxy as well (nginx:
  `client_body_timeout`); the server ends an upload itself after 30 s without
  data or 15 minutes in all.
- **Give the instance a host name of its own**, without sibling subdomains
  that others control: a site on one could set cookies for it.
- **A virus scanner** can check every upload: `NO50KYEAR_FILES_SCAN_COMMAND`
  (`files.scan_command`) names a program and its arguments, split at spaces.
  It gets the file on standard input. Exit code 0 keeps the file, 1 refuses
  it ("refused by the virus scanner"), and anything else, including a
  program that cannot be started or takes more than two minutes, refuses it
  too: no upload goes through unchecked. With ClamAV:
  `NO50KYEAR_FILES_SCAN_COMMAND="clamdscan --no-summary -"`. Files that come
  in through a restore or an app's bundle are not scanned.
- **Sign-in limits:** five wrong passwords for an account from one address,
  then one a minute; 50 an hour for an account from all addresses together.
  So nobody can lock a person out from elsewhere, and guessing from many
  addresses gets nowhere. Set `NO50KYEAR_TRUSTED_PROXIES` to your proxy, or
  every visitor counts as the proxy's address.
- **Signed inbound calls** can be sent again within five minutes by whoever
  captured one. For hooks that create records, use the mode with a key,
  which makes a second call change nothing.

## Not in 1.0

What a release keeps stable for programs, scripts and backups, and how
something is deprecated, is in [`docs/versioning.md`](../versioning.md).

An MSI package and the Windows Event Log (the service logs to a file),
signed releases. The Windows and macOS programs are tested as services
by the workflow `platforms.yml`; the one for Linux on aarch64 is built
and checked to start, not tested as a service.
