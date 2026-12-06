// SPDX-License-Identifier: MIT OR Apache-2.0

//! `POST /_nx/w/{ws}/a/{app}/ai` — `nx.ai.text` and `nx.ai.object` of a page
//! script (plan 5.9 e, PROGRESS Q164): the visitor's script asks the
//! language model of the instance, through this server, where the
//! workspace has switched the AI functions on and its hour is not used up.
//! Only for browser sessions (an API key has no `nx`), never for server
//! scripts: those run in a transaction, which must not wait on a model.
//!
//! The body is `{"prompt", "system", "schema"}`; the answer `{"text"}`, or
//! with a schema `{"value"}` — a JSON object checked against the schema's
//! `required` names and the types of its `properties` (one level; no
//! validator beyond that). The request is in the workspace's log as the
//! visitor's; nothing of the model's answer reaches the database.

use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_records::ai::{self, Purpose};
use no50kyear_script::ai::Message;
use serde_json::{Value as Json, json};

use crate::{ApiState, Caller};

/// The most a script may send, prompt and system message together.
const SENT_MAX: usize = 32_000;

pub async fn call(
    State(state): State<ApiState>,
    caller: Caller,
    Path((_, app)): Path<(String, String)>,
    axum::Json(body): axum::Json<Json>,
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
    if catalog
        .app(&app)
        .filter(|a| a.visible_to(&tokens))
        .is_none()
    {
        return fail(Error::new(ErrorKind::NotFound, "app.not_found").param("app", app.as_str()));
    }
    let text = |key: &str| {
        body.get(key)
            .and_then(Json::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let (prompt, system) = (text("prompt"), text("system"));
    if prompt.is_empty() {
        return fail(Error::new(ErrorKind::BadRequest, "ai.prompt_needed"));
    }
    if prompt.chars().count() + system.chars().count() > SENT_MAX {
        return fail(Error::new(ErrorKind::TooLarge, "ai.prompt_too_long").param("max", SENT_MAX));
    }
    let schema = body.get("schema").filter(|s| !s.is_null()).cloned();
    if schema.as_ref().is_some_and(|s| !s.is_object()) {
        return fail(Error::new(ErrorKind::BadRequest, "ai.schema_not_valid"));
    }
    let provider = state.ai.as_deref();
    let ticket = match ai::allowed(&mut tx, &catalog, provider, Purpose::Nx).await {
        Ok(ticket) => ticket,
        Err(e) => return fail(e),
    };
    // No transaction while the model thinks.
    if let Err(e) = tx.rollback().await {
        return fail(Error::internal(e));
    }
    let Some(provider) = provider else {
        return fail(Error::new(ErrorKind::Forbidden, "ai.not_configured"));
    };
    let mut messages = Vec::new();
    let mut instructions = system.clone();
    if let Some(schema) = &schema {
        instructions.push_str(&format!(
            "\n\nAnswer with one JSON object and nothing else, that fits this JSON schema:\n{schema}"
        ));
    }
    if !instructions.trim().is_empty() {
        messages.push(Message::system(instructions.trim().to_string()));
    }
    messages.push(Message::user(prompt.clone()));
    let outcome = provider.chat(&messages, schema.is_some()).await;
    let logged = async {
        let mut tx = principal.begin(&state.db).await?;
        ai::logged(&mut tx, ticket, provider.model(), &prompt, &outcome).await?;
        tx.commit().await.map_err(Error::internal)
    }
    .await;
    if let Err(e) = logged {
        return fail(e);
    }
    let answer = match outcome {
        Ok(answer) => answer.text,
        Err(failed) => {
            tracing::warn!(workspace = ticket.workspace, reason = %failed.reason, "the language model failed");
            return fail(Error::new(ErrorKind::Busy, "ai.failed"));
        }
    };
    match schema {
        None => axum::Json(json!({ "text": answer })).into_response(),
        Some(schema) => {
            let value: Json = serde_json::from_str(&answer).unwrap_or(Json::Null);
            match fits(&value, &schema) {
                Ok(()) => axum::Json(json!({ "value": value })).into_response(),
                Err(name) => {
                    fail(Error::new(ErrorKind::Busy, "ai.object_not_fitting").param("name", name))
                }
            }
        }
    }
}

/// Whether `value` fits `schema` as far as this checks: an object, with
/// every `required` name, each property of the type `properties` says.
/// Err names what does not fit.
fn fits(value: &Json, schema: &Json) -> Result<(), String> {
    let Some(object) = value.as_object() else {
        return Err(String::new());
    };
    if let Some(required) = schema.get("required").and_then(Json::as_array) {
        for name in required.iter().filter_map(Json::as_str) {
            if !object.contains_key(name) {
                return Err(name.to_string());
            }
        }
    }
    if let Some(properties) = schema.get("properties").and_then(Json::as_object) {
        for (name, property) in properties {
            let (Some(given), Some(ty)) = (
                object.get(name),
                property.get("type").and_then(Json::as_str),
            ) else {
                continue;
            };
            let right = match ty {
                "string" => given.is_string(),
                "number" => given.is_number(),
                "integer" => given.is_i64() || given.is_u64(),
                "boolean" => given.is_boolean(),
                "array" => given.is_array(),
                "object" => given.is_object(),
                "null" => given.is_null(),
                _ => true,
            };
            if !right && !given.is_null() {
                return Err(name.clone());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_object_fits_its_required_names_and_the_types_of_its_properties() {
        let schema = json!({"type": "object", "required": ["name"], "properties": {
            "name": {"type": "string"}, "count": {"type": "integer"}, "tags": {"type": "array"}}});
        assert_eq!(fits(&json!({"name": "a", "count": 2}), &schema), Ok(()));
        assert_eq!(fits(&json!({"count": 2}), &schema), Err("name".into()));
        assert_eq!(
            fits(&json!({"name": "a", "count": "2"}), &schema),
            Err("count".into())
        );
        assert_eq!(fits(&json!([1]), &schema), Err(String::new()));
        assert_eq!(fits(&json!({"name": "a", "tags": null}), &schema), Ok(()));
    }
}
