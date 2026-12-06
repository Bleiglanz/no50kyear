// SPDX-License-Identifier: MIT OR Apache-2.0

//! Organizations, workspaces and apps.
//!
//! Who may do what:
//!
//! | | instance admin | organization admin | workspace admin | editor, viewer |
//! |---|---|---|---|---|
//! | create, delete organization | yes | | | |
//! | rename organization | yes | yes | | |
//! | create, archive, restore, delete workspace | yes | yes | | |
//! | join a workspace as its administrator | yes | yes | | |
//! | workspace settings | yes | yes | yes | |
//! | create, change, delete app | | | yes | |
//!
//! What is inside a workspace is for its members. An administrator of the
//! organization or the instance sees inside by joining it as an
//! administrator ([`join_workspace`]); before that they manage the workspace
//! as a whole and get `not_found` for its apps. A workspace is archived
//! before it can be deleted.
//!
//! Someone who may not even see the object gets `not_found`, someone who sees
//! it and may not change it `structure.forbidden` (ADR 7 §6).

use no50kyear_auth::Principal;
use no50kyear_catalog::Db;
use no50kyear_catalog::cache::announce_change;
use no50kyear_core::catalog::{
    BaseRole, COLORS, WorkspaceSettings, internal_name_from, is_icon, is_internal_name,
};
use no50kyear_core::document;
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use serde_json::{Value, json};
use sqlx::{PgConnection, Postgres, Row, Transaction};
use uuid::Uuid;

pub(crate) type Tx = Transaction<'static, Postgres>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Organization {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    pub id: i64,
    pub organization_id: i64,
    pub name: String,
    pub internal_name: String,
    pub settings: WorkspaceSettings,
    /// Archived: closed to its members, kept until it is restored or deleted.
    pub archived: bool,
}

/// An organization as its administrators see it.
#[derive(Debug, Clone)]
pub struct OrganizationDetail {
    pub organization: Organization,
    pub workspaces: Vec<Workspace>,
    /// Only instance administrators delete organizations.
    pub may_delete: bool,
}

/// The branding of an organization (plan 7.8, migration 36): colours as
/// `#rrggbb`, and the version of its logo if it has one (the picture is
/// `/o/{org}/logo?v=<version>`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Branding {
    pub nav: Option<String>,
    pub background: Option<String>,
    pub logo: Option<String>,
}

impl Branding {
    /// As kept in `meta.organization.branding`; what is not a colour is left out.
    pub fn from_value(v: &Value) -> Branding {
        let colour = |name: &str| {
            v.get(name)
                .and_then(Value::as_str)
                .filter(|c| Branding::colour_ok(c))
                .map(str::to_string)
        };
        Branding {
            nav: colour("nav"),
            background: colour("background"),
            logo: v
                .get("logo")
                .and_then(Value::as_str)
                .filter(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_hexdigit()))
                .map(str::to_string),
        }
    }

    pub fn to_value(&self) -> Value {
        let mut out = serde_json::Map::new();
        for (name, v) in [
            ("nav", &self.nav),
            ("background", &self.background),
            ("logo", &self.logo),
        ] {
            if let Some(v) = v {
                out.insert(name.to_string(), Value::String(v.clone()));
            }
        }
        Value::Object(out)
    }

    /// Whether a colour is one the branding takes: `#` and six hex digits.
    pub fn colour_ok(colour: &str) -> bool {
        colour.len() == 7
            && colour.starts_with('#')
            && colour[1..].chars().all(|c| c.is_ascii_hexdigit())
    }
}

/// The largest logo, in bytes.
pub const LOGO_MAX: usize = 200 * 1024;

/// A workspace with the organization it belongs to, as on the start page.
#[derive(Debug, Clone)]
pub struct Membership {
    pub workspace: Workspace,
    pub organization: Organization,
    /// How the organization's pages look.
    pub branding: Branding,
    pub role: BaseRole,
    /// The base role and the custom roles (`r<id>`), as rules name them.
    pub role_tokens: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct WorkspaceInput {
    pub name: String,
    /// Empty: made from the name.
    pub internal_name: String,
    pub main_locale: String,
    pub icon: Option<String>,
    pub color: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct AppInput {
    pub name: String,
    /// Empty: made from the name.
    pub internal_name: String,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub hidden: bool,
    /// Members who do not build see its pages only (release 1.2).
    pub nav_hidden: bool,
    /// The roles whose members see the app (administrators always do).
    /// None: every member. Role tokens as rules name them.
    pub access_roles: Option<Vec<String>>,
    /// (language, label) for the languages other than the workspace's main one.
    /// An empty label removes the translation.
    pub translations: Vec<(String, String)>,
}

// ---------------------------------------------------------------- the caller

pub(crate) struct Actor {
    pub(crate) user_id: Uuid,
    pub(crate) instance_admin: bool,
}

pub(crate) fn internal(e: sqlx::Error) -> Error {
    // 55P03: lock_not_available. Someone else changes the same structure.
    // 40P01: deadlock_detected. A change and a follow-up of an earlier one (an
    // index being built) waited for each other, and this one was sent away.
    // Both mean: nothing happened, try again.
    if let sqlx::Error::Database(db) = &e
        && matches!(db.code().as_deref(), Some("55P03" | "40P01"))
    {
        return Error::new(ErrorKind::Busy, "structure.busy");
    }
    Error::internal(e)
}

pub(crate) fn forbidden() -> Error {
    Error::new(ErrorKind::Forbidden, "structure.forbidden")
}

fn no_organization(id: i64) -> Error {
    Error::new(ErrorKind::NotFound, "organization.not_found").param("organization", id)
}

pub(crate) fn no_workspace(id: i64) -> Error {
    Error::new(ErrorKind::NotFound, "workspace.not_found").param("workspace", id)
}

pub(crate) fn no_app(name: &str) -> Error {
    Error::new(ErrorKind::NotFound, "app.not_found").param("app", name)
}

/// A transaction of the owner in which the session functions answer for the caller.
pub(crate) async fn begin(db: &Db, who: &Principal) -> Result<(Tx, Actor), Error> {
    let mut tx = db.owner().begin().await.map_err(internal)?;
    sqlx::query("SET LOCAL lock_timeout = '2s'")
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    who.bind(&mut tx).await?;
    let row = sqlx::query(
        "SELECT u.id, u.is_instance_admin FROM meta.usr u WHERE u.id = (SELECT meta.ctx_user())",
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    match row {
        Some(row) => Ok((
            tx,
            Actor {
                user_id: row.get("id"),
                instance_admin: row.get("is_instance_admin"),
            },
        )),
        None => Err(Error::new(ErrorKind::Unauthenticated, "auth.required")),
    }
}

pub(crate) async fn manages_organization(
    conn: &mut PgConnection,
    actor: &Actor,
    organization: i64,
) -> Result<bool, Error> {
    if actor.instance_admin {
        return Ok(true);
    }
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM meta.organization_member \
         WHERE organization_id = $1 AND user_id = $2 AND is_org_admin)",
    )
    .bind(organization)
    .bind(actor.user_id)
    .fetch_one(conn)
    .await
    .map_err(internal)
}

/// The caller's base role in a workspace, as the session functions see it.
async fn role_in(conn: &mut PgConnection, workspace: i64) -> Result<Option<BaseRole>, Error> {
    let tokens: Option<Vec<String>> = sqlx::query_scalar("SELECT meta.ctx_roles($1)")
        .bind(workspace)
        .fetch_one(conn)
        .await
        .map_err(internal)?;
    Ok(tokens.as_deref().and_then(BaseRole::among))
}

pub(crate) async fn audit(
    conn: &mut PgConnection,
    actor: &Actor,
    organization: Option<i64>,
    workspace: Option<i64>,
    action: &str,
    detail: Value,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO meta.audit_log (actor, organization_id, workspace_id, action, detail) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(actor.user_id)
    .bind(organization)
    .bind(workspace)
    .bind(action)
    .bind(detail)
    .execute(conn)
    .await
    .map_err(internal)?;
    Ok(())
}

// ---------------------------------------------------------------- input

pub(crate) fn checked_name(name: &str, fields: &mut Vec<FieldError>) -> String {
    let name = name.trim().to_string();
    if name.is_empty() || name.chars().count() > 200 || name.chars().any(char::is_control) {
        fields.push(FieldError::new("name", "structure.name_not_valid"));
    }
    name
}

/// The internal name as given, or None if it is to be made from the name.
pub(crate) fn checked_internal_name(given: &str, fields: &mut Vec<FieldError>) -> Option<String> {
    let given = given.trim();
    if given.is_empty() {
        return None;
    }
    if !is_internal_name(given) {
        fields.push(FieldError::new(
            "internal_name",
            "structure.internal_name_not_valid",
        ));
    }
    Some(given.to_string())
}

fn checked_look(
    icon: &Option<String>,
    color: &Option<String>,
    fields: &mut Vec<FieldError>,
) -> (Option<String>, Option<String>) {
    let clean = |v: &Option<String>| {
        v.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
    };
    let (icon, color) = (clean(icon), clean(color));
    if icon.as_deref().is_some_and(|i| !is_icon(i)) {
        fields.push(FieldError::new("icon", "structure.icon_not_valid"));
    }
    if color.as_deref().is_some_and(|c| !COLORS.contains(&c)) {
        fields.push(FieldError::new("color", "structure.color_not_valid"));
    }
    (icon, color)
}

fn is_locale(s: &str) -> bool {
    matches!(s, "de" | "en")
}

pub(crate) fn done(fields: Vec<FieldError>) -> Result<(), Error> {
    if fields.is_empty() {
        Ok(())
    } else {
        Err(Error::not_valid(fields))
    }
}

/// A list of role tokens as a change gives it, checked: each is a base
/// role or a custom role of the workspace's organization. In order, none twice.
pub(crate) async fn checked_roles(
    conn: &mut PgConnection,
    workspace: i64,
    roles: Option<&[String]>,
) -> Result<Option<Vec<String>>, Error> {
    let Some(roles) = roles else { return Ok(None) };
    let not_valid = || Error::not_valid(vec![FieldError::new("roles", "rule.role_not_valid")]);
    if roles
        .iter()
        .any(|r| !no50kyear_core::catalog::is_role_token(r))
    {
        return Err(not_valid());
    }
    let mut roles = roles.to_vec();
    roles.sort();
    roles.dedup();
    let custom: Vec<i64> = roles
        .iter()
        .filter_map(|r| r.strip_prefix('r')?.parse().ok())
        .collect();
    let known: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM meta.role r JOIN meta.workspace w ON w.organization_id = r.organization_id \
         WHERE w.id = $1 AND r.id = ANY ($2)",
    )
    .bind(workspace)
    .bind(&custom)
    .fetch_one(conn)
    .await
    .map_err(internal)?;
    if known as usize != custom.len() {
        return Err(not_valid());
    }
    Ok(Some(roles))
}

pub(crate) fn taken() -> Error {
    Error::not_valid(vec![FieldError::new(
        "internal_name",
        "structure.internal_name_taken",
    )])
}

/// A free internal name: the given one (refused if taken), or one made from
/// the label, with `_2`, `_3`, … added until it is free. `exists_sql` takes
/// the scope as `$1` and the name as `$2`.
pub(crate) async fn free_name(
    conn: &mut PgConnection,
    exists_sql: &str,
    scope: i64,
    given: Option<String>,
    label: &str,
    fallback: &str,
) -> Result<String, Error> {
    let derived = given.is_none();
    let base = given.unwrap_or_else(|| internal_name_from(label, fallback));
    let mut name = base.clone();
    for n in 2..1000 {
        let exists: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(exists_sql.to_string()))
            .bind(scope)
            .bind(&name)
            .fetch_one(&mut *conn)
            .await
            .map_err(internal)?;
        if !exists {
            return Ok(name);
        }
        if !derived {
            return Err(taken());
        }
        let suffix = format!("_{n}");
        name = format!("{}{suffix}", &base[..base.len().min(63 - suffix.len())]);
    }
    Err(taken())
}

fn workspace_from(row: &sqlx::postgres::PgRow) -> Result<Workspace, Error> {
    let settings: Value = row.get("settings");
    Ok(Workspace {
        id: row.get("id"),
        organization_id: row.get("organization_id"),
        name: row.get("name"),
        internal_name: row.get("internal_name"),
        settings: document::decode(&settings).map_err(Error::internal)?,
        archived: row.get::<String, _>("state") == "archived",
    })
}

const WORKSPACE_COLUMNS: &str =
    "w.id, w.organization_id, w.name, w.internal_name::text, w.settings, w.state";

// ---------------------------------------------------------------- reading

/// The caller's workspaces with their organizations, as the request
/// transaction (`conn`, role `no50kyear_app`) sees them: row-level security
/// decides what is in the list.
pub async fn memberships(conn: &mut PgConnection) -> Result<Vec<Membership>, Error> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        // The roles of all workspaces in one call (migration 43), not
        // `ctx_roles` per row: that was 25 ms for 500 workspaces.
        "SELECT {WORKSPACE_COLUMNS}, o.name AS organization_name, o.branding, r.roles \
         FROM meta.workspace w JOIN meta.organization o ON o.id = w.organization_id \
         LEFT JOIN meta.ctx_memberships() r ON r.workspace_id = w.id \
         WHERE w.state = 'active' ORDER BY lower(o.name), o.id, lower(w.name), w.id"
    )))
    .fetch_all(conn)
    .await
    .map_err(internal)?;
    let mut found = Vec::new();
    for row in &rows {
        let roles: Option<Vec<String>> = row.get("roles");
        let role_tokens = roles.unwrap_or_default();
        let Some(role) = BaseRole::among(&role_tokens) else {
            continue;
        };
        let workspace = workspace_from(row)?;
        let branding: Value = row.get("branding");
        found.push(Membership {
            branding: Branding::from_value(&branding),
            organization: Organization {
                id: workspace.organization_id,
                name: row.get("organization_name"),
            },
            workspace,
            role,
            role_tokens,
        });
    }
    Ok(found)
}

/// One of the caller's workspaces, through the request transaction.
/// `workspace.not_found` if the caller is not a member.
pub async fn membership(conn: &mut PgConnection, workspace: i64) -> Result<Membership, Error> {
    memberships(conn)
        .await?
        .into_iter()
        .find(|m| m.workspace.id == workspace)
        .ok_or_else(|| no_workspace(workspace))
}

/// The organizations the caller administers: all of them for an instance
/// administrator.
pub async fn organizations(db: &Db, who: &Principal) -> Result<Vec<Organization>, Error> {
    let (mut tx, actor) = begin(db, who).await?;
    let rows = sqlx::query(
        "SELECT o.id, o.name FROM meta.organization o \
         WHERE $1 OR EXISTS (SELECT FROM meta.organization_member m \
                             WHERE m.organization_id = o.id AND m.user_id = $2 AND m.is_org_admin) \
         ORDER BY lower(o.name), o.id",
    )
    .bind(actor.instance_admin)
    .bind(actor.user_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    Ok(rows
        .iter()
        .map(|r| Organization {
            id: r.get("id"),
            name: r.get("name"),
        })
        .collect())
}

async fn organization_for_admin(
    tx: &mut Tx,
    actor: &Actor,
    organization: i64,
    lock: bool,
) -> Result<Organization, Error> {
    // Not an administrator of it: as if it did not exist.
    if !manages_organization(tx, actor, organization).await? {
        return Err(no_organization(organization));
    }
    // NO KEY UPDATE: serialises the changes of an organization (and the
    // workspaces made in it) without waiting for the foreign keys that point
    // at it — a restore or sample install holds one of those until it
    // commits, and FOR UPDATE waited for it (PROGRESS Q158 a).
    let sql = format!(
        "SELECT id, name FROM meta.organization WHERE id = $1{}",
        if lock { " FOR NO KEY UPDATE" } else { "" }
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(organization)
        .fetch_optional(&mut **tx)
        .await
        .map_err(internal)?
        .ok_or_else(|| no_organization(organization))?;
    Ok(Organization {
        id: row.get("id"),
        name: row.get("name"),
    })
}

/// An organization with all its workspaces, for its administrators.
pub async fn organization(db: &Db, who: &Principal, id: i64) -> Result<OrganizationDetail, Error> {
    let (mut tx, actor) = begin(db, who).await?;
    let organization = organization_for_admin(&mut tx, &actor, id, false).await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {WORKSPACE_COLUMNS} FROM meta.workspace w WHERE w.organization_id = $1 ORDER BY lower(w.name), w.id"
    )))
    .bind(id)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    Ok(OrganizationDetail {
        organization,
        workspaces: rows.iter().map(workspace_from).collect::<Result<_, _>>()?,
        may_delete: actor.instance_admin,
    })
}

// ---------------------------------------------------------------- organizations

/// Creates an organization and makes the caller its administrator.
/// Instance administrators only.
pub async fn create_organization(
    db: &Db,
    who: &Principal,
    name: &str,
) -> Result<Organization, Error> {
    let (mut tx, actor) = begin(db, who).await?;
    if !actor.instance_admin {
        return Err(forbidden());
    }
    let mut fields = Vec::new();
    let name = checked_name(name, &mut fields);
    done(fields)?;
    let id: i64 =
        sqlx::query_scalar("INSERT INTO meta.organization (name) VALUES ($1) RETURNING id")
            .bind(&name)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
    sqlx::query("INSERT INTO meta.organization_member (organization_id, user_id, is_org_admin) VALUES ($1, $2, true)")
        .bind(id)
        .bind(actor.user_id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    audit(
        &mut tx,
        &actor,
        Some(id),
        None,
        "organization.created",
        json!({ "name": name }),
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(Organization { id, name })
}

pub async fn rename_organization(
    db: &Db,
    who: &Principal,
    id: i64,
    name: &str,
) -> Result<Organization, Error> {
    let (mut tx, actor) = begin(db, who).await?;
    let before = organization_for_admin(&mut tx, &actor, id, true).await?;
    let mut fields = Vec::new();
    let name = checked_name(name, &mut fields);
    done(fields)?;
    sqlx::query("UPDATE meta.organization SET name = $2 WHERE id = $1")
        .bind(id)
        .bind(&name)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    audit(
        &mut tx,
        &actor,
        Some(id),
        None,
        "organization.renamed",
        json!({ "from": before.name, "to": name }),
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(Organization { id, name })
}

/// The branding of an organization, for its administrators.
pub async fn branding(db: &Db, who: &Principal, id: i64) -> Result<Branding, Error> {
    let (mut tx, actor) = begin(db, who).await?;
    organization_for_admin(&mut tx, &actor, id, false).await?;
    let found: Value = sqlx::query_scalar("SELECT branding FROM meta.organization WHERE id = $1")
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    Ok(Branding::from_value(&found))
}

/// What becomes of the logo when the branding is saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Logo {
    Keep,
    Remove,
    /// A PNG, JPEG or WebP picture of at most [`LOGO_MAX`] bytes.
    Set(Vec<u8>),
}

/// What kind of picture the bytes are, if they are one a logo may be.
fn picture_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// Sets the colours and the logo of an organization (plan 7.8), for its
/// administrators. A colour is `#rrggbb` or none; a logo a PNG, JPEG or
/// WebP picture of at most 200 KB — no SVG, which can carry a script.
pub async fn set_branding(
    db: &Db,
    who: &Principal,
    id: i64,
    nav: Option<&str>,
    background: Option<&str>,
    logo: Logo,
) -> Result<Branding, Error> {
    let (mut tx, actor) = begin(db, who).await?;
    organization_for_admin(&mut tx, &actor, id, true).await?;
    let mut fields = Vec::new();
    let colour = |c: Option<&str>, name: &str, fields: &mut Vec<FieldError>| -> Option<String> {
        let c = c.map(str::trim).filter(|c| !c.is_empty())?;
        if Branding::colour_ok(c) {
            Some(c.to_ascii_lowercase())
        } else {
            fields.push(FieldError::new(name, "organization.colour_not_valid"));
            None
        }
    };
    let nav = colour(nav, "nav", &mut fields);
    let background = colour(background, "background", &mut fields);
    let before: Value = sqlx::query_scalar("SELECT branding FROM meta.organization WHERE id = $1")
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    let before = Branding::from_value(&before);
    let mut picture = None;
    let version = match &logo {
        Logo::Keep => before.logo.clone(),
        Logo::Remove => None,
        Logo::Set(bytes) => match picture_type(bytes) {
            Some(kind) if bytes.len() <= LOGO_MAX => {
                picture = Some((bytes.clone(), kind));
                let digest = <sha2::Sha256 as sha2::Digest>::digest(bytes);
                Some(digest.iter().take(6).map(|b| format!("{b:02x}")).collect())
            }
            _ => {
                fields.push(FieldError::new("logo", "organization.logo_not_valid"));
                None
            }
        },
    };
    done(fields)?;
    let branding = Branding {
        nav,
        background,
        logo: version,
    };
    sqlx::query("UPDATE meta.organization SET branding = $2 WHERE id = $1")
        .bind(id)
        .bind(branding.to_value())
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    match (&logo, picture) {
        (Logo::Set(_), Some((bytes, kind))) => {
            sqlx::query("UPDATE meta.organization SET logo = $2, logo_type = $3 WHERE id = $1")
                .bind(id)
                .bind(bytes)
                .bind(kind)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
        }
        (Logo::Remove, _) => {
            sqlx::query("UPDATE meta.organization SET logo = NULL, logo_type = NULL WHERE id = $1")
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
        }
        _ => {}
    }
    audit(
        &mut tx,
        &actor,
        Some(id),
        None,
        "organization.branded",
        json!({ "nav": branding.nav, "background": branding.background, "logo": branding.logo }),
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(branding)
}

/// The logo of an organization and its type, for whoever is a member of
/// one of its workspaces or administers it.
pub async fn logo(db: &Db, who: &Principal, id: i64) -> Result<(Vec<u8>, String), Error> {
    let (mut tx, actor) = begin(db, who).await?;
    let found: Option<(Option<Vec<u8>>, Option<String>)> = sqlx::query_as(
        "SELECT o.logo, o.logo_type FROM meta.organization o WHERE o.id = $1 \
           AND ($2 OR EXISTS (SELECT FROM meta.organization_member m \
                              WHERE m.organization_id = o.id AND m.user_id = $3 AND m.is_org_admin) \
                OR EXISTS (SELECT FROM meta.workspace w JOIN meta.membership ms ON ms.workspace_id = w.id \
                           WHERE w.organization_id = o.id AND ms.user_id = $3))",
    )
    .bind(id)
    .bind(actor.instance_admin)
    .bind(actor.user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    match found {
        Some((Some(bytes), Some(kind))) => Ok((bytes, kind)),
        _ => Err(Error::new(ErrorKind::NotFound, "organization.no_logo")),
    }
}

/// Deletes an organization that has no workspaces left. Instance
/// administrators only; `organization.not_empty` otherwise.
pub async fn delete_organization(db: &Db, who: &Principal, id: i64) -> Result<(), Error> {
    let (mut tx, actor) = begin(db, who).await?;
    let before = organization_for_admin(&mut tx, &actor, id, true).await?;
    if !actor.instance_admin {
        return Err(forbidden());
    }
    let used: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT FROM meta.workspace WHERE organization_id = $1)")
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
    if used {
        return Err(Error::new(ErrorKind::Conflict, "organization.not_empty"));
    }
    sqlx::query("DELETE FROM meta.organization WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    audit(
        &mut tx,
        &actor,
        None,
        None,
        "organization.deleted",
        json!({ "id": id, "name": before.name }),
    )
    .await?;
    tx.commit().await.map_err(internal)
}

// ---------------------------------------------------------------- workspaces

fn checked_workspace(
    input: &WorkspaceInput,
) -> Result<(String, Option<String>, WorkspaceSettings), Error> {
    let mut fields = Vec::new();
    let name = checked_name(&input.name, &mut fields);
    let internal_name = checked_internal_name(&input.internal_name, &mut fields);
    let (icon, color) = checked_look(&input.icon, &input.color, &mut fields);
    if !is_locale(&input.main_locale) {
        fields.push(FieldError::new("main_locale", "structure.locale_not_valid"));
    }
    done(fields)?;
    let settings = WorkspaceSettings {
        main_locale: input.main_locale.clone(),
        icon,
        color,
        ..WorkspaceSettings::default()
    };
    Ok((name, internal_name, settings))
}

const WORKSPACE_NAME_EXISTS: &str =
    "SELECT EXISTS (SELECT FROM meta.workspace WHERE organization_id = $1 AND internal_name = $2)";

/// The statements that make the two schemas of a workspace and its
/// history and comment tables. `schema` must be a checked schema name (`ws_<n>`).
pub(crate) fn schema_statements(schema: &str) -> Vec<String> {
    vec![
        format!("CREATE SCHEMA {schema}"),
        format!("CREATE SCHEMA {schema}_v"),
        format!("GRANT USAGE ON SCHEMA {schema}, {schema}_v TO no50kyear_app"),
        // Filled by the history trigger of every table (`meta.record_history`).
        // Forced row-level security; each table adds the policy for its rows.
        format!(
            "CREATE TABLE {schema}.history ( \
               seq bigint GENERATED ALWAYS AS IDENTITY, \
               tbl bigint NOT NULL, \
               rec_id bigint NOT NULL, \
               op text NOT NULL CHECK (op IN ('insert', 'update', 'delete')), \
               at timestamptz NOT NULL DEFAULT now(), \
               \"by\" uuid, \
               diff jsonb NOT NULL, \
               PRIMARY KEY (at, seq) \
             ) PARTITION BY RANGE (at)"
        ),
        format!("ALTER TABLE {schema}.history ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY"),
        format!("CREATE INDEX history_record ON {schema}.history (tbl, rec_id, seq)"),
        // Members read the history of the records they can see; the policies
        // that say which come with each table (package 1.10).
        format!("GRANT SELECT ON {schema}.history TO no50kyear_app"),
        format!("SELECT meta.ensure_history_partition('{schema}', current_date)"),
        // Comments on records (plan 5.6, migration 20 writes the same):
        // each table adds the policies for its records.
        format!(
            "CREATE TABLE {schema}.comment ( \
               id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, \
               tbl bigint NOT NULL, \
               rec_id bigint NOT NULL, \
               author uuid NOT NULL, \
               body text NOT NULL CHECK (length(body) BETWEEN 1 AND 10000), \
               mentions uuid[] NOT NULL DEFAULT '{{}}', \
               created_at timestamptz NOT NULL DEFAULT now() \
             )"
        ),
        format!("ALTER TABLE {schema}.comment ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY"),
        format!("CREATE INDEX comment_record ON {schema}.comment (tbl, rec_id, id)"),
        format!("GRANT SELECT, INSERT, DELETE ON {schema}.comment TO no50kyear_app"),
        // A public link reads the rows of its view and nothing of their
        // history or comments (plan 5.7; migration 21 writes the same).
        format!(
            "CREATE POLICY nx_no_link ON {schema}.history AS RESTRICTIVE FOR SELECT TO no50kyear_app \
             USING ((SELECT meta.ctx_link()) IS NULL)"
        ),
        format!(
            "CREATE POLICY nx_no_link ON {schema}.comment AS RESTRICTIVE FOR ALL TO no50kyear_app \
             USING ((SELECT meta.ctx_link()) IS NULL) WITH CHECK ((SELECT meta.ctx_link()) IS NULL)"
        ),
    ]
}

/// Creates a workspace in an organization: its row, the schemas `ws_<id>`
/// (tables) and `ws_<id>_v` (readable views) and the history table. The
/// caller becomes its first administrator. For administrators of the
/// organization.
pub async fn create_workspace(
    db: &Db,
    who: &Principal,
    organization: i64,
    input: WorkspaceInput,
) -> Result<Workspace, Error> {
    let (mut tx, actor) = begin(db, who).await?;
    organization_for_admin(&mut tx, &actor, organization, true).await?;
    let (name, internal_name, settings) = checked_workspace(&input)?;
    let internal_name = free_name(
        &mut tx,
        WORKSPACE_NAME_EXISTS,
        organization,
        internal_name,
        &name,
        "workspace",
    )
    .await?;

    // The schema carries the id, so the id is taken before the row is written.
    let id: i64 =
        sqlx::query_scalar("SELECT nextval(pg_get_serial_sequence('meta.workspace', 'id'))")
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
    let schema = format!("ws_{id}");
    sqlx::query(
        "INSERT INTO meta.workspace (id, organization_id, name, internal_name, schema_name, settings) \
         OVERRIDING SYSTEM VALUE VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id)
    .bind(organization)
    .bind(&name)
    .bind(&internal_name)
    .bind(&schema)
    .bind(document::encode(&settings))
    .execute(&mut *tx)
    .await
    .map_err(internal)?;

    // `schema` is "ws_" and the digits of an id this function just took from
    // the sequence; nothing in these statements comes from the request.
    for statement in schema_statements(&schema) {
        sqlx::query(sqlx::AssertSqlSafe(statement))
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }

    sqlx::query(
        "INSERT INTO meta.membership (workspace_id, user_id, base_role) VALUES ($1, $2, 'admin')",
    )
    .bind(id)
    .bind(actor.user_id)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    audit(
        &mut tx,
        &actor,
        Some(organization),
        Some(id),
        "workspace.created",
        json!({ "name": name, "internal_name": internal_name }),
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(Workspace {
        id,
        organization_id: organization,
        name,
        internal_name,
        settings,
        archived: false,
    })
}

/// Locks the workspace row (one structure change per workspace at a time,
/// ADR 1 §5) and says what the caller is there. An archived workspace is
/// found by the administrators of its organization only: its members have
/// no role in it while it is archived.
async fn locked_workspace(
    tx: &mut Tx,
    actor: &Actor,
    workspace: i64,
) -> Result<(Workspace, Option<BaseRole>, bool), Error> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {WORKSPACE_COLUMNS} FROM meta.workspace w WHERE w.id = $1 AND w.state <> 'restoring' FOR UPDATE"
    )))
    .bind(workspace)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?
    .ok_or_else(|| no_workspace(workspace))?;
    let found = workspace_from(&row)?;
    let role = role_in(tx, workspace).await?;
    let manages = manages_organization(tx, actor, found.organization_id).await?;
    if role.is_none() && !manages {
        return Err(no_workspace(workspace));
    }
    Ok((found, role, manages))
}

/// Sets the name the mails of a workspace are sent under and the address
/// answers go to (plan 6.5a); an empty text takes it away. For its
/// administrators and those of its organization.
pub async fn set_mail_sender(
    db: &Db,
    who: &Principal,
    workspace: i64,
    sender_name: &str,
    reply_to: &str,
) -> Result<(), Error> {
    let (mut tx, actor) = begin(db, who).await?;
    let (before, role, manages) = locked_workspace(&mut tx, &actor, workspace).await?;
    if before.archived {
        return Err(no_workspace(workspace));
    }
    if !manages && !role.is_some_and(BaseRole::can_change_structure) {
        return Err(forbidden());
    }
    let (sender_name, reply_to) = (sender_name.trim(), reply_to.trim());
    let mut fields = Vec::new();
    if sender_name.chars().count() > 100 || sender_name.contains(char::is_control) {
        fields.push(FieldError::new(
            "mail_sender_name",
            "structure.sender_name_not_valid",
        ));
    }
    if !reply_to.is_empty() && !no50kyear_core::value::is_email(reply_to) {
        fields.push(FieldError::new(
            "mail_reply_to",
            "structure.reply_to_not_valid",
        ));
    }
    done(fields)?;
    let mut settings = before.settings.clone();
    settings.mail_sender_name = Some(sender_name.to_string()).filter(|s| !s.is_empty());
    settings.mail_reply_to = Some(reply_to.to_string()).filter(|s| !s.is_empty());
    sqlx::query("UPDATE meta.workspace SET settings = $2 WHERE id = $1")
        .bind(workspace)
        .bind(document::encode(&settings))
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    announce_change(&mut tx, workspace)
        .await
        .map_err(internal)?;
    audit(
        &mut tx,
        &actor,
        Some(before.organization_id),
        Some(workspace),
        "workspace.mail_sender",
        json!({ "sender_name": settings.mail_sender_name, "reply_to": settings.mail_reply_to }),
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(())
}

/// Switches the AI module of a workspace on or off, with its own hourly
/// limit and whether structure proposals are applied unreviewed (plan
/// 5.9, PROGRESS Q164). For its administrators and those of its
/// organization; in the security event log.
pub async fn set_ai(
    db: &Db,
    who: &Principal,
    workspace: i64,
    ai: no50kyear_core::catalog::AiSettings,
) -> Result<(), Error> {
    let (mut tx, actor) = begin(db, who).await?;
    let (before, role, manages) = locked_workspace(&mut tx, &actor, workspace).await?;
    if before.archived {
        return Err(no_workspace(workspace));
    }
    if !manages && !role.is_some_and(BaseRole::can_change_structure) {
        return Err(forbidden());
    }
    if ai.per_hour.is_some_and(|n| !(1..=100_000).contains(&n)) {
        return Err(Error::not_valid(vec![FieldError::new(
            "per_hour",
            "ai.per_hour_not_valid",
        )]));
    }
    let mut settings = before.settings.clone();
    settings.ai = ai;
    sqlx::query("UPDATE meta.workspace SET settings = $2 WHERE id = $1")
        .bind(workspace)
        .bind(document::encode(&settings))
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    announce_change(&mut tx, workspace)
        .await
        .map_err(internal)?;
    audit(
        &mut tx,
        &actor,
        Some(before.organization_id),
        Some(workspace),
        "workspace.ai",
        json!({ "on": settings.ai.on, "per_hour": settings.ai.per_hour, "auto_apply": settings.ai.auto_apply }),
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(())
}

/// Changes name, internal name, main language, icon and colour of a
/// workspace. For its administrators and those of its organization.
pub async fn update_workspace(
    db: &Db,
    who: &Principal,
    workspace: i64,
    input: WorkspaceInput,
) -> Result<Workspace, Error> {
    let (mut tx, actor) = begin(db, who).await?;
    let (before, role, manages) = locked_workspace(&mut tx, &actor, workspace).await?;
    if before.archived {
        return Err(no_workspace(workspace));
    }
    if !manages && !role.is_some_and(BaseRole::can_change_structure) {
        return Err(forbidden());
    }
    let (name, internal_name, mut settings) = checked_workspace(&input)?;
    // The sender of its mails is changed by itself (`set_mail_sender`).
    settings.mail_sender_name = before.settings.mail_sender_name.clone();
    settings.mail_reply_to = before.settings.mail_reply_to.clone();
    let internal_name = match internal_name {
        Some(given) if given != before.internal_name => {
            free_name(
                &mut tx,
                WORKSPACE_NAME_EXISTS,
                before.organization_id,
                Some(given),
                &name,
                "workspace",
            )
            .await?
        }
        _ => before.internal_name.clone(),
    };
    sqlx::query(
        "UPDATE meta.workspace SET name = $2, internal_name = $3, settings = $4 WHERE id = $1",
    )
    .bind(workspace)
    .bind(&name)
    .bind(&internal_name)
    .bind(document::encode(&settings))
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    announce_change(&mut tx, workspace)
        .await
        .map_err(internal)?;
    audit(
        &mut tx,
        &actor,
        Some(before.organization_id),
        Some(workspace),
        "workspace.changed",
        json!({ "from": { "name": before.name, "internal_name": before.internal_name },
                "to": { "name": name, "internal_name": internal_name } }),
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(Workspace {
        id: workspace,
        organization_id: before.organization_id,
        name,
        internal_name,
        settings,
        archived: false,
    })
}

/// Archives a workspace (`archived = true`) or takes it back into use. An
/// archived workspace is closed to its members and keeps everything; it is
/// the step before deleting. For administrators of the organization.
pub async fn archive_workspace(
    db: &Db,
    who: &Principal,
    workspace: i64,
    archived: bool,
) -> Result<(), Error> {
    let (mut tx, actor) = begin(db, who).await?;
    let (before, _, manages) = locked_workspace(&mut tx, &actor, workspace).await?;
    if !manages {
        return Err(forbidden());
    }
    if before.archived == archived {
        return Ok(());
    }
    sqlx::query("UPDATE meta.workspace SET state = $2 WHERE id = $1")
        .bind(workspace)
        .bind(if archived { "archived" } else { "active" })
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    announce_change(&mut tx, workspace)
        .await
        .map_err(internal)?;
    audit(
        &mut tx,
        &actor,
        Some(before.organization_id),
        Some(workspace),
        if archived {
            "workspace.archived"
        } else {
            "workspace.restored"
        },
        json!({ "name": before.name }),
    )
    .await?;
    tx.commit().await.map_err(internal)
}

/// Makes the caller an admin member of a workspace of an organization they
/// administer, so that they see inside it like any other administrator of
/// the workspace. Recorded in the audit log.
pub async fn join_workspace(db: &Db, who: &Principal, workspace: i64) -> Result<(), Error> {
    let (mut tx, actor) = begin(db, who).await?;
    let (before, _, manages) = locked_workspace(&mut tx, &actor, workspace).await?;
    if !manages {
        return Err(forbidden());
    }
    if before.archived {
        return Err(no_workspace(workspace));
    }
    let changed = sqlx::query(
        "INSERT INTO meta.membership (workspace_id, user_id, base_role) VALUES ($1, $2, 'admin') \
         ON CONFLICT (workspace_id, user_id) DO UPDATE SET base_role = 'admin', by_group = false \
         WHERE meta.membership.base_role <> 'admin'",
    )
    .bind(workspace)
    .bind(actor.user_id)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    if changed.rows_affected() > 0 {
        audit(
            &mut tx,
            &actor,
            Some(before.organization_id),
            Some(workspace),
            "workspace.joined",
            json!({ "role": "admin" }),
        )
        .await?;
    }
    tx.commit().await.map_err(internal)
}

/// Deletes an archived workspace with everything in it: its catalog rows,
/// both schemas and all records. Cannot be undone. For administrators of
/// the organization; `confirmation` must be the workspace's internal name.
/// `workspace.not_archived` for one that is still in use.
pub async fn delete_workspace(
    db: &Db,
    who: &Principal,
    workspace: i64,
    confirmation: &str,
) -> Result<(), Error> {
    let (mut tx, actor) = begin(db, who).await?;
    let (before, _, manages) = locked_workspace(&mut tx, &actor, workspace).await?;
    if !manages {
        return Err(forbidden());
    }
    if !before.archived {
        return Err(Error::new(ErrorKind::Conflict, "workspace.not_archived"));
    }
    if confirmation.trim() != before.internal_name {
        return Err(Error::not_valid(vec![FieldError::new(
            "confirmation",
            "structure.confirmation_wrong",
        )]));
    }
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
    // Other processes drop their cached catalog when this commits.
    announce_change(&mut tx, workspace)
        .await
        .map_err(internal)?;
    // The read-only login of the workspace goes with it.
    crate::bi::dropped(&mut tx, workspace).await?;
    for statement in [
        format!("DROP SCHEMA IF EXISTS {schema}_v CASCADE"),
        format!("DROP SCHEMA IF EXISTS {schema} CASCADE"),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(statement))
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }
    sqlx::query("DELETE FROM meta.workspace WHERE id = $1")
        .bind(workspace)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    audit(
        &mut tx,
        &actor,
        Some(before.organization_id),
        None,
        "workspace.deleted",
        json!({ "id": workspace, "name": before.name, "internal_name": before.internal_name }),
    )
    .await?;
    tx.commit().await.map_err(internal)
}

// ---------------------------------------------------------------- apps

/// The workspace locked for a change of its apps; workspace administrators only.
pub(crate) async fn for_apps(
    tx: &mut Tx,
    actor: &Actor,
    workspace: i64,
) -> Result<Workspace, Error> {
    let (found, role, _) = locked_workspace(tx, actor, workspace).await?;
    if found.archived {
        return Err(no_workspace(workspace));
    }
    match role {
        // An administrator of the organization who is not a member knows the
        // workspace from the organization's list, and nothing inside it.
        None => Err(no_workspace(workspace)),
        Some(role) if !role.can_change_structure() => Err(forbidden()),
        Some(_) => Ok(found),
    }
}

async fn app_snapshot(conn: &mut PgConnection, workspace: i64, id: i64) -> Result<Value, Error> {
    let found: Option<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('app', to_jsonb(a), 'translations', \
           coalesce((SELECT jsonb_object_agg(t.locale, t.label) FROM meta.translation t \
                     WHERE t.workspace_id = a.workspace_id AND t.object_kind = 'app' AND t.object_id = a.id), '{}')) \
         FROM meta.app a WHERE a.workspace_id = $1 AND a.id = $2",
    )
    .bind(workspace)
    .bind(id)
    .fetch_optional(conn)
    .await
    .map_err(internal)?;
    Ok(found.unwrap_or(Value::Null))
}

async fn log_change(
    tx: &mut Tx,
    actor: &Actor,
    workspace: i64,
    class: &str,
    before: Value,
    after: Value,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO meta.structure_migration (workspace_id, actor, class, statements, before, after) \
         VALUES ($1, $2, $3, '[]', $4, $5)",
    )
    .bind(workspace)
    .bind(actor.user_id)
    .bind(class)
    .bind(before)
    .bind(after)
    .execute(&mut **tx)
    .await
    .map_err(internal)?;
    announce_change(tx, workspace).await.map_err(internal)
}

/// The input for an app after checking.
struct CheckedApp {
    name: String,
    /// None: to be made from the name.
    internal_name: Option<String>,
    icon: Option<String>,
    color: Option<String>,
    translations: Vec<(String, String)>,
}

fn checked_app(input: &AppInput, main_locale: &str) -> Result<CheckedApp, Error> {
    let mut fields = Vec::new();
    let name = checked_name(&input.name, &mut fields);
    let internal_name = checked_internal_name(&input.internal_name, &mut fields);
    let (icon, color) = checked_look(&input.icon, &input.color, &mut fields);
    let mut translations = Vec::new();
    for (locale, label) in &input.translations {
        let label = label.trim();
        if !is_locale(locale) || label.chars().count() > 200 || label.chars().any(char::is_control)
        {
            fields.push(FieldError::new(
                format!("label_{locale}"),
                "structure.name_not_valid",
            ));
        } else if locale != main_locale {
            translations.push((locale.clone(), label.to_string()));
        }
    }
    done(fields)?;
    Ok(CheckedApp {
        name,
        internal_name,
        icon,
        color,
        translations,
    })
}

async fn write_translations(
    conn: &mut PgConnection,
    workspace: i64,
    app: i64,
    translations: &[(String, String)],
) -> Result<(), Error> {
    for (locale, label) in translations {
        if label.is_empty() {
            sqlx::query(
                "DELETE FROM meta.translation WHERE workspace_id = $1 AND object_kind = 'app' AND object_id = $2 AND locale = $3",
            )
            .bind(workspace)
            .bind(app)
            .bind(locale)
            .execute(&mut *conn)
            .await
            .map_err(internal)?;
        } else {
            sqlx::query(
                "INSERT INTO meta.translation (workspace_id, object_kind, object_id, locale, label) \
                 VALUES ($1, 'app', $2, $3, $4) \
                 ON CONFLICT (workspace_id, object_kind, object_id, locale) DO UPDATE SET label = EXCLUDED.label",
            )
            .bind(workspace)
            .bind(app)
            .bind(locale)
            .bind(label)
            .execute(&mut *conn)
            .await
            .map_err(internal)?;
        }
    }
    Ok(())
}

/// What can have a name in another language besides apps and options,
/// whose translations are written with them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Named {
    Table,
    Field,
    View,
}

/// Gives a table, a field or a view its name in a language other than the
/// workspace's main one; an empty label takes it away. Workspace
/// administrators only. The object is addressed by its id and must belong
/// to the workspace (`structure.not_found` otherwise).
pub async fn set_label(
    db: &Db,
    who: &Principal,
    workspace: i64,
    object: Named,
    id: i64,
    locale: &str,
    label: &str,
) -> Result<(), Error> {
    let (mut tx, actor) = begin(db, who).await?;
    let ws = for_apps(&mut tx, &actor, workspace).await?;
    let label = label.trim();
    if !is_locale(locale)
        || locale == ws.settings.main_locale
        || label.chars().count() > 200
        || label.chars().any(char::is_control)
    {
        done(vec![FieldError::new(
            "label_other",
            "structure.name_not_valid",
        )])?;
    }
    let (kind, exists) = match object {
        Named::Table => (
            "tbl",
            "SELECT EXISTS (SELECT FROM meta.tbl WHERE workspace_id = $1 AND id = $2)",
        ),
        Named::Field => (
            "field",
            "SELECT EXISTS (SELECT FROM meta.field WHERE workspace_id = $1 AND id = $2)",
        ),
        Named::View => (
            "view",
            "SELECT EXISTS (SELECT FROM meta.view WHERE workspace_id = $1 AND id = $2)",
        ),
    };
    let there: bool = sqlx::query_scalar(exists)
        .bind(workspace)
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    if !there {
        return Err(Error::new(ErrorKind::NotFound, "structure.not_found"));
    }
    let before: Option<String> = sqlx::query_scalar(
        "SELECT label FROM meta.translation WHERE workspace_id = $1 AND object_kind = $2 AND object_id = $3 AND locale = $4",
    )
    .bind(workspace)
    .bind(kind)
    .bind(id)
    .bind(locale)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    if before.as_deref().unwrap_or("") == label {
        return Ok(());
    }
    if label.is_empty() {
        sqlx::query(
            "DELETE FROM meta.translation WHERE workspace_id = $1 AND object_kind = $2 AND object_id = $3 AND locale = $4",
        )
        .bind(workspace)
        .bind(kind)
        .bind(id)
        .bind(locale)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    } else {
        sqlx::query(
            "INSERT INTO meta.translation (workspace_id, object_kind, object_id, locale, label) \
             VALUES ($1, $2, $3, $4, $5) \
             ON CONFLICT (workspace_id, object_kind, object_id, locale) DO UPDATE SET label = EXCLUDED.label",
        )
        .bind(workspace)
        .bind(kind)
        .bind(id)
        .bind(locale)
        .bind(label)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    }
    // A view is deleted by the request role, which may not write here:
    // what deleted views leave behind goes with the next label.
    sqlx::query(
        "DELETE FROM meta.translation t WHERE t.workspace_id = $1 AND t.object_kind = 'view' \
         AND NOT EXISTS (SELECT FROM meta.view v WHERE v.id = t.object_id)",
    )
    .bind(workspace)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    let what = |label: &str| serde_json::json!({ "label": { "of": kind, "id": id, "locale": locale, "label": label } });
    log_change(
        &mut tx,
        &actor,
        workspace,
        "instant",
        what(before.as_deref().unwrap_or("")),
        what(label),
    )
    .await?;
    tx.commit().await.map_err(internal)
}

pub(crate) const APP_NAME_EXISTS: &str =
    "SELECT EXISTS (SELECT FROM meta.app WHERE workspace_id = $1 AND internal_name = $2)";

/// Creates an app at the end of the workspace's app list. Returns its
/// internal name. Workspace administrators only.
pub async fn create_app(
    db: &Db,
    who: &Principal,
    workspace: i64,
    input: AppInput,
) -> Result<String, Error> {
    let (mut tx, actor) = begin(db, who).await?;
    let name = create_app_on(&mut tx, &actor, workspace, input).await?;
    tx.commit().await.map_err(internal)?;
    Ok(name)
}

/// [`create_app`] on a transaction that someone else commits.
pub(crate) async fn create_app_on(
    tx: &mut Tx,
    actor: &Actor,
    workspace: i64,
    input: AppInput,
) -> Result<String, Error> {
    let ws = for_apps(tx, actor, workspace).await?;
    let CheckedApp {
        name,
        internal_name,
        icon,
        color,
        translations,
    } = checked_app(&input, &ws.settings.main_locale)?;
    let internal_name =
        free_name(tx, APP_NAME_EXISTS, workspace, internal_name, &name, "app").await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO meta.app (workspace_id, name, internal_name, icon, color, hidden, nav_hidden, position) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, \
                 (SELECT coalesce(max(position), 0) + 1 FROM meta.app WHERE workspace_id = $1)) RETURNING id",
    )
    .bind(workspace)
    .bind(&name)
    .bind(&internal_name)
    .bind(&icon)
    .bind(&color)
    .bind(input.hidden)
    .bind(input.nav_hidden)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;
    write_translations(tx, workspace, id, &translations).await?;
    let after = app_snapshot(tx, workspace, id).await?;
    log_change(tx, actor, workspace, "instant", Value::Null, after).await?;
    Ok(internal_name)
}

pub(crate) async fn app_id(
    conn: &mut PgConnection,
    workspace: i64,
    app: &str,
) -> Result<i64, Error> {
    sqlx::query_scalar("SELECT id FROM meta.app WHERE workspace_id = $1 AND internal_name = $2")
        .bind(workspace)
        .bind(app)
        .fetch_optional(conn)
        .await
        .map_err(internal)?
        .ok_or_else(|| no_app(app))
}

/// Changes an app, addressed by its internal name. Returns the internal name
/// it has afterwards. Workspace administrators only.
pub async fn update_app(
    db: &Db,
    who: &Principal,
    workspace: i64,
    app: &str,
    input: AppInput,
) -> Result<String, Error> {
    let (mut tx, actor) = begin(db, who).await?;
    let name = update_app_on(&mut tx, &actor, workspace, app, input).await?;
    tx.commit().await.map_err(internal)?;
    Ok(name)
}

/// [`update_app`] on a transaction that someone else commits.
pub(crate) async fn update_app_on(
    tx: &mut Tx,
    actor: &Actor,
    workspace: i64,
    app: &str,
    input: AppInput,
) -> Result<String, Error> {
    let ws = for_apps(tx, actor, workspace).await?;
    let id = app_id(tx, workspace, app).await?;
    let CheckedApp {
        name,
        internal_name,
        icon,
        color,
        translations,
    } = checked_app(&input, &ws.settings.main_locale)?;
    let internal_name = match internal_name {
        Some(given) if given != app => {
            free_name(tx, APP_NAME_EXISTS, workspace, Some(given), &name, "app").await?
        }
        _ => app.to_string(),
    };
    let before = app_snapshot(tx, workspace, id).await?;
    let access_roles = checked_roles(tx, workspace, input.access_roles.as_deref()).await?;
    sqlx::query(
        "UPDATE meta.app SET name = $2, internal_name = $3, icon = $4, color = $5, hidden = $6, \
                access_roles = $7::text[]::meta.role_token[], nav_hidden = $8 WHERE id = $1",
    )
    .bind(id)
    .bind(&name)
    .bind(&internal_name)
    .bind(&icon)
    .bind(&color)
    .bind(input.hidden)
    .bind(&access_roles)
    .bind(input.nav_hidden)
    .execute(&mut **tx)
    .await
    .map_err(internal)?;
    write_translations(tx, workspace, id, &translations).await?;
    let after = app_snapshot(tx, workspace, id).await?;
    log_change(tx, actor, workspace, "instant", before, after).await?;
    Ok(internal_name)
}

/// The tables of an app as its page lists them (release 1.2): `order`
/// names them first to last (internal names; the ones it leaves out follow
/// in their order), `hidden` those that members who do not build do not
/// see listed. Catalog only. Workspace administrators only.
pub async fn arrange_tables(
    db: &Db,
    who: &Principal,
    workspace: i64,
    app: &str,
    order: &[String],
    hidden: &[String],
) -> Result<(), Error> {
    let (mut tx, actor) = begin(db, who).await?;
    for_apps(&mut tx, &actor, workspace).await?;
    let id = app_id(&mut tx, workspace, app).await?;
    let tables: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, internal_name::text FROM meta.tbl WHERE workspace_id = $1 AND app_id = $2 \
         AND state = 'active' ORDER BY position, id",
    )
    .bind(workspace)
    .bind(id)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    if let Some(unknown) = order
        .iter()
        .chain(hidden)
        .find(|name| !tables.iter().any(|(_, t)| t == *name))
    {
        return Err(Error::new(ErrorKind::NotFound, "table.not_found").param("table", unknown));
    }
    let before = json!({ "app": app, "tables": tables_snapshot(&mut tx, workspace, id).await? });
    let mut placed: Vec<&(i64, String)> = order
        .iter()
        .filter_map(|name| tables.iter().find(|(_, t)| t == name))
        .collect();
    placed.dedup_by_key(|(id, _)| *id);
    for table in &tables {
        if !placed.iter().any(|(id, _)| *id == table.0) {
            placed.push(table);
        }
    }
    for (position, (table, name)) in placed.iter().enumerate() {
        sqlx::query(
            "UPDATE meta.tbl SET position = $2, \
               settings = CASE WHEN $3 THEN settings || '{\"nav_hidden\": true}' ELSE settings - 'nav_hidden' END \
             WHERE id = $1",
        )
        .bind(table)
        .bind(position as i32 + 1)
        .bind(hidden.contains(name))
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    }
    let after = json!({ "app": app, "tables": tables_snapshot(&mut tx, workspace, id).await? });
    log_change(&mut tx, &actor, workspace, "instant", before, after).await?;
    tx.commit().await.map_err(internal)
}

/// The order and hiding of an app's tables, for the structure log.
async fn tables_snapshot(
    conn: &mut PgConnection,
    workspace: i64,
    app: i64,
) -> Result<Value, Error> {
    sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(jsonb_build_object('table', t.internal_name, 'position', t.position, \
           'nav_hidden', t.settings @> '{\"nav_hidden\": true}') ORDER BY t.position, t.id), '[]') \
         FROM meta.tbl t WHERE t.workspace_id = $1 AND t.app_id = $2 AND t.state = 'active'",
    )
    .bind(workspace)
    .bind(app)
    .fetch_one(conn)
    .await
    .map_err(internal)
}

/// What a table keeps beside its records (release 1.2): `no_history`
/// stops the history of changes (what is there stays until it ages out),
/// `no_files` keeps file fields off the table — refused while it has one
/// (`table.has_files`). Catalog only. Workspace administrators only.
pub async fn set_table_switches(
    db: &Db,
    who: &Principal,
    workspace: i64,
    table: &str,
    no_history: bool,
    no_files: bool,
) -> Result<(), Error> {
    let (mut tx, actor) = begin(db, who).await?;
    for_apps(&mut tx, &actor, workspace).await?;
    let found: Option<(i64, Value)> = sqlx::query_as(
        "SELECT id, settings FROM meta.tbl WHERE workspace_id = $1 AND internal_name = $2 AND state = 'active' \
         FOR UPDATE",
    )
    .bind(workspace)
    .bind(table)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let (id, before) = found
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "table.not_found").param("table", table))?;
    if no_files {
        let files: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM meta.field WHERE tbl_id = $1 AND state <> 'trash' \
             AND type IN ('file', 'files'))",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        if files {
            return Err(Error::new(ErrorKind::Conflict, "table.has_files"));
        }
    }
    let after: Value = sqlx::query_scalar(
        "UPDATE meta.tbl SET settings = (settings - 'no_history' - 'no_files') \
           || CASE WHEN $2 THEN '{\"no_history\": true}'::jsonb ELSE '{}' END \
           || CASE WHEN $3 THEN '{\"no_files\": true}'::jsonb ELSE '{}' END \
         WHERE id = $1 RETURNING settings",
    )
    .bind(id)
    .bind(no_history)
    .bind(no_files)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    log_change(
        &mut tx,
        &actor,
        workspace,
        "instant",
        json!({ "table": table, "settings": before }),
        json!({ "table": table, "settings": after }),
    )
    .await?;
    tx.commit().await.map_err(internal)
}

/// Deletes an app that has no tables. `app.not_empty` otherwise: tables are
/// deleted one by one, each with its own confirmation (1.6). Workspace
/// administrators only.
pub async fn delete_app(db: &Db, who: &Principal, workspace: i64, app: &str) -> Result<(), Error> {
    let (mut tx, actor) = begin(db, who).await?;
    for_apps(&mut tx, &actor, workspace).await?;
    let id = app_id(&mut tx, workspace, app).await?;
    let used: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM meta.tbl WHERE workspace_id = $1 AND app_id = $2)",
    )
    .bind(workspace)
    .bind(id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if used {
        return Err(Error::new(ErrorKind::Conflict, "app.not_empty"));
    }
    let before = app_snapshot(&mut tx, workspace, id).await?;
    sqlx::query("DELETE FROM meta.translation WHERE workspace_id = $1 AND object_kind = 'app' AND object_id = $2")
        .bind(workspace)
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    sqlx::query("DELETE FROM meta.app WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    log_change(
        &mut tx,
        &actor,
        workspace,
        "destructive",
        before,
        Value::Null,
    )
    .await?;
    tx.commit().await.map_err(internal)
}
