#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# The load tests of plan 8.5 (PROGRESS Q158, operator guide "Measured
# numbers"). Makes a database no50kyear_load on the server of DATABASE_URL
# (a superuser), initialises an instance there, starts it on 127.0.0.1:8090
# with the release binary, and runs the load tool against it.
#
#   scripts/load-test.sh seed            # the data set (about an hour at full size)
#   scripts/load-test.sh serve           # only the server, in the foreground
#   scripts/load-test.sh run [ARGS…]     # people at work (see no50kyear-load run --help)
#   scripts/load-test.sh bulk            # import, export, batch PDF
#   scripts/load-test.sh rule [--off]    # rules with conditions on the items, or without
#   scripts/load-test.sh tour            # every workspace once cold, once warm
#
# SEED_ARGS passes options to `seed` (e.g. "--workspaces 20 --rows 100000"
# for a quick try). SERVE_ENV passes settings to the server (e.g.
# "NO50KYEAR_DB_POOL=40"). The roles keep the passwords of the test server.
set -euo pipefail
cd "$(dirname "$0")/.."

: "${DATABASE_URL:?DATABASE_URL must name a PostgreSQL 18 superuser}"
host=$(sed -E 's#^[a-z]+://[^@]*@([^:/]+).*#\1#' <<<"$DATABASE_URL")
port=$(sed -E 's#^[a-z]+://[^@]*@[^:/]+:([0-9]+).*#\1#' <<<"$DATABASE_URL")
super_user=$(sed -E 's#^[a-z]+://([^:]+):.*#\1#' <<<"$DATABASE_URL")
super_password=$(sed -E 's#^[a-z]+://[^:]+:([^@]+)@.*#\1#' <<<"$DATABASE_URL")
load_url="postgres://$super_user:$super_password@$host:$port/no50kyear_load"
work=${LOAD_DIR:-target/load}
mkdir -p "$work/files"

export NO50KYEAR_DB_HOST=$host NO50KYEAR_DB_PORT=$port NO50KYEAR_DB_NAME=no50kyear_load
export NO50KYEAR_DB_TLS=off
export NO50KYEAR_DB_OWNER_PASSWORD=${NO50KYEAR_TEST_OWNER_PASSWORD:-owner}
export NO50KYEAR_DB_APP_PASSWORD=${NO50KYEAR_TEST_APP_PASSWORD:-app}
export NO50KYEAR_DB_AUTH_PASSWORD=${NO50KYEAR_TEST_AUTH_PASSWORD:-auth}
export NO50KYEAR_LISTEN=127.0.0.1:8090
export NO50KYEAR_TRUSTED_PROXIES=127.0.0.1
export NO50KYEAR_DATA_DIR=$PWD/$work
export NO50KYEAR_FILES_DIR=$PWD/$work/files
export NO50KYEAR_LOG_LEVEL=${NO50KYEAR_LOG_LEVEL:-warn}
bin=target/release/no50kyear
load=target/release/no50kyear-load

build() {
    cargo build --release -p no50kyear-cli -p no50kyear-load
}

serve() {
    # shellcheck disable=SC2086
    exec env ${SERVE_ENV:-} "$bin" serve
}

case "${1:-}" in
seed)
    build
    psql "$DATABASE_URL" -c "DROP DATABASE IF EXISTS no50kyear_load WITH (FORCE)"
    rm -rf "$work/files" && mkdir -p "$work/files"
    NO50KYEAR_DB_SUPERUSER=$super_user NO50KYEAR_DB_SUPERUSER_PASSWORD=$super_password \
        NO50KYEAR_ADMIN_EMAIL=admin@load.test NO50KYEAR_ADMIN_PASSWORD=load-test-password \
        "$bin" init
    serve > "$work/server.log" 2>&1 &
    server=$!
    trap 'kill $server 2>/dev/null' EXIT
    sleep 3
    # shellcheck disable=SC2086
    "$load" --state "$work/state.json" seed --database "$load_url" ${SEED_ARGS:-}
    ;;
serve)
    build
    serve
    ;;
run | bulk | rule | tour)
    what=$1
    shift
    build
    serve > "$work/server.log" 2>&1 &
    server=$!
    trap 'kill $server 2>/dev/null' EXIT
    sleep 3
    extra=()
    [ "$what" = bulk ] && extra=(--database "$load_url")
    "$load" --state "$work/state.json" "$what" "${extra[@]}" "$@"
    ;;
*)
    sed -n '3,18p' "$0"
    exit 2
    ;;
esac
