// SPDX-License-Identifier: MIT OR Apache-2.0

//! Maintenance jobs every installation runs, and their default schedules.

use crate::{Context, Failure, Job, Outcome, Registry};
use sqlx::PgPool;

/// Deletes jobs that finished more than `days` ago (payload `{"days": n}`, default 30).
pub const PURGE_JOBS: &str = "jobs.purge";
/// Deletes sessions that expired more than a day ago.
pub const PURGE_SESSIONS: &str = "sessions.purge";
/// Deletes the log of automations (plan 6.1c, step6-goal.md Q9): runs that
/// were done after 30 days, refused and failed ones after 90.
pub const PURGE_AUTOMATION_RUNS: &str = "automations.purge_runs";

async fn purge_jobs(job: Job, ctx: Context) -> Outcome {
    let days = job
        .payload
        .get("days")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(30);
    if !(1..=3650).contains(&days) {
        return Err(Failure::permanent(format!(
            "days must be between 1 and 3650, not {days}"
        )));
    }
    let removed = sqlx::query(
        "DELETE FROM meta.job WHERE state IN ('done', 'failed', 'dead') AND finished_at < now() - make_interval(days => $1)",
    )
    .bind(days as i32)
    .execute(ctx.db.owner())
    .await
    .map_err(Failure::retry)?;
    tracing::info!(
        removed = removed.rows_affected(),
        days,
        "finished jobs purged"
    );
    Ok(())
}

async fn purge_sessions(_job: Job, ctx: Context) -> Outcome {
    let removed = sqlx::query(
        "DELETE FROM meta.session WHERE least(expires_at, absolute_expires_at) < now() - interval '1 day'",
    )
    .execute(ctx.db.owner())
    .await
    .map_err(Failure::retry)?;
    tracing::info!(removed = removed.rows_affected(), "expired sessions purged");
    Ok(())
}

async fn purge_automation_runs(_job: Job, ctx: Context) -> Outcome {
    let removed = sqlx::query(
        "DELETE FROM meta.automation_run WHERE ran_at < now() - interval '90 days' \
            OR (outcome = 'done' AND ran_at < now() - interval '30 days')",
    )
    .execute(ctx.db.owner())
    .await
    .map_err(Failure::retry)?;
    tracing::info!(
        removed = removed.rows_affected(),
        "runs of automations purged"
    );
    Ok(())
}

/// The handlers of the built-in kinds.
pub fn registry() -> Registry {
    Registry::new()
        .register(PURGE_JOBS, purge_jobs)
        .register(PURGE_SESSIONS, purge_sessions)
        .register(PURGE_AUTOMATION_RUNS, purge_automation_runs)
}

/// Makes sure the built-in schedules exist: the purges once a night. An
/// administrator may change or disable them; existing entries are left alone.
pub async fn ensure_schedules(owner: &PgPool) -> Result<(), sqlx::Error> {
    for (kind, cron) in [
        (PURGE_JOBS, "17 3 * * *"),
        (PURGE_SESSIONS, "47 3 * * *"),
        (PURGE_AUTOMATION_RUNS, "37 3 * * *"),
    ] {
        sqlx::query(
            "INSERT INTO meta.job_schedule (workspace_id, kind, cron, time_zone) VALUES (NULL, $1, $2, 'UTC') \
             ON CONFLICT (kind) WHERE workspace_id IS NULL DO NOTHING",
        )
        .bind(kind)
        .bind(cron)
        .execute(owner)
        .await?;
    }
    Ok(())
}
