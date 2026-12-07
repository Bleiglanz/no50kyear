#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# The upgrade from an earlier release (plans 3.8 and 8.7): the binary of the
# old release makes a database and installs the sample workspace in it
# through its pages, and gets a data set of 20 000 more items with history;
# the binary of this tree migrates that database and serves it.
# Afterwards the records, views, form layouts and translations are what
# they were, and what later releases bring (boards, calendars, print layouts,
# live updates, comments, pages, public links, the data-model graph,
# bundles, templates, the backups page, branding) works on the old workspace.
# Then the way back (8.7): the old program refuses the migrated database;
# the dump taken before the upgrade is restored and the old program serves
# it as it was; and the backup `migrate` wrote of the workspace is restored
# by the old program. `deploy/test-upgrade-all.sh` runs this for every
# release.
#
#   deploy/test-upgrade.sh     needs cargo, curl, psql and the development
#                              PostgreSQL 18 of docs/PROGRESS.md Q1 (DATABASE_URL)
#
# The old binary is the program of release 0.1.0, kept in
# ~/.cache/no50kyear/no50kyear-0.1.0 or named by NO50KYEAR_OLD_BINARY — or
# that of 0.4.0 (the static binary of its release archive, which carries
# its assets): NO50KYEAR_OLD_BINARY=~/.cache/no50kyear/no50kyear-0.4.0 (or
# -0.2.0, -0.5.0, -0.6.0, -0.7.0, -0.8.0, -0.8.1, -0.9.0, -1.0.0). The 0.1.0 binary is a debug build: it reads its assets at run time from the tree it
# was built in, target/upgrade/src (assets/ and an empty
# crates/no50kyear-web/), which `cargo clean` removes — put the assets of
# the tag v0.1.0 back there, or every page of the old server panics. The database
# `no50kyear_upgrade` is made anew and dropped at the end. The three roles
# are those of the test server, with its passwords (CLAUDE.md).
set -uo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
PORT=${PORT:-8097}
URL="http://127.0.0.1:$PORT"
PASS=0; FAIL=0
ok()    { PASS=$((PASS+1)); echo "ok   $*"; }
bad()   { FAIL=$((FAIL+1)); echo "FAIL $*"; }
check() { local name=$1; shift; if "$@" >"$STATE/out" 2>&1; then ok "$name"; else bad "$name"; sed 's/^/     /' "$STATE/out" | tail -5; fi; }
# An answer that is not an error: 2xx or 3xx.
fine() { [ "$1" -ge 200 ] && [ "$1" -lt 400 ]; }
wait_http() { for _ in $(seq 1 $(( $2 * 10 ))); do curl -fsS -o /dev/null "$1" 2>/dev/null && return 0; sleep 0.1; done; return 1; }

ADMIN_URL="${DATABASE_URL:-postgres://postgres:no50kyear@127.0.0.1:5440/postgres}"
DB_URL="${ADMIN_URL%/*}/no50kyear_upgrade"
q() { psql "$DB_URL" -AtX -c "$1"; }

STATE=$(mktemp -d)
SERVER=
cleanup() {
  [ "$FAIL" -gt 0 ] && [ -f "$STATE/server.log" ] && { echo "## the end of the server's log"; grep -m8 -iE "panick|error|warn" "$STATE/server.log" | cut -c1-400; }
  [ -n "$SERVER" ] && kill "$SERVER" 2>/dev/null && wait "$SERVER" 2>/dev/null
  psql "$ADMIN_URL" -q -c 'DROP DATABASE IF EXISTS no50kyear_upgrade WITH (FORCE)' >/dev/null 2>&1
  rm -rf "$STATE"
}
trap cleanup EXIT

echo "## build"
# The binary of release 0.1.0: given, or kept where an earlier run left it.
OLD=${NO50KYEAR_OLD_BINARY:-$HOME/.cache/no50kyear/no50kyear-0.1.0}
if [ ! -x "$OLD" ]; then
  echo "FAIL no binary of 0.1.0 at $OLD (set NO50KYEAR_OLD_BINARY)"; exit 1
fi
# Where the old release leaves the database.
case "$("$OLD" --version | awk '{print $2}')" in
  0.1.0) OLD_AT=10 ;;
  0.2.0) OLD_AT=14 ;;
  0.4.0) OLD_AT=21 ;;
  0.5.0) OLD_AT=30 ;;
  0.6.0) OLD_AT=32 ;;
  0.7.0) OLD_AT=34 ;;
  0.8.0|0.8.1) OLD_AT=35 ;;
  0.9.0) OLD_AT=36 ;;
  1.0.0) OLD_AT=43 ;;
  1.1.0|1.1.1) OLD_AT=44 ;;
  1.2.0) OLD_AT=47 ;;
  1.3.0) OLD_AT=47 ;;
  1.3.1) OLD_AT=47 ;;
  *) echo "FAIL $OLD is not a release this test knows"; exit 1 ;;
esac
cargo build -q --locked -p no50kyear-cli || { echo "FAIL build"; exit 1; }
NEW=$ROOT/target/debug/no50kyear
NEW_AT=$(ls "$ROOT"/migrations/*.sql | wc -l)
echo "old: $("$OLD" --version)   new: $("$NEW" --version)"

rest="${ADMIN_URL#*://}"; userinfo="${rest%%@*}"; hostpart="${rest#*@}"; hostport="${hostpart%%/*}"
export NO50KYEAR_DB_HOST="${hostport%%:*}"
export NO50KYEAR_DB_PORT="${hostport##*:}"
export NO50KYEAR_DB_NAME=no50kyear_upgrade
export NO50KYEAR_DB_TLS=off
export NO50KYEAR_DB_SUPERUSER="${userinfo%%:*}"
export NO50KYEAR_DB_SUPERUSER_PASSWORD="${userinfo#*:}"
export NO50KYEAR_DB_OWNER_PASSWORD="${NO50KYEAR_TEST_OWNER_PASSWORD:-owner}"
export NO50KYEAR_DB_APP_PASSWORD="${NO50KYEAR_TEST_APP_PASSWORD:-app}"
export NO50KYEAR_DB_AUTH_PASSWORD="${NO50KYEAR_TEST_AUTH_PASSWORD:-auth}"
export NO50KYEAR_ADMIN_EMAIL=admin@example.org
head -c 18 /dev/urandom | base64 | tr -d '\n' > "$STATE/admin-password"
export NO50KYEAR_ADMIN_PASSWORD_FILE="$STATE/admin-password"
export NO50KYEAR_DATA_DIR="$STATE/data"
export NO50KYEAR_LISTEN=127.0.0.1:$PORT
export NO50KYEAR_SECURE_COOKIES=never
export NO50KYEAR_CONFIG=
mkdir -p "$STATE/data"
psql "$ADMIN_URL" -q -c 'DROP DATABASE IF EXISTS no50kyear_upgrade WITH (FORCE)' >/dev/null

# A browser of curl: a cookie jar, the CSRF token of the last page.
JAR=$STATE/cookies
TOKEN=
page() { curl -sS -b "$JAR" -c "$JAR" "$URL$1"; }
token() { TOKEN=$(page / | grep -o 'x-csrf-token&quot;:&quot;[^&]*' | head -1 | sed 's/.*&quot;//'); }
send() { # METHOD PATH FORM → status
  curl -sS -o "$STATE/answer" -w '%{http_code}' -b "$JAR" -c "$JAR" -X "$1" \
    -H "X-CSRF-Token: $TOKEN" -H 'HX-Request: true' --data "$3" "$URL$2"
}
login() {
  rm -f "$JAR"
  local csrf
  csrf=$(page /login | grep -o 'name="_csrf" value="[^"]*"' | head -1 | sed 's/.*value="//; s/"$//')
  curl -sS -o /dev/null -b "$JAR" -c "$JAR" --data-urlencode "_csrf=$csrf" --data-urlencode "email=admin@example.org" \
    --data-urlencode "password=$(cat "$STATE/admin-password")" --data "next=" "$URL/login"
  token
}
serve() {
  "$1" serve ${2:-} >>"$STATE/server.log" 2>&1 &
  SERVER=$!
  wait_http "$URL/healthz" 120
}
stop() { kill "$SERVER" 2>/dev/null; wait "$SERVER" 2>/dev/null; SERVER=; }

echo; echo "## 0.1.0 makes the database and the sample"
check "0.1.0 starts with --init" serve "$OLD" --init
login
check "an organization is made" fine "$(send POST /admin/organizations 'name=Acme')"
ORG=$(q "SELECT max(id) FROM meta.organization")
check "the sample is installed" test "$(send POST "/o/$ORG/samples/inventory" '')" = 204
WS=$(q "SELECT max(id) FROM meta.workspace")
APP=/w/$WS/a/inventory
"$OLD" worker --once >/dev/null 2>&1 || true
# Something written through the pages of 0.1: a record changed.
check "the old release changes a record" fine "$(send PATCH "$APP/t/items/r/2" '_form=1&rev=1&f.name=Hex+nut+M8+zinc&f.number=F-1002&f.category=%231&f.location=%231&f.stock=80&f.minimum_stock=100&f.active=true')"
# A data set beyond the sample, written past the pages as a load of an old
# installation might have been: 20 000 items, a quarter of them changed
# once (history entries).
ADMIN_ID=$(q "SELECT id FROM meta.usr WHERE email = 'admin@example.org'")
check "20 000 items are added" q "INSERT INTO ws_${WS}_v.items (name, number, stock, minimum_stock, active, created_by, updated_by)
  SELECT 'Load item ' || g, 'L-' || g, g % 500, 10, g % 7 <> 0, '$ADMIN_ID', '$ADMIN_ID' FROM generate_series(1, 20000) g"
check "5 000 of them are changed" q "UPDATE ws_${WS}_v.items SET stock = stock + 1, updated_by = '$ADMIN_ID' WHERE number LIKE 'L-%' AND (substr(number, 3))::int % 4 = 0"
stop

snapshot() { # [WORKSPACE]
  local WS=${1:-$WS}
  q "SELECT 'rows ' || string_agg(x, ' ' ORDER BY x) FROM (
       SELECT c.relname || '=' || (xpath('/row/n/text()', query_to_xml('SELECT count(*) AS n FROM ws_${WS}_v.' || quote_ident(c.relname), false, true, '')))[1]::text AS x
       FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = 'ws_${WS}_v' AND c.relkind = 'v') y"
  q "SELECT 'names ' || string_agg(name || '/' || number, ',' ORDER BY id) FROM ws_${WS}_v.items"
  q "SELECT 'views ' || string_agg(internal_name || ':' || md5(def::text), ',' ORDER BY id) FROM meta.view WHERE workspace_id = $WS"
  q "SELECT 'forms ' || count(*) || ':' || coalesce(md5(string_agg(def::text, ',' ORDER BY id)), '') FROM meta.form_layout WHERE workspace_id = $WS"
  q "SELECT 'translations ' || count(*) FROM meta.translation WHERE workspace_id = $WS"
  q "SELECT 'history ' || count(*) FROM ws_${WS}.history"
  q "SELECT 'rules ' || count(*) FROM meta.permission_rule r JOIN meta.tbl t ON t.id = r.tbl_id WHERE t.workspace_id = $WS"
}
snapshot > "$STATE/before"
check "the old database is at migration $OLD_AT" test "$(q 'SELECT max(version) FROM meta.schema_migration')" = "$OLD_AT"
check "the old release wrote the change of the record" grep -q 'Hex nut M8 zinc' "$STATE/before"
check "the data set is there" test "$(q "SELECT count(*) FROM ws_${WS}_v.items WHERE number LIKE 'L-%'")" = 20000

echo; echo "## this binary migrates it"
# What the operator guide asks for before an upgrade: a dump of the database.
check "a dump of the old database is taken" pg_dump -Fc -f "$STATE/before.dump" "$DB_URL"
check "migrate" "$NEW" migrate
PRE=$(ls "$STATE"/data/backups/before-migration-*/ws_"$WS"-*.zip 2>/dev/null | head -1)
# A release without a migration (a patch) has nothing to back up before.
if [ "$OLD_AT" = "$NEW_AT" ]; then
  check "migrate has nothing to do and backs nothing up" test -z "$PRE"
else
  check "migrate wrote a backup of the workspace first" test -s "$PRE"
fi
check "the database is at migration $NEW_AT" test "$(q 'SELECT max(version) FROM meta.schema_migration')" = "$NEW_AT"
check "doctor finds nothing wrong" "$NEW" doctor
snapshot > "$STATE/after"
if diff -u "$STATE/before" "$STATE/after"; then ok "records, views, forms, translations, history and rules are unchanged"; else bad "something changed in the upgrade"; fi
check "the tables of 0.1 got the column of card places" test "$(q "SELECT count(*) FROM information_schema.columns WHERE table_schema = 'ws_$WS' AND column_name = 'pos'")" -ge 7

echo; echo "## and serves it, with what 0.2 brings"
check "this binary starts" serve "$NEW"
login
check "the items are shown" sh -c "curl -sS -b '$JAR' '$URL$APP/t/items/v/all' | grep -q 'Hex nut M8 zinc'"
check "the view of 0.1 is shown, grouped" sh -c "curl -sS -b '$JAR' '$URL$APP/t/items/v/by_category' | grep -q 'nx-group'"
check "the history of the changed record is there" sh -c "curl -sS -b '$JAR' '$URL$APP/t/items/r/2/history' | grep -q 'Hex nut M8 zinc'"
O=$APP/t/purchase_orders
check "a view of 0.1 data is made" fine "$(send POST "$O/views" 'from=all&name=Board')"
check "it becomes a board" fine "$(send PUT "$O/v/board" 'name=Board&internal_name=board&rev=1&c.number.on=1&no_filter=1&board_by=state')"
check "the board is shown" sh -c "curl -sS -b '$JAR' '$URL$O/v/board' | grep -q 'id=\"nx-board\"'"
RECEIVED=$(curl -sS -b "$JAR" "$URL$O/v/board" | python3 -Ic 'import re, sys, urllib.parse
m = re.search(r"data-key=\"([^\"]*)\"><header[^>]*><h2>(?:<[^>]*>)*Received<", sys.stdin.read())
print(urllib.parse.quote(m.group(1).replace("&quot;", "\"").replace("&amp;", "&"), safe="") if m else "")')
check "a card is moved on it" fine "$(send PATCH "$O/v/board/move" "record=2&rev=1&to=$RECEIVED")"
check "the order has the state of its column" test "$(q "SELECT o.label FROM ws_${WS}_v.purchase_orders p JOIN meta.choice_option o ON o.id = p.state WHERE p.id = 2")" = Received
check "a calendar view is made" fine "$(send POST "$O/views" 'from=all&name=Calendar')"
check "it becomes a calendar" fine "$(send PUT "$O/v/calendar" 'name=Calendar&internal_name=calendar&rev=1&c.number.on=1&no_filter=1&calendar_start=ordered_on')"
check "the calendar is shown" sh -c "curl -sS -b '$JAR' '$URL$O/v/calendar?at=2026-04-14&span=month' | grep -q 'PO-2026-002'"
check "a print layout is made" fine "$(send POST "$O/prints" 'name=Order')"
check "an order of 0.1 prints" sh -c "curl -sS -b '$JAR' '$URL$O/r/1/print/order' | head -c 5 | grep -q '%PDF-'"
check "the stream of live updates opens" sh -c "curl -sS -m 2 -o /dev/null -w '%{http_code}' -b '$JAR' '$URL/w/$WS/events?app=inventory&table=items' | grep -q 200"
check "a rich text field is added" fine "$(send POST "$APP/t/items/fields" 'name=Description&type=rich_text')"
check "a location field is added" fine "$(send POST "$APP/t/storage_locations/fields" 'name=Where&type=location')"
"$NEW" worker --once >/dev/null 2>&1 || true
check "the items are shown with the new field" sh -c "curl -sS -b '$JAR' '$URL$APP/t/items/v/all' | grep -q 'Description'"
echo; echo "## with what 0.4 brings"
check "a comment on a record of 0.1" fine "$(send POST "$APP/t/items/r/2/comments" 'body=Counted+after+the+upgrade')"
check "the comment is shown" sh -c "curl -sS -b '$JAR' '$URL$APP/t/items/r/2/comments' | grep -q 'Counted after the upgrade'"
check "a page is made" fine "$(send POST "$APP/pages" 'name=Overview')"
check "the page is shown" sh -c "curl -sS -b '$JAR' '$URL$APP/pages/overview' | grep -q 'Overview'"
LINK=$(curl -sS -b "$JAR" -H "X-CSRF-Token: $TOKEN" -H "HX-Request: true" --data "label=Shop" "$URL$APP/t/items/v/all/links" | grep -o '/p/[A-Za-z0-9_-]*' | head -1)
check "a public link to a view of 0.1" test -n "$LINK"
check "the link shows the items without a login" sh -c "curl -sS '$URL$LINK' | grep -q 'Hex nut M8 zinc'"
echo; echo "## with what 0.8 brings"
check "the data model of the old app is drawn" sh -c "curl -sS -b '$JAR' '$URL$APP/model' | grep -q 'data-table=\"items\"'"
check "a table of it is moved" test "$(send PUT "$APP/model/positions" 'table=items&x=500&y=60')" = 200
check "the place is kept" test "$(q "SELECT (settings->'diagram')::text FROM meta.tbl WHERE workspace_id = $WS AND internal_name = 'items'")" = '{"x": 500, "y": 60}'
check "the template gallery is shown" sh -c "curl -sS -b '$JAR' '$URL/w/$WS/templates' | grep -q 'Tasks'"
check "the old app is exported as a bundle" sh -c "curl -sS -b '$JAR' '$URL$APP/bundle' | head -c 2 | grep -q PK"
echo; echo "## with what 0.9 brings"
check "the home shows what changed lately" sh -c "curl -sS -b '$JAR' '$URL/w/$WS' | grep -q 'id=\"nx-home-changes\"'"
check "the backups page is shown" sh -c "curl -sS -b '$JAR' '$URL/w/$WS/settings/backups' | grep -q 'Back up now'"
check "a backup is written from the page" test "$(send POST "/w/$WS/settings/backups" '')" = 204
check "it is listed" sh -c "curl -sS -b '$JAR' '$URL/w/$WS/settings/backups' | grep -q 'data-backup=\"ws_$WS-'"
check "the organization is branded" test "$(send POST "/o/$ORG/branding" 'nav=%23123456&nav_on=1')" = 204
check "its workspace shows the colour" sh -c "curl -sS -b '$JAR' '$URL/w/$WS' | grep -q 'nx-brand-nav:#123456'"
check "a backup of the old workspace is written" "$NEW" backup "$WS" --out "$STATE/after.zip"
stop
check "no error in the log of the server" sh -c "! grep -q '\"level\":\"ERROR\"' '$STATE/server.log'"

echo; echo "## and back: rollback by restore"
# The old program must not run on what it does not know.
"$OLD" serve >"$STATE/refused.log" 2>&1 &
REFUSED=$!
if [ "$OLD_AT" = "$NEW_AT" ]; then
  # Same migrations: the old program may serve it, which is the way back.
  if wait_http "$URL/healthz" 5; then ok "the old program serves the database of the same migrations"; else bad "the old program refuses a database of its own migrations"; fi
  kill "$REFUSED" 2>/dev/null; wait "$REFUSED" 2>/dev/null
else
  if wait_http "$URL/healthz" 5; then bad "the old program serves the migrated database"; else ok "the old program refuses the migrated database"; fi
  kill "$REFUSED" 2>/dev/null; wait "$REFUSED" 2>/dev/null
  check "and says why" grep -q "this release knows only up to" "$STATE/refused.log"
fi
psql "$ADMIN_URL" -q -c 'DROP DATABASE no50kyear_upgrade WITH (FORCE)' >/dev/null
check "the dump is restored" pg_restore --create --exit-on-error -d "$ADMIN_URL" "$STATE/before.dump"
check "the database is at migration $OLD_AT again" test "$(q 'SELECT max(version) FROM meta.schema_migration')" = "$OLD_AT"
snapshot > "$STATE/back"
if diff -u "$STATE/before" "$STATE/back"; then ok "the restored database is what the old release left"; else bad "the restored database differs"; fi
check "the old program serves it again" serve "$OLD"
login
check "the items are shown by the old program" sh -c "curl -sS -b '$JAR' '$URL$APP/t/items/v/all' | grep -q 'Hex nut M8 zinc'"
stop
# The backup `migrate` wrote before it changed anything: the old program
# reads it, as a new workspace beside the original.
if [ "$OLD_AT" = "$NEW_AT" ]; then
  # No backup before a migration: the one this binary wrote afterwards.
  check "the old program restores the backup this binary wrote" "$OLD" restore "$STATE/after.zip" --organization "$ORG" --as admin@example.org --name Restored
else
  check "the old program restores the backup migrate wrote" "$OLD" restore "$PRE" --organization "$ORG" --as admin@example.org --name Restored
fi
WS2=$(q "SELECT max(id) FROM meta.workspace")
grep -E '^(rows|names|translations|rules) ' "$STATE/before" > "$STATE/before.some"
snapshot "$WS2" | grep -E '^(rows|names|translations|rules) ' > "$STATE/restored.some"
if [ -s "$STATE/restored.some" ] && diff -u "$STATE/before.some" "$STATE/restored.some"; then ok "its records, names, translations and rules are those of the original"; else bad "the restored workspace differs"; fi

echo; echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
