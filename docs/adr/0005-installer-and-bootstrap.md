# ADR 5 — Installer flows and PostgreSQL 18 provisioning

Status: **container part accepted by the maintainer on 2026-11-21**; the platform parts (§6–§8) **proposed on 2026-12-05**, written from what plan 8.7 and the Windows service (PROGRESS Q160, Q163) tested. The container / environment bootstrap comes from spike S6a (`spikes/s6/RESULT.md`).

## Decisions (container and environment bootstrap)

### 1. One bootstrap, two front ends

`no50kyear init` (interactive) and the environment bootstrap run the same steps in the same order; the environment bootstrap takes every answer from variables. It may be used outside containers for tests and CI (decision Q14).

### 2. Environment contract

| Variable | Meaning | Default |
|---|---|---|
| `NO50KYEAR_DB_HOST`, `NO50KYEAR_DB_PORT`, `NO50KYEAR_DB_NAME` | database server and database | –, 5432, `no50kyear` |
| `NO50KYEAR_DB_SUPERUSER`, `NO50KYEAR_DB_SUPERUSER_PASSWORD` | optional; lets No50kyear create roles, database and extensions | none |
| `NO50KYEAR_DB_OWNER_PASSWORD`, `NO50KYEAR_DB_APP_PASSWORD`, `NO50KYEAR_DB_AUTH_PASSWORD` | passwords of the three roles (ADR 1, ADR 2) | required |
| `NO50KYEAR_ADMIN_EMAIL`, `NO50KYEAR_ADMIN_PASSWORD` | first administrator; used only while no user exists | none |
| `NO50KYEAR_LISTEN` | listen address | `127.0.0.1:8080`; the image sets `0.0.0.0:8080` |
| `NO50KYEAR_DATA_DIR` | where No50kyear keeps files of its own (generated role passwords) | none |
| `NO50KYEAR_PUBLIC_URL` | the address people reach the instance at (`https://data.example.org`); needed for links in mails | none |
| `NO50KYEAR_SMTP_HOST`, `NO50KYEAR_SMTP_PORT`, `NO50KYEAR_SMTP_SECURITY` | mail server; security is `starttls` (port 587), `tls` (465) or `off` (25) | no mail; `starttls` |
| `NO50KYEAR_SMTP_USER`, `NO50KYEAR_SMTP_PASSWORD` | login at the mail server, together or not at all | none |
| `NO50KYEAR_SMTP_FROM` | the address mails come from; required with a mail server | none |
| `NO50KYEAR_FILES_DIR` | directory for uploaded files | `files` in `NO50KYEAR_DATA_DIR`; without either, uploads are refused |
| `NO50KYEAR_FILES_MAX_MB` | largest file that is accepted | 50 |
| `NO50KYEAR_BACKUP_DIR` | directory for the backups of workspaces | `backups` in `NO50KYEAR_DATA_DIR`; without either there is no nightly backup |
| `NO50KYEAR_BACKUP_KEEP` | newest backups of each workspace the nightly job keeps | 7 |
| `NO50KYEAR_S3_BUCKET`, `NO50KYEAR_S3_ENDPOINT`, `NO50KYEAR_S3_REGION` | a bucket of an S3-compatible service for uploaded files, instead of a directory; the endpoint for everything that is not AWS | none; region `us-east-1` |
| `NO50KYEAR_S3_ACCESS_KEY`, `NO50KYEAR_S3_SECRET_KEY` | its credentials, both required with a bucket | none |
| `NO50KYEAR_DB_TLS`, `NO50KYEAR_DB_CA_FILE` | TLS to the database (section 5) | by host |
| `NO50KYEAR_TRUSTED_PROXIES` | reverse proxies whose `X-Forwarded-For` is believed (Q59) | none |

**Decided 2026-11-21 (Q46):** when a superuser is configured and a role password is not given, No50kyear generates it and keeps the three role passwords in a file on a data volume; a first start then needs two secrets (database superuser, first administrator). Given passwords still win. Built in 1.11: the files are `db-owner.password`, `db-app.password` and `db-auth.password` in `NO50KYEAR_DATA_DIR`, mode 600, made once.

Every secret can be given as `NAME_FILE` with a path instead. Setting both is an error. These names become the environment overrides of the TOML configuration in 1.1.

### 3. Order and behaviour

1. Wait up to 60 s for the server; an authentication failure ends at once.
2. Refuse a server older than PostgreSQL 18 before changing anything.
3. With a superuser: create or update roles (passwords follow the configuration on every start), database, `pg_trgm`, `btree_gist`, revoke `TEMPORARY` on the database and `CREATE` on `public` from `PUBLIC`.
4. Without a superuser: verify the same as `no50kyear_owner` and name every missing statement. `print-sql` prints the full set for an administrator.
5. Migrations and the first administrator under an advisory lock, so that containers starting together do not collide.
6. Verify the logins of `no50kyear_app` and `no50kyear_auth`, then serve.

Exit codes: 2 configuration, 3 PostgreSQL too old, 4 a database administrator must act, 5 database unreachable.

### 3a. Commands (1.11)

`no50kyear init` runs the bootstrap from the configuration; `no50kyear init --print-sql` prints what a database administrator has to run; `no50kyear serve --init` runs the bootstrap and then serves (the image's command, because an image without a shell has one command); `no50kyear doctor --alive` asks the running server for `/healthz` (the image's health check). `NO50KYEAR_INIT_WAIT` changes the 60 seconds.

### 4. Image and compose file

- Image: `FROM scratch`, the static binary, a numeric non-root user, the binary's own `healthcheck` command.
- Compose: PostgreSQL 18 with its volume at `/var/lib/postgresql`; No50kyear with file secrets, read-only root file system, all capabilities dropped, `no-new-privileges`, port bound to 127.0.0.1 (TLS is the reverse proxy's job).
- The server waits for the database itself; `depends_on` is a convenience, not a requirement.

### 5. TLS to the database (decided 2026-11-21, Q55; to be built in 1.11)

rustls with `ring`. A setting `database.ca_file` names the CA to trust; without it the operating system's certificate store is used. Default: TLS if the server offers it for a local database; verified TLS as soon as a CA file is configured or the host is not local. `no50kyear doctor` reports the mode in effect. Built and tested in 1.11 (`deploy/test-tls.sh`): the setting `database.tls` (`NO50KYEAR_DB_TLS`) says `off`, `prefer` or `verify` outright, which the compose file needs for its private network; without it the default above applies. The static musl build needs a C compiler for the target (CI installs `musl-tools`).

## Decisions (platforms, 2026-12-05)

### 6. Debian and Ubuntu: a package and one script

The `.deb` carries the static binary, the systemd unit, a commented configuration and `/usr/share/no50kyear/setup-local.sh`. The package itself configures nothing beyond its user. The script is the documented local install: PostgreSQL 18 from the PGDG repository if it is missing, the role passwords as files in `/etc/no50kyear`, the database through the local socket (`init --print-sql` run by `postgres`, so No50kyear never holds a superuser password), `init` once, the service enabled. It runs again without harm. Air-gapped: PostgreSQL 18 must be installed before; the script then needs no network. The unit runs `migrate` before `serve`. No interactive installer: the script asks nothing, its settings are variables.

### 7. macOS: launchd

A `LaunchDaemon` (`deploy/launchd/org.no50kyear.server.plist`) running as `_no50kyear`, with the data in `/usr/local/var/no50kyear` and the log in a directory of its own that the user owns (launchd opens it as that user). PostgreSQL from Homebrew. `init` may get the superuser once; the role passwords it generates are kept in the data directory and found later without it (Q160).

### 8. Windows: a service of the program itself

`no50kyear service install` registers the program with the service control manager (crate `windows-service`, allowed by the owner, Q161): started at boot, restarted after a failure (10 s, 30 s, 60 s), running as the virtual account `NT SERVICE\no50kyear` unless another is given, with `--config FILE service run` as its command line. `run` does what the systemd unit does — `migrate`, then `serve` — and a stop request ends the server through the same path as a signal elsewhere. A service has no console: its log is appended to `no50kyear.log` in the data directory. The account needs modify rights on the data directory and read rights on the configuration and password files (`icacls`, printed by `install`). `uninstall` stops and removes it and leaves data and database. No Windows Event Log (it would need another crate) and no installer package (MSI).

### 9. What every installation must pass

`deploy/smoke.sh` signs in, installs the sample, opens pages and a PDF and checks that no page loads anything from elsewhere. Debian 12/13 and Ubuntu 22.04/24.04 (`deploy/test-platforms.sh`, systemd containers without a network), macOS with launchd and Windows as a service (workflow `platforms.yml`), and the container image (`deploy/test.sh`) run it.

## Open

- Send role passwords as SCRAM verifiers instead of clear text in SQL.
- An interactive installer, an MSI package, signed releases.
