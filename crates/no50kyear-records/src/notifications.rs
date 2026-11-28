// SPDX-License-Identifier: MIT OR Apache-2.0

//! What people are told (plan 5.6): a row of `meta.notification` per
//! mention, by ids only, readable and markable by the person told alone
//! (migration 20). The comment it is about is read again, as them, when it
//! is shown: someone who cannot read the record sees that they were
//! mentioned, and nothing of it.

use crate::internal;
use chrono::{DateTime, Utc};
use no50kyear_core::error::Error;
use sqlx::{PgConnection, Row};

/// Most notifications listed.
pub const LISTED_MAX: i64 = 100;

#[derive(Debug, Clone, PartialEq)]
pub struct Notification {
    pub id: i64,
    pub workspace_id: i64,
    pub workspace: String,
    /// `ws_<n>`, where the comment is.
    pub schema: String,
    pub tbl_id: i64,
    pub rec_id: i64,
    pub comment_id: i64,
    /// Who mentioned them; empty if no member any more.
    pub actor: String,
    pub created_at: DateTime<Utc>,
    pub read: bool,
}

/// The caller's notifications, newest first, of the workspaces they are
/// still a member of.
pub async fn list(conn: &mut PgConnection) -> Result<Vec<Notification>, Error> {
    let rows = sqlx::query(
        "SELECT n.id, n.workspace_id, w.name AS workspace, w.schema_name, n.tbl_id, n.rec_id, n.comment_id, \
                n.created_at, n.read_at IS NOT NULL AS read, \
                (SELECT m.display_name FROM meta.workspace_members(n.workspace_id) m WHERE m.user_id = n.actor) AS actor \
         FROM meta.notification n JOIN meta.workspace w ON w.id = n.workspace_id \
         ORDER BY n.id DESC LIMIT $1",
    )
    .bind(LISTED_MAX)
    .fetch_all(conn)
    .await
    .map_err(internal)?;
    Ok(rows
        .iter()
        .map(|r| Notification {
            id: r.get("id"),
            workspace_id: r.get("workspace_id"),
            workspace: r.get("workspace"),
            schema: r.get("schema_name"),
            tbl_id: r.get("tbl_id"),
            rec_id: r.get("rec_id"),
            comment_id: r.get("comment_id"),
            actor: r.get::<Option<String>, _>("actor").unwrap_or_default(),
            created_at: r.get("created_at"),
            read: r.get("read"),
        })
        .collect())
}

/// How many of the caller's notifications are not read yet.
pub async fn unread(conn: &mut PgConnection) -> Result<i64, Error> {
    sqlx::query_scalar(
        "SELECT count(*) FROM meta.notification n JOIN meta.workspace w ON w.id = n.workspace_id \
         WHERE n.read_at IS NULL",
    )
    .fetch_one(conn)
    .await
    .map_err(internal)
}

/// Marks one notification of the caller as read (or all, with None), and
/// gives the one it marked.
pub async fn mark_read(
    conn: &mut PgConnection,
    id: Option<i64>,
) -> Result<Option<Notification>, Error> {
    sqlx::query("UPDATE meta.notification SET read_at = now() WHERE read_at IS NULL AND ($1::bigint IS NULL OR id = $1)")
        .bind(id)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    let Some(id) = id else { return Ok(None) };
    Ok(list(conn).await?.into_iter().find(|n| n.id == id))
}
