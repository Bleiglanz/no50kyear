#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Makes the vendored files of the script editor (plan 5.5) in assets/vendor
# from pinned npm packages. Not part of the build: run by hand when one of
# the versions below changes, and commit what it writes (with the lines of
# THIRD-PARTY.md, which it prints). Needs node and network.
#
#   codemirror.js        CodeMirror 6 and the parts the editor uses, as one
#                        ES module (bundled and minified by esbuild)
#   typescript.js        the TypeScript compiler, minified by esbuild; the
#                        editor's worker loads it with importScripts
#   typescript-lib.txt   the declarations of ES2023 and the DOM, which the
#                        worker checks scripts against, one file
set -euo pipefail
cd "$(dirname "$0")/.."
out="$PWD/assets/vendor"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
cd "$work"

npm init -y >/dev/null
npm install --silent --save-exact \
  codemirror@6.0.2 @codemirror/view@6.44.2 @codemirror/state@6.7.6 @codemirror/language@6.13.1 \
  @codemirror/commands@6.11.2 @codemirror/search@6.7.3 @codemirror/autocomplete@6.20.4 \
  @codemirror/lint@6.9.8 @codemirror/lang-javascript@6.2.5 \
  typescript@6.0.3 esbuild@0.28.2

cat > entry.js <<'EOF'
export { basicSetup } from 'codemirror';
export { EditorView, keymap, hoverTooltip } from '@codemirror/view';
export { EditorState } from '@codemirror/state';
export { indentWithTab } from '@codemirror/commands';
export { javascript } from '@codemirror/lang-javascript';
export { linter, lintGutter, forceLinting } from '@codemirror/lint';
export { autocompletion } from '@codemirror/autocomplete';
EOF
npx esbuild entry.js --bundle --format=esm --minify --legal-comments=none --outfile="$out/codemirror.js"
npx esbuild node_modules/typescript/lib/typescript.js --minify --legal-comments=inline --outfile="$out/typescript.js"

# The declarations: every lib the three name, in the order they need, the
# `/// <reference lib>` lines taken out (the worker checks with noLib).
node - "$out/typescript-lib.txt" <<'EOF'
const fs = require('fs');
const dir = 'node_modules/typescript/lib';
const seen = new Set();
const order = [];
const visit = (name) => {
  if (seen.has(name)) return;
  seen.add(name);
  const text = fs.readFileSync(`${dir}/lib.${name}.d.ts`, 'utf8');
  for (const m of text.matchAll(/\/\/\/ <reference lib="([^"]+)" \/>/g)) visit(m[1]);
  order.push(text.replace(/^\/\/\/ <reference lib="[^"]+" \/>\r?\n/gm, ''));
};
['es2023', 'dom', 'dom.iterable'].forEach(visit);
fs.writeFileSync(process.argv[2], order.join('\n'));
EOF

cp node_modules/codemirror/LICENSE "$out/codemirror.LICENSE"
cp node_modules/typescript/LICENSE.txt "$out/typescript.LICENSE" 2>/dev/null || cp node_modules/typescript/LICENSE "$out/typescript.LICENSE"
cp node_modules/typescript/ThirdPartyNoticeText.txt "$out/typescript.NOTICE" 2>/dev/null || cp node_modules/typescript/NOTICE.txt "$out/typescript.NOTICE"
cd "$out"
sha256sum codemirror.js typescript.js typescript-lib.txt
