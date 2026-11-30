#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Builds the static binary and the image and runs them with a PostgreSQL 18
# container the way deploy/compose.yaml does, in one pod (so that no name
# resolution between containers is needed). Removes everything it created.
#
#   deploy/test.sh            needs podman, curl and the Rust target x86_64-unknown-linux-musl
set -uo pipefail
cd "$(dirname "$0")/.."
PORT=${PORT:-18081}
PASS=0; FAIL=0
ok()    { PASS=$((PASS+1)); echo "ok   $*"; }
bad()   { FAIL=$((FAIL+1)); echo "FAIL $*"; }
check() { local name=$1; shift; if "$@" >/dev/null 2>&1; then ok "$name"; else bad "$name"; fi; }
wait_http() { for _ in $(seq 1 $(( $2 * 10 ))); do curl -fsS -o /dev/null "$1" 2>/dev/null && return 0; sleep 0.1; done; return 1; }
psql() { podman exec -i nxt-db psql -U postgres -AtX "$@"; }
cleanup() {
  podman pod rm -f -t 2 nxt >/dev/null 2>&1
  podman volume rm -f nxt-pgdata nxt-data >/dev/null 2>&1
  rm -rf "$SECRETS"
}
SECRETS=$(mktemp -d)
trap cleanup EXIT
cleanup; mkdir -p "$SECRETS"

echo "## build"
# The TLS library has parts in C. Without a musl C compiler the system's does.
command -v x86_64-linux-musl-gcc >/dev/null || command -v musl-gcc >/dev/null || export CC_x86_64_unknown_linux_musl=${CC_x86_64_unknown_linux_musl:-gcc}
# QuickJS (server scripts) is C as well; musl has no _FORTIFY_SOURCE functions.
export CFLAGS_x86_64_unknown_linux_musl="${CFLAGS_x86_64_unknown_linux_musl:--U_FORTIFY_SOURCE -D_FORTIFY_SOURCE=0}"
cargo build --release --locked --target x86_64-unknown-linux-musl -p no50kyear-cli 2>&1 | tail -1
BIN=target/x86_64-unknown-linux-musl/release/no50kyear
podman build -q --format docker -t no50kyear-test -f deploy/Containerfile . >/dev/null 2>&1 || { echo "FAIL image build"; exit 1; }
echo "binary: $(stat -c %s $BIN) bytes, $(file -b $BIN | cut -d, -f1-2,4)"
echo "image: $(podman image inspect no50kyear-test --format '{{.Size}}') bytes, user $(podman image inspect no50kyear-test --format '{{.Config.User}}')"

head -c 18 /dev/urandom | base64 > "$SECRETS/pg_superuser"
head -c 18 /dev/urandom | base64 > "$SECRETS/admin_password"
chmod 644 "$SECRETS"/*

app() { # extra arguments for podman run
  podman run -d --pod nxt --name nxt-app "$@" -v "$SECRETS:/run/secrets:ro" -v nxt-data:/data \
    -e NO50KYEAR_DB_HOST="$HOST" -e NO50KYEAR_DB_TLS=off -e NO50KYEAR_DB_SUPERUSER=postgres -e NO50KYEAR_DB_SUPERUSER_PASSWORD_FILE=/run/secrets/pg_superuser \
    -e NO50KYEAR_DATA_DIR=/data -e NO50KYEAR_ADMIN_EMAIL=admin@example.org -e NO50KYEAR_ADMIN_PASSWORD_FILE=/run/secrets/admin_password \
    --read-only --cap-drop ALL --security-opt no-new-privileges no50kyear-test >/dev/null
}

echo; echo "## first start on an empty volume"
podman pod create --name nxt -p 127.0.0.1:$PORT:8080 >/dev/null
podman run -d --pod nxt --name nxt-db -v "$SECRETS:/run/secrets:ro" -e POSTGRES_PASSWORD_FILE=/run/secrets/pg_superuser \
  -v nxt-pgdata:/var/lib/postgresql docker.io/library/postgres:18 >/dev/null
# Not 127.0.0.1: the postgres image accepts loopback connections without a password.
HOST=$(podman run --rm --pod nxt docker.io/library/busybox:latest sh -c "ip -4 -o addr show scope global | awk '{print \$4}' | cut -d/ -f1 | head -1" 2>/dev/null)
# The volume belongs to root; the image runs as 10001.
podman run --rm -v nxt-data:/data docker.io/library/busybox:latest chown 10001:10001 /data >/dev/null 2>&1
app
check "healthy within 60 s" wait_http "http://127.0.0.1:$PORT/healthz" 60
check "the login page is served" curl -fsS "http://127.0.0.1:$PORT/login"
check "an embedded asset is served" sh -c "curl -fsS http://127.0.0.1:$PORT/login | grep -o '/assets/[0-9a-f]*/vendor/htmx.min.js' | head -1 | xargs -I{} curl -fsS -o /dev/null http://127.0.0.1:$PORT{}"
LOG=$(podman logs nxt-app 2>&1)
check "init created the roles, the database and the administrator" sh -c "echo \"\$0\" | grep -q 'created role no50kyear_owner' && echo \"\$0\" | grep -q 'created database no50kyear' && echo \"\$0\" | grep -q 'created the first administrator admin@example.org'" "$LOG"
[ "$(psql -d no50kyear -c "select count(*) from meta.usr where is_instance_admin")" = 1 ] && ok "one administrator in the database" || bad "one administrator in the database"
[ "$(psql -c "select string_agg(rolname || ':' || rolbypassrls, ',' order by rolname) from pg_roles where rolname like 'no50kyear_%'")" = "no50kyear_app:false,no50kyear_auth:false,no50kyear_owner:true" ] && ok "three roles, only the owner bypasses row-level security" || bad "roles"
[ "$(psql -d no50kyear -c "select has_database_privilege('public', 'no50kyear', 'TEMPORARY')")" = f ] && ok "TEMPORARY revoked from PUBLIC" || bad "TEMPORARY revoked"
FILES=$(podman run --rm -v nxt-data:/data docker.io/library/busybox:latest sh -c "ls /data | tr '\n' ' '; stat -c %a /data/db-owner.password")
[ "$FILES" = "db-app.password db-auth.password db-owner.password files 600" ] && ok "three generated role passwords (mode 600) and the directory for files on the data volume" || bad "data volume: $FILES"
check "no password in the log of the application" sh -c "! echo \"\$0\" | grep -qF \"\$(cat $SECRETS/admin_password)\"" "$LOG"
[ "$(podman inspect nxt-app --format '{{.Config.User}} {{.HostConfig.ReadonlyRootfs}}')" = "10001:10001 true" ] && ok "runs as uid 10001 with a read-only root" || bad "user / read-only"
check "the image's own health check passes" podman healthcheck run nxt-app
check "doctor is content inside the container" podman exec nxt-app /no50kyear doctor

echo; echo "## restart and re-creation"
podman rm -f -t 5 nxt-app >/dev/null
app
check "healthy again after the container was recreated" wait_http "http://127.0.0.1:$PORT/healthz" 30
LOG=$(podman logs nxt-app 2>&1)
check "nothing is created a second time" sh -c "! echo \"\$0\" | grep -q 'created'" "$LOG"
[ "$(psql -d no50kyear -c "select count(*) from meta.usr")" = 1 ] && ok "still one user" || bad "still one user"
T0=$(date +%s%N); podman stop -t 20 nxt-app >/dev/null; MS=$(( ($(date +%s%N) - T0) / 1000000 ))
[ "$MS" -lt 5000 ] && ok "stops on SIGTERM in $MS ms" || bad "stop took $MS ms"
[ "$(podman inspect nxt-app --format '{{.State.ExitCode}}')" = 0 ] && ok "exit code 0 after SIGTERM" || bad "exit code after SIGTERM"

echo; echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
