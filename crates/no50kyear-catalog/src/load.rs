// SPDX-License-Identifier: MIT OR Apache-2.0

//! Reads the catalog rows of one workspace and builds the typed catalog.
//!
//! Runs on the caller's connection. As `no50kyear_app` the policies of `meta`
//! decide what is visible: a session that is not a member gets `None`.

use no50kyear_core::catalog::*;
use no50kyear_core::document::Opaque;
use serde_json::Value;
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use std::fmt;

#[derive(Debug)]
pub enum LoadError {
    Database(sqlx::Error),
    /// The rows do not fit together or hold a value this release does not know.
    Catalog(CatalogError),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadError::Database(e) => write!(f, "database error: {e}"),
            LoadError::Catalog(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for LoadError {}

impl From<sqlx::Error> for LoadError {
    fn from(e: sqlx::Error) -> Self {
        LoadError::Database(e)
    }
}

impl From<CatalogError> for LoadError {
    fn from(e: CatalogError) -> Self {
        LoadError::Catalog(e)
    }
}

fn unknown(object: String, column: &str, value: &str) -> CatalogError {
    CatalogError {
        object,
        problem: format!("unknown {column} \"{value}\""),
    }
}

/// A text column that must be one of the values of an enum.
macro_rules! parse {
    ($ty:ident, $row:expr, $column:literal, $object:expr) => {{
        let text: String = $row.get($column);
        $ty::parse(&text).ok_or_else(|| unknown($object, $column, &text))?
    }};
}

fn expr(object: &str, value: Option<Value>) -> Result<Option<StoredExpr>, CatalogError> {
    value.as_ref().map(|v| read_document(object, v)).transpose()
}

/// Loads the workspace, or `None` if it does not exist or the session may not see it.
pub async fn load(
    conn: &mut PgConnection,
    workspace_id: i64,
) -> Result<Option<WorkspaceCatalog>, LoadError> {
    let Some(w) = sqlx::query(
        "SELECT id, organization_id, name, internal_name::text, schema_name, state, structure_rev, settings \
         FROM meta.workspace WHERE id = $1",
    )
    .bind(workspace_id)
    .fetch_optional(&mut *conn)
    .await?
    else {
        return Ok(None);
    };
    let what = format!("workspace {workspace_id}");
    let workspace = Workspace {
        id: w.get("id"),
        organization_id: w.get("organization_id"),
        name: w.get("name"),
        internal_name: w.get("internal_name"),
        schema_name: w.get("schema_name"),
        state: parse!(WorkspaceState, w, "state", what.clone()),
        structure_rev: w.get("structure_rev"),
        settings: read_document(&what, &w.get::<Value, _>("settings"))?,
    };

    let mut parts = Parts::default();

    for r in sqlx::query(
        "SELECT id, name, internal_name::text, icon, color, position, hidden, access_roles::text[] AS access_roles, nav_hidden \
         FROM meta.app WHERE workspace_id = $1",
    )
    .bind(workspace_id)
    .fetch_all(&mut *conn)
    .await?
    {
        parts.apps.push(App {
            id: r.get("id"),
            name: r.get("name"),
            internal_name: r.get("internal_name"),
            icon: r.get("icon"),
            color: r.get("color"),
            position: r.get("position"),
            hidden: r.get("hidden"),
            access_roles: r.get("access_roles"),
            nav_hidden: r.get("nav_hidden"),
        });
    }

    for r in sqlx::query(
        "SELECT id, app_id, name, internal_name::text, physical_name, icon, position, state, display_field_id, settings \
         FROM meta.tbl WHERE workspace_id = $1",
    )
    .bind(workspace_id)
    .fetch_all(&mut *conn)
    .await?
    {
        let id: i64 = r.get("id");
        let what = format!("table {id}");
        parts.tables.push(Table {
            id,
            app_id: r.get("app_id"),
            name: r.get("name"),
            internal_name: r.get("internal_name"),
            physical_name: r.get("physical_name"),
            icon: r.get("icon"),
            position: r.get("position"),
            state: parse!(TableState, r, "state", what.clone()),
            display_field_id: r.get("display_field_id"),
            settings: read_document(&what, &r.get::<Value, _>("settings"))?,
            fields: Vec::new(),
        });
    }

    for r in sqlx::query(
        "SELECT id, tbl_id, name, internal_name::text, physical_column, type, position, state, required, unique_values, \
                indexed, searchable, default_value, settings, readable_roles::text[] AS readable_roles, \
                writable_roles::text[] AS writable_roles, relation_id, relation_side::text AS relation_side, \
                target_tbl_id, replaces_field_id \
         FROM meta.field WHERE workspace_id = $1",
    )
    .bind(workspace_id)
    .fetch_all(&mut *conn)
    .await?
    {
        parts.fields.push(field(&r)?);
    }

    for r in sqlx::query(
        "SELECT id, kind, on_delete, junction_name FROM meta.relation WHERE workspace_id = $1",
    )
    .bind(workspace_id)
    .fetch_all(&mut *conn)
    .await?
    {
        let id: i64 = r.get("id");
        let what = format!("relation {id}");
        parts.relations.push(Relation {
            id,
            kind: parse!(RelationKind, r, "kind", what.clone()),
            on_delete: parse!(OnDelete, r, "on_delete", what.clone()),
            junction_name: r.get("junction_name"),
        });
    }

    for r in sqlx::query(
        "SELECT id, field_id, label, color, icon, position, archived FROM meta.choice_option WHERE workspace_id = $1",
    )
    .bind(workspace_id)
    .fetch_all(&mut *conn)
    .await?
    {
        parts.choice_options.push(ChoiceOption {
            id: r.get("id"),
            field_id: r.get("field_id"),
            label: r.get("label"),
            color: r.get("color"),
            icon: r.get("icon"),
            position: r.get("position"),
            archived: r.get("archived"),
        });
    }

    for r in sqlx::query(
        "SELECT tbl_id, action, roles::text[] AS roles, condition, after_condition \
         FROM meta.permission_rule WHERE workspace_id = $1",
    )
    .bind(workspace_id)
    .fetch_all(&mut *conn)
    .await?
    {
        let tbl_id: i64 = r.get("tbl_id");
        let what = format!("rule of table {tbl_id}");
        parts.rules.push(PermissionRule {
            tbl_id,
            action: parse!(Action, r, "action", what.clone()),
            roles: r.get("roles"),
            condition: expr(&what, r.get("condition"))?,
            after_condition: expr(&what, r.get("after_condition"))?,
        });
    }

    for r in sqlx::query(
        "SELECT id, tbl_id, name, internal_name::text, kind, position, is_default, def, rev \
         FROM meta.view WHERE workspace_id = $1",
    )
    .bind(workspace_id)
    .fetch_all(&mut *conn)
    .await?
    {
        let id: i64 = r.get("id");
        let what = format!("view {id}");
        parts.views.push(View {
            id,
            tbl_id: r.get("tbl_id"),
            name: r.get("name"),
            internal_name: r.get("internal_name"),
            kind: parse!(ViewKind, r, "kind", what.clone()),
            position: r.get("position"),
            is_default: r.get("is_default"),
            def: Opaque::read("view definition", &r.get::<Value, _>("def")).map_err(|e| {
                CatalogError {
                    object: what.clone(),
                    problem: e.to_string(),
                }
            })?,
            rev: r.get("rev"),
        });
    }

    for r in sqlx::query(
        "SELECT id, tbl_id, name, is_default, def, rev FROM meta.form_layout WHERE workspace_id = $1 ORDER BY id",
    )
    .bind(workspace_id)
    .fetch_all(&mut *conn)
    .await?
    {
        let id: i64 = r.get("id");
        let what = format!("form layout {id}");
        parts.forms.push(FormLayout {
            id,
            tbl_id: r.get("tbl_id"),
            name: r.get("name"),
            is_default: r.get("is_default"),
            def: Opaque::read("form layout", &r.get::<Value, _>("def")).map_err(|e| {
                CatalogError {
                    object: what.clone(),
                    problem: e.to_string(),
                }
            })?,
            rev: r.get("rev"),
        });
    }

    for r in sqlx::query(
        "SELECT id, tbl_id, name, internal_name::text, position, roles::text[] AS roles, def, rev \
         FROM meta.print_layout WHERE workspace_id = $1 ORDER BY id",
    )
    .bind(workspace_id)
    .fetch_all(&mut *conn)
    .await?
    {
        let id: i64 = r.get("id");
        let what = format!("print layout {id}");
        parts.prints.push(PrintLayout {
            id,
            tbl_id: r.get("tbl_id"),
            name: r.get("name"),
            internal_name: r.get("internal_name"),
            position: r.get("position"),
            roles: r.get("roles"),
            def: Opaque::read("print layout", &r.get::<Value, _>("def")).map_err(|e| {
                CatalogError {
                    object: what.clone(),
                    problem: e.to_string(),
                }
            })?,
            rev: r.get("rev"),
        });
    }

    // Outbound webhooks (migration 27): never the secret.
    for r in sqlx::query(
        "SELECT id, name, internal_name::text, url FROM meta.webhook WHERE workspace_id = $1 ORDER BY lower(name), id",
    )
    .bind(workspace_id)
    .fetch_all(&mut *conn)
    .await?
    {
        parts.webhooks.push(no50kyear_core::catalog::Webhook {
            id: r.get("id"),
            name: r.get("name"),
            internal_name: r.get("internal_name"),
            url: r.get("url"),
        });
    }

    // Connections (migration 37): never the credentials. A definition that
    // does not read (written by a later program) leaves the connection out.
    for r in sqlx::query(
        "SELECT id, name, internal_name::text, definition, roles::text[] AS roles FROM meta.connection \
         WHERE workspace_id = $1 ORDER BY lower(name), id",
    )
    .bind(workspace_id)
    .fetch_all(&mut *conn)
    .await?
    {
        let Ok(def) = serde_json::from_value(r.get("definition")) else {
            continue;
        };
        parts.connections.push(no50kyear_core::catalog::Connection {
            id: r.get("id"),
            name: r.get("name"),
            internal_name: r.get("internal_name"),
            def,
            roles: r.get("roles"),
        });
    }

    // Syncs of tables (migration 39): a definition that does not read is
    // left out.
    for r in sqlx::query(
        "SELECT id, tbl_id, def, enabled FROM meta.sync WHERE workspace_id = $1 ORDER BY id",
    )
    .bind(workspace_id)
    .fetch_all(&mut *conn)
    .await?
    {
        let Ok(def) = serde_json::from_value(r.get("def")) else {
            continue;
        };
        parts.syncs.push(no50kyear_core::catalog::Sync {
            id: r.get("id"),
            tbl_id: r.get("tbl_id"),
            def,
            enabled: r.get("enabled"),
        });
    }

    for r in sqlx::query(
        "SELECT id, tbl_id, name, internal_name::text, position, enabled, run_as, def, version, rev \
         FROM meta.automation WHERE workspace_id = $1 ORDER BY id",
    )
    .bind(workspace_id)
    .fetch_all(&mut *conn)
    .await?
    {
        let id: i64 = r.get("id");
        let what = format!("automation {id}");
        let run_as: String = r.get("run_as");
        parts.automations.push(Automation {
            id,
            tbl_id: r.get("tbl_id"),
            name: r.get("name"),
            internal_name: r.get("internal_name"),
            position: r.get("position"),
            enabled: r.get("enabled"),
            run_as: RunAs::parse(&run_as).ok_or_else(|| CatalogError {
                object: what.clone(),
                problem: format!("unknown run_as {run_as}"),
            })?,
            def: Opaque::read("automation", &r.get::<Value, _>("def")).map_err(|e| {
                CatalogError {
                    object: what.clone(),
                    problem: e.to_string(),
                }
            })?,
            version: r.get("version"),
            rev: r.get("rev"),
        });
    }

    for r in sqlx::query(
        "SELECT m.id, m.app_id, m.kind, m.name, m.internal_name::text, m.published, \
                coalesce(v.props, '{}') AS props, coalesce(v.sandboxed, false) AS sandboxed \
         FROM meta.js_module m \
         LEFT JOIN meta.js_version v ON v.module_id = m.id AND v.version = m.published \
         WHERE m.workspace_id = $1 ORDER BY m.id",
    )
    .bind(workspace_id)
    .fetch_all(&mut *conn)
    .await?
    {
        parts.scripts.push(Script {
            id: r.get("id"),
            app_id: r.get("app_id"),
            kind: r.get("kind"),
            name: r.get("name"),
            internal_name: r.get("internal_name"),
            published: r.get("published"),
            props: r.get("props"),
            sandboxed: r.get("sandboxed"),
        });
    }

    for r in sqlx::query(
        "SELECT id, app_id, name, internal_name::text, position, hidden, roles::text[] AS roles, rev \
         FROM meta.page WHERE workspace_id = $1 ORDER BY app_id, position, id",
    )
    .bind(workspace_id)
    .fetch_all(&mut *conn)
    .await?
    {
        parts.pages.push(Page {
            id: r.get("id"),
            app_id: r.get("app_id"),
            name: r.get("name"),
            internal_name: r.get("internal_name"),
            position: r.get("position"),
            hidden: r.get("hidden"),
            roles: r.get("roles"),
            rev: r.get("rev"),
        });
    }

    for r in sqlx::query("SELECT object_kind, object_id, locale, label FROM meta.translation WHERE workspace_id = $1")
        .bind(workspace_id)
        .fetch_all(&mut *conn)
        .await?
    {
        let object_id: i64 = r.get("object_id");
        let what = format!("translation of {object_id}");
        parts.translations.push(Translation {
            object: parse!(Labelled, r, "object_kind", what.clone()),
            object_id,
            locale: parse!(Locale, r, "locale", what.clone()),
            label: r.get("label"),
        });
    }

    Ok(Some(WorkspaceCatalog::build(workspace, parts)?))
}

fn field(r: &PgRow) -> Result<Field, CatalogError> {
    let id: i64 = r.get("id");
    let what = format!("field {id}");
    let link = match (
        r.get::<Option<i64>, _>("relation_id"),
        r.get::<Option<String>, _>("relation_side"),
        r.get::<Option<i64>, _>("target_tbl_id"),
    ) {
        (Some(relation_id), Some(side), Some(target_tbl_id)) => Some(Link {
            relation_id,
            side: RelationSide::parse(&side)
                .ok_or_else(|| unknown(what.clone(), "relation_side", &side))?,
            target_tbl_id,
        }),
        _ => None,
    };
    Ok(Field {
        id,
        tbl_id: r.get("tbl_id"),
        name: r.get("name"),
        internal_name: r.get("internal_name"),
        physical_column: r.get("physical_column"),
        ty: parse!(FieldType, r, "type", what.clone()),
        position: r.get("position"),
        state: parse!(FieldState, r, "state", what.clone()),
        required: r.get("required"),
        unique_values: r.get("unique_values"),
        indexed: r.get("indexed"),
        searchable: r.get("searchable"),
        default_value: r.get("default_value"),
        settings: read_document(&what, &r.get::<Value, _>("settings"))?,
        readable_roles: r.get("readable_roles"),
        writable_roles: r.get("writable_roles"),
        link,
        replaces_field_id: r.get("replaces_field_id"),
    })
}
