// SPDX-License-Identifier: MIT OR Apache-2.0

//! Inbound webhooks (plan 6.4c, step6-goal.md Q16): an address of an app
//! that another system calls with JSON, which makes a record of a table or
//! changes the one its key names. Each field is taken from a place in the
//! JSON (a JSON Pointer, `/customer/name`) — no expressions.
//!
//! A call goes the way of a file import of one row ([`Records::import`]):
//! the same checks, the same automations. It acts as the automation
//! principal of the workspace, whose session `no50kyear-auth` opens after
//! it found the secret in the call; its rules decide what the call may do.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use no50kyear_core::catalog::{WorkspaceCatalog, internal_name_from, is_internal_name};
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use no50kyear_core::i18n::Locale;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;

use crate::import::{Mode, Parsed, Plan};
use crate::{Records, internal};

/// Most inbound webhooks of an app.
pub const HOOKS_MAX: i64 = 50;
/// The largest body a call may have (Q16).
pub const BODY_MAX: usize = 1024 * 1024;

/// What a hook does with a call.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InboundDef {
    /// `create`: every call makes a record; `upsert`: a call changes the
    /// record whose `key` field has the value it brings, or makes one;
    /// `script`: a server script of the app gets the call (plan 6.3b).
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The server script of mode `script` (internal name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    /// Field (internal name) → JSON Pointer of its value in the body.
    pub map: BTreeMap<String, String>,
}

/// An inbound webhook as its pages show it.
#[derive(Debug, Clone)]
pub struct Inbound {
    pub id: i64,
    pub tbl_id: i64,
    pub name: String,
    pub internal_name: String,
    pub def: InboundDef,
    pub enabled: bool,
}

/// A call as the log shows it.
#[derive(Debug, Clone)]
pub struct Call {
    pub received_at: DateTime<Utc>,
    /// `created`, `changed`, `unchanged` or `refused`.
    pub outcome: String,
    pub code: Option<String>,
    pub params: Vec<(String, String)>,
}

fn not_found() -> Error {
    Error::new(ErrorKind::NotFound, "inbound.not_found")
}

type HookRow = (i64, i64, String, String, Value, bool);
type CallRow = (DateTime<Utc>, String, Option<String>, Option<Value>);

fn hook_of((id, tbl_id, name, internal_name, def, enabled): HookRow) -> Inbound {
    Inbound {
        id,
        tbl_id,
        name,
        internal_name,
        def: serde_json::from_value(def).unwrap_or_default(),
        enabled,
    }
}

impl Records<'_> {
    fn admin_only(&self) -> Result<(), Error> {
        if self.is_admin() {
            Ok(())
        } else {
            Err(Error::new(ErrorKind::Forbidden, "inbound.forbidden"))
        }
    }

    /// What is wrong with a definition for this table.
    pub fn check_inbound(&self, def: &InboundDef) -> Result<(), Error> {
        let mut problems = Vec::new();
        if def.mode == "script" {
            let known = def.script.as_ref().is_some_and(|name| {
                self.catalog
                    .scripts(self.table.app_id)
                    .any(|s| s.kind == "server" && &s.internal_name == name && s.published > 0)
            });
            if !known || !def.map.is_empty() || def.key.is_some() {
                problems.push(FieldError::new("script", "inbound.script_not_valid"));
                return Err(Error::not_valid(problems));
            }
            return Ok(());
        }
        let importable = self.importable();
        if def.map.is_empty()
            || def.map.iter().any(|(field, pointer)| {
                !pointer.starts_with('/')
                    || pointer.len() > 500
                    || !importable.iter().any(|f| &f.internal_name == field)
            })
        {
            problems.push(FieldError::new("map", "inbound.map_not_valid"));
        }
        match (def.mode.as_str(), &def.key) {
            ("create", None) => {}
            ("upsert", Some(key))
                if def.map.contains_key(key)
                    && self.import_keys().iter().any(|f| &f.internal_name == key) => {}
            _ => problems.push(FieldError::new("key", "inbound.key_not_valid")),
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(Error::not_valid(problems))
        }
    }

    /// The inbound webhooks that write this table.
    pub async fn inbound_hooks(&self, conn: &mut PgConnection) -> Result<Vec<Inbound>, Error> {
        self.admin_only()?;
        let rows: Vec<HookRow> = sqlx::query_as(
            "SELECT id, tbl_id, name, internal_name::text, def, enabled FROM meta.inbound_hook \
             WHERE tbl_id = $1 ORDER BY lower(name), id",
        )
        .bind(self.table.id)
        .fetch_all(&mut *conn)
        .await
        .map_err(internal)?;
        Ok(rows.into_iter().map(hook_of).collect())
    }

    /// One inbound webhook of this table by internal name.
    pub async fn inbound_hook(
        &self,
        conn: &mut PgConnection,
        hook: &str,
    ) -> Result<Inbound, Error> {
        self.inbound_hooks(conn)
            .await?
            .into_iter()
            .find(|h| h.internal_name == hook)
            .ok_or_else(not_found)
    }

    /// A new inbound webhook writing this table; gives its internal name
    /// and its secret, which is shown this once.
    pub async fn create_inbound(
        &self,
        conn: &mut PgConnection,
        name: &str,
        def: &InboundDef,
    ) -> Result<(String, String), Error> {
        self.admin_only()?;
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 200 || name.contains(char::is_control) {
            return Err(Error::not_valid(vec![FieldError::new(
                "name",
                "structure.name_not_valid",
            )]));
        }
        self.check_inbound(def)?;
        let app = self.table.app_id;
        let taken: Vec<String> = sqlx::query_scalar(
            "SELECT internal_name::text FROM meta.inbound_hook WHERE app_id = $1",
        )
        .bind(app)
        .fetch_all(&mut *conn)
        .await
        .map_err(internal)?;
        if taken.len() as i64 >= HOOKS_MAX {
            return Err(Error::new(ErrorKind::Conflict, "inbound.too_many"));
        }
        let base = internal_name_from(name, "hook");
        let base = if is_internal_name(&base) {
            base
        } else {
            "hook".to_string()
        };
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
        let secret = no50kyear_auth::token::new_token();
        sqlx::query(
            "INSERT INTO meta.inbound_hook (workspace_id, app_id, tbl_id, name, internal_name, secret, def, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, (SELECT meta.ctx_user()))",
        )
        .bind(self.catalog.workspace.id)
        .bind(app)
        .bind(self.table.id)
        .bind(name)
        .bind(&internal_name)
        .bind(&secret)
        .bind(json!(def))
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
        crate::audit(
            conn,
            self.catalog.workspace.id,
            "inbound.created",
            json!({ "hook": internal_name, "table": self.table.internal_name }),
        )
        .await?;
        Ok((internal_name, secret))
    }

    /// Saves what a hook does, and whether it is on.
    pub async fn update_inbound(
        &self,
        conn: &mut PgConnection,
        hook: &str,
        def: &InboundDef,
        enabled: bool,
    ) -> Result<(), Error> {
        let found = self.inbound_hook(conn, hook).await?;
        self.check_inbound(def)?;
        sqlx::query("UPDATE meta.inbound_hook SET def = $2, enabled = $3 WHERE id = $1")
            .bind(found.id)
            .bind(json!(def))
            .bind(enabled)
            .execute(&mut *conn)
            .await
            .map_err(internal)?;
        Ok(())
    }

    /// A new secret, shown this once; the old one no longer opens it.
    pub async fn renew_inbound(
        &self,
        conn: &mut PgConnection,
        hook: &str,
    ) -> Result<String, Error> {
        let found = self.inbound_hook(conn, hook).await?;
        let secret = no50kyear_auth::token::new_token();
        sqlx::query("UPDATE meta.inbound_hook SET secret = $2 WHERE id = $1")
            .bind(found.id)
            .bind(&secret)
            .execute(&mut *conn)
            .await
            .map_err(internal)?;
        crate::audit(
            conn,
            self.catalog.workspace.id,
            "inbound.secret_renewed",
            json!({ "hook": hook }),
        )
        .await?;
        Ok(secret)
    }

    /// Deletes a hook with its log.
    pub async fn delete_inbound(&self, conn: &mut PgConnection, hook: &str) -> Result<(), Error> {
        let found = self.inbound_hook(conn, hook).await?;
        sqlx::query("DELETE FROM meta.inbound_hook WHERE id = $1")
            .bind(found.id)
            .execute(&mut *conn)
            .await
            .map_err(internal)?;
        Ok(())
    }

    /// The latest calls of a hook.
    pub async fn inbound_calls(
        &self,
        conn: &mut PgConnection,
        hook: &str,
        limit: i64,
    ) -> Result<Vec<Call>, Error> {
        let found = self.inbound_hook(conn, hook).await?;
        let rows: Vec<CallRow> = sqlx::query_as(
            "SELECT received_at, outcome, code, params FROM meta.inbound_call WHERE hook_id = $1 \
             ORDER BY id DESC LIMIT $2",
        )
        .bind(found.id)
        .bind(limit.clamp(1, 500))
        .fetch_all(&mut *conn)
        .await
        .map_err(internal)?;
        Ok(rows
            .into_iter()
            .map(|(received_at, outcome, code, params)| Call {
                received_at,
                outcome,
                code,
                params: params
                    .as_ref()
                    .and_then(Value::as_object)
                    .into_iter()
                    .flatten()
                    .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string()))
                    .collect(),
            })
            .collect())
    }
}

/// A call of hook `hook` (whose secret `no50kyear-auth` found in it), on
/// the transaction of the session it opened: the body made into one row
/// and imported into the hook's table. Gives what became of it, which is
/// also logged; a refused row is the error of the row (and is logged by
/// [`log_refused`] after the caller took the transaction back).
pub async fn receive(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    hook: i64,
    body: &Value,
) -> Result<&'static str, Error> {
    let row: Option<HookRow> = sqlx::query_as(
        "SELECT id, tbl_id, name, internal_name::text, def, enabled FROM meta.inbound_hook WHERE id = $1",
    )
    .bind(hook)
    .fetch_optional(&mut *conn)
    .await
    .map_err(internal)?;
    let found = row.map(hook_of).ok_or_else(not_found)?;
    let table = catalog.table_by_id(found.tbl_id).ok_or_else(not_found)?;
    let def = &found.def;
    if def.mode == "script" {
        let script = def.script.clone().unwrap_or_default();
        let locale =
            Locale::from_code(&catalog.workspace.settings.main_locale).unwrap_or(Locale::En);
        let mut host = crate::scripts::ScriptHost {
            conn: &mut *conn,
            catalog,
            chain: None,
            locale,
            app: table.app_id,
        };
        let input = json!({ "hook": found.internal_name, "body": body });
        crate::scripts::run(&mut host, table.app_id, &script, &script, input).await?;
        sqlx::query(
            "INSERT INTO meta.inbound_call (workspace_id, hook_id, outcome) VALUES ($1, $2, 'ran')",
        )
        .bind(catalog.workspace.id)
        .bind(hook)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
        return Ok("ran");
    }
    let records = Records::open(conn, catalog, &table.internal_name).await?;
    let header: Vec<String> = def.map.keys().cloned().collect();
    let values: Vec<String> = def
        .map
        .values()
        .map(|pointer| match body.pointer(pointer) {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => s.clone(),
            Some(other) => other.to_string(),
        })
        .collect();
    let plan = Plan {
        mapping: header.iter().cloned().map(Some).collect(),
        mode: if def.mode == "upsert" {
            Mode::Upsert
        } else {
            Mode::Append
        },
        key: def.key.clone(),
        // Canonical values: a point in numbers, ISO dates.
        style: Locale::En,
        automations: true,
    };
    let parsed = Parsed {
        header,
        rows: vec![values],
    };
    let report = records
        .import(conn, &parsed, &plan, true, false, chrono_tz::Tz::UTC)
        .await?;
    if let Some(rejected) = report.rejected.into_iter().next() {
        return Err(rejected.error);
    }
    let outcome = if report.created > 0 {
        "created"
    } else if report.changed > 0 {
        "changed"
    } else {
        "unchanged"
    };
    sqlx::query(
        "INSERT INTO meta.inbound_call (workspace_id, hook_id, outcome) VALUES ($1, $2, $3)",
    )
    .bind(catalog.workspace.id)
    .bind(hook)
    .bind(outcome)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    Ok(outcome)
}

/// Logs a call that was refused, on a transaction of its own.
pub async fn log_refused(
    conn: &mut PgConnection,
    workspace: i64,
    hook: i64,
    error: &Error,
) -> Result<(), Error> {
    let first = error.fields.first();
    let code = first.map_or(error.code, |f| f.code);
    let mut params: serde_json::Map<String, Value> = first
        .map_or(&error.params, |f| &f.params)
        .iter()
        .map(|(k, v)| (k.to_string(), Value::String(v.clone())))
        .collect();
    if let Some(f) = first {
        params.insert("field".into(), Value::String(f.field.clone()));
    }
    sqlx::query(
        "INSERT INTO meta.inbound_call (workspace_id, hook_id, outcome, code, params) VALUES ($1, $2, 'refused', $3, $4)",
    )
    .bind(workspace)
    .bind(hook)
    .bind(code)
    .bind(Value::Object(params))
    .execute(conn)
    .await
    .map_err(internal)?;
    Ok(())
}
