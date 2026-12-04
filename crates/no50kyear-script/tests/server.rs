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
    assert_eq!(memory, Outcome::MemoryLimit);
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
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    /// Counts the scripts inside a host call at the same moment.
    struct Counting {
        now: Arc<AtomicUsize>,
        most: Arc<AtomicUsize>,
    }
    impl Host for Counting {
        async fn call(&mut self, _: &str, _: Value) -> Result<Value, Refused> {
            let here = self.now.fetch_add(1, Ordering::SeqCst) + 1;
            self.most.fetch_max(here, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(200)).await;
            self.now.fetch_sub(1, Ordering::SeqCst);
            Ok(Value::Null)
        }
    }
    let pool = Arc::new(Pool::new(2, limits()).await.unwrap());
    let (now, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let runs: Vec<_> = (0..6)
        .map(|n| {
            let (pool, now, most) = (pool.clone(), now.clone(), most.clone());
            tokio::spawn(async move {
                let mut host = Counting { now, most };
                pool.invoke(
                    PRELUDE,
                    &format!("await nx.call('wait'); return {n};"),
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
        (0..6).map(|n| Outcome::Done(json!(n))).collect::<Vec<_>>()
    );
    // Two at a time, never more.
    assert_eq!(most.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_script_is_a_module_whose_default_export_gets_the_input() {
    use no50kyear_script::server::Script;
    let pool = Pool::new(1, limits()).await.unwrap();
    let globals = "export const twice = (n) => n * 2;";
    let mut host = Recorder::default();
    let script = Script {
        source: "import { twice } from './globals.js';\n\
                 export default async function (input) { return { got: twice(input.n), echo: await nx.call('echo', input.n) }; }",
        globals: Some(globals),
    };
    assert_eq!(
        pool.run(PRELUDE, script, json!({ "n": 21 }), &mut host)
            .await,
        Outcome::Done(json!({ "got": 42, "echo": 21 }))
    );
    // Without a default export, nothing to call.
    let quiet = Script {
        source: "export const x = 1;",
        globals: None,
    };
    assert_eq!(
        pool.run(PRELUDE, quiet, json!(null), &mut host).await,
        Outcome::Done(Value::Null)
    );
    // No other module: the globals only, and only for this script.
    for source in [
        "import { readFile } from 'os'; export default () => 1;",
        "import { twice } from './globals.js'; export default () => twice(1);",
    ] {
        let script = Script {
            source,
            globals: None,
        };
        let outcome = pool.run(PRELUDE, script, json!(null), &mut host).await;
        assert!(
            matches!(outcome, Outcome::Thrown(_)),
            "{source}: {outcome:?}"
        );
    }
}

/// A host call that is still out while the script runs on must not stop
/// its clock (PROGRESS Q159 d): the review found that the time a script
/// spends while one of its calls waits was not counted, so a loop after a
/// call it did not await ran for ever and held its thread. Each case runs
/// on a thread of its own, so a script that is not stopped fails the test
/// instead of hanging it.
#[test]
fn a_call_left_waiting_does_not_stop_the_clock() {
    for source in [
        "nx.call('echo', 1).catch(() => {}); await null; for (;;) {}",
        "nx.call('sleep', 100000); for (;;) {}",
        "nx.call('sleep', 100000); await null; for (;;) {}",
        "nx.call('sleep', 50); nx.call('sleep', 60000); await nx.call('sleep', 100); for (;;) {}",
    ] {
        let (done, outcome) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let got = runtime.block_on(async {
                let pool = Pool::new(1, limits()).await.unwrap();
                run(&pool, source).await.0
            });
            let _ = done.send(got);
        });
        let got = outcome
            .recv_timeout(Duration::from_secs(10))
            .unwrap_or_else(|_| panic!("not stopped: {source}"));
        assert!(
            matches!(got, Outcome::CpuLimit | Outcome::WallLimit),
            "{source}: {got:?}"
        );
    }
}
