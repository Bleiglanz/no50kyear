// SPDX-License-Identifier: MIT OR Apache-2.0

//! Restoring a backup as a new workspace (ADR 1 §8).
//!
//! The structure is not copied: it is built again — a workspace, its
//! apps, tables, fields, options, links, rules — through the structure
//! service and the engine, as the person who restores, from the catalog
//! rows of the archive. So the new workspace is made the way every
//! workspace is, with new physical names and new ids, and whoever
//! restores needs the right to make a workspace in the organization.
//!
//! The rows are loaded afterwards, on the owner pool, in one transaction:
//! each table from its file into a staging table, from there into the new
//! table with what changed mapped — options, users, documents — and with
//! the ids of the records as they were, so that links hold. The history
//! is loaded with its tables and columns mapped, and with the options,
//! people and files inside its entries as they are numbered here. Loading
//! writes no history of its own. Tables that link to each other in a
//! circle are loaded one after the other, and the links that point ahead
//! are set when all rows are there. What was in the trash is built and
//! loaded like everything else and then goes into the trash again.
//!
//! In between, the caller stores the files (`no50kyear-files`) and says
//! which document became which: [`prepare`], then the files, then [`load`].
//!
//! Not restored: memberships other than those of people who exist here;
//! custom role assignments; thumbnails. Known limits are named where
//! they are.

use std::collections::HashMap;
use std::io::{Read, Seek};

use no50kyear_auth::Principal;
use no50kyear_catalog::Db;
use no50kyear_core::catalog::{Action, FieldSettings, FieldType, OnDelete};
use no50kyear_core::error::{Error, ErrorKind};
use serde_json::Value;
use sqlx::{PgConnection, Row};
use uuid::Uuid;

use crate::backup::FORMAT;
use crate::engine::{
    self, Batch, Change, FieldInput, FieldRoles, LinkInput, OptionInput, RuleInput, TableInput,
};
use crate::structure::{self, AppInput, WorkspaceInput};

fn internal(e: sqlx::Error) -> Error {
    Error::internal(e)
}

pub(crate) fn unreadable() -> Error {
    Error::new(ErrorKind::BadRequest, "restore.not_a_backup")
}

pub(crate) fn text<'v>(row: &'v Value, key: &str) -> &'v str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(crate) fn number(row: &Value, key: &str) -> i64 {
    row.get(key).and_then(Value::as_i64).unwrap_or(0)
}

pub(crate) fn flag(row: &Value, key: &str) -> bool {
    row.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// A list of texts (`props` of a component); none in older backups.
pub(crate) fn texts(row: &Value, key: &str) -> Vec<String> {
    row.get(key)
        .and_then(Value::as_array)
        .map(|all| {
            all.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn list<'v>(catalog: &'v Value, key: &str) -> &'v [Value] {
    catalog
        .get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// One file of an archive as text.
/// Most an app's bundle may hold unpacked, all entries together, by what
/// its directory says (reading an entry stops there). A bundle is an upload
/// of a workspace's administrator and is read into memory: no zip bomb
/// gets past this (PROGRESS Q159 c). A backup restored by the operator
/// (`no50kyear restore`) is their own file and has no such limit.
pub const BUNDLE_UNPACKED_MAX: u64 = 1024 * 1024 * 1024;

/// Refuses an archive whose entries add up to more than `max` unpacked.
pub fn unpacked_within<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    max: u64,
) -> Result<(), Error> {
    let mut unpacked: u64 = 0;
    for i in 0..archive.len() {
        let entry = archive
            .by_index_raw(i)
            .map_err(|_| Error::new(ErrorKind::BadRequest, "bundle.not_an_app"))?;
        unpacked = unpacked.saturating_add(entry.size());
    }
    if unpacked > max {
        return Err(Error::new(ErrorKind::TooLarge, "bundle.too_large"));
    }
    Ok(())
}

pub fn read_text<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: &str,
) -> Result<String, Error> {
    let mut entry = archive.by_name(name).map_err(|_| unreadable())?;
    let mut text = String::new();
    entry.read_to_string(&mut text).map_err(|_| unreadable())?;
    Ok(text)
}

/// A table of the backup and what it became.
#[derive(Debug, Clone)]
struct TableMap {
    old_id: i64,
    new_id: i64,
    new_physical: String,
    /// (old physical column, new physical column, type) of the fields that were restored.
    columns: Vec<(String, String, FieldType)>,
}

/// A new workspace with its structure, waiting for its files and rows.
#[derive(Debug)]
pub struct Prepared {
    pub workspace: i64,
    pub schema: String,
    /// The documents of the backup, as their catalog rows.
    pub documents: Vec<Value>,
    /// The folders of the documents area, as their catalog rows.
    folders: Vec<Value>,
    /// (user of the backup, user here), for everyone the backup names.
    pub users: Vec<(Uuid, Uuid)>,
    /// What could not be carried over, in words for whoever restores.
    pub notes: Vec<String>,
    manifest: Value,
    restorer: Uuid,
    tables: Vec<TableMap>,
    /// (option of the backup, option here).
    options: Vec<(i32, i32)>,
    /// (relation of the backup, junction table here, sides swapped).
    junctions: Vec<(i64, String, bool)>,
    /// The storage keys of the files the workspace had before it was
    /// replaced: to be removed from the store once the restore is committed.
    pub replaced: Vec<String>,
    /// (custom role of the backup, the role of the same name here).
    roles: HashMap<i64, Option<i64>>,
    /// Built over an app that is there (plan 7.5): definitions are written
    /// over those of the same names.
    over: bool,
}

/// Makes the folders of the documents area of the backup (plan 7.4), as
/// they were, in the order of their numbers (a folder comes after the one
/// it is in); custom roles and authors are carried over as elsewhere.
/// Returns (folder of the backup, folder here), for the documents.
pub async fn folders(
    conn: &mut sqlx::PgConnection,
    prepared: &Prepared,
) -> Result<Vec<(i64, i64)>, Error> {
    let mut made: Vec<(i64, i64)> = Vec::new();
    for folder in &prepared.folders {
        let parent = match folder.get("parent_id").and_then(Value::as_i64) {
            None => None,
            Some(old) => match made.iter().find(|(o, _)| *o == old) {
                Some((_, new)) => Some(*new),
                None => continue,
            },
        };
        let author = folder
            .get("created_by")
            .and_then(Value::as_str)
            .and_then(|id| id.parse::<Uuid>().ok())
            .and_then(|old| {
                prepared
                    .users
                    .iter()
                    .find(|(o, _)| *o == old)
                    .map(|(_, n)| *n)
            });
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO meta.folder (workspace_id, parent_id, name, read_roles, created_by, created_at) \
             VALUES ($1, $2, $3, $4, $5, coalesce($6::timestamptz, now())) RETURNING id",
        )
        .bind(prepared.workspace)
        .bind(parent)
        .bind(text(folder, "name"))
        .bind(role_tokens(folder, "read_roles", &prepared.roles))
        .bind(author)
        .bind(folder.get("created_at").and_then(Value::as_str))
        .fetch_one(&mut *conn)
        .await
        .map_err(internal)?;
        made.push((number(folder, "id"), id));
    }
    Ok(made)
}

/// What a restore loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded {
    pub workspace: i64,
    pub tables: usize,
    pub records: u64,
    pub history: u64,
}

/// A role token of the backup as one of this organization: base roles as
/// they are, a custom role by its name, or nothing if there is none of
/// that name here.
pub(crate) fn role_token(token: &str, roles: &HashMap<i64, Option<i64>>) -> Option<String> {
    match token.strip_prefix('r').and_then(|n| n.parse::<i64>().ok()) {
        None => Some(token.to_string()),
        Some(old) => roles
            .get(&old)
            .copied()
            .flatten()
            .map(|new| format!("r{new}")),
    }
}

/// A form layout's definition with the custom roles it is for as they
/// are here (release 1.2); a layout none of whose roles is here keeps an
/// empty list and so reaches nobody.
fn form_here(mut def: Value, roles: &HashMap<i64, Option<i64>>) -> Value {
    if let Some(mapped) = role_tokens(&def, "roles", roles) {
        def["roles"] = Value::from(mapped);
    }
    def
}

pub(crate) fn role_tokens(
    row: &Value,
    key: &str,
    roles: &HashMap<i64, Option<i64>>,
) -> Option<Vec<String>> {
    row.get(key).and_then(Value::as_array).map(|tokens| {
        tokens
            .iter()
            .filter_map(Value::as_str)
            .filter_map(|token| role_token(token, roles))
            .collect()
    })
}

/// A definition with the options and people it names as they are
/// numbered here. Conditions (ADR 3) name an option by its id and a person
/// by theirs — `{"op": "lit", "type": "choice", "value": 5}` — wherever they
/// stand: filters and highlighting of views, rules, conditions of forms and
/// fields, automations, components of pages. One the restore did not make
/// names nothing afterwards (option 0, the nil person) rather than
/// whatever has that number here.
pub(crate) fn renumbered(value: &Value, options: &[(i32, i32)], users: &[(Uuid, Uuid)]) -> Value {
    match value {
        Value::Object(map) => {
            let literal = map.get("op").and_then(Value::as_str) == Some("lit");
            match (literal, map.get("type").and_then(Value::as_str)) {
                (true, Some("choice")) => {
                    let mut map = map.clone();
                    let old = map.get("value").and_then(Value::as_i64);
                    let new = options
                        .iter()
                        .find(|(o, _)| Some(i64::from(*o)) == old)
                        .map_or(0, |(_, n)| *n);
                    map.insert("value".into(), Value::from(new));
                    Value::Object(map)
                }
                (true, Some("user")) => {
                    let mut map = map.clone();
                    let old = map
                        .get("value")
                        .and_then(Value::as_str)
                        .and_then(|u| u.parse::<Uuid>().ok());
                    let new = users
                        .iter()
                        .find(|(o, _)| Some(*o) == old)
                        .map_or(Uuid::nil(), |(_, n)| *n);
                    map.insert("value".into(), Value::String(new.to_string()));
                    Value::Object(map)
                }
                _ => Value::Object(
                    map.iter()
                        .map(|(k, v)| (k.clone(), renumbered(v, options, users)))
                        .collect(),
                ),
            }
        }
        Value::Array(all) => {
            Value::Array(all.iter().map(|v| renumbered(v, options, users)).collect())
        }
        other => other.clone(),
    }
}

/// The translations of an object of the backup: (language, label).
fn translations(catalog: &Value, kind: &str, id: i64) -> Vec<(String, String)> {
    list(catalog, "translations")
        .iter()
        .filter(|t| text(t, "object_kind") == kind && number(t, "object_id") == id)
        .map(|t| (text(t, "locale").to_string(), text(t, "label").to_string()))
        .collect()
}

async fn apply(batch: &mut Batch, change: Change) -> Result<engine::Applied, Error> {
    batch.apply(&change).await
}

/// The manifest and the catalog of an archive this release can read.
pub(crate) async fn opened<R: Read + Seek>(
    db: &Db,
    archive: &mut zip::ZipArchive<R>,
) -> Result<(Value, Value), Error> {
    let manifest: Value =
        serde_json::from_str(&read_text(archive, "manifest.json")?).map_err(|_| unreadable())?;
    let catalog: Value =
        serde_json::from_str(&read_text(archive, "catalog.json")?).map_err(|_| unreadable())?;
    if manifest.get("format").and_then(Value::as_u64) != Some(u64::from(FORMAT)) {
        return Err(Error::new(ErrorKind::BadRequest, "restore.format_unknown"));
    }
    // A backup of a newer release may hold what this one does not know.
    let here: i32 =
        sqlx::query_scalar("SELECT coalesce(max(version), 0) FROM meta.schema_migration")
            .fetch_one(db.owner())
            .await
            .map_err(internal)?;
    if number(&manifest, "migration") > i64::from(here) {
        return Err(Error::new(
            ErrorKind::BadRequest,
            "restore.from_newer_release",
        ));
    }
    Ok((manifest, catalog))
}

/// Reads the archive and puts what it describes in the place of what a
/// workspace holds (PROGRESS Q108 d). The workspace keeps its number, its
/// name, its members with their roles, its API keys and its addresses; its
/// apps, tables, records, history, views, forms, rules and files are those
/// of the archive afterwards. For an administrator of the workspace.
///
/// Nothing has happened until the caller commits the batch: the emptying
/// and the rebuilding are one transaction.
pub async fn prepare_replace<R: Read + Seek>(
    db: &Db,
    who: &Principal,
    archive: &mut zip::ZipArchive<R>,
    workspace: i64,
) -> Result<(Prepared, Batch), Error> {
    let (manifest, catalog) = opened(db, archive).await?;
    // The bundle of an app is no backup of a workspace: it is imported.
    if is_bundle(&manifest) {
        return Err(Error::new(ErrorKind::BadRequest, "restore.app_bundle"));
    }
    let mut batch = Batch::start(db, who, workspace).await?;
    let replaced = empty(&mut batch, workspace).await?;
    let organization: i64 = sqlx::query_scalar(
        "UPDATE meta.workspace SET settings = jsonb_set(settings, '{main_locale}', to_jsonb($2::text)) \
         WHERE id = $1 RETURNING organization_id",
    )
    .bind(workspace)
    .bind(
        manifest["workspace"]["settings"]["main_locale"]
            .as_str()
            .filter(|l| matches!(*l, "de" | "en"))
            .unwrap_or("en"),
    )
    .fetch_one(&mut *batch.conn())
    .await
    .map_err(internal)?;
    let mut prepared = build(
        &mut batch,
        who,
        organization,
        manifest,
        catalog,
        false,
        false,
        false,
    )
    .await?;
    prepared.replaced = replaced;
    Ok((prepared, batch))
}

/// Whether an archive is the bundle of one app (plan 7.5).
pub fn is_bundle(manifest: &Value) -> bool {
    manifest.get("kind").and_then(Value::as_str) == Some("app")
}

/// The manifest of an archive, to say what it is before anything is done.
pub fn manifest_of<R: Read + Seek>(archive: &mut zip::ZipArchive<R>) -> Result<Value, Error> {
    serde_json::from_str(&read_text(archive, "manifest.json")?).map_err(|_| unreadable())
}

/// Reads the bundle of an app (plan 7.5, PROGRESS Q148) and builds the
/// app, empty, in a workspace `who` administers, beside the apps there:
/// with new ids, new physical names, and everything it attributes to
/// someone attributed to `who`. `name` is the app's name if given (its
/// internal name is made from it); otherwise the bundle's, with `_2`, `_3`
/// … if that is taken; without `records` the bundle's records are left
/// out. A table of the bundle whose internal name a table of
/// the workspace has is refused: scripts and definitions name tables by it.
///
/// Nothing has happened until the caller commits the batch.
pub async fn prepare_app<R: Read + Seek>(
    db: &Db,
    who: &Principal,
    archive: &mut zip::ZipArchive<R>,
    workspace: i64,
    name: Option<&str>,
    records: bool,
) -> Result<(Prepared, Batch), Error> {
    unpacked_within(archive, BUNDLE_UNPACKED_MAX)?;
    let (mut manifest, mut catalog) = opened(db, archive).await?;
    if !is_bundle(&manifest) || list(&catalog, "apps").len() != 1 {
        return Err(Error::new(ErrorKind::BadRequest, "bundle.not_an_app"));
    }
    // Without its records: the definitions alone, as if it had none.
    if !records {
        catalog["documents"] = Value::Array(Vec::new());
        manifest["tables"] = Value::Array(Vec::new());
        manifest["junctions"] = Value::Array(Vec::new());
    }
    let mut batch = Batch::start(db, who, workspace).await?;
    let wanted: Vec<String> = list(&catalog, "tables")
        .iter()
        .map(|t| text(t, "internal_name").to_string())
        .collect();
    let taken: Vec<String> = sqlx::query_scalar(
        "SELECT internal_name::text FROM meta.tbl WHERE workspace_id = $1 AND internal_name = ANY ($2) ORDER BY 1",
    )
    .bind(workspace)
    .bind(&wanted)
    .fetch_all(&mut *batch.conn())
    .await
    .map_err(internal)?;
    if !taken.is_empty() {
        return Err(Error::new(ErrorKind::BadRequest, "bundle.tables_taken")
            .param("tables", taken.join(", ")));
    }
    let given = name.map(str::trim).filter(|n| !n.is_empty());
    let app = &mut catalog["apps"][0];
    let label = given.unwrap_or(text(app, "name")).to_string();
    let base = if given.is_some() {
        label.clone()
    } else {
        text(app, "internal_name").to_string()
    };
    let free = structure::free_name(
        batch.conn(),
        structure::APP_NAME_EXISTS,
        workspace,
        None,
        &base,
        "app",
    )
    .await?;
    app["name"] = Value::String(label);
    app["internal_name"] = Value::String(free);
    let organization: i64 =
        sqlx::query_scalar("SELECT organization_id FROM meta.workspace WHERE id = $1")
            .bind(workspace)
            .fetch_one(&mut *batch.conn())
            .await
            .map_err(internal)?;
    let prepared = build(
        &mut batch,
        who,
        organization,
        manifest,
        catalog,
        true,
        false,
        false,
    )
    .await?;
    Ok((prepared, batch))
}

/// Compares the bundle of an app with the app `app` of a workspace `who`
/// administers: what an import over it would do (`crate::bundle`).
pub async fn compare_over<R: Read + Seek>(
    db: &Db,
    who: &Principal,
    content: R,
    workspace: i64,
    app: &str,
) -> Result<crate::bundle::Comparison, Error> {
    let mut archive = zip::ZipArchive::new(content)
        .map_err(|_| Error::new(ErrorKind::BadRequest, "bundle.not_an_app"))?;
    unpacked_within(&mut archive, BUNDLE_UNPACKED_MAX)?;
    let (manifest, catalog) = opened(db, &mut archive).await?;
    if !is_bundle(&manifest) || list(&catalog, "apps").len() != 1 {
        return Err(Error::new(ErrorKind::BadRequest, "bundle.not_an_app"));
    }
    let (mut tx, actor) = structure::begin(db, who).await?;
    structure::for_apps(&mut tx, &actor, workspace).await?;
    let compared = crate::bundle::compare(&mut tx, workspace, app, &catalog, who.user_id).await?;
    tx.rollback().await.map_err(internal)?;
    Ok(compared)
}

/// Reads the bundle of an app and writes it over the app `app` of a
/// workspace `who` administers (plan 7.5, PROGRESS Q148): the tables and
/// fields it has that the app has not are made; its views, form layouts,
/// print layouts, rules, automations, scripts and pages are written over
/// those of the same names, or added. Nothing is taken away, no type is
/// changed, no record is loaded. Refused if a table of the bundle is a
/// table of another app (`bundle.tables_elsewhere`).
///
/// Nothing has happened until the caller commits the batch.
pub async fn prepare_over<R: Read + Seek>(
    db: &Db,
    who: &Principal,
    archive: &mut zip::ZipArchive<R>,
    workspace: i64,
    app: &str,
) -> Result<(Prepared, Batch, crate::bundle::Comparison), Error> {
    unpacked_within(archive, BUNDLE_UNPACKED_MAX)?;
    let (mut manifest, mut catalog) = opened(db, archive).await?;
    if !is_bundle(&manifest) || list(&catalog, "apps").len() != 1 {
        return Err(Error::new(ErrorKind::BadRequest, "bundle.not_an_app"));
    }
    let mut batch = Batch::start(db, who, workspace).await?;
    let compared =
        crate::bundle::compare(batch.conn(), workspace, app, &catalog, who.user_id).await?;
    if !compared.elsewhere.is_empty() {
        return Err(Error::new(ErrorKind::BadRequest, "bundle.tables_elsewhere")
            .param("tables", compared.elsewhere.join(", ")));
    }
    // Only the fields that are made; the others are there.
    let all = catalog["fields"].clone();
    let added: Vec<Value> = list(&catalog, "fields")
        .iter()
        .filter(|f| compared.added_fields.contains(&number(f, "id")))
        .cloned()
        .collect();
    catalog["all_fields"] = all;
    catalog["fields"] = Value::Array(added);
    catalog["apps"][0]["internal_name"] = Value::String(app.to_string());
    // Definitions only: no records, no files.
    catalog["documents"] = Value::Array(Vec::new());
    manifest["tables"] = Value::Array(Vec::new());
    manifest["junctions"] = Value::Array(Vec::new());
    let organization: i64 =
        sqlx::query_scalar("SELECT organization_id FROM meta.workspace WHERE id = $1")
            .bind(workspace)
            .fetch_one(&mut *batch.conn())
            .await
            .map_err(internal)?;
    let prepared = build(
        &mut batch,
        who,
        organization,
        manifest,
        catalog,
        true,
        false,
        true,
    )
    .await?;
    Ok((prepared, batch, compared))
}

/// [`prepare_over`], the definitions written, committed: all of it or
/// nothing. Returns the comparison it acted on.
pub async fn import_over<R: Read + Seek>(
    db: &Db,
    who: &Principal,
    content: R,
    workspace: i64,
    app: &str,
) -> Result<crate::bundle::Comparison, Error> {
    let mut archive = zip::ZipArchive::new(content)
        .map_err(|_| Error::new(ErrorKind::BadRequest, "bundle.not_an_app"))?;
    let (prepared, mut batch, compared) =
        prepare_over(db, who, &mut archive, workspace, app).await?;
    load(&mut batch, &prepared, &mut archive, &[]).await?;
    batch.commit().await?;
    Ok(compared)
}

/// The internal name of the app a bundle was imported as.
pub fn imported_app(prepared: &Prepared) -> &str {
    prepared.manifest["catalog"]["apps"][0]["internal_name"]
        .as_str()
        .unwrap_or("")
}

/// Takes away everything a workspace holds — its tables with their rows,
/// its history, and the catalog rows that describe it — and leaves it as
/// a new workspace is: two schemas and an empty history. Returns the
/// storage keys of its files, whose rows are gone with the rest.
async fn empty(batch: &mut Batch, workspace: i64) -> Result<Vec<String>, Error> {
    let tx = batch.conn();
    // Dropping the schema drops keys to options and people (PROGRESS Q158 a).
    crate::engine::lock_shared(&mut *tx, true).await?;
    let schema: String = sqlx::query_scalar("SELECT schema_name FROM meta.workspace WHERE id = $1")
        .bind(workspace)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    if !no50kyear_core::catalog::is_schema_name(&schema) {
        return Err(Error::internal(std::io::Error::other(format!(
            "workspace {workspace} has the schema name {schema:?}"
        ))));
    }
    let keys: Vec<String> =
        sqlx::query_scalar("SELECT storage_key FROM meta.document WHERE workspace_id = $1")
            .bind(workspace)
            .fetch_all(&mut *tx)
            .await
            .map_err(internal)?;
    for statement in [
        format!("DROP SCHEMA IF EXISTS {schema}_v CASCADE"),
        format!("DROP SCHEMA IF EXISTS {schema} CASCADE"),
    ]
    .into_iter()
    .chain(structure::schema_statements(&schema))
    {
        sqlx::query(sqlx::AssertSqlSafe(statement))
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }
    // The read-only login of the workspace, if it has one, reads the new schemas.
    crate::bi::regrant(&mut *tx, workspace, &schema).await?;
    // In the order the references between them allow. Views, forms, rules,
    // fields and options go with their table.
    for delete in [
        "UPDATE meta.tbl SET display_field_id = NULL WHERE workspace_id = $1",
        "DELETE FROM meta.tbl WHERE workspace_id = $1",
        "DELETE FROM meta.relation WHERE workspace_id = $1",
        "DELETE FROM meta.app WHERE workspace_id = $1",
        "DELETE FROM meta.translation WHERE workspace_id = $1",
        "DELETE FROM meta.structure_followup WHERE workspace_id = $1",
        "DELETE FROM meta.document WHERE workspace_id = $1",
        // The folders of the documents area, after the files they held.
        "DELETE FROM meta.folder WHERE workspace_id = $1",
    ] {
        sqlx::query(delete)
            .bind(workspace)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }
    Ok(keys)
}

/// Reads the archive and builds the workspace it describes, empty, in an
/// organization `who` administers. The name is the backup's unless
/// another is given. With `adopt`, everything the archive attributes to
/// someone is attributed to `who`, and nobody becomes a member or a
/// placeholder: that is how a sample is installed.
pub async fn prepare<R: Read + Seek>(
    db: &Db,
    who: &Principal,
    archive: &mut zip::ZipArchive<R>,
    organization: i64,
    name: Option<&str>,
    adopt: bool,
) -> Result<(Prepared, Batch), Error> {
    let (manifest, catalog) = opened(db, archive).await?;
    let old = &manifest["workspace"];
    let made = structure::create_workspace(
        db,
        who,
        organization,
        WorkspaceInput {
            name: name
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .unwrap_or(text(old, "name"))
                .to_string(),
            main_locale: old["settings"]["main_locale"]
                .as_str()
                .unwrap_or("en")
                .to_string(),
            ..WorkspaceInput::default()
        },
    )
    .await?;
    let workspace = made.id;
    // Everything from here to the last row is one transaction, which the
    // caller commits: nobody sees a workspace half built, and no index is
    // built on a table before its rows are in it.
    let built = async {
        let mut batch = Batch::start(db, who, workspace).await?;
        let prepared = build(
            &mut batch,
            who,
            organization,
            manifest,
            catalog,
            adopt,
            true,
            false,
        )
        .await?;
        Ok::<_, Error>((prepared, batch))
    }
    .await;
    match built {
        Ok(built) => Ok(built),
        Err(e) => {
            // The empty workspace that was made for it is taken away again.
            let removed = async {
                structure::archive_workspace(db, who, workspace, true).await?;
                structure::delete_workspace(db, who, workspace, &made.internal_name).await
            }
            .await;
            if let Err(cleanup) = removed {
                tracing::error!(workspace, error = ?cleanup, "a workspace that a failed restore left behind could not be removed");
            }
            Err(e)
        }
    }
}

/// The structure of the workspace of an archive, built into a workspace
/// that is there and empty.
#[allow(clippy::too_many_arguments)]
async fn build(
    batch: &mut Batch,
    who: &Principal,
    organization: i64,
    manifest: Value,
    catalog: Value,
    adopt: bool,
    members: bool,
    over: bool,
) -> Result<Prepared, Error> {
    let workspace = batch.workspace();
    let mut notes = Vec::new();

    // The custom roles of the backup, by name, among those of this organization.
    let mut roles: HashMap<i64, Option<i64>> = HashMap::new();
    for role in list(&catalog, "roles") {
        let found: Option<i64> =
            sqlx::query_scalar("SELECT id FROM meta.role WHERE organization_id = $1 AND name = $2")
                .bind(organization)
                .bind(text(role, "name"))
                .fetch_optional(&mut *batch.conn())
                .await
                .map_err(internal)?;
        if found.is_none() {
            notes.push(format!("role:{}", text(role, "name")));
        }
        roles.insert(number(role, "id"), found);
    }

    // Apps, then tables. What is in the trash is made like everything else
    // and goes into the trash again when its rows are loaded (`load`).
    let mut app_names: HashMap<i64, String> = HashMap::new();
    for app in list(&catalog, "apps") {
        let input = AppInput {
            name: text(app, "name").to_string(),
            internal_name: text(app, "internal_name").to_string(),
            icon: app.get("icon").and_then(Value::as_str).map(String::from),
            color: app.get("color").and_then(Value::as_str).map(String::from),
            hidden: flag(app, "hidden"),
            nav_hidden: flag(app, "nav_hidden"),
            access_roles: None,
            translations: translations(&catalog, "app", number(app, "id")),
        };
        // Over an app that is there: it stays as it is.
        if over {
            app_names.insert(number(app, "id"), text(app, "internal_name").to_string());
            continue;
        }
        {
            let (tx, actor) = batch.parts();
            structure::create_app_on(tx, actor, workspace, input.clone()).await?;
        }
        // Who sees the app: set once it is there.
        if let Some(access) = role_tokens(app, "access_roles", &roles) {
            let (tx, actor) = batch.parts();
            structure::update_app_on(
                tx,
                actor,
                workspace,
                text(app, "internal_name"),
                AppInput {
                    access_roles: Some(access),
                    ..input
                },
            )
            .await?;
        }
        app_names.insert(number(app, "id"), text(app, "internal_name").to_string());
    }
    let tables: Vec<&Value> = list(&catalog, "tables")
        .iter()
        .filter(|t| matches!(text(t, "state"), "active" | "trash"))
        .collect();
    // The tables that are there already (over an app): not made again.
    let mut existing: Vec<String> = Vec::new();
    if over {
        existing = sqlx::query_scalar(
            "SELECT internal_name::text FROM meta.tbl WHERE workspace_id = $1 AND state = 'active'",
        )
        .bind(workspace)
        .fetch_all(&mut *batch.conn())
        .await
        .map_err(internal)?;
    }
    for table in &tables {
        let Some(app) = app_names.get(&number(table, "app_id")) else {
            continue;
        };
        if existing.iter().any(|e| e == text(table, "internal_name")) {
            continue;
        }
        apply(
            batch,
            Change::CreateTable {
                app: app.clone(),
                table: TableInput {
                    name: text(table, "name").to_string(),
                    internal_name: text(table, "internal_name").to_string(),
                    icon: table.get("icon").and_then(Value::as_str).map(String::from),
                    display_field: None,
                    attachments: None,
                },
            },
        )
        .await?;
    }
    let table_name = |id: i64| -> Option<&str> {
        tables
            .iter()
            .find(|t| number(t, "id") == id)
            .map(|t| text(t, "internal_name"))
    };

    // Fields, in their order. A link is made from its side a, which makes
    // the other side with it; that one is then named as it was.
    let mut fields: Vec<&Value> = list(&catalog, "fields")
        .iter()
        .filter(|f| {
            matches!(text(f, "state"), "active" | "trash")
                && table_name(number(f, "tbl_id")).is_some()
        })
        .collect();
    // A calculated field after those its formula is made of (plan 5.3).
    let calculated = |f: &Value| {
        f.get("settings")
            .and_then(|s| s.get("formula"))
            .is_some_and(|formula| !formula.is_null())
    };
    fields.sort_by_key(|f| {
        (
            number(f, "tbl_id"),
            calculated(f),
            number(f, "position"),
            number(f, "id"),
        )
    });
    let other_side = |field: &Value| -> Option<&Value> {
        fields.iter().copied().find(|f| {
            number(f, "relation_id") == number(field, "relation_id")
                && number(f, "id") != number(field, "id")
        })
    };
    let relation = |id: i64| {
        list(&catalog, "relations")
            .iter()
            .find(|r| number(r, "id") == id)
    };
    let field_roles = |field: &Value| -> Option<FieldRoles> {
        let (readable, writable) = (
            role_tokens(field, "readable_roles", &roles),
            role_tokens(field, "writable_roles", &roles),
        );
        (readable.is_some() || writable.is_some()).then_some(FieldRoles { readable, writable })
    };
    let mut made_relations: Vec<i64> = Vec::new();
    for field in &fields {
        let Some(table) = table_name(number(field, "tbl_id")) else {
            continue;
        };
        let Some(ty) = FieldType::parse(text(field, "type")) else {
            continue;
        };
        let options: Vec<&Value> = {
            let mut all: Vec<&Value> = list(&catalog, "options")
                .iter()
                .filter(|o| number(o, "field_id") == number(field, "id"))
                .collect();
            all.sort_by_key(|o| (number(o, "position"), number(o, "id")));
            all
        };
        let mut input = FieldInput {
            internal_name: text(field, "internal_name").to_string(),
            // Required and unique are set when the rows are there (`load`).
            required: false,
            unique: false,
            indexed: flag(field, "indexed"),
            searchable: flag(field, "searchable"),
            // The default of a choice names options by their old ids: set in `load`.
            default: field
                .get("default_value")
                .filter(|d| !d.is_null() && !ty.has_options())
                .cloned(),
            options: ty.has_options().then(|| {
                options
                    .iter()
                    .map(|o| OptionInput {
                        id: None,
                        label: text(o, "label").to_string(),
                        translations: translations(&catalog, "choice_option", number(o, "id")),
                        color: o.get("color").and_then(Value::as_str).map(String::from),
                        archived: flag(o, "archived"),
                        icon: o.get("icon").and_then(Value::as_str).map(String::from),
                    })
                    .collect()
            }),
            roles: field_roles(field),
            // A calculated field is made with its formula; nothing is loaded into it.
            settings: calculated(field).then(|| FieldSettings {
                formula: field
                    .get("settings")
                    .and_then(|s| s.get("formula"))
                    .cloned(),
                ..FieldSettings::default()
            }),
            ..FieldInput::new(text(field, "name"), ty)
        };
        if ty.is_link() {
            let relation_id = number(field, "relation_id");
            if made_relations.contains(&relation_id) {
                continue;
            }
            let (Some(found), Some(target)) = (
                relation(relation_id),
                table_name(number(field, "target_tbl_id")),
            ) else {
                continue;
            };
            let many_to_many = text(found, "kind") == "many_to_many";
            // A link to one record is made from the side that has the column.
            let (here, there) = match (many_to_many, text(field, "relation_side")) {
                (false, "b") => match other_side(field) {
                    Some(a) => (a, Some(*field)),
                    None => continue,
                },
                _ => (*field, other_side(field)),
            };
            let Some(here_table) = table_name(number(here, "tbl_id")) else {
                continue;
            };
            let here_type = FieldType::parse(text(here, "type")).unwrap_or(FieldType::LinkOne);
            let link_input = FieldInput {
                internal_name: text(here, "internal_name").to_string(),
                roles: field_roles(here),
                link: Some(LinkInput {
                    target: table_name(number(here, "target_tbl_id"))
                        .unwrap_or(target)
                        .to_string(),
                    many_to_many,
                    on_delete: OnDelete::parse(text(found, "on_delete"))
                        .unwrap_or(OnDelete::Restrict),
                    reverse_name: there.map_or(String::new(), |t| text(t, "name").to_string()),
                }),
                ..FieldInput::new(text(here, "name"), here_type)
            };
            apply(
                batch,
                Change::AddField {
                    table: here_table.to_string(),
                    field: link_input,
                },
            )
            .await?;
            made_relations.push(relation_id);
            continue;
        }
        input.link = None;
        apply(
            batch,
            Change::AddField {
                table: table.to_string(),
                field: input,
            },
        )
        .await?;
    }

    // What the catalog rows hold that no change of the engine carries: the
    // other side of a link under its old internal name, positions, settings.
    let tx = batch.conn();
    let schema: String = sqlx::query_scalar("SELECT schema_name FROM meta.workspace WHERE id = $1")
        .bind(workspace)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    // The other sides: found by their relation, named as they were.
    for field in fields.iter().filter(|f| text(f, "type") == "link_many") {
        let Some(table) = table_name(number(field, "tbl_id")) else {
            continue;
        };
        let Some(other) = other_side(field) else {
            continue;
        };
        let Some(other_table) = table_name(number(other, "tbl_id")) else {
            continue;
        };
        sqlx::query(
            "UPDATE meta.field f SET internal_name = $4, name = $5 \
             FROM meta.tbl t WHERE t.id = f.tbl_id AND t.workspace_id = $1 AND t.internal_name = $2 \
               AND f.type = 'link_many' AND f.internal_name <> $4 \
               AND f.relation_id = (SELECT o.relation_id FROM meta.field o JOIN meta.tbl ot ON ot.id = o.tbl_id \
                                    WHERE ot.workspace_id = $1 AND ot.internal_name = $3 AND o.internal_name = $6) \
               AND NOT EXISTS (SELECT FROM meta.field x WHERE x.tbl_id = f.tbl_id AND x.internal_name = $4)",
        )
        .bind(workspace)
        .bind(table)
        .bind(other_table)
        .bind(text(field, "internal_name"))
        .bind(text(field, "name"))
        .bind(text(other, "internal_name"))
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    }
    let mut maps = Vec::new();
    for table in &tables {
        let row = sqlx::query(
            "SELECT id, physical_name FROM meta.tbl WHERE workspace_id = $1 AND internal_name = $2",
        )
        .bind(workspace)
        .bind(text(table, "internal_name"))
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        let Some(row) = row else { continue };
        let new_id: i64 = row.get("id");
        // The table's settings (where it stands in the graph, plan 7.6),
        // if it was made here: over an app, the app keeps its own.
        if !existing.iter().any(|e| e == text(table, "internal_name"))
            && let Some(settings) = table.get("settings").filter(|s| readable_table_settings(s))
        {
            sqlx::query("UPDATE meta.tbl SET settings = $2, position = $3 WHERE id = $1")
                .bind(new_id)
                .bind(settings)
                .bind(number(table, "position") as i32)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
        }
        let mut columns = Vec::new();
        for field in fields
            .iter()
            .filter(|f| number(f, "tbl_id") == number(table, "id"))
        {
            let found = sqlx::query(
                "UPDATE meta.field SET position = $3, settings = $4 WHERE tbl_id = $1 AND internal_name = $2 \
                 RETURNING physical_column",
            )
            .bind(new_id)
            .bind(text(field, "internal_name"))
            .bind(number(field, "position") as i32)
            // "No overlap" is made with the rows there (`load`), as unique is.
            .bind(
                field
                    .get("settings")
                    .cloned()
                    .map(|mut s| {
                        if let Some(map) = s.as_object_mut() {
                            map.remove("no_overlap");
                        }
                        s
                    })
                    .unwrap_or_else(|| serde_json::json!({ "v": 1 })),
            )
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?;
            let new_column: Option<String> = found.and_then(|r| r.get("physical_column"));
            // The database writes a calculated column itself.
            let generated = field
                .get("settings")
                .and_then(|s| s.get("formula"))
                .is_some_and(|f| !f.is_null());
            if let (Some(old), Some(new), Some(ty), false) = (
                field.get("physical_column").and_then(Value::as_str),
                new_column,
                FieldType::parse(text(field, "type")),
                generated,
            ) {
                columns.push((old.to_string(), new, ty));
            }
        }
        maps.push(TableMap {
            old_id: number(table, "id"),
            new_id,
            new_physical: row.get("physical_name"),
            columns,
        });
    }
    // Options: the new ones in their order are the old ones in theirs.
    let mut options = Vec::new();
    for field in fields
        .iter()
        .filter(|f| FieldType::parse(text(f, "type")).is_some_and(FieldType::has_options))
    {
        let Some(table) = maps.iter().find(|m| m.old_id == number(field, "tbl_id")) else {
            continue;
        };
        let new: Vec<i32> = sqlx::query_scalar(
            "SELECT o.id FROM meta.choice_option o JOIN meta.field f ON f.id = o.field_id \
             WHERE f.tbl_id = $1 AND f.internal_name = $2 ORDER BY o.position, o.id",
        )
        .bind(table.new_id)
        .bind(text(field, "internal_name"))
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
        let mut old: Vec<&Value> = list(&catalog, "options")
            .iter()
            .filter(|o| number(o, "field_id") == number(field, "id"))
            .collect();
        old.sort_by_key(|o| (number(o, "position"), number(o, "id")));
        options.extend(
            old.iter()
                .zip(new)
                .map(|(o, n)| (number(o, "id") as i32, n)),
        );
    }
    // Over an app: every option by its label in its field here (the
    // fields that were there keep theirs).
    if over {
        let app = crate::structure::app_id(
            &mut *tx,
            workspace,
            text(&list(&catalog, "apps")[0], "internal_name"),
        )
        .await?;
        let here = Value::Object(crate::backup::app_rows(&mut *tx, workspace, app).await?);
        options = crate::bundle::label_options(&catalog, &here);
    }
    // Junction tables of the many-to-many relations, and which side is which now.
    let mut junctions = Vec::new();
    for found in list(&catalog, "relations")
        .iter()
        .filter(|r| text(r, "kind") == "many_to_many")
    {
        let Some(a) = fields.iter().find(|f| {
            number(f, "relation_id") == number(found, "id") && text(f, "relation_side") == "a"
        }) else {
            continue;
        };
        let Some(table) = maps.iter().find(|m| m.old_id == number(a, "tbl_id")) else {
            continue;
        };
        let row = sqlx::query(
            "SELECT r.junction_name, f.relation_side::text AS side FROM meta.field f \
             JOIN meta.relation r ON r.id = f.relation_id \
             WHERE f.tbl_id = $1 AND f.internal_name = $2",
        )
        .bind(table.new_id)
        .bind(text(a, "internal_name"))
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        if let Some(row) = row
            && let Some(junction) = row.get::<Option<String>, _>("junction_name")
        {
            junctions.push((
                number(found, "id"),
                junction,
                row.get::<String, _>("side") != "a",
            ));
        }
    }

    // The people the backup names: the same person here, or the one of that
    // address, or a placeholder that cannot log in.
    let mut users = Vec::new();
    // Placeholders are rows of meta.usr, which keys of user fields reference
    // (PROGRESS Q158 a): the lock first, then the rows.
    crate::engine::lock_shared(&mut *tx, true).await?;
    for user in list(&catalog, "users") {
        let Ok(old) = text(user, "id").parse::<Uuid>() else {
            continue;
        };
        // A sample belongs to whoever installs it: no people of its own.
        if adopt {
            users.push((old, who.user_id));
            continue;
        }
        let email = user.get("email").and_then(Value::as_str);
        let found: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM meta.usr WHERE id = $1 OR ($2::text IS NOT NULL AND lower(email) = lower($2)) \
             ORDER BY (id = $1) DESC LIMIT 1",
        )
        .bind(old)
        .bind(email)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        let new = match found {
            Some(new) => new,
            None => sqlx::query_scalar(
                "INSERT INTO meta.usr (kind, email, display_name, state) VALUES ($1, $2, $3, 'disabled') RETURNING id",
            )
            .bind(text(user, "kind"))
            .bind(email)
            .bind(text(user, "display_name"))
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?,
        };
        users.push((old, new));
        // People who are here and were members are members again, as they
        // were — in a new workspace. One that is replaced keeps its members.
        if members
            && found.is_some()
            && text(user, "kind") == "person"
            && let Some(role) = user.get("base_role").and_then(Value::as_str)
        {
            sqlx::query(
                "INSERT INTO meta.membership (workspace_id, user_id, base_role) \
                 SELECT $1, u.id, $3 FROM meta.usr u WHERE u.id = $2 AND u.state = 'active' \
                 ON CONFLICT DO NOTHING",
            )
            .bind(workspace)
            .bind(new)
            .bind(role)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        }
    }

    // Settings that name options or people (conditions, highlighting), as
    // they are numbered here now that both are known.
    for map in &maps {
        for field in fields.iter().filter(|f| number(f, "tbl_id") == map.old_id) {
            let Some(settings) = field.get("settings") else {
                continue;
            };
            let mut here = renumbered(settings, &options, &users);
            if &here == settings {
                continue;
            }
            if let Some(all) = here.as_object_mut() {
                all.remove("no_overlap");
            }
            sqlx::query(
                "UPDATE meta.field SET settings = $3 WHERE tbl_id = $1 AND internal_name = $2",
            )
            .bind(map.new_id)
            .bind(text(field, "internal_name"))
            .bind(here)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        }
    }

    // The label of each table, its rules, and the defaults of its choices.
    for table in &tables {
        let Some(map) = maps.iter().find(|m| m.old_id == number(table, "id")) else {
            continue;
        };
        let name = text(table, "internal_name");
        let display = fields
            .iter()
            .find(|f| {
                Some(number(f, "id")) == table.get("display_field_id").and_then(Value::as_i64)
            })
            .map(|f| text(f, "internal_name").to_string());
        if display.is_some() && !existing.iter().any(|e| e == name) {
            apply(
                batch,
                Change::UpdateTable {
                    table: name.to_string(),
                    input: TableInput {
                        name: text(table, "name").to_string(),
                        internal_name: name.to_string(),
                        icon: table.get("icon").and_then(Value::as_str).map(String::from),
                        display_field: display,
                        attachments: None,
                    },
                },
            )
            .await?;
        }
        let rules: Vec<RuleInput> = list(&catalog, "rules")
            .iter()
            .filter(|r| number(r, "tbl_id") == map.old_id)
            .filter_map(|r| {
                let expr = |key: &str| {
                    r.get(key)
                        .and_then(|c| c.get("expr"))
                        .filter(|e| !e.is_null())
                        .map(|e| renumbered(e, &options, &users))
                };
                Some(RuleInput {
                    action: Action::parse(text(r, "action"))?,
                    roles: role_tokens(r, "roles", &roles).unwrap_or_default(),
                    condition: expr("condition"),
                    after_condition: expr("after_condition"),
                })
            })
            .collect();
        apply(
            batch,
            Change::SetRules {
                table: name.to_string(),
                rules,
            },
        )
        .await?;
    }

    let restorer = who.user_id;
    Ok(Prepared {
        workspace,
        schema,
        documents: list(&catalog, "documents").to_vec(),
        folders: list(&catalog, "folders").to_vec(),
        users,
        notes,
        manifest: serde_json::json!({ "manifest": manifest, "catalog": catalog }),
        restorer,
        tables: maps,
        options,
        junctions,
        replaced: Vec::new(),
        roles,
        over,
    })
}

/// Sends a file of the archive into a staging table.
async fn stage<R: Read + Seek>(
    tx: &mut PgConnection,
    archive: &mut zip::ZipArchive<R>,
    file: &str,
    copy: &str,
) -> Result<(), Error> {
    let mut content = Vec::new();
    archive
        .by_name(file)
        .map_err(|_| unreadable())?
        .read_to_end(&mut content)
        .map_err(|_| unreadable())?;
    let mut sink = tx.copy_in_raw(copy).await.map_err(internal)?;
    sink.send(content).await.map_err(internal)?;
    sink.finish().await.map_err(internal)?;
    Ok(())
}

/// Loads the rows and the history of the archive into the workspace that
/// [`prepare`] built. `documents` says which document of the backup is
/// which document here; one that is not named is left out of the records
/// that held it. All of it or nothing.
pub async fn load<R: Read + Seek>(
    batch: &mut Batch,
    prepared: &Prepared,
    archive: &mut zip::ZipArchive<R>,
    documents: &[(i64, i64)],
) -> Result<Loaded, Error> {
    let manifest = &prepared.manifest["manifest"];
    let catalog = &prepared.manifest["catalog"];
    let schema = &prepared.schema;
    // A definition as it is written here: its options and people renumbered.
    let as_here = |def: Option<&Value>| -> Value {
        def.map(|d| renumbered(d, &prepared.options, &prepared.users))
            .unwrap_or_else(|| serde_json::json!({ "v": 1 }))
    };
    let tx = batch.conn();
    for create in [
        "CREATE TEMP TABLE nx_opt (old integer PRIMARY KEY, new integer) ON COMMIT DROP",
        "CREATE TEMP TABLE nx_usr (old uuid PRIMARY KEY, new uuid) ON COMMIT DROP",
        "CREATE TEMP TABLE nx_doc (old bigint PRIMARY KEY, new bigint) ON COMMIT DROP",
        "CREATE TEMP TABLE nx_tbl (old bigint PRIMARY KEY, new bigint) ON COMMIT DROP",
        "CREATE TEMP TABLE nx_col (tbl bigint, old text, new text, ty text, PRIMARY KEY (tbl, old)) ON COMMIT DROP",
    ] {
        sqlx::query(create)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }
    let (old, new): (Vec<i32>, Vec<i32>) = prepared.options.iter().copied().unzip();
    sqlx::query("INSERT INTO nx_opt SELECT * FROM unnest($1::integer[], $2::integer[])")
        .bind(&old)
        .bind(&new)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let (old, new): (Vec<Uuid>, Vec<Uuid>) = prepared.users.iter().copied().unzip();
    sqlx::query("INSERT INTO nx_usr SELECT * FROM unnest($1::uuid[], $2::uuid[])")
        .bind(&old)
        .bind(&new)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let (old, new): (Vec<i64>, Vec<i64>) = documents.iter().copied().unzip();
    sqlx::query("INSERT INTO nx_doc SELECT * FROM unnest($1::bigint[], $2::bigint[])")
        .bind(&old)
        .bind(&new)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    for table in &prepared.tables {
        sqlx::query("INSERT INTO nx_tbl VALUES ($1, $2)")
            .bind(table.old_id)
            .bind(table.new_id)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        for (old, new, ty) in &table.columns {
            sqlx::query("INSERT INTO nx_col VALUES ($1, $2, $3, $4)")
                .bind(table.old_id)
                // The history names a column as it was before it went into the trash.
                .bind(old.strip_prefix("_trash_").unwrap_or(old))
                .bind(new)
                .bind(ty.as_str())
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
        }
    }

    // Tables in an order in which what a link points at is there first.
    let links_to = |table: &TableMap| -> Vec<i64> {
        list(catalog, "fields")
            .iter()
            .filter(|f| {
                number(f, "tbl_id") == table.old_id
                    && text(f, "type") == "link_one"
                    && text(f, "state") == "active"
                    && number(f, "target_tbl_id") != table.old_id
            })
            .map(|f| number(f, "target_tbl_id"))
            .collect()
    };
    let mut order: Vec<&TableMap> = Vec::new();
    let mut rest: Vec<&TableMap> = prepared.tables.iter().collect();
    while !rest.is_empty() {
        let ready: Vec<&TableMap> = rest
            .iter()
            .copied()
            .filter(|t| {
                links_to(t).iter().all(|target| {
                    order.iter().any(|done| done.old_id == *target)
                        || !rest.iter().any(|r| r.old_id == *target)
                })
            })
            .collect();
        // Tables that link to each other in a circle: one of them goes
        // first, and its links to what comes later are set afterwards.
        let ready = if ready.is_empty() {
            vec![rest[0]]
        } else {
            ready
        };
        rest.retain(|t| !ready.iter().any(|r| r.old_id == t.old_id));
        order.extend(ready);
    }

    // Links that cannot be loaded with their rows: (table, column, the
    // table it points at, where its values wait).
    let mut late: Vec<(String, String, i64, String)> = Vec::new();
    let mut records = 0;
    for (place, table) in order.iter().enumerate() {
        let Some(entry) = list(manifest, "tables")
            .iter()
            .find(|t| number(t, "table") == table.old_id)
        else {
            continue;
        };
        let target = format!("{schema}.{}", table.new_physical);
        // The columns of the file, each as the column it is here — or, for a
        // field that was not restored, as text that is read and left.
        let mut staged = Vec::new();
        let mut select = Vec::new();
        let mut into = Vec::new();
        let mut waiting = Vec::new();
        for (at, column) in entry["columns"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let column = column.as_str().unwrap_or("");
            let name = format!("c{at}");
            match column {
                "id" | "rev" => {
                    staged.push(format!("{name} bigint"));
                    select.push(format!("s.{name}"));
                    into.push(column.to_string());
                }
                "created_at" | "updated_at" => {
                    staged.push(format!("{name} timestamptz"));
                    select.push(format!("s.{name}"));
                    into.push(column.to_string());
                }
                // Where the record stands on the boards of its table, by the
                // internal names of the views, which a restore keeps; older
                // backups have none.
                "pos" => {
                    staged.push(format!("{name} jsonb"));
                    select.push(format!("s.{name}"));
                    into.push(column.to_string());
                }
                "created_by" | "updated_by" => {
                    staged.push(format!("{name} uuid"));
                    // Whoever made a record that nobody here stands for: the restorer.
                    select.push(if column == "created_by" {
                        format!("coalesce((SELECT m.new FROM nx_usr m WHERE m.old = s.{name}), $1)")
                    } else {
                        format!("(SELECT m.new FROM nx_usr m WHERE m.old = s.{name})")
                    });
                    into.push(column.to_string());
                }
                _ => match table.columns.iter().find(|(old, _, _)| old == column) {
                    None => staged.push(format!("{name} text")),
                    Some((_, new, ty)) => {
                        let (kind, value) = match ty {
                            FieldType::Choice => (
                                "integer",
                                format!("(SELECT m.new FROM nx_opt m WHERE m.old = s.{name})"),
                            ),
                            FieldType::MultiChoice => (
                                "integer[]",
                                format!(
                                    "(SELECT array_agg(m.new ORDER BY m.new) FROM unnest(s.{name}) x JOIN nx_opt m ON m.old = x)"
                                ),
                            ),
                            FieldType::User => (
                                "uuid",
                                format!("(SELECT m.new FROM nx_usr m WHERE m.old = s.{name})"),
                            ),
                            FieldType::File | FieldType::Signature => (
                                "bigint",
                                format!("(SELECT m.new FROM nx_doc m WHERE m.old = s.{name})"),
                            ),
                            FieldType::Files => (
                                "bigint[]",
                                format!(
                                    "(SELECT array_agg(m.new ORDER BY x.n) FROM unnest(s.{name}) WITH ORDINALITY x(v, n) JOIN nx_doc m ON m.old = x.v)"
                                ),
                            ),
                            FieldType::LinkOne => {
                                let link = list(catalog, "fields").iter().find(|f| {
                                    number(f, "tbl_id") == table.old_id
                                        && text(f, "physical_column") == column
                                });
                                let points_at = link.map_or(0, |f| number(f, "target_tbl_id"));
                                // A link in the trash has no foreign key and may name
                                // records that are gone; a link in a circle names
                                // records that are not there yet.
                                let later = order
                                    .iter()
                                    .position(|t| t.old_id == points_at)
                                    .is_none_or(|at| at > place);
                                if link.is_some_and(|f| text(f, "state") == "trash") || later {
                                    staged.push(format!("{name} bigint"));
                                    waiting.push((name, new.clone(), points_at));
                                    continue;
                                }
                                ("bigint", format!("s.{name}"))
                            }
                            FieldType::Number => ("numeric", format!("s.{name}")),
                            FieldType::Bool => ("boolean", format!("s.{name}")),
                            FieldType::Date => ("date", format!("s.{name}")),
                            FieldType::Time => ("time", format!("s.{name}")),
                            FieldType::Datetime => ("timestamptz", format!("s.{name}")),
                            // Its text form, `("address",lat,lon)`, as COPY wrote it.
                            FieldType::Location => ("meta.location", format!("s.{name}")),
                            FieldType::Duration => ("interval", format!("s.{name}")),
                            FieldType::Appointment => ("tstzrange", format!("s.{name}")),
                            // Records keep their numbers in a restore.
                            FieldType::DynamicChoice => ("bigint", format!("s.{name}")),
                            FieldType::DynamicMultiChoice => ("bigint[]", format!("s.{name}")),
                            _ => ("text", format!("s.{name}")),
                        };
                        staged.push(format!("{name} {kind}"));
                        select.push(value);
                        into.push(new.clone());
                    }
                },
            }
        }
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "CREATE TEMP TABLE nx_stage ({}) ON COMMIT DROP",
            staged.join(", ")
        )))
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        stage(
            &mut *tx,
            archive,
            text(entry, "file"),
            "COPY nx_stage FROM STDIN (FORMAT csv)",
        )
        .await?;
        // Loading is not a change of the records: it writes no history.
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "ALTER TABLE {target} DISABLE TRIGGER nx_history"
        )))
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO {target} ({}) OVERRIDING SYSTEM VALUE SELECT {} FROM nx_stage s ORDER BY s.c0",
            into.join(", "),
            select.join(", ")
        )))
        .bind(prepared.restorer)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "ALTER TABLE {target} ENABLE TRIGGER nx_history"
        )))
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        let loaded: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT count(*) FROM {target}"
        )))
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        records += loaded as u64;
        for (name, column, points_at) in waiting {
            let kept = format!("nx_late_{}", late.len());
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "CREATE TEMP TABLE {kept} ON COMMIT DROP AS \
                 SELECT s.c0 AS id, s.{name} AS v FROM nx_stage s WHERE s.{name} IS NOT NULL"
            )))
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
            late.push((target.clone(), column, points_at, kept));
        }
        // New records continue behind the highest number that was loaded.
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT setval(pg_get_serial_sequence('{target}', 'id'), (SELECT max(id) FROM {target})) \
             WHERE EXISTS (SELECT FROM {target})"
        )))
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        sqlx::query("DROP TABLE nx_stage")
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }

    // The links that waited, now that every table has its rows. One that
    // names a record that is not there stays empty.
    for (target, column, points_at, kept) in &late {
        if let Some(there) = prepared.tables.iter().find(|t| t.old_id == *points_at) {
            for sql in [
                format!("ALTER TABLE {target} DISABLE TRIGGER nx_history"),
                format!(
                    "UPDATE {target} t SET {column} = l.v FROM {kept} l WHERE t.id = l.id \
                     AND EXISTS (SELECT FROM {schema}.{} x WHERE x.id = l.v)",
                    there.new_physical
                ),
                format!("ALTER TABLE {target} ENABLE TRIGGER nx_history"),
            ] {
                sqlx::query(sqlx::AssertSqlSafe(sql))
                    .execute(&mut *tx)
                    .await
                    .map_err(internal)?;
            }
        }
        sqlx::query(sqlx::AssertSqlSafe(format!("DROP TABLE {kept}")))
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }

    // The pairs of the many-to-many relations.
    for (relation, junction, swapped) in &prepared.junctions {
        let Some(entry) = list(manifest, "junctions")
            .iter()
            .find(|j| number(j, "relation") == *relation)
        else {
            continue;
        };
        sqlx::query("CREATE TEMP TABLE nx_stage (a bigint, b bigint) ON COMMIT DROP")
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        stage(
            &mut *tx,
            archive,
            text(entry, "file"),
            "COPY nx_stage FROM STDIN (FORMAT csv)",
        )
        .await?;
        let (a, b) = if *swapped { ("b", "a") } else { ("a", "b") };
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO {schema}.{junction} (a_id, b_id) SELECT {a}, {b} FROM nx_stage"
        )))
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        sqlx::query("DROP TABLE nx_stage")
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }

    // The history, with its tables and columns as they are called here, and
    // with the options, people and files inside an entry as they are
    // numbered here. An entry holds a value as text (migration 3): one
    // number, or for several a JSON list.
    let here = |v: &str| {
        format!(
            "CASE c.ty \
             WHEN 'choice' THEN (SELECT m.new::text FROM nx_opt m WHERE m.old::text = {v}) \
             WHEN 'user' THEN (SELECT m.new::text FROM nx_usr m WHERE m.old::text = {v}) \
             WHEN 'file' THEN (SELECT m.new::text FROM nx_doc m WHERE m.old::text = {v}) \
             WHEN 'signature' THEN (SELECT m.new::text FROM nx_doc m WHERE m.old::text = {v}) \
             WHEN 'multi_choice' THEN (SELECT jsonb_agg(m.new ORDER BY m.new)::text \
                  FROM jsonb_array_elements_text(({v})::jsonb) x(v) JOIN nx_opt m ON m.old::text = x.v) \
             WHEN 'files' THEN (SELECT jsonb_agg(m.new ORDER BY x.n)::text \
                  FROM jsonb_array_elements_text(({v})::jsonb) WITH ORDINALITY x(v, n) JOIN nx_doc m ON m.old::text = x.v) \
             ELSE {v} END"
        )
    };
    let value = format!(
        "CASE WHEN jsonb_typeof(e.value) = 'array' \
         THEN jsonb_build_array({}, {}) ELSE to_jsonb({}) END",
        here("e.value ->> 0"),
        here("e.value ->> 1"),
        here("e.value #>> '{}'")
    );
    sqlx::query(
        "CREATE TEMP TABLE nx_stage (tbl bigint, rec_id bigint, op text, at timestamptz, by uuid, diff jsonb) ON COMMIT DROP",
    )
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    stage(
        &mut *tx,
        archive,
        manifest["history"].as_str().unwrap_or("data/history.csv"),
        "COPY nx_stage FROM STDIN (FORMAT csv)",
    )
    .await?;
    sqlx::query("SELECT meta.ensure_history_partition($1, month) FROM (SELECT DISTINCT date_trunc('month', at)::date AS month FROM nx_stage) months")
        .bind(schema)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let history = sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO {schema}.history (tbl, rec_id, op, at, \"by\", diff) \
         SELECT t.new, s.rec_id, s.op, s.at, (SELECT m.new FROM nx_usr m WHERE m.old = s.by), \
                (SELECT coalesce(jsonb_object_agg(c.new, {value}), '{{}}'::jsonb) \
                 FROM jsonb_each(s.diff) e JOIN nx_col c ON c.tbl = s.tbl AND c.old = e.key) \
         FROM nx_stage s JOIN nx_tbl t ON t.old = s.tbl ORDER BY s.at"
    )))
    .execute(&mut *tx)
    .await
    .map_err(internal)?
    .rows_affected();

    // The comments (plan 5.6), on their tables as they are numbered here,
    // by their authors and whom they mention as they are here; an author
    // nobody here stands for: the restorer. Older archives have none.
    if let Some(file) = manifest["comments"].as_str() {
        sqlx::query(
            "CREATE TEMP TABLE nx_comment (tbl bigint, rec_id bigint, author uuid, body text, mentions uuid[], \
             created_at timestamptz) ON COMMIT DROP",
        )
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        stage(
            &mut *tx,
            archive,
            file,
            "COPY nx_comment FROM STDIN (FORMAT csv)",
        )
        .await?;
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO {schema}.comment (tbl, rec_id, author, body, mentions, created_at) \
             SELECT t.new, s.rec_id, coalesce((SELECT m.new FROM nx_usr m WHERE m.old = s.author), $1), s.body, \
                    coalesce((SELECT array_agg(m.new) FROM unnest(s.mentions) x(u) JOIN nx_usr m ON m.old = x.u \
                              WHERE m.new IS NOT NULL), '{{}}'), s.created_at \
             FROM nx_comment s JOIN nx_tbl t ON t.old = s.tbl ORDER BY s.created_at"
        )))
        .bind(prepared.restorer)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    }

    // Saved views and form layouts, and the translations of what was made.
    for table in &prepared.tables {
        // Over an app, the default view changes only if the bundle has one.
        let has_default = list(catalog, "views")
            .iter()
            .any(|v| number(v, "tbl_id") == table.old_id && flag(v, "is_default"));
        if !prepared.over || has_default {
            sqlx::query("UPDATE meta.view SET is_default = false WHERE tbl_id = $1")
                .bind(table.new_id)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
        }
        for view in list(catalog, "views")
            .iter()
            .filter(|v| number(v, "tbl_id") == table.old_id)
        {
            sqlx::query(
                "INSERT INTO meta.view (workspace_id, tbl_id, name, internal_name, kind, position, is_default, def) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
                 ON CONFLICT (tbl_id, internal_name) DO UPDATE \
                 SET name = EXCLUDED.name, kind = EXCLUDED.kind, position = EXCLUDED.position, \
                     is_default = EXCLUDED.is_default, def = EXCLUDED.def",
            )
            .bind(prepared.workspace)
            .bind(table.new_id)
            .bind(text(view, "name"))
            .bind(text(view, "internal_name"))
            .bind(text(view, "kind"))
            .bind(number(view, "position") as i32)
            .bind(flag(view, "is_default"))
            .bind(as_here(view.get("def")))
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
            // Its name in the other language.
            for (locale, label) in translations(catalog, "view", number(view, "id")) {
                sqlx::query(
                    "INSERT INTO meta.translation (workspace_id, object_kind, object_id, locale, label) \
                     SELECT $1, 'view', v.id, $4, $5 FROM meta.view v WHERE v.tbl_id = $2 AND v.internal_name = $3 \
                     ON CONFLICT (workspace_id, object_kind, object_id, locale) DO UPDATE SET label = EXCLUDED.label",
                )
                .bind(prepared.workspace)
                .bind(table.new_id)
                .bind(text(view, "internal_name"))
                .bind(&locale)
                .bind(&label)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
            }
        }
        for form in list(catalog, "forms")
            .iter()
            .filter(|f| number(f, "tbl_id") == table.old_id)
        {
            // Over an app: in the place of the layout of that name (and of
            // the default one, if this is the default).
            if prepared.over {
                sqlx::query(
                    "DELETE FROM meta.form_layout WHERE tbl_id = $1 AND (name = $2 OR ($3 AND is_default))",
                )
                .bind(table.new_id)
                .bind(text(form, "name"))
                .bind(flag(form, "is_default"))
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
            }
            sqlx::query(
                "INSERT INTO meta.form_layout (workspace_id, tbl_id, name, is_default, def) VALUES ($1, $2, $3, $4, $5)",
            )
            .bind(prepared.workspace)
            .bind(table.new_id)
            .bind(text(form, "name"))
            .bind(flag(form, "is_default"))
            .bind(form_here(as_here(form.get("def")), &prepared.roles))
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        }
        // Print layouts (plan 3.7): their documents name fields by internal
        // name, which a restore keeps; custom roles are found by name.
        for print in list(catalog, "prints")
            .iter()
            .filter(|p| number(p, "tbl_id") == table.old_id)
        {
            sqlx::query(
                "INSERT INTO meta.print_layout (workspace_id, tbl_id, name, internal_name, position, roles, def) \
                 VALUES ($1, $2, $3, $4, $5, $6::meta.role_token[], $7) \
                 ON CONFLICT (tbl_id, internal_name) DO UPDATE \
                 SET name = EXCLUDED.name, position = EXCLUDED.position, roles = EXCLUDED.roles, def = EXCLUDED.def",
            )
            .bind(prepared.workspace)
            .bind(table.new_id)
            .bind(text(print, "name"))
            .bind(text(print, "internal_name"))
            .bind(number(print, "position") as i32)
            .bind(role_tokens(print, "roles", &prepared.roles))
            .bind(as_here(print.get("def")))
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        }
        // Labels of tables and fields in the other language.
        for (kind, old_id, sql) in std::iter::once((
            "tbl",
            table.old_id,
            "SELECT $1::bigint".to_string(),
        ))
        .chain(
            list(catalog, "fields")
                .iter()
                .filter(|f| number(f, "tbl_id") == table.old_id && text(f, "state") == "active")
                .map(|f| {
                    (
                        "field",
                        number(f, "id"),
                        format!(
                            "SELECT id FROM meta.field WHERE tbl_id = $1 AND internal_name = '{}'",
                            text(f, "internal_name").replace('\'', "")
                        ),
                    )
                }),
        ) {
            for (locale, label) in translations(catalog, kind, old_id) {
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "INSERT INTO meta.translation (workspace_id, object_kind, object_id, locale, label) \
                     SELECT $2, $3, x.id, $4, $5 FROM ({sql}) x(id) ON CONFLICT DO NOTHING"
                )))
                .bind(table.new_id)
                .bind(prepared.workspace)
                .bind(kind)
                .bind(&locale)
                .bind(&label)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
            }
        }
    }
    // The browser scripts of the apps (plan 5.5), by the internal name of
    // their app, with their drafts and every published version. Who wrote
    // them is who they are here, if the backup names them.
    let user = |row: &Value, key: &str| -> Option<Uuid> {
        let old: Uuid = row.get(key)?.as_str()?.parse().ok()?;
        prepared
            .users
            .iter()
            .find(|(from, _)| *from == old)
            .map(|(_, to)| *to)
    };
    for module in list(catalog, "scripts") {
        let Some(app) = list(catalog, "apps")
            .iter()
            .find(|a| number(a, "id") == number(module, "app_id"))
        else {
            continue;
        };
        let old = number(module, "id");
        // Over an app, a script of that name gets the bundle's draft, and
        // its newest version as a new version if it differs from what runs.
        let mut fresh = true;
        if prepared.over {
            let found: Option<(i64, i32)> = sqlx::query_as(
                "SELECT m.id, m.published FROM meta.js_module m JOIN meta.app a ON a.id = m.app_id \
                 WHERE m.workspace_id = $1 AND a.internal_name = $2 AND m.internal_name = $3",
            )
            .bind(prepared.workspace)
            .bind(text(app, "internal_name"))
            .bind(text(module, "internal_name"))
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?;
            if let Some((id, published)) = found {
                fresh = false;
                let newest = list(catalog, "script_versions")
                    .iter()
                    .filter(|v| number(v, "module_id") == old)
                    .max_by_key(|v| number(v, "version"));
                if let Some(v) = newest {
                    let same: bool = sqlx::query_scalar(
                        "SELECT EXISTS (SELECT FROM meta.js_version WHERE module_id = $1 AND version = $2 \
                         AND source = $3 AND template = $4 AND style = $5 AND props = $6 AND sandboxed = $7)",
                    )
                    .bind(id)
                    .bind(published)
                    .bind(text(v, "source"))
                    .bind(text(v, "template"))
                    .bind(text(v, "style"))
                    .bind(texts(v, "props"))
                    .bind(flag(v, "sandboxed"))
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(internal)?;
                    if !same {
                        sqlx::query(
                            "WITH next AS (SELECT coalesce(max(version), 0) + 1 AS n FROM meta.js_version WHERE module_id = $1), \
                                  made AS (INSERT INTO meta.js_version (module_id, workspace_id, version, source, published_by, \
                                                                       template, style, props, sandboxed) \
                                           SELECT $1, $2, n, $3, $4, $5, $6, $7, $8 FROM next RETURNING version) \
                             UPDATE meta.js_module SET published = (SELECT version FROM made), name = $9 WHERE id = $1",
                        )
                        .bind(id)
                        .bind(prepared.workspace)
                        .bind(text(v, "source"))
                        .bind(prepared.restorer)
                        .bind(text(v, "template"))
                        .bind(text(v, "style"))
                        .bind(texts(v, "props"))
                        .bind(flag(v, "sandboxed"))
                        .bind(text(module, "name"))
                        .execute(&mut *tx)
                        .await
                        .map_err(internal)?;
                    }
                }
                sqlx::query("DELETE FROM meta.js_draft WHERE module_id = $1")
                    .bind(id)
                    .execute(&mut *tx)
                    .await
                    .map_err(internal)?;
            }
        }
        let id: Option<i64> = if !fresh {
            sqlx::query_scalar(
                "SELECT m.id FROM meta.js_module m JOIN meta.app a ON a.id = m.app_id \
                 WHERE m.workspace_id = $1 AND a.internal_name = $2 AND m.internal_name = $3",
            )
            .bind(prepared.workspace)
            .bind(text(app, "internal_name"))
            .bind(text(module, "internal_name"))
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?
        } else {
            sqlx::query_scalar(
            "INSERT INTO meta.js_module (workspace_id, app_id, kind, name, internal_name, published) \
             SELECT $1, a.id, $3, $4, $5, $6 FROM meta.app a WHERE a.workspace_id = $1 AND a.internal_name = $2 \
             RETURNING id",
        )
        .bind(prepared.workspace)
        .bind(text(app, "internal_name"))
        .bind(text(module, "kind"))
        .bind(text(module, "name"))
        .bind(text(module, "internal_name"))
        .bind(number(module, "published") as i32)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?
        };
        let Some(id) = id else {
            continue;
        };
        for draft in list(catalog, "script_drafts")
            .iter()
            .filter(|d| number(d, "module_id") == old)
        {
            sqlx::query(
                "INSERT INTO meta.js_draft (module_id, workspace_id, source, rev, updated_by, template, style, props, sandboxed) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            )
            .bind(id)
            .bind(prepared.workspace)
            .bind(text(draft, "source"))
            .bind(number(draft, "rev").max(1))
            .bind(user(draft, "updated_by"))
            .bind(text(draft, "template"))
            .bind(text(draft, "style"))
            .bind(texts(draft, "props"))
            .bind(flag(draft, "sandboxed"))
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        }
        for version in list(catalog, "script_versions")
            .iter()
            .filter(|v| fresh && number(v, "module_id") == old)
        {
            sqlx::query(
                "INSERT INTO meta.js_version (module_id, workspace_id, version, source, published_by, published_at, \
                                              template, style, props, sandboxed) \
                 VALUES ($1, $2, $3, $4, $5, coalesce($6::timestamptz, now()), $7, $8, $9, $10)",
            )
            .bind(id)
            .bind(prepared.workspace)
            .bind(number(version, "version") as i32)
            .bind(text(version, "source"))
            .bind(user(version, "published_by"))
            .bind(version.get("published_at").and_then(Value::as_str))
            .bind(text(version, "template"))
            .bind(text(version, "style"))
            .bind(texts(version, "props"))
            .bind(flag(version, "sandboxed"))
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        }
    }
    // The connections of the workspace (plan 8.1), before the automations
    // that call them: without credentials, which a backup does not carry.
    // One the workspace has already (a restore in its place keeps them)
    // stays as it is, with its credentials.
    for connection in list(catalog, "connections")
        .iter()
        .filter(|c| matches!(text(c, "kind"), "" | "rest"))
    {
        sqlx::query(
            "INSERT INTO meta.connection (workspace_id, name, internal_name, kind, definition, roles, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6::meta.role_token[], $7) \
             ON CONFLICT (workspace_id, internal_name) DO NOTHING",
        )
        .bind(prepared.workspace)
        .bind(text(connection, "name"))
        .bind(text(connection, "internal_name"))
        .bind("rest")
        .bind(connection.get("definition").cloned().unwrap_or(Value::Null))
        .bind(role_tokens(connection, "roles", &prepared.roles))
        .bind(prepared.restorer)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    }
    // The syncs of the tables (plan 8.3), through the connections of the
    // workspace by internal name. They come back off: the credentials are
    // not in the backup, and a copy should not start reading on its own.
    // A table that has one already keeps it.
    for synced in list(catalog, "syncs") {
        let Some(table) = prepared
            .tables
            .iter()
            .find(|t| t.old_id == number(synced, "tbl_id"))
        else {
            continue;
        };
        let def = synced.get("def").cloned().unwrap_or(Value::Null);
        let connection = def.get("connection").and_then(Value::as_str).unwrap_or("");
        sqlx::query(
            "INSERT INTO meta.sync (workspace_id, tbl_id, connection_id, def, enabled, created_by, updated_by) \
             SELECT $1, $2, c.id, $4, false, $5, $5 FROM meta.connection c \
             WHERE c.workspace_id = $1 AND c.internal_name = $3 \
             ON CONFLICT (tbl_id) DO NOTHING",
        )
        .bind(prepared.workspace)
        .bind(table.new_id)
        .bind(connection)
        .bind(&def)
        .bind(prepared.restorer)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    }
    // The automations of the tables (plan 6.1) with their versions. They
    // name fields and tables by internal name, which a restore keeps.
    for table in &prepared.tables {
        for automation in list(catalog, "automations")
            .iter()
            .filter(|a| number(a, "tbl_id") == table.old_id)
        {
            // Over an app: one of that name that differs gets the bundle's
            // definition as its next version; its history stays.
            if prepared.over {
                let run_as = match text(automation, "run_as") {
                    "automation" => "automation",
                    _ => "writer",
                };
                let kind = match text(automation, "kind") {
                    "schedule" => "schedule",
                    _ => "record",
                };
                let def = as_here(automation.get("def"));
                let found: Option<(i64, bool)> = sqlx::query_as(
                    "SELECT id, (name = $3 AND enabled = $4 AND run_as = $5 AND def = $6 AND kind = $7) \
                     FROM meta.automation WHERE tbl_id = $1 AND internal_name = $2",
                )
                .bind(table.new_id)
                .bind(text(automation, "internal_name"))
                .bind(text(automation, "name"))
                .bind(automation.get("enabled").and_then(Value::as_bool).unwrap_or(true))
                .bind(run_as)
                .bind(&def)
                .bind(kind)
                .fetch_optional(&mut *tx)
                .await
                .map_err(internal)?;
                match found {
                    Some((_, true)) => continue,
                    Some((id, false)) => {
                        sqlx::query(
                            "WITH changed AS (UPDATE meta.automation SET name = $3, enabled = $4, run_as = $5, def = $6, \
                                                     kind = $7, version = version + 1, updated_by = $8 \
                                              WHERE id = $1 RETURNING version) \
                             INSERT INTO meta.automation_version (automation_id, workspace_id, version, name, run_as, def, saved_by) \
                             SELECT $1, $2, version, $3, $5, $6, $8 FROM changed",
                        )
                        .bind(id)
                        .bind(prepared.workspace)
                        .bind(text(automation, "name"))
                        .bind(automation.get("enabled").and_then(Value::as_bool).unwrap_or(true))
                        .bind(run_as)
                        .bind(&def)
                        .bind(kind)
                        .bind(prepared.restorer)
                        .execute(&mut *tx)
                        .await
                        .map_err(internal)?;
                        continue;
                    }
                    None => {}
                }
            }
            let id: i64 = sqlx::query_scalar(
                "INSERT INTO meta.automation (workspace_id, tbl_id, name, internal_name, position, enabled, run_as, def, version, updated_by, kind) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) \
                 ON CONFLICT (tbl_id, internal_name) DO UPDATE \
                 SET name = EXCLUDED.name, position = EXCLUDED.position, enabled = EXCLUDED.enabled, \
                     run_as = EXCLUDED.run_as, def = EXCLUDED.def, version = EXCLUDED.version, kind = EXCLUDED.kind \
                 RETURNING id",
            )
            .bind(prepared.workspace)
            .bind(table.new_id)
            .bind(text(automation, "name"))
            .bind(text(automation, "internal_name"))
            .bind(number(automation, "position") as i32)
            .bind(automation.get("enabled").and_then(Value::as_bool).unwrap_or(true))
            .bind(match text(automation, "run_as") {
                "automation" => "automation",
                _ => "writer",
            })
            .bind(as_here(automation.get("def")))
            .bind((number(automation, "version") as i32).max(1))
            .bind(user(automation, "updated_by"))
            // A scheduled automation (plan 6.4a) gets its schedule by the trigger of migration 26.
            .bind(match text(automation, "kind") {
                "schedule" => "schedule",
                _ => "record",
            })
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
            let old = number(automation, "id");
            for version in list(catalog, "automation_versions")
                .iter()
                .filter(|v| number(v, "automation_id") == old)
            {
                sqlx::query(
                    "INSERT INTO meta.automation_version (automation_id, workspace_id, version, name, run_as, def, saved_by, saved_at) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, coalesce($8::timestamptz, now())) \
                     ON CONFLICT (automation_id, version) DO NOTHING",
                )
                .bind(id)
                .bind(prepared.workspace)
                .bind((number(version, "version") as i32).max(1))
                .bind(text(version, "name"))
                .bind(text(version, "run_as"))
                .bind(as_here(version.get("def")))
                .bind(user(version, "saved_by"))
                .bind(version.get("saved_at").and_then(Value::as_str))
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
            }
        }
    }
    // The pages of the apps (plan 5.4), by the internal name of their app,
    // and their components, each after the one that holds it. Their
    // settings name tables, views and fields by internal name and are
    // taken as they are.
    for page in list(catalog, "pages") {
        let Some(app) = list(catalog, "apps")
            .iter()
            .find(|a| number(a, "id") == number(page, "app_id"))
        else {
            continue;
        };
        // Custom roles by their name here, as everywhere.
        let roles: Option<Vec<String>> = role_tokens(page, "roles", &prepared.roles);
        // Over an app, a page of that name is the bundle's afterwards,
        // with its components.
        let mut id: Option<i64> = None;
        if prepared.over {
            id = sqlx::query_scalar(
                "UPDATE meta.page p SET name = $3, position = $5, hidden = $6, roles = $7::meta.role_token[], updated_by = $8 \
                 FROM meta.app a WHERE a.id = p.app_id AND p.workspace_id = $1 AND a.internal_name = $2 \
                   AND p.internal_name = $4 RETURNING p.id",
            )
            .bind(prepared.workspace)
            .bind(text(app, "internal_name"))
            .bind(text(page, "name"))
            .bind(text(page, "internal_name"))
            .bind(number(page, "position") as i32)
            .bind(flag(page, "hidden"))
            .bind(&roles)
            .bind(prepared.restorer)
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?;
            if let Some(id) = id {
                sqlx::query("DELETE FROM meta.component WHERE page_id = $1")
                    .bind(id)
                    .execute(&mut *tx)
                    .await
                    .map_err(internal)?;
            }
        }
        if id.is_none() {
            id = sqlx::query_scalar(
            "INSERT INTO meta.page (workspace_id, app_id, name, internal_name, position, hidden, roles, updated_by) \
             SELECT $1, a.id, $3, $4, $5, $6, $7::meta.role_token[], $8 FROM meta.app a \
             WHERE a.workspace_id = $1 AND a.internal_name = $2 RETURNING id",
        )
        .bind(prepared.workspace)
        .bind(text(app, "internal_name"))
        .bind(text(page, "name"))
        .bind(text(page, "internal_name"))
        .bind(number(page, "position") as i32)
        .bind(flag(page, "hidden"))
        .bind(roles)
        .bind(user(page, "updated_by"))
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        }
        let Some(id) = id else {
            continue;
        };
        let old = number(page, "id");
        let mut left: Vec<&Value> = list(catalog, "components")
            .iter()
            .filter(|c| number(c, "page_id") == old)
            .collect();
        // Old id → new id; a component whose holder is not there is left out.
        let mut made: Vec<(i64, i64)> = Vec::new();
        loop {
            let (ready, rest): (Vec<&Value>, Vec<&Value>) = left.into_iter().partition(|c| {
                let parent = c.get("parent_id").and_then(Value::as_i64);
                parent.is_none_or(|p| made.iter().any(|(from, _)| *from == p))
            });
            if ready.is_empty() {
                break;
            }
            for component in ready {
                let parent = component
                    .get("parent_id")
                    .and_then(Value::as_i64)
                    .and_then(|p| made.iter().find(|(from, _)| *from == p).map(|(_, to)| *to));
                let new: i64 = sqlx::query_scalar(
                    "INSERT INTO meta.component (workspace_id, page_id, parent_id, slot, position, width, kind, def, updated_by) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING id",
                )
                .bind(prepared.workspace)
                .bind(id)
                .bind(parent)
                .bind(number(component, "slot") as i32)
                .bind(number(component, "position") as i32)
                .bind((number(component, "width") as i32).clamp(1, 12))
                .bind(text(component, "kind"))
                .bind(as_here(component.get("def")))
                .bind(user(component, "updated_by"))
                .fetch_one(&mut *tx)
                .await
                .map_err(internal)?;
                made.push((number(component, "id"), new));
            }
            left = rest;
        }
    }
    // Every cache reads the workspace anew.
    sqlx::query("UPDATE meta.workspace SET structure_rev = structure_rev + 1 WHERE id = $1")
        .bind(prepared.workspace)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    sqlx::query("SELECT pg_notify('no50kyear_catalog', $1::text)")
        .bind(prepared.workspace)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;

    // With the rows in place: what a field demands of them. A field whose
    // rows do not meet it stays as it is, and the restore says so.
    for field in list(catalog, "fields")
        .iter()
        .filter(|f| text(f, "state") == "active")
    {
        let Some(table) = prepared
            .tables
            .iter()
            .find(|t| t.old_id == number(field, "tbl_id"))
        else {
            continue;
        };
        let Some(ty) = FieldType::parse(text(field, "type")) else {
            continue;
        };
        let default = field.get("default_value").filter(|d| !d.is_null());
        let settings: Option<FieldSettings> = field
            .get("settings")
            .map(|s| renumbered(s, &prepared.options, &prepared.users))
            .and_then(|s| no50kyear_core::document::decode(&s).ok());
        let no_overlap = settings.as_ref().is_some_and(|s| s.no_overlap.is_some());
        let needs = flag(field, "required")
            || flag(field, "unique_values")
            || no_overlap
            || (ty.has_options() && default.is_some());
        if !needs || ty == FieldType::LinkMany {
            continue;
        }
        let table_name: String =
            sqlx::query_scalar("SELECT internal_name::text FROM meta.tbl WHERE id = $1")
                .bind(table.new_id)
                .fetch_one(&mut *batch.conn())
                .await
                .map_err(internal)?;
        let name = text(field, "internal_name");
        // The options as they are now, so that the change keeps them; a
        // default that names options, by their new numbers.
        // id, label, colour, archived, icon.
        type OptionRow = (i32, String, Option<String>, bool, Option<String>);
        let now: Vec<OptionRow> = sqlx::query_as(
            "SELECT o.id, o.label, o.color, o.archived, o.icon FROM meta.choice_option o JOIN meta.field f ON f.id = o.field_id \
             WHERE f.tbl_id = $1 AND f.internal_name = $2 ORDER BY o.position, o.id",
        )
        .bind(table.new_id)
        .bind(name)
        .fetch_all(&mut *batch.conn())
        .await
        .map_err(internal)?;
        let option = |old: &Value| -> Option<Value> {
            let old = old.as_i64()? as i32;
            prepared
                .options
                .iter()
                .find(|(o, _)| *o == old)
                .map(|(_, new)| Value::from(*new))
        };
        let default = match (ty.has_options(), default) {
            (true, Some(Value::Array(ids))) => {
                Some(Value::Array(ids.iter().filter_map(option).collect()))
            }
            (true, Some(id)) => option(id),
            (false, other) => other.cloned(),
            _ => None,
        };
        let input = FieldInput {
            internal_name: name.to_string(),
            required: flag(field, "required"),
            unique: flag(field, "unique_values"),
            indexed: flag(field, "indexed"),
            searchable: flag(field, "searchable"),
            default,
            options: ty.has_options().then(|| {
                now.iter()
                    .map(|(id, label, color, archived, icon)| OptionInput {
                        id: Some(*id),
                        label: label.clone(),
                        translations: Vec::new(),
                        color: color.clone(),
                        archived: *archived,
                        icon: icon.clone(),
                    })
                    .collect()
            }),
            link: (ty == FieldType::LinkOne).then(|| LinkInput {
                on_delete: list(catalog, "relations")
                    .iter()
                    .find(|r| number(r, "id") == number(field, "relation_id"))
                    .and_then(|r| OnDelete::parse(text(r, "on_delete")))
                    .unwrap_or(OnDelete::Restrict),
                ..LinkInput::to("")
            }),
            roles: None,
            settings: if no_overlap { settings } else { None },
            ..FieldInput::new(text(field, "name"), ty)
        };
        apply(
            batch,
            Change::UpdateField {
                table: table_name,
                field: name.to_string(),
                input,
            },
        )
        .await?;
    }

    // What was in the trash goes there again, as of the day it went: fields
    // first (a link once, for both its sides), then tables.
    let mut gone: Vec<i64> = Vec::new();
    for field in list(catalog, "fields")
        .iter()
        .filter(|f| text(f, "state") == "trash")
    {
        let Some(table) = prepared
            .tables
            .iter()
            .find(|t| t.old_id == number(field, "tbl_id"))
        else {
            continue;
        };
        let relation = field.get("relation_id").and_then(Value::as_i64);
        if relation.is_some_and(|r| gone.contains(&r)) {
            continue;
        }
        gone.extend(relation);
        let name = text(field, "internal_name");
        let found: Option<String> = sqlx::query_scalar(
            "SELECT t.internal_name::text FROM meta.tbl t JOIN meta.field f ON f.tbl_id = t.id \
             WHERE t.id = $1 AND f.internal_name = $2 AND f.state = 'active'",
        )
        .bind(table.new_id)
        .bind(name)
        .fetch_optional(&mut *batch.conn())
        .await
        .map_err(internal)?;
        let Some(table_name) = found else { continue };
        apply(
            batch,
            Change::TrashField {
                table: table_name,
                field: name.to_string(),
            },
        )
        .await?;
    }
    for table in list(catalog, "tables")
        .iter()
        .filter(|t| text(t, "state") == "trash")
    {
        if !prepared
            .tables
            .iter()
            .any(|t| t.old_id == number(table, "id"))
        {
            continue;
        }
        apply(
            batch,
            Change::TrashTable {
                table: text(table, "internal_name").to_string(),
            },
        )
        .await?;
    }
    for (kind, sql) in [
        (
            "fields",
            "UPDATE meta.field f SET trashed_at = $3::timestamptz WHERE f.tbl_id = $1 AND f.internal_name = $2 AND f.state = 'trash'",
        ),
        (
            "tables",
            "UPDATE meta.tbl t SET trashed_at = $3::timestamptz WHERE t.id = $1 AND $2 <> '' AND t.state = 'trash'",
        ),
    ] {
        for row in list(catalog, kind)
            .iter()
            .filter(|r| text(r, "state") == "trash")
        {
            let old = if kind == "fields" {
                number(row, "tbl_id")
            } else {
                number(row, "id")
            };
            let (Some(table), Some(at)) = (
                prepared.tables.iter().find(|t| t.old_id == old),
                row.get("trashed_at").and_then(Value::as_str),
            ) else {
                continue;
            };
            sqlx::query(sql)
                .bind(table.new_id)
                .bind(text(row, "internal_name"))
                .bind(at)
                .execute(&mut *batch.conn())
                .await
                .map_err(internal)?;
        }
    }
    Ok(Loaded {
        workspace: prepared.workspace,
        tables: prepared.tables.len(),
        records,
        history,
    })
}

/// Whether the settings of a table in an archive are what this program
/// reads: anything else is left out rather than make the catalog
/// unreadable.
fn readable_table_settings(settings: &Value) -> bool {
    no50kyear_core::document::decode::<no50kyear_core::catalog::TableSettings>(settings).is_ok()
}
