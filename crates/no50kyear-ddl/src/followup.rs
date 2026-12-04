// SPDX-License-Identifier: MIT OR Apache-2.0

//! The statements of a structure change that run after its transaction
//! (ADR 1 §5.7): index builds, validating a constraint, refreshing the
//! search column. Each is a row of `meta.structure_followup` that goes from
//! `pending` to `ready` or `failed`.
//!
//! [`run_pending`] is safe to call at any time and from several processes:
//! one runs, the others return at once. It is also what the job
//! `structure.followups` does, so it tolerates being run twice.

use crate::structure::{self, internal};
use no50kyear_auth::Principal;
use no50kyear_catalog::Db;
use no50kyear_core::error::Error;
use no50kyear_jobs::{Context, Failure, Job, NewJob, Outcome};
use sqlx::{PgConnection, Row};

/// Rows refreshed per statement of a backfill (ADR 1: start at 1 000–2 000).
const BATCH: i64 = 2000;

/// What one call did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Summary {
    pub ready: u32,
    pub failed: u32,
}

/// A follow-up as the structure log shows it.
#[derive(Debug, Clone)]
pub struct Followup {
    pub id: i64,
    pub migration_id: i64,
    pub kind: String,
    pub statement: String,
    pub state: String,
    pub attempts: i32,
    pub error: Option<String>,
}

/// One per workspace, so that two runners do not build the same index.
fn lock_key(workspace: i64) -> i64 {
    (0x6e78_6675_i64 << 32) ^ workspace
}

async fn execute(conn: &mut PgConnection, sql: &str) -> Result<(), sqlx::Error> {
    sqlx::query(sqlx::AssertSqlSafe(sql.to_string()))
        .execute(conn)
        .await
        .map(|_| ())
}

/// A concurrent index build that failed leaves an index that is not valid
/// behind; it has to go before the build is tried again.
async fn drop_invalid_indexes(conn: &mut PgConnection, schema: &str) -> Result<(), sqlx::Error> {
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT c.relname::text FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = $1 AND NOT i.indisvalid AND c.relname ~ '^f_[0-9]+_(uq|ix)$'",
    )
    .bind(schema)
    .fetch_all(&mut *conn)
    .await?;
    for name in names {
        execute(
            conn,
            &format!("DROP INDEX CONCURRENTLY IF EXISTS {schema}.{name}"),
        )
        .await?;
    }
    Ok(())
}

/// Runs an `UPDATE … WHERE id >= $1 AND id < $2` over the whole table in
/// small batches, each its own transaction.
async fn backfill(conn: &mut PgConnection, statement: &str) -> Result<(), sqlx::Error> {
    // "UPDATE <schema>.<table> SET …": the table is the second word.
    let table = statement.split_whitespace().nth(1).unwrap_or_default();
    let bounds = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT min(id) AS low, max(id) AS high FROM {table}"
    )))
    .fetch_one(&mut *conn)
    .await?;
    let (Some(low), Some(high)): (Option<i64>, Option<i64>) =
        (bounds.get("low"), bounds.get("high"))
    else {
        return Ok(());
    };
    let mut from = low;
    while from <= high {
        sqlx::query(sqlx::AssertSqlSafe(statement.to_string()))
            .bind(from)
            .bind(from + BATCH)
            .execute(&mut *conn)
            .await?;
        from += BATCH;
    }
    Ok(())
}

/// Runs the pending follow-ups of a workspace in order. A follow-up that
/// fails is marked with its error, and the later ones of the same change
/// wait for it (they build on it); those of other changes still run.
pub async fn run_pending(db: &Db, workspace: i64) -> Result<Summary, Error> {
    let mut conn = db.owner().acquire().await.map_err(internal)?;
    let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
        .bind(lock_key(workspace))
        .fetch_one(&mut *conn)
        .await
        .map_err(internal)?;
    if !locked {
        return Ok(Summary::default());
    }
    let result = run_locked(db, &mut conn, workspace).await;
    let unlocked = sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(lock_key(workspace))
        .execute(&mut *conn)
        .await;
    // A connection that still holds the lock must not go back into the pool.
    if unlocked.is_err() {
        conn.detach();
    }
    result
}

async fn run_locked(db: &Db, conn: &mut PgConnection, workspace: i64) -> Result<Summary, Error> {
    let schema: Option<String> =
        sqlx::query_scalar("SELECT schema_name FROM meta.workspace WHERE id = $1")
            .bind(workspace)
            .fetch_optional(&mut *conn)
            .await
            .map_err(internal)?;
    let Some(schema) = schema else {
        return Ok(Summary::default());
    };
    // Other statements should not wait long for a lock (index builds see below).
    execute(conn, "SET lock_timeout = '10s'")
        .await
        .map_err(internal)?;
    let mut summary = Summary::default();
    loop {
        let next = sqlx::query(
            // One that failed holds back the later ones of its change: they build on it.
            "SELECT f.id, f.kind, f.statement FROM meta.structure_followup f \
             WHERE f.workspace_id = $1 AND f.state = 'pending' \
               AND NOT EXISTS (SELECT FROM meta.structure_followup e WHERE e.migration_id = f.migration_id \
                               AND e.position < f.position AND e.state <> 'ready') \
             ORDER BY f.migration_id, f.position LIMIT 1",
        )
        .bind(workspace)
        .fetch_optional(&mut *conn)
        .await
        .map_err(internal)?;
        let Some(next) = next else { break };
        let id: i64 = next.get("id");
        let (kind, statement): (String, String) = (next.get("kind"), next.get("statement"));
        let done: Result<(), String> = async {
            let said = |e: sqlx::Error| match &e {
                sqlx::Error::Database(db) => db.message().to_string(),
                other => other.to_string(),
            };
            match kind.as_str() {
                // A build waits for every transaction older than it, however
                // slow (a long search); it holds back only other changes of
                // the table's structure meanwhile, so it waits as long as it
                // takes instead of failing for good (PROGRESS Q158 c).
                "index" => {
                    drop_invalid_indexes(conn, &schema).await.map_err(said)?;
                    execute(conn, "SET lock_timeout = 0").await.map_err(said)?;
                    let built = execute(conn, &statement).await.map_err(said);
                    execute(conn, "SET lock_timeout = '10s'")
                        .await
                        .map_err(said)?;
                    built
                }
                "backfill" => backfill(conn, &statement).await.map_err(said),
                // Not a statement: the last step of a change of type, with catalog and all.
                "contract" => crate::engine::contract(db, workspace, &statement)
                    .await
                    .map_err(|e| match std::error::Error::source(&e) {
                        Some(cause) => format!("{}: {cause}", e.code),
                        None => e.code.to_string(),
                    }),
                _ => execute(conn, &statement).await.map_err(said),
            }
        }
        .await;
        match done {
            Ok(()) => {
                summary.ready += 1;
                sqlx::query(
                    "UPDATE meta.structure_followup SET state = 'ready', attempts = attempts + 1, error = NULL, \
                            finished_at = now() WHERE id = $1",
                )
                .bind(id)
                .execute(&mut *conn)
                .await
                .map_err(internal)?;
            }
            Err(message) => {
                summary.failed += 1;
                tracing::warn!(followup = id, workspace, error = %message, "structure follow-up failed");
                sqlx::query(
                    "UPDATE meta.structure_followup SET state = 'failed', attempts = attempts + 1, error = $2, \
                            finished_at = now() WHERE id = $1",
                )
                .bind(id)
                .bind(&message)
                .execute(&mut *conn)
                .await
                .map_err(internal)?;
            }
        }
    }
    execute(conn, "RESET lock_timeout")
        .await
        .map_err(internal)?;
    Ok(summary)
}

/// The handler of the job `structure.followups`. A follow-up that fails is
/// not a failed job: its state says so, and an administrator retries it.
pub async fn job(job: Job, ctx: Context) -> Outcome {
    let Some(workspace) = job.workspace_id else {
        return Err(Failure::permanent(
            "a structure follow-up job needs a workspace",
        ));
    };
    let summary = run_pending(&ctx.db, workspace)
        .await
        .map_err(|e| Failure::retry(format!("{} ({:?})", e.code, std::error::Error::source(&e))))?;
    tracing::info!(
        workspace,
        ready = summary.ready,
        failed = summary.failed,
        "structure follow-ups run"
    );
    Ok(())
}

/// The follow-ups of a workspace that are not done, and those of the last
/// changes, newest first. Read through the request transaction: row-level
/// security shows them to members only.
pub async fn list(
    conn: &mut PgConnection,
    workspace: i64,
    limit: i64,
) -> Result<Vec<Followup>, Error> {
    let rows = sqlx::query(
        "SELECT id, migration_id, kind, statement, state, attempts, error FROM meta.structure_followup \
         WHERE workspace_id = $1 ORDER BY (state = 'ready'), migration_id DESC, position LIMIT $2",
    )
    .bind(workspace)
    .bind(limit)
    .fetch_all(conn)
    .await
    .map_err(internal)?;
    Ok(rows
        .iter()
        .map(|r| Followup {
            id: r.get("id"),
            migration_id: r.get("migration_id"),
            kind: r.get("kind"),
            statement: r.get("statement"),
            state: r.get("state"),
            attempts: r.get("attempts"),
            error: r.get("error"),
        })
        .collect())
}

/// Puts the failed follow-ups of a workspace back in line and starts the job
/// that runs them. For workspace administrators. Returns how many.
pub async fn retry_failed(db: &Db, who: &Principal, workspace: i64) -> Result<u64, Error> {
    let (mut tx, actor) = structure::begin(db, who).await?;
    structure::for_apps(&mut tx, &actor, workspace).await?;
    let again = sqlx::query(
        "UPDATE meta.structure_followup SET state = 'pending', error = NULL WHERE workspace_id = $1 AND state = 'failed'",
    )
    .bind(workspace)
    .execute(&mut *tx)
    .await
    .map_err(internal)?
    .rows_affected();
    let waiting: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM meta.structure_followup WHERE workspace_id = $1 AND state = 'pending')",
    )
    .bind(workspace)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if waiting {
        no50kyear_jobs::enqueue(
            &mut tx,
            &NewJob::new(
                Some(workspace),
                crate::engine::FOLLOWUP_JOB,
                serde_json::json!({}),
            ),
        )
        .await
        .map_err(internal)?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(again)
}
