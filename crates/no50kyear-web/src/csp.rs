// SPDX-License-Identifier: MIT OR Apache-2.0

//! The Content Security Policy of every answer (plan 5.5, FINAL-project §6.5).
//!
//! Scripts run only if they carry the nonce of their answer: a new one for
//! every request, kept in a task-local while the handler renders, which
//! [`nonce`] gives the `<script>` elements of the page. `'strict-dynamic'`
//! lets those scripts load what they load themselves — Leaflet, the code
//! editor, the published scripts of an app — and nothing else may run: no
//! inline handlers, no `eval`, no script element an injection would bring
//! (htmx is told not to run scripts it swaps in, `page::HTMX_CONFIG`).
//!
//! An answer that has a policy of its own (a downloaded file, sandboxed)
//! keeps it. Pages may be framed by pages of the instance (the preview of a
//! print layout), by nobody else.

use axum::extract::{Request, State};
use axum::http::HeaderValue;
use axum::http::header::CONTENT_SECURITY_POLICY;
use axum::middleware::Next;
use axum::response::Response;

use crate::session::AppState;

tokio::task_local! {
    static NONCE: String;
}

/// The nonce of the answer being rendered; empty outside a request (a page
/// rendered by a test without the middleware has scripts that would not run
/// under a policy, and there is none then).
pub fn nonce() -> String {
    NONCE.try_with(String::clone).unwrap_or_default()
}

/// The origin of a tile URL template (`https://tile.example.org`), for the
/// pictures of a map.
fn origin(template: &str) -> Option<String> {
    let (scheme, rest) = template.split_once("://")?;
    let host = rest.split('/').next()?;
    let ok = matches!(scheme, "http" | "https")
        && !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-:[]{}".contains(c));
    // A host that is a placeholder (`{s}.tile…`) is allowed by its scheme.
    ok.then(|| {
        if host.contains('{') {
            format!("{scheme}:")
        } else {
            format!("{scheme}://{host}")
        }
    })
}

fn policy(nonce: &str, tiles: Option<&str>) -> String {
    let images = match tiles.and_then(origin) {
        Some(origin) => format!("'self' data: blob: {origin}"),
        None => "'self' data: blob:".to_string(),
    };
    format!(
        "default-src 'self'; \
         script-src 'nonce-{nonce}' 'strict-dynamic'; \
         style-src 'self' 'unsafe-inline'; \
         img-src {images}; \
         connect-src 'self'; \
         worker-src 'self'; \
         font-src 'self'; \
         object-src 'none'; \
         base-uri 'none'; \
         form-action 'self'; \
         frame-ancestors 'self'"
    )
}

pub async fn layer(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let nonce = no50kyear_auth::token::new_token();
    let https = crate::session::secure(&state, request.headers());
    let mut response = NONCE.scope(nonce.clone(), next.run(request)).await;
    // On every answer (PROGRESS Q159 g): no guessing of types, no address
    // of a page to another site, and over https only https from now on.
    let headers = response.headers_mut();
    headers
        .entry(axum::http::header::X_CONTENT_TYPE_OPTIONS)
        .or_insert(HeaderValue::from_static("nosniff"));
    headers
        .entry(axum::http::header::REFERRER_POLICY)
        .or_insert(HeaderValue::from_static("same-origin"));
    if https {
        headers
            .entry(axum::http::header::STRICT_TRANSPORT_SECURITY)
            .or_insert(HeaderValue::from_static("max-age=31536000"));
    }
    if !response.headers().contains_key(CONTENT_SECURITY_POLICY) {
        let tiles = state.map.as_ref().map(|m| m.tiles.as_str());
        if let Ok(value) = HeaderValue::from_str(&policy(&nonce, tiles)) {
            response
                .headers_mut()
                .insert(CONTENT_SECURITY_POLICY, value);
        }
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_policy_names_the_nonce_and_the_tile_origin() {
        let p = policy("abc", Some("https://tile.example.org/{z}/{x}/{y}.png"));
        assert!(p.contains("script-src 'nonce-abc' 'strict-dynamic'"));
        assert!(p.contains("img-src 'self' data: blob: https://tile.example.org;"));
        let p = policy("abc", Some("https://{s}.tile.example.org/{z}.png"));
        assert!(p.contains("img-src 'self' data: blob: https:;"));
        let p = policy("abc", Some("javascript:alert(1)"));
        assert!(p.contains("img-src 'self' data: blob:;"));
        assert!(!policy("abc", None).contains("unsafe-eval"));
    }
}
