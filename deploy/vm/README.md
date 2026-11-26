<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
# Deploying to a VM on Google Cloud

    deploy/vm/deploy.sh VM ZONE DOMAIN ADMIN_EMAIL [PACKAGE.deb]

For a Debian or Ubuntu VM (x86_64) that already runs nginx and certbot,
reached with `gcloud compute ssh`. It builds the release (or takes the
given `.deb`), copies it there and runs `remote.sh` as root, which:

1. makes a 2 GB swap file if there is none (a PDF needs about 200 MB for
   a moment; small VMs have 1 GB);
2. installs PostgreSQL 18 from apt.postgresql.org as a cluster of its own
   (`18/main`, the next free port, `shared_buffers` 32 MB) — a PostgreSQL
   that is already there is not touched;
3. installs the package and writes `/etc/no50kyear/no50kyear.toml` with
   generated role passwords in `/etc/no50kyear/*.pw`;
4. prepares the database with what `no50kyear init --print-sql` prints, run
   as `postgres` through the local socket (no superuser password), and
   `no50kyear init` once, which makes the first administrator — its
   password is in `/root/no50kyear-admin-password` on the VM;
5. starts the service (it runs `no50kyear migrate`, with a backup, before
   it serves) and runs `no50kyear doctor`;
6. writes an nginx site for DOMAIN (the stream `/w/…/events` unbuffered)
   and asks certbot for a certificate — once the DNS record points to the
   VM; until then it says so, and running it again finishes the step.

Run it again for every new version: steps that are done are skipped, and
the package and the service are upgraded. Mail is not configured (Google
Cloud blocks outgoing port 25); invitation links are shown on the page.
