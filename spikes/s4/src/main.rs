// SPDX-License-Identifier: MIT OR Apache-2.0

//! Spike S4 — a QuickJS host inside a database transaction (FINAL-project
//! §13, C1). Throwaway code. Questions:
//!
//! 1. Can a script read and write rows through async host functions inside
//!    one transaction that the host owns and commits?
//! 2. Do CPU, memory and stack limits hold, and is the runtime usable after
//!    a script was stopped?
//! 3. What does a timeout in the middle of a transaction do — while
//!    JavaScript runs, and while a host call awaits the database?
//! 4. How are async calls bridged, and what happens to a call the script
//!    forgot to await?
//! 5. What does it cost (time, memory, binary)?
//!
//! `DATABASE_URL` points at a PostgreSQL superuser; the spike makes and
//! drops the database `s4_spike` there.

use rquickjs::{
    AsyncContext, AsyncRuntime, CatchResultExt, CaughtError, Ctx, Exception, Function, Promise,
    Value, prelude::Async,
};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, Executor, PgConnection, PgPool, Postgres, Transaction};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

type Tx = Transaction<'static, Postgres>;

#[derive(Clone, Copy, Debug)]
struct Limits {
    /// Time spent running JavaScript (the clock stops while a host call awaits).
    cpu: Duration,
    /// Time of the whole invocation, host calls included.
    wall: Duration,
    memory: usize,
    stack: usize,
}

const LIMITS: Limits = Limits {
    cpu: Duration::from_secs(1),
    wall: Duration::from_secs(5),
    memory: 32 << 20,
    stack: 512 << 10,
};

/// The JavaScript time of one invocation.
#[derive(Default)]
struct Budget {
    spent: Duration,
    since: Option<Instant>,
    limit: Duration,
    stopped: bool,
    host_calls: u64,
}

#[derive(Clone, Default)]
struct Clock(Arc<StdMutex<Budget>>);

impl Clock {
    fn start(limit: Duration) -> Self {
        let c = Clock::default();
        {
            let mut b = c.0.lock().unwrap();
            b.limit = limit;
            b.since = Some(Instant::now());
        }
        c
    }
    fn pause(&self) {
        let mut b = self.0.lock().unwrap();
        b.host_calls += 1;
        if let Some(s) = b.since.take() {
            b.spent += s.elapsed();
        }
    }
    fn resume(&self) {
        self.0.lock().unwrap().since = Some(Instant::now());
    }
    fn over(&self) -> bool {
        let mut b = self.0.lock().unwrap();
        let used = b.spent + b.since.map(|s| s.elapsed()).unwrap_or_default();
        if used > b.limit {
            b.stopped = true;
        }
        b.stopped
    }
    fn used(&self) -> Duration {
        let b = self.0.lock().unwrap();
        b.spent + b.since.map(|s| s.elapsed()).unwrap_or_default()
    }
}

#[derive(Debug)]
enum Outcome {
    Done(String),
    Thrown(String),
    CpuLimit,
    WallLimit,
}

/// One runtime of the pool: limits are set once, a context per invocation.
async fn runtime(limits: Limits) -> AsyncRuntime {
    let rt = AsyncRuntime::new().unwrap();
    rt.set_memory_limit(limits.memory).await;
    rt.set_max_stack_size(limits.stack).await;
    rt
}

/// What a script asks of the host. The transaction never enters the
/// runtime: a call is a message to the task that owns the transaction, and
/// its answer comes back on a oneshot channel.
enum Op {
    Get(i64),
    Update(i64, i64),
    Create(i64, i64),
    Sleep(f64),
}

struct Call {
    op: Op,
    reply: oneshot::Sender<Result<String, String>>,
}

async fn serve(tx: &mut PgConnection, op: Op) -> Result<String, String> {
    let r = match op {
        Op::Get(id) => {
            sqlx::query_scalar::<_, String>("SELECT to_jsonb(i)::text FROM item i WHERE id = $1")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await
                .map(|t| t.unwrap_or_else(|| "null".into()))
        }
        Op::Update(id, stock) => sqlx::query("UPDATE item SET stock = $2 WHERE id = $1")
            .bind(id)
            .bind(stock)
            .execute(&mut *tx)
            .await
            .map(|r| r.rows_affected().to_string()),
        Op::Create(item, qty) => sqlx::query_scalar::<_, i64>(
            "INSERT INTO movement (item, qty) VALUES ($1, $2) RETURNING id",
        )
        .bind(item)
        .bind(qty)
        .fetch_one(&mut *tx)
        .await
        .map(|id| id.to_string()),
        Op::Sleep(s) => sqlx::query("SELECT pg_sleep($1)")
            .bind(s)
            .execute(&mut *tx)
            .await
            .map(|_| "null".into()),
    };
    r.map_err(|e| format!("database: {e}"))
}

/// The host functions: a tiny `nx`. Each call stops the script's clock
/// while it waits for its answer.
fn install<'js>(
    ctx: &Ctx<'js>,
    calls: mpsc::UnboundedSender<Call>,
    clock: Clock,
) -> rquickjs::Result<()> {
    ctx.globals().set(
        "__host",
        Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, op: String, a: f64, b: f64| {
                let (calls, clock) = (calls.clone(), clock.clone());
                async move {
                    let op = match op.as_str() {
                        "get" => Op::Get(a as i64),
                        "update" => Op::Update(a as i64, b as i64),
                        "create" => Op::Create(a as i64, b as i64),
                        "sleep" => Op::Sleep(a),
                        _ => return Err(Exception::throw_type(&ctx, "unknown call")),
                    };
                    let (reply, answer) = oneshot::channel();
                    clock.pause();
                    let sent = calls.send(Call { op, reply }).is_ok();
                    let r = if sent { answer.await.ok() } else { None };
                    clock.resume();
                    match r {
                        Some(Ok(text)) => Ok(text),
                        Some(Err(e)) => Err(Exception::throw_message(&ctx, &e)),
                        None => Err(Exception::throw_internal(&ctx, "the invocation has ended")),
                    }
                }
            }),
        )?,
    )?;
    ctx.eval::<(), _>(
        r#"
        globalThis.nx = Object.freeze({
          get: async (id) => JSON.parse(await __host("get", id, 0)),
          update: async (id, stock) => JSON.parse(await __host("update", id, stock)),
          create: async (item, qty) => JSON.parse(await __host("create", item, qty)),
          sleep: async (s) => { await __host("sleep", s, 0); },
        });
        "#,
    )?;
    Ok(())
}

fn describe(e: CaughtError<'_>) -> String {
    match e {
        CaughtError::Exception(x) => format!(
            "{}: {}",
            x.as_object()
                .get::<_, Option<String>>("name")
                .ok()
                .flatten()
                .unwrap_or_default(),
            x.message().unwrap_or_default()
        ),
        CaughtError::Value(v) => format!("thrown value {v:?}"),
        CaughtError::Error(e) => format!("{e}"),
    }
}

/// Runs `source` as the body of an async function, as one invocation, with
/// the calls it makes served on `tx`.
async fn invoke(
    rt: &AsyncRuntime,
    tx: &mut PgConnection,
    source: &str,
    limits: Limits,
    drain: bool,
) -> (Outcome, Duration) {
    let clock = Clock::start(limits.cpu);
    let watch = clock.clone();
    rt.set_interrupt_handler(Some(Box::new(move || watch.over())))
        .await;
    let ctx = AsyncContext::full(rt).await.unwrap();
    let body = format!("(async () => {{\n{source}\n}})()");
    let (send, mut calls) = mpsc::unbounded_channel::<Call>();
    let c2 = clock.clone();
    let result = {
        let run = ctx.async_with(async move |ctx| {
            if let Err(e) = install(&ctx, send, c2) {
                return Err(format!("install: {e}"));
            }
            let promise: Promise = match ctx.eval(body).catch(&ctx) {
                Ok(p) => p,
                Err(e) => return Err(describe(e)),
            };
            match promise.into_future::<Value>().await.catch(&ctx) {
                Ok(v) => Ok(ctx
                    .json_stringify(v)
                    .ok()
                    .flatten()
                    .and_then(|s| s.to_string().ok())
                    .unwrap_or_else(|| "undefined".into())),
                Err(e) => Err(describe(e)),
            }
        });
        tokio::pin!(run);
        let deadline = tokio::time::sleep(limits.wall);
        tokio::pin!(deadline);
        let mut result = 'run: loop {
            tokio::select! {
                biased;
                _ = &mut deadline => break 'run None,
                r = &mut run => break 'run Some(r),
                Some(call) = calls.recv() => {
                    tokio::select! {
                        biased;
                        // the statement in flight is dropped here
                        _ = &mut deadline => break 'run None,
                        answer = serve(tx, call.op) => { let _ = call.reply.send(answer); }
                    }
                }
            }
        };
        if drain && matches!(result, Some(Ok(Ok(_)))) {
            // The script is done, but calls it started without awaiting them
            // may still be on their way: serve them until the runtime has
            // nothing left to do, so that they run before the commit.
            let idle = rt.idle();
            tokio::pin!(idle);
            let finished = 'drain: loop {
                tokio::select! {
                    biased;
                    _ = &mut deadline => break 'drain false,
                    _ = &mut idle => break 'drain true,
                    Some(call) = calls.recv() => {
                        tokio::select! {
                            biased;
                            _ = &mut deadline => break 'drain false,
                            answer = serve(tx, call.op) => { let _ = call.reply.send(answer); }
                        }
                    }
                }
            };
            if !finished {
                result = None;
            }
        }
        result
    };
    let stopped = clock.0.lock().unwrap().stopped;
    let outcome = match result {
        None => Outcome::WallLimit,
        Some(Ok(Ok(v))) => Outcome::Done(v),
        Some(_) if stopped => Outcome::CpuLimit,
        Some(Ok(Err(e))) => Outcome::Thrown(e),
        Some(Err(job)) => Outcome::Thrown(format!("job: {job:?}")),
    };
    // Whatever the script still has running gets no more answers, and the
    // clock is over for it: it cannot go on after the invocation.
    clock.0.lock().unwrap().stopped = true;
    drop(calls);
    // Whatever is left fails now (no answers, the clock over); this lets the
    // runtime see it, so that nothing of this script reaches the next one.
    let _ = tokio::time::timeout(Duration::from_secs(1), rt.idle()).await;
    drop(ctx);
    rt.set_interrupt_handler(None).await;
    rt.run_gc().await;
    (outcome, clock.used())
}

async fn reset(pool: &PgPool) {
    pool.execute("TRUNCATE movement; UPDATE item SET stock = 10")
        .await
        .unwrap();
}

async fn stock(pool: &PgPool) -> (i64, i64) {
    let s: i32 = sqlx::query_scalar("SELECT stock FROM item WHERE id = 1")
        .fetch_one(pool)
        .await
        .unwrap();
    let m: i64 = sqlx::query_scalar("SELECT count(*) FROM movement")
        .fetch_one(pool)
        .await
        .unwrap();
    (s as i64, m)
}

async fn begin(pool: &PgPool) -> Tx {
    pool.begin().await.unwrap()
}

async fn finish(tx: Tx, commit: bool) -> Result<(), sqlx::Error> {
    if commit {
        tx.commit().await
    } else {
        tx.rollback().await
    }
}

#[tokio::main]
async fn main() {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    {
        let mut admin = sqlx::PgConnection::connect(&url).await.unwrap();
        admin
            .execute("DROP DATABASE IF EXISTS s4_spike WITH (FORCE)")
            .await
            .unwrap();
        admin.execute("CREATE DATABASE s4_spike").await.unwrap();
    }
    let base = url.rsplit_once('/').unwrap().0;
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(&format!("{base}/s4_spike"))
        .await
        .unwrap();
    pool.execute(
        "CREATE TABLE item (id bigint PRIMARY KEY, name text, stock int NOT NULL);
         CREATE TABLE movement (id bigserial PRIMARY KEY, item bigint REFERENCES item, qty int);
         INSERT INTO item SELECT g, 'item ' || g, 10 FROM generate_series(1, 1000) g;",
    )
    .await
    .unwrap();

    println!("# S4 — QuickJS {LIMITS:?}\n");

    // --- 5. costs: runtime and context --------------------------------------
    let t = Instant::now();
    let rt = runtime(LIMITS).await;
    println!("new runtime: {:?}", t.elapsed());
    let t = Instant::now();
    for _ in 0..100 {
        let c = AsyncContext::full(&rt).await.unwrap();
        drop(c);
    }
    println!("new full context: {:?} each (100)", t.elapsed() / 100);
    println!(
        "runtime memory after 100 contexts: {} bytes",
        rt.memory_usage().await.memory_used_size
    );

    // --- 1. reads and writes inside one transaction --------------------------
    reset(&pool).await;
    let mut tx = begin(&pool).await;
    let (o, used) = invoke(
        &rt,
        &mut tx,
        r#"
        const item = await nx.get(1);
        if (!item) throw new Error("no item");
        await nx.create(1, -1);
        await nx.update(1, item.stock - 1);
        const again = await nx.get(1);
        return { before: item.stock, after: again.stock };
        "#,
        LIMITS,
        true,
    )
    .await;
    finish(tx, true).await.unwrap();
    println!(
        "\n1 take one out: {o:?} (JS time {used:?}); after commit (stock, movements) = {:?}",
        stock(&pool).await
    );

    // a script that throws: its writes go with the transaction
    reset(&pool).await;
    let mut tx = begin(&pool).await;
    let (o, _) = invoke(
        &rt,
        &mut tx,
        "await nx.create(1, -1); await nx.update(1, 0); throw new Error('refused by the script');",
        LIMITS,
        true,
    )
    .await;
    finish(tx, false).await.unwrap();
    println!(
        "1 throws after writing: {o:?}; after rollback = {:?}",
        stock(&pool).await
    );

    // a database error surfaces as an exception the script may catch
    let mut tx = begin(&pool).await;
    let (o, _) = invoke(
        &rt,
        &mut tx,
        "try { await nx.create(99999, 1); } catch (e) { return 'caught: ' + e.message; }",
        LIMITS,
        true,
    )
    .await;
    let after = sqlx::query("SELECT 1").execute(&mut *tx).await;
    finish(tx, false).await.unwrap();
    println!(
        "1 database error caught by the script: {o:?}; the transaction afterwards: {}",
        match after {
            Ok(_) => "usable".to_string(),
            Err(e) => format!("{e}"),
        }
    );

    // --- 2. limits ------------------------------------------------------------
    for (name, src) in [
        ("endless loop", "for (;;) {}"),
        ("loop after a write", "await nx.update(1, 0); for (;;) {}"),
        (
            "memory",
            "const a = []; for (;;) a.push(new Array(100000).fill(1));",
        ),
        (
            "stack",
            "function f(n) { return f(n + 1) + 1; } return f(0);",
        ),
        ("string bomb", "let s = 'x'; for (;;) s += s;"),
        (
            "regex backtracking",
            "return /^(a+)+$/.test('a'.repeat(40) + 'b');",
        ),
    ] {
        reset(&pool).await;
        let mut tx = begin(&pool).await;
        let t = Instant::now();
        let (o, used) = invoke(&rt, &mut tx, src, LIMITS, true).await;
        let wall = t.elapsed();
        let usable = sqlx::query("SELECT 1").execute(&mut *tx).await.is_ok();
        finish(tx, false).await.unwrap();
        let next = {
            let mut tx = begin(&pool).await;
            let r = invoke(
                &rt,
                &mut tx,
                "return (await nx.get(2)).stock;",
                LIMITS,
                true,
            )
            .await;
            finish(tx, false).await.unwrap();
            r.0
        };
        println!(
            "2 {name}: {o:?} after {wall:?} (JS {used:?}); transaction usable: {usable}; after rollback {:?}; runtime memory {} B; next script on this runtime: {next:?}",
            stock(&pool).await,
            rt.memory_usage().await.memory_used_size
        );
    }

    // --- 3. wall time while a host call awaits the database ------------------
    let short = Limits {
        wall: Duration::from_secs(1),
        ..LIMITS
    };
    for statement_timeout in [false, true] {
        reset(&pool).await;
        let mut tx = begin(&pool).await;
        if statement_timeout {
            sqlx::query("SET LOCAL statement_timeout = 1000")
                .execute(&mut *tx)
                .await
                .unwrap();
        }
        let t = Instant::now();
        let (o, used) = invoke(
            &rt,
            &mut tx,
            "await nx.update(1, 0); await nx.sleep(4); return 'woke';",
            short,
            false,
        )
        .await;
        let wall = t.elapsed();
        // the call was dropped in the middle of its query
        let t2 = Instant::now();
        let usable = tokio::time::timeout(
            Duration::from_secs(10),
            sqlx::query("SELECT 1").execute(&mut *tx),
        )
        .await;
        let usable_after = t2.elapsed();
        let t3 = Instant::now();
        let rolled = finish(tx, false).await;
        let rolled_after = t3.elapsed();
        let busy: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity WHERE query LIKE 'SELECT pg_sleep%' AND state = 'active'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        println!(
            "3 wall limit while awaiting pg_sleep(4), statement_timeout {statement_timeout}: {o:?} after {wall:?} (JS {used:?}); next statement on the transaction: {:?} after {usable_after:?}; rollback: {:?} after {rolled_after:?}; sleeps still running: {busy}; after: {:?}",
            usable.map(|r| r.map(|_| "ok").map_err(|e| e.to_string())),
            rolled.map_err(|e| e.to_string()),
            stock(&pool).await
        );
    }
    tokio::time::sleep(Duration::from_secs(4)).await;
    let healthy = sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&pool)
        .await;
    println!(
        "3 the pool afterwards: {:?}, {} connections",
        healthy.map_err(|e| e.to_string()),
        pool.size()
    );

    // --- 4. a call the script did not await ---------------------------------
    for settle in [false, true] {
        reset(&pool).await;
        let mut tx = begin(&pool).await;
        let (o, _) = invoke(
            &rt,
            &mut tx,
            "nx.update(1, 42); return 'returned';",
            LIMITS,
            settle,
        )
        .await;
        let c = finish(tx, true).await;
        println!(
            "4 forgotten await, host serves until idle: {settle}: {o:?}; commit {:?}; after commit {:?}",
            c.map_err(|e| e.to_string()),
            stock(&pool).await
        );
    }

    // --- sandbox: what the global object offers ------------------------------
    let mut tx = begin(&pool).await;
    let (o, _) = invoke(
        &rt,
        &mut tx,
        "return ['require','process','std','os','fetch','setTimeout','XMLHttpRequest','WebAssembly','eval','Function','Date','Intl','console']
           .map(n => n + ':' + typeof globalThis[n]).join(' ');",
        LIMITS,
        true,
    )
    .await;
    finish(tx, false).await.unwrap();
    println!("\nsandbox: {o:?}");
    let mut tx = begin(&pool).await;
    let (o, _) = invoke(
        &rt,
        &mut tx,
        "try { await import('os'); return 'imported'; } catch (e) { return 'refused: ' + e; }",
        LIMITS,
        true,
    )
    .await;
    finish(tx, false).await.unwrap();
    println!("sandbox: dynamic import: {o:?}");

    // --- 5. costs of host calls and invocations ------------------------------
    let mut tx = begin(&pool).await;
    let t = Instant::now();
    let (o, used) = invoke(
        &rt,
        &mut tx,
        "let s = 0; for (let i = 1; i <= 1000; i++) s += (await nx.get(i)).stock; return s;",
        LIMITS,
        true,
    )
    .await;
    finish(tx, false).await.unwrap();
    let el = t.elapsed();
    let plain = {
        let mut t2 = pool.begin().await.unwrap();
        let s = Instant::now();
        for i in 1..=1000i64 {
            let _: Option<String> =
                sqlx::query_scalar("SELECT to_jsonb(i)::text FROM item i WHERE id = $1")
                    .bind(i)
                    .fetch_optional(&mut *t2)
                    .await
                    .unwrap();
        }
        s.elapsed()
    };
    println!(
        "\n5 1000 awaited reads: {o:?} in {el:?} (JS time {used:?}); the same reads from Rust: {plain:?}"
    );

    let n = 1000;
    let t = Instant::now();
    for _ in 0..n {
        let mut tx = begin(&pool).await;
        let _ = invoke(&rt, &mut tx, "return 1 + 1;", LIMITS, true).await;
        finish(tx, false).await.unwrap();
    }
    println!(
        "5 invocation (begin, context, script, rollback): {:?} each ({n})",
        t.elapsed() / n
    );

    let t = Instant::now();
    for _ in 0..n {
        let mut tx = begin(&pool).await;
        finish(tx, false).await.unwrap();
    }
    println!(
        "5   of which begin + rollback alone: {:?} each",
        t.elapsed() / n
    );

    // several runtimes in parallel, one per task
    let workers = 8;
    let per = 200;
    let t = Instant::now();
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..workers {
        let pool = pool.clone();
        set.spawn(async move {
            let rt = runtime(LIMITS).await;
            for _ in 0..per {
                let mut tx = begin(&pool).await;
                let _ = invoke(
                    &rt,
                    &mut tx,
                    "const i = await nx.get(7); return i.stock;",
                    LIMITS,
                    true,
                )
                .await;
                finish(tx, false).await.unwrap();
            }
        });
    }
    while set.join_next().await.is_some() {}
    let el = t.elapsed();
    println!(
        "5 {workers} runtimes in parallel, {per} invocations each with a read: {el:?}, {:.0} invocations/s",
        (workers * per) as f64 / el.as_secs_f64()
    );

    let rt2 = runtime(LIMITS).await;
    let c = AsyncContext::full(&rt2).await.unwrap();
    println!(
        "5 memory of an idle runtime with one context: {} bytes",
        rt2.memory_usage().await.memory_used_size
    );
    drop(c);
}
