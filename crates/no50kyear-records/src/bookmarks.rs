// SPDX-License-Identifier: MIT OR Apache-2.0

//! Bookmarks (plan 5.6): addresses inside a workspace a person keeps for
//! themselves — a view as it is filtered, a record, a page with its
//! parameters. A row of `meta.bookmark` that only its owner reads and
//! writes (migration 20). A bookmark is only an address: what it leads to
//! is checked when it is opened, like any other.

use crate::internal;
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use sqlx::{PgConnection, Row};

/// Most bookmarks a person keeps in one workspace.
pub const BOOKMARKS_MAX: i64 = 100;
const TITLE_MAX: usize = 200;
const PATH_MAX: usize = 2000;

#[derive(Debug, Clone, PartialEq)]
pub struct Bookmark {
    pub id: i64,
    pub title: String,
    pub path: String,
}

/// Whether a path is one inside workspace `ws`: `/w/<ws>` or below, with a
/// query string perhaps, nothing that leads to another site.
pub fn inside(ws: i64, path: &str) -> bool {
    let base = format!("/w/{ws}");
    let rest = match path.strip_prefix(&base) {
        Some(rest) => rest,
        None => return false,
    };
    (rest.is_empty() || rest.starts_with('/') || rest.starts_with('?'))
        && path.len() <= PATH_MAX
        && !path.contains("//")
        && !path.contains('\\')
        && !path.contains('#')
        && !path.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// The caller's bookmarks in a workspace, in their order.
pub async fn list(conn: &mut PgConnection, ws: i64) -> Result<Vec<Bookmark>, Error> {
    let rows = sqlx::query(
        "SELECT id, title, path FROM meta.bookmark WHERE workspace_id = $1 ORDER BY position, id",
    )
    .bind(ws)
    .fetch_all(conn)
    .await
    .map_err(internal)?;
    Ok(rows
        .iter()
        .map(|r| Bookmark {
            id: r.get("id"),
            title: r.get("title"),
            path: r.get("path"),
        })
        .collect())
}

/// Keeps an address of the workspace for the caller, last of their
/// bookmarks; one they have already is kept once, under the new title.
pub async fn add(conn: &mut PgConnection, ws: i64, title: &str, path: &str) -> Result<(), Error> {
    if !inside(ws, path) {
        return Err(Error::not_valid(vec![FieldError::new(
            "path",
            "bookmark.path_not_valid",
        )]));
    }
    let title = title.trim();
    let title: String = if title.is_empty() { path } else { title }
        .chars()
        .filter(|c| !c.is_control())
        .take(TITLE_MAX)
        .collect();
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM meta.bookmark WHERE workspace_id = $1")
            .bind(ws)
            .fetch_one(&mut *conn)
            .await
            .map_err(internal)?;
    if count >= BOOKMARKS_MAX {
        return Err(Error::new(ErrorKind::Conflict, "bookmark.too_many"));
    }
    sqlx::query(
        "INSERT INTO meta.bookmark (user_id, workspace_id, title, path, position) \
         VALUES ((SELECT meta.ctx_user()), $1, $2, $3, \
                 (SELECT coalesce(max(position), 0) + 1 FROM meta.bookmark WHERE workspace_id = $1)) \
         ON CONFLICT (user_id, workspace_id, path) DO UPDATE SET title = EXCLUDED.title",
    )
    .bind(ws)
    .bind(&title)
    .bind(path)
    .execute(conn)
    .await
    .map_err(internal)?;
    Ok(())
}

/// Removes one of the caller's bookmarks.
pub async fn remove(conn: &mut PgConnection, ws: i64, id: i64) -> Result<(), Error> {
    let done = sqlx::query("DELETE FROM meta.bookmark WHERE id = $1 AND workspace_id = $2")
        .bind(id)
        .bind(ws)
        .execute(conn)
        .await
        .map_err(internal)?;
    if done.rows_affected() == 0 {
        return Err(Error::new(ErrorKind::NotFound, "bookmark.not_found"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::inside;

    #[test]
    fn a_bookmark_stays_inside_its_workspace() {
        assert!(inside(4, "/w/4"));
        assert!(inside(4, "/w/4/a/lab/t/items/v/all?q=bolt&filter=eyJ"));
        assert!(!inside(4, "/w/40/a/lab"));
        assert!(!inside(4, "/w/5/a/lab"));
        assert!(!inside(4, "https://evil.test/w/4"));
        assert!(!inside(4, "/w/4//evil.test"));
        assert!(!inside(4, "/w/4/a\\b"));
        assert!(!inside(4, "/w/4/a b"));
    }
}
