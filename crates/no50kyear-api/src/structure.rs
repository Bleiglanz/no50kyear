// SPDX-License-Identifier: MIT OR Apache-2.0

//! The structure API (plan 6.6, step6-goal.md Q19): the workspace, its
//! modules (apps), tables and fields changed through the same services as
//! the builder pages — `no50kyear-ddl::structure` and the DDL engine.
//!
//! * Only a key with the scope `structure`, of an administrator.
//! * Every change of a table or field answers with its plan: `instant`,
//!   `scan`, `rewrite` or `destructive`. A destructive one is made only
//!   when the request says so (`"confirm": true`, or `?confirm=true` for a
//!   deletion); without it the answer is 409 with the plan, and nothing
//!   changed.
//! * A field is described as the schema answers show it: `name`,
//!   `internal_name`, `type`, `required`, `unique`, `indexed`,
//!   `searchable`, `default`, `options` (labels) and, for a link, `link`
//!   (`table`, `many_to_many`, `reverse_name`, `on_delete`). A change names
//!   only what changes.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use no50kyear_core::catalog::{FieldType, OnDelete};
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use no50kyear_ddl::engine::{
    self, Change, Class, FieldInput, LinkInput, OptionInput, Plan, TableInput,
};
use no50kyear_ddl::structure::{self, AppInput, WorkspaceInput};
use serde::Deserialize;
use serde_json::{Value as Json, json};

use crate::{Answer, ApiState, Caller};

#[derive(Deserialize, Default)]
pub struct Confirm {
    #[serde(default)]
    confirm: bool,
}

/// The caller may change the structure: a key with the scope, of an
/// administrator of the workspace.
fn allowed(caller: &Caller) -> Result<(), Error> {
    if !caller.scopes.iter().any(|s| s == "structure") {
        return Err(
            Error::new(ErrorKind::Forbidden, "api.scope_needed").param("scope", "structure")
        );
    }
    if !caller.tokens.iter().any(|t| t == "admin") {
        return Err(Error::new(ErrorKind::Forbidden, "structure.forbidden"));
    }
    Ok(())
}

fn bad(part: &str) -> Error {
    Error::new(ErrorKind::BadRequest, "api.structure_not_valid").param("part", part)
}

fn plan_json(plan: &Plan) -> Json {
    let class = match plan.class {
        Class::Instant => "instant",
        Class::Scan => "scan",
        Class::Rewrite => "rewrite",
        Class::Destructive => "destructive",
    };
    json!({ "class": class, "statements": plan.statements.len(), "unconvertible": plan.unconvertible })
}

/// Plans a change; applies it unless it is destructive and not confirmed.
async fn change(state: &ApiState, caller: Caller, change: Change, confirm: bool) -> Answer {
    allowed(&caller).map_err(|e| caller.fail(e))?;
    // What is made answers 201, as a new module does (PROGRESS Q162 b).
    let status = match change {
        Change::CreateTable { .. } | Change::AddField { .. } => StatusCode::CREATED,
        _ => StatusCode::OK,
    };
    let Caller {
        principal,
        tx,
        catalog,
        locale,
        request_id,
        ..
    } = caller;
    // The engine works on its own connection, as the caller.
    drop(tx);
    let fail = |e: Error| crate::ApiError(e, locale, request_id.clone());
    let workspace = catalog.workspace.id;
    let plan = engine::plan(&state.db, &principal, workspace, &change)
        .await
        .map_err(&fail)?;
    if plan.class == Class::Destructive && !confirm {
        let message = no50kyear_core::i18n::t(locale, "error.structure.confirmation_needed");
        return Ok((
            StatusCode::CONFLICT,
            axum::Json(json!({
                "error": { "code": "structure.confirmation_needed", "message": message },
                "plan": plan_json(&plan),
            })),
        )
            .into_response());
    }
    let applied = engine::apply(&state.db, &principal, workspace, &change, confirm)
        .await
        .map_err(&fail)?;
    Ok((
        status,
        axum::Json(json!({
            "plan": plan_json(&applied.plan),
            "table": applied.table,
            "field": applied.field,
        })),
    )
        .into_response())
}

/// The table `table` of the module `app` of the address: the scope is
/// asked first, so a key without it learns nothing of what is there, and a
/// table of another module is not found (PROGRESS Q162 b).
fn table_of<'c>(
    caller: &'c Caller,
    app: &str,
    table: &str,
) -> Result<&'c no50kyear_core::catalog::Table, crate::ApiError> {
    allowed(caller).map_err(|e| caller.fail(e))?;
    let app_id = caller
        .catalog
        .apps()
        .iter()
        .find(|a| a.internal_name == app)
        .map(|a| a.id);
    caller
        .catalog
        .table(table)
        .filter(|t| Some(t.app_id) == app_id)
        .ok_or_else(|| {
            caller.fail(Error::new(ErrorKind::NotFound, "table.not_found").param("table", table))
        })
}

fn text<'b>(body: &'b Json, name: &str) -> Result<Option<&'b str>, Error> {
    match body.get(name) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(s)) => Ok(Some(s)),
        Some(_) => Err(bad(name)),
    }
}

fn flag(body: &Json, name: &str) -> Result<Option<bool>, Error> {
    match body.get(name) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(bad(name)),
    }
}

/// A field as a request describes it, on top of `base`.
fn field_input(body: &Json, mut base: FieldInput) -> Result<FieldInput, Error> {
    if !body.is_object() {
        return Err(bad("body"));
    }
    if let Some(name) = text(body, "name")? {
        base.name = name.to_string();
    }
    if let Some(internal) = text(body, "internal_name")? {
        base.internal_name = internal.to_string();
    }
    if let Some(ty) = text(body, "type")? {
        base.ty = FieldType::parse(ty).ok_or_else(|| {
            Error::not_valid(vec![FieldError::new("type", "field.type_not_valid")])
        })?;
    }
    if let Some(v) = flag(body, "required")? {
        base.required = v;
    }
    if let Some(v) = flag(body, "unique")? {
        base.unique = v;
    }
    if let Some(v) = flag(body, "indexed")? {
        base.indexed = v;
    }
    if let Some(v) = flag(body, "searchable")? {
        base.searchable = v;
    }
    if let Some(default) = body.get("default") {
        base.default = Some(default.clone()).filter(|d| !d.is_null());
    }
    if let Some(options) = body.get("options") {
        let labels = options.as_array().ok_or_else(|| bad("options"))?;
        base.options = Some(
            labels
                .iter()
                .map(|l| {
                    l.as_str()
                        .map(OptionInput::new)
                        .ok_or_else(|| bad("options"))
                })
                .collect::<Result<_, _>>()?,
        );
    }
    if let Some(link) = body.get("link").filter(|l| !l.is_null()) {
        let target = text(link, "table")?.unwrap_or("");
        base.link = Some(LinkInput {
            target: target.to_string(),
            many_to_many: flag(link, "many_to_many")?.unwrap_or(false),
            on_delete: match text(link, "on_delete")? {
                None => OnDelete::Restrict,
                Some(on) => OnDelete::parse(on).ok_or_else(|| bad("link.on_delete"))?,
            },
            reverse_name: text(link, "reverse_name")?.unwrap_or("").to_string(),
        });
    }
    Ok(base)
}

/// `PATCH /api/v1/workspace/{ws}`: its name.
pub async fn update_workspace(
    State(state): State<ApiState>,
    caller: Caller,
    axum::Json(body): axum::Json<Json>,
) -> Answer {
    allowed(&caller).map_err(|e| caller.fail(e))?;
    let current = &caller.catalog.workspace;
    let input = WorkspaceInput {
        name: text(&body, "name")
            .map_err(|e| caller.fail(e))?
            .unwrap_or(&current.name)
            .to_string(),
        internal_name: text(&body, "internal_name")
            .map_err(|e| caller.fail(e))?
            .unwrap_or(&current.internal_name)
            .to_string(),
        main_locale: current.settings.main_locale.clone(),
        icon: current.settings.icon.clone(),
        color: current.settings.color.clone(),
    };
    let changed = structure::update_workspace(&state.db, &caller.principal, current.id, input)
        .await
        .map_err(|e| caller.fail(e))?;
    Ok(
        axum::Json(json!({ "name": changed.name, "internal_name": changed.internal_name }))
            .into_response(),
    )
}

/// `POST /api/v1/workspace/{ws}/modules`: a new module (app).
pub async fn create_module(
    State(state): State<ApiState>,
    caller: Caller,
    axum::Json(body): axum::Json<Json>,
) -> Answer {
    allowed(&caller).map_err(|e| caller.fail(e))?;
    let input = AppInput {
        name: text(&body, "name")
            .map_err(|e| caller.fail(e))?
            .unwrap_or("")
            .to_string(),
        internal_name: text(&body, "internal_name")
            .map_err(|e| caller.fail(e))?
            .unwrap_or("")
            .to_string(),
        ..AppInput::default()
    };
    let made = structure::create_app(
        &state.db,
        &caller.principal,
        caller.catalog.workspace.id,
        input,
    )
    .await
    .map_err(|e| caller.fail(e))?;
    Ok((StatusCode::CREATED, axum::Json(json!({ "module": made }))).into_response())
}

/// `PATCH /api/v1/workspace/{ws}/modules/{app}`: its name.
pub async fn update_module(
    State(state): State<ApiState>,
    caller: Caller,
    Path((_, app)): Path<(String, String)>,
    axum::Json(body): axum::Json<Json>,
) -> Answer {
    allowed(&caller).map_err(|e| caller.fail(e))?;
    let current = caller
        .catalog
        .apps()
        .iter()
        .find(|a| a.internal_name == app)
        .ok_or_else(|| {
            caller.fail(Error::new(ErrorKind::NotFound, "app.not_found").param("app", &app))
        })?;
    let input = AppInput {
        name: text(&body, "name")
            .map_err(|e| caller.fail(e))?
            .unwrap_or(&current.name)
            .to_string(),
        internal_name: text(&body, "internal_name")
            .map_err(|e| caller.fail(e))?
            .unwrap_or(&current.internal_name)
            .to_string(),
        icon: current.icon.clone(),
        color: current.color.clone(),
        hidden: current.hidden,
        nav_hidden: current.nav_hidden,
        access_roles: current.access_roles.clone(),
        translations: Vec::new(),
    };
    let changed = structure::update_app(
        &state.db,
        &caller.principal,
        caller.catalog.workspace.id,
        &app,
        input,
    )
    .await
    .map_err(|e| caller.fail(e))?;
    Ok(axum::Json(json!({ "module": changed })).into_response())
}

/// `DELETE /api/v1/workspace/{ws}/modules/{app}`
pub async fn delete_module(
    State(state): State<ApiState>,
    caller: Caller,
    Path((_, app)): Path<(String, String)>,
) -> Answer {
    allowed(&caller).map_err(|e| caller.fail(e))?;
    structure::delete_app(
        &state.db,
        &caller.principal,
        caller.catalog.workspace.id,
        &app,
    )
    .await
    .map_err(|e| caller.fail(e))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST …/modules/{app}/tables`: a new table.
pub async fn create_table(
    State(state): State<ApiState>,
    caller: Caller,
    Path((_, app)): Path<(String, String)>,
    axum::Json(body): axum::Json<Json>,
) -> Answer {
    let table = TableInput {
        name: text(&body, "name")
            .map_err(|e| caller.fail(e))?
            .unwrap_or("")
            .to_string(),
        internal_name: text(&body, "internal_name")
            .map_err(|e| caller.fail(e))?
            .unwrap_or("")
            .to_string(),
        icon: None,
        display_field: None,
        attachments: None,
    };
    let confirm = flag(&body, "confirm")
        .map_err(|e| caller.fail(e))?
        .unwrap_or(false);
    change(&state, caller, Change::CreateTable { app, table }, confirm).await
}

/// `PATCH …/tables/{table}`: its name and internal name.
pub async fn update_table(
    State(state): State<ApiState>,
    caller: Caller,
    Path((_, app, table)): Path<(String, String, String)>,
    axum::Json(body): axum::Json<Json>,
) -> Answer {
    let current = table_of(&caller, &app, &table)?;
    let input = TableInput {
        name: text(&body, "name")
            .map_err(|e| caller.fail(e))?
            .unwrap_or(&current.name)
            .to_string(),
        internal_name: text(&body, "internal_name")
            .map_err(|e| caller.fail(e))?
            .unwrap_or(&current.internal_name)
            .to_string(),
        icon: current.icon.clone(),
        display_field: None,
        attachments: None,
    };
    let confirm = flag(&body, "confirm")
        .map_err(|e| caller.fail(e))?
        .unwrap_or(false);
    change(
        &state,
        caller,
        Change::UpdateTable { table, input },
        confirm,
    )
    .await
}

/// `DELETE …/tables/{table}`: to the trash; destructive.
pub async fn trash_table(
    State(state): State<ApiState>,
    caller: Caller,
    Path((_, app, table)): Path<(String, String, String)>,
    Query(confirm): Query<Confirm>,
) -> Answer {
    table_of(&caller, &app, &table)?;
    change(
        &state,
        caller,
        Change::TrashTable { table },
        confirm.confirm,
    )
    .await
}

/// `POST …/tables/{table}/fields`: a new field.
pub async fn create_field(
    State(state): State<ApiState>,
    caller: Caller,
    Path((_, app, table)): Path<(String, String, String)>,
    axum::Json(body): axum::Json<Json>,
) -> Answer {
    table_of(&caller, &app, &table)?;
    let field =
        field_input(&body, FieldInput::new("", FieldType::Text)).map_err(|e| caller.fail(e))?;
    if text(&body, "type").map_err(|e| caller.fail(e))?.is_none() {
        return Err(caller.fail(bad("type")));
    }
    let confirm = flag(&body, "confirm")
        .map_err(|e| caller.fail(e))?
        .unwrap_or(false);
    change(&state, caller, Change::AddField { table, field }, confirm).await
}

/// `PATCH …/tables/{table}/fields/{field}`: what the request names changes.
pub async fn update_field(
    State(state): State<ApiState>,
    caller: Caller,
    Path((_, app, table, field)): Path<(String, String, String, String)>,
    axum::Json(body): axum::Json<Json>,
) -> Answer {
    let missing = || Error::new(ErrorKind::NotFound, "field.not_found");
    let current = table_of(&caller, &app, &table)?
        .field(&field)
        .ok_or_else(|| caller.fail(missing()))?;
    let base = FieldInput {
        name: current.name.clone(),
        internal_name: current.internal_name.clone(),
        ty: current.ty,
        required: current.required,
        unique: current.unique_values,
        indexed: current.indexed,
        searchable: current.searchable,
        default: current.default_value.clone(),
        options: None,
        // The table a link leads to is fixed; what happens on deletion stays.
        link: current
            .link
            .as_ref()
            .filter(|_| current.ty == FieldType::LinkOne)
            .map(|_| LinkInput {
                on_delete: current
                    .link
                    .as_ref()
                    .and_then(|l| caller.catalog.relation(l.relation_id))
                    .map_or(OnDelete::Restrict, |r| r.on_delete),
                ..LinkInput::to("")
            }),
        roles: None,
        settings: None,
    };
    let input = field_input(&body, base).map_err(|e| caller.fail(e))?;
    let confirm = flag(&body, "confirm")
        .map_err(|e| caller.fail(e))?
        .unwrap_or(false);
    change(
        &state,
        caller,
        Change::UpdateField {
            table,
            field,
            input,
        },
        confirm,
    )
    .await
}

/// `DELETE …/tables/{table}/fields/{field}`: to the trash; destructive.
pub async fn trash_field(
    State(state): State<ApiState>,
    caller: Caller,
    Path((_, app, table, field)): Path<(String, String, String, String)>,
    Query(confirm): Query<Confirm>,
) -> Answer {
    table_of(&caller, &app, &table)?;
    change(
        &state,
        caller,
        Change::TrashField { table, field },
        confirm.confirm,
    )
    .await
}
