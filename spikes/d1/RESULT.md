# Design package D1 — AST v1, session validation, policy recursion: result

Date: 2026-11-21. Not a spike of the step files; added to step 0 on 2026-11-20 (`docs/PROGRESS.md`, Q33, Q34, Q36). Outcome: the expression AST v1 is specified, tested and **proposed for freeze** (ADR 3); session validation in the database is designed, checked and measured (ADR 2 §1); the rule against policy recursion is corrected and checked against PostgreSQL (ADR 2 §10).

Throwaway code, grown from the S2 evaluators. To keep: `docs/spec/expression-ast-v1.schema.json`, `docs/spec/expression-ast-v1.vectors.json`, the semantics in `src/ast.rs` / `ast.mjs`, `policy_cycles` in `src/recursion.rs`, the functions and grants in `src/session.rs`.

```
podman start no50kyear-pg18          # needs the S2 database no50kyear_s2 (spikes/s2/run.sh)
cd spikes/d1 && cargo build --release && ./run.sh > out/run.log 2>&1     # about 4 minutes
```

Same workstation as the spikes; PostgreSQL 18.7; node 24; python3 with jsonschema 4.10 for the schema check.

## 1. AST v1

New against v0 (S2):

| Area | Nodes / change |
|---|---|
| Numbers | Decimal strings, compared exactly in all three evaluators. Closes the "decimal exactness" gap of S2. |
| Text | `contains`, `starts_with`, `ends_with` against a literal; flag `ci` on `eq`, `ne`, `in` and the text tests. |
| Choice | Types `choice` (option id) and `multi`; `has_any`, `has_all`. |
| Links | Type `link`; `eq` / `in` / `is_empty` on link fields; `any_linking` (the reverse hop). |
| Dates | `date_add` with day / week / month / quarter / year, `date_start` with week / month / quarter / year. |
| Time | Types `time` and `datetime`; `now` with a minute offset; `date_of` (date of an instant in the user's time zone). |
| Evaluators | Typed: they take the field types of the tables. |

Formula nodes (arithmetic, concatenation, `if`) are sketched in ADR 3 and not part of v1; adding nodes later does not change the version.

### Conformance

| Check | Result |
|---|---|
| Hand-written vectors (55 of S2 converted + 100 new) | 155, all with the expected result in Rust, JS and PostgreSQL |
| Random cases, every node, Rust / JS / PostgreSQL with `EXISTS` and array hops | 30 000, **0 disagreements** |
| Compiler with the `LIKE` escaping removed | noticed: 37 disagreements in 5 155 cases |
| Expressions against the JSON schema | 30 155 valid; 12 of 12 malformed expressions refused |

Node counts of the run are in `out/vectors.log` (for example `any_linking` 10 110, `contains` 1 855, `date_of` 1 481, `has_all` 1 606).

The random pool contains quotes, backslashes, `%`, `_`, an SQL fragment, "Zürich / ZÜRICH", "Straße / STRASSE", "İstanbul", "ΟΔΟΣ / οδος", numbers beyond double precision, 29 February, month ends, instants around both daylight-saving changes and five time zones.

### Found on the way

- **Unqualified outer column.** The first run had 71 disagreements, all in `any_linking` with `EXISTS`: in `EXISTS (SELECT 1 FROM chd c WHERE c.r = id …)` the `id` is the child's. The compiler now qualifies every outer column with the table name; this also works inside `CREATE POLICY`. Same family as the `ORDER BY` defect of S3.
- **Case-insensitive text agrees across the three** only with an explicit collation: `lower(x COLLATE "pg_unicode_fast")` (PostgreSQL 18) matches Rust `to_lowercase` and JS `toLowerCase`, including "İ" and the Greek final sigma. The database default (`en_US.utf8` here) gives other results for those.
- **`<> ALL (ARRAY(…))` with a NULL in the array is unknown**, not true. The negated array form of a hop must exclude NULL keys.
- **Hop strategy.** Projects page (100 000 projects) filtered on their 10 M tasks:

| Condition on the tasks | `EXISTS` | `= ANY (ARRAY(…))` |
|---|---|---|
| created by one user (about 1 000 tasks) | 7.3 ms | 1.0 ms |
| status 'open' (about 2 M tasks) | 7.2 ms | 1 101 ms |
| matches nothing | 0.3 ms | 0.2 ms |

`any_linking` therefore compiles to `EXISTS`. The array form that ADR 2 chose for `linked` has the same risk when the condition on the target matches many rows; S2 did not measure that case. Open for 2.5.

## 2. Session validation in the database

Design as checked (`src/session.rs`):

- Tables `usr`, `session` (primary key: SHA-256 of the token), `membership (ws, user_id, roles text[])`.
- Three functions, `STABLE SECURITY DEFINER` with `SET search_path = pg_catalog, pg_temp`, owned by `no50kyear_owner`: `ctx_user()`, `ctx_roles(ws)`, `ctx_today()`. Each hashes the setting `no50kyear.session`, looks the session up and checks expiry.
- Policy of a table of workspace 1: `(SELECT coalesce(ctx_roles(1) && ARRAY['admin'], false)) OR ((SELECT coalesce(ctx_roles(1) && ARRAY[…], false)) AND <condition using (SELECT ctx_user())>)`. **The workspace id is part of the policy text**, so the setting `no50kyear.ws` is no longer needed by policies and cannot be lied about.
- `no50kyear_app` may execute the functions and has no privilege on the three tables. A third login role `no50kyear_auth` reads and writes them; the server uses it only for login, logout, invitations and role changes.

### Security checks: 28 of 28 pass

- Valid token: own rows, not others'. Admin token: all rows.
- No token, unknown, empty, expired token, the hash used as a token, token of a user of another workspace: no rows.
- Forged `no50kyear.user_id`, `no50kyear.roles`, `no50kyear.ws` with and without a valid token: no effect.
- As `no50kyear_app`, refused: read sessions or users; create or extend a session; change a membership; replace, drop or alter the functions; create a function in the schema; shadow a table with a temporary one; `SET ROLE` to owner or auth role; switch row security off; drop the policy.
- `no50kyear_auth` can create and remove a session and cannot read user tables.

### Cost (2 000 requests each: BEGIN, set context, one statement, COMMIT; median, 95th percentile in brackets)

| Statement | Trusted settings (S2) | Validated, SQL functions | Validated, PL/pgSQL |
|---|---|---|---|
| No table (`SELECT 1`) | 167 µs (255) | 162 µs (221) | 156 µs (223) |
| One row by id | 185 µs (268) | 220 µs (298) | 223 µs (312) |
| Page of own rows, condition repeated | 985 µs (1 812) | 265 µs (381) | 264 µs (365) |
| Update one own row | 2 070 µs (2 346) | 2 551 µs (12 265) | 2 180 µs (2 476) |
| Count own rows (about 1 000) | 298 µs (428) | 321 µs (441) | 362 µs (750) |

- One lookup costs 7–11 µs (20 000 calls in one statement: `ctx_user` 7.4 µs, `ctx_roles` 10.5 µs; PL/pgSQL 8.5 and 11.4 µs). The session table held 100 000 rows.
- A statement evaluates each lookup once: the plan shows three InitPlans and an index-only scan (`out/session.log`).
- **Per statement, validation adds about 25–40 µs** (one row by id: +35 µs; count: +23 µs).
- The page query is *faster* under the validated policy. That is not validation: the trusted policy carries the extra workspace comparison, and with it the planner chooses a bitmap scan and sorts 1 000 rows where the validated policy gets the ordered index scan. Another case of the planner misjudging session-dependent filters (Q32).
- The update numbers are dominated by the commit; the 12 ms 95th percentile in one column is noise I did not chase.
- SQL and PL/pgSQL functions cost the same; ADR 2 takes SQL.

## 3. Policy recursion

PostgreSQL refuses a statement with "infinite recursion detected in policy" as soon as a table appears again while its own policies are expanded. My assumption in S2 (only read rules can close a loop) was wrong: an edit rule that reads the table's own rows is refused too.

| Rule set | Check | SELECT on every table | UPDATE on every table |
|---|---|---|---|
| a reads through b; b by owner | accepted | runs | runs |
| chain a → b → c | accepted | runs | runs |
| a and b read through each other | refused: a → b → a | infinite recursion | infinite recursion |
| a reads through its own parent | refused: a → a | infinite recursion | infinite recursion |
| parent visible if a child is; child visible if the parent is | refused: a → b → a | infinite recursion | infinite recursion |
| a → b → c → a | refused | infinite recursion | infinite recursion |
| self reference only in the edit rule | refused: a → a | runs | infinite recursion |
| edit of a reads b, read of b reads a | refused: a → b → a | runs | infinite recursion |
| edit of c reads b; b and a read through each other | refused: a → b → a | infinite recursion | infinite recursion |
| edit rules of a and b refer to each other | accepted | runs | runs |

The check (`policy_cycles`): start at a table with the references of **all** its conditions, then follow **read** conditions only; no table of the current path may be reached again. It agrees with PostgreSQL on all ten sets.

Consequence for builders: rules like "visible if the parent task is visible" or "order visible if a line is, line visible if the order is" cannot be written as direct rules. They need the helper column of ADR 2 §9 (a value copied onto the row by triggers). That fallback is now needed for a common case, not only for speed.

## Not done, not verified

- **Formula nodes** are a sketch in ADR 3; no evaluator, no vectors.
- **Rust evaluator in the spike uses string comparison for decimals**, which is exact; arithmetic (formulas) will need a decimal type, and no such crate is on the approved dependency list yet.
- **Indexes for the new text operators** (`lower(…)` expression indexes, trigram) are not created or measured; `contains` on 10 M rows without an index is a sequential scan.
- **Time zone data:** Rust uses the `chrono-tz` database, JS the browser's, PostgreSQL its own. They agreed on five zones and both 2026 changes in Berlin; they can differ when the databases are of different age.
- **Session validation:** no test with a transaction pooler; no measurement with many concurrent sessions; job workers and public links are designed in ADR 2, not built.
- **Create and delete rules** are treated like edit rules in the recursion check by reasoning; only read and edit were run against PostgreSQL.
- The policies on `ws_1.t_tasks` in `no50kyear_s2` are now D1's (`p_all`); `spikes/s2/run.sh` recreates S2's.

