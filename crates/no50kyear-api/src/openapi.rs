// SPDX-License-Identifier: MIT OR Apache-2.0

//! The OpenAPI document of a workspace, made from its catalog as the key
//! sees it: the tables of the apps open to the key, each with the fields
//! the key may read. Nothing is described that the key could not call.

use axum::response::{IntoResponse, Response};
use no50kyear_core::catalog::{FieldType, TableState};
use no50kyear_records::Records;
use serde_json::{Map, Value as Json, json};

use crate::{ApiError, Caller};

/// The JSON schema of a value of a field type, as the API sends it.
fn value_schema(ty: FieldType) -> Json {
    match ty {
        FieldType::Number => {
            json!({ "type": "string", "description": "An exact decimal, e.g. \"12.50\"." })
        }
        FieldType::Bool => json!({ "type": "boolean" }),
        FieldType::Date => json!({ "type": "string", "format": "date" }),
        FieldType::Time => json!({ "type": "string", "description": "HH:MM:SS" }),
        FieldType::Datetime => json!({ "type": "string", "format": "date-time" }),
        FieldType::Choice => json!({ "type": "integer", "description": "The id of an option." }),
        FieldType::MultiChoice => json!({ "type": "array", "items": { "type": "integer" } }),
        FieldType::User => json!({ "type": "string", "format": "uuid" }),
        FieldType::LinkOne | FieldType::File => json!({ "type": "integer" }),
        FieldType::DynamicChoice => json!({
            "type": "integer",
            "description": "The id of a record of the field's source table that the field offers."
        }),
        FieldType::DynamicMultiChoice => json!({
            "type": "array",
            "items": { "type": "integer" },
            "description": "Ids of records of the field's source table that the field offers."
        }),
        FieldType::Signature => json!({
            "type": "integer",
            "description": "The id of a document (a PNG) the caller uploaded through the pages, as the signature pad of the record form sends it; the API itself has no upload."
        }),
        FieldType::Files => json!({ "type": "array", "items": { "type": "integer" } }),
        FieldType::RichText => json!({
            "type": "string",
            "description": "HTML; what is not on the allow-list of the user guide (\"Field types\") is taken out when it is written."
        }),
        FieldType::Location => json!({
            "type": "object",
            "description": "An address, a point (WGS 84, degrees), or both; latitude and longitude come together.",
            "properties": {
                "address": { "type": "string", "nullable": true },
                "lat": { "type": "number", "minimum": -90, "maximum": 90, "nullable": true },
                "lon": { "type": "number", "minimum": -180, "maximum": 180, "nullable": true }
            },
            "additionalProperties": false
        }),
        FieldType::Duration => json!({
            "type": "integer",
            "description": "Whole seconds, negative for a duration back in time.",
            "minimum": -no50kyear_core::format::DURATION_MAX,
            "maximum": no50kyear_core::format::DURATION_MAX
        }),
        FieldType::Appointment => json!({
            "type": "object",
            "description": "From the start up to (not including) the end, which is later.",
            "properties": {
                "start": { "type": "string", "format": "date-time" },
                "end": { "type": "string", "format": "date-time" }
            },
            "required": ["start", "end"],
            "additionalProperties": false
        }),
        FieldType::Color => json!({ "type": "string", "pattern": "^#[0-9a-f]{6}$" }),
        FieldType::Icon => json!({
            "type": "string",
            "enum": no50kyear_core::icon::ICONS.iter().map(|(name, _)| *name).collect::<Vec<_>>()
        }),
        _ => json!({ "type": "string" }),
    }
}

pub async fn document(mut caller: Caller) -> Result<Response, ApiError> {
    let catalog = caller.catalog.clone();
    let ws = catalog.workspace.id;
    let mut paths = Map::new();
    let mut schemas = Map::new();
    let error = json!({ "$ref": "#/components/responses/Error" });
    for app in catalog
        .apps()
        .iter()
        .filter(|a| a.visible_to(&caller.tokens))
    {
        for table in catalog
            .tables()
            .iter()
            .filter(|t| t.app_id == app.id && t.state == TableState::Active)
        {
            // A table the key may not read is not part of its API.
            let Ok(records) = Records::open(&mut caller.tx, &catalog, &table.internal_name).await
            else {
                continue;
            };
            let name = format!("{}_{}", app.internal_name, table.internal_name);
            let mut properties = Map::new();
            for field in records.readable() {
                let mut schema = value_schema(field.ty);
                schema["title"] = Json::String(field.name.clone());
                schema["nullable"] = Json::Bool(!field.required);
                if !records.may_write(field) {
                    schema["readOnly"] = Json::Bool(true);
                }
                properties.insert(field.internal_name.clone(), schema);
            }
            schemas.insert(
                name.clone(),
                json!({
                    "type": "object",
                    "title": table.name,
                    "properties": {
                        "id": { "type": "integer", "readOnly": true },
                        "rev": { "type": "integer", "readOnly": true },
                        "created_at": { "type": "string", "format": "date-time", "readOnly": true },
                        "updated_at": { "type": "string", "format": "date-time", "readOnly": true },
                        "fields": { "type": "object", "properties": properties },
                    },
                }),
            );
            let record = json!({ "$ref": format!("#/components/schemas/{name}") });
            let base = format!(
                "/api/v1/workspace/{ws}/modules/{}/tables/{}/records",
                app.internal_name, table.internal_name
            );
            let body = |schema: Json| json!({ "required": true, "content": { "application/json": { "schema": schema } } });
            let answer = |schema: Json| json!({ "description": "OK", "content": { "application/json": { "schema": schema } } });
            let tag = json!([table.name]);
            paths.insert(
                base.clone(),
                json!({
                    "get": {
                        "tags": tag, "summary": format!("List records of {}", table.name),
                        "parameters": [
                            { "name": "fields", "in": "query", "schema": { "type": "string" }, "description": "Internal names, comma-separated." },
                            { "name": "filter", "in": "query", "schema": { "type": "string" }, "description": "An expression (AST v1) as JSON or base64url." },
                            { "name": "where", "in": "query", "schema": { "type": "string" }, "description": "Fields equal to values: a JSON object of internal names and values in their JSON form, null for empty; with 'filter', both must hold." },
                            { "name": "sort", "in": "query", "schema": { "type": "string" }, "description": "Internal names, comma-separated; '-' in front for descending." },
                            { "name": "q", "in": "query", "schema": { "type": "string" }, "description": "Words to search for." },
                            { "name": "limit", "in": "query", "schema": { "type": "integer", "maximum": 500, "default": 50 } },
                            { "name": "after", "in": "query", "schema": { "type": "string" }, "description": "'next' of the page before." },
                            { "name": "offset", "in": "query", "schema": { "type": "integer", "minimum": 0, "maximum": 10000 }, "description": "Records left out before the page (since 1.3); not with 'after'." },
                        ],
                        "responses": { "200": answer(json!({ "type": "object", "properties": {
                            "records": { "type": "array", "items": record }, "next": { "type": "string", "nullable": true } } })), "default": error },
                    },
                    "post": {
                        "tags": tag, "summary": format!("Create records of {}", table.name),
                        "requestBody": body(json!({ "type": "object", "properties": { "fields": { "type": "object" } } })),
                        "responses": { "201": answer(record.clone()), "default": error },
                    },
                    "patch": {
                        "tags": tag, "summary": format!("Change several records of {}", table.name),
                        "requestBody": body(json!({ "type": "object", "properties": {
                            "records": { "type": "array", "items": { "type": "object" } }, "override": { "type": "boolean" } } })),
                        "responses": { "200": answer(json!({ "type": "object" })), "default": error },
                    },
                }),
            );
            let id = json!([{ "name": "record", "in": "path", "required": true, "schema": { "type": "integer" } }]);
            paths.insert(
                format!("{base}/{{record}}"),
                json!({
                    "parameters": id,
                    "get": { "tags": tag, "summary": "One record", "responses": { "200": answer(record.clone()), "default": error } },
                    "patch": {
                        "tags": tag, "summary": "Change a record",
                        "description": "Needs `_expected.rev` (409 if the record changed since) or `override`.",
                        "requestBody": body(json!({ "type": "object", "properties": {
                            "fields": { "type": "object" },
                            "_expected": { "type": "object", "properties": { "rev": { "type": "integer" } } },
                            "override": { "type": "boolean" } } })),
                        "responses": { "200": answer(record.clone()), "default": error },
                    },
                    "delete": {
                        "tags": tag, "summary": "Delete a record",
                        "parameters": [
                            { "name": "rev", "in": "query", "schema": { "type": "integer" } },
                            { "name": "override", "in": "query", "schema": { "type": "boolean" } },
                        ],
                        "responses": { "204": { "description": "Deleted" }, "default": error },
                    },
                }),
            );
            paths.insert(
                format!("{base}/{{record}}/print/{{layout}}"),
                json!({ "get": {
                    "tags": tag, "summary": "A record through a print layout, as a PDF",
                    "parameters": [
                        { "name": "record", "in": "path", "required": true, "schema": { "type": "integer" } },
                        { "name": "layout", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "attach", "in": "query", "schema": { "type": "boolean" }, "description": "The PDFs the record holds after the document." },
                    ],
                    "responses": { "200": { "description": "The PDF", "content": { "application/pdf": { "schema": { "type": "string", "format": "binary" } } } }, "default": error },
                } }),
            );
            let tables = format!(
                "/api/v1/workspace/{ws}/modules/{}/tables/{}",
                app.internal_name, table.internal_name
            );
            paths.insert(
                format!("{tables}/views"),
                json!({ "get": {
                    "tags": tag, "summary": format!("The saved views of {}", table.name),
                    "responses": { "200": answer(json!({ "type": "object" })), "default": error },
                } }),
            );
            paths.insert(
                format!("{tables}/views/{{view}}/records"),
                json!({ "get": {
                    "tags": tag, "summary": "The records a view shows: its filter, order and columns",
                    "parameters": [
                        { "name": "view", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "limit", "in": "query", "schema": { "type": "integer", "maximum": 500, "default": 50 } },
                        { "name": "after", "in": "query", "schema": { "type": "string" }, "description": "'next' of the page before." },
                    ],
                    "responses": { "200": answer(json!({ "type": "object", "properties": {
                        "records": { "type": "array", "items": record }, "next": { "type": "string", "nullable": true } } })), "default": error },
                } }),
            );
            paths.insert(
                format!("{tables}/views/{{view}}/print/{{layout}}"),
                json!({ "get": {
                    "tags": tag, "summary": "A report: the records a view shows, each through a print layout, as one PDF (since 1.3)",
                    "description": "At most 200 records; a view's filter narrows it.",
                    "parameters": [
                        { "name": "view", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "layout", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "attach", "in": "query", "schema": { "type": "boolean" }, "description": "The PDFs each record holds after its document." },
                    ],
                    "responses": { "200": { "description": "The PDF", "content": { "application/pdf": { "schema": { "type": "string", "format": "binary" } } } }, "default": error },
                } }),
            );
            paths.insert(
                format!("{base}/{{record}}/restore"),
                json!({ "parameters": id, "post": {
                    "tags": tag, "summary": "Bring a deleted record back as a new record",
                    "description": "From the values its deletion kept in the history (administrators read it). 409 if the record is not deleted.",
                    "responses": { "201": answer(record.clone()), "default": error },
                } }),
            );
            paths.insert(
                format!("{base}/upsert"),
                json!({ "post": {
                    "tags": tag, "summary": "Create or change records by a unique field",
                    "requestBody": body(json!({ "type": "object", "required": ["key", "records"], "properties": {
                        "key": { "type": "string" }, "records": { "type": "array", "items": { "type": "object" } } } })),
                    "responses": { "200": answer(json!({ "type": "object" })), "default": error },
                } }),
            );
            paths.insert(
                format!("{base}/changes"),
                json!({ "get": {
                    "tags": tag, "summary": "What happened to the records, newest first",
                    "parameters": [
                        { "name": "since", "in": "query", "schema": { "type": "string", "format": "date-time" } },
                        { "name": "after", "in": "query", "schema": { "type": "string" } },
                        { "name": "limit", "in": "query", "schema": { "type": "integer", "maximum": 200, "default": 100 } },
                    ],
                    "responses": { "200": answer(json!({ "type": "object" })), "default": error },
                } }),
            );
            paths.insert(
                format!("{base}/import/csv"),
                json!({ "post": {
                    "tags": tag, "summary": "Import a CSV file",
                    "parameters": [
                        { "name": "mode", "in": "query", "schema": { "type": "string", "enum": ["append", "update", "upsert"] } },
                        { "name": "key", "in": "query", "schema": { "type": "string" } },
                        { "name": "style", "in": "query", "schema": { "type": "string", "enum": ["en", "de"] } },
                        { "name": "dry_run", "in": "query", "schema": { "type": "boolean" } },
                        { "name": "skip_rejected", "in": "query", "schema": { "type": "boolean" } },
                    ],
                    "requestBody": { "required": true, "content": { "text/csv": { "schema": { "type": "string" } } } },
                    "responses": { "200": answer(json!({ "type": "object" })), "default": error },
                } }),
            );
        }
    }
    // Scripts and pages of the modules (release 1.3).
    for app in catalog
        .apps()
        .iter()
        .filter(|a| a.visible_to(&caller.tokens))
    {
        let root = format!("/api/v1/workspace/{ws}/modules/{}", app.internal_name);
        let tag = json!(["Scripts and pages"]);
        let object = json!({ "description": "OK", "content": { "application/json": { "schema": { "type": "object" } } } });
        let named = |name: &str| json!({ "name": name, "in": "path", "required": true, "schema": { "type": "string" } });
        paths.insert(
            format!("{root}/scripts"),
            json!({ "get": { "tags": tag, "summary": "The published scripts of the module", "responses": { "200": object, "default": error } } }),
        );
        paths.insert(
            format!("{root}/scripts/{{script}}"),
            json!({ "get": { "tags": tag, "summary": "A published script with its source", "parameters": [named("script")], "responses": { "200": object, "default": error } } }),
        );
        paths.insert(
            format!("{root}/scripts/{{script}}/run"),
            json!({ "post": {
                "tags": tag, "summary": "Run a server script as the key",
                "description": "The body is the script's input; the answer is {\"result\": what it returns}. What it throws undoes its writes.",
                "parameters": [named("script")],
                "requestBody": { "content": { "application/json": { "schema": {} } } },
                "responses": { "200": object, "default": error },
            } }),
        );
        paths.insert(
            format!("{root}/pages"),
            json!({ "get": { "tags": tag, "summary": "The pages of the module the key may open", "responses": { "200": object, "default": error } } }),
        );
        paths.insert(
            format!("{root}/pages/{{page}}"),
            json!({ "get": { "tags": tag, "summary": "A page with its components and their settings", "parameters": [named("page")], "responses": { "200": object, "default": error } } }),
        );
    }
    // Files (release 1.2): an upload, then its number in a file field.
    paths.insert(
        format!("/api/v1/workspace/{ws}/files"),
        json!({ "post": {
            "tags": ["Files"], "summary": "Upload a file",
            "parameters": [{ "name": "name", "in": "query", "required": true, "schema": { "type": "string" } }],
            "requestBody": { "required": true, "content": { "application/octet-stream": { "schema": { "type": "string", "format": "binary" } } } },
            "responses": { "201": { "description": "Its number, name, type and size", "content": { "application/json": { "schema": { "type": "object" } } } }, "default": error },
        } }),
    );
    paths.insert(
        format!("/api/v1/workspace/{ws}/files/{{file}}"),
        json!({ "get": {
            "tags": ["Files"], "summary": "Download a file the key may have",
            "parameters": [{ "name": "file", "in": "path", "required": true, "schema": { "type": "integer" } }],
            "responses": { "200": { "description": "The content" }, "default": error },
        } }),
    );
    // The structure API (plan 6.6), for a key that may use it.
    if caller.scopes.iter().any(|s| s == "structure") {
        let tag = json!(["Structure"]);
        let body = json!({ "required": true, "content": { "application/json": { "schema": { "type": "object" } } } });
        let plan = json!({ "description": "Done, with its plan", "content": { "application/json": { "schema": { "type": "object" } } } });
        let confirm = json!({ "name": "confirm", "in": "query", "schema": { "type": "boolean" } });
        let conflict = json!({ "description": "A destructive change that was not confirmed; nothing changed. The answer has the plan." });
        let changes = |summary: &str, method: &str, with_body: bool, query: bool| {
            let mut op = json!({ "tags": tag, "summary": summary, "responses": { "200": plan, "409": conflict, "default": error } });
            if with_body {
                op["requestBody"] = body.clone();
            }
            if query {
                op["parameters"] = json!([confirm]);
            }
            json!({ method: op })
        };
        let root = format!("/api/v1/workspace/{ws}");
        let merge = |paths: &mut Map<String, Json>, path: String, more: Json| {
            let entry = paths.entry(path).or_insert_with(|| json!({}));
            if let (Some(entry), Some(more)) = (entry.as_object_mut(), more.as_object()) {
                entry.extend(more.clone());
            }
        };
        merge(
            &mut paths,
            root.clone(),
            changes("Rename the workspace", "patch", true, false),
        );
        merge(
            &mut paths,
            format!("{root}/modules"),
            changes("Make a module", "post", true, false),
        );
        merge(
            &mut paths,
            format!("{root}/modules/{{module}}"),
            changes("Rename a module", "patch", true, false),
        );
        merge(
            &mut paths,
            format!("{root}/modules/{{module}}"),
            changes("Delete a module that has no tables", "delete", false, false),
        );
        merge(
            &mut paths,
            format!("{root}/modules/{{module}}/tables"),
            changes("Make a table", "post", true, false),
        );
        let table = format!("{root}/modules/{{module}}/tables/{{table}}");
        merge(
            &mut paths,
            table.clone(),
            changes("Rename a table", "patch", true, false),
        );
        merge(
            &mut paths,
            table.clone(),
            changes(
                "Put a table in the trash (destructive)",
                "delete",
                false,
                true,
            ),
        );
        merge(
            &mut paths,
            format!("{table}/fields"),
            changes("Add a field", "post", true, false),
        );
        merge(
            &mut paths,
            format!("{table}/fields/{{field}}"),
            changes(
                "Change a field (\"confirm\": true for a destructive change)",
                "patch",
                true,
                false,
            ),
        );
        merge(
            &mut paths,
            format!("{table}/fields/{{field}}"),
            changes(
                "Put a field in the trash (destructive)",
                "delete",
                false,
                true,
            ),
        );
    }
    // The MCP server (plan 5.9 f), for a key that may use it.
    if caller.scopes.iter().any(|s| s == "mcp") {
        paths.insert(
            format!("/api/v1/workspace/{ws}/mcp"),
            json!({ "post": {
                "tags": ["MCP"],
                "summary": "Model Context Protocol (streamable HTTP, JSON-RPC 2.0): initialize, tools/list, tools/call",
                "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object" } } } },
                "responses": {
                    "200": { "description": "The JSON-RPC answer", "content": { "application/json": { "schema": { "type": "object" } } } },
                    "202": { "description": "A notification was taken" },
                    "default": error,
                },
            } }),
        );
    }
    let document = json!({
        "openapi": "3.0.3",
        "info": { "title": catalog.workspace.name, "version": catalog.workspace.structure_rev.to_string() },
        "security": [{ "key": [] }],
        "paths": paths,
        "components": {
            "securitySchemes": { "key": { "type": "http", "scheme": "bearer" } },
            "schemas": schemas,
            "responses": { "Error": {
                "description": "An error",
                "content": { "application/json": { "schema": { "type": "object", "properties": { "error": {
                    "type": "object",
                    "properties": {
                        "message": { "type": "string" },
                        "code": { "type": "string" },
                        "fields": { "type": "array", "items": { "type": "object" } },
                        "request_id": { "type": "string" },
                    } } } } } },
            } },
        },
    });
    Ok(axum::Json(document).into_response())
}
