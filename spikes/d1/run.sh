#!/usr/bin/env bash
# Design package D1: full run. Needs the no50kyear-pg18 container with the S2 database
# (no50kyear_s2, 10 M-row table), node and python3 with jsonschema.
set -euo pipefail
cd "$(dirname "$0")"
B=./target/release/d1
python3 gen_vectors.py
$B setup
$B vectors 30000        | tee out/vectors.log
python3 validate.py     | tee out/schema.log
python3 validate.py "${TMPDIR:-/tmp}/d1/cases.json" | tee -a out/schema.log
$B vectors 5000 broken  | grep -v '^  \|^MISMATCH' | tee out/vectors-broken.log
$B recursion            | tee out/recursion.log
$B session              | tee out/session.log
