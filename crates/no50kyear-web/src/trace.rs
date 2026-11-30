// SPDX-License-Identifier: MIT OR Apache-2.0

//! Request id and log span for every request.
//!
//! The span carries `request_id`, `ws` and `actor`. The last two are empty
//! until the session extractor (package 1.3) records them with
//! `tracing::Span::current().record("ws", …)`.

use axum::Router;
use axum::http::{HeaderName, Request};
use tower_http::request_id::{
    MakeRequestId, PropagateRequestIdLayer, RequestId, SetRequestIdLayer,
};
use tower_http::trace::TraceLayer;
use tracing::field::Empty;

pub(crate) const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");

#[derive(Clone, Copy)]
struct NewId;

impl MakeRequestId for NewId {
    fn make_request_id<B>(&mut self, _request: &Request<B>) -> Option<RequestId> {
        // UUID v7: sortable by time, which helps when reading logs.
        uuid::Uuid::now_v7()
            .to_string()
            .parse()
            .ok()
            .map(RequestId::new)
    }
}

/// The path as the log keeps it: the secret of a public link or of an
/// invitation, which is the path itself, is left out.
pub(crate) fn logged_path(path: &str) -> std::borrow::Cow<'_, str> {
    for secret in ["/p/", "/f/", "/invite/"] {
        if let Some(rest) = path.strip_prefix(secret) {
            let after = rest.find('/').map_or("", |at| &rest[at..]);
            return format!("{secret}…{after}").into();
        }
    }
    path.into()
}

/// An id sent by a proxy is kept only if it is short and plain; otherwise it is replaced.
fn usable(value: &str) -> bool {
    (8..=64).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub(crate) fn layer(router: Router) -> Router {
    let trace = TraceLayer::new_for_http()
        .make_span_with(|request: &Request<_>| {
            let id = request
                .headers()
                .get(REQUEST_ID)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            tracing::info_span!(
                "request",
                request_id = %id,
                method = %request.method(),
                path = %logged_path(request.uri().path()),
                ws = Empty,
                actor = Empty,
            )
        })
        .on_response(
            |response: &axum::http::Response<_>,
             latency: std::time::Duration,
             _span: &tracing::Span| {
                tracing::info!(
                    status = response.status().as_u16(),
                    ms = latency.as_millis() as u64,
                    "response"
                );
            },
        );
    // Order, outermost first: drop unusable ids, set an id, open the span, copy the id to the response.
    router
        .layer(PropagateRequestIdLayer::new(REQUEST_ID))
        .layer(trace)
        .layer(SetRequestIdLayer::new(REQUEST_ID, NewId))
        .layer(axum::middleware::from_fn(drop_unusable_id))
}

async fn drop_unusable_id(
    mut request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    if request
        .headers()
        .get(REQUEST_ID)
        .is_some_and(|v| !v.to_str().is_ok_and(usable))
    {
        request.headers_mut().remove(REQUEST_ID);
    }
    next.run(request).await
}

#[cfg(test)]
mod tests {
    use super::logged_path;

    #[test]
    fn secrets_in_the_path_are_not_logged() {
        assert_eq!(logged_path("/p/abcDEF123"), "/p/…");
        assert_eq!(logged_path("/f/abcDEF123"), "/f/…");
        assert_eq!(
            logged_path("/p/abcDEF123/files/7/a.pdf"),
            "/p/…/files/7/a.pdf"
        );
        assert_eq!(logged_path("/invite/xyz"), "/invite/…");
        assert_eq!(logged_path("/w/1/a/inventory"), "/w/1/a/inventory");
    }
}
