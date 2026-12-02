// SPDX-License-Identifier: MIT OR Apache-2.0

//! The documents area of a workspace (plan 7.4, PROGRESS Q147): folders
//! of files that belong to no record, the files filed in them, a search of
//! names and of the text found in files, the records a file is attached
//! to, and links that give one file to whoever has them until they expire.
//!
//! Everything runs on the caller's transaction. Row-level security decides
//! which folders a member sees (migration 34: by `read_roles`); a folder is
//! shown only if every folder above it is too, which is checked here. The
//! files of a folder are for whoever sees the folder — `files::held` says
//! so to `Files::find`. Administrators and editors make, rename, move and
//! remove folders and files; a file comes into the area only from the
//! person who uploaded it or an administrator (`Found::Granted`).

use crate::internal;
use crate::prints::checked_roles;
use chrono::{DateTime, Utc};
use no50kyear_core::catalog::{FieldState, FieldType, TableState, WorkspaceCatalog};
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use no50kyear_query::Target;
use sqlx::{PgConnection, Row};
use std::collections::{BTreeMap, HashMap};

/// Longest name of a folder, in characters.
pub const NAME_MAX: usize = 200;
/// How deep folders go.
pub const DEPTH_MAX: usize = 8;
/// Most files a listing or a search shows.
pub const LIST_MAX: i64 = 200;
/// Most records shown as holding one file.
pub const HOLDERS_MAX: u64 = 500;
/// The longest a link to a file lasts, in days.
pub const SHARE_DAYS_MAX: i64 = 90;

/// A folder as the caller sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct Folder {
    pub id: i64,
    pub parent: Option<i64>,
    pub name: String,
    pub read_roles: Option<Vec<String>>,
}

/// A file of the area or of a record, as a listing shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Filed {
    pub id: i64,
    pub file_name: String,
    pub content_type: String,
    pub size_bytes: i64,
    pub created_at: DateTime<Utc>,
    pub thumbnail: bool,
    /// The folder it is filed in; none: it is a file of records only.
    pub folder: Option<i64>,
    /// Whether the caller uploaded it.
    pub own: bool,
}

/// A record that holds a file, as the caller may read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    pub app: String,
    pub table: String,
    pub table_name: String,
    pub record: i64,
}

/// A link to a file, without its token (which is shown once, when made).
#[derive(Debug, Clone, PartialEq)]
pub struct Share {
    pub id: i64,
    pub document: i64,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub own: bool,
}

fn bad(problem: FieldError) -> Error {
    Error::not_valid(vec![problem])
}

fn no_folder() -> Error {
    Error::new(ErrorKind::NotFound, "documents.folder_not_found")
}

fn no_file() -> Error {
    Error::new(ErrorKind::NotFound, "file.not_found")
}

/// The caller's role tokens in the workspace; none for whoever is no
/// member (a link session included).
async fn tokens(conn: &mut PgConnection, workspace: i64) -> Result<Option<Vec<String>>, Error> {
    sqlx::query_scalar("SELECT meta.ctx_roles($1)")
        .bind(workspace)
        .fetch_one(conn)
        .await
        .map_err(internal)
}

/// Whether the caller may change the area: administrators and editors.
pub async fn may_write(conn: &mut PgConnection, workspace: i64) -> Result<bool, Error> {
    Ok(tokens(conn, workspace)
        .await?
        .is_some_and(|t| t.iter().any(|r| r == "admin" || r == "editor")))
}

async fn only_writers(conn: &mut PgConnection, workspace: i64) -> Result<(), Error> {
    if may_write(conn, workspace).await? {
        Ok(())
    } else {
        Err(Error::new(ErrorKind::Forbidden, "documents.forbidden"))
    }
}

/// The folders the caller sees: those row-level security lets through
/// whose every folder above is let through too, by name.
pub async fn folders(conn: &mut PgConnection, workspace: i64) -> Result<Vec<Folder>, Error> {
    let rows = sqlx::query(
        "SELECT id, parent_id, name, read_roles FROM meta.folder WHERE workspace_id = $1 \
         ORDER BY lower(name), id",
    )
    .bind(workspace)
    .fetch_all(conn)
    .await
    .map_err(internal)?;
    let all: Vec<Folder> = rows
        .iter()
        .map(|r| Folder {
            id: r.get("id"),
            parent: r.get("parent_id"),
            name: r.get("name"),
            read_roles: r.get("read_roles"),
        })
        .collect();
    let parents: HashMap<i64, Option<i64>> = all.iter().map(|f| (f.id, f.parent)).collect();
    let reachable = |mut at: Option<i64>| {
        for _ in 0..=DEPTH_MAX {
            match at {
                None => return true,
                Some(id) => match parents.get(&id) {
                    Some(parent) => at = *parent,
                    None => return false,
                },
            }
        }
        false
    };
    Ok(all
        .iter()
        .filter(|f| reachable(Some(f.id)))
        .cloned()
        .collect())
}

/// A folder the caller sees, by number.
pub async fn folder(conn: &mut PgConnection, workspace: i64, id: i64) -> Result<Folder, Error> {
    folders(conn, workspace)
        .await?
        .into_iter()
        .find(|f| f.id == id)
        .ok_or_else(no_folder)
}

/// The folders from the top down to this one.
pub fn path(all: &[Folder], id: i64) -> Vec<Folder> {
    let mut out = Vec::new();
    let mut at = Some(id);
    while let Some(id) = at {
        match all.iter().find(|f| f.id == id) {
            Some(f) if out.len() <= DEPTH_MAX => {
                out.push(f.clone());
                at = f.parent;
            }
            _ => break,
        }
    }
    out.reverse();
    out
}

fn checked_name(name: &str) -> Result<String, Error> {
    let name = name.trim();
    if name.is_empty()
        || name.chars().count() > NAME_MAX
        || name.chars().any(char::is_control)
        || name.contains('/')
    {
        return Err(bad(FieldError::new("name", "documents.name_not_valid")));
    }
    Ok(name.to_string())
}

fn taken(e: sqlx::Error) -> Error {
    match &e {
        sqlx::Error::Database(d) if d.constraint() == Some("folder_name") => {
            bad(FieldError::new("name", "documents.name_taken"))
        }
        _ => internal(e),
    }
}

/// A new folder in `parent` (none: at the top). For writers.
pub async fn create_folder(
    conn: &mut PgConnection,
    workspace: i64,
    parent: Option<i64>,
    name: &str,
) -> Result<i64, Error> {
    only_writers(conn, workspace).await?;
    let name = checked_name(name)?;
    if let Some(parent) = parent {
        let all = folders(conn, workspace).await?;
        if !all.iter().any(|f| f.id == parent) {
            return Err(no_folder());
        }
        if path(&all, parent).len() >= DEPTH_MAX {
            return Err(bad(FieldError::new("name", "documents.too_deep")));
        }
    }
    sqlx::query_scalar(
        "INSERT INTO meta.folder (workspace_id, parent_id, name, created_by) \
         VALUES ($1, $2, $3, (SELECT meta.ctx_user())) RETURNING id",
    )
    .bind(workspace)
    .bind(parent)
    .bind(&name)
    .fetch_one(conn)
    .await
    .map_err(taken)
}

/// Renames a folder and sets who reads it. For writers; who reads it is
/// set by administrators only.
pub async fn change_folder(
    conn: &mut PgConnection,
    workspace: i64,
    id: i64,
    name: &str,
    read_roles: Option<&[String]>,
) -> Result<(), Error> {
    only_writers(conn, workspace).await?;
    let current = folder(conn, workspace, id).await?;
    let name = checked_name(name)?;
    let admin = tokens(conn, workspace)
        .await?
        .is_some_and(|t| t.iter().any(|r| r == "admin"));
    let roles = if admin {
        checked_roles(conn, workspace, read_roles).await?
    } else {
        current.read_roles
    };
    sqlx::query(
        "UPDATE meta.folder SET name = $3, read_roles = $4 WHERE workspace_id = $1 AND id = $2",
    )
    .bind(workspace)
    .bind(id)
    .bind(&name)
    .bind(roles)
    .execute(conn)
    .await
    .map_err(taken)?;
    Ok(())
}

/// Removes an empty folder. For writers.
pub async fn delete_folder(conn: &mut PgConnection, workspace: i64, id: i64) -> Result<(), Error> {
    only_writers(conn, workspace).await?;
    folder(conn, workspace, id).await?;
    // Counted past what the caller sees: a folder is empty for everyone or not.
    let full: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM meta.document WHERE workspace_id = $1 AND folder_id = $2 AND state <> 'deleted') \
             OR EXISTS (SELECT FROM meta.folder WHERE workspace_id = $1 AND parent_id = $2)",
    )
    .bind(workspace)
    .bind(id)
    .fetch_one(&mut *conn)
    .await
    .map_err(internal)?;
    if full {
        return Err(Error::new(
            ErrorKind::Conflict,
            "documents.folder_not_empty",
        ));
    }
    // Deleted files that still name it let go of it.
    sqlx::query(
        "UPDATE meta.document SET folder_id = NULL WHERE workspace_id = $1 AND folder_id = $2",
    )
    .bind(workspace)
    .bind(id)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    let gone = sqlx::query("DELETE FROM meta.folder WHERE workspace_id = $1 AND id = $2")
        .bind(workspace)
        .bind(id)
        .execute(conn)
        .await
        .map_err(internal)?;
    if gone.rows_affected() == 0 {
        return Err(no_folder());
    }
    Ok(())
}

/// The folder a file is filed in, if the caller sees it.
async fn filed_in(
    conn: &mut PgConnection,
    workspace: i64,
    document: i64,
) -> Result<Option<i64>, Error> {
    let folder: Option<Option<i64>> = sqlx::query_scalar(
        "SELECT folder_id FROM meta.document WHERE workspace_id = $1 AND id = $2 AND state <> 'deleted'",
    )
    .bind(workspace)
    .bind(document)
    .fetch_optional(&mut *conn)
    .await
    .map_err(internal)?;
    let Some(Some(folder)) = folder else {
        return Ok(None);
    };
    Ok(folders(conn, workspace)
        .await?
        .iter()
        .any(|f| f.id == folder)
        .then_some(folder))
}

/// Files a document in a folder. `granted`: the caller may have the
/// document whatever holds it (`Found::Granted`: they uploaded it or
/// administer the workspace); otherwise only a file already filed in a
/// folder they see can be moved. For writers.
pub async fn file(
    conn: &mut PgConnection,
    workspace: i64,
    document: i64,
    folder_id: i64,
    granted: bool,
) -> Result<(), Error> {
    only_writers(conn, workspace).await?;
    folder(conn, workspace, folder_id).await?;
    if !granted && filed_in(conn, workspace, document).await?.is_none() {
        return Err(no_file());
    }
    let done = sqlx::query(
        "UPDATE meta.document SET folder_id = $3, state = 'attached' \
         WHERE workspace_id = $1 AND id = $2 AND state <> 'deleted'",
    )
    .bind(workspace)
    .bind(document)
    .bind(folder_id)
    .execute(conn)
    .await
    .map_err(internal)?;
    if done.rows_affected() == 0 {
        return Err(no_file());
    }
    Ok(())
}

/// Takes a file out of the area. What no record holds is swept away by
/// the nightly cleanup. For writers, of files in a folder they see.
pub async fn unfile(conn: &mut PgConnection, workspace: i64, document: i64) -> Result<(), Error> {
    only_writers(conn, workspace).await?;
    if filed_in(conn, workspace, document).await?.is_none() {
        return Err(no_file());
    }
    sqlx::query("UPDATE meta.document SET folder_id = NULL WHERE workspace_id = $1 AND id = $2")
        .bind(workspace)
        .bind(document)
        .execute(conn)
        .await
        .map_err(internal)?;
    Ok(())
}

fn filed_of(row: &sqlx::postgres::PgRow) -> Filed {
    Filed {
        id: row.get("id"),
        file_name: row.get("file_name"),
        content_type: row.get("content_type"),
        size_bytes: row.get("size_bytes"),
        created_at: row.get("created_at"),
        thumbnail: row.get("thumbnail"),
        folder: row.get("folder_id"),
        own: row.get("own"),
    }
}

const FILED: &str = "SELECT id, file_name, content_type, size_bytes, created_at, thumbnail, folder_id, \
                     coalesce(created_by = meta.ctx_user(), false) AS own FROM meta.document ";

/// The files of a folder the caller sees, by name.
pub async fn list(
    conn: &mut PgConnection,
    workspace: i64,
    folder_id: i64,
) -> Result<Vec<Filed>, Error> {
    folder(conn, workspace, folder_id).await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{FILED} WHERE workspace_id = $1 AND folder_id = $2 AND state <> 'deleted' \
         ORDER BY lower(file_name), id LIMIT {LIST_MAX}"
    )))
    .bind(workspace)
    .bind(folder_id)
    .fetch_all(conn)
    .await
    .map_err(internal)?;
    Ok(rows.iter().map(filed_of).collect())
}

/// The newest files of the documents area the caller sees — filed in a
/// folder they see, and every folder above it (plan 7.8, the home page of
/// a workspace).
pub async fn recent(
    conn: &mut PgConnection,
    workspace: i64,
    limit: i64,
) -> Result<Vec<Filed>, Error> {
    let seen: Vec<i64> = folders(conn, workspace)
        .await?
        .iter()
        .map(|f| f.id)
        .collect();
    if seen.is_empty() {
        return Ok(Vec::new());
    }
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{FILED} WHERE workspace_id = $1 AND folder_id = ANY($2) AND state <> 'deleted' \
         ORDER BY created_at DESC, id DESC LIMIT $3"
    )))
    .bind(workspace)
    .bind(&seen)
    .bind(limit.clamp(1, LIST_MAX))
    .fetch_all(conn)
    .await
    .map_err(internal)?;
    Ok(rows.iter().map(filed_of).collect())
}

/// The files whose name or text has these words: those filed in folders
/// the caller sees, and those of records the caller reads. Newest first.
pub async fn search(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    words: &str,
) -> Result<Vec<Filed>, Error> {
    let workspace = catalog.workspace.id;
    let words = words.trim();
    if words.is_empty() {
        return Ok(Vec::new());
    }
    let like = format!(
        "%{}%",
        words
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    );
    // Candidates first, by name or text; then only what the caller may have.
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{FILED} WHERE workspace_id = $1 AND state <> 'deleted' \
           AND (file_name ILIKE $2 \
                OR to_tsvector('simple', coalesce(text_content, '')) @@ websearch_to_tsquery('simple', $3)) \
         ORDER BY created_at DESC, id DESC LIMIT 2000"
    )))
    .bind(workspace)
    .bind(&like)
    .bind(words)
    .fetch_all(&mut *conn)
    .await
    .map_err(internal)?;
    let found: Vec<Filed> = rows.iter().map(filed_of).collect();
    let seen: Vec<i64> = folders(conn, workspace)
        .await?
        .iter()
        .map(|f| f.id)
        .collect();
    let loose: Vec<i64> = found
        .iter()
        .filter(|f| f.folder.is_none_or(|id| !seen.contains(&id)))
        .map(|f| f.id)
        .collect();
    let held = holders(conn, catalog, &loose).await?;
    Ok(found
        .into_iter()
        .filter(|f| f.folder.is_some_and(|id| seen.contains(&id)) || held.contains_key(&f.id))
        .take(LIST_MAX as usize)
        .collect())
}

/// The records the caller reads that hold any of these documents, by
/// document: through every file field the caller may read, of tables of
/// apps open to them — as `files::held` asks.
pub async fn holders(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    documents: &[i64],
) -> Result<BTreeMap<i64, Vec<Holder>>, Error> {
    let mut out: BTreeMap<i64, Vec<Holder>> = BTreeMap::new();
    if documents.is_empty() {
        return Ok(out);
    }
    let Some(tokens) = tokens(conn, catalog.workspace.id).await? else {
        return Ok(out);
    };
    let admin = tokens.iter().any(|t| t == "admin");
    for table in catalog
        .tables()
        .iter()
        .filter(|t| t.state == TableState::Active)
    {
        let Some(app) = catalog
            .apps()
            .iter()
            .find(|a| a.id == table.app_id)
            .filter(|a| a.visible_to(&tokens))
        else {
            continue;
        };
        for field in table.fields.iter().filter(|f| {
            f.ty.holds_documents()
                && f.state == FieldState::Active
                && f.physical_column.is_some()
                && (admin
                    || f.readable_roles
                        .as_ref()
                        .is_none_or(|roles| tokens.iter().any(|t| roles.contains(t))))
        }) {
            let target = Target {
                schema: &catalog.workspace.schema_name,
                table,
                catalog: Some(catalog),
            };
            let (sql, bound) =
                no50kyear_query::select_holders(target, field, documents, HOLDERS_MAX);
            let rows = sqlx::query_with(sqlx::AssertSqlSafe(sql), bound)
                .fetch_all(&mut *conn)
                .await
                .map_err(internal)?;
            for row in rows {
                let record: i64 = row.get("id");
                let docs: Vec<Option<i64>> = if field.ty == FieldType::Files {
                    row.get("docs")
                } else {
                    vec![row.get("docs")]
                };
                for doc in docs.into_iter().flatten().filter(|d| documents.contains(d)) {
                    let list = out.entry(doc).or_default();
                    let holder = Holder {
                        app: app.internal_name.clone(),
                        table: table.internal_name.clone(),
                        table_name: table.name.clone(),
                        record,
                    };
                    if !list.contains(&holder) {
                        list.push(holder);
                    }
                }
            }
        }
    }
    Ok(out)
}

/// Whether a document is filed in a folder the caller sees: then it is
/// theirs to read, as a file a record they read holds.
pub(crate) async fn in_seen_folder(
    conn: &mut PgConnection,
    workspace: i64,
    document: i64,
) -> Result<bool, Error> {
    Ok(filed_in(conn, workspace, document).await?.is_some())
}

/// A new link to a document the caller may have (the caller of this
/// function has made sure: `Files::find` and `files::held`), valid for
/// `days`. Returns the token, which is not kept: only its SHA-256 is.
pub async fn share(
    conn: &mut PgConnection,
    workspace: i64,
    document: i64,
    days: i64,
) -> Result<(String, DateTime<Utc>), Error> {
    if !(1..=SHARE_DAYS_MAX).contains(&days) {
        return Err(bad(FieldError::new("days", "documents.days_not_valid")
            .param("most", SHARE_DAYS_MAX.to_string())));
    }
    if tokens(conn, workspace).await?.is_none() {
        return Err(no_file());
    }
    let token = no50kyear_auth::token::new_token();
    let sha = no50kyear_auth::token::hash(&token);
    let expires: DateTime<Utc> = sqlx::query_scalar(
        "INSERT INTO meta.file_share (workspace_id, document_id, token_sha, expires_at, created_by) \
         VALUES ($1, $2, $3, now() + make_interval(days => $4::int), (SELECT meta.ctx_user())) \
         RETURNING expires_at",
    )
    .bind(workspace)
    .bind(document)
    .bind(sha.as_slice())
    .bind(days as i32)
    .fetch_one(conn)
    .await
    .map_err(internal)?;
    Ok((token, expires))
}

/// The links to a document the caller sees: their own, or all for an
/// administrator.
pub async fn shares(
    conn: &mut PgConnection,
    workspace: i64,
    document: i64,
) -> Result<Vec<Share>, Error> {
    let rows = sqlx::query(
        "SELECT id, document_id, expires_at, created_at, coalesce(created_by = meta.ctx_user(), false) AS own \
         FROM meta.file_share WHERE workspace_id = $1 AND document_id = $2 AND expires_at > now() \
         ORDER BY created_at DESC, id DESC",
    )
    .bind(workspace)
    .bind(document)
    .fetch_all(conn)
    .await
    .map_err(internal)?;
    Ok(rows
        .iter()
        .map(|r| Share {
            id: r.get("id"),
            document: r.get("document_id"),
            expires_at: r.get("expires_at"),
            created_at: r.get("created_at"),
            own: r.get("own"),
        })
        .collect())
}

/// Ends the links to a document the caller may end (their own; all, for
/// an administrator). Returns how many ended.
pub async fn unshare(conn: &mut PgConnection, workspace: i64, document: i64) -> Result<u64, Error> {
    let done =
        sqlx::query("DELETE FROM meta.file_share WHERE workspace_id = $1 AND document_id = $2")
            .bind(workspace)
            .bind(document)
            .execute(conn)
            .await
            .map_err(internal)?;
    Ok(done.rows_affected())
}
