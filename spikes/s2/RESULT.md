# Spike S2 — expression AST to row-level security: result

Date: 2026-11-20. Status: **accepted** against the three criteria of `docs/plan/implementation-plan-step0.md` (S2), with one condition on the performance criterion (section 4). Draft ADRs: `docs/adr/0002-permission-model-rls.md`, `docs/adr/0003-expression-ast.md`.

Throwaway code. `vectors.json` and the semantics in `src/ast.rs` / `ast.mjs` are the parts worth carrying over, rewritten.

## Verdict per acceptance criterion

| Criterion | Result |
|---|---|
| `no50kyear_app` cannot read or write outside the policy by any statement | Yes for every statement tried: 41 checks pass (section 2). Three side channels exist that row-level security does not close (section 3). |
| With a supporting index the page query stays in the same order of magnitude as without the policy | Yes for owner and relation rules: 1.0–1.2 ms against 0.2 ms. For a combined rule (role OR owner OR relation) **only if the query repeats the condition**: 2.4 ms; without that 68 ms, and 2.4 s for a user who matches nothing. |
| The three evaluators agree on all vectors | Yes: 55 hand-written and 20 000 random cases through Rust, JS and PostgreSQL (three SQL forms), 0 disagreements. A deliberately broken compiler produced 207 disagreements in 5 000 cases, so the test can fail. |
| Fallback if relation rules are too slow | Not needed at this scale. The helper-column fallback is described in ADR 2, not built. |

## Environment

Same as S1: 8-core workstation, PostgreSQL 18.7 in podman with `shared_buffers=4GB`; default `work_mem`, JIT and parallel settings. Rust with sqlx 0.9.1; node 24 for the JS evaluator. Numbers compare strategies; they are not capacity figures.

```
podman start no50kyear-pg18
cd spikes/s2 && cargo build --release && ./run.sh > out/run.log 2>&1      # about 10 minutes
```

`out/run.log` and `out/plans.txt` are the final run; `out/*-plain-settings.*` is the first run before the change described in section 4.1.

## 1. AST and conformance

Nodes: `and`, `or`, `not`, `eq`, `ne`, `lt`, `le`, `gt`, `ge`, `in`, `is_empty`, `field`, `lit`, `current_user`, `has_role`, `today` (± days), `linked` (one hop over a link-one field), `const`.

Semantics are two-valued, chosen for what a point-and-click user expects, not SQL's three-valued logic:

- "status is not done" is true for an empty status. `eq` is true for two empty operands.
- Ordering comparisons and `in` are false when an operand is empty; their negation is therefore true.
- `linked` is false when the link is empty or the target is not visible to the user.

The SQL compiler keeps positive conditions in plain, indexable form (`col = value`) and pushes every `not` down to the leaves, adding `OR col IS NULL` there. `IS NOT DISTINCT FROM` is used only for field-to-field equality, because it cannot use an index.

Restrictions that make three evaluators agree: ordering only on numbers and dates (text ordering depends on collation); text equality is exact and case-sensitive; text fields never store the empty string; dates are ISO strings; "today" comes from the session, not the server clock.

Hostile text literals (`o'brien`, `x'); DROP TABLE rec;--`, backslashes, `%_`, non-ASCII) are part of the random pool and round-trip correctly through the compiler's own quoting.

Not covered: decimal exactness. PostgreSQL compares `numeric` exactly, JS and the spike's Rust evaluator use doubles; the vectors only use values that are exact in both.

## 2. Security checks (41, all pass)

Rules on the test table: read = own rows or status `public`; create = as oneself; edit = own rows that are not `locked`; delete = own rows. Roles: editors write, viewers only read, workspace admins pass.

- **Read:** each user sees exactly their rows; no session context, another workspace's context, an admin of another workspace, and a member without roles all see nothing. Same through the readable view, `COPY TO`, `SELECT … FOR UPDATE`, and a filter on a hidden value.
- **Update / delete:** hidden rows, visible-but-not-editable rows and locked rows are not affected (0 rows). `created_by` and `id` cannot be changed (column privileges, identity).
- **Insert:** as another user, as a viewer, or without context is refused; upsert onto a hidden row through a unique field is refused. `COPY FROM` is refused outright: PostgreSQL does not support it on tables with row-level security.
- **Other:** `TRUNCATE` refused; `SET row_security = off` makes queries fail instead of bypassing; `pg_stats` shows nothing for the table.
- **Leaky function:** with temporary objects allowed, a zero-cost function in `WHERE` was called for the 4 visible rows only. Temporary objects are revoked from `PUBLIC` anyway.
- **Catalog table** with a workspace policy: only the own workspace's rows are visible.

Semantics I chose for `UPDATE`: the edit condition applies to the row before the change; the changed row must still satisfy the read condition. So a user may lock their own row and then no longer edit it.

## 3. Side channels that remain

- A unique field reveals that a hidden row holds a given value (duplicate-key error).
- A foreign key accepts a link to a hidden row unless the create rule also requires the target to be visible. Adding `linked(field, always)` to the rule closes it (checked).
- `pg_class.reltuples` shows the table's total row estimate.

## 4. Policy cost on 10 M rows

Table: 10 M tasks, 100 k projects, 10 k users. The measured user creates 1 000 tasks and owns 10 projects with 1 000 tasks. The "no-match" user owns nothing. Page = keyset page of 50 rows ordered by id; times are medians of 5 runs as `no50kyear_app`.

### 4.1 Session lookups must be wrapped

In the first run, `current_setting(…)` calls in a policy were evaluated for every row. Wrapping each in a scalar subquery, `(SELECT current_setting(…))`, makes PostgreSQL evaluate it once per statement. Same data, with supporting indexes:

| Read rule | Page (first), plain | Page (first), wrapped | count(*), plain | count(*), wrapped | No-match page, plain | No-match page, wrapped |
|---|---|---|---|---|---|---|
| workspace check only | 0.2 ms | 0.2 ms | 744 ms | 416 ms | – | – |
| owner: created_by = me | 1.3 ms | 1.0 ms | 0.2 ms | 0.2 ms | 0.1 ms | 0.1 ms |
| role list, user has the role | 0.2 ms | 0.2 ms | 2.2 s | 424 ms | – | – |
| role list, user lacks the role | 6.1 s | 1.7 s | 2.0 s | 301 ms | – | – |
| field value: status in (open, review) | 0.2 ms | 0.2 ms | 323 ms | 189 ms | – | – |
| relation: project owner = me, EXISTS | 179 ms | 138 ms | 1.7 s | 978 ms | 3.1 s | 2.3 s |
| relation, IN (subquery) | 120 ms | 121 ms | 470 ms | 484 ms | 2.1 s | 2.1 s |
| relation, = ANY (ARRAY(subquery)) | 1.5 ms | 1.2 ms | 0.4 ms | 0.3 ms | 0.2 ms | 0.2 ms |
| combination, EXISTS | 246 ms | 77 ms | 7.3 s | 1.1 s | 9.8 s | 2.4 s |
| combination, ARRAY | 238 ms | 68 ms | 3.9 s | 593 ms | 9.8 s | 2.4 s |
| combination, ARRAY + condition repeated in the query | 4.2 ms | 2.4 ms | 3.8 ms | 1.9 ms | 0.3 ms | 0.3 ms |

Wrapping made no case slower beyond run-to-run noise and is used in everything below. It does not turn a failed role check into an immediate empty result: the scan still visits all 10 M rows (1.7 s).

### 4.2 Final numbers

### Without supporting indexes

| Read rule | Rows visible | Page (first) | Page (middle) | count(*) | Grouped aggregate | No-match user: page | No-match user: count |
|---|---|---|---|---|---|---|---|
-> Without supporting indexes: no RLS (owner role, reference)
| no RLS (owner role, reference) | 10000000 | 0.2 ms | 0.1 ms | 340 ms | 979 ms | – | – |
-> Without supporting indexes: workspace check only
| workspace check only | 10000000 | 0.2 ms | 0.2 ms | 421 ms | 2.3 s | – | – |
-> Without supporting indexes: owner: created_by = me
| owner: created_by = me | 1000 | 308 ms | 186 ms | 287 ms | 288 ms | 308 ms | 285 ms |
-> Without supporting indexes: role list, user has the role
| role list, user has the role | 10000000 | 0.3 ms | 0.3 ms | 424 ms | 2.4 s | – | – |
-> Without supporting indexes: role list, user lacks the role
| role list, user lacks the role | 0 | 1.7 s | 835 ms | 305 ms | 150 ms | – | – |
-> Without supporting indexes: field value: status in (open, review)
| field value: status in (open, review) | 4000000 | 0.2 ms | 0.2 ms | 451 ms | 1.1 s | – | – |
-> Without supporting indexes: relation: project owner = me, EXISTS
| relation: project owner = me, EXISTS | 1000 | 141 ms | 152 ms | 981 ms | 1.0 s | 2.3 s | 577 ms |
-> Without supporting indexes: relation, IN (subquery)
| relation, IN (subquery) | 1000 | 124 ms | 134 ms | 487 ms | 497 ms | 2.1 s | 295 ms |
-> Without supporting indexes: relation, = ANY (ARRAY(subquery))
| relation, = ANY (ARRAY(subquery)) | 1000 | 573 ms | 240 ms | 539 ms | 541 ms | 386 ms | 357 ms |
-> Without supporting indexes: combination, EXISTS
| combination, EXISTS | 2000 | 80 ms | 85 ms | 1.0 s | 1.1 s | 2.4 s | 646 ms |
-> Without supporting indexes: combination, ARRAY
| combination, ARRAY | 2000 | 75 ms | 78 ms | 597 ms | 600 ms | 2.4 s | 422 ms |
-> Without supporting indexes: combination, ARRAY + condition repeated in the query
| combination, ARRAY + condition repeated in the query | 2000 | 663 ms | 154 ms | 638 ms | 667 ms | 449 ms | 424 ms |

### With supporting indexes: (created_by, id), (status, id), (project, id), projects (owner)

| Read rule | Rows visible | Page (first) | Page (middle) | count(*) | Grouped aggregate | No-match user: page | No-match user: count |
|---|---|---|---|---|---|---|---|
-> With supporting indexes: (created_by, id), (status, id), (project, id), projects (owner): no RLS (owner role, reference)
| no RLS (owner role, reference) | 10000000 | 0.2 ms | 0.1 ms | 324 ms | 965 ms | – | – |
-> With supporting indexes: (created_by, id), (status, id), (project, id), projects (owner): workspace check only
| workspace check only | 10000000 | 0.2 ms | 0.2 ms | 416 ms | 2.3 s | – | – |
-> With supporting indexes: (created_by, id), (status, id), (project, id), projects (owner): owner: created_by = me
| owner: created_by = me | 1000 | 1.0 ms | 0.5 ms | 0.2 ms | 0.9 ms | 0.1 ms | 0.1 ms |
-> With supporting indexes: (created_by, id), (status, id), (project, id), projects (owner): role list, user has the role
| role list, user has the role | 10000000 | 0.2 ms | 0.2 ms | 424 ms | 2.3 s | – | – |
-> With supporting indexes: (created_by, id), (status, id), (project, id), projects (owner): role list, user lacks the role
| role list, user lacks the role | 0 | 1.7 s | 843 ms | 301 ms | 150 ms | – | – |
-> With supporting indexes: (created_by, id), (status, id), (project, id), projects (owner): field value: status in (open, review)
| field value: status in (open, review) | 4000000 | 0.2 ms | 0.2 ms | 189 ms | 1.1 s | – | – |
-> With supporting indexes: (created_by, id), (status, id), (project, id), projects (owner): relation: project owner = me, EXISTS
| relation: project owner = me, EXISTS | 1000 | 138 ms | 147 ms | 978 ms | 3.4 s | 2.3 s | 569 ms |
-> With supporting indexes: (created_by, id), (status, id), (project, id), projects (owner): relation, IN (subquery)
| relation, IN (subquery) | 1000 | 121 ms | 127 ms | 484 ms | 489 ms | 2.1 s | 289 ms |
-> With supporting indexes: (created_by, id), (status, id), (project, id), projects (owner): relation, = ANY (ARRAY(subquery))
| relation, = ANY (ARRAY(subquery)) | 1000 | 1.2 ms | 0.6 ms | 0.3 ms | 0.9 ms | 0.2 ms | 0.1 ms |
-> With supporting indexes: (created_by, id), (status, id), (project, id), projects (owner): combination, EXISTS
| combination, EXISTS | 2000 | 77 ms | 83 ms | 1.1 s | 3.3 s | 2.4 s | 651 ms |
-> With supporting indexes: (created_by, id), (status, id), (project, id), projects (owner): combination, ARRAY
| combination, ARRAY | 2000 | 68 ms | 74 ms | 593 ms | 622 ms | 2.4 s | 417 ms |
-> With supporting indexes: (created_by, id), (status, id), (project, id), projects (owner): combination, ARRAY + condition repeated in the query
| combination, ARRAY + condition repeated in the query | 2000 | 2.4 ms | 1.2 ms | 1.9 ms | 2.1 ms | 0.3 ms | 0.2 ms |

Reading the tables:

- **Owner rule** needs an index on `(created_by, id)`: 308 ms → 1.0 ms.
- **Relation rule:** the form matters more than the index. `EXISTS` and `IN (subquery)` stay at 120–140 ms per page and 2 s for the no-match user even with indexes, because the planner cannot drive the scan from the subquery inside a policy. `= ANY (ARRAY(subquery))` with an index on `(link column, id)` takes 1.2 ms. This works because a `linked` condition never refers to the outer row.
- **Combined rule:** an `OR` with a role check in it cannot use indexes at all (68 ms per page; 2.4 s for the no-match user). When the query's own `WHERE` repeats the condition with the role checks already resolved for this user, it takes 2.4 ms. The policy still enforces; the repeated condition only gives the planner something to work with.
- **A user without the required role** waits 1.7 s for an empty first page. With the condition repeated in the query it resolves to `WHERE false`, which PostgreSQL answers in 0.01 ms (checked separately with `EXPLAIN`).
- **Field-value rule** matching 40 % of the rows costs nothing measurable per page.

### 4.3 Aggregates

- `count(*)` under the workspace check alone: 416 ms against 324 ms without RLS.
- The grouped aggregate is 2.3× slower under any policy that keeps most rows (2.3 s against 1.0 s). Cause, seen in the plan: the planner cannot estimate how many rows a session-dependent policy keeps, assumes few, and picks a sort that spills to disk instead of a hash aggregate. Not fixed in this spike.

## 5. Other observations

- Policies cannot take bind parameters, so every literal from a rule ends up as text in DDL. Literal quoting is security-critical code.
- The target table's own policy applies inside a `linked` subquery. Two tables whose rules refer to each other would recurse; PostgreSQL reports an error for that. Not tested.
- Imports cannot `COPY` into user tables as `no50kyear_app`, and `no50kyear_app` can no longer create temporary tables. Import staging needs tables created by the owner.

## Not done

- Helper-column fallback, policy recursion, link-many ("any related record") traversal, and the BI role (Q9).
- A fix for the aggregate plans in 4.3.
- More than one hop. The compiler rejects it.
- The spike's clippy warnings are left as they are.
