#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# The upgrade matrix of plan 8.7: deploy/test-upgrade.sh from every release
# there was to the program of this tree, one after the other, with a line
# per release at the end.
#
#   deploy/test-upgrade-all.sh [VERSION…]   default: every release
#
# The programs of the old releases are kept in ~/.cache/no50kyear as
# no50kyear-<version> (NO50KYEAR_OLD_DIR overrides): 0.1.0 is a debug
# build that reads its assets from target/upgrade/src (see
# test-upgrade.sh), the others are release builds that carry theirs. A
# missing one is reported, not skipped silently. Needs what test-upgrade.sh
# needs, and pg_dump / pg_restore of PostgreSQL 18.
set -uo pipefail
cd "$(dirname "$0")/.."
DIR=${NO50KYEAR_OLD_DIR:-$HOME/.cache/no50kyear}
VERSIONS=("$@")
[ ${#VERSIONS[@]} -eq 0 ] && VERSIONS=(0.1.0 0.2.0 0.4.0 0.5.0 0.6.0 0.7.0 0.8.0 0.8.1 0.9.0 1.0.0 1.1.0 1.1.1 1.2.0 1.3.0 1.3.1)
LOGS=$(mktemp -d)
SUMMARY=()
FAILED=0
for v in "${VERSIONS[@]}"; do
  bin=$DIR/no50kyear-$v
  if [ ! -x "$bin" ]; then
    SUMMARY+=("$v  MISSING ($bin)"); FAILED=1; continue
  fi
  echo "# $v"
  start=$(date +%s)
  NO50KYEAR_OLD_BINARY=$bin deploy/test-upgrade.sh >"$LOGS/$v.log" 2>&1
  code=$?
  took=$(( $(date +%s) - start ))
  result=$(tail -1 "$LOGS/$v.log")
  if [ $code -eq 0 ]; then SUMMARY+=("$v  ok    $result (${took}s)")
  else SUMMARY+=("$v  FAIL  $result (${took}s), log $LOGS/$v.log"); FAILED=1
    grep '^FAIL' "$LOGS/$v.log" | sed 's/^/    /'
  fi
done
echo; echo "## from each release to $(target/debug/no50kyear --version 2>/dev/null)"
printf '%s\n' "${SUMMARY[@]}"
exit $FAILED
