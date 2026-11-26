// SPDX-License-Identifier: MIT OR Apache-2.0

//! Service errors as responses (ADR 9): a status from the kind, a message in
//! the visitor's language, the request id.

use crate::page;
use crate::session::Visitor;
use axum::Json;
use axum::http::header::{CACHE_CONTROL, RETRY_AFTER};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use maud::html;
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n::{self, Locale};

/// The message of an error in a language. Internal errors show the request id only.
pub fn message(error: &Error, locale: Locale, request_id: &str) -> String {
    let params: Vec<(&str, String)> = error.params.iter().map(|(n, v)| (*n, v.clone())).collect();
    // A validation failure outside a form: the messages of its fields.
    let of_fields: Vec<String> = error
        .fields
        .iter()
        .filter_map(|f| {
            let params: Vec<(&str, String)> =
                f.params.iter().map(|(n, v)| (*n, v.clone())).collect();
            i18n::message(locale, &f.message_key(), &params)
        })
        .collect();
    if error.kind == ErrorKind::NotValid && !of_fields.is_empty() {
        return of_fields.join(" ");
    }
    if error.kind != ErrorKind::Internal
        && let Some(text) = i18n::message(locale, &error.message_key(), &params)
    {
        return text;
    }
    i18n::t_with(
        locale,
        "error.internal",
        &[("request_id", request_id.to_string())],
    )
}

/// The answer for a request that failed.
pub fn respond(error: &Error, visitor: &Visitor) -> Response {
    if error.kind == ErrorKind::Internal {
        tracing::error!(code = error.code, cause = ?std::error::Error::source(error), "request failed");
    }
    let status = StatusCode::from_u16(error.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let text = message(error, visitor.locale, &visitor.request_id);
    let mut response = if visitor.htmx && error.kind == ErrorKind::Unauthenticated {
        // htmx follows this instead of swapping a login page into a fragment.
        (status, [("hx-redirect", "/login")]).into_response()
    } else if visitor.htmx {
        let fragment = html! { p.nx-message-error role="alert" { (text) } };
        (
            status,
            [("hx-retarget", "#nx-messages"), ("hx-reswap", "beforeend")],
            fragment,
        )
            .into_response()
    } else if visitor.wants_json {
        let body = serde_json::json!({ "error": {
            "code": error.code, "message": text, "request_id": visitor.request_id } });
        (status, Json(body)).into_response()
    } else {
        let l = visitor.locale;
        let body = html! {
            main.nx-auth {
                h1 { (i18n::t(l, "error.title")) }
                p.nx-message-error role="alert" { (text) }
                p { a href="/" { (i18n::t(l, "error.back")) } }
            }
        };
        (
            status,
            page::bare(l, &i18n::t(l, "error.title"), None, body),
        )
            .into_response()
    };
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Some((_, seconds)) = error.params.iter().find(|(n, _)| *n == "retry_after")
        && let Ok(value) = HeaderValue::from_str(seconds)
    {
        response.headers_mut().insert(RETRY_AFTER, value);
    }
    response
}
