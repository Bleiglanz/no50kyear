# ADR 1 — Tenancy, naming, keys, roles

Status: **accepted by the maintainer on 2026-11-21**, with one reservation, lifted on 2026-11-22: the search trigger of decision 7 was built and tested in package 1.6. Proposed from spike S1 (`spikes/s1/RESULT.md`), 2026-11-20; the parts marked (S2) are settled in ADR 2.

## Context

`FINAL-project.md` §5 and the decision log fix: schema per workspace, opaque physical names with readable views, `bigint` identity keys, RLS as the primary permission mechanism with roles `no50kyear_owner` and `no50kyear_app`. S1 built this at target scale (10 M rows in one table; 500 workspaces × 30 tables) to find out what the choices imply.

## Decisions

### 1. Tenancy

- One schema `ws_<id>` per workspace for tables, one schema `ws_<id>_v` for readable views. The catalog lives in `meta`.
- The catalog is loaded lazily per workspace (0.6 ms) and cached; there is no full load at start.

### 2. Physical names

- Tables are `t_<n>`, columns `f_<n>`, with `n` from one instance-wide sequence `meta.phys_seq`.
- The name is **stored** in the catalog (`tbl.physical_name`, `field.physical_column`) and never derived from a catalog id. It only has to be unique within its schema.
- Consequences: a rename is a catalog update; a type change is a new column plus a catalog pointer swap; a workspace can be copied without renaming its tables.
- Readable views are created `WITH (security_invoker = true)`, dropped at the start of any transaction that alters their table and recreated before commit.

### 3. Keys

- Records: `id bigint GENERATED ALWAYS AS IDENTITY`. `COPY` may still supply ids, which restore relies on.
- Catalog objects: `bigint` identity. `field` carries `workspace_id` redundantly so one indexed query loads a workspace.
- Users stay `uuid` as in §5.5; confirmed or changed in ADR 6.

### 4. Database roles

| Role | Attributes | Used for |
|---|---|---|
| `no50kyear_owner` | owns all schemas and tables; **`BYPASSRLS`** | DDL, migrations, backfills, backup / restore |
| `no50kyear_app` | owns nothing; `USAGE` on schemas, DML on user tables, `SELECT` on `meta` structure tables | all request traffic |

- Every user table has `ENABLE` and `FORCE ROW LEVEL SECURITY`. `FORCE` stays even though the owner bypasses it, so that an owner role created without `BYPASSRLS` fails closed (it sees nothing) instead of open. `no50kyear doctor` checks both.
- Without `BYPASSRLS` the owner cannot dump, backfill or migrate forced tables. This was measured, not assumed.
- The server process holds two pools. The owner pool is small and reachable only from `no50kyear-ddl` and maintenance jobs; request handlers and `no50kyear-query` only ever get the app pool. `no50kyear_app` is not a member of `no50kyear_owner` and cannot `SET ROLE` to it. (Answers Q7.)
- Structure tables in `meta` are written only by the owner, inside the structure-change transaction. `no50kyear_app` reads them. Row-level isolation of `meta` and of operational tables (sessions, jobs) is decided in ADR 2 (S2). (Partly answers Q6.)
- Session context is set per transaction with `set_config(name, value, true)`. Which settings exist and how policies use them is ADR 2 (S2); the spike's single `no50kyear.ws` setting is a placeholder.

### 5. Structure-change protocol

1. `BEGIN` on the owner pool; `SET LOCAL lock_timeout` (default 500 ms–2 s).
2. `SELECT … FROM meta.workspace WHERE id = $1 FOR UPDATE`: one structure change per workspace at a time.
3. Snapshot the affected catalog rows.
4. Apply catalog rows and DDL together. Every identifier comes from a catalog lookup scoped to the workspace.
5. Recreate the readable views; snapshot again; write `structure_migration`; `pg_notify`.
6. `COMMIT`. On lock timeout: roll back, wait, retry.
7. Follow-up statements that cannot run in a transaction run afterwards, each tracked in the catalog as `pending → ready | failed`. A failed concurrent index build is dropped.

A dry run is the same transaction ended with `ROLLBACK`; it yields the exact statement list and their classes for the confirmation dialog. It takes the same locks, so it uses the same `lock_timeout`.

### 6. How each change is executed

| Change | Execution | Class |
|---|---|---|
| Create table; add column (nullable, constant default, required with default) | in the transaction | instant |
| Required on an existing column | `CHECK (… IS NOT NULL) NOT VALID` in the transaction; `VALIDATE`, `SET NOT NULL`, drop the check as follow-up | scan, non-blocking |
| Index / unique | `CREATE [UNIQUE] INDEX CONCURRENTLY` as follow-up; unique then attached with `ADD CONSTRAINT … USING INDEX` | scan, non-blocking |
| Link | column + `FOREIGN KEY … NOT VALID` in the transaction; `VALIDATE` and concurrent index as follow-up | scan, non-blocking |
| Type change | expand (new column + sync trigger) → batched backfill job → contract (swap catalog pointer, old column to trash) | rewrite, non-blocking |
| Trash | rename to `_trash_<name>`, drop `NOT NULL` and default, catalog state `trash` | destructive, reversible |
| Purge | `DROP COLUMN`, delete catalog row | destructive |

Never issued against a populated table: direct `SET NOT NULL`, direct `ADD FOREIGN KEY`, `ALTER COLUMN TYPE`, `ALTER COLUMN … SET EXPRESSION`.

Rules that follow from S1:

- A column created by a pending type change has its own catalog row and state.
- A field with a pending type change cannot be trashed or purged.
- Backfills run as the owner in small batches (start at 1 000–2 000 rows), must not bump `rev` / `updated_at`, and must not write history.

### 7. Search vector (changes `FINAL-project.md` §5.1; answers part of Q19)

`search` is a plain `tsvector` column maintained by a per-table trigger whose function is generated from the catalog. It is **not** a generated column: that forces a full blocking rewrite whenever the set of searchable fields changes (242 s on 10 M rows) and makes PostgreSQL refuse type changes and drops of every searchable column. Changing the searchable set replaces the trigger function in the transaction and schedules a batched backfill.

Built in package 1.6 (`no50kyear-ddl::engine`): one function and trigger per table, text search configuration `simple`, the refresh after a change as a follow-up in batches of 2 000 rows that touches only `search`. Tested for correctness; not measured on a large table.

### 8. Backup and restore-as-new (answers Q16, narrows Q8)

Workspace backup and restore are implemented in No50kyear: structure from a catalog snapshot through the DDL engine, data by `COPY`, indexes and constraints after the load. `pg_dump` is not a runtime dependency.

Reasons: restoring a `pg_dump` under a new workspace id needs a text rewrite of the dump, a hand-copied catalog and regenerated policies; it requires client tools of the server's major version on every platform; and it has a fixed cost of 2–4 s per run in a large instance. The native path was 4× faster for a small workspace and slower for the 10 M-row table only because the spike loaded into indexed tables.

Instance-level `pg_dump` / WAL archiving stays documented for operators.

### 9. History partitions (answers Q10)

Per-workspace history tables stay. Monthly partitions are created on demand, only for workspaces that had writes recently, not ahead for all workspaces. Five years of pre-created monthly partitions for 500 workspaces more than double the system catalogs (105 k → 231 k `pg_class` rows) for mostly empty tables.

## Consequences

- `no50kyear init` needs a superuser once, to create `no50kyear_owner` with `BYPASSRLS`; otherwise it prints the SQL.
- `serve` holds owner credentials. A compromised process is as powerful as the owner; SQL injection through the app pool is not.
- Type changes, required and unique on large tables are jobs with progress, not synchronous requests. Package 1.6 needs a minimal runner for follow-ups before the job queue of 2.1 exists.
- `FINAL-project.md` §5.1 ("generated tsvector") and §5.7 (backup through `pg_dump`) are superseded by decisions 7 and 8 once this ADR is accepted.

## Open

- Policy shape and session settings (S2).
- References from user data to `meta.user`, `meta.choice_option`, `meta.document` when restoring into another instance (Q8).
- Backfill batch size and the search trigger are recommendations from S1, not measurements.
