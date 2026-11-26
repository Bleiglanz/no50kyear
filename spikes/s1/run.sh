#!/usr/bin/env bash
# Spike S1: full measurement run. Needs the no50kyear-pg18 container (see RESULT.md).
set -euo pipefail
cd "$(dirname "$0")"
B=./target/release/s1
export S1_TMP="${S1_TMP:-/tmp/s1}"
step() { echo; echo "## $*"; }
step setup;            $B setup
step probe;            $B probe
step atomic;           $B atomic
step gen-big;          $B gen-big 10000000
step gen-many;         $B gen-many 500 30
step stats;            $B stats
step bench-catalog;    $B bench-catalog
step bench-dump;       $B bench-dump
step "history 12 months"; $B gen-history 12; $B stats; $B bench-dump many_0; $B atomic | tail -2
step "history 60 months"; $B gen-history 60; $B stats; $B bench-dump many_0; $B atomic | tail -2
step bench-catalog;    $B bench-catalog
step bench-ddl;        $B bench-ddl
step stats;            $B stats
