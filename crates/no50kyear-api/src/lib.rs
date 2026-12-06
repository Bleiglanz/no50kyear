// SPDX-License-Identifier: MIT OR Apache-2.0

//! The REST API of a workspace (`/api/v1/workspace/{ws}/…`, ADR 7).
//!
//! No business logic: a request is a key that says who is asking, a
//! transaction as that principal, and the same services the pages call —
//! so the rules of a table, the permissions of its fields and the limits
//! of an app hold here exactly as they do there.
//!
//! A caller is an API key in the `Authorization: Bearer …` header, valid
//! in one workspace. Cookies are not looked at: a browser session is not
//! a caller of the API, and so nothing here needs a CSRF token. The one
//! exception is [`browser_router`]: some of the same handlers for the
//! scripts of pages (`/_nx/…`), where the web server's session and CSRF
//! middleware put the session in as the caller.
//!
//! Answers are JSON. An error is `{"error": {"message", "code", …}}` with
//! the status ADR 9 gives its kind.

mod ai;
mod connections;
mod files;
mod http;
mod inbound;
mod mcp;
mod openapi;
pub mod print;
mod records;
mod scripts;
mod structure;
mod views;

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{FromRequestParts, Path};
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use governor::clock::{Clock, DefaultClock};
use governor::{DefaultKeyedRateLimiter, Quota, RateLimiter};
use no50kyear_auth::{Auth, Principal};
use no50kyear_catalog::{CatalogCache, Db};
use no50kyear_core::catalog::{App, FieldState, Table, TableState, WorkspaceCatalog};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n::{self, Locale};
use serde_json::{Value as Json, json};
use sqlx::{Postgres, Transaction};

/// Requests a key may make in a minute, and at once.
const PER_MINUTE: u32 = 600;
const BURST: u32 = 100;
/// Calls an inbound webhook takes in a minute, and at once.
const HOOK_PER_MINUTE: u32 = 60;
const HOOK_BURST: u32 = 20;

/// What the API needs of the process.
#[derive(Clone)]
pub struct ApiState {
    pub db: Db,
    pub auth: Arc<Auth>,
    pub catalog: Arc<CatalogCache>,
    /// What `nx.http` of page scripts may reach; nothing unless set.
    pub outbound: Arc<no50kyear_script::http::Outbound>,
    /// The instance key that opens connector credentials (plan 8.1).
    pub key: Option<Arc<no50kyear_core::seal::Key>>,
    /// The language model of `nx.ai` (plan 5.9 e), if the instance has one.
    pub ai: Option<Arc<no50kyear_script::ai::Provider>>,
    /// The store of uploaded files (release 1.2: uploads, downloads and
    /// printing through the API); None: those answer `file.no_store`.
    pub files: Option<Arc<no50kyear_files::Files>>,
    limiter: Arc<DefaultKeyedRateLimiter<uuid::Uuid>>,
    /// Calls of each inbound webhook (plan 6.4c).
    pub(crate) hooks: Arc<DefaultKeyedRateLimiter<i64>>,
}

impl ApiState {
    pub fn new(db: Db, auth: Arc<Auth>, catalog: Arc<CatalogCache>) -> ApiState {
        let quota = Quota::with_period(Duration::from_secs(60) / PER_MINUTE)
            .expect("a period above zero")
            .allow_burst(NonZeroU32::new(BURST).expect("above zero"));
        ApiState {
            db,
            auth,
            catalog,
            outbound: Arc::new(no50kyear_script::http::Outbound::none()),
            key: None,
            ai: None,
            files: None,
            limiter: Arc::new(RateLimiter::keyed(quota)),
            hooks: Arc::new(RateLimiter::keyed(
                Quota::per_minute(NonZeroU32::new(HOOK_PER_MINUTE).expect("above zero"))
                    .allow_burst(NonZeroU32::new(HOOK_BURST).expect("above zero")),
            )),
        }
    }

    /// The instance key (`instance.key_file`).
    pub fn with_key(mut self, key: Option<Arc<no50kyear_core::seal::Key>>) -> ApiState {
        self.key = key;
        self
    }

    /// The store of uploaded files.
    pub fn with_files(mut self, files: Arc<no50kyear_files::Files>) -> ApiState {
        self.files = Some(files);
        self
    }

    /// The language model of `nx.ai`.
    pub fn with_ai(mut self, ai: Option<Arc<no50kyear_script::ai::Provider>>) -> ApiState {
        self.ai = ai;
        self
    }

    /// The addresses `nx.http` may call (`scripts.http_allow`).
    pub fn with_outbound(mut self, outbound: Arc<no50kyear_script::http::Outbound>) -> ApiState {
        self.outbound = outbound;
        self
    }
}

/// The routes of the API. They carry their own authentication; the web
/// server puts them beside its pages, outside its session middleware.
pub fn router(state: ApiState) -> Router {
    let table = "/api/v1/workspace/{ws}/modules/{app}/tables/{table}";
    Router::new()
        .route(
            "/api/v1/workspace/{ws}",
            get(workspace).patch(structure::update_workspace),
        )
        .route(
            "/api/v1/workspace/{ws}/mcp",
            get(mcp::no_stream).post(mcp::call),
        )
        .route(
            "/api/v1/workspace/{ws}/openapi.json",
            get(openapi::document),
        )
        .route(
            "/api/v1/workspace/{ws}/modules",
            get(modules).post(structure::create_module),
        )
        .route(
            "/api/v1/workspace/{ws}/modules/{app}",
            patch(structure::update_module).delete(structure::delete_module),
        )
        .route(
            "/api/v1/workspace/{ws}/modules/{app}/tables",
            get(tables).post(structure::create_table),
        )
        .route(
            table,
            get(schema)
                .patch(structure::update_table)
                .delete(structure::trash_table),
        )
        .route(&format!("{table}/fields"), post(structure::create_field))
        .route(
            &format!("{table}/fields/{{field}}"),
            patch(structure::update_field).delete(structure::trash_field),
        )
        .route(
            &format!("{table}/records"),
            get(records::list)
                .post(records::create)
                .patch(records::change_many),
        )
        .route(&format!("{table}/records/upsert"), post(records::upsert))
        .route(
            "/hooks/{ws}/{app}/{name}",
            post(inbound::receive).layer(axum::extract::DefaultBodyLimit::max(
                no50kyear_records::inbound::BODY_MAX + 1,
            )),
        )
        .route(&format!("{table}/records/changes"), get(records::changes))
        .route(
            &format!("{table}/records/import/csv"),
            post(records::import_csv),
        )
        .route(
            &format!("{table}/records/{{record}}"),
            get(records::one)
                .patch(records::change)
                .delete(records::delete),
        )
        .route(
            &format!("{table}/records/{{record}}/restore"),
            post(records::restore_deleted),
        )
        .route(
            &format!("{table}/records/{{record}}/print/{{layout}}"),
            get(views::print),
        )
        .route(&format!("{table}/views"), get(views::list))
        .route(
            &format!("{table}/views/{{view}}/records"),
            get(views::records),
        )
        .route(
            &format!("{table}/views/{{view}}/print/{{layout}}"),
            get(views::report),
        )
        // Release 1.3: scripts and pages of an app.
        .route(
            "/api/v1/workspace/{ws}/modules/{app}/scripts",
            get(scripts::list),
        )
        .route(
            "/api/v1/workspace/{ws}/modules/{app}/scripts/{script}",
            get(scripts::one),
        )
        .route(
            "/api/v1/workspace/{ws}/modules/{app}/scripts/{script}/run",
            post(scripts::run),
        )
        .route(
            "/api/v1/workspace/{ws}/modules/{app}/pages",
            get(scripts::pages),
        )
        .route(
            "/api/v1/workspace/{ws}/modules/{app}/pages/{page}",
            get(scripts::page),
        )
        .route("/api/v1/workspace/{ws}/files", post(files::upload))
        .route("/api/v1/workspace/{ws}/files/{file}", get(files::download))
        .with_state(state)
}

/// The records of the tables of a workspace for the scripts of a page
/// (plan 5.5, ADR 7: `/_nx/w/{ws}/…`): the same handlers as the API, with
/// the visitor's browser session as the caller instead of a key. The web
/// server mounts them inside its session and CSRF middleware, which puts a
/// [`BrowserCaller`] into each request; without one nothing here answers.
pub fn browser_router(state: ApiState) -> Router {
    let table = "/_nx/w/{ws}/a/{app}/t/{table}";
    Router::new()
        .route(table, get(schema))
        .route(
            &format!("{table}/records"),
            get(records::list).post(records::create),
        )
        .route(
            &format!("{table}/records/{{record}}"),
            get(records::one)
                .patch(records::change)
                .delete(records::delete),
        )
        .route(
            "/_nx/w/{ws}/a/{app}/connections/{connection}/{action}",
            post(connections::invoke).layer(axum::extract::DefaultBodyLimit::max(
                no50kyear_script::http::MAX_BYTES + 64 * 1024,
            )),
        )
        .route("/_nx/w/{ws}/a/{app}/ai", post(ai::call))
        .route(
            "/_nx/w/{ws}/a/{app}/http",
            post(http::call).layer(axum::extract::DefaultBodyLimit::max(
                no50kyear_script::http::MAX_BYTES + 64 * 1024,
            )),
        )
        .with_state(state)
}

/// Who a request of a page script comes from: the principal of the browser
/// session, which the session middleware of the web server found.
#[derive(Clone)]
pub struct BrowserCaller {
    pub principal: Principal,
    pub locale: Locale,
}

/// An error as an answer: the status of its kind, its message in the
/// language of the key, and what a program needs to tell errors apart.
pub(crate) struct ApiError(pub Error, pub Locale, pub String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let ApiError(error, locale, request_id) = self;
        let params =
            |pairs: &[(&'static str, String)]| -> Vec<(&'static str, String)> { pairs.to_vec() };
        let fields: Vec<Json> = error
            .fields
            .iter()
            .map(|f| {
                json!({
                    "field": f.field,
                    "record": f.record,
                    "code": f.code,
                    "message": i18n::message(locale, &f.message_key(), &params(&f.params)),
                })
            })
            .collect();
        let message = if error.kind == ErrorKind::Internal {
            // The cause is in the log, under this number.
            tracing::error!(error = ?error, "API request failed");
            i18n::t_with(
                locale,
                "error.internal",
                &[("request_id", request_id.clone())],
            )
        } else {
            i18n::message(locale, &error.message_key(), &params(&error.params))
                .unwrap_or_else(|| error.code.to_string())
        };
        let mut body = json!({ "error": { "message": message, "code": error.code } });
        if !fields.is_empty() {
            body["error"]["fields"] = Json::Array(fields);
        }
        if !request_id.is_empty() {
            body["error"]["request_id"] = Json::String(request_id);
        }
        let status =
            StatusCode::from_u16(error.kind.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let mut response = (status, axum::Json(body)).into_response();
        if let Some((_, seconds)) = error.params.iter().find(|(n, _)| *n == "retry_after")
            && let Ok(value) = HeaderValue::from_str(seconds)
        {
            response
                .headers_mut()
                .insert(axum::http::header::RETRY_AFTER, value);
        }
        if status == StatusCode::UNAUTHORIZED {
            response
                .headers_mut()
                .insert("www-authenticate", HeaderValue::from_static("Bearer"));
        }
        response
    }
}

/// The address of the client as the web layer worked it out behind its
/// trusted proxies: a wrong key counts against the bucket of that address,
/// not against one bucket of the whole instance (PROGRESS Q162 b).
#[derive(Clone, Copy, Debug)]
pub struct ClientAddr(pub std::net::IpAddr);

/// The refusal of a key or session that asks too often, with the seconds
/// until it may ask again (also the `Retry-After` header).
fn too_many(wait: std::time::Duration) -> Error {
    Error::new(ErrorKind::TooManyRequests, "api.too_many_requests")
        .param("retry_after", wait.as_secs() + 1)
}

/// Who asks: the principal of the key, a transaction as that principal,
/// and the workspace of the address as the key sees it.
pub(crate) struct Caller {
    pub principal: Principal,
    pub tx: Transaction<'static, Postgres>,
    pub catalog: Arc<WorkspaceCatalog>,
    /// The role tokens of the key in the workspace.
    pub tokens: Vec<String>,
    pub locale: Locale,
    pub request_id: String,
    /// The scopes of the key (plan 6.6); none for a browser session.
    pub scopes: Vec<String>,
}

impl Caller {
    pub fn fail(&self, error: Error) -> ApiError {
        ApiError(error, self.locale, self.request_id.clone())
    }

    pub fn zone(&self) -> chrono_tz::Tz {
        self.principal
            .time_zone
            .parse()
            .unwrap_or(chrono_tz::Tz::UTC)
    }

    /// An app of the address, if it is open to the key.
    pub fn app(&self, name: &str) -> Result<&App, Error> {
        self.catalog
            .app(name)
            .filter(|a| a.visible_to(&self.tokens))
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "app.not_found").param("app", name))
    }

    /// A table of the address: active, and in that app.
    pub fn table(&self, app: &str, table: &str) -> Result<&Table, Error> {
        let app = self.app(app)?;
        self.catalog
            .table(table)
            .filter(|t| t.app_id == app.id && t.state == TableState::Active)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "table.not_found").param("table", table))
    }
}

impl FromRequestParts<ApiState> for Caller {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &ApiState) -> Result<Self, ApiError> {
        let request_id = parts
            .headers
            .get("x-request-id")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        // A page script: the session is the caller, the workspace is the one
        // of the address, and membership is what decides (below).
        if let Some(browser) = parts.extensions.get::<BrowserCaller>().cloned() {
            let fail = |error: Error| ApiError(error, browser.locale, request_id.clone());
            if let Err(wait) = state.limiter.check_key(&browser.principal.user_id) {
                return Err(fail(too_many(
                    wait.wait_time_from(DefaultClock::default().now()),
                )));
            }
            let asked = workspace_of(parts.uri.path(), "/_nx/w/");
            return Caller::of(state, browser.principal, asked, browser.locale, request_id).await;
        }
        let fail = |error: Error| ApiError(error, Locale::En, request_id.clone());
        let unknown = || fail(Error::new(ErrorKind::Unauthenticated, "api.key_needed"));
        let key = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::trim)
            .ok_or_else(unknown)?;
        let (principal, workspace, scopes) = state
            .auth
            .authenticate_key_with_scopes(key, parts.extensions.get::<ClientAddr>().map(|c| c.0))
            .await
            .map_err(&fail)?
            .ok_or_else(unknown)?;
        let locale = Locale::from_code(&principal.locale).unwrap_or(Locale::En);
        let fail = |error: Error| ApiError(error, locale, request_id.clone());
        if let Err(wait) = state.limiter.check_key(&principal.user_id) {
            return Err(fail(too_many(
                wait.wait_time_from(DefaultClock::default().now()),
            )));
        }
        // The workspace of the address is the one of the key, or it is not there.
        let asked = workspace_of(parts.uri.path(), "/api/v1/workspace/");
        if asked != Some(workspace) {
            return Err(fail(missing(asked)));
        }
        let mut caller = Caller::of(state, principal, asked, locale, request_id).await?;
        caller.scopes = scopes;
        Ok(caller)
    }
}

/// The number of the workspace in an address that begins with `prefix`.
fn workspace_of(path: &str, prefix: &str) -> Option<i64> {
    path.strip_prefix(prefix)
        .and_then(|rest| rest.split('/').next())
        .and_then(|ws| ws.parse::<i64>().ok())
}

fn missing(asked: Option<i64>) -> Error {
    Error::new(ErrorKind::NotFound, "workspace.not_found").param(
        "workspace",
        asked.map(|n| n.to_string()).unwrap_or_default(),
    )
}

impl Caller {
    /// A transaction as the principal in the workspace asked for, if they
    /// are a member of it.
    async fn of(
        state: &ApiState,
        principal: Principal,
        asked: Option<i64>,
        locale: Locale,
        request_id: String,
    ) -> Result<Caller, ApiError> {
        let fail = |error: Error| ApiError(error, locale, request_id.clone());
        let workspace = asked.ok_or_else(|| fail(missing(asked)))?;
        let mut tx = principal.begin(&state.db).await.map_err(&fail)?;
        let tokens: Option<Vec<String>> = sqlx::query_scalar("SELECT meta.ctx_roles($1)")
            .bind(workspace)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| fail(Error::internal(e)))?;
        let tokens = tokens.ok_or_else(|| fail(missing(asked)))?;
        let catalog = state.catalog.get(&mut tx, workspace).await.map_err(&fail)?;
        Ok(Caller {
            principal,
            tx,
            catalog,
            tokens,
            locale,
            request_id,
            scopes: Vec::new(),
        })
    }
}

type Answer = Result<Response, ApiError>;

fn ok(body: Json) -> Response {
    axum::Json(body).into_response()
}

async fn workspace(caller: Caller) -> Answer {
    let w = &caller.catalog.workspace;
    Ok(ok(
        json!({ "id": w.id, "name": w.name, "roles": caller.tokens }),
    ))
}

async fn modules(caller: Caller) -> Answer {
    let apps: Vec<Json> = caller
        .catalog
        .apps()
        .iter()
        .filter(|a| a.visible_to(&caller.tokens))
        .map(|a| json!({ "name": a.internal_name, "label": a.name }))
        .collect();
    Ok(ok(json!({ "modules": apps })))
}

async fn tables(caller: Caller, Path((_, app)): Path<(String, String)>) -> Answer {
    let app = caller.app(&app).map_err(|e| caller.fail(e))?;
    let tables: Vec<Json> = caller
        .catalog
        .tables()
        .iter()
        .filter(|t| t.app_id == app.id && t.state == TableState::Active)
        .map(|t| json!({ "name": t.internal_name, "label": t.name }))
        .collect();
    Ok(ok(json!({ "tables": tables })))
}

/// The fields of a table the key may read, as the schema endpoint and the
/// OpenAPI document describe them.
pub(crate) fn fields_json(caller: &Caller, records: &no50kyear_records::Records) -> Vec<Json> {
    records
        .readable()
        .into_iter()
        .filter(|f| f.state == FieldState::Active)
        .map(|f| {
            let mut field = json!({
                "name": f.internal_name,
                "label": f.name,
                "type": f.ty.as_str(),
                "required": f.required,
                "unique": f.unique_values,
                "writable": records.may_write(f),
            });
            if f.ty.has_options() {
                field["options"] = caller
                    .catalog
                    .choice_options(f.id)
                    .iter()
                    .map(|o| {
                        let mut option =
                            json!({ "id": o.id, "label": o.label, "archived": o.archived });
                        if let Some(color) = &o.color {
                            option["color"] = json!(color);
                        }
                        if let Some(icon) = &o.icon {
                            option["icon"] = json!(icon);
                        }
                        option
                    })
                    .collect();
            }
            if let Some(target) = f
                .link
                .as_ref()
                .and_then(|link| caller.catalog.table_by_id(link.target_tbl_id))
            {
                field["links_to"] = Json::String(target.internal_name.clone());
            }
            field
        })
        .collect()
}

async fn schema(
    mut caller: Caller,
    Path((_, app, table)): Path<(String, String, String)>,
) -> Answer {
    let catalog = caller.catalog.clone();
    let found = caller
        .table(&app, &table)
        .map_err(|e| caller.fail(e))?
        .clone();
    let records = no50kyear_records::Records::open(&mut caller.tx, &catalog, &found.internal_name)
        .await
        .map_err(|e| caller.fail(e))?;
    Ok(ok(json!({
        "name": found.internal_name,
        "label": found.name,
        "fields": fields_json(&caller, &records),
    })))
}
