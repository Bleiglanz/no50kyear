// SPDX-License-Identifier: MIT OR Apache-2.0

//! `POST /_nx/w/{ws}/a/{app}/http` — `nx.http` of a page script (plan 5.5):
//! a visitor of the app asks this server to call an address the operator
//! allows (`no50kyear_script::http`). Only for browser sessions: an API key
//! has its own HTTP client.
//!
//! The body is `{"method", "url", "headers": {name: value}, "body"}`; the
//! answer `{"status", "headers", "body"}`, whatever the status of the other
//! server was. No database connection is held while the call runs.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_script::http::Request;
use serde_json::{Map, Value as Json, json};

use crate::{ApiState, Caller};

pub async fn call(
    State(state): State<ApiState>,
    caller: Caller,
    Path((_, app)): Path<(String, String)>,
    body: Bytes,
) -> Response {
    let Caller {
        tx,
        locale,
        request_id,
        catalog,
        tokens,
        ..
    } = caller;
    let fail = |error: Error| crate::ApiError(error, locale, request_id.clone()).into_response();
    // The app must be open to the visitor.
    if catalog
        .app(&app)
        .filter(|a| a.visible_to(&tokens))
        .is_none()
    {
        return fail(Error::new(ErrorKind::NotFound, "app.not_found").param("app", app.as_str()));
    }
    // Nothing more is read: the connection goes back before the call.
    if let Err(e) = tx.rollback().await {
        return fail(Error::internal(e));
    }
    let request = match read(&body) {
        Some(request) => request,
        None => return fail(Error::new(ErrorKind::BadRequest, "script.http_not_valid")),
    };
    match state.outbound.send(request).await {
        Ok(answer) => {
            let headers: Map<String, Json> = answer
                .headers
                .into_iter()
                .map(|(name, value)| (name, Json::String(value)))
                .collect();
            axum::Json(json!({
                "status": answer.status,
                "headers": headers,
                "body": answer.body,
            }))
            .into_response()
        }
        Err(e) => fail(e),
    }
}

/// The request as the script wrote it; None if it is not one.
fn read(body: &[u8]) -> Option<Request> {
    let json: Json = serde_json::from_slice(body).ok()?;
    let object = json.as_object()?;
    let text = |key: &str| -> Option<Option<String>> {
        match object.get(key) {
            None | Some(Json::Null) => Some(None),
            Some(Json::String(s)) => Some(Some(s.clone())),
            Some(_) => None,
        }
    };
    let url = text("url")??;
    let method = text("method")?.unwrap_or_default();
    let body = text("body")?;
    let mut headers = Vec::new();
    match object.get("headers") {
        None | Some(Json::Null) => {}
        Some(Json::Object(given)) => {
            for (name, value) in given {
                headers.push((name.clone(), value.as_str()?.to_string()));
            }
        }
        Some(_) => return None,
    }
    Some(Request {
        method,
        url,
        headers,
        body,
        timeout: None,
    })
}
