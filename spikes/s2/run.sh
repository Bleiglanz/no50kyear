#!/usr/bin/env bash
# Spike S2: full run. Needs the no50kyear-pg18 container (see spikes/s1/RESULT.md) and node.
set -euo pipefail
cd "$(dirname "$0")"
B=./target/release/s2
step() { echo; echo "## $*"; }
step setup;     $B setup
step vectors;   $B vectors 20000
step security;  $B security
step gen;       $B gen 10000000
step bench;     $B bench
