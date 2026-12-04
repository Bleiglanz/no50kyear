// SPDX-License-Identifier: MIT OR Apache-2.0

//! The QuickJS runtime for server scripts (plan 6.3a, spike S4,
//! step6-goal.md Q2, Q17).
//!
//! * A [`Pool`] keeps one runtime per invocation that may run at the same
//!   time — never one runtime for several: the interrupt handler and the
//!   memory limit belong to the runtime. Each invocation gets a fresh
//!   context, so nothing of one script reaches the next.
//! * The sandbox is QuickJS without its `std` and `os` modules and without
//!   a module loader: no file, no process, no network, no timers, no
//!   `console`. What a script can do is what the host gives it.
//! * The host is a [`Host`]: the script calls `__host(op, json)`, which
//!   sends a message to the task that runs the invocation and awaits the
//!   answer; that task serves it with `&mut` access to whatever the host
//!   holds (a transaction), so nothing of it enters the runtime.
//! * Limits ([`Limits`]): JavaScript time (wall time less the time spent
//!   waiting for the host), wall time of the whole invocation, memory and
//!   stack. A script over one is stopped; the caller must then throw away
//!   whatever the invocation wrote (roll back), as after any failure.
//! * The end of an invocation: once the script's promise settles, calls
//!   it started without awaiting them are still served until the runtime
//!   is idle — they belong to it; then the channel closes and whatever is
//!   left fails.

use std::future::Future;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use rquickjs::loader::{BuiltinLoader, BuiltinResolver};
use rquickjs::{
    AsyncContext, AsyncRuntime, CatchResultExt, CaughtError, Ctx, Exception, Function, Module,
    Promise, Value, prelude::Async,
};
use serde_json::Value as Json;
use tokio::sync::{Mutex, Semaphore, mpsc, oneshot};

/// What one invocation may use (Q17).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Time spent running JavaScript; the clock stops while a host call
    /// is awaited.
    pub cpu: Duration,
    /// Time of the whole invocation, host calls included.
    pub wall: Duration,
    /// Bytes of memory of the runtime.
    pub memory: usize,
    /// Bytes of stack.
    pub stack: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            cpu: Duration::from_secs(1),
            wall: Duration::from_secs(5),
            memory: 32 << 20,
            stack: 512 << 10,
        }
    }
}

impl Limits {
    /// The limits of the operator configuration (`[scripts]`).
    pub fn of(scripts: &no50kyear_core::config::Scripts) -> Limits {
        Limits {
            cpu: Duration::from_millis(u64::from(scripts.cpu_ms)),
            wall: Duration::from_millis(u64::from(scripts.wall_ms)),
            memory: (scripts.memory_mb as usize) << 20,
            stack: (scripts.stack_kb as usize) << 10,
        }
    }
}

/// How an invocation ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// It returned this value (JSON; `null` for none).
    Done(Json),
    /// It threw: the error's name and message (`RangeError: …`), or what
    /// it threw.
    Thrown(String),
    /// It ran longer than its JavaScript time.
    CpuLimit,
    /// The invocation took longer than its wall time.
    WallLimit,
    /// It ran out of memory. (QuickJS may not even have the memory for the
    /// error then and throw `null`: a script that fails with its runtime
    /// near the limit counts as this.)
    MemoryLimit,
}

/// Why the host refused a call: becomes an exception in the script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    /// A stable code (`record.not_found`), the exception's `code`.
    pub code: String,
    /// The message, in the language of whoever the script runs for.
    pub message: String,
}

/// A script as apps write it (plan 6.3b): an ES module whose default
/// export is called with the input; it may import the app's global
/// functions as `./globals.js`, and nothing else.
#[derive(Debug, Clone, Copy)]
pub struct Script<'a> {
    pub source: &'a str,
    /// The published `globals` module of the app, if it has one.
    pub globals: Option<&'a str>,
}

/// What runs: the body of an async function, or a module and its input.
enum Code<'a> {
    Body(&'a str),
    Module(Script<'a>, Json),
}

/// What a script may ask for: one operation with a JSON argument, its
/// answer JSON. Served one at a time, in the order the script made them.
pub trait Host: Send {
    fn call(
        &mut self,
        op: &str,
        argument: Json,
    ) -> impl Future<Output = Result<Json, Refused>> + Send;
}

/// The JavaScript time of one invocation.
#[derive(Default)]
struct Budget {
    spent: Duration,
    since: Option<Instant>,
    limit: Duration,
    /// The wall time's end: past it the script stops even while it runs
    /// without ever giving way (PROGRESS Q159 d).
    deadline: Option<Instant>,
    stopped: bool,
}

#[derive(Clone, Default)]
struct Clock(Arc<StdMutex<Budget>>);

impl Clock {
    /// A clock that runs only while the script's future is polled
    /// ([`Timed`]): that is when JavaScript runs — the script's own code,
    /// its promise jobs, also while a host call it did not await is still
    /// out. (It used to stop during host calls, and a script that left one
    /// waiting ran on uncounted.)
    fn start(limit: Duration, wall: Duration) -> Clock {
        let clock = Clock::default();
        {
            let mut b = clock.0.lock().expect("the clock");
            b.limit = limit;
            b.deadline = Some(Instant::now() + wall);
        }
        clock
    }

    fn pause(&self) {
        let mut b = self.0.lock().expect("the clock");
        if let Some(since) = b.since.take() {
            b.spent += since.elapsed();
        }
    }

    fn resume(&self) {
        let mut b = self.0.lock().expect("the clock");
        if b.since.is_none() {
            b.since = Some(Instant::now());
        }
    }

    /// Whether the script must stop: asked by QuickJS now and then.
    fn over(&self) -> bool {
        let mut b = self.0.lock().expect("the clock");
        let used = b.spent + b.since.map(|s| s.elapsed()).unwrap_or_default();
        if used > b.limit || b.deadline.is_some_and(|d| Instant::now() > d) {
            b.stopped = true;
        }
        b.stopped
    }

    fn stop(&self) {
        self.0.lock().expect("the clock").stopped = true;
    }

    fn stopped(&self) -> bool {
        self.0.lock().expect("the clock").stopped
    }
}

/// A future whose polls are counted on the clock.
struct Timed<F> {
    inner: std::pin::Pin<Box<F>>,
    clock: Clock,
}

impl<F: std::future::Future> std::future::Future for Timed<F> {
    type Output = F::Output;

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<F::Output> {
        let this = &mut *self;
        this.clock.resume();
        let polled = this.inner.as_mut().poll(cx);
        this.clock.pause();
        polled
    }
}

fn timed<F: std::future::Future>(clock: &Clock, inner: F) -> Timed<F> {
    Timed {
        inner: Box::pin(inner),
        clock: clock.clone(),
    }
}

struct Call {
    op: String,
    argument: Json,
    reply: oneshot::Sender<Result<Json, Refused>>,
}

/// The runtimes, each used by one invocation at a time.
pub struct Pool {
    limits: Limits,
    runtimes: Mutex<Vec<AsyncRuntime>>,
    free: Semaphore,
}

impl Pool {
    /// `size` runtimes with these limits. The error is for the operator.
    pub async fn new(size: usize, limits: Limits) -> Result<Pool, String> {
        let mut runtimes = Vec::with_capacity(size);
        for _ in 0..size.max(1) {
            let runtime = AsyncRuntime::new().map_err(|e| format!("a QuickJS runtime: {e}"))?;
            runtime.set_memory_limit(limits.memory).await;
            runtime.set_max_stack_size(limits.stack).await;
            runtimes.push(runtime);
        }
        Ok(Pool {
            limits,
            free: Semaphore::new(runtimes.len()),
            runtimes: Mutex::new(runtimes),
        })
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// Runs `source` as the body of an async function, after `prelude`
    /// (what the host makes of `__host`, such as `nx`), serving its calls
    /// with `host`. Waits for a free runtime first.
    pub async fn invoke<H: Host>(&self, prelude: &str, source: &str, host: &mut H) -> Outcome {
        self.with_runtime(prelude, Code::Body(source), host).await
    }

    /// Runs a script ([`Script`]): its module is evaluated after `prelude`
    /// and its default export called with `input`; what that returns (or
    /// its promise settles to) is the outcome.
    pub async fn run<H: Host>(
        &self,
        prelude: &str,
        script: Script<'_>,
        input: Json,
        host: &mut H,
    ) -> Outcome {
        self.with_runtime(prelude, Code::Module(script, input), host)
            .await
    }

    async fn with_runtime<H: Host>(&self, prelude: &str, code: Code<'_>, host: &mut H) -> Outcome {
        let Ok(_permit) = self.free.acquire().await else {
            return Outcome::Thrown("the script runtime is shut down".into());
        };
        let runtime = self.runtimes.lock().await.pop();
        let Some(runtime) = runtime else {
            return Outcome::Thrown("no script runtime is free".into());
        };
        let outcome = invoke(&runtime, self.limits, prelude, code, host).await;
        self.runtimes.lock().await.push(runtime);
        outcome
    }
}

fn describe(e: CaughtError<'_>) -> String {
    match e {
        CaughtError::Exception(x) => {
            let name = x
                .as_object()
                .get::<_, Option<String>>("name")
                .ok()
                .flatten()
                .unwrap_or_else(|| "Error".into());
            format!("{name}: {}", x.message().unwrap_or_default())
        }
        CaughtError::Value(v) => format!("{v:?}"),
        CaughtError::Error(e) => e.to_string(),
    }
}

/// `__host(op, json)`: a call to the host. Waiting for it is not counted
/// against the script's time — the script's future gives way then — but
/// whatever JavaScript runs meanwhile is.
fn install<'js>(ctx: &Ctx<'js>, calls: mpsc::UnboundedSender<Call>) -> rquickjs::Result<()> {
    ctx.globals().set(
        "__host",
        Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, op: String, argument: String| {
                let calls = calls.clone();
                async move {
                    let argument: Json = serde_json::from_str(&argument).unwrap_or(Json::Null);
                    let (reply, answer) = oneshot::channel();
                    let sent = calls
                        .send(Call {
                            op,
                            argument,
                            reply,
                        })
                        .is_ok();
                    let answer = if sent { answer.await.ok() } else { None };
                    match answer {
                        Some(Ok(value)) => Ok(value.to_string()),
                        Some(Err(refused)) => {
                            let error = Exception::from_message(ctx.clone(), &refused.message)?;
                            error.set("code", refused.code)?;
                            Err(ctx.throw(error.into_value()))
                        }
                        None => Err(Exception::throw_internal(&ctx, "the invocation has ended")),
                    }
                }
            }),
        )?,
    )?;
    Ok(())
}

async fn invoke<H: Host>(
    runtime: &AsyncRuntime,
    limits: Limits,
    prelude: &str,
    code: Code<'_>,
    host: &mut H,
) -> Outcome {
    // The only module a script may import: the app's global functions.
    let (mut resolver, mut loader) = (BuiltinResolver::default(), BuiltinLoader::default());
    if let Code::Module(
        Script {
            globals: Some(globals),
            ..
        },
        _,
    ) = &code
    {
        resolver.add_module("globals.js");
        loader.add_module("globals.js", globals.to_string());
    }
    runtime.set_loader(resolver, loader).await;
    let clock = Clock::start(limits.cpu, limits.wall);
    let watch = clock.clone();
    runtime
        .set_interrupt_handler(Some(Box::new(move || watch.over())))
        .await;
    let Ok(ctx) = AsyncContext::full(runtime).await else {
        return Outcome::Thrown("no script context".into());
    };
    let prelude = prelude.to_string();
    let (body, module) = match code {
        Code::Body(source) => (format!("(async () => {{\n{source}\n}})()"), None),
        Code::Module(script, input) => (
            "(async () => { const main = globalThis.__main; delete globalThis.__main; \
             return typeof main === 'function' ? await main(JSON.parse(globalThis.__input)) : undefined; })()"
                .to_string(),
            Some((script.source.to_string(), input.to_string())),
        ),
    };
    let (send, mut calls) = mpsc::unbounded_channel::<Call>();
    let run = ctx.async_with(async move |ctx| {
        install(&ctx, send).map_err(|e| format!("Error: {e}"))?;
        ctx.eval::<(), _>(prelude).catch(&ctx).map_err(describe)?;
        if let Some((source, input)) = module {
            let declared = Module::declare(ctx.clone(), "script.js", source)
                .catch(&ctx)
                .map_err(describe)?;
            let (module, evaluated) = declared.eval().catch(&ctx).map_err(describe)?;
            evaluated
                .into_future::<()>()
                .await
                .catch(&ctx)
                .map_err(describe)?;
            let main: Value = module.get("default").catch(&ctx).map_err(describe)?;
            ctx.globals()
                .set("__main", main)
                .map_err(|e| format!("Error: {e}"))?;
            ctx.globals()
                .set("__input", input)
                .map_err(|e| format!("Error: {e}"))?;
        }
        let promise: Promise = ctx.eval(body).catch(&ctx).map_err(describe)?;
        let value = promise
            .into_future::<Value>()
            .await
            .catch(&ctx)
            .map_err(describe)?;
        let text = ctx
            .json_stringify(value)
            .ok()
            .flatten()
            .and_then(|s| s.to_string().ok());
        Ok::<Json, String>(
            text.and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or(Json::Null),
        )
    });
    let result = {
        let mut run = timed(&clock, run);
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
                        // The call in flight is dropped here.
                        _ = &mut deadline => break 'run None,
                        answer = host.call(&call.op, call.argument) => { let _ = call.reply.send(answer); }
                    }
                }
            }
        };
        if matches!(result, Some(Ok(Ok(_)))) {
            // Calls the script started without awaiting them belong to it:
            // they are served until the runtime has nothing left to do.
            let mut idle = timed(&clock, runtime.idle());
            let finished = 'drain: loop {
                tokio::select! {
                    biased;
                    _ = &mut deadline => break 'drain false,
                    _ = &mut idle => break 'drain true,
                    Some(call) = calls.recv() => {
                        tokio::select! {
                            biased;
                            _ = &mut deadline => break 'drain false,
                            answer = host.call(&call.op, call.argument) => { let _ = call.reply.send(answer); }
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
    // Measured before anything of the script is collected.
    let full = match &result {
        Some(Ok(Err(thrown))) => {
            let used = runtime.memory_usage().await.malloc_size;
            thrown.contains("out of memory") || used >= (limits.memory as i64) / 4 * 3
        }
        _ => false,
    };
    let outcome = match result {
        None => Outcome::WallLimit,
        Some(Ok(Err(_))) if full => Outcome::MemoryLimit,
        Some(Ok(Ok(value))) => Outcome::Done(value),
        Some(_) if clock.stopped() => Outcome::CpuLimit,
        Some(Ok(Err(thrown))) => Outcome::Thrown(thrown),
        Some(Err(job)) => Outcome::Thrown(format!("Error: {job:?}")),
    };
    // Nothing of this script goes on: no more answers, the clock over.
    clock.stop();
    drop(calls);
    let _ = tokio::time::timeout(Duration::from_secs(1), runtime.idle()).await;
    drop(ctx);
    runtime.set_interrupt_handler(None).await;
    runtime.run_gc().await;
    outcome
}
