// SPDX-License-Identifier: MIT OR Apache-2.0

//! The browser scripts of an app (plan 5.5, FINAL-project §6.3, §6.4).
//!
//! A script is an ES module in JavaScript. An app has at most one module of
//! global functions (`globals`), which the others import as
//! `./globals.js`, at most one that runs when the app is opened
//! (`on_open`), and any number of button scripts, which form layouts and
//! views name by internal name. Every script has a draft, which only
//! administrators of the workspace see and change, and published versions,
//! numbered from 1 and never changed: the newest is what runs.
//!
//! Everything here runs on the caller's transaction, so row-level security
//! decides (migration 18): members read what is published, administrators
//! the rest. The checks here say so first, with a message.
//!
//! A custom component (plan 7.3) is a script of the kind `component`: an
//! ES module with three more parts — an HTML template, CSS and the names of
//! the props it takes ([`Parts`]) — and whether it runs in a sandboxed
//! frame. Draft and versions carry the parts with the source, so a version
//! is the whole component.
//!
//! [`declarations`] writes the `nx.d.ts` of an app: the `nx` API and the
//! tables and fields of the app as the visitor may use them, for the
//! completion and the checking of the editor. [`http`] is `nx.http`: the
//! requests this server makes for scripts, to the addresses the operator
//! allows.

pub mod ai;
pub mod connector;
mod declarations;
pub mod http;
#[cfg(feature = "server-js")]
pub mod server;

pub use declarations::{TableTypes, declarations, declarations_for};

use chrono::{DateTime, Utc};
use no50kyear_core::catalog::{internal_name_from, is_internal_name};
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use sqlx::{PgConnection, Row};

/// Whether this build runs server scripts (the cargo feature `server-js`).
pub const SERVER_JS: bool = cfg!(feature = "server-js");

/// Longest source of a script, in bytes.
pub const SOURCE_MAX: usize = 256 * 1024;
/// Most props a custom component can declare.
pub const PROPS_MAX: usize = 20;
/// Most scripts an app can have.
pub const SCRIPTS_MAX: i64 = 100;

/// What a script is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The functions the other scripts of the app import (`./globals.js`).
    Globals,
    /// Runs when a page of the app is opened.
    OnOpen,
    /// Runs when a button that names it is pressed.
    Button,
    /// Runs on the server (plan 6.3b): the action "run a script" of an
    /// automation, a schedule, the calls of an inbound webhook.
    Server,
    /// A custom component (plan 7.3): shown where a page or a form layout
    /// names it, with a template and CSS of its own.
    Component,
}

impl Kind {
    pub const ALL: [Kind; 5] = [
        Kind::Button,
        Kind::Globals,
        Kind::OnOpen,
        Kind::Server,
        Kind::Component,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Globals => "globals",
            Kind::OnOpen => "on_open",
            Kind::Button => "button",
            Kind::Server => "server",
            Kind::Component => "component",
        }
    }

    pub fn parse(text: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.as_str() == text)
    }

    /// The fixed internal name of the scripts an app has only one of.
    pub fn fixed_name(self) -> Option<&'static str> {
        match self {
            Kind::Globals => Some("globals"),
            Kind::OnOpen => Some("on_open"),
            Kind::Button | Kind::Server | Kind::Component => None,
        }
    }

    /// What a new script of this kind starts with.
    pub fn template(self) -> &'static str {
        match self {
            Kind::Globals => include_str!("templates/globals.js"),
            Kind::OnOpen => include_str!("templates/on_open.js"),
            Kind::Button => include_str!("templates/button.js"),
            Kind::Server => include_str!("templates/server.js"),
            Kind::Component => include_str!("templates/component.js"),
        }
    }

    /// The other parts a new script of this kind starts with.
    pub fn starting_parts(self) -> Parts {
        match self {
            Kind::Component => Parts {
                template: include_str!("templates/component.html").into(),
                style: include_str!("templates/component.css").into(),
                props: vec!["text".into()],
                sandboxed: false,
            },
            _ => Parts::default(),
        }
    }

    /// Whether its internal name is chosen (not fixed by its kind).
    fn named(self) -> bool {
        matches!(self, Kind::Button | Kind::Component)
    }
}

/// What a custom component has besides its module; empty for the other
/// kinds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Parts {
    /// HTML, put into the component's root before the module runs.
    pub template: String,
    /// CSS of the component's root alone.
    pub style: String,
    /// The internal names of the props it takes, in order.
    pub props: Vec<String>,
    /// Runs in a sandboxed frame with a reduced `nx` (for code from
    /// elsewhere), not in the page.
    pub sandboxed: bool,
}

/// A script as members see it.
#[derive(Debug, Clone, PartialEq)]
pub struct Module {
    pub id: i64,
    pub app_id: i64,
    pub kind: Kind,
    pub name: String,
    pub internal_name: String,
    /// The number of the version that runs; 0: not published yet.
    pub published: i32,
}

/// The source being worked on.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub source: String,
    pub parts: Parts,
    pub rev: i64,
    pub updated_at: DateTime<Utc>,
    /// Whether it differs from the published version (or nothing is).
    pub unpublished: bool,
}

/// A published version.
#[derive(Debug, Clone, PartialEq)]
pub struct Version {
    pub version: i32,
    pub source: String,
    pub parts: Parts,
    pub published_at: DateTime<Utc>,
    /// Who published it, by name; empty if they are no member any more.
    pub published_by: String,
}

fn internal(e: sqlx::Error) -> Error {
    Error::internal(e)
}

fn no_script(name: &str) -> Error {
    Error::new(ErrorKind::NotFound, "script.not_found").param("script", name)
}

fn bad(problem: FieldError) -> Error {
    Error::not_valid(vec![problem])
}

/// Whether the caller administers the workspace (the policies of the
/// drafts and the writes ask the same).
async fn admin(conn: &mut PgConnection, workspace: i64) -> Result<bool, Error> {
    sqlx::query_scalar("SELECT $1 = ANY (meta.ctx_admin_workspaces())")
        .bind(workspace)
        .fetch_one(conn)
        .await
        .map_err(internal)
}

async fn only_admins(conn: &mut PgConnection, workspace: i64) -> Result<(), Error> {
    if admin(conn, workspace).await? {
        Ok(())
    } else {
        Err(Error::new(ErrorKind::Forbidden, "structure.forbidden"))
    }
}

/// Tells every cache that the catalog of the workspace changed: pages know
/// the scripts of an app and the version that runs (`catalog::Script`).
async fn announce(conn: &mut PgConnection, workspace: i64) -> Result<(), Error> {
    sqlx::query("SELECT meta.announce_definitions($1)")
        .bind(workspace)
        .execute(conn)
        .await
        .map_err(internal)?;
    Ok(())
}

fn module_of(row: &sqlx::postgres::PgRow) -> Module {
    Module {
        id: row.get("id"),
        app_id: row.get("app_id"),
        kind: Kind::parse(row.get::<&str, _>("kind")).unwrap_or(Kind::Button),
        name: row.get("name"),
        internal_name: row.get("internal_name"),
        published: row.get("published"),
    }
}

macro_rules! module_select {
    ($rest:literal) => {
        concat!(
            "SELECT id, app_id, kind, name, internal_name::text AS internal_name, published \
             FROM meta.js_module ",
            $rest
        )
    };
}

/// The scripts of an app, buttons by name after the other two.
pub async fn list(conn: &mut PgConnection, app_id: i64) -> Result<Vec<Module>, Error> {
    let rows = sqlx::query(module_select!(
        "WHERE app_id = $1 ORDER BY kind = 'button', lower(name), id"
    ))
    .bind(app_id)
    .fetch_all(conn)
    .await
    .map_err(internal)?;
    Ok(rows.iter().map(module_of).collect())
}

/// A script of an app by internal name.
pub async fn find(conn: &mut PgConnection, app_id: i64, name: &str) -> Result<Module, Error> {
    let row = sqlx::query(module_select!(
        "WHERE app_id = $1 AND internal_name::text = $2"
    ))
    .bind(app_id)
    .bind(name)
    .fetch_optional(conn)
    .await
    .map_err(internal)?;
    row.as_ref().map(module_of).ok_or_else(|| no_script(name))
}

fn checked_name(name: &str) -> Result<String, Error> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 200 || name.chars().any(char::is_control) {
        return Err(bad(FieldError::new("name", "structure.name_not_valid")));
    }
    Ok(name.to_string())
}

fn checked_source(source: &str) -> Result<String, Error> {
    if source.len() > SOURCE_MAX {
        return Err(bad(FieldError::new("source", "script.too_long")
            .param("most", (SOURCE_MAX / 1024).to_string())));
    }
    if source.contains('\0') {
        return Err(bad(FieldError::new("source", "script.not_text")));
    }
    Ok(source.replace("\r\n", "\n"))
}

fn checked_parts(kind: Kind, parts: &Parts) -> Result<Parts, Error> {
    if kind != Kind::Component {
        return Ok(Parts::default());
    }
    let mut problems = Vec::new();
    for (name, text) in [("template", &parts.template), ("style", &parts.style)] {
        if text.len() > SOURCE_MAX {
            problems.push(
                FieldError::new(name, "script.too_long")
                    .param("most", (SOURCE_MAX / 1024).to_string()),
            );
        } else if text.contains('\0') {
            problems.push(FieldError::new(name, "script.not_text"));
        }
    }
    let mut props: Vec<String> = Vec::new();
    for prop in parts
        .props
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
    {
        if !is_internal_name(prop) || props.iter().any(|p| p == prop) {
            problems.push(FieldError::new("props", "script.props_not_valid").param("prop", prop));
            break;
        }
        props.push(prop.to_string());
    }
    if props.len() > PROPS_MAX {
        problems.push(
            FieldError::new("props", "script.too_many_props").param("most", PROPS_MAX.to_string()),
        );
    }
    if !problems.is_empty() {
        return Err(Error::not_valid(problems));
    }
    Ok(Parts {
        template: parts.template.replace("\r\n", "\n"),
        style: parts.style.replace("\r\n", "\n"),
        props,
        sandboxed: parts.sandboxed,
    })
}

fn parts_of(row: &sqlx::postgres::PgRow) -> Parts {
    Parts {
        template: row.get("template"),
        style: row.get("style"),
        props: row.get("props"),
        sandboxed: row.get("sandboxed"),
    }
}

async fn name_taken(
    conn: &mut PgConnection,
    app_id: i64,
    name: &str,
    other_than: Option<i64>,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM meta.js_module WHERE app_id = $1 AND internal_name::text = $2 \
         AND id IS DISTINCT FROM $3)",
    )
    .bind(app_id)
    .bind(name)
    .bind(other_than)
    .fetch_one(conn)
    .await
    .map_err(internal)
}

/// The internal name a button script or a component gets: the one given,
/// checked, or one made from its name. `globals` and `on_open` are not for
/// them.
async fn button_name(
    conn: &mut PgConnection,
    app_id: i64,
    given: &str,
    name: &str,
    current: Option<(i64, &str)>,
) -> Result<String, Error> {
    let reserved = |n: &str| Kind::ALL.iter().any(|k| k.fixed_name() == Some(n));
    let given = given.trim();
    if given.is_empty() {
        if let Some((_, current)) = current {
            return Ok(current.to_string());
        }
        let base = internal_name_from(name, "script");
        let mut candidate = base.clone();
        let mut n = 2;
        while reserved(&candidate) || name_taken(conn, app_id, &candidate, None).await? {
            let suffix = format!("_{n}");
            candidate = format!("{}{suffix}", &base[..base.len().min(63 - suffix.len())]);
            n += 1;
        }
        return Ok(candidate);
    }
    if Some(given) == current.map(|(_, c)| c) {
        return Ok(given.to_string());
    }
    if !is_internal_name(given) || reserved(given) {
        return Err(bad(FieldError::new(
            "internal_name",
            "structure.internal_name_not_valid",
        )));
    }
    if name_taken(conn, app_id, given, current.map(|(id, _)| id)).await? {
        return Err(bad(FieldError::new(
            "internal_name",
            "structure.internal_name_taken",
        )));
    }
    Ok(given.to_string())
}

/// A new script of an app, with the starting source of its kind as draft.
/// Returns it. For administrators of the workspace.
pub async fn create(
    conn: &mut PgConnection,
    workspace: i64,
    app_id: i64,
    kind: Kind,
    name: &str,
) -> Result<Module, Error> {
    only_admins(conn, workspace).await?;
    let name = checked_name(name)?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM meta.js_module WHERE app_id = $1")
        .bind(app_id)
        .fetch_one(&mut *conn)
        .await
        .map_err(internal)?;
    if count >= SCRIPTS_MAX {
        return Err(Error::new(ErrorKind::Conflict, "script.too_many"));
    }
    let internal_name = match kind.fixed_name() {
        Some(fixed) => {
            if name_taken(conn, app_id, fixed, None).await? {
                return Err(bad(FieldError::new("kind", "script.kind_taken")));
            }
            fixed.to_string()
        }
        None => button_name(conn, app_id, "", &name, None).await?,
    };
    let parts = kind.starting_parts();
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO meta.js_module (workspace_id, app_id, kind, name, internal_name) \
         VALUES ($1, $2, $3, $4, $5) RETURNING id",
    )
    .bind(workspace)
    .bind(app_id)
    .bind(kind.as_str())
    .bind(&name)
    .bind(&internal_name)
    .fetch_one(&mut *conn)
    .await
    .map_err(internal)?;
    sqlx::query(
        "INSERT INTO meta.js_draft (module_id, workspace_id, source, template, style, props, updated_by) \
         VALUES ($1, $2, $3, $4, $5, $6, (SELECT meta.ctx_user()))",
    )
    .bind(id)
    .bind(workspace)
    .bind(kind.template())
    .bind(&parts.template)
    .bind(&parts.style)
    .bind(&parts.props)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    announce(conn, workspace).await?;
    find(conn, app_id, &internal_name).await
}

/// The draft of a script. For administrators of the workspace.
pub async fn draft(
    conn: &mut PgConnection,
    workspace: i64,
    module: &Module,
) -> Result<Draft, Error> {
    only_admins(conn, workspace).await?;
    let row = sqlx::query(
        "SELECT d.source, d.template, d.style, d.props, d.sandboxed, d.rev, d.updated_at, \
                (v.source, v.template, v.style, v.props, v.sandboxed) \
                IS DISTINCT FROM (d.source, d.template, d.style, d.props, d.sandboxed) AS unpublished \
         FROM meta.js_draft d \
         LEFT JOIN meta.js_version v ON v.module_id = d.module_id AND v.version = $2 \
         WHERE d.module_id = $1",
    )
    .bind(module.id)
    .bind(module.published)
    .fetch_optional(conn)
    .await
    .map_err(internal)?
    .ok_or_else(|| no_script(&module.internal_name))?;
    Ok(Draft {
        source: row.get("source"),
        parts: parts_of(&row),
        rev: row.get("rev"),
        updated_at: row.get("updated_at"),
        unpublished: row.get("unpublished"),
    })
}

/// Saves the draft of a script that still has the revision `rev`, with its
/// name (and for a button or a component its internal name; empty: as it
/// is) and, for a component, its other parts. Returns the script
/// afterwards. For administrators of the workspace.
#[allow(clippy::too_many_arguments)]
pub async fn save(
    conn: &mut PgConnection,
    workspace: i64,
    module: &Module,
    rev: i64,
    name: &str,
    internal_name: &str,
    source: &str,
    parts: &Parts,
) -> Result<Module, Error> {
    only_admins(conn, workspace).await?;
    let name = checked_name(name)?;
    let source = checked_source(source)?;
    let parts = checked_parts(module.kind, parts)?;
    let internal_name = match module.kind {
        kind if kind.named() => {
            button_name(
                conn,
                module.app_id,
                internal_name,
                &name,
                Some((module.id, &module.internal_name)),
            )
            .await?
        }
        _ => module.internal_name.clone(),
    };
    let saved = sqlx::query(
        "UPDATE meta.js_draft SET source = $3, template = $4, style = $5, props = $6, sandboxed = $7, \
                rev = rev + 1, updated_by = (SELECT meta.ctx_user()), \
                updated_at = now() WHERE module_id = $1 AND rev = $2",
    )
    .bind(module.id)
    .bind(rev)
    .bind(&source)
    .bind(&parts.template)
    .bind(&parts.style)
    .bind(&parts.props)
    .bind(parts.sandboxed)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    if saved.rows_affected() == 0 {
        let current: Option<i64> =
            sqlx::query_scalar("SELECT rev FROM meta.js_draft WHERE module_id = $1")
                .bind(module.id)
                .fetch_optional(&mut *conn)
                .await
                .map_err(internal)?;
        return Err(match current {
            Some(current) => Error::new(ErrorKind::Conflict, "script.stale").param("rev", current),
            None => no_script(&module.internal_name),
        });
    }
    sqlx::query("UPDATE meta.js_module SET name = $2, internal_name = $3 WHERE id = $1")
        .bind(module.id)
        .bind(&name)
        .bind(&internal_name)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    if name != module.name || internal_name != module.internal_name {
        announce(conn, workspace).await?;
    }
    find(conn, module.app_id, &internal_name).await
}

/// Publishes the draft as the next version, unless it is the version that
/// runs already. Returns the number of the version that runs afterwards.
/// For administrators of the workspace.
pub async fn publish(
    conn: &mut PgConnection,
    workspace: i64,
    module: &Module,
) -> Result<i32, Error> {
    let draft = draft(conn, workspace, module).await?;
    if !draft.unpublished {
        return Ok(module.published);
    }
    // The row of the module is locked, so two publishers get two numbers.
    let current: i32 =
        sqlx::query_scalar("SELECT published FROM meta.js_module WHERE id = $1 FOR UPDATE")
            .bind(module.id)
            .fetch_one(&mut *conn)
            .await
            .map_err(internal)?;
    let next = current + 1;
    sqlx::query(
        "INSERT INTO meta.js_version (module_id, workspace_id, version, source, template, style, props, \
                                      sandboxed, published_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, (SELECT meta.ctx_user()))",
    )
    .bind(module.id)
    .bind(workspace)
    .bind(next)
    .bind(&draft.source)
    .bind(&draft.parts.template)
    .bind(&draft.parts.style)
    .bind(&draft.parts.props)
    .bind(draft.parts.sandboxed)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    sqlx::query("UPDATE meta.js_module SET published = $2 WHERE id = $1")
        .bind(module.id)
        .bind(next)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    announce(conn, workspace).await?;
    Ok(next)
}

/// The published versions of a script, newest first, without their source.
pub async fn versions(conn: &mut PgConnection, module: &Module) -> Result<Vec<Version>, Error> {
    let rows = sqlx::query(
        "SELECT v.version, ''::text AS source, ''::text AS template, ''::text AS style, \
                '{}'::text[] AS props, v.sandboxed, v.published_at, \
                coalesce((SELECT m.display_name FROM meta.workspace_members(v.workspace_id) m \
                          WHERE m.user_id = v.published_by), '') AS published_by \
         FROM meta.js_version v WHERE v.module_id = $1 ORDER BY v.version DESC",
    )
    .bind(module.id)
    .fetch_all(conn)
    .await
    .map_err(internal)?;
    Ok(rows.iter().map(version_of).collect())
}

fn version_of(row: &sqlx::postgres::PgRow) -> Version {
    Version {
        version: row.get("version"),
        source: row.get("source"),
        parts: parts_of(row),
        published_at: row.get("published_at"),
        published_by: row.get("published_by"),
    }
}

/// One published version of a script; `None` for the one that runs.
pub async fn version(
    conn: &mut PgConnection,
    module: &Module,
    number: Option<i32>,
) -> Result<Version, Error> {
    let number = number.unwrap_or(module.published);
    let row = sqlx::query(
        "SELECT v.version, v.source, v.template, v.style, v.props, v.sandboxed, v.published_at, \
                coalesce((SELECT m.display_name FROM meta.workspace_members(v.workspace_id) m \
                          WHERE m.user_id = v.published_by), '') AS published_by \
         FROM meta.js_version v WHERE v.module_id = $1 AND v.version = $2",
    )
    .bind(module.id)
    .bind(number)
    .fetch_optional(conn)
    .await
    .map_err(internal)?;
    row.as_ref()
        .map(version_of)
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "script.not_published"))
}

/// Makes a published version the draft again. For administrators.
pub async fn back_to(
    conn: &mut PgConnection,
    workspace: i64,
    module: &Module,
    number: i32,
) -> Result<(), Error> {
    only_admins(conn, workspace).await?;
    let old = version(conn, module, Some(number)).await?;
    sqlx::query(
        "UPDATE meta.js_draft SET source = $2, template = $3, style = $4, props = $5, sandboxed = $6, \
                rev = rev + 1, updated_by = (SELECT meta.ctx_user()), updated_at = now() \
         WHERE module_id = $1",
    )
    .bind(module.id)
    .bind(&old.source)
    .bind(&old.parts.template)
    .bind(&old.parts.style)
    .bind(&old.parts.props)
    .bind(old.parts.sandboxed)
    .execute(conn)
    .await
    .map_err(internal)?;
    Ok(())
}

/// Deletes a script with its draft and versions. Buttons that name it
/// stay, and say so when they are pressed. For administrators.
pub async fn delete(conn: &mut PgConnection, workspace: i64, module: &Module) -> Result<(), Error> {
    only_admins(conn, workspace).await?;
    sqlx::query("DELETE FROM meta.js_module WHERE id = $1")
        .bind(module.id)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    announce(conn, workspace).await
}
