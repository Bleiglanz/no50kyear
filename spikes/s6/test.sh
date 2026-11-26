#!/usr/bin/env bash
# Spike S6a: scripted checks with podman. Usage: COMPOSE=/path/to/podman-compose ./test.sh
# Builds the static binary and the image first. Removes everything it created.
set -uo pipefail
cd "$(dirname "$0")"
COMPOSE=${COMPOSE:-podman-compose}
PORT=18080
PASS=0; FAIL=0
ok()   { PASS=$((PASS+1)); echo "ok   $*"; }
bad()  { FAIL=$((FAIL+1)); echo "FAIL $*"; }
check(){ local name=$1; shift; if "$@" >/dev/null 2>&1; then ok "$name"; else bad "$name"; fi; }
now()  { date +%s%N; }
ms()   { echo $(( ($(now) - $1) / 1000000 )); }
wait_http() { # url, seconds
  for _ in $(seq 1 $(( $2 * 10 ))); do curl -fsS -o /dev/null "$1" 2>/dev/null && return 0; sleep 0.1; done; return 1; }
wait_pg() { for _ in $(seq 1 150); do podman exec "$1" pg_isready -U postgres -h 127.0.0.1 >/dev/null 2>&1 && return 0; sleep 0.2; done; return 1; }
ip_of() { # pod name: a non-loopback address of its shared network namespace
  podman run --rm --pod "$1" docker.io/library/busybox:latest sh -c "ip -4 -o addr show scope global | awk '{print \$4}' | cut -d/ -f1 | head -1" 2>/dev/null; }
psql() { local c=$1; shift; podman exec -i "$c" psql -U postgres -AtX "$@"; }
cleanup() {
  podman pod rm -f -t 2 $(podman pod ps -q --filter name=s6t-) >/dev/null 2>&1
  podman rm -f -t 2 $(podman ps -aq --filter name=s6t-) >/dev/null 2>&1
  podman volume rm -f $(podman volume ls -q --filter name=s6t-) >/dev/null 2>&1
  podman network rm -f s6t-int >/dev/null 2>&1
}
trap cleanup EXIT
cleanup

echo "## build"
cargo build --release --target x86_64-unknown-linux-musl 2>&1 | tail -1
podman build -q --format docker -t no50kyear-s6 -f Containerfile . >/dev/null 2>&1
BIN=target/x86_64-unknown-linux-musl/release/s6
echo "binary: $(stat -c %s $BIN) bytes, $(file -b $BIN | cut -d, -f1-2,4)"
echo "image: $(podman image inspect no50kyear-s6 --format '{{.Size}}') bytes, user $(podman image inspect no50kyear-s6 --format '{{.Config.User}}')"

mkdir -p secrets
for s in pg_superuser db_owner db_auth admin_password; do head -c 18 /dev/urandom | base64 > secrets/$s; done
# One password with everything that breaks naive quoting.
printf '%s\n' "p'w\"\\ ü\$1;--" > secrets/db_app
chmod 644 secrets/*

echo; echo "## compose file"
if $COMPOSE -f compose.yaml config > out/compose-config.log 2>&1; then ok "compose.yaml parses ($($COMPOSE version 2>/dev/null | head -1))"; else bad "compose.yaml does not parse"; fi
echo "   not started through compose: this podman has no DNS between containers (network backend: $(podman info --format '{{.Host.NetworkBackend}}'))"

# The compose topology by hand: one pod, so the database is on localhost.
SEC=(-v "$PWD/secrets:/run/secrets:ro")
APPENV=(-e NO50KYEAR_DB_SUPERUSER=postgres -e NO50KYEAR_DB_SUPERUSER_PASSWORD_FILE=/run/secrets/pg_superuser
        -e NO50KYEAR_DB_OWNER_PASSWORD_FILE=/run/secrets/db_owner -e NO50KYEAR_DB_APP_PASSWORD_FILE=/run/secrets/db_app
        -e NO50KYEAR_DB_AUTH_PASSWORD_FILE=/run/secrets/db_auth -e NO50KYEAR_ADMIN_EMAIL=admin@example.org
        -e NO50KYEAR_ADMIN_PASSWORD_FILE=/run/secrets/admin_password)
up() {
  podman pod create --name s6t-main -p 127.0.0.1:$PORT:8080 >/dev/null
  podman run -d --pod s6t-main --name s6t-main-db "${SEC[@]}" -e POSTGRES_PASSWORD_FILE=/run/secrets/pg_superuser \
    -v s6t-pgdata:/var/lib/postgresql docker.io/library/postgres:18 >/dev/null
  # Not 127.0.0.1: the postgres image accepts loopback connections without a password.
  podman run -d --pod s6t-main --name s6t-main-app "${SEC[@]}" "${APPENV[@]}" -e NO50KYEAR_DB_HOST=$(ip_of s6t-main) --read-only --cap-drop ALL \
    --security-opt no-new-privileges no50kyear-s6 >/dev/null
}
APP=s6t-main-app; DB=s6t-main-db

echo; echo "## first start on an empty volume (same settings as compose.yaml, in one pod)"
t=$(now); up
if wait_http http://127.0.0.1:$PORT/healthz 120; then ok "healthy $(ms $t) ms after start (includes PostgreSQL initialising its data directory; the app waited for it)"; else bad "never healthy"; fi
podman logs "$APP" 2>&1 | sed 's/^/   | /'
check "page shows one user" sh -c "curl -fsS http://127.0.0.1:$PORT/ | grep -q 'users: 1'"
check "htmx comes out of the binary" sh -c "curl -fsS http://127.0.0.1:$PORT/assets/htmx.min.js | cmp -s - assets/htmx.min.js"
check "the page refers to no other host" sh -c "! curl -fsS http://127.0.0.1:$PORT/ | grep -Eq '(src|href)=\"(https?:)?//'"
check "three roles, owner with BYPASSRLS" sh -c "[ \"\$(podman exec -i $DB psql -U postgres -AtX -c \"select string_agg(rolname || rolbypassrls::text, ',' order by rolname) from pg_roles where rolname like 'no50kyear%'\")\" = 'no50kyear_appfalse,no50kyear_authfalse,no50kyear_ownertrue' ]"
check "extensions pg_trgm and btree_gist" sh -c "[ \"\$(podman exec -i $DB psql -U postgres -d no50kyear -AtX -c \"select count(*) from pg_extension where extname in ('pg_trgm','btree_gist')\")\" = 2 ]"
check "TEMPORARY revoked from PUBLIC" sh -c "[ \"\$(podman exec -i $DB psql -U postgres -d no50kyear -AtX -c \"select has_database_privilege('public','no50kyear','TEMPORARY')\")\" = f ]"
check "admin password stored as argon2id hash" sh -c "podman exec -i $DB psql -U postgres -d no50kyear -AtX -c 'select password_hash from meta.usr' | grep -q '^.argon2id.v='"
check "app role cannot read the user table" sh -c "! podman exec -i $DB psql -U no50kyear_app -d no50kyear -AtX -c 'select * from meta.usr'"
check "app role logs in with the password full of quotes" sh -c "podman exec -i -e PGPASSWORD=\"\$(cat secrets/db_app)\" $DB psql -h $(ip_of s6t-main) -U no50kyear_app -d no50kyear -AtX -c 'select 1' && ! podman exec -i -e PGPASSWORD=wrong $DB psql -h $(ip_of s6t-main) -U no50kyear_app -d no50kyear -AtX -c 'select 1'"
check "container runs as uid 10001, read-only root, no capabilities" sh -c "[ \"\$(podman inspect $APP --format '{{.Config.User}} {{.HostConfig.ReadonlyRootfs}} {{.EffectiveCaps}}')\" = '10001:10001 true []' ]"
check "no role password in the PostgreSQL log" sh -c "! podman logs $DB 2>&1 | grep -qF \"\$(cat secrets/db_owner)\""

echo; echo "## restart, remove and start again"
t=$(now); podman stop -t 10 "$APP" >/dev/null; echo "   stop on SIGTERM: $(ms $t) ms"
t=$(now); podman start "$APP" >/dev/null
if wait_http http://127.0.0.1:$PORT/healthz 30; then ok "restart: healthy after $(ms $t) ms"; else bad "restart"; fi
podman logs "$APP" 2>&1 | grep -E "bootstrap done" | sed 's/^/   | /'
check "restart created nothing again" sh -c "[ \$(podman logs $APP 2>&1 | grep -c 'created') = 5 ]"
podman pod rm -f -t 5 s6t-main >/dev/null; up
wait_http http://127.0.0.1:$PORT/healthz 60
check "containers removed and started again: data kept (still one user)" sh -c "curl -fsS http://127.0.0.1:$PORT/ | grep -q 'users: 1'"
echo "rotated-$(head -c 9 /dev/urandom | base64)" > secrets/db_app
podman restart -t 5 "$APP" >/dev/null
if wait_http http://127.0.0.1:$PORT/healthz 30; then ok "changed db_app secret: the role's password follows on restart"; else bad "secret rotation"; fi
check "health check command inside the container" podman exec "$APP" /no50kyear healthcheck
podman pod rm -f -t 5 s6t-main >/dev/null

# ---- one pod per case
ENVS=(-e NO50KYEAR_DB_OWNER_PASSWORD=o-pw -e NO50KYEAR_DB_APP_PASSWORD=a-pw -e NO50KYEAR_DB_AUTH_PASSWORD=u-pw)
SUPER=(-e NO50KYEAR_DB_SUPERUSER=postgres -e NO50KYEAR_DB_SUPERUSER_PASSWORD=su-pw)
pod() { podman pod create --name "$1" "${@:2}" >/dev/null; }
db()  { podman run -d --pod "$1" --name "$1-db" -e POSTGRES_PASSWORD=su-pw "docker.io/library/postgres:$2" >/dev/null; H=(-e NO50KYEAR_DB_HOST=$(ip_of "$1")); }
run_exit() { local p=$1; shift; podman run --rm --pod "$p" "${H[@]}" "$@" > out/last.log 2>&1; echo $?; }

echo; echo "## two app containers starting at the same moment on an empty server"
pod s6t-two -p 127.0.0.1:$((PORT+1)):8080 -p 127.0.0.1:$((PORT+2)):8081
db s6t-two 18
for i in 1 2; do podman run -d --pod s6t-two --name s6t-two-app$i "${H[@]}" "${SUPER[@]}" "${ENVS[@]}" -e NO50KYEAR_LISTEN=0.0.0.0:$((8079+i)) \
  -e NO50KYEAR_ADMIN_EMAIL=a@example.org -e NO50KYEAR_ADMIN_PASSWORD=x no50kyear-s6 >/dev/null & done; wait
if wait_http http://127.0.0.1:$((PORT+1))/healthz 90 && wait_http http://127.0.0.1:$((PORT+2))/healthz 30; then ok "both healthy"; else bad "both healthy"; fi
check "one administrator, not two" sh -c "curl -fsS http://127.0.0.1:$((PORT+1))/ | grep -q 'users: 1'"
check "no error in either log" sh -c "! podman logs s6t-two-app1 2>&1 | grep -qi error && ! podman logs s6t-two-app2 2>&1 | grep -qi error"
podman logs s6t-two-app1 2>&1 | grep -c created | sed 's/^/   app1 created: /'; podman logs s6t-two-app2 2>&1 | grep -c created | sed 's/^/   app2 created: /'

echo; echo "## configuration errors (against the server of the previous case)"
c=$(run_exit s6t-two no50kyear-s6); [ "$c" = 2 ] && ok "missing passwords: exit 2 — $(tail -1 out/last.log)" || bad "missing passwords: exit $c"
c=$(run_exit s6t-two "${ENVS[@]}" -e NO50KYEAR_DB_APP_PASSWORD_FILE=/nope no50kyear-s6); [ "$c" = 2 ] && ok "value and _FILE both set: exit 2 — $(tail -1 out/last.log)" || bad "both set: exit $c"
c=$(run_exit s6t-two "${ENVS[@]}" -e NO50KYEAR_DB_SUPERUSER=postgres -e NO50KYEAR_DB_SUPERUSER_PASSWORD=bad no50kyear-s6)
[ "$c" = 4 ] && ok "wrong superuser password: exit 4 at once — $(tail -1 out/last.log | cut -c1-120)" || bad "wrong superuser password: exit $c $(tail -1 out/last.log)"
c=$(run_exit s6t-two "${ENVS[@]}" -e NO50KYEAR_DB_OWNER_PASSWORD=wrong no50kyear-s6 bootstrap)
[ "$c" = 4 ] && ok "wrong owner password: exit 4 — $(head -1 out/last.log | cut -c1-120)" || bad "wrong owner password: exit $c $(tail -1 out/last.log)"
podman pod rm -f -t 2 s6t-two >/dev/null
pod s6t-none; H=(-e NO50KYEAR_DB_HOST=127.0.0.1)
t=$(now); c=$(run_exit s6t-none "${ENVS[@]}" no50kyear-s6); [ "$c" = 5 ] && ok "no server: exit 5 after $(ms $t) ms — $(tail -1 out/last.log | cut -c1-100)" || bad "no server: exit $c"
podman pod rm -f s6t-none >/dev/null

echo; echo "## PostgreSQL 17"
pod s6t-old; db s6t-old 17; wait_pg s6t-old-db; sleep 2; wait_pg s6t-old-db
c=$(run_exit s6t-old "${SUPER[@]}" "${ENVS[@]}" no50kyear-s6); [ "$c" = 3 ] && ok "refused with exit 3 — $(tail -1 out/last.log)" || bad "PostgreSQL 17: exit $c $(tail -1 out/last.log)"
check "nothing was created on the old server" sh -c "[ \"\$(podman exec -i s6t-old-db psql -U postgres -AtX -c \"select count(*) from pg_roles where rolname like 'no50kyear%'\")\" = 0 ]"
podman pod rm -f -t 2 s6t-old >/dev/null

echo; echo "## without a superuser connection"
pod s6t-dba -p 127.0.0.1:$((PORT+3)):8080; db s6t-dba 18; wait_pg s6t-dba-db; sleep 2; wait_pg s6t-dba-db
c=$(run_exit s6t-dba "${ENVS[@]}" no50kyear-s6); cp out/last.log out/needs-dba.log
[ "$c" = 4 ] && grep -q "CREATE ROLE no50kyear_owner LOGIN BYPASSRLS" out/last.log && ok "empty server: exit 4 and the SQL to run is printed" || bad "empty server: exit $c"
podman run --rm --pod s6t-dba "${H[@]}" "${ENVS[@]}" no50kyear-s6 print-sql > out/dba.sql
sed -e "s/<password of no50kyear_owner>/o-pw/; s/<password of no50kyear_app>/a-pw/; s/<password of no50kyear_auth>/u-pw/" out/dba.sql | grep -v "btree_gist" | psql s6t-dba-db -v ON_ERROR_STOP=1 >/dev/null
c=$(run_exit s6t-dba "${ENVS[@]}" no50kyear-s6 bootstrap)
[ "$c" = 4 ] && grep -q "CREATE EXTENSION btree_gist" out/last.log && ok "one extension left out by the administrator: exit 4, names it — $(tail -1 out/last.log)" || bad "partial preparation: exit $c"
psql s6t-dba-db -d no50kyear -c "CREATE EXTENSION btree_gist" >/dev/null
podman run -d --pod s6t-dba --name s6t-dba-app "${H[@]}" "${ENVS[@]}" -e NO50KYEAR_ADMIN_EMAIL=a@example.org -e NO50KYEAR_ADMIN_PASSWORD=x no50kyear-s6 >/dev/null
if wait_http http://127.0.0.1:$((PORT+3))/healthz 30; then ok "after the administrator ran the printed SQL: starts without a superuser"; else bad "start without superuser"; podman logs s6t-dba-app | tail -5; fi
podman pod rm -f -t 2 s6t-dba >/dev/null

echo; echo "## network without internet access"
podman network create --internal s6t-int >/dev/null
pod s6t-off --network s6t-int; db s6t-off 18
podman run -d --pod s6t-off --name s6t-off-app "${H[@]}" "${SUPER[@]}" "${ENVS[@]}" no50kyear-s6 >/dev/null
probe() { podman run --rm --pod s6t-off docker.io/library/busybox:latest "$@"; }
for _ in $(seq 1 60); do probe wget -q -T 2 -O - http://127.0.0.1:8080/healthz >/dev/null 2>&1 && break; sleep 1; done
if probe wget -q -T 4 -O /dev/null http://93.184.215.14/ >/dev/null 2>&1 || probe wget -q -T 4 -O /dev/null http://example.org/ >/dev/null 2>&1; then bad "the internal network has a way out"; else ok "the internal network really has no way out"; fi
check "bootstrap and page work there" sh -c "podman run --rm --pod s6t-off docker.io/library/busybox:latest wget -q -T 4 -O - http://127.0.0.1:8080/ | grep -q 'users: 0'"
check "script and stylesheet load there" podman run --rm --pod s6t-off docker.io/library/busybox:latest sh -c 'wget -q -T 4 -O /dev/null http://127.0.0.1:8080/assets/htmx.min.js && wget -q -T 4 -O /dev/null http://127.0.0.1:8080/assets/app.css'
check "no failed lookup or connection attempt in the app log" sh -c "! podman logs s6t-off-app 2>&1 | grep -Eqi 'error|resolve|timed out'"

echo; echo "$PASS passed, $FAIL failed"
[ "$FAIL" = 0 ]
