// SPDX-License-Identifier: MIT OR Apache-2.0

//! The jobs of a workspace for its administrators: the list, one job, and
//! putting a job that gave up back in line.
//!
//! Reading goes through the request transaction (row-level security shows
//! a member the jobs of their workspaces). Retrying changes a job, which
//! only the owner role may; it asks the database who the caller is first.

use chrono::{DateTime, Utc};
use no50kyear_auth::Principal;
use no50kyear_catalog::Db;
use no50kyear_core::error::{Error, ErrorKind};
use sqlx::{PgConnection, Row};

/// A job as the list shows it.
#[derive(Debug, Clone)]
pub struct Listed {
    pub id: i64,
    pub kind: String,
    /// `queued`, `running`, `done`, `failed` (not to be tried again by
    /// itself) or `dead` (tried as often as allowed).
    pub state: String,
    pub attempts: i32,
    pub max_attempts: i32,
    pub run_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    /// Display name of the user the job runs for, if still a member.
    pub by_name: Option<String>,
}

fn internal(e: sqlx::Error) -> Error {
    Error::internal(e)
}

const COLUMNS: &str = "j.id, j.kind, j.state, j.attempts, j.max_attempts, j.run_at, j.created_at, j.finished_at, \
    j.last_error, (SELECT m.display_name FROM meta.workspace_members(j.workspace_id) m WHERE m.user_id = j.created_by) AS by_name";

fn listed(row: &sqlx::postgres::PgRow) -> Listed {
    Listed {
        id: row.get("id"),
        kind: row.get("kind"),
        state: row.get("state"),
        attempts: row.get("attempts"),
        max_attempts: row.get("max_attempts"),
        run_at: row.get("run_at"),
        created_at: row.get("created_at"),
        finished_at: row.get("finished_at"),
        last_error: row.get("last_error"),
        by_name: row.get("by_name"),
    }
}

/// What `last_error` of a job says when an administrator cancelled it.
pub const CANCELLED: &str = "cancelled";

/// The jobs of a workspace: those that need attention first (failed, dead,
/// running, queued), then the finished ones, newest first; with `state`,
/// only those in it.
pub async fn list(
    conn: &mut PgConnection,
    workspace: i64,
    state: Option<&str>,
    limit: i64,
) -> Result<Vec<Listed>, Error> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM meta.job j WHERE j.workspace_id = $1 AND ($3::text IS NULL OR j.state = $3) \
         ORDER BY (j.state = 'done'), j.id DESC LIMIT $2"
    )))
    .bind(workspace)
    .bind(limit.clamp(1, 500))
    .bind(state)
    .fetch_all(conn)
    .await
    .map_err(internal)?;
    Ok(rows.iter().map(listed).collect())
}

/// How many jobs of a workspace are in each state (the queue depth is
/// `queued`), as (state, count), in the order of [`STATES`].
pub async fn counts(conn: &mut PgConnection, workspace: i64) -> Result<Vec<(String, i64)>, Error> {
    let found: Vec<(String, i64)> = sqlx::query_as(
        "SELECT state, count(*) FROM meta.job WHERE workspace_id = $1 GROUP BY state",
    )
    .bind(workspace)
    .fetch_all(conn)
    .await
    .map_err(internal)?;
    Ok(STATES
        .iter()
        .map(|state| {
            let n = found
                .iter()
                .find(|(s, _)| s == state)
                .map_or(0, |(_, n)| *n);
            (state.to_string(), n)
        })
        .collect())
}

/// The states a job can be in.
pub const STATES: [&str; 5] = ["queued", "running", "failed", "dead", "done"];

/// One job of a workspace. `job.not_found` if the workspace has none with this id.
pub async fn get(conn: &mut PgConnection, workspace: i64, id: i64) -> Result<Listed, Error> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM meta.job j WHERE j.workspace_id = $1 AND j.id = $2"
    )))
    .bind(workspace)
    .bind(id)
    .fetch_optional(conn)
    .await
    .map_err(internal)?
    .as_ref()
    .map(listed)
    .ok_or_else(|| Error::new(ErrorKind::NotFound, "job.not_found"))
}

/// Takes a job that waits in the queue out of it: it is `dead` then, with
/// [`CANCELLED`] as its last error, and can be tried again like any job
/// that gave up. Written into the audit log. For administrators of the
/// workspace; `job.not_cancellable` for a job that is not queued (a running
/// one ends by itself).
pub async fn cancel(db: &Db, who: &Principal, workspace: i64, id: i64) -> Result<(), Error> {
    let mut tx = db.owner().begin().await.map_err(internal)?;
    who.bind(&mut tx).await?;
    let roles: Option<Vec<String>> = sqlx::query_scalar("SELECT meta.ctx_roles($1)")
        .bind(workspace)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    let not_found = || Error::new(ErrorKind::NotFound, "job.not_found");
    let roles = roles.ok_or_else(not_found)?;
    if !roles.iter().any(|r| r == "admin") {
        return Err(Error::new(ErrorKind::Forbidden, "job.forbidden"));
    }
    let state: Option<String> = sqlx::query_scalar(
        "SELECT state FROM meta.job WHERE id = $1 AND workspace_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(workspace)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    match state.as_deref() {
        None => return Err(not_found()),
        Some("queued") => {}
        Some(_) => return Err(Error::new(ErrorKind::Conflict, "job.not_cancellable")),
    }
    sqlx::query(
        "UPDATE meta.job SET state = 'dead', finished_at = now(), last_error = $2 WHERE id = $1",
    )
    .bind(id)
    .bind(CANCELLED)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    sqlx::query(
        "INSERT INTO meta.audit_log (actor, organization_id, workspace_id, action, detail) \
         SELECT meta.ctx_user(), w.organization_id, w.id, 'job.cancelled', jsonb_build_object('job', $2::bigint) \
         FROM meta.workspace w WHERE w.id = $1",
    )
    .bind(workspace)
    .bind(id)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)
}

/// Puts a job that failed or gave up back in line, with its attempts
/// counted from zero. For administrators of the workspace. `job.not_found`
/// for others and for a job of another workspace; `job.not_retryable` for a
/// job that is queued, running or done.
pub async fn retry(db: &Db, who: &Principal, workspace: i64, id: i64) -> Result<(), Error> {
    let mut tx = db.owner().begin().await.map_err(internal)?;
    who.bind(&mut tx).await?;
    let roles: Option<Vec<String>> = sqlx::query_scalar("SELECT meta.ctx_roles($1)")
        .bind(workspace)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    let not_found = || Error::new(ErrorKind::NotFound, "job.not_found");
    let roles = roles.ok_or_else(not_found)?;
    if !roles.iter().any(|r| r == "admin") {
        return Err(Error::new(ErrorKind::Forbidden, "job.forbidden"));
    }
    let state: Option<String> = sqlx::query_scalar(
        "SELECT state FROM meta.job WHERE id = $1 AND workspace_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(workspace)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    match state.as_deref() {
        None => return Err(not_found()),
        Some("failed") | Some("dead") => {}
        Some(_) => return Err(Error::new(ErrorKind::Conflict, "job.not_retryable")),
    }
    sqlx::query(
        "UPDATE meta.job SET state = 'queued', attempts = 0, run_at = now(), finished_at = NULL, \
                locked_by = NULL, locked_at = NULL WHERE id = $1",
    )
    .bind(id)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    // Wakes a worker that sleeps.
    sqlx::query("SELECT pg_notify($1, '')")
        .bind(crate::CHANNEL)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)
}
