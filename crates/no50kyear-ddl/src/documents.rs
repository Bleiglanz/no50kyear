// SPDX-License-Identifier: MIT OR Apache-2.0

//! Which documents (`meta.document`) no record holds any more.
//!
//! A document is held by a file column (`bigint`) or a column for several
//! files (`bigint[]`) of a user table — nowhere else (ADR 11). A new place
//! where the id of a document can be kept must be added to
//! [`mark_unheld`], or its files are swept away.
//!
//! Maintenance on the owner pool, for every workspace at once: nobody's
//! permissions are asked. Removing the objects from the store is the
//! business of `no50kyear-files`, which calls these functions.

use no50kyear_catalog::Db;
use no50kyear_core::error::Error;
use sqlx::Row;

/// A document nothing holds is kept this long: the time between an upload
/// and the saving of the record it is meant for.
pub const UNHELD_HOURS: i32 = 24;

fn internal(e: sqlx::Error) -> Error {
    Error::internal(e)
}

/// Marks as deleted every document of an active workspace that is older
/// than `hours`, is filed in no folder of the documents area (plan 7.4) and
/// that no file column holds, columns in the trash included (what is
/// restored from there must find its files). Returns how
/// many were marked.
///
/// While it looks, nobody attaches a document: the lock makes attaching
/// (an update of the row, `Records::may_attach`) wait, and a document that
/// is marked cannot be attached afterwards.
pub async fn mark_unheld(db: &Db, hours: i32) -> Result<u64, Error> {
    let workspaces: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, schema_name FROM meta.workspace WHERE state = 'active' AND schema_name ~ '^ws_[0-9]+$' ORDER BY id",
    )
    .fetch_all(db.owner())
    .await
    .map_err(internal)?;
    let mut marked = 0;
    for (workspace, schema) in workspaces {
        let mut tx = db.owner().begin().await.map_err(internal)?;
        sqlx::query("SET LOCAL lock_timeout = '10s'")
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        sqlx::query("LOCK TABLE meta.document IN SHARE ROW EXCLUSIVE MODE")
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        // Every file column there is, whatever the state of its field or table:
        // the names are the catalog's, checked by its constraints.
        let columns = sqlx::query(
            "SELECT t.physical_name, f.physical_column, f.type FROM meta.field f JOIN meta.tbl t ON t.id = f.tbl_id \
             WHERE f.workspace_id = $1 AND f.type IN ('file', 'files', 'signature') AND f.physical_column IS NOT NULL \
             ORDER BY f.id",
        )
        .bind(workspace)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
        let mut held = String::new();
        for row in &columns {
            let (table, column, ty): (String, String, String) =
                (row.get(0), row.get(1), row.get(2));
            let test = if ty == "files" {
                format!("r.{column} @> ARRAY[d.id]")
            } else {
                format!("r.{column} = d.id")
            };
            held.push_str(&format!(
                " AND NOT EXISTS (SELECT FROM {schema}.{table} r WHERE {test})"
            ));
        }
        // A column that is named and not there fails the statement: nothing
        // is swept on a guess.
        let done = sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE meta.document d SET state = 'deleted' \
             WHERE d.workspace_id = $1 AND d.state <> 'deleted' \
               AND d.folder_id IS NULL \
               AND d.created_at < now() - make_interval(hours => $2){held}"
        )))
        .bind(workspace)
        .bind(hours)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        marked += done.rows_affected();
    }
    Ok(marked)
}

/// The documents that are marked as deleted: (id, key in the store).
pub async fn deleted(db: &Db) -> Result<Vec<(i64, String)>, Error> {
    sqlx::query_as("SELECT id, storage_key FROM meta.document WHERE state = 'deleted' ORDER BY id")
        .fetch_all(db.owner())
        .await
        .map_err(internal)
}

/// Removes the rows of deleted documents whose objects are gone from the store.
pub async fn forget(db: &Db, ids: &[i64]) -> Result<(), Error> {
    sqlx::query("DELETE FROM meta.document WHERE state = 'deleted' AND id = ANY ($1)")
        .bind(ids)
        .execute(db.owner())
        .await
        .map_err(internal)?;
    Ok(())
}

/// Makes sure a schedule for the cleanup job of this kind exists: once a night.
pub async fn ensure_schedule(owner: &sqlx::PgPool, kind: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO meta.job_schedule (workspace_id, kind, cron, time_zone) VALUES (NULL, $1, '7 4 * * *', 'UTC') \
         ON CONFLICT (kind) WHERE workspace_id IS NULL DO NOTHING",
    )
    .bind(kind)
    .execute(owner)
    .await?;
    Ok(())
}
