// SPDX-License-Identifier: MIT OR Apache-2.0

//! Durations per kind of request, and the table printed at the end.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

#[derive(Default)]
pub struct Samples {
    inner: Mutex<BTreeMap<&'static str, Kind>>,
}

#[derive(Default)]
struct Kind {
    micros: Vec<u64>,
    errors: u64,
    first_error: Option<String>,
}

impl Samples {
    pub fn ok(&self, what: &'static str, took: Duration) {
        let mut all = self.inner.lock().unwrap();
        all.entry(what)
            .or_default()
            .micros
            .push(took.as_micros() as u64);
    }

    pub fn failed(&self, what: &'static str, why: String) {
        let mut all = self.inner.lock().unwrap();
        let kind = all.entry(what).or_default();
        kind.errors += 1;
        kind.first_error.get_or_insert(why);
    }

    /// The table: count, errors, per second, percentiles in milliseconds.
    pub fn print(&self, seconds: f64) {
        let mut all = self.inner.lock().unwrap();
        println!(
            "| {:<12} | {:>8} | {:>6} | {:>7} | {:>8} | {:>8} | {:>8} | {:>8} |",
            "request", "n", "errors", "per s", "p50 ms", "p95 ms", "p99 ms", "max ms"
        );
        println!("|{}|", ["---"; 8].join("|"));
        let mut total = 0usize;
        for (what, kind) in all.iter_mut() {
            kind.micros.sort_unstable();
            let n = kind.micros.len();
            total += n;
            let at = |p: f64| -> f64 {
                if n == 0 {
                    return 0.0;
                }
                let i = ((p * n as f64).ceil() as usize).clamp(1, n) - 1;
                kind.micros[i] as f64 / 1000.0
            };
            println!(
                "| {:<12} | {:>8} | {:>6} | {:>7.1} | {:>8.1} | {:>8.1} | {:>8.1} | {:>8.1} |",
                what,
                n,
                kind.errors,
                n as f64 / seconds,
                at(0.50),
                at(0.95),
                at(0.99),
                at(1.0)
            );
        }
        println!("\n{total} requests in {seconds:.0} s");
        for (what, kind) in all.iter() {
            if let Some(why) = &kind.first_error {
                println!("first error of {what}: {why}");
            }
        }
    }
}
