#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# The part of deploy/vm/deploy.sh that runs on the VM, as root. Every step
# looks first and does only what is missing, so it runs again without harm:
# the first run prepares, a later one upgrades.
#
# Environment: DOMAIN, ADMIN_EMAIL, DEB (the package, copied to the VM).
set -euo pipefail
: "${DOMAIN:?}" "${ADMIN_EMAIL:?}" "${DEB:?}"
export DEBIAN_FRONTEND=noninteractive
step() { echo "== $*"; }
ETC=/etc/no50kyear

step "swap"
# A small VM has little memory; a PDF needs about 200 MB for a moment.
if [ ! -f /swapfile ]; then
  fallocate -l 2G /swapfile
  chmod 600 /swapfile
  mkswap /swapfile >/dev/null
  swapon /swapfile
  grep -q '^/swapfile ' /etc/fstab || echo '/swapfile none swap sw 0 0' >> /etc/fstab
  echo 'vm.swappiness = 10' > /etc/sysctl.d/90-no50kyear-swap.conf
  sysctl -q -p /etc/sysctl.d/90-no50kyear-swap.conf
  echo "2 GB swap file made"
else
  echo "there"
fi

step "PostgreSQL 18"
# From apt.postgresql.org, as a cluster of its own beside any other.
if [ ! -f /etc/apt/sources.list.d/pgdg.sources ] && [ ! -f /etc/apt/sources.list.d/pgdg.list ]; then
  apt-get install -y -q postgresql-common ca-certificates >/dev/null
  /usr/share/postgresql-common/pgdg/apt.postgresql.org.sh -y >/dev/null
fi
if [ ! -d /usr/lib/postgresql/18 ]; then
  apt-get install -y -q postgresql-18 >/dev/null
fi
if ! pg_lsclusters -h | awk '$1 == 18 && $2 == "main"' | grep -q .; then
  pg_createcluster 18 main >/dev/null
fi
PORT=$(pg_lsclusters -h | awk '$1 == 18 && $2 == "main" {print $3}')
# Small: the VM is small, and No50kyear opens at most about twenty connections.
changed=
for setting in "shared_buffers 32MB" "max_connections 40"; do
  set -- $setting
  if [ "$(pg_conftool -s 18 main show "$1" 2>/dev/null)" != "$2" ]; then
    pg_conftool 18 main set "$1" "$2"
    changed=1
  fi
done
systemctl enable -q postgresql@18-main
if [ -n "$changed" ] || ! pg_lsclusters -h | awk '$1 == 18 && $2 == "main"' | grep -q online; then
  systemctl restart postgresql@18-main
fi
echo "cluster 18/main on port $PORT"

step "package"
dpkg -i "$DEB" >/dev/null
no50kyear --version

step "configuration"
# The role passwords are made here once and kept in files only the
# service's group reads.
for role in owner app auth; do
  if [ ! -s "$ETC/$role.pw" ]; then
    (umask 027; head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n' > "$ETC/$role.pw")
  fi
  chgrp no50kyear "$ETC/$role.pw"; chmod 640 "$ETC/$role.pw"
done
if ! grep -q '^\[database\]' "$ETC/no50kyear.toml"; then
  cat > "$ETC/no50kyear.toml" <<EOF
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Written by deploy/vm/remote.sh. \`no50kyear doctor\` prints what is in effect.

[server]
listen = "127.0.0.1:8080"
data_dir = "/var/lib/no50kyear"
public_url = "https://$DOMAIN"
trusted_proxies = ["127.0.0.1", "::1"]
secure_cookies = "always"

[database]
host = "127.0.0.1"
port = $PORT
name = "no50kyear"
tls = "off"
owner_password_file = "$ETC/owner.pw"
app_password_file = "$ETC/app.pw"
auth_password_file = "$ETC/auth.pw"

[log]
format = "json"
EOF
  echo "written"
else
  echo "there"
fi
chgrp no50kyear "$ETC/no50kyear.toml"; chmod 640 "$ETC/no50kyear.toml"
install -d -o no50kyear -g no50kyear -m 700 /var/lib/no50kyear

step "database"
# What a superuser has to run, with the passwords filled in, through the
# local socket as postgres: no superuser password is needed anywhere.
if ! sudo -u postgres psql -p "$PORT" -Atqc "SELECT 1 FROM pg_database WHERE datname = 'no50kyear'" | grep -q 1; then
  no50kyear init --print-sql \
    | sed -e "s/<password of no50kyear_owner>/$(cat "$ETC/owner.pw")/" \
          -e "s/<password of no50kyear_app>/$(cat "$ETC/app.pw")/" \
          -e "s/<password of no50kyear_auth>/$(cat "$ETC/auth.pw")/" \
    | sudo -u postgres psql -p "$PORT" -q -v ON_ERROR_STOP=1 >/dev/null
  echo "roles and database made"
fi
# The first administrator, while there is no user. The password stays on
# this machine, readable by root only.
ADMIN_PW=/root/no50kyear-admin-password
if [ ! -s "$ADMIN_PW" ]; then
  (umask 077; head -c 18 /dev/urandom | base64 | tr -d '\n/+=' > "$ADMIN_PW")
fi
# Only once: `init` also migrates, without the backup `migrate` takes, so
# an upgrade leaves it to the service (which runs `migrate` before it serves).
if [ ! -f /var/lib/no50kyear/.initialised ]; then
  (cd / && sudo -u no50kyear env NO50KYEAR_ADMIN_EMAIL="$ADMIN_EMAIL" NO50KYEAR_ADMIN_PASSWORD="$(cat "$ADMIN_PW")" \
    no50kyear init 2>&1 | sed 's/^/   /')
  sudo -u no50kyear touch /var/lib/no50kyear/.initialised
fi

step "service"
systemctl enable -q no50kyear
# Migrates first (with a backup), then serves.
systemctl restart no50kyear
for _ in $(seq 1 120); do
  curl -fsS -o /dev/null http://127.0.0.1:8080/healthz 2>/dev/null && break
  sleep 0.5
done
curl -fsS -o /dev/null http://127.0.0.1:8080/healthz && echo "healthy" || { journalctl -u no50kyear -n 30 --no-pager; exit 1; }
sudo -u no50kyear no50kyear doctor 2>&1 | sed 's/^/   /'

step "nginx"
SITE=/etc/nginx/sites-available/no50kyear
if [ ! -f "$SITE" ]; then
  cat > "$SITE" <<EOF
# Written by deploy/vm/remote.sh; certbot adds the TLS part.
server {
    listen 80;
    listen [::]:80;
    server_name $DOMAIN;

    client_max_body_size 60m;

    # Live updates: a stream that must not be buffered and stays open.
    location ~ ^/w/[^/]+/events\$ {
        proxy_pass http://127.0.0.1:8080;
        proxy_http_version 1.1;
        proxy_set_header Host \$host;
        proxy_set_header X-Forwarded-For \$remote_addr;
        proxy_set_header X-Forwarded-Proto \$scheme;
        proxy_buffering off;
        proxy_cache off;
        proxy_read_timeout 1h;
    }

    location / {
        proxy_pass http://127.0.0.1:8080;
        proxy_http_version 1.1;
        proxy_set_header Host \$host;
        proxy_set_header X-Forwarded-For \$remote_addr;
        proxy_set_header X-Forwarded-Proto \$scheme;
        proxy_read_timeout 300s;
    }
}
EOF
  ln -sf "$SITE" /etc/nginx/sites-enabled/no50kyear
  nginx -t -q
  systemctl reload nginx
  echo "site written"
else
  echo "there"
fi

step "certificate"
if certbot certificates 2>/dev/null | grep -q "Domains: $DOMAIN\$"; then
  echo "there"
else
  IP=$(curl -fsS -H 'Metadata-Flavor: Google' \
    http://metadata.google.internal/computeMetadata/v1/instance/network-interfaces/0/access-configs/0/external-ip)
  if getent ahostsv4 "$DOMAIN" | awk '{print $1}' | grep -qx "$IP"; then
    certbot --nginx -n --agree-tos -m "$ADMIN_EMAIL" --redirect -d "$DOMAIN"
  else
    echo "NOT YET: $DOMAIN does not point to $IP. Make the DNS record (A $DOMAIN → $IP)"
    echo "and run the deployment again; until then nobody can log in (cookies need HTTPS)."
  fi
fi

echo
echo "No50kyear $(no50kyear --version | cut -d' ' -f2) runs at https://$DOMAIN"
echo "First administrator: $ADMIN_EMAIL — the password is on the VM:  sudo cat $ADMIN_PW"
