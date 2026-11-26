# Spike S6a — container bootstrap from the environment: result

Date: 2026-11-21. This is the part of S6 that needs no blank machine (`docs/PROGRESS.md`, plan amendment 2). Status: **done.** The image, the bootstrap and the compose file work; the compose file was run on a second podman store with the netavark backend (section "Compose run"). The acceptance criterion of S6 — one source, a running service on Linux, Windows and macOS — belongs to the postponed rest. Partial draft ADR: `docs/adr/0005-installer-and-bootstrap.md`.

Throwaway code. To keep: the environment contract, the bootstrap order and its exit codes (`src/bootstrap.rs`), `compose.yaml`, `test.sh` as the pattern for install tests.

```
cd spikes/s6 && COMPOSE=/path/to/podman-compose ./test.sh     # about 4 minutes; builds, tests, removes what it created
```

podman 4.9.3 (rootless, CNI network backend), images `postgres:18` and `postgres:17`, Rust target `x86_64-unknown-linux-musl`.

## What was built

- **Binary** `s6` with `run` (bootstrap, then serve), `bootstrap`, `print-sql`, `serve`, `healthcheck`.
- **Bootstrap**, safe to repeat and to run from several containers at once:
  1. Read the configuration; every secret as `NAME` or `NAME_FILE`.
  2. Wait up to 60 s for the server. A refused password is an answer and ends at once.
  3. Refuse PostgreSQL older than 18 before changing anything.
  4. With a superuser: create or update the three roles, create the database, the two extensions, the revokes.
  5. As `no50kyear_owner`: check what only a superuser can provide and name each missing piece; then catalog objects (stand-in for the migrations) and the first administrator, if there is no user yet.
  6. Check that `no50kyear_app` and `no50kyear_auth` can log in.
- **Server**: `/healthz`, one page; htmx and the stylesheet are embedded with `rust-embed`.
- **Image**: `FROM scratch` plus the static binary, uid 10001.
- **`compose.yaml`**: PostgreSQL 18 with a named volume, No50kyear with file secrets, read-only root, no capabilities, health checks, port on 127.0.0.1.

## Numbers

| | |
|---|---|
| Static binary (stripped, thin LTO) | 3 357 160 bytes |
| Image | 3 361 996 bytes |
| First start on an empty volume, until healthy | 1.8 s, including PostgreSQL creating its data directory |
| Bootstrap on first start | 1 203 ms (most of it the argon2id hash of the admin password) |
| Bootstrap on a later start | 65 ms |
| Restart of the app container until healthy | 156 ms |
| Stop on SIGTERM | 232 ms |

## Checks (35, all pass; `out/test.log`)

- **First start:** three roles with the owner as `BYPASSRLS`, both extensions, `TEMPORARY` revoked, admin stored as argon2id hash, app role cannot read the user table, a role password made of quotes, backslash, `$`, `;--` and an umlaut works and a wrong one is refused, container runs as uid 10001 with read-only root and no capabilities, no role password in the PostgreSQL log.
- **Later starts:** restart creates nothing again; containers removed and recreated keep the data; a changed secret changes the role's password on the next start.
- **Two app containers started at the same moment on an empty server:** both healthy, one administrator, no error. An advisory lock serialises them.
- **Errors:** missing variable → exit 2 with its name; value and `_FILE` both set → exit 2; wrong superuser or owner password → exit 4 at once; no server → exit 5 after 60 s.
- **PostgreSQL 17:** exit 3 "PostgreSQL 17.12 found; No50kyear needs PostgreSQL 18 or newer"; nothing created on that server.
- **No superuser:** exit 4 and the SQL an administrator has to run (`out/dba.sql`); with one extension left out, the next start names exactly that statement; after it, the container starts without a superuser.
- **Network without internet access** (podman `--internal`): bootstrap, page, script and stylesheet work; nothing in the log about lookups or timeouts.

## Compose run (added later the same day)

The main podman store of this workstation uses the CNI backend without name resolution, and switching it needs `podman system reset`, which deletes every container, image and volume of the user. A second store with the netavark backend avoids that: `~/.local/share/no50kyear-podman/podman` is a wrapper around `podman --root … --runroot …` with its own `containers.conf`. netavark and aardvark-dns were already installed.

With podman-compose 1.6 on that store (`out/compose.log`):

- `compose up` on an empty volume: healthy after 2.1 s, service name `db` resolved, secrets read from files, one administrator.
- A wrong password over the compose network is refused (no loopback trust there).
- `down` and `up`: data kept, nothing created again.

## Findings

1. **The app must wait for the database itself.** `depends_on: service_healthy` is not available everywhere (kube, plain podman, several replicas). The 60 s wait in the binary made the concurrent-start case work without any ordering.
2. **PostgreSQL 18 images moved the data directory.** The volume goes to `/var/lib/postgresql`, not `/var/lib/postgresql/data`. A compose file written for 17 loses its data on 18.
3. **The postgres image trusts connections from 127.0.0.1 without a password.** In a pod, where the app reaches the database over loopback, every password is accepted. My first run "passed" the wrong-password and rotation checks for that reason. Kubernetes-style deployments need `POSTGRES_HOST_AUTH_METHOD` / an own `pg_hba.conf`; `doctor` should warn when a login with a wrong password succeeds.
4. **A static build is easy as long as nothing needs a C compiler.** sqlx without TLS, argon2, axum and rust-embed built for musl with no extra toolchain. TLS to the database (needed when the database is on another host) brings `ring` or `aws-lc`, which need a C cross compiler for musl; that is a task for the CI matrix in the postponed part.
5. **Role passwords in SQL text.** `CREATE ROLE … PASSWORD` cannot take a bind parameter. The spike lets the server quote it (`format('%L')`), which is safe against injection, but the statement would show in the server log with `log_statement = ddl`. Sending a SCRAM verifier computed in the client avoids that; not built.
6. **`HEALTHCHECK` in the image is dropped by podman's default image format.** The health check is therefore also in `compose.yaml`; a `scratch` image needs the binary's own `healthcheck` command for it.
7. **Three role passwords plus superuser and admin make five secrets.** That is a lot for a first start. Generating the three role passwords when a superuser is configured, and storing them in a volume, would cut it to two; not decided, see ADR 5 "Open".

## Not verified

- **Health-gated start order in compose** (`depends_on: service_healthy`). In the separate store used for the compose run, health checks do not fire, so the run used `compose.nohealth.yaml`. The app's own wait made the order irrelevant.
- **aarch64**, Windows, macOS, systemd, `.deb`, PGDG setup: postponed with the rest of S6.
- **TLS** to the database and an external PostgreSQL on another host.
- **Upgrades** between image versions (there are no migrations yet), backup and restore of the volume.
- **Rootful podman / Docker**; SELinux hosts (volume labels).
- The admin password is hashed with argon2 default parameters; the parameter choice is 1.3's.
