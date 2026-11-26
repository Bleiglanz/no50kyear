# ADR 2 — Permission model and RLS compilation

Status: **accepted by the maintainer on 2026-11-21**, proposed from spike S2 (`spikes/s2/RESULT.md`), 2026-11-20; sections 1 and 10 from design package D1 (`spikes/d1/RESULT.md`), 2026-11-21.

## Context

Decision log: RLS is the primary permission mechanism, service checks come in addition, and conditions are expression ASTs only. ADR 1 fixes the roles `no50kyear_owner` and `no50kyear_app`. S2 built the compiler and measured it on 10 M rows.

## Decisions

### 1. Session context

Decided by the maintainer on 2026-11-20 (Q36): **the database validates the session on every statement.** Policies do not trust settings that `no50kyear_app` can write. This departs from `FINAL-project.md`, which has policies read `no50kyear.user_id` and `no50kyear.roles` directly. Designed, checked and measured in design package D1 (`spikes/d1/RESULT.md` section 2).

The request extractor opens a transaction and sets one transaction-local setting:

| Setting | Content |
|---|---|
| `no50kyear.session` | the session token of the request (browser session, API token, or an internally issued job / public-link session) |

Policies obtain user, roles and date from functions, never from settings:

| Function | Returns |
|---|---|
| `meta.ctx_user()` | user id of the session, or nothing |
| `meta.ctx_roles(ws)` | role tokens of that user in workspace `ws` (`admin`, `editor`, `viewer`, custom roles as `r<id>`), or nothing if not a member |
| `meta.ctx_today()` | today's date in the user's time zone |

- The functions are SQL functions, `STABLE SECURITY DEFINER`, `SET search_path = pg_catalog, pg_temp`, owned by `no50kyear_owner`. Each hashes `no50kyear.session` (SHA-256), looks the hash up in `meta.session` and checks expiry. An unknown, empty or expired token yields nothing, so every policy is false.
- **The workspace id is written into the policy text** (`meta.ctx_roles(17)` for a table of workspace 17). There is no workspace setting to forge.
- Policies call the functions through scalar subqueries, so each runs once per statement.
- `meta.session` stores only the hash of the token.
- `no50kyear_app` may execute these functions and has no privilege on sessions, users, memberships or role assignments. Otherwise injected SQL could create a session for another user or grant itself a role.
- **A third login role `no50kyear_auth`** reads and writes those tables. The server holds a small separate pool for it and uses it only for login, logout, invitations, membership and role changes, and for issuing internal sessions. `SECURITY DEFINER` write functions were rejected: `no50kyear_app` could call them.
- Job workers run a job as its user with a short-lived session issued through the auth pool when the job is claimed. A public link has a synthetic principal with a session created together with the link.
- The Rust and JS evaluators receive user, roles, today, now and time zone from the service, which reads them once per request through the same functions.

What this buys: someone who can run arbitrary SQL as `no50kyear_app` can act only as a user whose valid token they hold, and only in workspaces that user belongs to. Injection is still prevented one layer up as well: only `no50kyear-ddl` and `no50kyear-query` build SQL, from catalog lookups and bound values.

Measured in D1 on the 10 M-row table: one lookup 7–11 µs with 100 000 sessions; 25–40 µs more per statement than trusted settings; 28 of 28 security checks pass, among them forged settings, foreign and expired tokens and every attempt of `no50kyear_app` to change sessions, memberships or the functions.

### 2. Policy shape

UPDATE semantics (Q35, decided 2026-11-20): the edit condition applies to the row before the change, and the changed row must stay readable. This allows "editable while draft, then submit". A table may carry an optional condition that must also hold after the change; it is added to the UPDATE policy's `WITH CHECK`. A change refused because the row would become invisible to the user gets its own message.

Four policies per user table, all `TO no50kyear_app`:

```
guard(roles, condition) =  has admin in workspace <id>  OR ( has one of roles in workspace <id> AND condition )

SELECT  USING      guard(read roles,  read condition)
INSERT  WITH CHECK guard(write roles, create condition AND created_by = current user)
UPDATE  USING      guard(write roles, edit condition)
        WITH CHECK guard(write roles, read condition)
DELETE  USING      guard(write roles, delete condition)
```

- The edit condition is evaluated on the row before the change. The changed row must still be readable by the writer.
- Every create and edit rule is extended with `linked(f, always)` for each link field, so a record cannot point at a record its author cannot see.
- `no50kyear_app` gets column-level `INSERT` and `UPDATE` privileges on field columns only (plus `created_by` on insert, `rev` / `updated_*` on update). `id`, `created_at` and `created_by` cannot be changed through any statement.

### 3. Compilation rules

*Addition accepted by the owner on 2026-11-23 (PROGRESS Q93 c):* the rule of §2 that a record cannot point at a record its author cannot see is enforced in the write policies with an `EXISTS` on the other table, not with the array form this section prescribes for `linked` in conditions. The array of all visible records would be built for every write; the reason against `EXISTS` — its cost per page of a read — does not apply to a write.

- Two-valued semantics as defined in ADR 3. Positive conditions stay in plain form; negation is pushed to the leaves, which add the `IS NULL` arms.
- Every session lookup is wrapped in a scalar subquery so that it is evaluated once per statement. Measured: 6.1 s → 1.7 s for a failed role check, 9.8 s → 2.4 s for a combined rule on 10 M rows.
- `linked` compiles to `link_col = ANY (ARRAY(SELECT l.id FROM target l WHERE condition))`. `EXISTS` and `IN (subquery)` are not used: inside a policy they cost 120–140 ms per page instead of 1.2 ms. One hop only.
- Literals are quoted by the compiler; policies cannot take parameters. This code gets its own fuzz test.

### 4. The query builder repeats the read condition

`no50kyear-query` adds the table's read condition to the `WHERE` clause of every query, after resolving role checks for the current request (`simplify`). The policy remains the enforcement; the repeated condition lets the planner use indexes and answers "role missing" as `WHERE false`. Measured: combined rule 68 ms → 2.4 ms per page, no-match user 2.4 s → 0.3 ms.

This is mandatory, not an optimisation: without it a user lacking a role scans the whole table.

### 5. Indexes

- Link columns always get an index `(link column, id)`.
- When a read rule compares a field with the current user or with a literal, the builder offers an index `(field, id)` and warns, from `EXPLAIN`, if the rule forces a sequential scan.

### 6. Catalog and operational tables (answers Q6)

- Structure tables in `meta` carry `workspace_id` and a `SELECT` policy `workspace_id = ANY ((SELECT meta.ctx_workspaces()))` for `no50kyear_app`, where `meta.ctx_workspaces()` returns the workspaces the session's user belongs to (same kind of function as in section 1; tested with ADR 6). They are written only by the owner (ADR 1).
- `meta.user` and `meta.session` have no row policy: the session must be looked up before any context exists. `no50kyear_app` gets column-level access only; tokens are stored hashed.
- `meta.job` and other per-workspace operational tables get the same workspace policy for `SELECT`, `INSERT`, `UPDATE`.

### 7. Hardening

- `REVOKE TEMPORARY ON DATABASE … FROM PUBLIC` and `REVOKE CREATE ON SCHEMA public FROM PUBLIC` at install; `no50kyear doctor` checks both.
- Imports stage their data in tables created by the owner, then insert as `no50kyear_app` with the importing user's context, so `WITH CHECK` applies. `COPY FROM` into user tables is not possible under RLS.

### 8. Accepted limits

Row-level security does not hide: that a value of a unique field is taken; a table's approximate total row count (`pg_class.reltuples`). Both are documented for builders.

### 9. Fallback for relation rules

If a `linked` rule is too slow on a real installation: a hidden helper column on the linking table holding the target's relevant value, maintained by triggers on both tables, indexed, and used by the compiler instead of the subquery. Not built. S2 did not need it for speed at 10 M rows; D1 showed it would be needed for self-referencing and mutually referring rules; those are refused instead (section 10).

### 10. No policy may lead back to its own table

PostgreSQL refuses a statement ("infinite recursion detected in policy") when a table appears again while its own policies are expanded. Saving a rule therefore runs this check over all rules of the workspace: start at a table with the tables referenced by **all** its conditions (`linked`, `any_linking`), then follow **read** conditions only; if a table of the current path is reached again, the rule is refused with the path shown. D1 ran ten rule sets; the check agreed with PostgreSQL on all.

Rules this forbids as direct rules: "visible if the parent record of the same table is", "order visible if one of its lines is, line visible if its order is", and an edit rule that looks at other rows of the same table. Decided 2026-11-21 (Q43): the builder refuses them with an explanation. The helper column of section 9 would make them possible; it is not scheduled.

## Consequences

- A request costs one extra round trip for `set_config`, or it is sent together with the first statement; every statement costs two to four session lookups of about 10 µs each.
- Writes to sessions, memberships and role assignments use the `no50kyear_auth` pool. `no50kyear init` creates three roles, and `doctor` checks their privileges.
- The catalog needs `meta.session`, memberships with role tokens and the user's time zone in the form the functions read; this goes into the `meta` schema v1 (ADR 6).
- Changing a rule is a structure change: policies are dropped and recreated in the DDL transaction.
- The read condition exists twice at run time (policy and query); both come from the same compiler and the same AST.

## Open

- Grouped aggregates are 2.3× slower under RLS because the planner misestimates session-dependent policies (Q32).
- The array form chosen for `linked` is slow when the condition on the target matches very many rows (D1 measured 1.1 s for 2 M matches in the reverse direction). To be measured for `linked` in 2.5; `any_linking` uses `EXISTS`.
- Session validation behind a transaction pooler and under many concurrent sessions is not measured.
- What the BI read-only role sees (Q9).
