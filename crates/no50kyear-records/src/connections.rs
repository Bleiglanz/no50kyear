// SPDX-License-Identifier: MIT OR Apache-2.0

//! Connections of a workspace to other systems (plan 8.1, PROGRESS Q153):
//! made and changed by its administrators, called by automations, by the
//! scripts of pages and from the connection's own page; every call logged.
//!
//! * The credentials are sealed with the instance key
//!   ([`no50kyear_core::seal`]) for this connection
//!   (`connection/<workspace>/<id>`) and written, never read back through
//!   the app role. A call reads them through `meta.connection_secret`,
//!   which gives them only to whom may call the connection (migration 37).
//! * Nothing here waits on the network while a transaction is held: a page
//!   or script call is [`prepare`]d in the caller's transaction, which then
//!   ends; the call runs; its outcome is [`logged`] in a new one. An
//!   automation's call is put in the queue in the write ([`Records::call_connection`])
//!   and made by the job [`CALL_JOB`] once the write is saved.

use chrono::{DateTime, Utc};
use no50kyear_core::catalog::{Connection, WorkspaceCatalog, internal_name_from, is_internal_name};
use no50kyear_core::connection::{Auth, ConnectionDef};
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use no50kyear_core::seal::Key;
use no50kyear_script::connector::Trace;
use serde_json::{Value, json};
use sqlx::PgConnection;

use crate::webhooks::shown;
use crate::{Records, internal};

/// The job that makes one call an automation put in the queue: payload
/// `call` (id).
pub const CALL_JOB: &str = "connections.call";
/// How often such a call is tried when the other side does not answer at
/// all; an answer, whatever it is, is final (an action need not be safe to
/// repeat).
pub const ATTEMPTS: i32 = 3;
/// Most connections of a workspace.
pub const CONNECTIONS_MAX: i64 = 50;

/// What the credentials of connection `id` of `workspace` are sealed for.
pub fn purpose(workspace: i64, id: i64) -> String {
    format!("connection/{workspace}/{id}")
}

/// A connection as its page shows it.
#[derive(Debug, Clone)]
pub struct Summary {
    pub connection: Connection,
    pub has_credentials: bool,
    /// `new`, `ok` or `failed`.
    pub status: String,
    pub last_error: Option<String>,
    pub last_used_at: Option<DateTime<Utc>>,
}

/// A call as the log shows it.
#[derive(Debug, Clone)]
pub struct Call {
    pub id: i64,
    pub action: String,
    /// `automation`, `script` or `test`.
    pub source: String,
    pub record: Option<i64>,
    /// `waiting`, `done` or `failed`.
    pub state: String,
    pub status: Option<i32>,
    pub error: Option<String>,
    pub duration_ms: Option<i32>,
    pub created_at: DateTime<Utc>,
    /// Method and address of the request (plan 8.2).
    pub request: Option<String>,
    /// The beginning of the answer.
    pub answer: Option<String>,
}

fn bad(problem: FieldError) -> Error {
    Error::not_valid(vec![problem])
}

fn not_found() -> Error {
    Error::new(ErrorKind::NotFound, "connection.not_found")
}

async fn admin(conn: &mut PgConnection, workspace: i64) -> Result<(), Error> {
    let roles: Option<Vec<String>> = sqlx::query_scalar("SELECT meta.ctx_roles($1)")
        .bind(workspace)
        .fetch_one(&mut *conn)
        .await
        .map_err(internal)?;
    match roles {
        None => Err(not_found()),
        Some(roles) if roles.iter().any(|r| r == "admin") => Ok(()),
        Some(_) => Err(Error::new(ErrorKind::Forbidden, "connection.forbidden")),
    }
}

async fn announce(conn: &mut PgConnection, workspace: i64) -> Result<(), Error> {
    sqlx::query("SELECT meta.announce_definitions($1)")
        .bind(workspace)
        .execute(conn)
        .await
        .map_err(internal)?;
    Ok(())
}

fn checked_name(name: &str) -> Result<String, Error> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 200 || name.contains(char::is_control) {
        return Err(bad(FieldError::new("name", "structure.name_not_valid")));
    }
    Ok(name.to_string())
}

/// The connections of the workspace with how they went. For administrators.
pub async fn list(conn: &mut PgConnection, workspace: i64) -> Result<Vec<Summary>, Error> {
    admin(conn, workspace).await?;
    type Row = (
        i64,
        String,
        String,
        Value,
        Option<Vec<String>>,
        bool,
        String,
        Option<String>,
        Option<DateTime<Utc>>,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, name, internal_name::text, definition, roles::text[], has_credentials, status, last_error, last_used_at \
         FROM meta.connection WHERE workspace_id = $1 ORDER BY lower(name), id",
    )
    .bind(workspace)
    .fetch_all(&mut *conn)
    .await
    .map_err(internal)?;
    Ok(rows
        .into_iter()
        .filter_map(
            |(
                id,
                name,
                internal_name,
                def,
                roles,
                has_credentials,
                status,
                last_error,
                last_used_at,
            )| {
                Some(Summary {
                    connection: Connection {
                        id,
                        name,
                        internal_name,
                        def: serde_json::from_value(def).ok()?,
                        roles,
                    },
                    has_credentials,
                    status,
                    last_error,
                    last_used_at,
                })
            },
        )
        .collect())
}

/// One connection with how it went. For administrators.
pub async fn summary(
    conn: &mut PgConnection,
    workspace: i64,
    connection: &str,
) -> Result<Summary, Error> {
    list(conn, workspace)
        .await?
        .into_iter()
        .find(|s| s.connection.internal_name == connection)
        .ok_or_else(not_found)
}

/// A new connection of the workspace to the service at `base_url`, without
/// actions or credentials yet; gives its internal name. For administrators.
pub async fn create(
    conn: &mut PgConnection,
    workspace: i64,
    name: &str,
    base_url: &str,
) -> Result<String, Error> {
    admin(conn, workspace).await?;
    let name = checked_name(name)?;
    let def = ConnectionDef {
        base_url: base_url.trim().to_string(),
        auth: Auth::None,
        actions: Vec::new(),
        timeout_s: None,
    };
    def.check().map_err(bad)?;
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM meta.connection WHERE workspace_id = $1")
            .bind(workspace)
            .fetch_one(&mut *conn)
            .await
            .map_err(internal)?;
    if count >= CONNECTIONS_MAX {
        return Err(Error::new(ErrorKind::Conflict, "connection.too_many"));
    }
    let base = internal_name_from(&name, "connection");
    let base = if is_internal_name(&base) {
        base
    } else {
        "connection".to_string()
    };
    let taken: Vec<String> = sqlx::query_scalar(
        "SELECT internal_name::text FROM meta.connection WHERE workspace_id = $1",
    )
    .bind(workspace)
    .fetch_all(&mut *conn)
    .await
    .map_err(internal)?;
    let internal_name = (1..)
        .map(|n| {
            if n == 1 {
                base.clone()
            } else {
                format!("{base}_{n}")
            }
        })
        .find(|candidate| !taken.contains(candidate))
        .unwrap_or(base);
    sqlx::query(
        "INSERT INTO meta.connection (workspace_id, name, internal_name, definition, created_by) \
         VALUES ($1, $2, $3, $4, (SELECT meta.ctx_user()))",
    )
    .bind(workspace)
    .bind(&name)
    .bind(&internal_name)
    .bind(serde_json::to_value(&def).map_err(Error::internal)?)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    announce(conn, workspace).await?;
    Ok(internal_name)
}

/// Saves the name, definition and roles of a connection. An action an
/// automation calls cannot be taken away (`connection.action_used`).
pub async fn update(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    connection: &str,
    name: &str,
    def: &ConnectionDef,
    roles: Option<&[String]>,
) -> Result<(), Error> {
    let workspace = catalog.workspace.id;
    admin(conn, workspace).await?;
    let found = catalog.connection(connection).ok_or_else(not_found)?;
    let name = checked_name(name)?;
    def.check().map_err(bad)?;
    for (_, action) in callers(catalog, connection) {
        if def.action(&action).is_none() {
            return Err(Error::new(ErrorKind::Conflict, "connection.action_used")
                .param("action", action.as_str()));
        }
    }
    let roles = crate::prints::checked_roles(conn, workspace, roles).await?;
    sqlx::query("UPDATE meta.connection SET name = $2, definition = $3, roles = $4::meta.role_token[] WHERE id = $1")
        .bind(found.id)
        .bind(&name)
        .bind(serde_json::to_value(def).map_err(Error::internal)?)
        .bind(roles)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    announce(conn, workspace).await
}

/// Sets the credentials of a connection, sealed with `key`, or takes them
/// away (`secret` None or empty). Without a key nothing can be kept
/// (`connection.no_key`).
pub async fn set_credentials(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    key: Option<&Key>,
    connection: &str,
    secret: Option<&str>,
) -> Result<(), Error> {
    let workspace = catalog.workspace.id;
    admin(conn, workspace).await?;
    let found = catalog.connection(connection).ok_or_else(not_found)?;
    let sealed = match secret.filter(|s| !s.is_empty()) {
        None => None,
        Some(secret) => {
            if secret.len() > 4000 || secret.contains(char::is_control) {
                return Err(bad(FieldError::new(
                    "secret",
                    "connection.secret_not_valid",
                )));
            }
            let key = key.ok_or_else(|| Error::new(ErrorKind::NotValid, "connection.no_key"))?;
            Some(key.seal(&purpose(workspace, found.id), secret))
        }
    };
    let action = if sealed.is_some() {
        "connection.credentials_set"
    } else {
        "connection.credentials_removed"
    };
    sqlx::query("UPDATE meta.connection SET credentials = $2, status = 'new', last_error = NULL WHERE id = $1")
        .bind(found.id)
        .bind(sealed)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    crate::audit(
        conn,
        workspace,
        action,
        json!({ "connection": found.internal_name }),
    )
    .await
}

/// The automations that call a connection and the tables synced through
/// it, with the action each uses.
fn callers(catalog: &WorkspaceCatalog, connection: &str) -> Vec<(String, String)> {
    catalog
        .tables()
        .iter()
        .flat_map(|t| catalog.automations(t.id))
        .filter_map(|a| Some((a.name.clone(), a.definition()?)))
        .flat_map(|(name, def)| {
            def.connections()
                .into_iter()
                .filter(|(c, _)| *c == connection)
                .map(|(_, action)| (name.clone(), action.to_string()))
                .collect::<Vec<_>>()
        })
        .chain(
            // A synced table reads through one too (plan 8.3).
            catalog
                .syncs()
                .iter()
                .filter(|s| s.def.connection == connection)
                .filter_map(|s| {
                    let table = catalog.table_by_id(s.tbl_id)?;
                    Some((table.name.clone(), s.def.action.clone()))
                }),
        )
        .collect()
}

/// Deletes a connection with its calls; refused while an automation calls
/// it (`connection.used`, naming one).
pub async fn delete(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    connection: &str,
) -> Result<(), Error> {
    let workspace = catalog.workspace.id;
    admin(conn, workspace).await?;
    let found = catalog.connection(connection).ok_or_else(not_found)?;
    if let Some((automation, _)) = callers(catalog, connection).into_iter().next() {
        return Err(
            Error::new(ErrorKind::Conflict, "connection.used").param("automation", automation)
        );
    }
    sqlx::query("DELETE FROM meta.connection WHERE id = $1")
        .bind(found.id)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    announce(conn, workspace).await
}

/// The latest calls of a connection, at most `limit`. For administrators.
pub async fn calls(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    connection: &str,
    limit: i64,
) -> Result<Vec<Call>, Error> {
    admin(conn, catalog.workspace.id).await?;
    let found = catalog.connection(connection).ok_or_else(not_found)?;
    type Row = (
        i64,
        String,
        String,
        Option<i64>,
        String,
        Option<i32>,
        Option<String>,
        Option<i32>,
        DateTime<Utc>,
        Option<String>,
        Option<String>,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, action, source, record_id, state, status, error, duration_ms, created_at, request, answer \
         FROM meta.connection_call WHERE connection_id = $1 ORDER BY id DESC LIMIT $2",
    )
    .bind(found.id)
    .bind(limit.clamp(1, 500))
    .fetch_all(&mut *conn)
    .await
    .map_err(internal)?;
    Ok(rows
        .into_iter()
        .map(
            |(
                id,
                action,
                source,
                record,
                state,
                status,
                error,
                duration_ms,
                created_at,
                request,
                answer,
            )| Call {
                id,
                action,
                source,
                record,
                state,
                status,
                error,
                duration_ms,
                created_at,
                request,
                answer,
            },
        )
        .collect())
}

/// A call about to be made: the connection, and its credentials opened.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub id: i64,
    pub workspace: i64,
    pub def: ConnectionDef,
    pub secret: Option<String>,
}

/// Prepares a call of `connection` by the caller of this transaction: who
/// may not call it gets `connection.forbidden`; credentials that do not
/// open with this key (another instance's, or the key changed) count as
/// none. The caller ends the transaction before the call.
pub async fn prepare(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    key: Option<&Key>,
    connection: &str,
) -> Result<Prepared, Error> {
    let found = catalog.connection(connection).ok_or_else(|| {
        Error::new(ErrorKind::NotFound, "connection.not_found").param("connection", connection)
    })?;
    let (may, sealed): (bool, Option<String>) =
        sqlx::query_as("SELECT meta.connection_may_call($1), meta.connection_secret($1)")
            .bind(found.id)
            .fetch_one(&mut *conn)
            .await
            .map_err(internal)?;
    if !may {
        return Err(Error::new(ErrorKind::Forbidden, "connection.forbidden"));
    }
    let workspace = catalog.workspace.id;
    let secret = match (sealed, key) {
        (Some(sealed), Some(key)) => key.open(&purpose(workspace, found.id), &sealed),
        _ => None,
    };
    Ok(Prepared {
        id: found.id,
        workspace,
        def: found.def.clone(),
        secret,
    })
}

/// How a call went, as the log keeps it.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub status: Option<i32>,
    /// The error code, if there was no answer or the call was refused.
    pub error: Option<String>,
    pub duration_ms: Option<i32>,
    /// What the request log keeps (plan 8.2).
    pub request: Option<String>,
    pub answer: Option<String>,
}

impl Outcome {
    /// How a call went, from what the connector noted and the error that
    /// ended it, if one did.
    pub fn of(trace: &Trace, error: Option<&Error>) -> Outcome {
        Outcome {
            status: trace.status.map(i32::from),
            error: error.map(|e| e.code.to_string()),
            duration_ms: trace.duration_ms,
            request: trace.request.clone(),
            answer: trace.excerpt.clone(),
        }
    }

    pub fn ok(&self) -> bool {
        self.error.is_none() && self.status.is_some_and(|s| (200..300).contains(&s))
    }

    /// What the connection's status says when it is not ok.
    pub fn problem(&self) -> String {
        match (&self.error, self.status) {
            (Some(code), _) => code.clone(),
            (None, Some(status)) => format!("HTTP {status}"),
            (None, None) => String::new(),
        }
    }
}

/// Logs a call made from a script or the connection's page, in the
/// caller's transaction, and sets how the connection went.
pub async fn logged(
    conn: &mut PgConnection,
    prepared: &Prepared,
    action: &str,
    source: &str,
    outcome: &Outcome,
) -> Result<(), Error> {
    let state = if outcome.ok() { "done" } else { "failed" };
    sqlx::query(
        "INSERT INTO meta.connection_call (workspace_id, connection_id, action, source, state, status, error, duration_ms, request, answer, created_by, done_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, (SELECT meta.ctx_user()), now())",
    )
    .bind(prepared.workspace)
    .bind(prepared.id)
    .bind(action)
    .bind(source)
    .bind(state)
    .bind(outcome.status)
    .bind(&outcome.error)
    .bind(outcome.duration_ms)
    .bind(&outcome.request)
    .bind(&outcome.answer)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    sqlx::query("SELECT meta.connection_used($1, $2, $3)")
        .bind(prepared.id)
        .bind(outcome.ok())
        .bind(outcome.problem())
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    Ok(())
}

impl Records<'_> {
    /// Puts a call of `action` of `connection` about record `id` in the
    /// queue, in the caller's transaction: the input is made now, from the
    /// record as the caller reads it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn call_connection(
        &self,
        conn: &mut PgConnection,
        connection: &str,
        action: &str,
        automation: &str,
        automation_id: i64,
        event: &str,
        id: i64,
    ) -> Result<(), Error> {
        let workspace = self.catalog.workspace.id;
        let found = self
            .catalog
            .connection(connection)
            .filter(|c| c.def.action(action).is_some())
            .ok_or_else(|| {
                Error::new(ErrorKind::NotValid, "automation.not_runnable")
                    .param("automation", automation)
            })?;
        let record = self.get(conn, id).await?;
        let input = json!({
            "event": event,
            "workspace": workspace,
            "table": self.table.internal_name,
            "automation": automation,
            "record": shown(self, &record),
        });
        let call: i64 = sqlx::query_scalar(
            "INSERT INTO meta.connection_call (workspace_id, connection_id, action, source, automation_id, record_id, input, created_by) \
             VALUES ($1, $2, $3, 'automation', $4, $5, $6, (SELECT meta.ctx_user())) RETURNING id",
        )
        .bind(workspace)
        .bind(found.id)
        .bind(action)
        .bind(automation_id)
        .bind(id)
        .bind(input)
        .fetch_one(&mut *conn)
        .await
        .map_err(internal)?;
        no50kyear_jobs::enqueue(
            conn,
            &no50kyear_jobs::NewJob::new(Some(workspace), CALL_JOB, json!({ "call": call }))
                .attempts(ATTEMPTS),
        )
        .await
        .map_err(internal)?;
        Ok(())
    }
}
