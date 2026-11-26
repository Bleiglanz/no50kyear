# Spike S1 — catalog and DDL round trip: result

Date: 2026-11-20. Status: **accepted** against the four criteria of `docs/plan/implementation-plan-step0.md` (S1). Draft ADR: `docs/adr/0001-tenancy-naming-keys-roles.md`.

Throwaway code. Nothing here is to be copied into `crates/` without rewriting.

## Verdict per acceptance criterion

| Criterion | Result |
|---|---|
| Atomic rollback is proven | Yes. A 16-step batch was failed before every single step, by a killed backend mid-way and by a real DDL error at the end; catalog rows and physical schema were identical to the starting state each time. |
| Adding a nullable column does not block readers measurably | Yes, with one condition. The change took 52 ms on 10 M rows and no concurrent read or write took longer than that. Behind an open transaction it blocks everyone for as long as that transaction lives unless `lock_timeout` is set; with 500 ms + retry the worst read was 502 ms. |
| A type change has a documented expand / migrate / contract path | Yes, implemented and run on 10 M rows under load: no errors, 0 mismatching rows. It took twice as long as the direct rewrite (739 s vs. 356 s), but the direct rewrite blocked all reads and writes for the full 356 s. |
| Numbers are written down | Below. |

## Environment

- Workstation: 8 cores, 31 GB RAM, one NVMe; Linux x86_64. Not a server; all numbers are for comparison between strategies, not capacity planning.
- PostgreSQL 18.7 in podman (`no50kyear-pg18`), started with `--shm-size=2g` and `shared_buffers=4GB, maintenance_work_mem=1GB, max_wal_size=16GB, checkpoint_timeout=15min, max_locks_per_transaction=512`. The default 64 MB `/dev/shm` of a container is too small for parallel index builds.
- Client: Rust, sqlx 0.9.1, tokio. `pg_dump` / `psql` 18 from the host.
- Load during the DDL measurements: 4 reader tasks (keyset page of 50 rows at a random id) and 2 writer tasks (single-row update, every tenth an insert), all as `no50kyear_app` in a transaction with `set_config(..., true)`.

## How to repeat

```
podman start no50kyear-pg18
cd spikes/s1 && cargo build --release && ./run.sh > out/run.log 2>&1     # about 55 minutes, 13 GB
```

`out/run-2026-11-20.log` is the output of the run reported here.

## 1. Roles and row-level security (23 checks, all pass)

- `no50kyear_app` without session context sees no rows and cannot insert, through tables and through the readable views (`security_invoker = true`). With its own workspace context it sees its rows; with another workspace's context none.
- `set_config(name, value, true)` does not leak into the next transaction on the same pooled connection.
- `no50kyear_app` cannot: disable RLS, drop a policy, add a column, drop a table, create a table in a workspace schema or in `public`, write `meta`, or `SET ROLE no50kyear_owner`.
- An owner **without** `BYPASSRLS` on a `FORCE`d table sees zero rows and `pg_dump` refuses to run ("query would be affected by row-level security policy"). The owner therefore needs `BYPASSRLS`, or it cannot back up, backfill or migrate data. With `BYPASSRLS` both work.

## 2. Atomic structure changes (all pass)

One transaction: `SET LOCAL lock_timeout` → lock the workspace row → snapshot → catalog rows and DDL interleaved → recreate readable views → snapshot → `structure_migration` row → `pg_notify` → commit. Follow-up statements that cannot run in a transaction (`CREATE INDEX CONCURRENTLY`, `VALIDATE CONSTRAINT`) run afterwards and record `pending / ready / failed` in the catalog.

- Fingerprint (columns, defaults, indexes, policies, constraints, functions, catalog rows, migration count) unchanged after: dry run (apply then `ROLLBACK`); injected error before each of 16 steps; `pg_terminate_backend` mid-transaction; real DDL error at the end of the batch.
- The same batch without failure applies in 11 ms on small tables; catalog and physical columns agree afterwards.
- A change naming a field of another workspace is refused by the catalog lookup.
- A failed follow-up (unique index on duplicate data) leaves no invalid index behind and sets `unique_state = failed`.
- Sequence values used for physical names are not rolled back, so names have gaps. Harmless.

## 3. DDL on a 10 M-row table under concurrent load

Table: 6 system columns, 7 fields, stored generated `tsvector` with GIN index; 2.0 GB heap, 1.6 GB indexes. Each latency cell covers the operations that overlapped the DDL statement.

| Operation | Duration | Reads: n / p50 / p99 / max ms | Writes: n / p50 / p99 / max ms | Notes |
|---|---|---|---|---|
| baseline (no DDL), 5 s | 5.0 s | 1288 / 8.2 / 106.4 / 265 | 474 / 8.9 / 108.8 / 292 |  |
| ADD COLUMN nullable | 52 ms | 19 / 13.9 / 51.8 / 52 | 8 / 12.5 / 48.6 / 49 | tx 52 ms, follow-up 0 ms, attempts 1 |
| ADD COLUMN with constant default | 18 ms | 6 / 15.8 / 54.3 / 54 | 3 / 19.4 / 47.4 / 47 | tx 18 ms, follow-up 0 ms, attempts 1 |
| ADD COLUMN NOT NULL with constant default | 14 ms | 8 / 11.4 / 23.5 / 23 | 3 / 9.8 / 18.7 / 19 | tx 14 ms, follow-up 0 ms, attempts 1 |
| required: SET NOT NULL directly | 2.6 s | 8 / 2584.2 / 2586.0 / 2586 | 4 / 2594.4 / 2595.6 / 2596 | tx 2611 ms, follow-up 0 ms, attempts 1 |
| required: CHECK NOT VALID, VALIDATE, SET NOT NULL | 1.0 s | 624 / 1.2 / 27.1 / 43 | 126 / 7.9 / 41.3 / 46 | tx 45 ms, follow-up 986 ms, attempts 1 |
| index: CREATE INDEX CONCURRENTLY (numeric) | 11.4 s | 6769 / 0.8 / 34.8 / 179 | 1026 / 4.3 / 341.8 / 562 | tx 9 ms, follow-up 11412 ms, attempts 1 |
| unique: CREATE UNIQUE INDEX CONCURRENTLY + attach (text) | 40.6 s | 41688 / 0.5 / 4.9 / 1276 | 3209 / 3.9 / 459.2 / 2097 | tx 9 ms, follow-up 40545 ms, attempts 1 |
| unique on duplicate data: fails, invalid index removed | 1.3 s | 1394 / 0.8 / 1.6 / 14 | 52 / 24.3 / 319.5 / 319 | tx 36 ms, follow-up 1288 ms, attempts 1; follow-up failed as expected (duplicate key); invalid indexes left: 0; catalog unique_state: Some("failed") |
| link: ADD FOREIGN KEY directly | 1.8 s | 2038 / 0.4 / 0.7 / 48 | 4 / 1756.5 / 1793.5 / 1793 | raw SQL |
| link: ADD FOREIGN KEY NOT VALID | 11 ms | 16 / 0.5 / 5.7 / 6 | 2 / 13.2 / 13.2 / 13 | raw SQL |
| link: VALIDATE CONSTRAINT | 2.7 s | 3005 / 0.4 / 0.7 / 214 | 8 / 891.1 / 1585.7 / 1586 | raw SQL |
| link: CREATE INDEX CONCURRENTLY on the FK column | 9.5 s | 10698 / 0.4 / 1.1 / 155 | 96 / 47.9 / 1704.2 / 1704 | raw SQL |
| ADD COLUMN behind a 4 s open transaction, no lock_timeout | 3.7 s | 8 / 3719.1 / 3719.5 / 3720 | 4 / 3713.0 / 3715.1 / 3715 | attempts 1 |
| ADD COLUMN behind a 4 s open transaction, lock_timeout 500 ms + retry | 3.7 s | 1176 / 0.4 / 499.6 / 502 | 133 / 7.4 / 505.4 / 514 | attempts 6 |
| search: SET EXPRESSION on the generated tsvector (rewrite) | 242.0 s | 235 / 0.5 / 241815.6 / 241816 | 32 / 8.4 / 241813.8 / 241814 | tx 242025 ms, follow-up 0 ms, attempts 1 |
| type change text->numeric, expand (new column + sync trigger) | 9 ms | 8 / 6.0 / 6.1 / 6 | 3 / 12.5 / 13.3 / 13 | tx 9 ms, follow-up 0 ms, attempts 1 |
| type change, migrate (backfill in 20 k-row batches) | 739.4 s | 401958 / 0.5 / 62.7 / 3343 | 11114 / 34.3 / 1086.6 / 5140 | 501 batches, slowest 20326 ms, mismatching rows afterwards: 0 |
| type change, contract (catalog swap, old column to trash) | 1.6 s | 406 / 0.4 / 35.0 / 1145 | 39 / 17.6 / 1153.2 / 1153 | tx 1570 ms, follow-up 0 ms, attempts 1 |
| type change text->numeric directly: ALTER COLUMN TYPE (rewrite) | 356.0 s | 538 / 0.5 / 1.7 / 355557 | 6 / 656.9 / 355872.8 / 355873 | tx 356035 ms, follow-up 0 ms, attempts 1 |
| trash column (rename, drop NOT NULL / default) | 640 ms | 143 / 0.4 / 586.4 / 588 | 9 / 62.3 / 685.1 / 685 | tx 640 ms, follow-up 0 ms, attempts 1 |
| purge column (DROP COLUMN) | 30 ms | 8 / 675.9 / 679.3 / 679 | 4 / 455.1 / 760.0 / 760 | tx 30 ms, follow-up 0 ms, attempts 1 |

532 870 load operations, 0 errors.

Reading the table:

- **Instant (≤ ~50 ms):** add column (nullable, with constant default, `NOT NULL` with default), add FK `NOT VALID`, expand step of a type change.
- **Never do directly on a populated table:** `SET NOT NULL` (2.6 s full block), `ADD FOREIGN KEY` (1.8 s, writers blocked), `ALTER COLUMN TYPE` (356 s full block), `SET EXPRESSION` on a generated column (242 s full block).
- **Staged equivalents work:** `CHECK … NOT VALID` → `VALIDATE` → `SET NOT NULL` did not block (worst read 43 ms). PostgreSQL 18 also accepts `ADD CONSTRAINT … NOT NULL … NOT VALID` directly (checked, not benchmarked).
- **Index builds** with `CONCURRENTLY`: 11 s numeric, 41 s unique on text. Reads unaffected at the median.
- **`lock_timeout` is mandatory:** without it one idle-in-transaction reader turned a 50 ms `ADD COLUMN` into a 3.7 s outage for every other session, because they queue behind the waiting `ALTER TABLE`.
- **Backfill** in 20 k-row batches is too coarse: slowest batch 20 s, worst write 5.1 s, worst read 3.3 s. Writers that hit a row inside the running batch wait for its commit. Smaller batches (1–2 k rows) with a pause are the obvious fix; **not measured**.
- The **baseline row is not a clean baseline**: it was taken in the first seconds after start with cold caches. Steady-state medians later in the run are 0.4–0.5 ms for reads and 4–8 ms for writes.

Not explained:

- Write latency rose during every I/O-heavy operation that should not block writers by lock level (`VALIDATE CONSTRAINT` p50 891 ms, `CREATE INDEX CONCURRENTLY` on the FK column p99 1.7 s), while reads stayed at 0.4 ms. I assume commit fsync contention on the single NVMe, and did not verify it.
- Contract (1.6 s), trash (640 ms) and purge (30 ms, but overlapping reads waited ~680 ms) ran right after the two long rewrites and were slower than the same operations on an idle table (≈10 ms in section 2). I assume checkpoint / autovacuum activity; not isolated.

## 4. Findings about the stored generated `search` column

`FINAL-project.md` §5.1 / §5.7 specify a generated `tsvector`. On a populated table this does not work as a design:

- Making one more field searchable means `ALTER COLUMN search SET EXPRESSION`, a full rewrite under `ACCESS EXCLUSIVE`: 242 s on 10 M rows.
- PostgreSQL refuses `ALTER COLUMN TYPE` and `DROP COLUMN` on any column the generated expression uses.
- Every backfill `UPDATE` recomputes it and touches the GIN index, which is a large part of the 739 s.

Recommendation in the ADR: a plain `tsvector` column maintained by a per-table trigger generated from the catalog. **Not built or measured in this spike.**

## 5. Many workspaces

| Measurement | Value |
|---|---|
| Create 500 workspaces × 30 tables through the engine, 6 in parallel | 109 s; per table p50 29 ms, p99 359 ms, max 1.4 s |
| `pg_class` rows / size for 15 005 tables (each: table, 2 indexes, TOAST + index, sequence, view) | 105 477 / 33 MB |
| `pg_attribute` rows / size | 858 557 / 184 MB |
| Full catalog load into Rust structs (503 workspaces, 15 005 tables, 120 016 fields) | 153 ms, +61 MB RSS |
| Lazy load of one workspace (2 indexed queries) | p50 0.6 ms |

Lazy per-workspace loading is cheap enough to be the only mode; a full load at start is unnecessary.

## 6. History partitions (open question Q10)

One partitioned `history` table per workspace, empty monthly partitions:

| State | `pg_class` rows | `pg_attribute` rows | `pg_dump --schema` of one 30-table workspace |
|---|---|---|---|
| No history tables | 105 477 | 858 557 | 2.2 s |
| 12 months × 508 workspaces | 131 833 | 1 032 861 | (13.6 s, disturbed, see below) |
| 60 months × 512 workspaces | 230 776 | 1 676 696 | 3.0 s; repeated later: 4.5 s, 3.1 s |

- Creating 60 months for 512 workspaces took 69 s and about 0.7 GB of empty relations.
- The 12-month dump figure is not usable: it ran while autovacuum was still processing two fresh 10 M-row copies from section 7. I did not repeat that state.
- Five years of monthly partitions roughly double the system catalogs and add about a second to a single-schema dump. Tolerable, but most of it is for workspaces that write nothing in a given month.

## 7. Dump and restore-as-new

| | 30 tables, 30 k rows | 2 tables, 10 M rows |
|---|---|---|
| `pg_dump -Fc --schema=ws_N --schema=ws_N_v` | 2.2 s, 0.3 MB | 37.6 s, 355 MB |
| Restore as new: `pg_dump -Fp \| rename \| psql`, then catalog copy and policy regeneration | 4.4 s + 39 ms | 312 s + 451 ms |
| Restore as new natively: structure through the engine from the catalog, data by binary `COPY` table to table | 0.3 s + 0.8 s | 0.4 s + 416 s |

Row counts matched in every case.

- `pg_dump` has a fixed cost of about 2 s per run in a database with 100 k relations, regardless of workspace size.
- The `pg_dump` path needs a text rewrite of the schema name (done here with a perl filter that skips `COPY` data), a manual copy of the catalog rows, and regeneration of every policy because the policy text contains the workspace id. It is fragile.
- The native path is slower on the big table **as written here**, because it loads into a table that already has its GIN and primary-key indexes and checks the FK per row. Creating indexes after the load is the obvious fix; **not measured**.
- The native path does not carry over trashed columns, unique / index state or history. A real implementation must.

## 8. Other observations

- sqlx 0.9 rejects dynamic SQL strings unless wrapped in `AssertSqlSafe`. That fits the rule that only `no50kyear-ddl` and `no50kyear-query` build SQL: the wrapper can be confined to those two crates.
- A readable view must be dropped before `ALTER COLUMN TYPE` or `DROP COLUMN` on its table and recreated in the same transaction. `CREATE OR REPLACE VIEW` cannot remove or retype columns.
- plpgsql trigger bodies are not dependency-tracked. Trashing a column that a pending type change's sync trigger reads would break every insert at runtime. The engine must refuse to trash or purge a field with a pending type change, and the pending column needs a catalog row (the spike kept it in memory).
- A trashed column must lose `NOT NULL` and its default, or inserts fail once the application stops writing it.
- Loading 10 M rows with indexes in place took 363 s (4 parallel inserts).
- `podman stop` needed a kill after the default 10 s while autovacuum was busy; use `podman stop -t 60`.

## Not done

- Trigger-maintained search vector; smaller backfill batches; index-after-load for native restore (all recommended, none measured).
- Wide tables (100+ fields), deferred to 8.5.
- Restore into a different instance, and the id remapping for `meta.user` / `meta.choice_option` references (Q8); the spike had neither table.
- The clippy warnings of the spike code are left as they are.
