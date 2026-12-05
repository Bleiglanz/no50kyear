# Running No50kyear

Containers, a Debian package with a systemd unit, a launchd unit for
macOS, a Windows service (`no50kyear service install`), and a script for
a VM (`vm/README.md`). What is not here yet (an interactive installer,
an MSI package) is listed in `docs/PROGRESS.md`; the operator guide
(`docs/guide/operator.md`) says how to run and upgrade an installation.

## In containers

```
cargo build --release --locked --target x86_64-unknown-linux-musl -p no50kyear-cli
podman build -t no50kyear -f deploy/Containerfile .
mkdir deploy/secrets
head -c 18 /dev/urandom | base64 > deploy/secrets/pg_superuser
echo 'a password of at least ten characters' > deploy/secrets/admin_password
cd deploy && podman-compose up -d        # or: docker compose up -d
```

No50kyear is then at http://127.0.0.1:8080; sign in as `admin@example.org`
with the password from `secrets/admin_password`. The image holds the
static binary and nothing else; it runs `no50kyear serve --init`, which
prepares the database on every start and then serves.

`deploy/test.sh` does all of this with podman and checks the result.

## Against a PostgreSQL 18 of your own

No50kyear needs three roles, a database and two extensions. Either give it a
superuser once (`NO50KYEAR_DB_SUPERUSER`, `NO50KYEAR_DB_SUPERUSER_PASSWORD`) and
run `no50kyear init`, or let a database administrator run what
`no50kyear init --print-sql` prints and then run `no50kyear init` without one.
`no50kyear doctor` says whether the installation is as it should be.

| Setting | Meaning |
|---|---|
| `NO50KYEAR_DB_HOST`, `NO50KYEAR_DB_PORT`, `NO50KYEAR_DB_NAME` | the server and the database (default port 5432, name `no50kyear`) |
| `NO50KYEAR_DB_OWNER_PASSWORD`, `NO50KYEAR_DB_APP_PASSWORD`, `NO50KYEAR_DB_AUTH_PASSWORD` | passwords of the three roles; with a superuser and `NO50KYEAR_DATA_DIR` they are generated and kept there if not given |
| `NO50KYEAR_DB_TLS` | `off`, `prefer` or `verify`; default `prefer` for a server on this machine, `verify` otherwise or when `NO50KYEAR_DB_CA_FILE` is set |
| `NO50KYEAR_DB_CA_FILE` | the CA that signed the server's certificate; without it the certificate store of the operating system |
| `NO50KYEAR_DB_POOL` | connections of the pool for requests and jobs (default 10; 2–1000); see "Size and measured numbers" in the operator guide before raising it |
| `NO50KYEAR_DB_STATEMENT_TIMEOUT` | seconds one statement of a request or a job may run (default 0: no limit); structure changes and maintenance have none |
| `NO50KYEAR_ADMIN_EMAIL`, `NO50KYEAR_ADMIN_PASSWORD` | the first administrator, created while there is no user |
| `NO50KYEAR_DATA_DIR` | where No50kyear keeps files of its own |
| `NO50KYEAR_KEY_FILE` | the instance key that seals connector credentials (64 hexadecimal digits); default `instance.key` in the data directory, made at the first start; keep a copy with the database backups |
| `NO50KYEAR_PUBLIC_URL` | the address people reach the instance at (`https://data.example.org`); needed for links in mails |
| `NO50KYEAR_OIDC_ISSUER`, `NO50KYEAR_OIDC_CLIENT_ID`, `NO50KYEAR_OIDC_CLIENT_SECRET` | single sign-on through an OpenID Connect provider (operator guide, "Single sign-on"); issuer and client together, the secret only for a confidential client; needs `NO50KYEAR_PUBLIC_URL` |
| `NO50KYEAR_OIDC_NAME`, `NO50KYEAR_OIDC_SCOPES`, `NO50KYEAR_OIDC_GROUPS_CLAIM` | what the button names (default: the provider's host), scopes besides `openid email profile` (separated by commas), the claim of the ID token with the groups (without it groups give no memberships) |
| `NO50KYEAR_OIDC_CREATE_ACCOUNTS`, `NO50KYEAR_OIDC_REQUIRE_VERIFIED_EMAIL`, `NO50KYEAR_OIDC_PASSWORD_LOGIN` | make accounts for people the provider vouches for (default `false`); link only verified addresses (default `true`); `everyone` (default) or `admins` may still sign in with a password |
| `NO50KYEAR_SMTP_HOST`, `NO50KYEAR_SMTP_PORT`, `NO50KYEAR_SMTP_SECURITY` | mail server; security is `starttls` (port 587), `tls` (465) or `off` (25) |
| `NO50KYEAR_SMTP_USER`, `NO50KYEAR_SMTP_PASSWORD` | login at the mail server, together or not at all |
| `NO50KYEAR_SMTP_FROM` | the address mails come from; required with a mail server |
| `NO50KYEAR_SMTP_PER_HOUR` | most mails one workspace sends in an hour (default 500); more wait in the queue |
| `NO50KYEAR_FILES_DIR` | directory for uploaded files |
| `NO50KYEAR_FILES_MAX_MB` | largest file that is accepted |
| `NO50KYEAR_FILES_SCAN_COMMAND` | a program that checks every upload on its standard input (exit 0 keeps it, anything else refuses it); none by default |
| `NO50KYEAR_BACKUP_DIR` | directory for the backups of workspaces |
| `NO50KYEAR_BACKUP_KEEP` | newest backups of each workspace the nightly job keeps |
| `NO50KYEAR_MAP_TILES` | address of a map tile with `{z}`, `{x}`, `{y}`; without it there is no map (location fields are typed) |
| `NO50KYEAR_MAP_ATTRIBUTION` | text shown with the map, as the tile source asks |
| `NO50KYEAR_S3_BUCKET`, `NO50KYEAR_S3_ENDPOINT`, `NO50KYEAR_S3_REGION` | a bucket of an S3-compatible service for uploaded files, instead of a directory — only in a binary built with `--features s3`; the released ones are not; the endpoint for everything that is not AWS |
| `NO50KYEAR_S3_ACCESS_KEY`, `NO50KYEAR_S3_SECRET_KEY` | its credentials, both required with a bucket |
| `NO50KYEAR_LISTEN` | address to listen on (default `127.0.0.1:8080`) |
| `NO50KYEAR_TRUSTED_PROXIES` | addresses of reverse proxies whose `X-Forwarded-For` is believed |
| `NO50KYEAR_METRICS_LISTEN` | address for `GET /metrics` (Prometheus), for example `127.0.0.1:9187`; without it there are none |
| `NO50KYEAR_IMPRINT` | who runs the instance and how to reach them, shown under the login as written (up to 1 000 characters); without it nothing is shown |
| `NO50KYEAR_SECURE_COOKIES` | `auto` (default), `always` or `never`: whether the cookies are marked `Secure` |
| `NO50KYEAR_SESSION_IDLE_HOURS`, `NO50KYEAR_SESSION_ABSOLUTE_DAYS` | a session ends after this long unused (default 168 hours) and at the latest after this many days (default 30) |
| `NO50KYEAR_DEFAULT_LOCALE` | `en` (default) or `de`: the language of people who have not chosen one |
| `NO50KYEAR_JOBS_WORKERS`, `NO50KYEAR_JOBS_PER_WORKSPACE` | background jobs run at once (default 4; 0: none in this process, for a separate `no50kyear worker`) and at most per workspace (default 2) |
| `NO50KYEAR_LOG_LEVEL`, `NO50KYEAR_LOG_FORMAT` | `error`, `warn`, `info` (default), `debug` or `trace`; `text` (default) or `json` |
| `NO50KYEAR_SCRIPTS_SERVER` | `true` runs scripts of apps on the server (QuickJS, off by default; operator guide, "Server scripts") |
| `NO50KYEAR_SCRIPTS_POOL`, `NO50KYEAR_SCRIPTS_CPU_MS`, `NO50KYEAR_SCRIPTS_WALL_MS`, `NO50KYEAR_SCRIPTS_MEMORY_MB`, `NO50KYEAR_SCRIPTS_STACK_KB` | how many run at once (2) and the limits of one (1000 ms of JavaScript, 5000 ms in all, 32 MB, 512 KB of stack) |
| `NO50KYEAR_AUTOMATIONS_DEPTH`, `NO50KYEAR_AUTOMATIONS_ACTIONS` | how deep automations may set one another going (default 3, 1–10) and how many actions one write may run (default 200) |
| `NO50KYEAR_HTTP_ALLOW` | addresses `nx.http` in scripts and outbound webhooks may call, separated by commas (`https://api.example.org/v2`); without it none (operator guide, "Requests to other servers"); the 0.4 name `NO50KYEAR_SCRIPTS_HTTP_ALLOW` still works |
| `NO50KYEAR_HTTP_ALLOW_PRIVATE` | `true` lets host names of `NO50KYEAR_HTTP_ALLOW` lead into private networks (internal services by name); without it they are refused, addresses given by number are always reached |

Every secret can be given as `NAME_FILE` with a path instead. The same
settings can be written into a TOML file (`--config`, `NO50KYEAR_CONFIG`, or
`/etc/no50kyear/no50kyear.toml`); `no50kyear doctor` prints what is in effect.

## Making a release

`deploy/release.sh` builds the static Linux binary for x86_64 and puts
an archive, a Debian package (cargo-deb, `deploy/deb/`) and their
checksums into `dist/`. The container image is built from the same
binary by `deploy/test.sh`.

Before a release (plan 8.7): `deploy/test-upgrade-all.sh` (from every
earlier release, with the way back), `deploy/test-platforms.sh` (the
package on Debian 12 and 13 and Ubuntu 22.04 and 24.04, in containers
that boot systemd and have no network), and the workflow “Platforms”
(macOS with launchd, Windows; `gh workflow run platforms.yml`, and on
every tag). All three run `deploy/smoke.sh` against the installation.

## As a service

`deploy/systemd/no50kyear.service` comes with the Debian package, with
`/usr/share/no50kyear/setup-local.sh`, which prepares a PostgreSQL 18 of
the same machine and the service (operator guide, “From the archive or
the Debian package”); it runs the instance on the VM of `vm/` too.
`deploy/launchd/org.no50kyear.server.plist` runs it on macOS; the user
`_no50kyear` must own its data and log directories (operator guide,
“macOS”).

## Backup and restore

`no50kyear backup <workspace> [--out FILE]` writes one workspace — structure, records, history and files — into one archive; without `--out` into `backups` in the data directory. `no50kyear restore FILE --organization <n> --as <address> [--name NAME] [--adopt]` makes a new workspace of an archive, in the name of an administrator of that organization; `--replace <workspace>` puts it in the place of what a workspace holds. `no50kyear bundle export` / `import` do the same for one app. All of them read the configuration the server uses and need the database and the file store it names; the operator guide has the details. Backups of the whole instance (`pg_dump`, WAL archiving) are PostgreSQL's own business and work as for any database.
