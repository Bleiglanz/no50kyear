// SPDX-License-Identifier: MIT OR Apache-2.0

//! `POST /_nx/w/{ws}/a/{app}/connections/{connection}/{action}` —
//! `nx.connection(name).invoke(action, input)` of a page script (plan 8.1):
//! a visitor of the app calls an action of a connection of the workspace,
//! if the connection lets them (`roles`; `no50kyear_records::connections`).
//! Only for browser sessions, like `nx.http`.
//!
//! The body is the input (a JSON object, or nothing); the answer
//! `{"status", "body"}`, whatever the status of the other system was. No
//! database connection is held while the call runs: the call is prepared
//! in the caller's transaction, which ends, and logged in a new one.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_records::connections::{self, Outcome};
use serde_json::{Value as Json, json};

use crate::{ApiState, Caller};

pub async fn invoke(
    State(state): State<ApiState>,
    caller: Caller,
    Path((_, app, connection, action)): Path<(String, String, String, String)>,
    body: Bytes,
) -> Response {
    let Caller {
        principal,
        mut tx,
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
    let input: Json = if body.iter().all(u8::is_ascii_whitespace) {
        Json::Null
    } else {
        match serde_json::from_slice(&body) {
            Ok(input @ (Json::Object(_) | Json::Null)) => input,
            _ => {
                return fail(Error::new(
                    ErrorKind::BadRequest,
                    "connection.input_not_valid",
                ));
            }
        }
    };
    let prepared =
        match connections::prepare(&mut tx, &catalog, state.key.as_deref(), &connection).await {
            Ok(prepared) => prepared,
            Err(e) => return fail(e),
        };
    // Nothing more is read: the connection goes back before the call.
    if let Err(e) = tx.rollback().await {
        return fail(Error::internal(e));
    }
    let answer = no50kyear_script::connector::invoke(
        &state.outbound,
        &prepared.def,
        prepared.secret.as_deref(),
        &action,
        &input,
    )
    .await;
    let outcome = match &answer {
        Ok(a) => Outcome {
            status: Some(i32::from(a.status)),
            error: None,
            duration_ms: Some(a.duration_ms),
        },
        Err(e) => Outcome {
            status: None,
            error: Some(e.code.to_string()),
            duration_ms: None,
        },
    };
    // An action the connection does not have is the script's mistake, not
    // the connection's: it is not logged.
    let logged = match &answer {
        Err(e) if e.code == "connection.action_not_found" => Ok(()),
        _ => {
            async {
                let mut tx = principal.begin(&state.db).await?;
                connections::logged(&mut tx, &prepared, &action, "script", &outcome).await?;
                tx.commit().await.map_err(Error::internal)
            }
            .await
        }
    };
    if let Err(e) = logged {
        tracing::warn!(error = %e, "a call of a connection was not logged");
    }
    match answer {
        Ok(answer) => axum::Json(json!({
            "status": answer.status,
            "body": answer.body,
        }))
        .into_response(),
        Err(e) => fail(e),
    }
}
