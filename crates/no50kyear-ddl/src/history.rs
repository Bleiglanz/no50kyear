// SPDX-License-Identifier: MIT OR Apache-2.0

//! Upkeep of the history tables: the partition of the coming month.
//!
//! A workspace's history is partitioned by month. The partition of the
//! current month is made with the workspace, or by the history trigger when
//! a workspace is written to again after a pause. This job makes the next
//! month's ahead of time for the workspaces in use (those that have this
//! month's), so that the first write of a month does not pay for it
//! (ADR 1 §9: not ahead for every workspace).

use no50kyear_catalog::Db;
use no50kyear_core::error::Error;
use no50kyear_jobs::{Context, Failure, Job, Outcome};
use sqlx::PgPool;

/// The job that makes next month's history partitions.
pub const PARTITIONS_JOB: &str = "history.partitions";

/// Makes next month's partition for every active workspace that has this
/// month's. Returns how many workspaces that were.
pub async fn make_next_partitions(db: &Db) -> Result<u64, Error> {
    let schemas: Vec<String> = sqlx::query_scalar(
        "SELECT w.schema_name FROM meta.workspace w \
         WHERE w.state = 'active' AND w.schema_name ~ '^ws_[0-9]+$' \
           AND to_regclass(format('%I.%I', w.schema_name, 'history_' || to_char(now(), 'YYYY_MM'))) IS NOT NULL \
         ORDER BY w.id",
    )
    .fetch_all(db.owner())
    .await
    .map_err(Error::internal)?;
    for schema in &schemas {
        sqlx::query("SELECT meta.ensure_history_partition($1, (now() + interval '1 month')::date)")
            .bind(schema)
            .execute(db.owner())
            .await
            .map_err(Error::internal)?;
    }
    Ok(schemas.len() as u64)
}

/// The handler of the job `history.partitions`. Safe to run any number of times.
pub async fn job(_job: Job, ctx: Context) -> Outcome {
    let done = make_next_partitions(&ctx.db)
        .await
        .map_err(|e| Failure::retry(format!("{} ({:?})", e.code, std::error::Error::source(&e))))?;
    tracing::info!(workspaces = done, "history partitions for next month made");
    Ok(())
}

/// Makes sure the job runs once a night. An administrator may change or
/// disable the entry; an existing one is left alone.
pub async fn ensure_schedule(owner: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO meta.job_schedule (workspace_id, kind, cron, time_zone) VALUES (NULL, $1, '23 2 * * *', 'UTC') \
         ON CONFLICT (kind) WHERE workspace_id IS NULL DO NOTHING",
    )
    .bind(PARTITIONS_JOB)
    .execute(owner)
    .await?;
    Ok(())
}
