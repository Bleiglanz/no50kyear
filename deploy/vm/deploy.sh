#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Deploys No50kyear to a Debian or Ubuntu VM on Google Cloud, behind the
# nginx that runs there, with a PostgreSQL 18 cluster of its own:
#
#   deploy/vm/deploy.sh VM ZONE DOMAIN ADMIN_EMAIL [PACKAGE.deb]
#
# Builds the release (deploy/release.sh) unless a .deb is given, copies it
# and deploy/vm/remote.sh to the VM and runs that there as root. The first
# run prepares the machine (swap, PostgreSQL 18 from apt.postgresql.org
# next to whatever PostgreSQL is there, the database, the configuration,
# the nginx site, the certificate); every run installs the package and
# restarts the service, which migrates first (with a backup). See
# deploy/vm/README.md.
#
# Needs: the gcloud CLI, logged in, with the VM's project as default.
set -euo pipefail
cd "$(dirname "$0")/../.."

if [ $# -lt 4 ]; then
  sed -n '4,16p' "$0" | sed 's/^# \{0,1\}//'
  exit 2
fi
VM=$1 ZONE=$2 DOMAIN=$3 ADMIN_EMAIL=$4 DEB=${5:-}

if [ -z "$DEB" ]; then
  deploy/release.sh >/dev/null
  DEB=$(ls dist/no50kyear_*_amd64.deb)
fi
[ -f "$DEB" ] || { echo "no package: $DEB" >&2; exit 1; }
echo "deploying $(basename "$DEB") to $VM ($ZONE) as https://$DOMAIN"

gcloud compute scp --zone "$ZONE" "$DEB" deploy/vm/remote.sh "$VM:/tmp/" >/dev/null
gcloud compute ssh "$VM" --zone "$ZONE" --command \
  "sudo LC_ALL=C.UTF-8 DOMAIN='$DOMAIN' ADMIN_EMAIL='$ADMIN_EMAIL' DEB='/tmp/$(basename "$DEB")' bash /tmp/remote.sh; rc=\$?; rm -f /tmp/remote.sh '/tmp/$(basename "$DEB")'; exit \$rc"
