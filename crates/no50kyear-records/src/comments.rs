// SPDX-License-Identifier: MIT OR Apache-2.0

//! Comments on records, with mentions (plan 5.6).
//!
//! A comment is a row of `ws_<n>.comment` (migration 20), read and written
//! on the caller's transaction. The policies of each table decide (made by
//! the DDL engine with the table): whoever can read the record reads its
//! comments and may write one as themselves; its author or an
//! administrator removes it. The checks here say so first, with a message.
//!
//! A comment can mention members of the workspace, chosen by the writer —
//! there is no syntax in the text. Each one mentioned is told by a row of
//! `meta.notification`, which carries ids only: what they are shown is
//! read again as them.

use crate::{Records, internal, not_found, people_of};
use chrono::{DateTime, Utc};
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use sqlx::{PgConnection, Row};
use uuid::Uuid;

/// Longest comment, in characters.
pub const BODY_MAX: usize = 10_000;
/// Most people one comment mentions.
pub const MENTIONS_MAX: usize = 20;
/// Most comments of a record shown, newest last.
pub const SHOWN_MAX: i64 = 200;

/// A comment as its reader sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct Comment {
    pub id: i64,
    pub author: Uuid,
    /// Empty if they are no member any more.
    pub author_name: String,
    pub body: String,
    /// The people mentioned: (id, name; empty if no member any more).
    pub mentions: Vec<(Uuid, String)>,
    pub created_at: DateTime<Utc>,
}

/// What writing a comment did.
#[derive(Debug, Clone, PartialEq)]
pub struct Written {
    pub id: i64,
    /// Who is told of it.
    pub told: Vec<Uuid>,
}

fn bad(problem: FieldError) -> Error {
    Error::not_valid(vec![problem])
}

/// The text as it is kept, or why it cannot be.
pub fn checked_body(body: &str) -> Result<String, Error> {
    let body = body.replace("\r\n", "\n");
    let body = body.trim();
    if body.is_empty()
        || body.chars().count() > BODY_MAX
        || body
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err(bad(FieldError::new("body", "comment.body_not_valid")));
    }
    Ok(body.to_string())
}

impl Records<'_> {
    fn comment_schema(&self) -> &str {
        // `ws_<n>` from the catalog, which checked it.
        &self.catalog.workspace.schema_name
    }

    /// The comments of a record the caller may read, oldest first.
    /// `record.not_found` if they may not read the record.
    pub async fn comments(
        &self,
        conn: &mut PgConnection,
        record: i64,
    ) -> Result<Vec<Comment>, Error> {
        self.get(conn, record).await?;
        let sql = format!(
            "SELECT c.id, c.author, c.body, c.mentions, c.created_at, \
                    (SELECT m.display_name FROM meta.workspace_members($1) m WHERE m.user_id = c.author) AS author_name \
             FROM {}.comment c WHERE c.tbl = $2 AND c.rec_id = $3 \
             ORDER BY c.id DESC LIMIT $4",
            self.comment_schema()
        );
        let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(self.catalog.workspace.id)
            .bind(self.table().id)
            .bind(record)
            .bind(SHOWN_MAX)
            .fetch_all(&mut *conn)
            .await
            .map_err(internal)?;
        let people = people_of(conn, self.catalog.workspace.id).await?;
        let name = |id: &Uuid| {
            people
                .iter()
                .find(|p| p.id == *id)
                .map(|p| p.name.clone())
                .unwrap_or_default()
        };
        let mut all: Vec<Comment> = rows
            .iter()
            .map(|r| {
                let mentions: Vec<Uuid> = r.get("mentions");
                Comment {
                    id: r.get("id"),
                    author: r.get("author"),
                    author_name: r
                        .get::<Option<String>, _>("author_name")
                        .unwrap_or_default(),
                    body: r.get("body"),
                    mentions: mentions.iter().map(|m| (*m, name(m))).collect(),
                    created_at: r.get("created_at"),
                }
            })
            .collect();
        all.reverse();
        Ok(all)
    }

    /// Writes a comment on a record as the caller, and tells the members
    /// it mentions. `record.not_found` if they may not read the record.
    pub async fn add_comment(
        &self,
        conn: &mut PgConnection,
        record: i64,
        body: &str,
        mentions: &[Uuid],
    ) -> Result<Written, Error> {
        let body = checked_body(body)?;
        self.get(conn, record).await?;
        let me: Option<Uuid> = sqlx::query_scalar("SELECT meta.ctx_user()")
            .fetch_one(&mut *conn)
            .await
            .map_err(internal)?;
        let me = me.ok_or_else(|| Error::new(ErrorKind::Unauthenticated, "auth.required"))?;
        let mut told: Vec<Uuid> = Vec::new();
        for id in mentions {
            if !told.contains(id) && *id != me {
                told.push(*id);
            }
        }
        if told.len() > MENTIONS_MAX {
            return Err(bad(FieldError::new(
                "mentions",
                "comment.mentions_not_valid",
            )));
        }
        let people = people_of(conn, self.catalog.workspace.id).await?;
        if told.iter().any(|id| people.iter().all(|p| p.id != *id)) {
            return Err(bad(FieldError::new(
                "mentions",
                "comment.mentions_not_valid",
            )));
        }
        let sql = format!(
            "INSERT INTO {}.comment (tbl, rec_id, author, body, mentions) \
             VALUES ($1, $2, (SELECT meta.ctx_user()), $3, $4) RETURNING id",
            self.comment_schema()
        );
        let id: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .bind(self.table().id)
            .bind(record)
            .bind(&body)
            .bind(&told)
            .fetch_one(&mut *conn)
            .await
            .map_err(internal)?;
        if !told.is_empty() {
            sqlx::query(
                "INSERT INTO meta.notification (user_id, workspace_id, kind, tbl_id, rec_id, comment_id, actor) \
                 SELECT u, $2, 'mention', $3, $4, $5, (SELECT meta.ctx_user()) FROM unnest($1::uuid[]) AS u",
            )
            .bind(&told)
            .bind(self.catalog.workspace.id)
            .bind(self.table().id)
            .bind(record)
            .bind(id)
            .execute(&mut *conn)
            .await
            .map_err(internal)?;
        }
        Ok(Written { id, told })
    }

    /// Removes a comment of a record: its author's own, or any for an
    /// administrator.
    pub async fn remove_comment(
        &self,
        conn: &mut PgConnection,
        record: i64,
        comment: i64,
    ) -> Result<(), Error> {
        self.get(conn, record).await?;
        let schema = self.comment_schema();
        let sql =
            format!("DELETE FROM {schema}.comment WHERE id = $1 AND tbl = $2 AND rec_id = $3");
        let done = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(comment)
            .bind(self.table().id)
            .bind(record)
            .execute(&mut *conn)
            .await
            .map_err(internal)?;
        if done.rows_affected() > 0 {
            return Ok(());
        }
        // Not removed: not there, or not the caller's.
        let sql = format!(
            "SELECT EXISTS (SELECT FROM {schema}.comment WHERE id = $1 AND tbl = $2 AND rec_id = $3)"
        );
        let seen: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .bind(comment)
            .bind(self.table().id)
            .bind(record)
            .fetch_one(&mut *conn)
            .await
            .map_err(internal)?;
        if seen {
            Err(Error::new(ErrorKind::Forbidden, "comment.not_yours"))
        } else {
            Err(Error::new(ErrorKind::NotFound, "comment.not_found"))
        }
    }
}

/// The text of a comment if the caller may read it (its record): for the
/// notifications, whose rows carry only ids.
pub async fn readable_body(
    conn: &mut PgConnection,
    schema: &str,
    table: i64,
    comment: i64,
) -> Result<Option<String>, Error> {
    if !no50kyear_core::catalog::is_schema_name(schema) {
        return Err(not_found(comment));
    }
    let sql = format!("SELECT body FROM {schema}.comment WHERE id = $1 AND tbl = $2");
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(comment)
        .bind(table)
        .fetch_optional(conn)
        .await
        .map_err(internal)
}
