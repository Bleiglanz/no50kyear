// SPDX-License-Identifier: MIT OR Apache-2.0

//! The log span of a request. Alone in its test binary: the subscriber is set
//! per thread, and tracing caches whether a call site is enabled, so a test
//! running beside others without a subscriber would see nothing.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use std::io::Write;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Capture;
    fn make_writer(&'a self) -> Capture {
        self.clone()
    }
}

#[tokio::test]
async fn the_log_line_of_a_request_names_its_id_method_path_and_status() {
    let capture = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_writer(capture.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let request = Request::builder()
        .uri("/healthz")
        .header("x-request-id", "trace-test-0001")
        .body(Body::empty())
        .unwrap();
    let response = no50kyear_web::router_without_session()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let log = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    let line = log
        .lines()
        .find(|l| l.contains("\"response\""))
        .unwrap_or_else(|| panic!("no response line in: {log}"));
    for part in [
        "\"request_id\":\"trace-test-0001\"",
        "\"method\":\"GET\"",
        "\"path\":\"/healthz\"",
        "\"status\":200",
    ] {
        assert!(line.contains(part), "{part} missing in {line}");
    }
}
