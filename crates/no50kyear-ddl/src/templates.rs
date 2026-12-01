// SPDX-License-Identifier: MIT OR Apache-2.0

//! The templates of an organization (plan 7.5, PROGRESS Q148): the bundle
//! of an app (`backup::Scope::App`), kept in `meta.template` (migration 35)
//! for the administrators of the organization's workspaces to install.
//!
//! Every function is called for a workspace and asks first whether the
//! caller administers it (`structure::for_apps`); the templates are those
//! of its organization. The app role has no privilege on the table.
//! Whoever published a template, and the administrators of the
//! organization, remove it.

use no50kyear_auth::Principal;
use no50kyear_catalog::Db;
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use sqlx::Row;

use crate::structure::{self, Actor, Tx};

/// The largest bundle kept as a template, in bytes.
pub const TEMPLATE_MAX: usize = 50 * 1024 * 1024;

fn internal(e: sqlx::Error) -> Error {
    Error::internal(e)
}

fn not_found() -> Error {
    Error::new(ErrorKind::NotFound, "template.not_found")
}

/// A template as the gallery shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub app_name: String,
    pub with_data: bool,
    pub size_bytes: i64,
    /// Who published it, by name; nobody if they are gone.
    pub made_by: Option<String>,
    /// Whether the caller may remove it.
    pub removable: bool,
}

/// What is asked to publish an app.
#[derive(Debug, Clone, Default)]
pub struct NewTemplate {
    pub name: String,
    pub description: String,
    pub app_name: String,
    pub with_data: bool,
}

/// The caller as an administrator of the workspace: the transaction, who
/// they are, the organization, and whether they administer it.
async fn administering(
    db: &Db,
    who: &Principal,
    workspace: i64,
) -> Result<(Tx, Actor, i64, bool), Error> {
    let (mut tx, actor) = structure::begin(db, who).await?;
    let found = structure::for_apps(&mut tx, &actor, workspace).await?;
    let organization = found.organization_id;
    let manages = structure::manages_organization(&mut tx, &actor, organization).await?;
    Ok((tx, actor, organization, manages))
}

/// Keeps the bundle of an app (made by the caller, `no50kyear-files`) as a
/// template of the workspace's organization. Returns its number.
pub async fn publish(
    db: &Db,
    who: &Principal,
    workspace: i64,
    given: NewTemplate,
    bundle: &[u8],
) -> Result<i64, Error> {
    let name = given.name.trim();
    let mut problems = Vec::new();
    if name.is_empty() || name.chars().count() > 200 {
        problems.push(FieldError::new("name", "template.name_needed"));
    }
    if given.description.chars().count() > 2000 {
        problems.push(FieldError::new(
            "description",
            "template.description_too_long",
        ));
    }
    if !problems.is_empty() {
        return Err(Error::not_valid(problems));
    }
    if bundle.len() > TEMPLATE_MAX {
        return Err(Error::new(ErrorKind::TooLarge, "template.too_large")
            .param("max", TEMPLATE_MAX / (1024 * 1024)));
    }
    let (mut tx, actor, organization, _) = administering(db, who, workspace).await?;
    let made: Option<i64> = sqlx::query_scalar(
        "INSERT INTO meta.template (organization_id, name, description, app_name, with_data, content, size_bytes, made_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) ON CONFLICT DO NOTHING RETURNING id",
    )
    .bind(organization)
    .bind(name)
    .bind(given.description.trim())
    .bind(&given.app_name)
    .bind(given.with_data)
    .bind(bundle)
    .bind(bundle.len() as i64)
    .bind(actor.user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let Some(id) = made else {
        return Err(Error::not_valid(vec![FieldError::new(
            "name",
            "template.name_taken",
        )]));
    };
    structure::audit(
        &mut tx,
        &actor,
        Some(organization),
        Some(workspace),
        "template.published",
        serde_json::json!({ "template": id, "name": name, "data": given.with_data }),
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(id)
}

/// The templates of the workspace's organization, by name.
pub async fn list(db: &Db, who: &Principal, workspace: i64) -> Result<Vec<Template>, Error> {
    let (mut tx, actor, organization, manages) = administering(db, who, workspace).await?;
    let rows = sqlx::query(
        "SELECT t.id, t.name, t.description, t.app_name, t.with_data, t.size_bytes, t.made_by, u.display_name \
         FROM meta.template t LEFT JOIN meta.usr u ON u.id = t.made_by \
         WHERE t.organization_id = $1 ORDER BY lower(t.name), t.id",
    )
    .bind(organization)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.rollback().await.map_err(internal)?;
    Ok(rows
        .iter()
        .map(|r| {
            let made_by: Option<uuid::Uuid> = r.get("made_by");
            Template {
                id: r.get("id"),
                name: r.get("name"),
                description: r.get("description"),
                app_name: r.get("app_name"),
                with_data: r.get("with_data"),
                size_bytes: r.get("size_bytes"),
                made_by: r.get("display_name"),
                removable: manages || made_by == Some(actor.user_id),
            }
        })
        .collect())
}

/// The bundle of a template of the workspace's organization.
pub async fn content(db: &Db, who: &Principal, workspace: i64, id: i64) -> Result<Vec<u8>, Error> {
    let (mut tx, _, organization, _) = administering(db, who, workspace).await?;
    let found: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT content FROM meta.template WHERE id = $1 AND organization_id = $2",
    )
    .bind(id)
    .bind(organization)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    tx.rollback().await.map_err(internal)?;
    found.ok_or_else(not_found)
}

/// Removes a template: for whoever published it and the administrators of
/// the organization.
pub async fn remove(db: &Db, who: &Principal, workspace: i64, id: i64) -> Result<(), Error> {
    let (mut tx, actor, organization, manages) = administering(db, who, workspace).await?;
    let made_by: Option<Option<uuid::Uuid>> = sqlx::query_scalar(
        "SELECT made_by FROM meta.template WHERE id = $1 AND organization_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(organization)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let Some(made_by) = made_by else {
        return Err(not_found());
    };
    if !manages && made_by != Some(actor.user_id) {
        return Err(structure::forbidden());
    }
    sqlx::query("DELETE FROM meta.template WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    structure::audit(
        &mut tx,
        &actor,
        Some(organization),
        Some(workspace),
        "template.removed",
        serde_json::json!({ "template": id }),
    )
    .await?;
    tx.commit().await.map_err(internal)
}
