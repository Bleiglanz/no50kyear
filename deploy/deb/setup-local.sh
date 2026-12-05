#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Prepares No50kyear on a Debian or Ubuntu machine after the package is
# installed (plan 8.7), with PostgreSQL 18 on the same machine: the steps
# of the operator guide ("From the Debian package") as one script. Run as
# root; it looks first and does only what is missing, so it can run again.
#
#   ADMIN_EMAIL=you@example.org /usr/share/no50kyear/setup-local.sh
#
# Optional: PUBLIC_URL (the address people use, e.g. https://db.example.org),
# LISTEN (default 127.0.0.1:8080).
#
# PostgreSQL 18 is taken as installed; if it is not, it is installed from
# apt.postgresql.org, which needs the network. Without one (an air-gapped
# machine), install postgresql-18 from your own mirror first.
#
# The role passwords are made here and kept in /etc/no50kyear (readable by
# the group no50kyear only); the database is made through the local socket
# as postgres, so no superuser password is needed anywhere. The first
# administrator's password is written to /etc/no50kyear/admin-password
# (root only): sign in with it and change it.
set -euo pipefail
: "${ADMIN_EMAIL:?say who the first administrator is: ADMIN_EMAIL=…}"
LISTEN=${LISTEN:-127.0.0.1:8080}
export DEBIAN_FRONTEND=noninteractive
ETC=/etc/no50kyear
step() { echo "== $*"; }
[ "$(id -u)" = 0 ] || { echo "run as root" >&2; exit 1; }
command -v no50kyear >/dev/null || { echo "install the package first (dpkg -i no50kyear_…deb)" >&2; exit 1; }

step "PostgreSQL 18"
if [ ! -d /usr/lib/postgresql/18 ]; then
  if [ ! -f /etc/apt/sources.list.d/pgdg.sources ] && [ ! -f /etc/apt/sources.list.d/pgdg.list ]; then
    apt-get install -y -q postgresql-common ca-certificates >/dev/null
    /usr/share/postgresql-common/pgdg/apt.postgresql.org.sh -y >/dev/null
  fi
  apt-get install -y -q postgresql-18 >/dev/null
fi
if ! pg_lsclusters -h | awk '$1 == 18 && $2 == "main"' | grep -q .; then
  pg_createcluster 18 main >/dev/null
fi
PORT=$(pg_lsclusters -h | awk '$1 == 18 && $2 == "main" {print $3}')
systemctl enable -q postgresql@18-main
systemctl start postgresql@18-main
echo "cluster 18/main on port $PORT"

step "configuration"
for role in owner app auth; do
  if [ ! -s "$ETC/$role.pw" ]; then
    (umask 027; head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n' > "$ETC/$role.pw")
  fi
  chgrp no50kyear "$ETC/$role.pw"; chmod 640 "$ETC/$role.pw"
done
if ! grep -q '^\[database\]' "$ETC/no50kyear.toml"; then
  {
    echo "# Written by setup-local.sh. \`no50kyear doctor\` prints what is in effect."
    echo
    echo "[server]"
    echo "listen = \"$LISTEN\""
    echo "data_dir = \"/var/lib/no50kyear\""
    [ -n "${PUBLIC_URL:-}" ] && echo "public_url = \"$PUBLIC_URL\""
    echo
    echo "[database]"
    echo "host = \"127.0.0.1\""
    echo "port = $PORT"
    echo "name = \"no50kyear\""
    echo "tls = \"off\""
    echo "owner_password_file = \"$ETC/owner.pw\""
    echo "app_password_file = \"$ETC/app.pw\""
    echo "auth_password_file = \"$ETC/auth.pw\""
  } > "$ETC/no50kyear.toml"
  echo "written"
else
  echo "there"
fi
chgrp no50kyear "$ETC/no50kyear.toml"; chmod 640 "$ETC/no50kyear.toml"
install -d -o no50kyear -g no50kyear -m 700 /var/lib/no50kyear

step "database"
if ! runuser -u postgres -- psql -p "$PORT" -Atqc "SELECT 1 FROM pg_database WHERE datname = 'no50kyear'" | grep -q 1; then
  no50kyear init --print-sql \
    | sed -e "s/<password of no50kyear_owner>/$(cat "$ETC/owner.pw")/" \
          -e "s/<password of no50kyear_app>/$(cat "$ETC/app.pw")/" \
          -e "s/<password of no50kyear_auth>/$(cat "$ETC/auth.pw")/" \
    | (cd / && runuser -u postgres -- psql -p "$PORT" -q -v ON_ERROR_STOP=1 >/dev/null)
  echo "roles and database made"
else
  echo "there"
fi
if [ ! -s "$ETC/admin-password" ]; then
  (umask 077; head -c 18 /dev/urandom | base64 | tr -d '\n/+=' > "$ETC/admin-password")
fi
# Once: `init` also migrates, without the backup `migrate` takes; later
# upgrades are the service's (it runs `migrate` before it serves).
if [ ! -f /var/lib/no50kyear/.initialised ]; then
  (cd / && runuser -u no50kyear -- env NO50KYEAR_ADMIN_EMAIL="$ADMIN_EMAIL" \
    NO50KYEAR_ADMIN_PASSWORD="$(cat "$ETC/admin-password")" no50kyear init)
  runuser -u no50kyear -- touch /var/lib/no50kyear/.initialised
fi

step "service"
systemctl enable -q no50kyear
systemctl restart no50kyear
alive() { (cd / && runuser -u no50kyear -- no50kyear doctor --alive); }
for _ in $(seq 1 240); do
  alive && break
  sleep 0.5
done
if ! alive; then
  journalctl -u no50kyear -n 30 --no-pager; exit 1
fi
(cd / && runuser -u no50kyear -- no50kyear doctor)
echo
echo "No50kyear runs on http://$LISTEN. First administrator: $ADMIN_EMAIL,"
echo "password in $ETC/admin-password (root only). Put a reverse proxy with TLS"
echo "in front of it (operator guide, \"Settings\")."
