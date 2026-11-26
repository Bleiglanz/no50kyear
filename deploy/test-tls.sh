#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# TLS to the database (ADR 5 §5), against a throwaway PostgreSQL 18 with a
# certificate made here: verified TLS connects and is really used; a CA
# that did not sign the certificate and a host name the certificate is not
# for are refused. Removes everything it created.
#
#   deploy/test-tls.sh        needs podman, openssl and a built debug binary (cargo build -p no50kyear-cli)
set -uo pipefail
cd "$(dirname "$0")/.."
PORT=${PORT:-15443}
BIN=${BIN:-target/debug/no50kyear}
PASS=0; FAIL=0
ok()  { PASS=$((PASS+1)); echo "ok   $*"; }
bad() { FAIL=$((FAIL+1)); echo "FAIL $*"; }
DIR=$(mktemp -d)
cleanup() { podman rm -f -t 2 nxt-tls >/dev/null 2>&1; rm -rf "$DIR"; }
trap cleanup EXIT
podman rm -f -t 2 nxt-tls >/dev/null 2>&1

# A CA, a server certificate for the name "localhost" only, and a second CA that signed nothing.
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=no50kyear test CA" -keyout "$DIR/ca.key" -out "$DIR/ca.crt" >/dev/null 2>&1
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=another CA" -keyout "$DIR/other.key" -out "$DIR/other.crt" >/dev/null 2>&1
openssl req -newkey rsa:2048 -nodes -subj "/CN=localhost" -keyout "$DIR/server.key" -out "$DIR/server.csr" >/dev/null 2>&1
printf 'subjectAltName=DNS:localhost\n' > "$DIR/ext"
openssl x509 -req -in "$DIR/server.csr" -CA "$DIR/ca.crt" -CAkey "$DIR/ca.key" -CAcreateserial -days 2 -extfile "$DIR/ext" -out "$DIR/server.crt" >/dev/null 2>&1
chmod 644 "$DIR"/*

podman run -d --name nxt-tls -p 127.0.0.1:$PORT:5432 -e POSTGRES_PASSWORD=of-the-superuser -v "$DIR:/certs:ro" \
  --entrypoint sh docker.io/library/postgres:18 -c \
  "mkdir /tls && cp /certs/server.crt /certs/server.key /tls/ && chown -R postgres /tls && chmod 600 /tls/server.key && \
   exec docker-entrypoint.sh postgres -c ssl=on -c ssl_cert_file=/tls/server.crt -c ssl_key_file=/tls/server.key -c log_connections=on" >/dev/null
for _ in $(seq 1 150); do podman exec nxt-tls pg_isready -U postgres -h 127.0.0.1 >/dev/null 2>&1 && break; sleep 0.2; done
sleep 1

no50kyear() { # host, tls mode, CA file, command…
  local host=$1 tls=$2 ca=$3; shift 3
  env -i PATH="$PATH" NO50KYEAR_CONFIG= NO50KYEAR_INIT_WAIT=5 NO50KYEAR_DB_HOST="$host" NO50KYEAR_DB_PORT=$PORT NO50KYEAR_DB_TLS="$tls" ${ca:+NO50KYEAR_DB_CA_FILE="$ca"} \
    NO50KYEAR_DB_SUPERUSER=postgres NO50KYEAR_DB_SUPERUSER_PASSWORD=of-the-superuser \
    NO50KYEAR_DB_OWNER_PASSWORD=owner-pw NO50KYEAR_DB_APP_PASSWORD=app-pw NO50KYEAR_DB_AUTH_PASSWORD=auth-pw "$BIN" "$@"
}

OUT=$(no50kyear localhost verify "$DIR/ca.crt" init 2>&1); CODE=$?
[ $CODE -eq 0 ] && ok "init over verified TLS" || bad "init over verified TLS (exit $CODE): $OUT"
OUT=$(no50kyear localhost verify "$DIR/ca.crt" doctor 2>&1); CODE=$?
[ $CODE -eq 0 ] && echo "$OUT" | grep -q "database.tls             verify (certificate and host name checked), CA from" && ok "doctor over verified TLS names the mode" || bad "doctor (exit $CODE): $OUT"
LOG=$(podman logs nxt-tls 2>&1)
echo "$LOG" | grep "connection authorized: user=no50kyear_app" | grep -q "SSL enabled" && ok "the server saw no50kyear_app connect with TLS" || bad "no TLS connection of no50kyear_app in the server log"

OUT=$(no50kyear localhost verify "$DIR/other.crt" doctor 2>&1); CODE=$?
[ $CODE -ne 0 ] && ok "a CA that did not sign the certificate is refused" || bad "connected with the wrong CA: $OUT"
OUT=$(no50kyear 127.0.0.1 verify "$DIR/ca.crt" doctor 2>&1); CODE=$?
[ $CODE -ne 0 ] && ok "a host name the certificate is not for is refused" || bad "connected to a host the certificate does not name: $OUT"
OUT=$(no50kyear localhost "" "$DIR/other.crt" doctor 2>&1); CODE=$?
[ $CODE -ne 0 ] && ok "a CA file alone means: verify" || bad "a CA file did not switch verification on: $OUT"
# Without verification the same server is reachable: preferred TLS, and none at all.
BEFORE=$(podman logs nxt-tls 2>&1 | grep -c "user=no50kyear_app.*SSL enabled")
OUT=$(no50kyear 127.0.0.1 prefer "" doctor 2>&1); CODE=$?
AFTER=$(podman logs nxt-tls 2>&1 | grep -c "user=no50kyear_app.*SSL enabled")
[ $CODE -eq 0 ] && [ "$AFTER" -gt "$BEFORE" ] && ok "prefer uses TLS when the server offers it" || bad "prefer (exit $CODE, $BEFORE -> $AFTER)"
OUT=$(no50kyear 127.0.0.1 off "" doctor 2>&1); CODE=$?
AFTER2=$(podman logs nxt-tls 2>&1 | grep -c "user=no50kyear_app.*SSL enabled")
[ $CODE -eq 0 ] && [ "$AFTER2" -eq "$AFTER" ] && ok "off connects without TLS" || bad "off (exit $CODE, $AFTER -> $AFTER2)"

echo; echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
