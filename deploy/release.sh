#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Builds what a release of No50kyear consists of on this machine (plan
# 2.15, PROGRESS Q110): the static Linux binary for x86_64 as an archive
# and as a Debian package, with their checksums, in dist/. The container
# image is built from the same binary by deploy/test.sh. Windows, macOS
# and Linux on aarch64 are built by the workflow release.yml on GitHub,
# which attaches them to the release of the tag.
#
# Needs: the Rust target x86_64-unknown-linux-musl and cargo-deb.
set -euo pipefail
cd "$(dirname "$0")/.."

target=x86_64-unknown-linux-musl
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
name="no50kyear-$version-$target"

# The TLS library has parts in C. Without a musl C compiler the system's does
# (as in deploy/test.sh).
command -v x86_64-linux-musl-gcc >/dev/null || command -v musl-gcc >/dev/null \
  || export CC_x86_64_unknown_linux_musl="${CC_x86_64_unknown_linux_musl:-gcc}"
# QuickJS (server scripts, plan 6.3) is C as well: a glibc compiler turns on
# _FORTIFY_SOURCE, whose checked functions musl has not (spike S4).
export CFLAGS_x86_64_unknown_linux_musl="${CFLAGS_x86_64_unknown_linux_musl:--U_FORTIFY_SOURCE -D_FORTIFY_SOURCE=0}"
# Releases keep files in a directory or an S3 bucket (plan 1.2 step 1).
cargo build --release --locked --target "$target" -p no50kyear-cli --features s3
binary="target/$target/release/no50kyear"
# The archive is for machines without anything installed: static or nothing.
file "$binary" | grep -q 'static' || { echo "the binary is not static" >&2; exit 1; }
"$binary" --version
built="$(NO50KYEAR_CONFIG= "$binary" doctor 2>/dev/null || true)"
grep -q 'build .*, s3, server scripts' <<<"$built" \
  || { echo "the binary lacks S3 or server scripts" >&2; exit 1; }

rm -rf dist
mkdir -p "dist/$name/systemd" "dist/$name/guide"
cp "$binary" LICENSE-MIT LICENSE-APACHE CHANGELOG.md "dist/$name/"
cp deploy/README.md "dist/$name/README.md"
cp deploy/systemd/no50kyear.service "dist/$name/systemd/"
cp deploy/compose.yaml deploy/Containerfile "dist/$name/"
cp docs/guide/*.md "dist/$name/guide/"
tar -C dist --owner=0 --group=0 -czf "dist/$name.tar.gz" "$name"
rm -rf "dist/$name"

cargo deb --no-build --no-strip --target "$target" -p no50kyear-cli --output dist/

(cd dist && sha256sum -- *.tar.gz *.deb > SHA256SUMS && cat SHA256SUMS)
