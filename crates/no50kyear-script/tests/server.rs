// SPDX-License-Identifier: MIT OR Apache-2.0

//! The QuickJS runtime for server scripts (plan 6.3a): what a script gets
//! back, the host's refusals as exceptions, every limit stopping a script
//! and leaving the runtime usable, calls not awaited still served, the
//! sandbox, nothing carried from one invocation to the next, and a pool
//! running several at once. Spike S4 measured the same with a database.

#![cfg(feature = "server-js")]

use std::time::{Duration, Instant};

use no50kyear_script::server::{Host, Limits, Outcome, Pool, Refused};
use serde_json::{Value, json};

const PRELUDE: &str = "globalThis.nx = Object.freeze({ \
    call: async (op, a) => JSON.parse(await __host(op, JSON.stringify(a ?? null))) });";

fn limits() -> Limits {
    Limits {
        cpu: Duration::from_millis(200),
        wall: Duration::from_millis(1500),
        memory: 8 << 20,
        stack: 256 << 10,
    }
}

#[derive(Default)]
struct Recorder {
    seen: Vec<Value>,
}

impl Host for Recorder {
    async fn call(&mut self, op: &str, argument: Value) -> Result<Value, Refused> {
        match op {
            "echo" => Ok(argument),
            "record" => {
                self.seen.push(argument);
                Ok(Value::Null)
            }
            "sleep" => {
                tokio::time::sleep(Duration::from_millis(argument.as_u64().unwrap_or(0))).await;
                Ok(Value::Null)
            }
            _ => Err(Refused {
                code: "test.refused".into(),
                message: format!("No {op}."),
            }),
        }
    }
}

async fn run(pool: &Pool, source: &str) -> (Outcome, Recorder) {
    let mut host = Recorder::default();
    let outcome = pool.invoke(PRELUDE, source, &mut host).await;
    (outcome, host)
}

#[tokio::test]
async fn a_script_gets_its_answers_and_the_hosts_refusals_as_exceptions() {
    let pool = Pool::new(1, limits()).await.unwrap();
    assert_eq!(run(&pool, "return 1 + 1;").await.0, Outcome::Done(json!(2)));
    assert_eq!(
        run(
            &pool,
            "return { got: await nx.call('echo', { b: [1, 'x'] }) };"
        )
        .await
        .0,
        Outcome::Done(json!({ "got": { "b": [1, "x"] } }))
    );
    assert_eq!(
        run(&pool, "await nx.call('echo', 1);").await.0,
        Outcome::Done(Value::Null)
    );
    assert_eq!(
        run(&pool, "throw new RangeError('too far');").await.0,
        Outcome::Thrown("RangeError: too far".into())
    );
    assert_eq!(
        run(
            &pool,
            "try { await nx.call('nothing'); } catch (e) { return e.code + ' ' + e.message; }"
        )
        .await
        .0,
        Outcome::Done(json!("test.refused No nothing."))
    );
    // Not caught, the host's refusal ends the script.
    let thrown = run(&pool, "await nx.call('nothing');").await.0;
    assert!(
        matches!(&thrown, Outcome::Thrown(t) if t.contains("No nothing.")),
        "{thrown:?}"
    );
    // A syntax error is thrown too.
    let syntax = run(&pool, "return (;").await.0;
    assert!(
        matches!(&syntax, Outcome::Thrown(t) if t.starts_with("SyntaxError")),
        "{syntax:?}"
    );
}

#[tokio::test]
async fn every_limit_stops_a_script_and_the_runtime_goes_on() {
    let pool = Pool::new(1, limits()).await.unwrap();
    let started = Instant::now();
    assert_eq!(run(&pool, "for (;;) {}").await.0, Outcome::CpuLimit);
    assert!(
        started.elapsed() < Duration::from_millis(1000),
        "{:?}",
        started.elapsed()
    );
    // In a promise job after a host call, too.
    assert_eq!(
        run(&pool, "await nx.call('echo', 1); for (;;) {}").await.0,
        Outcome::CpuLimit
    );
    // The regex engine asks the clock as well.
    assert_eq!(
        run(&pool, "return /^(a+)+$/.test('a'.repeat(40) + 'b');")
            .await
            .0,
        Outcome::CpuLimit
    );
    let memory = run(
        &pool,
        "const all = []; for (;;) { all.push(new Array(10000).fill(1)); }",
    )
    .await
    .0;
    assert!(
        matches!(&memory, Outcome::Thrown(t) if t.contains("out of memory")),
        "{memory:?}"
    );
    let stack = run(
        &pool,
        "function down(n) { return down(n + 1) + 1; } return down(0);",
    )
    .await
    .0;
    assert!(
        matches!(&stack, Outcome::Thrown(t) if t.starts_with("RangeError")),
        "{stack:?}"
    );
    let long = run(&pool, "let s = 'x'; for (;;) { s += s; }").await.0;
    assert!(matches!(&long, Outcome::Thrown(_)), "{long:?}");
    // Waiting for the host counts against the wall time, not the script's own.
    let started = Instant::now();
    assert_eq!(
        run(&pool, "await nx.call('sleep', 3000);").await.0,
        Outcome::WallLimit
    );
    assert!(started.elapsed() < Duration::from_millis(2500));
    assert_eq!(
        run(
            &pool,
            "await nx.call('sleep', 400); await nx.call('sleep', 400); return 'slept';"
        )
        .await
        .0,
        Outcome::Done(json!("slept"))
    );
    // After all of it, the runtime runs the next script.
    assert_eq!(
        run(&pool, "return 'fine';").await.0,
        Outcome::Done(json!("fine"))
    );
}

#[tokio::test]
async fn calls_not_awaited_are_served_and_nothing_carries_over() {
    let pool = Pool::new(1, limits()).await.unwrap();
    let (outcome, host) = run(
        &pool,
        "nx.call('record', 1); nx.call('record', 2); globalThis.leak = 1; return 'done';",
    )
    .await;
    assert_eq!(outcome, Outcome::Done(json!("done")));
    assert_eq!(host.seen, [json!(1), json!(2)]);
    assert_eq!(
        run(&pool, "return typeof globalThis.leak;").await.0,
        Outcome::Done(json!("undefined"))
    );
}

#[tokio::test]
async fn a_script_has_no_file_process_network_or_timer() {
    let pool = Pool::new(1, limits()).await.unwrap();
    assert_eq!(
        run(
            &pool,
            "return [typeof require, typeof process, typeof std, typeof os, typeof fetch, \
             typeof XMLHttpRequest, typeof setTimeout, typeof console, typeof WebAssembly];"
        )
        .await
        .0,
        Outcome::Done(json!(vec!["undefined"; 9]))
    );
    let import = run(&pool, "await import('os');").await.0;
    assert!(matches!(import, Outcome::Thrown(_)), "{import:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pool_runs_as_many_scripts_at_once_as_it_has_runtimes() {
    let pool = std::sync::Arc::new(Pool::new(2, limits()).await.unwrap());
    let started = Instant::now();
    let runs: Vec<_> = (0..4)
        .map(|n| {
            let pool = pool.clone();
            tokio::spawn(async move {
                let mut host = Recorder::default();
                pool.invoke(
                    PRELUDE,
                    &format!("await nx.call('sleep', 300); return {n};"),
                    &mut host,
                )
                .await
            })
        })
        .collect();
    let mut done = Vec::new();
    for run in runs {
        done.push(run.await.unwrap());
    }
    assert_eq!(
        done,
        (0..4).map(|n| Outcome::Done(json!(n))).collect::<Vec<_>>()
    );
    // Two at a time: two rounds of 300 ms, not one, not four.
    let took = started.elapsed();
    assert!(
        took >= Duration::from_millis(550) && took < Duration::from_millis(1150),
        "{took:?}"
    );
}
