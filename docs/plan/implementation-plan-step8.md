# No50kyear implementation plan — step 8: integration and hardening (release 1.0)

> Previous: [[implementation-plan-step7]] · Release: **1.0**

## Goal

Connections to external systems, single sign-on, and proof that the system holds its targets (< 200 concurrent users, < 10 M rows per table, < 500 workspaces) and its security claims.

## Work packages

| ID | Package | Size | Depends on |
|---|---|---|---|
| 8.1 | Connector framework and connections | L | 6.4 |
| 8.2 | Generic REST connector | M | 8.1 |
| 8.3 | Synced tables | XL | 8.2 |
| 8.4 | OIDC single sign-on | M | 1.3 |
| 8.5 | Load tests and tuning | L | all |
| 8.6 | Security review and hardening | M | all |
| 8.7 | Upgrade and platform test matrix | M | all |
| 8.8 | Parity audit, documentation, release 1.0 | M | all |

## Task breakdown

**8.1 Framework**
- Connector trait: describe schema, read page, read changes since cursor, write, invoke action.
- Connections at organization and workspace level; credentials encrypted with the instance key; status and last error.
- `nx.connection(name).invoke()` and a rule action "call connection".

**8.2 Generic REST connector**
- Configuration: base URL, authentication (API key, bearer, basic, OAuth2 client credentials), endpoints, pagination style, JSON path to records.
- Outbound allowlist and private-range blocking; timeouts; request log.
- Test console in the connection settings.

**8.3 Synced tables**
- Table bound to a connection resource: field mapping, schedule, direction (import, export, both).
- Cursor / checkpoint per sync; conflict policy (source wins, target wins, newest wins); run log with counts and errors.
- Synced fields read-only when direction is import-only.
- Runs as resumable jobs; manual "sync now".

**8.4 OIDC**
- Provider configuration per instance; login by redirect; account linking by verified e-mail; optional group-to-role mapping.
- Local login remains available for a break-glass admin.

**8.5 Load**
- Data sets at target scale: tables with 10 M rows, 500 workspaces, wide tables (100+ fields).
- Scenarios: 200 concurrent users on grid paging, filters, inline edits, kanban moves, SSE fan-out; large import and export; batch PDF; rules under load.
- Tune: indexes suggested by the builder, pool sizes, statement timeouts, partition maintenance, catalog cache.
- Publish measured numbers in the operator guide.

**8.6 Security**
- Review checklist from `FINAL-project.md` §9; dependency audit; fuzzing of the AST compiler and import parsers.
- Penetration test of tenant isolation, public links, file URLs, script sandbox, MCP tools.
- External review if budget allows; fixes and a published security policy.

**8.7 Upgrades and platforms**
- Upgrade tests from every released version to 1.0 with real data sets, including pre-migration backup and rollback by restore.
- Install and service tests on Debian, Ubuntu, Windows, macOS, container; air-gapped install test.

**8.8 Release**
- Parity register audited against the then-current generic Low Code Database 4 documentation; every item `tested` or listed as a known difference.
- Complete user guide (German, English), operator guide, API reference, scripting reference with `nx` examples.
- Versioning and deprecation policy for REST, `nx` and bundle formats.

## Exit criteria (1.0)

- A table synced from an external REST API keeps in step with the source on schedule, with visible conflict handling.
- Load scenarios pass at the target scale with published numbers.
- No open high-severity finding from the security review.
- Upgrade from 0.1 through every release to 1.0 succeeds on all platforms.
- Known gaps against generic Low Code Database 4 are published.

## After 1.0 (not planned here)

Further connectors (databases, spreadsheets, CalDAV), multi-node operation, generic Low Code Database 3 extras, email inbox, public forms — all deliberately excluded by the questionnaire.
