// SPDX-License-Identifier: MIT OR Apache-2.0

//! The job queue: a transactional outbox in `meta.job`.
//!
//! A job is enqueued in the transaction that makes it necessary, so it exists
//! exactly if that transaction commits. Workers claim jobs as `no50kyear_owner`
//! with `FOR UPDATE SKIP LOCKED`, are woken by `NOTIFY`, retry with backoff
//! and give up after the last attempt.
//!
//! States: `queued` (waiting, also between retries) → `running` → `done`;
//! `failed` if the handler says a retry is pointless; `dead` when the
//! attempts are used up.

pub mod admin;
pub mod builtin;
pub mod mail;
pub mod schedule;
pub mod worker;

use serde_json::Value;
use sqlx::{PgConnection, Row};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

pub use worker::{Options, Worker};

/// Workers listen here. The payload is empty: a notification only says "look again".
pub const CHANNEL: &str = "no50kyear_job";

/// A job to put into the queue.
#[derive(Debug, Clone)]
pub struct NewJob {
    /// None: an instance job. Only the owner role may enqueue those.
    pub workspace_id: Option<i64>,
    pub kind: String,
    pub payload: Value,
    /// Two jobs of the same workspace and kind with the same key are one job.
    pub idempotency_key: Option<String>,
    /// Not before this many seconds from now.
    pub delay_seconds: i64,
    pub max_attempts: i32,
}

impl NewJob {
    pub fn new(workspace_id: Option<i64>, kind: impl Into<String>, payload: Value) -> NewJob {
        NewJob {
            workspace_id,
            kind: kind.into(),
            payload,
            idempotency_key: None,
            delay_seconds: 0,
            max_attempts: 5,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> NewJob {
        self.idempotency_key = Some(key.into());
        self
    }

    pub fn delay(mut self, seconds: i64) -> NewJob {
        self.delay_seconds = seconds;
        self
    }

    pub fn attempts(mut self, max: i32) -> NewJob {
        self.max_attempts = max;
        self
    }
}

/// Puts a job into the queue on the caller's connection, normally inside the
/// caller's transaction. Returns the job id; for an idempotency key that is
/// already known, the id of the existing job.
///
/// As `no50kyear_app` the policies of `meta.job` apply: the workspace must be one
/// of the session's, and the job is created in the session user's name.
/// Workers are notified when the transaction commits.
pub async fn enqueue(conn: &mut PgConnection, job: &NewJob) -> Result<i64, sqlx::Error> {
    let inserted: Option<i64> = sqlx::query_scalar(
        "INSERT INTO meta.job (workspace_id, kind, payload, idempotency_key, run_at, max_attempts, created_by) \
         VALUES ($1, $2, $3, $4, now() + make_interval(secs => $5), $6, meta.ctx_user()) \
         ON CONFLICT (workspace_id, kind, idempotency_key) WHERE idempotency_key IS NOT NULL DO NOTHING \
         RETURNING id",
    )
    .bind(job.workspace_id)
    .bind(&job.kind)
    .bind(&job.payload)
    .bind(&job.idempotency_key)
    .bind(job.delay_seconds as f64)
    .bind(job.max_attempts)
    .fetch_optional(&mut *conn)
    .await?;
    let id = match inserted {
        Some(id) => id,
        None => {
            sqlx::query_scalar(
                "SELECT id FROM meta.job WHERE workspace_id IS NOT DISTINCT FROM $1 AND kind = $2 AND idempotency_key = $3",
            )
            .bind(job.workspace_id)
            .bind(&job.kind)
            .bind(&job.idempotency_key)
            .fetch_one(&mut *conn)
            .await?
        }
    };
    sqlx::query("SELECT pg_notify($1, '')")
        .bind(CHANNEL)
        .execute(&mut *conn)
        .await?;
    Ok(id)
}

/// A claimed job as its handler sees it.
#[derive(Debug, Clone)]
pub struct Job {
    pub id: i64,
    pub workspace_id: Option<i64>,
    pub kind: String,
    pub payload: Value,
    /// 1 on the first run.
    pub attempt: i32,
    pub max_attempts: i32,
    /// The user the job runs for.
    pub created_by: Option<uuid::Uuid>,
}

impl Job {
    pub(crate) fn from_row(row: &sqlx::postgres::PgRow) -> Job {
        Job {
            id: row.get("id"),
            workspace_id: row.get("workspace_id"),
            kind: row.get("kind"),
            payload: row.get("payload"),
            attempt: row.get("attempts"),
            max_attempts: row.get("max_attempts"),
            created_by: row.get("created_by"),
        }
    }
}

/// Why a handler did not finish its job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// Worth another attempt after a pause (an outage, a lock timeout).
    Retry(String),
    /// Another attempt would fail the same way (bad payload, missing object).
    Permanent(String),
}

impl Failure {
    pub fn retry(e: impl std::fmt::Display) -> Failure {
        Failure::Retry(e.to_string())
    }

    pub fn permanent(e: impl std::fmt::Display) -> Failure {
        Failure::Permanent(e.to_string())
    }
}

/// What a handler gets besides the job.
#[derive(Clone)]
pub struct Context {
    /// Maintenance jobs use `db.owner()`. Jobs that work on records use [`Context::begin`].
    pub db: no50kyear_catalog::Db,
    pub(crate) session: Option<String>,
}

impl Context {
    /// Opens a transaction as the user the job runs for, on the pool of
    /// `no50kyear_app`: the same policies apply as in that user's requests, in
    /// the job's workspace only (ADR 2 §1). The session lasts for this attempt.
    ///
    /// Fails for a job without a workspace or without a user.
    pub async fn begin(&self) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, Failure> {
        let Some(session) = &self.session else {
            return Err(Failure::permanent(
                "this job has no workspace or no user to run as",
            ));
        };
        no50kyear_catalog::db::begin_session(&self.db.app, session)
            .await
            .map_err(Failure::retry)
    }
}

pub type Outcome = Result<(), Failure>;
type BoxFuture = Pin<Box<dyn Future<Output = Outcome> + Send>>;

/// The code for one kind of job. Handlers must tolerate running twice: a job
/// whose worker dies after the work and before the bookkeeping runs again.
pub type Handler = Arc<dyn Fn(Job, Context) -> BoxFuture + Send + Sync>;

/// Kinds of jobs this process can run.
#[derive(Clone, Default)]
pub struct Registry {
    handlers: std::collections::HashMap<String, Handler>,
}

impl Registry {
    pub fn new() -> Registry {
        Registry::default()
    }

    pub fn register<F, Fut>(mut self, kind: &str, handler: F) -> Registry
    where
        F: Fn(Job, Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Outcome> + Send + 'static,
    {
        self.handlers.insert(
            kind.to_string(),
            Arc::new(move |job, ctx| Box::pin(handler(job, ctx))),
        );
        self
    }

    pub fn kinds(&self) -> Vec<String> {
        let mut kinds: Vec<String> = self.handlers.keys().cloned().collect();
        kinds.sort();
        kinds
    }

    pub(crate) fn get(&self, kind: &str) -> Option<Handler> {
        self.handlers.get(kind).cloned()
    }
}

/// Pause before attempt `attempt + 1`: `base`, doubled per failed attempt, at
/// most `max`, plus up to a quarter of jitter derived from the job id so that
/// jobs that failed together do not come back together.
pub fn backoff_seconds(attempt: i32, job_id: i64, base: f64, max: f64) -> f64 {
    let doubled = base * 2f64.powi((attempt - 1).clamp(0, 30));
    let pause = doubled.min(max);
    let jitter = (job_id.rem_euclid(1000) as f64 / 1000.0) * 0.25 * pause;
    pause + jitter
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_up_to_the_limit() {
        let b = |attempt| backoff_seconds(attempt, 0, 10.0, 3600.0);
        assert_eq!([b(1), b(2), b(3), b(4)], [10.0, 20.0, 40.0, 80.0]);
        assert_eq!(b(20), 3600.0);
        assert_eq!(b(1000), 3600.0);
        assert_eq!(b(0), 10.0);
    }

    #[test]
    fn jitter_adds_at_most_a_quarter_and_depends_on_the_job() {
        let low = backoff_seconds(1, 0, 10.0, 3600.0);
        let high = backoff_seconds(1, 999, 10.0, 3600.0);
        assert!(low == 10.0 && high > 12.4 && high < 12.5, "{low} {high}");
        assert_ne!(
            backoff_seconds(3, 17, 10.0, 3600.0),
            backoff_seconds(3, 18, 10.0, 3600.0)
        );
    }
}
