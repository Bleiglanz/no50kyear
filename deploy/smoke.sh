#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# What every installation must do once it runs (plan 8.7), through its
# pages with curl only: the first administrator signs in, makes an
# organization and installs the sample in it, the sample's pages show its
# records, an order prints as a PDF, and no page loads anything from
# another address (an air-gapped installation must work). Used by
# deploy/test-platforms.sh (Debian, Ubuntu) and by the workflow of the
# platforms (Windows, macOS).
#
#   deploy/smoke.sh URL ADMIN_EMAIL ADMIN_PASSWORD_FILE
#
# Prints a line per check ("ok …" / "FAIL …"); the exit code is the number
# of failures (0: all well).
set -uo pipefail
URL=${1:?URL}; EMAIL=${2:?ADMIN_EMAIL}; PASSWORD_FILE=${3:?ADMIN_PASSWORD_FILE}
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
JAR=$WORK/jar
FAIL=0
ok()  { echo "ok   $*"; }
bad() { echo "FAIL $*"; FAIL=$((FAIL+1)); }
check() { local name=$1; shift; if "$@" >"$WORK/out" 2>&1; then ok "$name"; else bad "$name"; tail -5 "$WORK/out" | sed 's/^/     /'; fi; }
page() { curl -sS -b "$JAR" -c "$JAR" "$URL$1"; }
send() { curl -sS -o "$WORK/answer" -w '%{http_code}' -b "$JAR" -c "$JAR" -X "$1" -H "X-CSRF-Token: $TOKEN" -H 'HX-Request: true' --data "$3" "$URL$2"; }
fine() { [ "$1" -ge 200 ] && [ "$1" -lt 400 ]; }
has() { page "$1" | grep -q "$2"; }

outside() { # PAGE-FILE: a page, and nothing in it from another address
  grep -q '<html' "$1" && ! grep -Eo '(src|href|action)="(https?:)?//[^"]*' "$1" | grep -v 'github.com/Bleiglanz'
}
page /login > "$WORK/login"
check "/login loads nothing from elsewhere" outside "$WORK/login"
csrf=$(cat "$WORK/login" | grep -o 'name="_csrf" value="[^"]*"' | head -1 | sed 's/.*value="//; s/"$//')
curl -sS -o /dev/null -b "$JAR" -c "$JAR" --data-urlencode "_csrf=$csrf" --data-urlencode "email=$EMAIL" \
  --data-urlencode "password=$(cat "$PASSWORD_FILE")" --data "next=" "$URL/login"
TOKEN=$(page / | grep -o 'x-csrf-token&quot;:&quot;[^&]*' | head -1 | sed 's/.*&quot;//')
check "the administrator signs in" test -n "$TOKEN"
check "an organization is made" fine "$(send POST /admin/organizations 'name=Smoke')"
ORG=$(page /admin | grep -o 'href="/o/[0-9]*"' | grep -o '[0-9]*' | sort -n | tail -1)
check "the sample is installed" test "$(send POST "/o/$ORG/samples/inventory" '')" = 204
WS=$(page "/o/$ORG" | grep -o 'href="/w/[0-9]*"' | grep -o '[0-9]*' | sort -n | tail -1)
APP=/w/$WS/a/inventory
check "the items are shown" has "$APP/t/items/v/all" 'Hex nut'
check "a record opens" has "$APP/t/items/r/2" 'Hex nut'
check "a print layout is made" fine "$(send POST "$APP/t/purchase_orders/prints" 'name=Order')"
check "an order prints" sh -c "curl -sS -b '$JAR' '$URL$APP/t/purchase_orders/r/1/print/order' | head -c 5 | grep -q '%PDF-'"
for p in / "/w/$WS" "$APP/t/items/v/all" "$APP/model"; do
  page "$p" > "$WORK/page"
  check "$p loads nothing from elsewhere" outside "$WORK/page"
done
exit $FAIL
