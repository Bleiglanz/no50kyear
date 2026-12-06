// SPDX-License-Identifier: MIT OR Apache-2.0

//! The MCP server of a workspace (plan 5.9 f, PROGRESS Q164):
//! `POST /api/v1/workspace/{ws}/mcp`, the Model Context Protocol over its
//! streamable HTTP transport — JSON-RPC 2.0, one request per POST, answered
//! as JSON (no stream is offered: GET is 405). An assistant connects with
//! an API key that has the scope `mcp` and acts as that key's member:
//! every tool is a call of the same services as the REST API — the schema
//! as the key reads it, `Records::page`, `get`, `create`, `update`,
//! `delete` on the key's transaction — so the rules, field permissions and
//! checks of the tables decide as they do there. Deleting needs
//! `"confirm": true`. Every tool call, done or refused, is in the security
//! event log (`mcp.call`: the tool, the table, the record — never values).

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use no50kyear_core::catalog::{Action, TableState};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n::{self, Locale};
use no50kyear_records::{PageRequest, Records};
use serde_json::{Value as Json, json};

use crate::records::{equal_to, record_id, shown, values};
use crate::{ApiState, Caller};

/// The versions of the protocol this server speaks, newest first.
const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// The most records one search answers.
const LIMIT_MAX: u64 = 200;

fn reply(id: Json, result: Json) -> Response {
    axum::Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response()
}

fn rpc_error(id: Json, code: i64, message: &str) -> Response {
    axum::Json(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }))
        .into_response()
}

/// `GET …/mcp`: no stream from the server.
pub async fn no_stream() -> Response {
    StatusCode::METHOD_NOT_ALLOWED.into_response()
}

/// `POST …/mcp`
pub async fn call(
    State(state): State<ApiState>,
    caller: Caller,
    axum::Json(body): axum::Json<Json>,
) -> Response {
    if !caller.scopes.iter().any(|s| s == "mcp") {
        return caller
            .fail(Error::new(ErrorKind::Forbidden, "api.scope_needed").param("scope", "mcp"))
            .into_response();
    }
    let Some(request) = body.as_object() else {
        return rpc_error(Json::Null, -32600, "one JSON-RPC request per POST");
    };
    let method = request.get("method").and_then(Json::as_str).unwrap_or("");
    let Some(id) = request.get("id").cloned() else {
        // A notification (`notifications/initialized`, …): nothing to say.
        return StatusCode::ACCEPTED.into_response();
    };
    let params = request.get("params").cloned().unwrap_or(json!({}));
    match method {
        "initialize" => {
            let asked = params
                .get("protocolVersion")
                .and_then(Json::as_str)
                .unwrap_or("");
            let version = VERSIONS
                .iter()
                .find(|v| **v == asked)
                .unwrap_or(&VERSIONS[0]);
            reply(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": "no50kyear", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": "The tables of one workspace, as the API key's member reads and writes them. \
                        Call list_tables first, then describe_table for the fields of a table. Records are \
                        named by app, table and id; fields by internal name, values in their JSON form.",
                }),
            )
        }
        "ping" => reply(id, json!({})),
        "tools/list" => reply(id, json!({ "tools": tools() })),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Json::as_str)
                .unwrap_or("")
                .to_string();
            let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
            if !tools().iter().any(|t| t["name"] == name.as_str()) {
                return rpc_error(id, -32602, &format!("there is no tool {name}"));
            }
            let result = tool(&state, caller, &name, &arguments).await;
            reply(id, result)
        }
        _ => rpc_error(id, -32601, &format!("there is no method {method}")),
    }
}

fn tools() -> Vec<Json> {
    let place = json!({
        "app": { "type": "string", "description": "Internal name of the app (module)" },
        "table": { "type": "string", "description": "Internal name of the table" },
    });
    let with = |extra: Json, required: &[&str]| {
        let mut properties = place.clone();
        if let (Some(p), Some(e)) = (properties.as_object_mut(), extra.as_object()) {
            p.extend(e.clone());
        }
        let mut all = vec!["app", "table"];
        all.extend_from_slice(required);
        json!({ "type": "object", "properties": properties, "required": all })
    };
    vec![
        json!({
            "name": "list_tables",
            "description": "The apps of the workspace and their tables that you may read.",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "describe_table",
            "description": "The fields of a table you may read: internal name, type, whether you may write it, \
                options of choice fields, the table a link leads to.",
            "inputSchema": with(json!({}), &[]),
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "search_records",
            "description": "Records of a table: by words (q), by fields equal to values (where), by a filter \
                expression (AST v1), in an order (sort: internal names with commas, - for descending). \
                Pages are continued with the 'next' of the answer as 'after'.",
            "inputSchema": with(json!({
                "q": { "type": "string" },
                "where": { "type": "object", "description": "Internal name → value in its JSON form" },
                "filter": { "type": "object", "description": "An expression of the AST v1" },
                "sort": { "type": "string" },
                "limit": { "type": "integer", "minimum": 1, "maximum": LIMIT_MAX },
                "after": { "type": "string" },
            }), &[]),
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "get_record",
            "description": "One record with its revision (rev).",
            "inputSchema": with(json!({ "id": { "type": "integer" } }), &["id"]),
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "create_record",
            "description": "Makes a record. fields: internal name → value in its JSON form.",
            "inputSchema": with(json!({ "fields": { "type": "object" } }), &["fields"]),
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
        }),
        json!({
            "name": "update_record",
            "description": "Changes fields of a record. Give the rev you read: a record changed since is refused. \
                Without rev, the last writer wins.",
            "inputSchema": with(json!({
                "id": { "type": "integer" },
                "fields": { "type": "object" },
                "rev": { "type": "integer" },
            }), &["id", "fields"]),
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
        }),
        json!({
            "name": "delete_record",
            "description": "Deletes a record, and the records that link to it by a cascading link. Cannot be \
                undone: only with confirm true, after the person you work for agreed.",
            "inputSchema": with(json!({
                "id": { "type": "integer" },
                "rev": { "type": "integer" },
                "confirm": { "type": "boolean" },
            }), &["id", "confirm"]),
            "annotations": { "readOnlyHint": false, "destructiveHint": true },
        }),
    ]
}

/// The result of a tool: its answer as structured content and as text, or
/// the refusal as text with `isError`.
fn outcome(done: Result<Json, Error>, locale: Locale) -> Json {
    match done {
        Ok(value) => json!({
            "content": [{ "type": "text", "text": value.to_string() }],
            "structuredContent": value,
            "isError": false,
        }),
        Err(e) => {
            let message = if e.kind == ErrorKind::Internal {
                tracing::error!(error = ?e, "an MCP tool failed");
                i18n::t_with(locale, "error.internal", &[("request_id", String::new())])
            } else {
                let params: Vec<(&str, String)> = e.params.to_vec();
                i18n::message(locale, &e.message_key(), &params)
                    .unwrap_or_else(|| e.code.to_string())
            };
            let mut text = format!("{message} ({})", e.code);
            for f in &e.fields {
                let params: Vec<(&str, String)> = f.params.to_vec();
                let said = i18n::message(locale, &f.message_key(), &params)
                    .unwrap_or_else(|| f.code.to_string());
                text.push_str(&format!("\n{}: {said}", f.field));
            }
            json!({ "content": [{ "type": "text", "text": text }], "isError": true })
        }
    }
}

fn text<'a>(arguments: &'a Json, name: &str) -> &'a str {
    arguments.get(name).and_then(Json::as_str).unwrap_or("")
}

fn id_of(arguments: &Json) -> Result<i64, Error> {
    match arguments.get("id") {
        Some(Json::Number(n)) => n
            .as_i64()
            .ok_or_else(|| Error::new(ErrorKind::BadRequest, "api.id_needed")),
        Some(Json::String(s)) => record_id(s),
        _ => Err(Error::new(ErrorKind::BadRequest, "api.id_needed")),
    }
}

async fn tool(state: &ApiState, mut caller: Caller, name: &str, arguments: &Json) -> Json {
    let locale = caller.locale;
    let workspace = caller.catalog.workspace.id;
    let principal = caller.principal.clone();
    let table = text(arguments, "table").to_string();
    let record = arguments.get("id").and_then(Json::as_i64);
    let catalog = caller.catalog.clone();
    let done = run(&mut caller, &catalog, name, arguments).await;
    // In the security event log, done or not: with the work when it is
    // kept, in a transaction of its own when it was refused.
    let detail = json!({ "tool": name, "table": table, "record": record, "done": done.is_ok() });
    let kept = async {
        if done.is_ok() {
            no50kyear_records::audit_mcp(&mut caller.tx, workspace, detail).await?;
            caller.tx.commit().await.map_err(Error::internal)
        } else {
            caller.tx.rollback().await.map_err(Error::internal)?;
            let mut tx = principal.begin(&state.db).await?;
            no50kyear_records::audit_mcp(&mut tx, workspace, detail).await?;
            tx.commit().await.map_err(Error::internal)
        }
    }
    .await;
    match kept {
        Ok(()) => outcome(done, locale),
        Err(e) => outcome(Err(e), locale),
    }
}

async fn run(
    caller: &mut Caller,
    catalog: &no50kyear_core::catalog::WorkspaceCatalog,
    name: &str,
    arguments: &Json,
) -> Result<Json, Error> {
    if name == "list_tables" {
        let mut apps = Vec::new();
        for app in catalog
            .apps()
            .iter()
            .filter(|a| a.visible_to(&caller.tokens))
        {
            let mut tables = Vec::new();
            for t in catalog
                .tables()
                .iter()
                .filter(|t| t.app_id == app.id && t.state == TableState::Active)
            {
                let records = Records::open(&mut caller.tx, catalog, &t.internal_name).await?;
                if records.may(Action::Read) {
                    tables.push(json!({
                        "table": t.internal_name,
                        "name": t.name,
                        "may_create": records.may(Action::Create),
                        "may_edit": records.may(Action::Edit),
                        "may_delete": records.may(Action::Delete),
                    }));
                }
            }
            apps.push(json!({ "app": app.internal_name, "name": app.name, "tables": tables }));
        }
        return Ok(json!({ "apps": apps }));
    }
    let app = text(arguments, "app");
    let table = text(arguments, "table");
    let found = caller.table(app, table)?.clone();
    let records = Records::open(&mut caller.tx, catalog, &found.internal_name).await?;
    match name {
        "describe_table" => Ok(json!({
            "table": found.internal_name,
            "name": found.name,
            "fields": crate::fields_json(caller, &records),
        })),
        "search_records" => {
            let mut tests = Vec::new();
            if let Some(filter) = arguments.get("filter").filter(|f| !f.is_null()) {
                tests.push(filter.clone());
            }
            if let Some(equal) = arguments.get("where").filter(|w| !w.is_null()) {
                tests.extend(equal_to(&records, &equal.to_string())?);
            }
            let filter = match tests.len() {
                0 => None,
                1 => tests.pop(),
                _ => Some(json!({ "op": "and", "args": tests })),
            };
            let mut keys = text(arguments, "sort")
                .split(',')
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .map(|k| match k.strip_prefix('-') {
                    Some(name) => (name.to_string(), true),
                    None => (k.to_string(), false),
                });
            let first = keys.next();
            let limit = arguments
                .get("limit")
                .and_then(Json::as_u64)
                .unwrap_or(50)
                .clamp(1, LIMIT_MAX);
            let request = PageRequest {
                descending: first.as_ref().is_some_and(|(_, d)| *d),
                sort: first.map(|(n, _)| n),
                then: keys.collect(),
                filter,
                after: Some(text(arguments, "after").to_string()).filter(|a| !a.is_empty()),
                limit: u32::try_from(limit).unwrap_or(50),
            };
            let mut records = records;
            records.search(text(arguments, "q"));
            let page = records.page(&mut caller.tx, &request).await?;
            Ok(json!({
                "records": page.records.iter().map(|r| shown(&records, r, None)).collect::<Vec<_>>(),
                "next": page.next,
            }))
        }
        "get_record" => {
            let record = records.get(&mut caller.tx, id_of(arguments)?).await?;
            Ok(shown(&records, &record, None))
        }
        "create_record" => {
            let fields = values(&records, arguments.get("fields"))?;
            let made = records.create(&mut caller.tx, &fields).await?;
            Ok(shown(&records, &made, None))
        }
        "update_record" => {
            let id = id_of(arguments)?;
            let fields = values(&records, arguments.get("fields"))?;
            let rev = match arguments.get("rev").and_then(Json::as_i64) {
                Some(rev) => rev,
                None => records.get(&mut caller.tx, id).await?.rev,
            };
            let changed = records.update(&mut caller.tx, id, rev, &fields).await?;
            Ok(shown(&records, &changed, None))
        }
        "delete_record" => {
            if arguments.get("confirm").and_then(Json::as_bool) != Some(true) {
                return Err(Error::new(ErrorKind::Conflict, "mcp.confirm_needed"));
            }
            let id = id_of(arguments)?;
            records
                .delete(
                    &mut caller.tx,
                    id,
                    arguments.get("rev").and_then(Json::as_i64),
                )
                .await?;
            Ok(json!({ "deleted": id }))
        }
        _ => Err(Error::new(ErrorKind::BadRequest, "request.not_valid")),
    }
}
