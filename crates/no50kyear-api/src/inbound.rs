// SPDX-License-Identifier: MIT OR Apache-2.0

//! `POST /hooks/{ws}/{app}/{name}`: a call of an inbound webhook (plan
//! 6.4c, step6-goal.md Q16). The address carries no session: the call
//! carries the hook's secret — `Authorization: Bearer <secret>`, or the
//! signature of its body (`X-No50kyear-Timestamp` and
//! `X-No50kyear-Signature: sha256=<hex HMAC-SHA256 of "timestamp.body">`,
//! at most five minutes old). `no50kyear-auth` finds the hook and checks
//! it, then opens a session for the workspace's automation principal, as
//! which the call makes or changes its record; the session ends with the
//! call. A call without the secret, to a hook that is off or to none at
//! all gets the same answer.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n::Locale;
use no50kyear_records::inbound::{self, BODY_MAX};
use no50kyear_records::webhooks::signature;
use serde_json::{Value as Json, json};

use crate::{ApiError, ApiState};

/// How old a signed call may be, in seconds.
const SIGNED_WITHIN: i64 = 300;

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// Whether the call carries `secret`.
fn carries(headers: &HeaderMap, body: &[u8], secret: &str) -> bool {
    let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    if let Some(bearer) = text("authorization").and_then(|v| v.strip_prefix("Bearer ")) {
        return same(bearer.trim(), secret);
    }
    let (Some(given), Some(at), Ok(body)) = (
        text("x-no50kyear-signature").and_then(|v| v.strip_prefix("sha256=")),
        text("x-no50kyear-timestamp").and_then(|v| v.trim().parse::<i64>().ok()),
        std::str::from_utf8(body),
    ) else {
        return false;
    };
    (chrono::Utc::now().timestamp() - at).abs() <= SIGNED_WITHIN
        && same(given.trim(), &signature(secret, at, body))
}

pub async fn receive(
    State(state): State<ApiState>,
    Path((ws, app, name)): Path<(String, String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let request_id = headers
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let fail = |error: Error| ApiError(error, Locale::En, request_id.clone()).into_response();
    let missing = || Error::new(ErrorKind::NotFound, "inbound.not_found");
    if body.len() > BODY_MAX {
        return fail(Error::new(ErrorKind::TooLarge, "inbound.too_large"));
    }
    let Ok(workspace) = ws.parse::<i64>() else {
        return fail(missing());
    };
    let opened = state
        .auth
        .inbound_session(workspace, &app, &name, |secret| {
            carries(&headers, &body, secret)
        })
        .await;
    let (hook, token) = match opened {
        Ok(Some(opened)) => opened,
        Ok(None) => return fail(missing()),
        Err(e) => return fail(e),
    };
    let done = async {
        if state.hooks.check_key(&hook).is_err() {
            return Err(Error::new(
                ErrorKind::TooManyRequests,
                "inbound.too_many_calls",
            ));
        }
        let json: Json = serde_json::from_slice(&body)
            .map_err(|_| Error::new(ErrorKind::BadRequest, "inbound.body_not_json"))?;
        let mut tx = no50kyear_catalog::db::begin_session(&state.db.app, &token)
            .await
            .map_err(Error::internal)?;
        let catalog = state.catalog.get(&mut tx, workspace).await?;
        match inbound::receive(&mut tx, &catalog, hook, &json).await {
            Ok(outcome) => {
                tx.commit().await.map_err(Error::internal)?;
                Ok(outcome)
            }
            Err(e) if e.kind != ErrorKind::Internal => {
                drop(tx);
                // Logged on a transaction of its own: the call's is gone.
                let mut log = no50kyear_catalog::db::begin_session(&state.db.app, &token)
                    .await
                    .map_err(Error::internal)?;
                inbound::log_refused(&mut log, workspace, hook, &e).await?;
                log.commit().await.map_err(Error::internal)?;
                Err(e)
            }
            Err(e) => Err(e),
        }
    }
    .await;
    if let Err(e) = state.auth.end_inbound_session(&token).await {
        tracing::warn!(error = ?e, "the session of an inbound call could not be ended");
    }
    match done {
        Ok(outcome) => (StatusCode::OK, axum::Json(json!({ "outcome": outcome }))).into_response(),
        Err(e) => fail(e),
    }
}
