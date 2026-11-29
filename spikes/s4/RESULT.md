# Spike S4 — QuickJS host inside a database transaction: result

Date: 2026-11-29. Status: **done**. The throwaway code is in its own Cargo workspace: `src/main.rs`, about 650 lines. It carries over the bridge, the clock and the ending of an invocation, all in `invoke`, and the numbers below. The full output is in `out/run.txt`, and for the static musl build in `out/run-musl.txt`.

```
cd spikes/s4 && DATABASE_URL=postgres://postgres:…@127.0.0.1:5440/postgres cargo run --release
```

It makes and drops the database `s4_spike`.

## What was built

- **Engine:** `rquickjs` 0.15.0 (QuickJS-ng 0.18.0) with the features `futures` and `parallel`. There is one `AsyncRuntime` per worker, and its memory and stack limits are set once. Each invocation gets a fresh `AsyncContext::full`, so no globals carry over from one script to the next.
- **The bridge: the transaction never enters the runtime.**
  - A host function (`__host(op, …)`, wrapped by a frozen `nx` object) sends a `Call` over an mpsc channel to the task that owns the transaction, and awaits its answer on a oneshot channel.
  - `invoke` runs a `select!` loop. It drives the script's promise, serves each call on `&mut PgConnection`, and watches the wall deadline.
  - A host function therefore holds nothing but a channel end. Any Rust service that takes `&mut PgConnection`, such as `Records`, can serve the calls unchanged.
- **The clock:** "JS time" is wall time minus the time spent waiting for host calls. It is checked by QuickJS's interrupt handler, set per invocation. The wall limit covers the whole invocation, host calls included (`tokio::time::sleep` in the same `select!`).
- **The end of an invocation:**
  - After the script's promise settles, the host keeps serving calls until the runtime is idle, so that a write the script started but did not await is done before the commit.
  - It then marks the clock as over and closes the channel. Whatever is left in the runtime fails: no answers, and interrupted if it computes.
  - It waits for the runtime to be idle, drops the context, and runs the GC.

## Answers

1. **Reads and writes in one transaction: yes.**
   - "Take one out" (read the item, create a movement, update the stock, read again) runs as one script inside a transaction the host commits.
   - A script that throws after writing leaves nothing once the host rolls back.
   - A database error becomes an exception the script can catch. The transaction is aborted all the same, so every host call that writes must run in a savepoint; `Records` already does that for each write.
2. **The limits hold, and the runtime stays usable.** With 1 s of JS time, 5 s of wall time, 32 MB of memory and 512 KB of stack:

   | Script | Stopped by | After | Transaction | Next script on the same runtime |
   |---|---|---|---|---|
   | `for (;;) {}` | interrupt (JS time) | 1.0001 s | usable, rolled back | ok |
   | a write, then `for (;;) {}` (the loop runs in a promise job) | interrupt | 1.0003 s | usable, the write rolled back | ok |
   | arrays without end | `InternalError: out of memory` | 30 ms | usable | ok |
   | endless recursion | `RangeError: Maximum call stack size exceeded` | 0.4–0.8 ms | usable | ok |
   | `s += s` without end | `InternalError: string too long` | 0.2 ms | usable | ok |
   | catastrophic regex `/^(a+)+$/` | interrupt (the regex engine checks it too) | 1.0002 s | usable | ok |

   The runtime's memory goes back to about 98 KB after each of them.
3. **A timeout in the middle of a transaction.**
   - **While JavaScript runs:** the interrupt stops it within about 0.1 ms. The transaction is untouched and can be used or rolled back.
   - **While a host call awaits the database:** the host stops waiting at the wall limit and drops the statement's future. The statement still runs on the server, and the connection is busy until it ends: the next statement on the transaction waited 3 s for `pg_sleep(4)` to finish.
     - With `SET LOCAL statement_timeout` set to the wall limit, the server cancels the statement at the limit. The cancel error is then read by the next statement.
     - **So:** the host sets `statement_timeout` for the invocation and restores it afterwards, and after a wall timeout the transaction is always rolled back, never used again.
   - The pool was healthy in both cases.
4. **Async bridging.**
   - `Function::new(ctx, Async(closure))` turns a Rust future into a JS promise. Its future does not need to be `Send`; the invocation as a whole is `Send` with `parallel`, so it runs in an ordinary tokio task.
   - A call the script forgets to `await` used to be lost silently (host stops serving at the promise's end, so the write never happens, then commit), or to fail later inside the *next* invocation (a `JobError` of the old script). Both are fixed by the end above: serve until idle, then close and wait for idle again.
   - The first version handed the transaction into the host functions behind a mutex. That **deadlocks** on a wall timeout, because the dropped call's future, still in the runtime, holds the lock. Hence the channels.
5. **The sandbox.**
   - These are undefined: `require`, `process`, `std`, `os`, `fetch`, `setTimeout`, `XMLHttpRequest`, `WebAssembly`, `console`.
   - `import('os')` is refused ("could not load module"); there is no module loader.
   - `eval` and `Function` are there, which is harmless inside the sandbox.
   - **`Intl` is missing**, so formatting numbers and dates for people must be an `nx` function backed by `no50kyear_core::format` (it is the only formatter anyway).

## Numbers (release build, 8 cores)

| What | Time |
|---|---|
| New runtime | 54–66 µs |
| New full context | 88–122 µs |
| An invocation: begin, context, `return 1 + 1`, rollback | 322–348 µs, of which begin + rollback is 120–128 µs |
| 1 000 awaited reads in one script | 57–67 ms (the same reads from Rust: 46 ms), so about 11–20 µs per host call; the JS time of the script is 6 ms |
| 8 runtimes in parallel, 1 600 invocations with one read each | 0.30–0.31 s, about 5 100–5 300 invocations/s (musl build: 3 600/s, its allocator) |

- **Memory:** 95–98 KB per idle runtime with a context. The limit is the ceiling per runtime, so a pool of *n* runtimes may use *n* × 32 MB at worst.
- **Binary:** the QuickJS object code is 1.1 MB of text. The spike binary, with tokio and sqlx, is 4.4 MB stripped.
- **New crates:** `rquickjs`, `rquickjs-core`, `rquickjs-sys`, `async-lock`, `event-listener`, `event-listener-strategy`, `parking`, `pin-project-lite`, `allocator-api2`, `foldhash`, `hashbrown`, `equivalent`; the last four are already in the tree. `rquickjs` is on the list of FINAL-project §4.2. All of them are MIT or MIT/Apache-2.0; `deny.toml` will say for sure in 6.3a.
- **Static musl build:** QuickJS is C. With glibc's `gcc` as the musl compiler (what `deploy/release.sh` sets when no musl compiler is installed), linking fails on `__printf_chk`, because Debian's gcc turns on `_FORTIFY_SOURCE`. With `CFLAGS_x86_64_unknown_linux_musl="-U_FORTIFY_SOURCE -D_FORTIFY_SOURCE=0"` it builds and links, and all scenarios behave the same (`out/run-musl.txt`). `release.sh` and CI need that flag.

## Decisions for 6.3

- **Q3 of `step6-goal.md`:** QuickJS holds its limits inside a transaction, so record hooks may run scripts, and the fallback (a) is not needed.
- **The design:**
  - The pool keeps one runtime per concurrent invocation, never one runtime shared by several invocations: the interrupt handler and the memory limit belong to the runtime.
  - The transaction stays with the host, and calls are messages.
  - An invocation ends as above.
  - `statement_timeout` is set for the invocation.
  - After any stop (a limit or the wall time) the write is refused and its transaction rolled back.
- **The limits are those of Q17:** 1 s of CPU, 5 s of wall time, 32 MB of memory and 512 KB of stack. "CPU" is measured as JS time (wall minus host waits), which on a busy machine counts time the thread was not scheduled; that errs on the safe side.
- **The size of the pool** goes in the operator configuration. On a small machine (the demo VM has 1 GB) the default should be 2 runtimes.
- **Not measured:** Windows and macOS builds of QuickJS, for which CI will tell in 6.3a; and aarch64 musl.
