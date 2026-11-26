// SPDX-License-Identifier: MIT OR Apache-2.0

//! The worker: claims jobs, runs their handlers, records the outcome.

use crate::{CHANNEL, Context, Failure, Job, Registry, backoff_seconds};
use no50kyear_catalog::Db;
use sqlx::Row;
use sqlx::postgres::PgListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{Semaphore, watch};

#[derive(Debug, Clone)]
pub struct Options {
    /// Jobs this worker runs at the same time.
    pub concurrency: usize,
    /// Jobs of one workspace that run at the same time, over all workers.
    pub per_workspace: i64,
    /// How long to sleep when nothing wakes the worker.
    pub poll: Duration,
    /// Time limit of one attempt; the handler is stopped after it.
    pub timeout: Duration,
    /// A running job claimed longer ago than this is taken over by another
    /// worker: its worker is assumed gone. Must be longer than `timeout`, so
    /// that a worker that is alive always reports before it is replaced.
    pub lease: Duration,
    /// First retry pause in seconds; doubled per attempt.
    pub backoff_base: f64,
    pub backoff_max: f64,
    /// On shutdown, how long running jobs get to finish.
    pub grace: Duration,
    /// A queued job of a kind this worker has no handler for is failed once it
    /// has been due for this long. Long enough for an update in which old and
    /// new workers run side by side.
    pub unknown_after: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            concurrency: 4,
            per_workspace: 2,
            poll: Duration::from_secs(5),
            timeout: Duration::from_secs(600),
            lease: Duration::from_secs(900),
            backoff_base: 10.0,
            backoff_max: 3600.0,
            grace: Duration::from_secs(30),
            unknown_after: Duration::from_secs(24 * 3600),
        }
    }
}

/// All claims of all workers go through one lock, so that the per-workspace
/// count is exact. A claim is one short statement.
const CLAIM_LOCK: i64 = 0x6e6f35306b5f6a62; // "no50k_jb"

static WORKERS: AtomicU64 = AtomicU64::new(0);

pub struct Worker {
    db: Db,
    registry: Registry,
    options: Options,
    name: String,
}

impl Worker {
    pub fn new(db: Db, registry: Registry, options: Options) -> Worker {
        assert!(
            options.lease > options.timeout,
            "the lease must be longer than the time limit of an attempt"
        );
        let n = WORKERS.fetch_add(1, Ordering::Relaxed);
        Worker {
            db,
            registry,
            options,
            name: format!("{}-{n}", std::process::id()),
        }
    }

    /// Takes the next job that is due and that this worker has a handler for,
    /// or a running job whose lease expired. None if there is nothing to do.
    pub async fn claim(&self) -> Result<Option<Job>, sqlx::Error> {
        let mut tx = self.db.owner().begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(CLAIM_LOCK)
            .execute(&mut *tx)
            .await?;
        let row = sqlx::query(
            "WITH busy AS ( \
               SELECT workspace_id, count(*) AS n FROM meta.job \
               WHERE state = 'running' AND locked_at > now() - $2::interval AND workspace_id IS NOT NULL \
               GROUP BY workspace_id), \
             next AS ( \
               SELECT j.id FROM meta.job j \
               WHERE ((j.state = 'queued' AND j.run_at <= now()) \
                      OR (j.state = 'running' AND j.locked_at <= now() - $2::interval)) \
                 AND j.kind = ANY ($1) \
                 AND (j.workspace_id IS NULL \
                      OR coalesce((SELECT n FROM busy b WHERE b.workspace_id = j.workspace_id), 0) < $3) \
               ORDER BY j.run_at, j.id LIMIT 1 FOR UPDATE SKIP LOCKED) \
             UPDATE meta.job j SET state = 'running', attempts = j.attempts + 1, locked_by = $4, locked_at = now() \
             FROM next WHERE j.id = next.id \
             RETURNING j.id, j.workspace_id, j.kind, j.payload, j.attempts, j.max_attempts, j.created_by",
        )
        .bind(self.registry.kinds())
        .bind(format!("{} seconds", self.options.lease.as_secs_f64()))
        .bind(self.options.per_workspace)
        .bind(&self.name)
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(row.as_ref().map(Job::from_row))
    }

    /// Fails queued jobs of kinds this worker does not know that have been due
    /// for longer than `unknown_after`; returns how many. Until then they wait:
    /// a worker of a newer release may know them.
    pub async fn fail_unknown(&self) -> Result<u64, sqlx::Error> {
        let failed = sqlx::query(
            "UPDATE meta.job SET state = 'failed', finished_at = now(),                last_error = 'no worker has a handler for kind ' || kind              WHERE state = 'queued' AND run_at <= now() - $2::interval AND kind <> ALL ($1)              RETURNING id, kind",
        )
        .bind(self.registry.kinds())
        .bind(format!("{} seconds", self.options.unknown_after.as_secs_f64()))
        .fetch_all(self.db.owner())
        .await?;
        for row in &failed {
            let (id, kind): (i64, String) = (row.get("id"), row.get("kind"));
            tracing::error!(job = id, kind = %kind, state = "failed", "job of an unknown kind given up");
        }
        Ok(failed.len() as u64)
    }

    /// A session of the job's user for one attempt, if the job has a user
    /// and a workspace. It outlives the time limit by a minute and no more.
    async fn session_for(&self, job: &Job) -> Result<Option<String>, sqlx::Error> {
        let (Some(user), Some(workspace)) = (job.created_by, job.workspace_id) else {
            return Ok(None);
        };
        let ttl = self.options.timeout + Duration::from_secs(60);
        no50kyear_auth::session::issue_job_session(self.db.auth(), user, workspace, ttl)
            .await
            .map(Some)
    }

    async fn run_handler(
        &self,
        handler: crate::Handler,
        job: &Job,
        session: Option<String>,
    ) -> crate::Outcome {
        let ctx = Context {
            db: self.db.clone(),
            session,
        };
        // Its own task: a panic in a handler must not take the worker down.
        let task = tokio::spawn(handler(job.clone(), ctx));
        let abort = task.abort_handle();
        match tokio::time::timeout(self.options.timeout, task).await {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(join)) if join.is_panic() => Err(Failure::Retry("the handler panicked".into())),
            Ok(Err(_)) => Err(Failure::Retry("the handler was cancelled".into())),
            Err(_) => {
                abort.abort();
                Err(Failure::Retry(format!(
                    "no result after {} s",
                    self.options.timeout.as_secs_f64()
                )))
            }
        }
    }

    /// Runs one claimed job and records what happened.
    pub async fn work(&self, job: Job) {
        let outcome = match self.registry.get(&job.kind) {
            None => Err(Failure::Permanent(format!(
                "no handler for kind {}",
                job.kind
            ))),
            Some(handler) => match self.session_for(&job).await {
                Err(e) => Err(Failure::Retry(format!(
                    "cannot open a session for the job: {e}"
                ))),
                Ok(session) => {
                    let outcome = self.run_handler(handler, &job, session.clone()).await;
                    // Whatever happened, the session ends with the attempt. If this
                    // fails it expires by itself a minute after the time limit.
                    if let Some(session) = &session
                        && let Err(e) =
                            no50kyear_auth::session::revoke(self.db.auth(), session).await
                    {
                        tracing::warn!(job = job.id, error = %e, "cannot end the session of a job");
                    }
                    outcome
                }
            },
        };
        if let Err(e) = self.record(&job, &outcome).await {
            // The job stays 'running' and is taken over when its lease expires.
            tracing::error!(job = job.id, error = %e, "cannot record the outcome of a job");
        }
    }

    async fn record(&self, job: &Job, outcome: &Result<(), Failure>) -> Result<(), sqlx::Error> {
        // Only the attempt that holds the job may finish it; after a takeover the late one writes nothing.
        let mine = format!(
            "id = $1 AND state = 'running' AND locked_by = $2 AND attempts = {}",
            job.attempt
        );
        let done = match outcome {
            Ok(()) => {
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "UPDATE meta.job SET state = 'done', finished_at = now(), locked_by = NULL, locked_at = NULL, \
                     last_error = NULL WHERE {mine}"
                )))
                .bind(job.id)
                .bind(&self.name)
                .execute(self.db.owner())
                .await?
            }
            Err(Failure::Retry(message)) if job.attempt < job.max_attempts => {
                let pause = backoff_seconds(job.attempt, job.id, self.options.backoff_base, self.options.backoff_max);
                tracing::warn!(job = job.id, kind = %job.kind, attempt = job.attempt, error = %message, "job failed, will retry");
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "UPDATE meta.job SET state = 'queued', run_at = now() + make_interval(secs => $3), \
                     locked_by = NULL, locked_at = NULL, last_error = $4 WHERE {mine}"
                )))
                .bind(job.id)
                .bind(&self.name)
                .bind(pause)
                .bind(message)
                .execute(self.db.owner())
                .await?
            }
            Err(failure) => {
                let (state, message) = match failure {
                    Failure::Retry(m) => ("dead", m),
                    Failure::Permanent(m) => ("failed", m),
                };
                tracing::error!(job = job.id, kind = %job.kind, attempt = job.attempt, state, error = %message, "job given up");
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "UPDATE meta.job SET state = $3, finished_at = now(), locked_by = NULL, locked_at = NULL, \
                     last_error = $4 WHERE {mine}"
                )))
                .bind(job.id)
                .bind(&self.name)
                .bind(state)
                .bind(message)
                .execute(self.db.owner())
                .await?
            }
        };
        if done.rows_affected() == 0 {
            tracing::warn!(
                job = job.id,
                "the job was taken over by another worker; outcome not recorded"
            );
        }
        Ok(())
    }

    /// Runs until `stop` becomes true, then lets running jobs finish for the grace period.
    pub async fn run(self, mut stop: watch::Receiver<bool>) -> Result<(), sqlx::Error> {
        let mut listener = PgListener::connect_with(&self.db.app).await?;
        listener.listen(CHANNEL).await?;
        let worker = Arc::new(self);
        let slots = Arc::new(Semaphore::new(worker.options.concurrency));
        tracing::info!(worker = %worker.name, kinds = ?worker.registry.kinds(), "worker started");

        // Jobs of unknown kinds are looked for at the start and then now and again.
        let look_every = worker.options.poll * 12;
        let mut looked: Option<Instant> = None;
        while !*stop.borrow() {
            if looked.is_none_or(|at| at.elapsed() >= look_every) {
                looked = Some(Instant::now());
                if let Err(e) = worker.fail_unknown().await {
                    tracing::warn!(error = %e, "cannot look for jobs of unknown kinds");
                }
            }
            // Claim while there is a free slot and something to do.
            loop {
                let Ok(slot) = slots.clone().try_acquire_owned() else {
                    break;
                };
                match worker.claim().await {
                    Ok(Some(job)) => {
                        let w = worker.clone();
                        tokio::spawn(async move {
                            w.work(job).await;
                            drop(slot);
                        });
                    }
                    Ok(None) => break,
                    Err(e) => {
                        tracing::warn!(error = %e, "cannot claim a job");
                        break;
                    }
                }
            }
            // Sleep until something may have changed.
            let sleep = worker.next_wait().await;
            tokio::select! {
                _ = stop.changed() => {}
                _ = tokio::time::sleep(sleep) => {}
                _ = slots.clone().acquire_owned(), if slots.available_permits() == 0 => {}
                received = listener.try_recv() => {
                    if let Err(e) = received {
                        tracing::warn!(error = %e, "job listener");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            }
        }

        let all = worker.options.concurrency as u32;
        if tokio::time::timeout(worker.options.grace, slots.acquire_many(all))
            .await
            .is_err()
        {
            tracing::warn!(
                "jobs still running after the grace period; they are taken over when their lease expires"
            );
        }
        tracing::info!(worker = %worker.name, "worker stopped");
        Ok(())
    }

    /// Until the next queued job is due, at most the poll interval.
    async fn next_wait(&self) -> Duration {
        let due: Result<Option<f64>, _> = sqlx::query_scalar(
            "SELECT extract(epoch FROM min(run_at) - now())::float8 FROM meta.job \
             WHERE state = 'queued' AND run_at > now() AND kind = ANY ($1)",
        )
        .bind(self.registry.kinds())
        .fetch_one(self.db.owner())
        .await;
        match due {
            Ok(Some(seconds)) => Duration::from_secs_f64(seconds.max(0.01)).min(self.options.poll),
            _ => self.options.poll,
        }
    }
}
