#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# The install and service test of plan 8.7 for Debian and Ubuntu: each
# system boots with systemd in a podman container that has no network at
# all (air-gapped), with PostgreSQL 18 of apt.postgresql.org installed
# beforehand as an air-gapped site would from its own mirror. In it the
# Debian package of dist/ is installed with dpkg, prepared by the script it
# carries (/usr/share/no50kyear/setup-local.sh, the steps of the operator
# guide), and used: sign in, an organization with the sample, its pages,
# no address outside the instance in them, doctor, a backup, the log in the
# journal, a restart of the service and of the whole machine, and removal
# of the package, which leaves the data alone.
#
#   deploy/test-platforms.sh [IMAGE…]   default: debian:12 debian:13
#                                       ubuntu:22.04 ubuntu:24.04
#
# Needs podman (rootless is enough) and the package: deploy/release.sh.
# Building an image needs the network once; the tests themselves do not.
set -uo pipefail
cd "$(dirname "$0")/.."
IMAGES=("$@")
[ ${#IMAGES[@]} -eq 0 ] && IMAGES=(debian:12 debian:13 ubuntu:22.04 ubuntu:24.04)
DEB=$(ls -t dist/no50kyear_*_amd64.deb 2>/dev/null | head -1)
[ -n "$DEB" ] || { echo "FAIL no package in dist/ (deploy/release.sh)"; exit 1; }
DEB=$PWD/$DEB
PASS=0; FAIL=0; SUMMARY=()
ok()  { PASS=$((PASS+1)); echo "ok   $*"; }
bad() { FAIL=$((FAIL+1)); echo "FAIL $*"; }
STATE=$(mktemp -d)
C=
cleanup() { [ -n "$C" ] && podman rm -f "$C" >/dev/null 2>&1; rm -rf "$STATE"; }
trap cleanup EXIT

# What runs inside, as root, after setup: the smoke test of every
# installation, then what is particular to the package and the service.
cat > "$STATE/inside.sh" <<'INSIDE'
#!/usr/bin/env bash
set -uo pipefail
ok()  { echo "ok   $*"; }
bad() { echo "FAIL $*"; }
check() { local name=$1; shift; if "$@" >/tmp/out 2>&1; then ok "$name"; else bad "$name"; tail -5 /tmp/out | sed 's/^/     /'; fi; }
/tmp/smoke.sh http://127.0.0.1:8080 admin@example.org /etc/no50kyear/admin-password
WS=$(runuser -u postgres -- psql -d no50kyear -Atqc "SELECT max(id) FROM meta.workspace")
check "doctor finds nothing wrong" sh -c "cd / && runuser -u no50kyear -- no50kyear doctor"
check "a backup is written" sh -c "cd / && runuser -u no50kyear -- no50kyear backup $WS"
check "the server logs to the journal" sh -c "journalctl -u no50kyear --no-pager | grep -q INFO"
check "the service is restarted" systemctl restart no50kyear
alive() { (cd / && runuser -u no50kyear -- no50kyear doctor --alive); }
for _ in $(seq 1 120); do alive && break; sleep 0.5; done
check "and serves again" alive
INSIDE
chmod +x "$STATE/inside.sh"

for image in "${IMAGES[@]}"; do
  echo; echo "## $image"
  before=$FAIL
  tag=localhost/no50kyear-platform-${image//[:.]/-}
  if ! podman image exists "$tag"; then
    podman build -q -t "$tag" -f - "$STATE" >"$STATE/build.log" 2>&1 <<EOF
FROM docker.io/library/$image
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update -q && apt-get install -y -q --no-install-recommends systemd systemd-sysv adduser curl ca-certificates postgresql-common gnupg \\
 && /usr/share/postgresql-common/pgdg/apt.postgresql.org.sh -y \\
 && apt-get install -y -q --no-install-recommends postgresql-18 \\
 && apt-get clean && rm -rf /var/lib/apt/lists/*
STOPSIGNAL SIGRTMIN+3
CMD ["/sbin/init"]
EOF
    if [ $? -ne 0 ]; then bad "$image: the image is built"; tail -5 "$STATE/build.log"; SUMMARY+=("$image  FAIL (image)"); continue; fi
  fi
  C=no50kyear-platform-$$
  podman rm -f "$C" >/dev/null 2>&1
  podman run -d --name "$C" --network none --systemd=always \
    -v "$DEB:/tmp/no50kyear.deb:ro" -v "$STATE/inside.sh:/tmp/inside.sh:ro" -v "$PWD/deploy/smoke.sh:/tmp/smoke.sh:ro" "$tag" >/dev/null
  x() { podman exec "$C" "$@"; }
  booted() { for _ in $(seq 1 120); do s=$(x systemctl is-system-running 2>/dev/null); case "$s" in running|degraded) return 0 ;; esac; sleep 0.5; done; return 1; }
  if booted; then ok "$image boots with systemd, without a network"; else bad "$image boots"; fi
  if x sh -c '! getent hosts deb.debian.org >/dev/null 2>&1 && ! curl -s -m 3 -o /dev/null http://1.1.1.1'; then ok "there is no network"; else bad "the container reaches the network"; fi
  if x dpkg -i /tmp/no50kyear.deb >"$STATE/out" 2>&1; then ok "the package installs"; else bad "the package installs"; tail -5 "$STATE/out"; fi
  if x env ADMIN_EMAIL=admin@example.org /usr/share/no50kyear/setup-local.sh >"$STATE/setup.log" 2>&1; then ok "setup-local.sh prepares database and service"
  else bad "setup-local.sh"; tail -15 "$STATE/setup.log" | sed 's/^/     /'; fi
  x systemctl is-enabled -q no50kyear && ok "the service is enabled" || bad "the service is enabled"
  x /tmp/inside.sh > "$STATE/inside.out" 2>&1
  cat "$STATE/inside.out"
  PASS=$((PASS + $(grep -c '^ok' "$STATE/inside.out")))
  FAIL=$((FAIL + $(grep -c '^FAIL' "$STATE/inside.out")))
  x sh -c 'systemd-analyze security no50kyear 2>/dev/null | tail -1' | sed 's/^/     /'
  # The whole machine again: the service comes up by itself.
  podman restart -t 30 "$C" >/dev/null
  booted
  up=
  for _ in $(seq 1 120); do x sh -c 'cd / && runuser -u no50kyear -- no50kyear doctor --alive' && { up=1; break; }; sleep 0.5; done
  [ -n "$up" ] && ok "after a reboot the service runs again" || bad "after a reboot the service runs again"
  if x env ADMIN_EMAIL=admin@example.org /usr/share/no50kyear/setup-local.sh >"$STATE/setup2.log" 2>&1; then ok "setup-local.sh runs again without harm"; else bad "setup-local.sh runs again"; tail -8 "$STATE/setup2.log" | sed 's/^/     /'; fi
  x systemctl stop no50kyear
  if x dpkg -r no50kyear >"$STATE/out" 2>&1; then ok "the package is removed"; else bad "the package is removed"; tail -5 "$STATE/out"; fi
  if x sh -c 'test -d /var/lib/no50kyear/backups && runuser -u postgres -- psql -d no50kyear -Atqc "SELECT count(*) FROM meta.workspace" | grep -q 1'; then
    ok "the data and the database are left"; else bad "the data and the database are left"; fi
  podman rm -f "$C" >/dev/null 2>&1; C=
  if [ "$FAIL" -eq "$before" ]; then SUMMARY+=("$image  ok"); else SUMMARY+=("$image  FAIL ($((FAIL - before)))"); fi
done
echo; echo "## the package $(basename "$DEB")"
printf '%s\n' "${SUMMARY[@]}"
echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
