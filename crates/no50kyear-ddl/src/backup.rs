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
//!
//! The bundle of one app (plan 7.5, PROGRESS Q148) is the same archive
//! with [`Scope::App`]: the rows of `meta` that describe the app — its
//! tables and their fields (without links that lead out of the app), views,
//! forms, print layouts, rules, automations, scripts, pages — and, if asked
//! for, the records of its tables and their files. It names nobody: the
//! people it holds are numbers without an address or a name, and it has no
//! history, comments or folders. `manifest.json` says `"kind": "app"`; the
//! scripts are there once more as `scripts/<name>.js` (and `.html`, `.css`
//! of a component) to be read.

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

/// What an archive holds: a whole workspace, or one app of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Workspace,
    /// The bundle of an app; `data`: with the records of its tables and their files.
    App {
        app: i64,
        data: bool,
    },
}

impl Scope {
    fn app(self) -> Option<i64> {
        match self {
            Scope::Workspace => None,
            Scope::App { app, .. } => Some(app),
        }
    }

    fn data(self) -> bool {
        match self {
            Scope::Workspace => true,
            Scope::App { data, .. } => data,
        }
    }
}

/// The tables of the app `$2`, in the queries of a bundle.
const APP_TABLES: &str =
    "SELECT id FROM meta.tbl WHERE workspace_id = $1 AND app_id = $2 AND state = 'active'";

/// The fields of the app `$2`: active, and no link that leads out of it.
fn app_fields() -> String {
    format!(
        "SELECT id FROM meta.field WHERE workspace_id = $1 AND state = 'active' AND tbl_id IN ({APP_TABLES}) \
         AND (target_tbl_id IS NULL OR target_tbl_id IN ({APP_TABLES}))"
    )
}

/// The catalog of a bundle: (name, statement with the workspace as `$1`
/// and the app as `$2`). The same names as a backup's.
fn app_catalog() -> Vec<(&'static str, String)> {
    let fields = app_fields();
    let all = |table: &str, filter: &str, order: &str| {
        format!(
            "SELECT to_jsonb(t) FROM meta.{table} t WHERE t.workspace_id = $1 AND {filter} ORDER BY {order}"
        )
    };
    let of_tables = format!("t.tbl_id IN ({APP_TABLES})");
    vec![
        ("apps", all("app", "t.id = $2", "id")),
        ("tables", all("tbl", &format!("t.id IN ({APP_TABLES})"), "id")),
        ("fields", all("field", &format!("t.id IN ({fields})"), "id")),
        (
            "relations",
            all(
                "relation",
                &format!("t.id IN (SELECT relation_id FROM meta.field WHERE id IN ({fields}))"),
                "id",
            ),
        ),
        (
            "options",
            format!("SELECT to_jsonb(o) FROM meta.choice_option o WHERE o.field_id IN ({fields}) ORDER BY o.id"),
        ),
        ("rules", all("permission_rule", &of_tables, "tbl_id, action")),
        ("views", all("view", &of_tables, "id")),
        ("forms", all("form_layout", &of_tables, "id")),
        ("prints", all("print_layout", &of_tables, "id")),
        (
            "translations",
            all(
                "translation",
                &format!(
                    "((t.object_kind = 'app' AND t.object_id = $2) \
                      OR (t.object_kind = 'tbl' AND t.object_id IN ({APP_TABLES})) \
                      OR (t.object_kind = 'field' AND t.object_id IN ({fields})) \
                      OR (t.object_kind = 'choice_option' AND t.object_id IN \
                          (SELECT id FROM meta.choice_option WHERE field_id IN ({fields}))) \
                      OR (t.object_kind = 'view' AND t.object_id IN \
                          (SELECT id FROM meta.view WHERE workspace_id = $1 AND tbl_id IN ({APP_TABLES}))) \
                      OR (t.object_kind = 'form_layout' AND t.object_id IN \
                          (SELECT id FROM meta.form_layout WHERE workspace_id = $1 AND tbl_id IN ({APP_TABLES}))))"
                ),
                "object_kind, object_id, locale",
            ),
        ),
        ("scripts", all("js_module", "t.app_id = $2", "id")),
        (
            "script_drafts",
            all(
                "js_draft",
                "t.module_id IN (SELECT id FROM meta.js_module WHERE workspace_id = $1 AND app_id = $2)",
                "module_id",
            ),
        ),
        (
            "script_versions",
            all(
                "js_version",
                "t.module_id IN (SELECT id FROM meta.js_module WHERE workspace_id = $1 AND app_id = $2)",
                "module_id, version",
            ),
        ),
        ("automations", all("automation", &of_tables, "id")),
        (
            "automation_versions",
            all(
                "automation_version",
                &format!("t.automation_id IN (SELECT id FROM meta.automation WHERE workspace_id = $1 AND {})", of_tables.replace("t.tbl_id", "tbl_id")),
                "automation_id, version",
            ),
        ),
        ("pages", all("page", "t.app_id = $2", "id")),
        (
            "components",
            all(
                "component",
                "t.page_id IN (SELECT id FROM meta.page WHERE workspace_id = $1 AND app_id = $2)",
                "id",
            ),
        ),
        (
            "roles",
            "SELECT jsonb_build_object('id', r.id, 'name', r.name) FROM meta.role r \
             JOIN meta.workspace w ON w.organization_id = r.organization_id WHERE w.id = $1 ORDER BY r.id"
                .to_string(),
        ),
        // The documents of a bundle with data are found with the file columns (`dump`).
        ("documents", "SELECT NULL::jsonb WHERE false".to_string()),
        ("folders", "SELECT NULL::jsonb WHERE false".to_string()),
    ]
}

async fn rows(
    conn: &mut PgConnection,
    sql: &str,
    workspace: i64,
    app: Option<i64>,
) -> Result<Value, Error> {
    let all: Vec<Value> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_string()))
        .bind(workspace)
        .bind(app)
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

/// The scripts of a bundle once more as files to be read: the source of
/// the newest published version, or of the draft of one never published.
fn write_scripts<W: Write + Seek>(
    archive: &mut zip::ZipWriter<W>,
    catalog: &serde_json::Map<String, Value>,
) -> Result<(), Error> {
    let none = Vec::new();
    let list = |key: &str| catalog.get(key).and_then(Value::as_array).unwrap_or(&none);
    for module in list("scripts") {
        let (Some(id), Some(name)) = (module["id"].as_i64(), module["internal_name"].as_str())
        else {
            continue;
        };
        let newest = list("script_versions")
            .iter()
            .filter(|v| v["module_id"].as_i64() == Some(id))
            .max_by_key(|v| v["version"].as_i64());
        let Some(source) = newest.or_else(|| {
            list("script_drafts")
                .iter()
                .find(|d| d["module_id"].as_i64() == Some(id))
        }) else {
            continue;
        };
        for (key, extension) in [("source", "js"), ("template", "html"), ("style", "css")] {
            let text = source[key].as_str().unwrap_or("");
            if text.is_empty() && extension != "js" {
                continue;
            }
            archive
                .start_file(
                    format!("scripts/{name}.{extension}"),
                    SimpleFileOptions::default(),
                )
                .map_err(failed)?;
            archive.write_all(text.as_bytes()).map_err(failed)?;
        }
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
    dump_scoped(db, workspace, Scope::Workspace, archive).await
}

/// [`dump`] of a workspace or of one app of it (the app must be of the
/// workspace; nothing checks who asks).
pub async fn dump_scoped<W: Write + Seek>(
    db: &Db,
    workspace: i64,
    scope: Scope,
    archive: &mut zip::ZipWriter<W>,
) -> Result<Vec<StoredDocument>, Error> {
    let app = scope.app();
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
    let whole = [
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
        // The connections of the workspace (plan 8.1), without their
        // credentials: they are sealed with this instance's key, and a
        // backup carries no secrets.
        (
            "connections",
            "SELECT to_jsonb(t) - 'credentials' - 'has_credentials' - 'status' - 'last_error' - 'last_used_at' \
             FROM meta.connection t WHERE workspace_id = $1 ORDER BY id",
        ),
        // The syncs of tables (plan 8.3), without how they went.
        (
            "syncs",
            "SELECT to_jsonb(t) - 'last_status' - 'last_error' - 'last_run_at' - 'last_ok_from' \
             FROM meta.sync t WHERE workspace_id = $1 ORDER BY id",
        ),
    ];
    let queries: Vec<(&str, String)> = match app {
        None => whole.iter().map(|(n, q)| (*n, q.to_string())).collect(),
        Some(_) => app_catalog(),
    };
    for (name, sql) in queries {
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
        if name == "syncs" && migration < 39 {
            catalog.insert(name.to_string(), Value::Array(Vec::new()));
            continue;
        }
        if name == "connections" && migration < 37 {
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
        catalog.insert(name.to_string(), rows(&mut tx, &sql, workspace, app).await?);
    }

    // The rows of every table that is there, with the names of their columns.
    let tables = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT t.id, t.physical_name, \
                coalesce((SELECT array_agg(f.physical_column ORDER BY f.id) FROM meta.field f \
                          WHERE f.tbl_id = t.id AND f.physical_column IS NOT NULL AND f.state <> 'pending' \
                            AND ($2::bigint IS NULL OR f.id IN ({fields}))), '{{}}') AS columns \
         FROM meta.tbl t WHERE t.workspace_id = $1 AND ($2::bigint IS NULL OR t.id IN ({APP_TABLES})) AND $3 \
         ORDER BY t.id",
        fields = app_fields(),
    )))
    .bind(workspace)
    .bind(app)
    .bind(scope.data())
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let mut data = Vec::new();
    // Everyone a row of the workspace names, to list them — and nobody else.
    let mut named = match app {
        None => vec![
            "SELECT user_id FROM meta.membership WHERE workspace_id = $1".to_string(),
            "SELECT created_by FROM meta.document WHERE workspace_id = $1".to_string(),
            format!("SELECT \"by\" FROM {schema}.history"),
        ],
        // A bundle: who wrote its definitions, and (below) its records.
        Some(_) => vec![
            "SELECT updated_by FROM meta.js_draft WHERE module_id IN (SELECT id FROM meta.js_module WHERE workspace_id = $1 AND app_id = $2)".to_string(),
            "SELECT published_by FROM meta.js_version WHERE module_id IN (SELECT id FROM meta.js_module WHERE workspace_id = $1 AND app_id = $2)".to_string(),
            format!("SELECT updated_by FROM meta.automation WHERE workspace_id = $1 AND tbl_id IN ({APP_TABLES})"),
            format!("SELECT saved_by FROM meta.automation_version WHERE automation_id IN (SELECT id FROM meta.automation WHERE workspace_id = $1 AND tbl_id IN ({APP_TABLES}))"),
            "SELECT updated_by FROM meta.page WHERE workspace_id = $1 AND app_id = $2".to_string(),
        ],
    };
    // Comments (plan 5.6, migration 20): their authors and whom they mention.
    if migration >= 20 && app.is_none() {
        named.push(format!("SELECT author FROM {schema}.comment"));
        named.push(format!("SELECT unnest(mentions) FROM {schema}.comment"));
    }
    let file_columns: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT tbl_id, physical_column, type FROM meta.field \
         WHERE workspace_id = $1 AND type IN ('file', 'files', 'signature') AND physical_column IS NOT NULL AND state <> 'pending'",
    )
    .bind(workspace)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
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
    // The files of a bundle with data: those its file columns hold.
    let mut held = Vec::new();
    for table in &tables {
        let (id, physical): (i64, String) = (table.get("id"), table.get("physical_name"));
        let columns: Vec<String> = table.get("columns");
        for (column, ty) in file_columns
            .iter()
            .filter(|(tbl, c, _)| *tbl == id && columns.contains(c))
            .map(|(_, c, t)| (c, t))
        {
            let test = if ty == "files" {
                format!("r.{column} @> ARRAY[d.id]")
            } else {
                format!("r.{column} = d.id")
            };
            held.push(format!(
                "EXISTS (SELECT FROM {schema}.{physical} r WHERE {test})"
            ));
        }
    }
    let documents_sql = match app {
        None => {
            "SELECT d.* FROM meta.document d WHERE d.workspace_id = $1 AND d.state <> 'deleted'"
                .to_string()
        }
        Some(_) if held.is_empty() => "SELECT d.* FROM meta.document d WHERE false".to_string(),
        Some(_) => format!(
            "SELECT d.* FROM meta.document d WHERE d.workspace_id = $1 AND d.state <> 'deleted' AND ({})",
            held.join(" OR ")
        ),
    };
    if app.is_some() {
        named.push(format!("SELECT created_by FROM ({documents_sql}) d"));
        catalog.insert(
            "documents".to_string(),
            rows(
                &mut tx,
                &format!("SELECT to_jsonb(d) - 'storage_key' - 'folder_id' FROM ({documents_sql}) d ORDER BY d.id"),
                workspace,
                app,
            )
            .await?,
        );
    }
    // A bundle names nobody: a person is a number there.
    let person = match app {
        None => "'email', u.email, 'display_name', u.display_name, 'base_role', m.base_role",
        Some(_) => "'base_role', NULL",
    };
    let users = rows(
        &mut tx,
        &format!(
            "SELECT jsonb_build_object('id', u.id, 'kind', u.kind, {person}) \
             FROM meta.usr u LEFT JOIN meta.membership m ON m.user_id = u.id AND m.workspace_id = $1 \
             WHERE u.id IN ({}) ORDER BY u.id",
            named.join(" UNION ")
        ),
        workspace,
        app,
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
    // A bundle: the pairs of its own relations, if it has its records.
    let in_bundle: Vec<i64> = catalog["relations"]
        .as_array()
        .map(|all| all.iter().filter_map(|r| r["id"].as_i64()).collect())
        .unwrap_or_default();
    let mut joined = Vec::new();
    for (relation, junction) in junctions
        .iter()
        .filter(|(r, _)| app.is_none() || (scope.data() && in_bundle.contains(r)))
    {
        let file = format!("data/j_{relation}.csv");
        let select = format!("SELECT a_id, b_id FROM {schema}.{junction} ORDER BY a_id, b_id");
        copy_into(&mut tx, archive, &file, &select).await?;
        joined.push(json!({ "relation": relation, "file": file }));
    }
    copy_into(
        &mut tx,
        archive,
        "data/history.csv",
        &format!(
            "SELECT tbl, rec_id, op, at, \"by\", diff FROM {schema}.history WHERE {} ORDER BY at, seq",
            if app.is_none() { "true" } else { "false" }
        ),
    )
    .await?;

    if migration >= 20 && app.is_none() {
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

    let documents: Vec<(i64, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT d.id, d.storage_key FROM ({documents_sql}) d ORDER BY d.id"
    )))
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

    let settings: Value = found.get("settings");
    let mut manifest = json!({
        "format": FORMAT,
        "made_at": made_at,
        "migration": found.get::<i32, _>("migration"),
        "workspace": {
            "id": workspace,
            "name": found.get::<String, _>("name"),
            "internal_name": found.get::<String, _>("internal_name"),
            "settings": settings,
            "organization_id": found.get::<i64, _>("organization_id"),
        },
        "tables": data,
        "junctions": joined,
        "history": "data/history.csv",
        "comments": (migration >= 20 && app.is_none()).then_some("data/comments.csv"),
        "documents": documents.len(),
    });
    if app.is_some() {
        // A bundle says what app it is and nothing of the workspace it came
        // from but its language; restored as a workspace, it is named after the app.
        let first = &catalog["apps"][0];
        manifest["kind"] = json!("app");
        manifest["data"] = json!(scope.data());
        manifest["app"] = json!({
            "name": first["name"],
            "internal_name": first["internal_name"],
        });
        manifest["workspace"] = json!({
            "name": first["name"],
            "settings": { "main_locale": settings["main_locale"] },
        });
        write_scripts(archive, &catalog)?;
    }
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

/// The catalog rows of an app as a bundle holds them, read on `conn` as
/// they are now: what an import over the app is compared with.
pub(crate) async fn app_rows(
    conn: &mut PgConnection,
    workspace: i64,
    app: i64,
) -> Result<serde_json::Map<String, Value>, Error> {
    let mut catalog = serde_json::Map::new();
    for (name, sql) in app_catalog() {
        catalog.insert(
            name.to_string(),
            rows(conn, &sql, workspace, Some(app)).await?,
        );
    }
    Ok(catalog)
}

/// Whether `who` may write, download or restore from the backups of a
/// workspace on its page (plan 7.8): an administrator of it. What was done
/// goes into the audit log (`workspace.backed_up`,
/// `workspace.backup_downloaded`), as a backup holds every record.
pub async fn backups_allowed(
    db: &Db,
    who: &no50kyear_auth::Principal,
    workspace: i64,
    action: &str,
    backup: Option<&str>,
) -> Result<(), Error> {
    let (mut tx, actor) = crate::structure::begin(db, who).await?;
    crate::structure::for_apps(&mut tx, &actor, workspace).await?;
    if !action.is_empty() {
        crate::structure::audit(
            &mut tx,
            &actor,
            None,
            Some(workspace),
            action,
            json!({ "backup": backup }),
        )
        .await?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(())
}

/// The scope of the bundle of an app, for an administrator of its
/// workspace: whoever exports an app gets its definitions and, with data,
/// every record of it, past the rules — what an administrator reads anyway.
pub async fn app_scope(
    db: &Db,
    who: &no50kyear_auth::Principal,
    workspace: i64,
    app: &str,
    data: bool,
) -> Result<Scope, Error> {
    let (mut tx, actor) = crate::structure::begin(db, who).await?;
    crate::structure::for_apps(&mut tx, &actor, workspace).await?;
    let id = crate::structure::app_id(&mut tx, workspace, app).await?;
    // Records leave the instance: that is in the audit log, as an export is.
    crate::structure::audit(
        &mut tx,
        &actor,
        None,
        Some(workspace),
        "app.exported",
        json!({ "app": app, "data": data }),
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(Scope::App { app: id, data })
}
