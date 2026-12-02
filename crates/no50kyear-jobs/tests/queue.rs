// SPDX-License-Identifier: MIT OR Apache-2.0

//! The job queue against PostgreSQL.

use no50kyear_catalog::db::begin_session;
use no50kyear_catalog::testing::{TestDb, who};
use no50kyear_jobs::{
    Context, Failure, Job, NewJob, Options, Registry, Worker, builtin, enqueue, schedule,
};
use serde_json::json;
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;

async fn inventory() -> TestDb {
    TestDb::migrated().await.with_inventory().await
}

fn fast() -> Options {
    Options {
        concurrency: 4,
        per_workspace: 4,
        poll: Duration::from_millis(50),
        timeout: Duration::from_secs(20),
        lease: Duration::from_secs(30),
        backoff_base: 0.02,
        backoff_max: 0.1,
        grace: Duration::from_secs(5),
        unknown_after: Duration::from_secs(24 * 3600),
    }
}

/// state, attempts, last_error of a job, read as the owner.
async fn job(t: &TestDb, id: i64) -> (String, i32, Option<String>) {
    sqlx::query_as("SELECT state, attempts, last_error FROM meta.job WHERE id = $1")
        .bind(id)
        .fetch_one(t.db.owner())
        .await
        .unwrap()
}

async fn count(t: &TestDb, state: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM meta.job WHERE state = $1")
        .bind(state)
        .fetch_one(t.db.owner())
        .await
        .unwrap()
}

async fn enqueue_as(t: &TestDb, token: &str, job: NewJob) -> Result<i64, sqlx::Error> {
    let mut tx = begin_session(&t.db.app, token).await?;
    let id = enqueue(&mut tx, &job).await?;
    tx.commit().await?;
    Ok(id)
}

/// Runs workers until `done` holds or the time is up, then stops them.
async fn run_until<F, Fut>(workers: Vec<Worker>, limit: Duration, done: F)
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let (stop, stopped) = watch::channel(false);
    let handles: Vec<_> = workers
        .into_iter()
        .map(|w| tokio::spawn(w.run(stopped.clone())))
        .collect();
    let start = Instant::now();
    while !done().await && start.elapsed() < limit {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    stop.send(true).unwrap();
    for h in handles {
        h.await.unwrap().unwrap();
    }
}

// ---------------------------------------------------------------- enqueue

#[tokio::test]
async fn a_job_exists_exactly_if_its_transaction_commits() {
    let t = inventory().await;
    let mut tx = begin_session(&t.db.app, who::ALICE).await.unwrap();
    enqueue(
        &mut tx,
        &NewJob::new(Some(1), "export", json!({"view": "all"})),
    )
    .await
    .unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(count(&t, "queued").await, 0);

    let id = enqueue_as(
        &t,
        who::ALICE,
        NewJob::new(Some(1), "export", json!({"view": "all"})),
    )
    .await
    .unwrap();
    let (kind, payload, by): (String, serde_json::Value, uuid::Uuid) =
        sqlx::query_as("SELECT kind, payload, created_by FROM meta.job WHERE id = $1")
            .bind(id)
            .fetch_one(t.db.owner())
            .await
            .unwrap();
    assert_eq!((kind.as_str(), &payload["view"]), ("export", &json!("all")));
    assert_eq!(
        by.to_string(),
        "00000000-0000-7000-8000-00000000000a",
        "the job runs in the name of the session's user"
    );
}

#[tokio::test]
async fn nobody_enqueues_outside_their_workspaces() {
    let t = inventory().await;
    for (token, ws) in [
        (who::ALICE, 3),
        (who::CAROL, 1),
        (who::DAVE, 1),
        (who::EXPIRED, 1),
        ("guess", 1),
        ("", 1),
        (who::KEY, 2),
    ] {
        let err = enqueue_as(&t, token, NewJob::new(Some(ws), "export", json!({})))
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("row-level security"),
            "{token} → workspace {ws}: {err}"
        );
    }
    // Instance jobs are the owner's business.
    let err = enqueue_as(
        &t,
        who::ALICE,
        NewJob::new(None, builtin::PURGE_JOBS, json!({})),
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("row-level security"), "{err}");
    assert_eq!(count(&t, "queued").await, 0);
    // A member, also one with the smallest role and an API key in its workspace, may.
    enqueue_as(&t, who::BOB, NewJob::new(Some(1), "export", json!({})))
        .await
        .unwrap();
    enqueue_as(&t, who::KEY, NewJob::new(Some(1), "export", json!({})))
        .await
        .unwrap();
    assert_eq!(count(&t, "queued").await, 2);
}

#[tokio::test]
async fn members_see_the_jobs_of_their_workspaces_only_and_cannot_change_them() {
    let t = inventory().await;
    let id = enqueue_as(&t, who::ALICE, NewJob::new(Some(1), "export", json!({})))
        .await
        .unwrap();
    let seen = |token: &'static str| {
        let pool = t.db.app.clone();
        async move {
            let mut tx = begin_session(&pool, token).await.unwrap();
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM meta.job")
                .fetch_one(&mut *tx)
                .await
                .unwrap()
        }
    };
    assert_eq!(
        (
            seen(who::ALICE).await,
            seen(who::BOB).await,
            seen(who::CAROL).await,
            seen("").await
        ),
        (1, 1, 0, 0)
    );
    let mut tx = begin_session(&t.db.app, who::ALICE).await.unwrap();
    let err = sqlx::query("UPDATE meta.job SET state = 'done' WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("permission denied"), "{err}");
}

#[tokio::test]
async fn the_same_idempotency_key_is_the_same_job() {
    let t = inventory().await;
    let new = || NewJob::new(Some(1), "export", json!({})).key("order-17");
    let first = enqueue_as(&t, who::ALICE, new()).await.unwrap();
    assert_eq!(enqueue_as(&t, who::BOB, new()).await.unwrap(), first);
    assert_eq!(count(&t, "queued").await, 1);
    // Another kind with the same key is another job; so is one without a key.
    assert_ne!(
        enqueue_as(
            &t,
            who::ALICE,
            NewJob::new(Some(1), "import", json!({})).key("order-17")
        )
        .await
        .unwrap(),
        first
    );
    assert_ne!(
        enqueue_as(&t, who::ALICE, NewJob::new(Some(1), "export", json!({})))
            .await
            .unwrap(),
        first
    );
    assert_eq!(count(&t, "queued").await, 3);
}

// ---------------------------------------------------------------- worker

#[tokio::test]
async fn several_workers_run_every_job_exactly_once() {
    let t = inventory().await;
    let runs: Arc<Mutex<HashMap<i64, usize>>> = Arc::default();
    let seen = runs.clone();
    let registry = Registry::new().register("count", move |job: Job, _ctx: Context| {
        let seen = seen.clone();
        async move {
            *seen.lock().unwrap().entry(job.id).or_default() += 1;
            Ok(())
        }
    });
    let mut tx = begin_session(&t.db.app, who::ALICE).await.unwrap();
    for n in 0..200 {
        enqueue(
            &mut tx,
            &NewJob::new(Some(1 + n % 2), "count", json!({"n": n})),
        )
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();

    let workers = (0..4)
        .map(|_| Worker::new(t.db.clone(), registry.clone(), fast()))
        .collect();
    run_until(workers, Duration::from_secs(30), || async {
        count(&t, "done").await == 200
    })
    .await;

    let runs = runs.lock().unwrap().clone();
    assert_eq!(runs.len(), 200, "every job ran");
    assert!(runs.values().all(|n| *n == 1), "no job ran twice");
    assert_eq!(count(&t, "done").await, 200);
    let leftovers: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM meta.job WHERE locked_by IS NOT NULL OR finished_at IS NULL",
    )
    .fetch_one(t.db.owner())
    .await
    .unwrap();
    assert_eq!(leftovers, 0);
}

#[tokio::test]
async fn a_failing_job_is_retried_with_a_pause_and_then_succeeds() {
    let t = inventory().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    let registry = Registry::new().register("flaky", move |job: Job, _ctx: Context| {
        let c = c.clone();
        async move {
            c.fetch_add(1, Ordering::SeqCst);
            if job.attempt < 3 {
                Err(Failure::retry("the mail server did not answer"))
            } else {
                Ok(())
            }
        }
    });
    let id = enqueue_as(&t, who::ALICE, NewJob::new(Some(1), "flaky", json!({})))
        .await
        .unwrap();
    let worker = Worker::new(
        t.db.clone(),
        registry.clone(),
        Options {
            backoff_base: 0.3,
            backoff_max: 0.4,
            ..fast()
        },
    );

    // First attempt by hand, to look at the state between attempts.
    let claimed = worker.claim().await.unwrap().unwrap();
    assert_eq!((claimed.id, claimed.attempt), (id, 1));
    worker.work(claimed).await;
    let (state, attempts, error) = job(&t, id).await;
    assert_eq!(
        (state.as_str(), attempts, error.as_deref()),
        ("queued", 1, Some("the mail server did not answer"))
    );
    // The retry is put off by the backoff, measured from when the job was claimed.
    let pause: f64 = sqlx::query_scalar(
        "SELECT extract(epoch FROM run_at - created_at)::float8 FROM meta.job WHERE id = $1",
    )
    .bind(id)
    .fetch_one(t.db.owner())
    .await
    .unwrap();
    assert!(pause >= 0.3, "the retry waits for the backoff: {pause}");

    run_until(vec![worker], Duration::from_secs(10), || async {
        count(&t, "done").await == 1
    })
    .await;
    assert_eq!(job(&t, id).await, ("done".to_string(), 3, None));
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn after_the_last_attempt_a_job_is_dead_and_a_permanent_failure_is_not_retried() {
    let t = inventory().await;
    let registry = Registry::new()
        .register("always", |_job: Job, _ctx: Context| async {
            Err(Failure::retry("still down"))
        })
        .register("pointless", |_job: Job, _ctx: Context| async {
            Err(Failure::permanent("the view does not exist"))
        })
        .register("panics", |_job: Job, _ctx: Context| async {
            panic!("a defect in the handler")
        });
    let dead = enqueue_as(
        &t,
        who::ALICE,
        NewJob::new(Some(1), "always", json!({})).attempts(3),
    )
    .await
    .unwrap();
    let failed = enqueue_as(&t, who::ALICE, NewJob::new(Some(1), "pointless", json!({})))
        .await
        .unwrap();
    let panicked = enqueue_as(
        &t,
        who::ALICE,
        NewJob::new(Some(1), "panics", json!({})).attempts(2),
    )
    .await
    .unwrap();
    // A kind no worker knows stays queued instead of being failed by a worker of an older release.
    let unknown = enqueue_as(
        &t,
        who::ALICE,
        NewJob::new(Some(1), "from_the_future", json!({})),
    )
    .await
    .unwrap();

    let worker = Worker::new(t.db.clone(), registry, fast());
    run_until(vec![worker], Duration::from_secs(10), || async {
        count(&t, "dead").await == 2 && count(&t, "failed").await == 1
    })
    .await;

    assert_eq!(
        job(&t, dead).await,
        ("dead".to_string(), 3, Some("still down".to_string()))
    );
    assert_eq!(
        job(&t, failed).await,
        (
            "failed".to_string(),
            1,
            Some("the view does not exist".to_string())
        )
    );
    assert_eq!(
        job(&t, panicked).await,
        (
            "dead".to_string(),
            2,
            Some("the handler panicked".to_string())
        )
    );
    assert_eq!(job(&t, unknown).await.0, "queued");
}

#[tokio::test]
async fn one_workspace_cannot_take_all_workers() {
    let t = inventory().await;
    let running: Arc<Mutex<HashMap<i64, i64>>> = Arc::default();
    let peak: Arc<Mutex<HashMap<i64, i64>>> = Arc::default();
    let total_peak = Arc::new(AtomicI64::new(0));
    let (r, p, tp) = (running.clone(), peak.clone(), total_peak.clone());
    let registry = Registry::new().register("slow", move |job: Job, _ctx: Context| {
        let (r, p, tp) = (r.clone(), p.clone(), tp.clone());
        async move {
            let ws = job.workspace_id.unwrap();
            {
                let mut r = r.lock().unwrap();
                *r.entry(ws).or_default() += 1;
                let now = r[&ws];
                let mut p = p.lock().unwrap();
                let e = p.entry(ws).or_default();
                *e = (*e).max(now);
                tp.fetch_max(r.values().sum(), Ordering::SeqCst);
            }
            // A job stays until a second one of its workspace has run beside
            // it and three have run at once (or 3 s are over): on a busy
            // machine jobs of 40 ms need not overlap, and what the test asks
            // would be chance. A limit that kept them apart still fails it.
            let started = std::time::Instant::now();
            while (p.lock().unwrap()[&ws] < 2 || tp.load(Ordering::SeqCst) < 3)
                && started.elapsed() < Duration::from_secs(3)
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
            *r.lock().unwrap().get_mut(&ws).unwrap() -= 1;
            Ok(())
        }
    });
    let mut tx = begin_session(&t.db.app, who::ALICE).await.unwrap();
    for _ in 0..12 {
        enqueue(&mut tx, &NewJob::new(Some(1), "slow", json!({})))
            .await
            .unwrap();
    }
    for _ in 0..4 {
        enqueue(&mut tx, &NewJob::new(Some(2), "slow", json!({})))
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();

    let options = Options {
        concurrency: 3,
        per_workspace: 2,
        ..fast()
    };
    let workers = (0..2)
        .map(|_| Worker::new(t.db.clone(), registry.clone(), options.clone()))
        .collect();
    run_until(workers, Duration::from_secs(30), || async {
        count(&t, "done").await == 16
    })
    .await;

    assert_eq!(count(&t, "done").await, 16);
    let peak = peak.lock().unwrap();
    assert_eq!(
        peak[&1], 2,
        "workspace 1 reaches its limit of 2 and never exceeds it: {peak:?}"
    );
    assert!(peak[&2] <= 2, "{peak:?}");
    assert!(
        total_peak.load(Ordering::SeqCst) >= 3,
        "the other workspace runs beside it"
    );
}

#[tokio::test]
async fn a_job_whose_worker_went_away_is_taken_over_and_the_late_worker_writes_nothing() {
    let t = inventory().await;
    let registry = Registry::new().register("work", |_job: Job, _ctx: Context| async { Ok(()) });
    let id = enqueue_as(&t, who::ALICE, NewJob::new(Some(1), "work", json!({})))
        .await
        .unwrap();

    let lost = Worker::new(t.db.clone(), registry.clone(), fast());
    let stale = lost.claim().await.unwrap().unwrap();
    // The first worker stalls. Its lease runs out.
    sqlx::query("UPDATE meta.job SET locked_at = now() - interval '31 seconds' WHERE id = $1")
        .bind(id)
        .execute(t.db.owner())
        .await
        .unwrap();

    let other = Worker::new(t.db.clone(), registry.clone(), fast());
    let taken = other
        .claim()
        .await
        .unwrap()
        .expect("the expired job is claimable");
    assert_eq!((taken.id, taken.attempt), (id, 2));

    // The stalled worker wakes up and reports success: too late, nothing is written.
    lost.work(stale).await;
    assert_eq!(job(&t, id).await.0, "running");
    other.work(taken).await;
    assert_eq!(job(&t, id).await, ("done".to_string(), 2, None));
}

#[tokio::test]
async fn an_outcome_is_recorded_only_for_the_attempt_that_holds_the_job() {
    let t = inventory().await;
    let registry = Registry::new().register("work", |_job: Job, _ctx: Context| async {
        Err(Failure::retry("first attempt failed late"))
    });
    let id = enqueue_as(&t, who::ALICE, NewJob::new(Some(1), "work", json!({})))
        .await
        .unwrap();
    // The same worker claims the job, loses it to its own next claim after the lease, and then reports the first attempt.
    let worker = Worker::new(t.db.clone(), registry, fast());
    let first = worker.claim().await.unwrap().unwrap();
    sqlx::query("UPDATE meta.job SET locked_at = now() - interval '31 seconds' WHERE id = $1")
        .bind(id)
        .execute(t.db.owner())
        .await
        .unwrap();
    let second = worker.claim().await.unwrap().unwrap();
    assert_eq!((first.attempt, second.attempt), (1, 2));
    worker.work(first).await;
    assert_eq!(
        job(&t, id).await,
        ("running".to_string(), 2, None),
        "the late report of attempt 1 must not touch attempt 2"
    );
}

#[test]
#[should_panic(expected = "the lease must be longer")]
fn a_lease_no_longer_than_the_time_limit_is_refused() {
    let _ = Options {
        timeout: Duration::from_secs(30),
        lease: Duration::from_secs(30),
        ..fast()
    };
    let db = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(async { TestDb::migrated().await.db.clone() });
    Worker::new(
        db,
        Registry::new(),
        Options {
            timeout: Duration::from_secs(30),
            lease: Duration::from_secs(30),
            ..fast()
        },
    );
}

#[tokio::test]
async fn a_job_of_an_unknown_kind_waits_a_day_and_then_fails() {
    let t = inventory().await;
    let mut ids = HashMap::new();
    // Due for 25 hours, due for 23 hours, and one that became due just now
    // although it was created long ago.
    for (name, kind, due_hours) in [
        ("old", "from.the.future", 25),
        ("recent", "from.the.future", 23),
        ("known", "known", 25),
    ] {
        let id = enqueue_as(&t, who::ALICE, NewJob::new(Some(1), kind, json!({})))
            .await
            .unwrap();
        t.owner_sql(&format!(
            "UPDATE meta.job SET created_at = now() - interval '30 days', \
             run_at = now() - interval '{due_hours} hours' WHERE id = {id}"
        ))
        .await;
        ids.insert(name, id);
    }
    let ran = Arc::new(AtomicUsize::new(0));
    let seen = ran.clone();
    let registry = Registry::new().register("known", move |_: Job, _: Context| {
        let seen = seen.clone();
        async move {
            seen.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    });
    let worker = Worker::new(t.db.clone(), registry, fast());
    run_until(vec![worker], Duration::from_secs(10), || async {
        count(&t, "failed").await == 1 && count(&t, "done").await == 1
    })
    .await;

    let (state, attempts, error) = job(&t, ids["old"]).await;
    assert_eq!((state.as_str(), attempts), ("failed", 0));
    assert_eq!(
        error.as_deref(),
        Some("no worker has a handler for kind from.the.future")
    );
    let finished: bool =
        sqlx::query_scalar("SELECT finished_at IS NOT NULL FROM meta.job WHERE id = $1")
            .bind(ids["old"])
            .fetch_one(t.db.owner())
            .await
            .unwrap();
    assert!(finished);
    assert_eq!(job(&t, ids["recent"]).await.0, "queued");
    assert_eq!(job(&t, ids["known"]).await.0, "done");
    assert_eq!(ran.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_job_runs_as_its_user_in_its_workspace_and_its_session_ends_with_it() {
    let t = inventory().await;
    // Alice is a member of workspaces 1 and 2; the job belongs to workspace 1.
    let for_alice = enqueue_as(&t, who::ALICE, NewJob::new(Some(1), "look", json!({})))
        .await
        .unwrap();
    // A viewer's job sees what the viewer sees.
    let for_bob = enqueue_as(&t, who::BOB, NewJob::new(Some(1), "look", json!({})))
        .await
        .unwrap();
    // A maintenance job has nobody to run as.
    let nobody = {
        let mut conn = t.db.owner().acquire().await.unwrap();
        enqueue(&mut conn, &NewJob::new(None, "look", json!({})))
            .await
            .unwrap()
    };
    type Seen = (Option<uuid::Uuid>, Vec<i64>, Vec<i64>, i64, i64);
    let seen: Arc<Mutex<HashMap<i64, Seen>>> = Arc::default();
    let sink = seen.clone();
    let db = t.db.clone();
    let registry = Registry::new().register("look", move |job: Job, ctx: Context| {
        let (sink, db) = (sink.clone(), db.clone());
        async move {
            let mut tx = ctx.begin().await?;
            let row: (Option<uuid::Uuid>, Vec<i64>, Vec<i64>, i64) = sqlx::query_as(
                "SELECT meta.ctx_user(), meta.ctx_workspaces(), meta.ctx_admin_workspaces(), \
                        (SELECT count(*) FROM meta.workspace)",
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(Failure::retry)?;
            let sessions: i64 =
                sqlx::query_scalar("SELECT count(*) FROM meta.session WHERE kind = 'job'")
                    .fetch_one(db.owner())
                    .await
                    .map_err(Failure::retry)?;
            sink.lock()
                .unwrap()
                .insert(job.id, (row.0, row.1, row.2, row.3, sessions));
            Ok(())
        }
    });
    let options = Options {
        concurrency: 1,
        ..fast()
    };
    let worker = Worker::new(t.db.clone(), registry, options);
    run_until(vec![worker], Duration::from_secs(10), || async {
        count(&t, "done").await == 2 && count(&t, "failed").await == 1
    })
    .await;

    let alice: uuid::Uuid = "00000000-0000-7000-8000-00000000000a".parse().unwrap();
    let bob: uuid::Uuid = "00000000-0000-7000-8000-00000000000b".parse().unwrap();
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen[&for_alice], (Some(alice), vec![1], vec![1], 1, 1));
    assert_eq!(seen[&for_bob], (Some(bob), vec![1], vec![], 1, 1));
    let (state, _, error) = job(&t, nobody).await;
    assert_eq!(state, "failed");
    assert_eq!(
        error.as_deref(),
        Some("this job has no workspace or no user to run as")
    );
    assert_eq!(
        t.count("SELECT count(*) FROM meta.session WHERE kind = 'job'")
            .await,
        0,
        "no session outlives its job"
    );
}

#[tokio::test]
async fn the_session_of_a_job_ends_also_when_the_handler_fails_or_hangs() {
    let t = inventory().await;
    for kind in ["fails", "panics", "hangs"] {
        enqueue_as(&t, who::ALICE, NewJob::new(Some(1), kind, json!({})))
            .await
            .unwrap();
    }
    let registry = Registry::new()
        .register("fails", |_: Job, _: Context| async {
            Err(Failure::permanent("no"))
        })
        .register("panics", |_: Job, _: Context| async {
            panic!("handler panic (expected in this test)")
        })
        .register("hangs", |_: Job, ctx: Context| async move {
            let _tx = ctx.begin().await?;
            tokio::time::sleep(Duration::from_secs(60)).await;
            Ok(())
        });
    let options = Options {
        timeout: Duration::from_millis(200),
        lease: Duration::from_secs(30),
        ..fast()
    };
    t.owner_sql("UPDATE meta.job SET max_attempts = 1").await;
    let worker = Worker::new(t.db.clone(), registry, options);
    run_until(vec![worker], Duration::from_secs(10), || async {
        count(&t, "failed").await == 1 && count(&t, "dead").await == 2
    })
    .await;
    assert_eq!(count(&t, "failed").await, 1);
    assert_eq!(count(&t, "dead").await, 2);
    assert_eq!(
        t.count("SELECT count(*) FROM meta.session WHERE kind = 'job'")
            .await,
        0
    );
}

#[tokio::test]
async fn a_handler_that_takes_too_long_is_stopped_and_retried() {
    let t = inventory().await;
    let registry = Registry::new().register("hangs", |job: Job, _ctx: Context| async move {
        if job.attempt == 1 {
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
        Ok(())
    });
    let id = enqueue_as(&t, who::ALICE, NewJob::new(Some(1), "hangs", json!({})))
        .await
        .unwrap();
    let worker = Worker::new(
        t.db.clone(),
        registry,
        Options {
            timeout: Duration::from_millis(200),
            ..fast()
        },
    );
    run_until(vec![worker], Duration::from_secs(10), || async {
        count(&t, "done").await == 1
    })
    .await;
    assert_eq!(job(&t, id).await, ("done".to_string(), 2, None));
}

#[tokio::test]
async fn a_notification_wakes_a_sleeping_worker_and_a_delayed_job_waits() {
    let t = inventory().await;
    let registry = Registry::new().register("work", |_job: Job, _ctx: Context| async { Ok(()) });
    // The worker would poll once a minute; only the notification can make it fast.
    let worker = Worker::new(
        t.db.clone(),
        registry,
        Options {
            poll: Duration::from_secs(60),
            ..fast()
        },
    );
    let (stop, stopped) = watch::channel(false);
    let handle = tokio::spawn(worker.run(stopped));
    tokio::time::sleep(Duration::from_millis(300)).await;

    let before_later = Instant::now();
    let later = enqueue_as(
        &t,
        who::ALICE,
        // Three seconds: long enough that the job enqueued next is done first on a busy machine.
        NewJob::new(Some(1), "work", json!({})).delay(3),
    )
    .await
    .unwrap();
    let start = Instant::now();
    let now = enqueue_as(&t, who::ALICE, NewJob::new(Some(1), "work", json!({})))
        .await
        .unwrap();
    while job(&t, now).await.0 != "done" && start.elapsed() < Duration::from_secs(15) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let woke = start.elapsed();
    assert!(
        woke < Duration::from_secs(10),
        "woken by NOTIFY, not by the 60 s poll: {woke:?}"
    );
    assert_eq!(job(&t, later).await.0, "queued", "not before its time");

    // The worker sleeps exactly until the delayed job is due.
    while job(&t, later).await.0 != "done" && start.elapsed() < Duration::from_secs(20) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let ran = before_later.elapsed();
    assert!(
        ran >= Duration::from_millis(2950) && ran < Duration::from_secs(20),
        "due after its delay, long before the 60 s poll: {ran:?}"
    );
    stop.send(true).unwrap();
    handle.await.unwrap().unwrap();
}

#[tokio::test]
async fn stopping_lets_a_running_job_finish() {
    let t = inventory().await;
    let registry = Registry::new().register("slow", |_job: Job, _ctx: Context| async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        Ok(())
    });
    let id = enqueue_as(&t, who::ALICE, NewJob::new(Some(1), "slow", json!({})))
        .await
        .unwrap();
    let (stop, stopped) = watch::channel(false);
    let handle = tokio::spawn(Worker::new(t.db.clone(), registry, fast()).run(stopped));
    while job(&t, id).await.0 != "running" {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    stop.send(true).unwrap();
    handle.await.unwrap().unwrap();
    assert_eq!(job(&t, id).await.0, "done");
}

// ---------------------------------------------------------------- scheduler and built-in jobs

#[tokio::test]
async fn a_due_schedule_enqueues_one_job_however_many_schedulers_look() {
    let t = inventory().await;
    t.owner_sql(
        "INSERT INTO meta.job_schedule (workspace_id, kind, payload, cron, time_zone, next_run_at, created_by) VALUES \
           (1, 'report', '{\"to\": \"alice\"}', '0 9 * * *', 'Europe/Berlin', now() - interval '3 days', '00000000-0000-7000-8000-00000000000a'), \
           (1, 'fresh', '{}', '* * * * *', 'UTC', NULL, NULL), \
           (1, 'off', '{}', '* * * * *', 'UTC', now() - interval '1 hour', NULL), \
           (1, 'broken', '{}', 'whenever', 'UTC', now() - interval '1 hour', NULL); \
         UPDATE meta.job_schedule SET enabled = false WHERE kind = 'off'",
    )
    .await;

    let ticks: Vec<_> = (0..4)
        .map(|_| {
            tokio::spawn({
                let o = t.db.owner().clone();
                async move { schedule::tick(&o).await.unwrap() }
            })
        })
        .collect();
    let mut enqueued = 0;
    for tick in ticks {
        enqueued += tick.await.unwrap();
    }
    assert_eq!(
        enqueued, 1,
        "three days of downtime make one run, and four schedulers make one job"
    );

    let (kind, payload, by): (String, serde_json::Value, Option<uuid::Uuid>) =
        sqlx::query_as("SELECT kind, payload, created_by FROM meta.job")
            .fetch_one(t.db.owner())
            .await
            .unwrap();
    assert_eq!((kind.as_str(), &payload["to"]), ("report", &json!("alice")));
    assert_eq!(
        by.unwrap().to_string(),
        "00000000-0000-7000-8000-00000000000a"
    );

    let rows: Vec<(String, bool, bool, bool)> = sqlx::query_as(
        "SELECT kind, enabled, next_run_at > now(), last_run_at IS NOT NULL FROM meta.job_schedule WHERE workspace_id = 1 ORDER BY kind",
    )
    .fetch_all(t.db.owner())
    .await
    .unwrap();
    assert_eq!(
        rows,
        [
            ("broken".to_string(), false, false, false), // disabled, not retried every tick
            ("fresh".to_string(), true, true, false),    // got its first time, did not run
            ("off".to_string(), false, false, false),    // untouched
            ("report".to_string(), true, true, true),
        ]
    );
    let hour: f64 = sqlx::query_scalar(
        "SELECT extract(hour FROM next_run_at AT TIME ZONE 'Europe/Berlin')::float8 FROM meta.job_schedule WHERE kind = 'report'",
    )
    .fetch_one(t.db.owner())
    .await
    .unwrap();
    assert_eq!(hour, 9.0);
    // Nothing is due any more.
    assert_eq!(schedule::tick(t.db.owner()).await.unwrap(), 0);
}

#[tokio::test]
async fn the_built_in_schedules_are_created_once_and_their_jobs_purge() {
    let t = inventory().await;
    builtin::ensure_schedules(t.db.owner()).await.unwrap();
    t.owner_sql("UPDATE meta.job_schedule SET cron = '0 1 * * *' WHERE kind = 'jobs.purge'")
        .await;
    builtin::ensure_schedules(t.db.owner()).await.unwrap();
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT kind, cron FROM meta.job_schedule WHERE workspace_id IS NULL ORDER BY kind",
    )
    .fetch_all(t.db.owner())
    .await
    .unwrap();
    assert_eq!(
        rows,
        [
            (
                "automations.purge_runs".to_string(),
                "37 3 * * *".to_string()
            ),
            ("jobs.purge".to_string(), "0 1 * * *".to_string()),
            ("sessions.purge".to_string(), "47 3 * * *".to_string())
        ]
    );

    // Old finished jobs, a recent one, an old job that never ran; an old expired session and a live one.
    t.owner_sql(
        "INSERT INTO meta.job (workspace_id, kind, state, finished_at) VALUES \
           (1, 'x', 'done', now() - interval '40 days'), (1, 'x', 'dead', now() - interval '31 days'), \
           (1, 'x', 'done', now() - interval '2 days'); \
         INSERT INTO meta.job (workspace_id, kind, run_at) VALUES (1, 'x', now() - interval '90 days'); \
         INSERT INTO meta.session (token_hash, user_id, kind, expires_at) VALUES \
           (sha256('long-gone'), '00000000-0000-7000-8000-00000000000a', 'browser', now() - interval '3 days')",
    )
    .await;
    // Runs of an automation: done ones stay 30 days, the others 90.
    t.owner_sql(
        "INSERT INTO meta.automation (workspace_id, tbl_id, name, internal_name, def) \
           SELECT workspace_id, id, 'A', 'a', '{\"v\": 1}' FROM meta.tbl ORDER BY id LIMIT 1; \
         INSERT INTO meta.automation_run (workspace_id, automation_id, version, event, outcome, duration_ms, ran_at) \
           SELECT workspace_id, id, 1, 'create', o, 1, now() - make_interval(days => d) FROM meta.automation, \
             (VALUES ('done', 40), ('done', 2), ('failed', 40), ('refused', 100)) v(o, d)",
    )
    .await;
    let mut conn = t.db.owner().acquire().await.unwrap();
    let purge = enqueue(
        &mut conn,
        &NewJob::new(None, builtin::PURGE_JOBS, json!({"days": 30})),
    )
    .await
    .unwrap();
    let sessions = enqueue(
        &mut conn,
        &NewJob::new(None, builtin::PURGE_SESSIONS, json!({})),
    )
    .await
    .unwrap();
    let runs = enqueue(
        &mut conn,
        &NewJob::new(None, builtin::PURGE_AUTOMATION_RUNS, json!({})),
    )
    .await
    .unwrap();
    let bad = enqueue(
        &mut conn,
        &NewJob::new(None, builtin::PURGE_JOBS, json!({"days": 0})),
    )
    .await
    .unwrap();
    drop(conn);

    let worker = Worker::new(t.db.clone(), builtin::registry(), fast());
    run_until(vec![worker], Duration::from_secs(10), || async {
        count(&t, "queued").await == 1 && count(&t, "failed").await == 1
    })
    .await;

    assert_eq!(job(&t, purge).await.0, "done");
    assert_eq!(job(&t, sessions).await.0, "done");
    assert_eq!(job(&t, runs).await.0, "done");
    let kept: Vec<String> = sqlx::query_scalar(
        "SELECT outcome || ' ' || extract(day FROM now() - ran_at)::int FROM meta.automation_run ORDER BY ran_at DESC",
    )
    .fetch_all(t.db.owner())
    .await
    .unwrap();
    assert_eq!(kept, ["done 2", "failed 40"]);
    assert_eq!(
        job(&t, bad).await,
        (
            "failed".to_string(),
            1,
            Some("days must be between 1 and 3650, not 0".to_string())
        )
    );
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM meta.job WHERE kind = 'x'")
        .fetch_one(t.db.owner())
        .await
        .unwrap();
    assert_eq!(
        left, 2,
        "the recent finished job and the one that never ran stay"
    );
    let live: Vec<bool> = sqlx::query_scalar("SELECT expires_at > now() FROM meta.session WHERE token_hash IN (sha256('long-gone'), sha256('tok-alice'), sha256('tok-idle'))")
        .fetch_all(t.db.owner())
        .await
        .unwrap();
    assert_eq!(
        live.len(),
        2,
        "only the session expired for more than a day is gone: {live:?}"
    );
}

/// Mail jobs of one workspace that run at the same moment find room for
/// no more mails than the hourly limit leaves (`mail.per_hour`): the count
/// and the mark of a sending job are taken under one lock of the
/// workspace. Two jobs used to both find room for the last mail.
#[tokio::test]
async fn running_mail_jobs_keep_together_to_the_hourly_limit() {
    let t = inventory().await;
    let mut ids = Vec::new();
    for _ in 0..8 {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO meta.job (workspace_id, kind, state, attempts) \
             VALUES (1, 'mail.send', 'running', 1) RETURNING id",
        )
        .fetch_one(t.db.owner())
        .await
        .unwrap();
        ids.push(id);
    }
    // One mail went out in the last hour already; the limit is three.
    sqlx::query(
        "INSERT INTO meta.job (workspace_id, kind, state, finished_at) \
         VALUES (1, 'mail.send', 'done', now() - interval '10 minutes')",
    )
    .execute(t.db.owner())
    .await
    .unwrap();
    let asked = ids.iter().map(|&id| {
        let db = t.db.clone();
        tokio::spawn(async move { no50kyear_jobs::mail::may_send(&db, 1, id, 3).await.unwrap() })
    });
    let mut allowed = 0;
    for answer in asked.collect::<Vec<_>>() {
        if answer.await.unwrap() {
            allowed += 1;
        }
    }
    assert_eq!(allowed, 2, "room for two more");
    assert_eq!(
        t.count("SELECT count(*) FROM meta.job WHERE result ? 'sending'")
            .await,
        2
    );

    // Another job in the middle of its count and mark: whoever asks now
    // waits for it and then counts its mark (without the lock it would
    // find room that is no longer there).
    sqlx::query("UPDATE meta.job SET result = NULL")
        .execute(t.db.owner())
        .await
        .unwrap();
    let mut other_job = t.db.owner().begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('no50kyear.mail.send'), 1)")
        .execute(&mut *other_job)
        .await
        .unwrap();
    sqlx::query("UPDATE meta.job SET result = '{\"sending\": true}' WHERE id = $1")
        .bind(ids[0])
        .execute(&mut *other_job)
        .await
        .unwrap();
    let db = t.db.clone();
    let second = ids[1];
    let asking = tokio::spawn(async move {
        no50kyear_jobs::mail::may_send(&db, 1, second, 2)
            .await
            .unwrap()
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!asking.is_finished(), "it waits for the other job");
    other_job.commit().await.unwrap();
    assert!(
        !asking.await.unwrap(),
        "one done and one sending: no room for a third"
    );

    // A mail of another workspace is counted on its own.
    let other: i64 = sqlx::query_scalar(
        "INSERT INTO meta.job (workspace_id, kind, state, attempts) \
         VALUES (2, 'mail.send', 'running', 1) RETURNING id",
    )
    .fetch_one(t.db.owner())
    .await
    .unwrap();
    assert!(
        no50kyear_jobs::mail::may_send(&t.db, 2, other, 3)
            .await
            .unwrap()
    );
}
