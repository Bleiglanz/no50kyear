// SPDX-License-Identifier: MIT OR Apache-2.0

//! Numbers for Prometheus (plan 5.8), in its text format: requests by
//! route and status class with their duration, the job queue by state, the
//! connections of the three pools, open streams of live updates.
//!
//! They are served on an address of their own (`server.metrics_listen`),
//! never on the address people use: they say which addresses are used how
//! often, which is nobody's business outside. Labels are route patterns
//! (`/w/{ws}/a/{app}`), never paths, so their number stays small and no
//! name of a workspace or record gets into them.

use axum::Router;
use axum::extract::{MatchedPath, Request, State};
use axum::http::header::CONTENT_TYPE;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use no50kyear_catalog::Db;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

/// Upper bounds of the duration buckets, in seconds.
const BUCKETS: [f64; 11] = [
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];

#[derive(Default)]
struct Series {
    count: u64,
    sum: f64,
    /// Requests no longer than each bound (not yet cumulative).
    buckets: [u64; BUCKETS.len()],
}

#[derive(Default)]
struct Metrics {
    /// (route, method, status class) → requests.
    requests: Mutex<BTreeMap<(String, String, &'static str), Series>>,
    streams: AtomicI64,
}

static METRICS: LazyLock<Metrics> = LazyLock::new(Metrics::default);

fn class(status: u16) -> &'static str {
    match status {
        100..=199 => "1xx",
        200..=299 => "2xx",
        300..=399 => "3xx",
        400..=499 => "4xx",
        _ => "5xx",
    }
}

/// Counts a request that a route answered (`route_layer`: unmatched
/// addresses are not counted, they would only be noise).
pub(crate) async fn record(request: Request, next: Next) -> Response {
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| "unmatched".to_string(), |p| p.as_str().to_string());
    let method = request.method().as_str().to_string();
    let started = Instant::now();
    let response = next.run(request).await;
    let seconds = started.elapsed().as_secs_f64();
    let key = (route, method, class(response.status().as_u16()));
    if let Ok(mut requests) = METRICS.requests.lock() {
        let series = requests.entry(key).or_default();
        series.count += 1;
        series.sum += seconds;
        if let Some(at) = BUCKETS.iter().position(|bound| seconds <= *bound) {
            series.buckets[at] += 1;
        }
    }
    response
}

/// An open stream of live updates; counted while it lives.
pub(crate) struct Stream;

impl Stream {
    pub(crate) fn opened() -> Stream {
        METRICS.streams.fetch_add(1, Ordering::Relaxed);
        Stream
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        METRICS.streams.fetch_sub(1, Ordering::Relaxed);
    }
}

/// A label value as the format wants it.
fn label(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

/// Everything in the text format, version 0.0.4.
pub async fn render(db: &Db) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# HELP no50kyear_build_info The version of the program."
    );
    let _ = writeln!(out, "# TYPE no50kyear_build_info gauge");
    let _ = writeln!(
        out,
        "no50kyear_build_info{{version=\"{}\"}} 1",
        env!("CARGO_PKG_VERSION")
    );

    let _ = writeln!(
        out,
        "# HELP no50kyear_http_request_duration_seconds Requests by route, method and status class, and how long they took until the answer began."
    );
    let _ = writeln!(
        out,
        "# TYPE no50kyear_http_request_duration_seconds histogram"
    );
    if let Ok(requests) = METRICS.requests.lock() {
        for ((route, method, status), series) in requests.iter() {
            let labels = format!(
                "route=\"{}\",method=\"{}\",status=\"{status}\"",
                label(route),
                label(method)
            );
            let mut cumulative = 0;
            for (bound, n) in BUCKETS.iter().zip(series.buckets) {
                cumulative += n;
                let _ = writeln!(
                    out,
                    "no50kyear_http_request_duration_seconds_bucket{{{labels},le=\"{bound}\"}} {cumulative}"
                );
            }
            let _ = writeln!(
                out,
                "no50kyear_http_request_duration_seconds_bucket{{{labels},le=\"+Inf\"}} {}",
                series.count
            );
            let _ = writeln!(
                out,
                "no50kyear_http_request_duration_seconds_sum{{{labels}}} {}",
                series.sum
            );
            let _ = writeln!(
                out,
                "no50kyear_http_request_duration_seconds_count{{{labels}}} {}",
                series.count
            );
        }
    }

    let _ = writeln!(
        out,
        "# HELP no50kyear_sse_connections Open streams of live updates."
    );
    let _ = writeln!(out, "# TYPE no50kyear_sse_connections gauge");
    let _ = writeln!(
        out,
        "no50kyear_sse_connections {}",
        METRICS.streams.load(Ordering::Relaxed)
    );

    let _ = writeln!(
        out,
        "# HELP no50kyear_db_pool_connections Connections of the database pools, in use and idle."
    );
    let _ = writeln!(out, "# TYPE no50kyear_db_pool_connections gauge");
    for (name, pool) in [("app", &db.app), ("owner", db.owner()), ("auth", db.auth())] {
        let size = pool.size();
        let idle = pool.num_idle() as u32;
        let _ = writeln!(
            out,
            "no50kyear_db_pool_connections{{pool=\"{name}\",state=\"used\"}} {}",
            size.saturating_sub(idle)
        );
        let _ = writeln!(
            out,
            "no50kyear_db_pool_connections{{pool=\"{name}\",state=\"idle\"}} {idle}"
        );
    }

    // The queue of the whole instance: counted like the workers see it, on
    // the owner pool (maintenance, ADR 2), states only — no names.
    let _ = writeln!(out, "# HELP no50kyear_jobs Jobs by state.");
    let _ = writeln!(out, "# TYPE no50kyear_jobs gauge");
    let counts: Result<Vec<(String, i64)>, _> =
        sqlx::query_as("SELECT state, count(*) FROM meta.job GROUP BY state ORDER BY state")
            .fetch_all(db.owner())
            .await;
    match counts {
        Ok(counts) => {
            for (state, n) in counts {
                let _ = writeln!(out, "no50kyear_jobs{{state=\"{}\"}} {n}", label(&state));
            }
            let _ = writeln!(out, "# HELP no50kyear_up Whether the database answered.");
            let _ = writeln!(out, "# TYPE no50kyear_up gauge");
            let _ = writeln!(out, "no50kyear_up 1");
        }
        Err(e) => {
            tracing::warn!(error = %e, "metrics: the job queue could not be counted");
            let _ = writeln!(out, "# HELP no50kyear_up Whether the database answered.");
            let _ = writeln!(out, "# TYPE no50kyear_up gauge");
            let _ = writeln!(out, "no50kyear_up 0");
        }
    }
    out
}

async fn serve(State(db): State<Db>) -> Response {
    (
        [(CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")],
        render(&db).await,
    )
        .into_response()
}

/// The router of the metrics address: `GET /metrics` and nothing else.
pub fn router(db: Db) -> Router {
    Router::new().route("/metrics", get(serve)).with_state(db)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_classes_and_labels() {
        assert_eq!(class(204), "2xx");
        assert_eq!(class(302), "3xx");
        assert_eq!(class(404), "4xx");
        assert_eq!(class(503), "5xx");
        assert_eq!(label("a\"b\\c\nd"), "a\\\"b\\\\c\\nd");
    }
}
