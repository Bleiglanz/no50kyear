// SPDX-License-Identifier: MIT OR Apache-2.0

//! Read-only public links to a view (plan 5.7, PROGRESS Q128): the row of
//! `meta.public_link` and the policy of its own on its table.
//!
//! ```text
//! nx_link_<id>  SELECT  USING ((SELECT meta.ctx_link()) = <id> AND <filter>)
//! ```
//!
//! The filter is the view's, copied when the link is made, and may name
//! only fields of the table's own row: no way through links to other
//! tables and no rollup, so that the policy reads no other table — it can
//! neither lead back to its table (ADR 2 §10) nor show more than the row.
//! A field the filter names cannot be renamed, retyped or trashed while
//! the link is there, as with rules. The policies are made anew with the
//! rules' (`rules::refresh`); one whose filter does not compile any more
//! is left out, and the link shows nothing.
//!
//! The principal of a link (`meta.usr` of kind `public_link`) and its
//! token are made by `no50kyear-auth` before, and ended after, what is done
//! here: without the row and the policy the token reads nothing.

use super::*;
use chrono::{DateTime, Utc};
use no50kyear_core::catalog::{Table, TableState, WorkspaceCatalog};
use no50kyear_core::expr::Expr;
use no50kyear_core::share::{LABEL_MAX, LINK_DEF_VERSION, LINKS_MAX, LinkDef, shown_by_link};
use no50kyear_query::expr::{Scope, Session, compile_for_policy, names_field, references};
use uuid::Uuid;

/// A link as it is asked for.
#[derive(Debug, Clone)]
pub struct ShareInput {
    /// Internal names of the table and of the view.
    pub table: String,
    pub view: String,
    /// What the administrators call it; empty: the view's name.
    pub label: String,
    /// None: until it is revoked.
    pub expires_at: Option<DateTime<Utc>>,
    /// Whether the file fields of the view are shown, with their files.
    pub files: bool,
    /// Whether the link also gives its records as CSV and JSON.
    pub data: bool,
    /// The link's principal: a `public_link` user with its session in this
    /// workspace, made by `no50kyear_auth::Auth::create_link_principal`.
    pub user: Uuid,
}

fn policy_name(link: i64) -> String {
    format!("nx_link_{link}")
}

fn every_field(table: &Table) -> Vec<&no50kyear_core::catalog::Field> {
    table
        .fields
        .iter()
        .filter(|f| {
            f.state == no50kyear_core::catalog::FieldState::Active && f.physical_column.is_some()
        })
        .collect()
}

/// Whether a filter reads the table's own row alone: no other table, no
/// rollup (which reads other tables).
fn own_row(expr: &Expr, table: &Table, catalog: &WorkspaceCatalog) -> bool {
    let mut others = Vec::new();
    references(expr, table, catalog, &mut others);
    others.is_empty()
        && !table
            .fields
            .iter()
            .filter(|f| f.settings.rollup.is_some())
            .any(|f| names_field(expr, table, catalog, f.id))
}

/// The policy condition of a link's filter; None if there is none, Err if
/// it cannot be one.
fn compiled(
    catalog: &WorkspaceCatalog,
    table: &Table,
    filter: Option<&Value>,
) -> Result<Option<String>, ()> {
    let Some(filter) = filter else {
        return Ok(None);
    };
    let expr: Expr = serde_json::from_value(filter.clone()).map_err(|_| ())?;
    if !own_row(&expr, table, catalog) {
        return Err(());
    }
    let scope = Scope {
        schema: &catalog.workspace.schema_name,
        catalog,
        fields: &every_field,
    };
    compile_for_policy(&expr, table, &scope, &Session::of(catalog.workspace.id))
        .map(Some)
        .map_err(|_| ())
}

fn create_policy(schema: &str, table: &Table, link: i64, condition: Option<&str>) -> String {
    let mut using = format!("(SELECT meta.ctx_link()) = {link}");
    if let Some(condition) = condition {
        using.push_str(&format!(" AND ({condition})"));
    }
    format!(
        "CREATE POLICY {} ON {schema}.{} FOR SELECT TO no50kyear_app USING ({using})",
        policy_name(link),
        table.physical_name
    )
}

/// The statements that make the policies of a table's links anew: every
/// `nx_link_*` policy there is goes, and one comes for each link whose
/// filter still compiles.
pub(super) async fn statements(
    work: &mut Work,
    catalog: &WorkspaceCatalog,
    table: &Table,
) -> Result<Vec<String>, Error> {
    let schema = &catalog.workspace.schema_name;
    let there: Vec<String> = sqlx::query_scalar(
        "SELECT policyname::text FROM pg_policies WHERE schemaname = $1 AND tablename = $2 \
         AND policyname LIKE 'nx\\_link\\_%' ORDER BY 1",
    )
    .bind(schema)
    .bind(&table.physical_name)
    .fetch_all(&mut *work.tx)
    .await
    .map_err(internal)?;
    let mut out: Vec<String> = there
        .iter()
        .filter(|name| name[8..].bytes().all(|b| b.is_ascii_digit()))
        .map(|name| {
            format!(
                "DROP POLICY IF EXISTS {name} ON {schema}.{}",
                table.physical_name
            )
        })
        .collect();
    let links: Vec<(i64, Value)> =
        sqlx::query_as("SELECT id, def FROM meta.public_link WHERE tbl_id = $1 ORDER BY id")
            .bind(table.id)
            .fetch_all(&mut *work.tx)
            .await
            .map_err(internal)?;
    for (id, def) in links {
        let Ok(def) = serde_json::from_value::<LinkDef>(def) else {
            continue;
        };
        if let Ok(condition) = compiled(catalog, table, def.filter.as_ref()) {
            out.push(create_policy(schema, table, id, condition.as_deref()));
        }
    }
    Ok(out)
}

/// The link whose filter names a field, by its name, if any does: such a
/// field cannot be renamed, change its type or go.
pub(super) async fn names(work: &mut Work, field: i64) -> Result<Option<String>, Error> {
    let catalog = rules::catalog(work).await?;
    let links: Vec<(i64, String, Value)> = sqlx::query_as(
        "SELECT tbl_id, label, def FROM meta.public_link WHERE workspace_id = $1 ORDER BY id",
    )
    .bind(work.workspace)
    .fetch_all(&mut *work.tx)
    .await
    .map_err(internal)?;
    for (table, label, def) in links {
        let (Some(table), Ok(def)) = (
            catalog.table_by_id(table),
            serde_json::from_value::<LinkDef>(def),
        ) else {
            continue;
        };
        let Some(expr) = def
            .filter
            .and_then(|f| serde_json::from_value::<Expr>(f).ok())
        else {
            continue;
        };
        if names_field(&expr, table, &catalog, field) {
            return Ok(Some(label));
        }
    }
    Ok(None)
}

pub(super) fn used_in_link(link: &str) -> Error {
    Error::new(ErrorKind::Conflict, "field.used_in_link").param("link", link)
}

/// Makes a public link to a view: its row and its policy, in one
/// transaction. For administrators of the workspace. Returns its id.
pub async fn share(
    db: &Db,
    who: &Principal,
    workspace: i64,
    input: &ShareInput,
) -> Result<i64, Error> {
    let mut work = Work::start(db, who, workspace).await?;
    let catalog = rules::catalog(&mut work).await?;
    let table = catalog
        .table(&input.table)
        .filter(|t| t.state == TableState::Active)
        .ok_or_else(|| no_table(&input.table))?;
    let view = catalog
        .view(table.id, &input.view)
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "view.not_found"))?;
    let label = input.label.trim();
    let label = if label.is_empty() {
        view.name.as_str()
    } else {
        label
    };
    if label.chars().count() > LABEL_MAX || label.chars().any(char::is_control) {
        return Err(one(FieldError::new("label", "link.label_not_valid")));
    }
    if input.expires_at.is_some_and(|at| at <= Utc::now()) {
        return Err(one(FieldError::new("expires", "link.expiry_not_valid")));
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM meta.public_link WHERE tbl_id = $1")
        .bind(table.id)
        .fetch_one(&mut *work.tx)
        .await
        .map_err(internal)?;
    if count as usize >= LINKS_MAX {
        return Err(Error::new(ErrorKind::Conflict, "link.too_many"));
    }
    // The principal must be a link's, of this workspace, and have no link yet.
    let fit: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM meta.usr u JOIN meta.session s ON s.user_id = u.id \
           WHERE u.id = $1 AND u.kind = 'public_link' AND s.kind = 'public_link' AND s.workspace_id = $2) \
         AND NOT EXISTS (SELECT FROM meta.public_link WHERE user_id = $1)",
    )
    .bind(input.user)
    .bind(workspace)
    .fetch_one(&mut *work.tx)
    .await
    .map_err(internal)?;
    if !fit {
        return Err(Error::new(ErrorKind::BadRequest, "request.not_valid"));
    }

    // What it shows: the view's columns that a link may show, its order
    // by those, its filter.
    let saved = view.definition();
    let named: Vec<&no50kyear_core::catalog::Field> = if saved.columns.is_empty() {
        table.fields.iter().collect()
    } else {
        saved
            .columns
            .iter()
            .filter_map(|c| table.field(&c.field))
            .collect()
    };
    let columns: Vec<i64> = named
        .iter()
        .filter(|f| shown_by_link(f, input.files))
        .map(|f| f.id)
        .collect();
    if columns.is_empty() {
        return Err(Error::new(ErrorKind::Conflict, "link.no_fields"));
    }
    let sort = saved
        .sort
        .iter()
        .filter_map(|s| table.field(&s.field).map(|f| (f.id, s.desc)))
        .filter(|(id, _)| columns.contains(id))
        .collect();
    let condition = compiled(&catalog, table, saved.filter.as_ref())
        .map_err(|()| Error::new(ErrorKind::Conflict, "link.filter_not_own"))?;
    let def = LinkDef {
        v: LINK_DEF_VERSION,
        columns,
        sort,
        filter: saved.filter.clone(),
        data: input.data,
    };
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO meta.public_link (workspace_id, tbl_id, view_id, user_id, label, def, files, expires_at, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING id",
    )
    .bind(workspace)
    .bind(table.id)
    .bind(view.id)
    .bind(input.user)
    .bind(label)
    .bind(serde_json::to_value(&def).map_err(Error::internal)?)
    .bind(input.files)
    .bind(input.expires_at)
    .bind(work.actor.user_id)
    .fetch_one(&mut *work.tx)
    .await
    .map_err(internal)?;
    let schema = catalog.workspace.schema_name.clone();
    work.run(
        Class::Instant,
        create_policy(&schema, table, id, condition.as_deref()),
    )
    .await?;
    structure::audit(
        &mut work.tx,
        &work.actor,
        Some(catalog.workspace.organization_id),
        Some(workspace),
        "public_link.created",
        json!({ "link": id, "table": table.internal_name, "view": view.internal_name, "files": input.files }),
    )
    .await?;
    work.tx.commit().await.map_err(internal)?;
    Ok(id)
}

/// Ends a public link: its policy and its row go. Returns its principal,
/// whose token `no50kyear_auth::Auth::end_link_principal` ends next. For
/// administrators of the workspace.
pub async fn unshare(db: &Db, who: &Principal, workspace: i64, link: i64) -> Result<Uuid, Error> {
    let mut work = Work::start(db, who, workspace).await?;
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT l.user_id, t.physical_name FROM meta.public_link l JOIN meta.tbl t ON t.id = l.tbl_id \
         WHERE l.id = $1 AND l.workspace_id = $2",
    )
    .bind(link)
    .bind(workspace)
    .fetch_optional(&mut *work.tx)
    .await
    .map_err(internal)?;
    let Some((user, physical)) = row else {
        return Err(Error::new(ErrorKind::NotFound, "link.not_found"));
    };
    if !is_physical_table(&physical) {
        return Err(Error::new(ErrorKind::NotFound, "link.not_found"));
    }
    let schema = work.schema.clone();
    work.run(
        Class::Instant,
        format!(
            "DROP POLICY IF EXISTS {} ON {schema}.{physical}",
            policy_name(link)
        ),
    )
    .await?;
    sqlx::query("DELETE FROM meta.public_link WHERE id = $1")
        .bind(link)
        .execute(&mut *work.tx)
        .await
        .map_err(internal)?;
    let organization: i64 =
        sqlx::query_scalar("SELECT organization_id FROM meta.workspace WHERE id = $1")
            .bind(workspace)
            .fetch_one(&mut *work.tx)
            .await
            .map_err(internal)?;
    structure::audit(
        &mut work.tx,
        &work.actor,
        Some(organization),
        Some(workspace),
        "public_link.revoked",
        json!({ "link": link }),
    )
    .await?;
    work.tx.commit().await.map_err(internal)?;
    Ok(user)
}
