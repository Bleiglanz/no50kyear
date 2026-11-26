#!/usr/bin/env bash
# Spike S3: full run. Needs the no50kyear-pg18 container, node >= 22 and google-chrome.
set -euo pipefail
cd "$(dirname "$0")"
podman exec -i no50kyear-pg18 psql -U postgres -v ON_ERROR_STOP=1 -v rows=10000000 < setup.sql
cargo build --release
./target/release/s3 8733 &
trap 'kill %1' EXIT
sleep 1
node measure/measure.mjs | tee out/run.log
