#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Every source file written for No50kyear names its licence in the first three
# lines (docs/adr/0010-licensing.md). Vendored files and spikes are exempt.
set -euo pipefail
cd "$(dirname "$0")/.."
missing=0
while IFS= read -r file; do
  if ! head -n 3 "$file" | grep -q 'SPDX-License-Identifier: MIT OR Apache-2.0'; then
    echo "no licence header: $file"
    missing=$((missing + 1))
  fi
done < <(git ls-files -- 'crates/**/*.rs' 'migrations/*.sql' 'assets/**/*.css' 'assets/**/*.js' 'scripts/*' 'e2e/*.js' 'e2e/*.sh' 'e2e/tests/*.js' \
           ':!assets/vendor/**')
if [ "$missing" -gt 0 ]; then
  echo "$missing file(s) without 'SPDX-License-Identifier: MIT OR Apache-2.0'"
  exit 1
fi
echo "licence headers: ok"
