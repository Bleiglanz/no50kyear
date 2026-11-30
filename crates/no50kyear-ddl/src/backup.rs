// SPDX-License-Identifier: MIT OR Apache-2.0

//! The backup of a workspace (ADR 1 §8): its catalog rows, the rows of its
//! tables and of its history, and the list of its files, written into one
//! archive. `pg_dump` is not used.
//!
//! The archive is a zip file:
//!
//! - `manifest.json` — what this is: the format, when it was made, the
//!   migration of the instance, the workspace, and for every table and
//!   junction table the file of its rows and their columns.
//! - `catalog.json` — the rows of `meta` that describe the workspace, as
//!   they are: apps, tables, fields, relations, options, rules, views,
//!   form layouts, translations; the custom roles of the organization;
//!   the people the workspace names — its members and whoever made or
//!   changed a row, and nobody else of the instance; the documents
//!   (files) of the workspace.
//! - `data/…​.csv` — the rows, as `COPY … (FORMAT csv)` writes them.
//! - `files/<id>` — the content of each document, added by
//!   `no50kyear-files`, which has the store.
//!
//! Everything is read in one transaction that sees one moment. Maintenance
//! on the owner pool: whoever may run a backup is decided by the caller.

use std::io::{Seek, Write};

use no50kyear_catalog::Db;
use no50kyear_core::error::{Error, ErrorKind};
use serde_json::{Value, json};
use sqlx::{PgConnection, Row};
use zip::write::SimpleFileOptions;

/// The version of the archive this release writes and reads.
pub const FORMAT: u32 = 1;

fn internal(e: sqlx::Error) -> Error {
    Error::internal(e)
}

fn failed(e: impl std::error::Error + Send + Sync + 'static) -> Error {
    Error::internal(e)
}

/// A document of the workspace: what `no50kyear-files` needs to add its content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredDocument {
    pub id: i64,
    pub storage_key: String,
}

async fn rows(conn: &mut PgConnection, sql: &str, workspace: i64) -> Result<Value, Error> {
    let all: Vec<Value> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_string()))
        .bind(workspace)
        .fetch_all(conn)
        .await
        .map_err(internal)?;
    Ok(Value::Array(all))
}

/// Writes one file of the archive from what `COPY` gives.
async fn copy_into<W: Write + Seek>(
    conn: &mut PgConnection,
    archive: &mut zip::ZipWriter<W>,
    name: &str,
    select: &str,
) -> Result<(), Error> {
    use futures_util::StreamExt;
    archive
        .start_file(name, SimpleFileOptions::default())
        .map_err(failed)?;
    let statement = format!("COPY ({select}) TO STDOUT (FORMAT csv)");
    let mut stream = conn.copy_out_raw(&statement).await.map_err(internal)?;
    while let Some(chunk) = stream.next().await {
        archive
            .write_all(&chunk.map_err(internal)?)
            .map_err(failed)?;
    }
    Ok(())
}

/// Writes the catalog and the data of a workspace into an archive that
/// the caller opened and will finish. Returns the documents of the
/// workspace, whose content the caller adds as `files/<id>`.
pub async fn dump<W: Write + Seek>(
    db: &Db,
    workspace: i64,
    archive: &mut zip::ZipWriter<W>,
) -> Result<Vec<StoredDocument>, Error> {
    let mut tx = db.owner().begin().await.map_err(internal)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let found = sqlx::query(
        "SELECT w.name, w.internal_name::text AS internal_name, w.schema_name, w.settings, w.organization_id, \
                (SELECT coalesce(max(version), 0) FROM meta.schema_migration) AS migration \
         FROM meta.workspace w WHERE w.id = $1",
    )
    .bind(workspace)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(|| Error::new(ErrorKind::NotFound, "workspace.not_found").param("workspace", workspace))?;
    let schema: String = found.get("schema_name");
    // The database may be older than this program: `migrate` writes a
    // backup before it migrates. What later migrations made is read only
    // where they ran (the restore takes an archive without it).
    let migration: i32 = found.get("migration");

    // The catalog, row by row as it is.
    let mut catalog = serde_json::Map::new();
    for (name, sql) in [
        (
            "apps",
            "SELECT to_jsonb(t) FROM meta.app t WHERE workspace_id = $1 ORDER BY id",
        ),
        (
            "tables",
            "SELECT to_jsonb(t) FROM meta.tbl t WHERE workspace_id = $1 ORDER BY id",
        ),
        (
            "fields",
            "SELECT to_jsonb(t) FROM meta.field t WHERE workspace_id = $1 ORDER BY id",
        ),
        (
            "relations",
            "SELECT to_jsonb(t) FROM meta.relation t WHERE workspace_id = $1 ORDER BY id",
        ),
        (
            "options",
            "SELECT to_jsonb(o) FROM meta.choice_option o JOIN meta.field f ON f.id = o.field_id \
             WHERE f.workspace_id = $1 ORDER BY o.id",
        ),
        (
            "rules",
            "SELECT to_jsonb(t) FROM meta.permission_rule t WHERE workspace_id = $1 ORDER BY tbl_id, action",
        ),
        (
            "views",
            "SELECT to_jsonb(t) FROM meta.view t WHERE workspace_id = $1 ORDER BY id",
        ),
        (
            "forms",
            "SELECT to_jsonb(t) FROM meta.form_layout t WHERE workspace_id = $1 ORDER BY id",
        ),
        (
            "prints",
            "SELECT to_jsonb(t) FROM meta.print_layout t WHERE workspace_id = $1 ORDER BY id",
        ),
        (
            "translations",
            "SELECT to_jsonb(t) FROM meta.translation t WHERE workspace_id = $1 ORDER BY object_kind, object_id, locale",
        ),
        // The browser scripts of the apps (plan 5.5): what they are, their
        // drafts, every published version.
        (
            "scripts",
            "SELECT to_jsonb(t) FROM meta.js_module t WHERE workspace_id = $1 ORDER BY id",
        ),
        (
            "script_drafts",
            "SELECT to_jsonb(t) FROM meta.js_draft t WHERE workspace_id = $1 ORDER BY module_id",
        ),
        (
            "script_versions",
            "SELECT to_jsonb(t) FROM meta.js_version t WHERE workspace_id = $1 ORDER BY module_id, version",
        ),
        // The automations of the tables and their versions (plan 6.1).
        (
            "automations",
            "SELECT to_jsonb(t) FROM meta.automation t WHERE workspace_id = $1 ORDER BY id",
        ),
        (
            "automation_versions",
            "SELECT to_jsonb(t) FROM meta.automation_version t WHERE workspace_id = $1 ORDER BY automation_id, version",
        ),
        // The pages of the apps and their components (plan 5.4).
        (
            "pages",
            "SELECT to_jsonb(t) FROM meta.page t WHERE workspace_id = $1 ORDER BY id",
        ),
        (
            "components",
            "SELECT to_jsonb(t) FROM meta.component t WHERE workspace_id = $1 ORDER BY id",
        ),
        // The custom roles of the organization: rules and fields name them as `r<id>`.
        (
            "roles",
            "SELECT jsonb_build_object('id', r.id, 'name', r.name) FROM meta.role r \
             JOIN meta.workspace w ON w.organization_id = r.organization_id WHERE w.id = $1 ORDER BY r.id",
        ),
        (
            "documents",
            "SELECT to_jsonb(d) - 'storage_key' FROM meta.document d \
             WHERE d.workspace_id = $1 AND d.state <> 'deleted' ORDER BY d.id",
        ),
        // The folders of the documents area (plan 7.4); a document names
        // its folder. Links to files are not kept: their tokens are gone.
        (
            "folders",
            "SELECT to_jsonb(t) FROM meta.folder t WHERE workspace_id = $1 ORDER BY id",
        ),
    ] {
        // Print layouts: migration 14.
        // Scripts: migration 18; pages: 19.
        // Automations: migration 22.
        if (name.starts_with("script") && migration < 18)
            || (matches!(name, "pages" | "components") && migration < 19)
            || (name.starts_with("automation") && migration < 22)
        {
            catalog.insert(name.to_string(), Value::Array(Vec::new()));
            continue;
        }
        if name == "folders" && migration < 34 {
            catalog.insert(name.to_string(), Value::Array(Vec::new()));
            continue;
        }
        if name == "prints" && migration < 14 {
            catalog.insert(name.to_string(), Value::Array(Vec::new()));
            continue;
        }
        catalog.insert(name.to_string(), rows(&mut tx, sql, workspace).await?);
    }

    // The rows of every table that is there, with the names of their columns.
    let tables = sqlx::query(
        "SELECT t.id, t.physical_name, \
                coalesce((SELECT array_agg(f.physical_column ORDER BY f.id) FROM meta.field f \
                          WHERE f.tbl_id = t.id AND f.physical_column IS NOT NULL AND f.state <> 'pending'), '{}') AS columns \
         FROM meta.tbl t WHERE t.workspace_id = $1 ORDER BY t.id",
    )
    .bind(workspace)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let mut data = Vec::new();
    // Everyone a row of the workspace names, to list them — and nobody else.
    let mut named = vec![
        "SELECT user_id FROM meta.membership WHERE workspace_id = $1".to_string(),
        "SELECT created_by FROM meta.document WHERE workspace_id = $1".to_string(),
        format!("SELECT \"by\" FROM {schema}.history"),
    ];
    // Comments (plan 5.6, migration 20): their authors and whom they mention.
    if migration >= 20 {
        named.push(format!("SELECT author FROM {schema}.comment"));
        named.push(format!("SELECT unnest(mentions) FROM {schema}.comment"));
    }
    let user_columns: Vec<(i64, String)> = sqlx::query_as(
        "SELECT tbl_id, physical_column FROM meta.field \
         WHERE workspace_id = $1 AND type = 'user' AND physical_column IS NOT NULL AND state <> 'pending'",
    )
    .bind(workspace)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    for table in &tables {
        let (id, physical): (i64, String) = (table.get("id"), table.get("physical_name"));
        for column in ["created_by", "updated_by"] {
            named.push(format!("SELECT {column} FROM {schema}.{physical}"));
        }
        for (_, column) in user_columns.iter().filter(|(tbl, _)| *tbl == id) {
            named.push(format!("SELECT {column} FROM {schema}.{physical}"));
        }
    }
    let users = rows(
        &mut tx,
        &format!(
            "SELECT jsonb_build_object('id', u.id, 'kind', u.kind, 'email', u.email, 'display_name', u.display_name, \
                    'base_role', m.base_role) \
             FROM meta.usr u LEFT JOIN meta.membership m ON m.user_id = u.id AND m.workspace_id = $1 \
             WHERE u.id IN ({}) ORDER BY u.id",
            named.join(" UNION ")
        ),
        workspace,
    )
    .await?;
    catalog.insert("users".to_string(), users);
    for table in &tables {
        let (id, physical, fields): (i64, String, Vec<String>) = (
            table.get("id"),
            table.get("physical_name"),
            table.get("columns"),
        );
        let mut columns: Vec<String> = [
            "id",
            "created_at",
            "created_by",
            "updated_at",
            "updated_by",
            "rev",
            "pos",
        ]
        .iter()
        // The places of cards: migration 12.
        .filter(|c| **c != "pos" || migration >= 12)
        .map(|c| c.to_string())
        .collect();
        columns.extend(fields);
        let file = format!("data/t_{id}.csv");
        // Names of the catalog, checked by its constraints.
        let select = format!(
            "SELECT {} FROM {schema}.{physical} ORDER BY id",
            columns.join(", ")
        );
        copy_into(&mut tx, archive, &file, &select).await?;
        data.push(json!({ "table": id, "file": file, "columns": columns }));
    }
    let junctions: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, junction_name FROM meta.relation WHERE workspace_id = $1 AND junction_name IS NOT NULL ORDER BY id",
    )
    .bind(workspace)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let mut joined = Vec::new();
    for (relation, junction) in &junctions {
        let file = format!("data/j_{relation}.csv");
        let select = format!("SELECT a_id, b_id FROM {schema}.{junction} ORDER BY a_id, b_id");
        copy_into(&mut tx, archive, &file, &select).await?;
        joined.push(json!({ "relation": relation, "file": file }));
    }
    copy_into(
        &mut tx,
        archive,
        "data/history.csv",
        &format!("SELECT tbl, rec_id, op, at, \"by\", diff FROM {schema}.history ORDER BY at, seq"),
    )
    .await?;

    if migration >= 20 {
        copy_into(
            &mut tx,
            archive,
            "data/comments.csv",
            &format!(
                "SELECT tbl, rec_id, author, body, mentions, created_at FROM {schema}.comment ORDER BY id"
            ),
        )
        .await?;
    }

    let documents: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, storage_key FROM meta.document WHERE workspace_id = $1 AND state <> 'deleted' ORDER BY id",
    )
    .bind(workspace)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let made_at: String = sqlx::query_scalar(
        "SELECT to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')",
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.rollback().await.map_err(internal)?;

    let manifest = json!({
        "format": FORMAT,
        "made_at": made_at,
        "migration": found.get::<i32, _>("migration"),
        "workspace": {
            "id": workspace,
            "name": found.get::<String, _>("name"),
            "internal_name": found.get::<String, _>("internal_name"),
            "settings": found.get::<Value, _>("settings"),
            "organization_id": found.get::<i64, _>("organization_id"),
        },
        "tables": data,
        "junctions": joined,
        "history": "data/history.csv",
        "comments": (migration >= 20).then_some("data/comments.csv"),
        "documents": documents.len(),
    });
    for (name, content) in [
        ("catalog.json", Value::Object(catalog)),
        ("manifest.json", manifest),
    ] {
        archive
            .start_file(name, SimpleFileOptions::default())
            .map_err(failed)?;
        let text = serde_json::to_vec_pretty(&content).map_err(failed)?;
        archive.write_all(&text).map_err(failed)?;
    }
    Ok(documents
        .into_iter()
        .map(|(id, storage_key)| StoredDocument { id, storage_key })
        .collect())
}
