// SPDX-License-Identifier: MIT OR Apache-2.0

//! Outbound webhooks (plan 6.4b, step6-goal.md Q14, Q15): the addresses of
//! a workspace that automations call, their deliveries, and what a call
//! carries.
//!
//! * A webhook has a name, an address and a secret. The secret is made
//!   here, shown once when it is made or renewed, and never read back
//!   through the app role (migration 27): the job that delivers reads it as
//!   the owner.
//! * An automation's action "call a webhook" makes the body in the write,
//!   from the record as the actor reads it (the REST API's shape), and
//!   puts a delivery and its job in the queue there: nothing is called for
//!   a write that is not saved.
//! * A call is signed: `X-No50kyear-Signature: sha256=<hex>` is the
//!   HMAC-SHA256 of `<timestamp>.<body>` under the secret, with the
//!   timestamp (seconds since 1970) in `X-No50kyear-Timestamp`.

use chrono::{DateTime, SecondsFormat, Utc};
use hmac::{Hmac, KeyInit, Mac};
use no50kyear_core::catalog::{WorkspaceCatalog, internal_name_from, is_internal_name};
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use serde_json::{Map, Value, json};
use sha2::Sha256;
use sqlx::PgConnection;

use crate::{Record, Records, internal};

/// The job that delivers one call: payload `delivery` (id).
pub const DELIVER_JOB: &str = "webhooks.deliver";
/// How often a call is tried: with the pauses of the queue (up to an hour),
/// about a day (Q15).
pub const ATTEMPTS: i32 = 30;
/// Most webhooks of a workspace.
pub const WEBHOOKS_MAX: i64 = 50;

/// A call as the deliveries list shows it.
#[derive(Debug, Clone)]
pub struct Delivery {
    pub id: i64,
    pub event: String,
    pub record: Option<i64>,
    /// `waiting`, `delivered` or `failed`.
    pub state: String,
    pub attempts: i32,
    pub last_status: Option<i32>,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub delivered_at: Option<DateTime<Utc>>,
}

/// The signature of a call: hex of HMAC-SHA256(`secret`, `timestamp.body`).
pub fn signature(secret: &str, timestamp: i64, body: &str) -> String {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC takes a key of any length");
    mac.update(format!("{timestamp}.{body}").as_bytes());
    mac.finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

async fn admin(conn: &mut PgConnection, workspace: i64) -> Result<(), Error> {
    let roles: Option<Vec<String>> = sqlx::query_scalar("SELECT meta.ctx_roles($1)")
        .bind(workspace)
        .fetch_one(&mut *conn)
        .await
        .map_err(internal)?;
    match roles {
        None => Err(Error::new(ErrorKind::NotFound, "webhook.not_found")),
        Some(roles) if roles.iter().any(|r| r == "admin") => Ok(()),
        Some(_) => Err(Error::new(ErrorKind::Forbidden, "webhook.forbidden")),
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

/// The name and the address as given, or what is wrong with them.
fn checked(name: &str, url: &str) -> Result<(String, String), Error> {
    let (name, url) = (name.trim(), url.trim());
    let mut problems = Vec::new();
    if name.is_empty() || name.chars().count() > 200 || name.contains(char::is_control) {
        problems.push(FieldError::new("name", "structure.name_not_valid"));
    }
    let scheme = url.starts_with("https://") || url.starts_with("http://");
    if !scheme
        || url.len() > 2000
        || url.contains(char::is_whitespace)
        || url.contains(char::is_control)
    {
        problems.push(FieldError::new("url", "webhook.url_not_valid"));
    }
    if problems.is_empty() {
        Ok((name.to_string(), url.to_string()))
    } else {
        Err(Error::not_valid(problems))
    }
}

/// The webhooks of the workspace as they are now, by name. For administrators.
pub async fn list(
    conn: &mut PgConnection,
    workspace: i64,
) -> Result<Vec<no50kyear_core::catalog::Webhook>, Error> {
    admin(conn, workspace).await?;
    let rows: Vec<(i64, String, String, String)> = sqlx::query_as(
        "SELECT id, name, internal_name::text, url FROM meta.webhook WHERE workspace_id = $1 ORDER BY lower(name), id",
    )
    .bind(workspace)
    .fetch_all(&mut *conn)
    .await
    .map_err(internal)?;
    Ok(rows
        .into_iter()
        .map(
            |(id, name, internal_name, url)| no50kyear_core::catalog::Webhook {
                id,
                name,
                internal_name,
                url,
            },
        )
        .collect())
}

/// A new webhook of the workspace; gives its internal name and its secret,
/// which is shown this once. For administrators.
pub async fn create(
    conn: &mut PgConnection,
    workspace: i64,
    name: &str,
    url: &str,
) -> Result<(String, String), Error> {
    admin(conn, workspace).await?;
    let (name, url) = checked(name, url)?;
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM meta.webhook WHERE workspace_id = $1")
            .bind(workspace)
            .fetch_one(&mut *conn)
            .await
            .map_err(internal)?;
    if count >= WEBHOOKS_MAX {
        return Err(Error::new(ErrorKind::Conflict, "webhook.too_many"));
    }
    let base = internal_name_from(&name, "webhook");
    let base = if is_internal_name(&base) {
        base
    } else {
        "webhook".to_string()
    };
    let taken: Vec<String> =
        sqlx::query_scalar("SELECT internal_name::text FROM meta.webhook WHERE workspace_id = $1")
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
    let secret = no50kyear_auth::token::new_token();
    sqlx::query(
        "INSERT INTO meta.webhook (workspace_id, name, internal_name, url, secret, created_by) \
         VALUES ($1, $2, $3, $4, $5, (SELECT meta.ctx_user()))",
    )
    .bind(workspace)
    .bind(&name)
    .bind(&internal_name)
    .bind(&url)
    .bind(&secret)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    crate::audit(
        conn,
        workspace,
        "webhook.created",
        serde_json::json!({ "webhook": internal_name }),
    )
    .await?;
    announce(conn, workspace).await?;
    Ok((internal_name, secret))
}

/// A new secret for a webhook, shown this once; the old one is void.
pub async fn renew_secret(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    webhook: &str,
) -> Result<String, Error> {
    let workspace = catalog.workspace.id;
    admin(conn, workspace).await?;
    let found = catalog
        .webhook(webhook)
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "webhook.not_found"))?;
    let secret = no50kyear_auth::token::new_token();
    sqlx::query("UPDATE meta.webhook SET secret = $2 WHERE id = $1")
        .bind(found.id)
        .bind(&secret)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    crate::audit(
        conn,
        workspace,
        "webhook.secret_renewed",
        serde_json::json!({ "webhook": found.internal_name }),
    )
    .await?;
    Ok(secret)
}

/// Deletes a webhook, with its deliveries; refused while an automation
/// calls it (`webhook.used`, naming one).
pub async fn delete(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    webhook: &str,
) -> Result<(), Error> {
    let workspace = catalog.workspace.id;
    admin(conn, workspace).await?;
    let found = catalog
        .webhook(webhook)
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "webhook.not_found"))?;
    let caller = catalog
        .tables()
        .iter()
        .flat_map(|t| catalog.automations(t.id))
        .find(|a| {
            a.definition()
                .is_some_and(|d| d.webhooks().contains(&webhook))
        });
    if let Some(automation) = caller {
        return Err(
            Error::new(ErrorKind::Conflict, "webhook.used").param("automation", &automation.name)
        );
    }
    sqlx::query("DELETE FROM meta.webhook WHERE id = $1")
        .bind(found.id)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    announce(conn, workspace).await
}

/// The latest calls of a webhook, at most `limit`. For administrators.
pub async fn deliveries(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    webhook: &str,
    limit: i64,
) -> Result<Vec<Delivery>, Error> {
    admin(conn, catalog.workspace.id).await?;
    let found = catalog
        .webhook(webhook)
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "webhook.not_found"))?;
    type Row = (
        i64,
        String,
        Option<i64>,
        String,
        i32,
        Option<i32>,
        Option<String>,
        DateTime<Utc>,
        Option<DateTime<Utc>>,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, event, record_id, state, attempts, last_status, last_error, created_at, delivered_at \
         FROM meta.webhook_delivery WHERE webhook_id = $1 ORDER BY id DESC LIMIT $2",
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
                event,
                record,
                state,
                attempts,
                last_status,
                last_error,
                created_at,
                delivered_at,
            )| {
                Delivery {
                    id,
                    event,
                    record,
                    state,
                    attempts,
                    last_status,
                    last_error,
                    created_at,
                    delivered_at,
                }
            },
        )
        .collect())
}

/// Calls again: the delivery waits once more and a job of its own takes
/// it. For administrators.
pub async fn redeliver(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    webhook: &str,
    delivery: i64,
) -> Result<(), Error> {
    admin(conn, catalog.workspace.id).await?;
    let found = catalog
        .webhook(webhook)
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "webhook.not_found"))?;
    let updated = sqlx::query(
        "UPDATE meta.webhook_delivery SET state = 'waiting', delivered_at = NULL WHERE id = $1 AND webhook_id = $2",
    )
    .bind(delivery)
    .bind(found.id)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    if updated.rows_affected() == 0 {
        return Err(Error::new(
            ErrorKind::NotFound,
            "webhook.delivery_not_found",
        ));
    }
    enqueue(conn, catalog.workspace.id, delivery).await
}

async fn enqueue(conn: &mut PgConnection, workspace: i64, delivery: i64) -> Result<(), Error> {
    no50kyear_jobs::enqueue(
        conn,
        &no50kyear_jobs::NewJob::new(
            Some(workspace),
            DELIVER_JOB,
            json!({ "delivery": delivery }),
        )
        .attempts(ATTEMPTS),
    )
    .await
    .map_err(internal)?;
    Ok(())
}

/// A record as a call carries it: the REST API's shape, the fields the
/// caller reads.
pub(crate) fn shown(records: &Records, record: &Record) -> Value {
    let mut fields = Map::new();
    for field in records.readable() {
        fields.insert(
            field.internal_name.clone(),
            record.value(field.id).to_json(),
        );
    }
    json!({
        "id": record.id,
        "rev": record.rev,
        "created_at": record.created_at.to_rfc3339_opts(SecondsFormat::Micros, true),
        "updated_at": record.updated_at.to_rfc3339_opts(SecondsFormat::Micros, true),
        "fields": fields,
    })
}

impl Records<'_> {
    /// Puts a call of `webhook` about record `id` in the queue, in the
    /// caller's transaction: the body is made now, from the record as the
    /// caller reads it.
    pub(crate) async fn call_webhook(
        &self,
        conn: &mut PgConnection,
        webhook: &str,
        automation: &str,
        automation_id: i64,
        event: &str,
        id: i64,
    ) -> Result<(), Error> {
        let workspace = self.catalog.workspace.id;
        let found = self.catalog.webhook(webhook).ok_or_else(|| {
            Error::new(ErrorKind::NotValid, "automation.not_runnable")
                .param("automation", automation)
        })?;
        let record = self.get(conn, id).await?;
        let body = json!({
            "event": event,
            "workspace": workspace,
            "table": self.table.internal_name,
            "automation": automation,
            "record": shown(self, &record),
        });
        let delivery: i64 = sqlx::query_scalar(
            "INSERT INTO meta.webhook_delivery (workspace_id, webhook_id, automation_id, record_id, event, payload, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6, (SELECT meta.ctx_user())) RETURNING id",
        )
        .bind(workspace)
        .bind(found.id)
        .bind(automation_id)
        .bind(id)
        .bind(event)
        .bind(body)
        .fetch_one(&mut *conn)
        .await
        .map_err(internal)?;
        enqueue(conn, workspace, delivery).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_is_signed_over_its_time_and_body() {
        // What `printf '1700000000.{}' | openssl dgst -sha256 -hmac secret`
        // says.
        assert_eq!(
            signature("secret", 1_700_000_000, "{}"),
            "b8569b78799ff9e3cbff0fc2d63a33a2b57f3282abd07c37ae5e8e7d79a5f163"
        );
    }
}
