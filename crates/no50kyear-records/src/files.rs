// SPDX-License-Identifier: MIT OR Apache-2.0

//! Files in records: a file field holds the id of a document
//! (`meta.document`). This module knows the two things about them that
//! need the records: what the documents of some records are called, and
//! whether a record the caller may read holds a document — which is what
//! lets them download it.

use crate::{Records, internal};
use no50kyear_core::catalog::{FieldState, TableState, WorkspaceCatalog};
use no50kyear_core::error::Error;
use no50kyear_query::Target;
use sqlx::PgConnection;

/// A document as a record shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileShown {
    pub id: i64,
    pub name: String,
    pub content_type: String,
    pub size_bytes: i64,
    /// Whether there is a small picture of it.
    pub thumbnail: bool,
}

impl Records<'_> {
    /// What these documents are: for the files of records that were just
    /// read. One that was deleted is left out and shown as its number.
    pub async fn files(
        &self,
        conn: &mut PgConnection,
        ids: &[i64],
    ) -> Result<Vec<FileShown>, Error> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let rows: Vec<(i64, String, String, i64, bool)> = sqlx::query_as(
            "SELECT id, file_name, content_type, size_bytes, thumbnail FROM meta.document \
             WHERE workspace_id = $1 AND id = ANY ($2) AND state <> 'deleted' ORDER BY id",
        )
        .bind(self.catalog.workspace.id)
        .bind(ids)
        .fetch_all(conn)
        .await
        .map_err(internal)?;
        Ok(rows
            .into_iter()
            .map(
                |(id, name, content_type, size_bytes, thumbnail)| FileShown {
                    id,
                    name,
                    content_type,
                    size_bytes,
                    thumbnail,
                },
            )
            .collect())
    }

    /// Whether the caller may put this document into a record: it is one
    /// of this workspace that they uploaded themselves, or they administer
    /// the workspace. Without this, the number of someone else's file
    /// would be all it takes to read it. Marks the document as attached.
    pub(crate) async fn may_attach(
        &self,
        conn: &mut PgConnection,
        document: i64,
        picture: bool,
    ) -> Result<bool, Error> {
        // A signature is a PNG, as the pad draws it.
        let found = sqlx::query(
            "UPDATE meta.document SET state = 'attached' \
             WHERE workspace_id = $1 AND id = $2 AND state <> 'deleted' \
               AND (created_by = meta.ctx_user() OR workspace_id = ANY (meta.ctx_admin_workspaces())) \
               AND (NOT $3 OR content_type = 'image/png')",
        )
        .bind(self.catalog.workspace.id)
        .bind(document)
        .bind(picture)
        .execute(conn)
        .await
        .map_err(internal)?;
        Ok(found.rows_affected() == 1)
    }
}

/// Whether a record that the caller may read holds this document in a
/// file field that the caller may read. Asked on the caller's
/// transaction: the policies of the tables decide about the records.
pub async fn held(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    document: i64,
) -> Result<bool, Error> {
    let tokens: Option<Vec<String>> = sqlx::query_scalar("SELECT meta.ctx_roles($1)")
        .bind(catalog.workspace.id)
        .fetch_one(&mut *conn)
        .await
        .map_err(internal)?;
    let Some(tokens) = tokens else {
        return Ok(false);
    };
    // A file of the documents area is for whoever sees its folder (plan 7.4).
    if crate::documents::in_seen_folder(conn, catalog.workspace.id, document).await? {
        return Ok(true);
    }
    let admin = tokens.iter().any(|t| t == "admin");
    for table in catalog
        .tables()
        .iter()
        .filter(|t| t.state == TableState::Active)
    {
        // A table of an app that is not for the caller is not a way to a file.
        let app_open = catalog
            .apps()
            .iter()
            .find(|a| a.id == table.app_id)
            .is_some_and(|a| a.visible_to(&tokens));
        if !app_open {
            continue;
        }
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
            let (sql, bound) = no50kyear_query::select_holding(target, field, document);
            let found = sqlx::query_with(sqlx::AssertSqlSafe(sql), bound)
                .fetch_optional(&mut *conn)
                .await
                .map_err(internal)?;
            if found.is_some() {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
