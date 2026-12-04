# Security policy

## Supported versions

Security fixes go into the latest release. Until 1.0, there are no fixes for older
releases: upgrade to the latest one (see the operator guide, "Upgrading").

## Reporting a vulnerability

Please report a vulnerability privately through GitHub's private vulnerability
reporting: on github.com/Bleiglanz/no50kyear, open **Security → Report a
vulnerability**. Do not open a public issue for it.

Please include what you did, what happened, the version (`no50kyear --version`) and,
if you can, a minimal way to reproduce it. You will get an answer within a week. A
fix is released as soon as it is ready, with a note in `CHANGELOG.md`. Unless you
ask otherwise, the changelog names you as the finder.

## What is in scope

Everything this repository builds: the `no50kyear` binary, its web pages, the REST
API, page and server scripts, public links, file links, connectors, backups and
bundles, and the container image and service files under `deploy/`. Of particular
interest:

- one tenant (organization, workspace) reading or changing another's data;
- a member reading or writing past the rules of a table, a field, an app or a role;
- a public link or file link reaching more than it shows;
- a script (page, server, custom component) leaving its sandbox or its caller's rights;
- outbound calls reaching addresses that `http.allow` does not allow, or private ones;
- one person or file making the server unusable for everyone (memory, threads,
  database connections).

Not in scope: what an instance administrator can do by design (they run the
server), findings that need a compromised operating system or database superuser,
and the reverse proxy or TLS setup of a particular installation.

## How the program is checked

The security review of release 1.0 is `docs/security-review.md`: the baseline of the
concept checked point by point, what was found and fixed, what is left and why.
Every release runs the isolation suite (every route as a stranger, without a
session, without the CSRF token), the dependency advisories (`cargo deny`), and the
tests of permissions through every access path. Fuzz targets are in `fuzz/`.
