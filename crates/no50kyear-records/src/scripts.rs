// SPDX-License-Identifier: MIT OR Apache-2.0

//! Server scripts (plan 6.3b): what `nx` does on the server, and running a
//! published script of the kind `server`.
//!
//! * The host ([`ScriptHost`]) serves `nx` through `Records`, on the
//!   transaction of whatever set the script going and as its caller — the
//!   writer, the automation principal, the job's user. Inside a write it
//!   takes the write's [`Chain`]: what a script writes counts against the
//!   same depth and budget, and sets automations going like any write.
//! * `nx.mail.send` puts a mail in the queue (`no50kyear_jobs::mail`), as
//!   the action "send a mail" does.
//! * A script reaches nothing else: no `nx.http` here (step6-goal.md Q18:
//!   a request must not hold the transaction while it waits).
//! * The runtimes are set at start ([`configure`]) when the operator has
//!   switched server scripts on; without them a script refuses to run.

use std::sync::{Arc, OnceLock};

use no50kyear_core::catalog::WorkspaceCatalog;
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use no50kyear_core::i18n::{self, Locale};
use no50kyear_core::value::Value;
use no50kyear_query::{Filter, Test};
use no50kyear_script::server::{Host, Outcome, Pool, Refused, Script};
use serde_json::{Value as Json, json};
use sqlx::PgConnection;

use crate::hooks::Chain;
use crate::webhooks::shown;
use crate::{PageRequest, Records, internal};

/// The `nx` of server scripts.
pub const PRELUDE: &str = include_str!("js/server_nx.js");

static POOL: OnceLock<Arc<Pool>> = OnceLock::new();

/// The runtimes of this process, when server scripts are on.
pub fn configure(pool: Arc<Pool>) {
    let _ = POOL.set(pool);
}

/// The runtimes, if server scripts are on.
pub fn pool() -> Option<&'static Arc<Pool>> {
    POOL.get()
}

/// The published source of a server script of an app, and of the app's
/// global functions, as the caller reads them. None if there is no such
/// script or it has no published version.
pub async fn load(
    conn: &mut PgConnection,
    app: i64,
    script: &str,
) -> Result<Option<(String, Option<String>)>, Error> {
    let source: Option<String> = sqlx::query_scalar(
        "SELECT v.source FROM meta.js_module m JOIN meta.js_version v ON v.module_id = m.id AND v.version = m.published \
         WHERE m.app_id = $1 AND m.internal_name::text = $2 AND m.kind = 'server'",
    )
    .bind(app)
    .bind(script)
    .fetch_optional(&mut *conn)
    .await
    .map_err(internal)?;
    let Some(source) = source else {
        return Ok(None);
    };
    let globals: Option<String> = sqlx::query_scalar(
        "SELECT v.source FROM meta.js_module m JOIN meta.js_version v ON v.module_id = m.id AND v.version = m.published \
         WHERE m.app_id = $1 AND m.kind = 'globals'",
    )
    .bind(app)
    .fetch_optional(&mut *conn)
    .await
    .map_err(internal)?;
    Ok(Some((source, globals)))
}

/// Runs a published server script with `input`, `nx` served by `host`,
/// with the transaction's statements cut off at the script's wall time
/// (spike S4). `name` names it in the errors.
pub async fn run(
    host: &mut ScriptHost<'_, '_>,
    app: i64,
    script: &str,
    name: &str,
    input: Json,
) -> Result<Json, Error> {
    let Some(pool) = pool() else {
        return Err(Error::new(ErrorKind::NotValid, "script.server_off").param("script", name));
    };
    let Some((source, globals)) = load(host.conn, app, script).await? else {
        return Err(
            Error::new(ErrorKind::NotValid, "script.server_not_found").param("script", script)
        );
    };
    let before: String = sqlx::query_scalar("SELECT current_setting('statement_timeout')")
        .fetch_one(&mut *host.conn)
        .await
        .map_err(internal)?;
    let wall = pool.limits().wall.as_millis();
    sqlx::query("SELECT set_config('statement_timeout', $1, true)")
        .bind(format!("{wall}ms"))
        .execute(&mut *host.conn)
        .await
        .map_err(internal)?;
    let outcome = pool
        .run(
            PRELUDE,
            Script {
                source: &source,
                globals: globals.as_deref(),
            },
            input,
            host,
        )
        .await;
    match outcome {
        Outcome::Done(value) => {
            sqlx::query("SELECT set_config('statement_timeout', $1, true)")
                .bind(&before)
                .execute(&mut *host.conn)
                .await
                .map_err(internal)?;
            Ok(value)
        }
        // The transaction is taken back by the caller after any of these.
        Outcome::Thrown(message) => Err(Error::new(ErrorKind::NotValid, "script.server_failed")
            .param("script", name)
            .param("message", message)),
        Outcome::CpuLimit | Outcome::WallLimit | Outcome::MemoryLimit => {
            Err(Error::new(ErrorKind::NotValid, "script.server_limit").param("script", name))
        }
    }
}

/// What `nx` reaches on the server: the records of the workspace on one
/// transaction, as its caller.
pub struct ScriptHost<'a, 'c> {
    pub conn: &'c mut PgConnection,
    pub catalog: &'a WorkspaceCatalog,
    /// The write that set the script going, if it runs in one.
    pub chain: Option<&'c mut Chain>,
    /// The language of the messages a script gets.
    pub locale: Locale,
}

impl Host for ScriptHost<'_, '_> {
    async fn call(&mut self, op: &str, argument: Json) -> Result<Json, Refused> {
        self.serve(op, &argument).await.map_err(|e| {
            let (code, key, params, field) = match e.fields.first() {
                Some(f) => (
                    f.code,
                    f.message_key(),
                    f.params.clone(),
                    Some(f.field.clone()),
                ),
                None => (e.code, e.message_key(), e.params.clone(), None),
            };
            let text =
                i18n::message(self.locale, &key, &params).unwrap_or_else(|| code.to_string());
            Refused {
                code: code.to_string(),
                message: match field {
                    Some(field) => format!("{field}: {text}"),
                    None => text,
                },
            }
        })
    }
}

fn bad(part: &str) -> Error {
    Error::new(ErrorKind::BadRequest, "script.call_not_valid").param("part", part)
}

/// The fields of a call as values of their types.
fn values(records: &Records, given: &Json) -> Result<Vec<(String, Value)>, Error> {
    let object = given.as_object().ok_or_else(|| bad("fields"))?;
    let mut out = Vec::new();
    let mut problems = Vec::new();
    for (name, json) in object {
        match records.table().field(name) {
            None => out.push((name.clone(), Value::Null)),
            Some(field) => match Value::from_json(field.ty, json) {
                Ok(value) => out.push((name.clone(), value)),
                Err(code) => problems.push(FieldError::refused(name.clone(), code)),
            },
        }
    }
    if problems.is_empty() {
        Ok(out)
    } else {
        Err(Error::not_valid(problems))
    }
}

/// `where`: each field equal to its value (empty for `null`), as the
/// REST API reads it.
fn equal_to(records: &Records, given: &Json) -> Result<Vec<Json>, Error> {
    let object = given.as_object().ok_or_else(|| bad("where"))?;
    let readable = records.readable();
    let mut tests = Vec::new();
    for (name, json) in object {
        let field = readable
            .iter()
            .find(|f| &f.internal_name == name)
            .ok_or_else(|| bad("where"))?;
        let test = if json.is_null() {
            Test::IsEmpty
        } else {
            Test::Eq
        };
        if !test.fits(field.ty) {
            return Err(bad("where"));
        }
        let value = Value::from_json(field.ty, json)
            .map_err(|code| Error::not_valid(vec![FieldError::refused(name.clone(), code)]))?;
        tests.push(
            Filter {
                field,
                test,
                value,
                ci: false,
            }
            .to_ast(),
        );
    }
    Ok(tests)
}

impl ScriptHost<'_, '_> {
    async fn serve(&mut self, op: &str, a: &Json) -> Result<Json, Error> {
        if op == "log" {
            // At most 2 000 characters a line, cut where a character ends.
            let text: String = a.as_str().unwrap_or_default().chars().take(2000).collect();
            tracing::info!(workspace = self.catalog.workspace.id, script_log = %text, "nx.log");
            return Ok(Json::Null);
        }
        if op == "mail.send" {
            let text = |name: &str| a[name].as_str().map(str::to_string);
            let (Some(to), Some(subject), Some(body)) = (text("to"), text("subject"), text("text"))
            else {
                return Err(bad("mail"));
            };
            if !no50kyear_core::value::is_email(to.trim()) {
                return Err(bad("mail.to"));
            }
            no50kyear_jobs::mail::enqueue(
                self.conn,
                self.catalog.workspace.id,
                &no50kyear_auth::Outgoing {
                    to: to.trim().to_string(),
                    subject,
                    text: body,
                    html: text("html").map(|h| no50kyear_core::rich::clean(&h)),
                    ..no50kyear_auth::Outgoing::default()
                },
            )
            .await
            .map_err(internal)?;
            return Ok(Json::Null);
        }
        let table = a["table"].as_str().ok_or_else(|| bad("table"))?;
        let records = Records::open(self.conn, self.catalog, table).await?;
        let id = || a["id"].as_i64().ok_or_else(|| bad("id"));
        match op {
            "records.get" => {
                let record = records.get(self.conn, id()?).await?;
                Ok(shown(&records, &record))
            }
            "records.list" => {
                let mut tests = match a.get("where").filter(|w| !w.is_null()) {
                    Some(w) => equal_to(&records, w)?,
                    None => Vec::new(),
                };
                if let Some(filter) = a.get("filter").filter(|f| !f.is_null()) {
                    tests.push(filter.clone());
                }
                let filter = match tests.len() {
                    0 => None,
                    1 => tests.pop(),
                    _ => Some(json!({ "op": "and", "args": tests })),
                };
                let mut keys = a["sort"]
                    .as_str()
                    .unwrap_or("")
                    .split(',')
                    .map(str::trim)
                    .filter(|k| !k.is_empty())
                    .map(|k| match k.strip_prefix('-') {
                        Some(name) => (name.to_string(), true),
                        None => (k.to_string(), false),
                    });
                let first = keys.next();
                let request = PageRequest {
                    descending: first.as_ref().is_some_and(|(_, d)| *d),
                    sort: first.map(|(name, _)| name),
                    then: keys.collect(),
                    filter,
                    after: None,
                    limit: a["limit"].as_u64().unwrap_or(50).clamp(1, 500) as u32,
                };
                let mut records = records;
                if let Some(q) = a["q"].as_str() {
                    records.search(q);
                }
                let page = records.page(self.conn, &request).await?;
                Ok(Json::Array(
                    page.records.iter().map(|r| shown(&records, r)).collect(),
                ))
            }
            "records.create" => {
                let fields = values(&records, &a["fields"])?;
                let made = match self.chain.as_deref_mut() {
                    Some(chain) => {
                        chain.spend()?;
                        records.create_in(self.conn, &fields, chain).await?
                    }
                    None => records.create(self.conn, &fields).await?,
                };
                Ok(shown(&records, &made))
            }
            "records.update" => {
                let id = id()?;
                let fields = values(&records, &a["fields"])?;
                let rev = match a["rev"].as_i64() {
                    Some(rev) => rev,
                    None => records.get(self.conn, id).await?.rev,
                };
                let changed = match self.chain.as_deref_mut() {
                    Some(chain) => {
                        chain.spend()?;
                        records
                            .update_in(self.conn, id, rev, &fields, chain)
                            .await?
                    }
                    None => records.update(self.conn, id, rev, &fields).await?,
                };
                Ok(shown(&records, &changed))
            }
            "records.delete" => {
                let id = id()?;
                let rev = a["rev"].as_i64();
                match self.chain.as_deref_mut() {
                    Some(chain) => {
                        chain.spend()?;
                        records.delete_in(self.conn, id, rev, chain).await?;
                    }
                    None => records.delete(self.conn, id, rev).await?,
                }
                Ok(Json::Null)
            }
            _ => Err(Error::new(ErrorKind::NotValid, "script.call_unknown").param("call", op)),
        }
    }
}
