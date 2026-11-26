#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Starts a No50kyear server for the browser tests: a database of its own
# (made anew on every start) on the development PostgreSQL, the first
# administrator with a password that is generated here and kept in
# e2e/.state, files and backups in e2e/.state/data.
#
# The three database roles are those of the test server: their passwords
# must be the ones the Rust tests use, or `init` would change them under
# every other test (CLAUDE.md).
set -euo pipefail
cd "$(dirname "$0")/.."

ADMIN_URL="${DATABASE_URL:-postgres://postgres:no50kyear@127.0.0.1:5440/postgres}"
STATE="$PWD/e2e/.state"
rm -rf "$STATE"
mkdir -p "$STATE/data"
head -c 18 /dev/urandom | base64 | tr -d '\n' > "$STATE/admin-password"
chmod 600 "$STATE/admin-password"

psql "$ADMIN_URL" -q -c 'DROP DATABASE IF EXISTS no50kyear_e2e WITH (FORCE)'

rest="${ADMIN_URL#*://}"; userinfo="${rest%%@*}"; hostpart="${rest#*@}"; hostport="${hostpart%%/*}"
export NO50KYEAR_DB_HOST="${hostport%%:*}"
export NO50KYEAR_DB_PORT="${hostport##*:}"
export NO50KYEAR_DB_NAME=no50kyear_e2e
export NO50KYEAR_DB_TLS=off
export NO50KYEAR_DB_SUPERUSER="${userinfo%%:*}"
export NO50KYEAR_DB_SUPERUSER_PASSWORD="${userinfo#*:}"
export NO50KYEAR_DB_OWNER_PASSWORD="${NO50KYEAR_TEST_OWNER_PASSWORD:-owner}"
export NO50KYEAR_DB_APP_PASSWORD="${NO50KYEAR_TEST_APP_PASSWORD:-app}"
export NO50KYEAR_DB_AUTH_PASSWORD="${NO50KYEAR_TEST_AUTH_PASSWORD:-auth}"
export NO50KYEAR_ADMIN_EMAIL=admin@example.org
export NO50KYEAR_ADMIN_PASSWORD_FILE="$STATE/admin-password"
export NO50KYEAR_DATA_DIR="$STATE/data"
export NO50KYEAR_LISTEN=127.0.0.1:8099
export NO50KYEAR_SECURE_COOKIES=never
# A tile source on a host that does not exist: the test of maps (09)
# answers the tiles itself, so nothing goes out of this machine.
export NO50KYEAR_MAP_TILES='http://tiles.invalid/{z}/{x}/{y}.png'
export NO50KYEAR_MAP_ATTRIBUTION='Test tiles'
export NO50KYEAR_CONFIG=

# What the server says goes to a file: the tests' report stays readable.
exec cargo run -q -p no50kyear-cli -- serve --init >"$STATE/server.log" 2>&1
