// SPDX-License-Identifier: MIT OR Apache-2.0

//! Pages of an app and their components (plan 5.4): made, arranged and
//! changed by the administrators of the workspace, read by its members.
//!
//! Everything runs on the caller's transaction, so row-level security
//! decides (migration 19); the checks here say so first, with a message.
//! The settings of a component are checked against the catalog when they
//! are saved — its table is one of the app, its view one of the table, its
//! fields and its script are there — and are read again with care when the
//! page is shown, since all of them can be renamed or removed afterwards.
//! What a component shows of records is read as the visitor, through the
//! same services as the views (`Records::page`, `Records::groups`).

use crate::prints::checked_roles;
use crate::{forbidden, internal};
use no50kyear_core::catalog::{
    Aggregate, FieldState, FieldType, Table, TableState, WorkspaceCatalog, internal_name_from,
    is_internal_name,
};
use no50kyear_core::document::{decode, encode};
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use no50kyear_core::page::{
    COLUMNS, COMPONENTS_MAX, ComponentDef, DEPTH_MAX, FILTERS_MAX, Kind, LABEL_MAX, PAGES_MAX,
    ROWS_MAX, SECTIONS_MAX, TEXT_MAX, text_ok,
};
use serde_json::Value as Json;
use sqlx::{PgConnection, Row};

/// The tests a page parameter can filter with: those of the filter forms
/// that compare with one value.
pub const PARAM_TESTS: [&str; 9] = [
    "eq",
    "ne",
    "contains",
    "starts_with",
    "lt",
    "le",
    "gt",
    "ge",
    "has_any",
];

/// What a page is made or changed with.
#[derive(Debug, Clone, Default)]
pub struct PageInput {
    pub name: String,
    /// Empty: made from the name (for a new page) or left as it is.
    pub internal_name: String,
    pub hidden: bool,
    /// Who may open it: none, everyone of the app; empty, administrators.
    pub roles: Option<Vec<String>>,
}

/// A component as it is stored.
#[derive(Debug, Clone, PartialEq)]
pub struct Component {
    pub id: i64,
    pub parent: Option<i64>,
    /// Which tab or section of the parent holds it.
    pub slot: i32,
    pub position: i32,
    /// Columns of the twelve of its grid.
    pub width: i32,
    pub kind: Kind,
    pub def: ComponentDef,
    pub rev: i64,
}

/// Where a component is put.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub parent: Option<i64>,
    pub slot: i32,
    /// Its index among the components there; past the end, the last.
    pub index: usize,
}

fn bad(problem: FieldError) -> Error {
    Error::not_valid(vec![problem])
}

fn no_page() -> Error {
    Error::new(ErrorKind::NotFound, "page.not_found")
}

fn no_component() -> Error {
    Error::new(ErrorKind::NotFound, "component.not_found")
}

async fn only_admins(conn: &mut PgConnection, workspace: i64) -> Result<(), Error> {
    let admin: bool = sqlx::query_scalar("SELECT $1 = ANY (meta.ctx_admin_workspaces())")
        .bind(workspace)
        .fetch_one(conn)
        .await
        .map_err(internal)?;
    if admin { Ok(()) } else { Err(forbidden()) }
}

async fn announce(conn: &mut PgConnection, workspace: i64) -> Result<(), Error> {
    sqlx::query("SELECT meta.announce_definitions($1)")
        .bind(workspace)
        .execute(conn)
        .await
        .map_err(internal)?;
    Ok(())
}

fn checked_name(name: &str) -> Result<String, Error> {
    let name = name.trim();
    if name.is_empty() || !text_ok(name, LABEL_MAX, false) {
        return Err(bad(FieldError::new("name", "structure.name_not_valid")));
    }
    Ok(name.to_string())
}

async fn name_taken(conn: &mut PgConnection, app_id: i64, name: &str) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM meta.page WHERE app_id = $1 AND internal_name = $2)",
    )
    .bind(app_id)
    .bind(name)
    .fetch_one(conn)
    .await
    .map_err(internal)
}

async fn internal_name(
    conn: &mut PgConnection,
    app_id: i64,
    given: &str,
    name: &str,
    current: Option<&str>,
) -> Result<String, Error> {
    let given = given.trim();
    if given.is_empty() {
        if let Some(current) = current {
            return Ok(current.to_string());
        }
        let base = internal_name_from(name, "page");
        let mut candidate = base.clone();
        let mut n = 2;
        while name_taken(conn, app_id, &candidate).await? {
            let suffix = format!("_{n}");
            candidate = format!("{}{suffix}", &base[..base.len().min(63 - suffix.len())]);
            n += 1;
        }
        return Ok(candidate);
    }
    if Some(given) == current {
        return Ok(given.to_string());
    }
    if !is_internal_name(given) {
        return Err(bad(FieldError::new(
            "internal_name",
            "structure.internal_name_not_valid",
        )));
    }
    if name_taken(conn, app_id, given).await? {
        return Err(bad(FieldError::new(
            "internal_name",
            "structure.internal_name_taken",
        )));
    }
    Ok(given.to_string())
}

/// A new page of an app, last among its pages. Returns its internal name.
pub async fn create_page(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    app_id: i64,
    input: &PageInput,
) -> Result<String, Error> {
    let workspace = catalog.workspace.id;
    only_admins(conn, workspace).await?;
    let name = checked_name(&input.name)?;
    let roles = checked_roles(conn, workspace, input.roles.as_deref()).await?;
    let existing: i64 = sqlx::query_scalar("SELECT count(*) FROM meta.page WHERE app_id = $1")
        .bind(app_id)
        .fetch_one(&mut *conn)
        .await
        .map_err(internal)?;
    if existing >= PAGES_MAX {
        return Err(Error::new(ErrorKind::Conflict, "page.too_many"));
    }
    let internal_name = internal_name(conn, app_id, &input.internal_name, &name, None).await?;
    sqlx::query(
        "INSERT INTO meta.page (workspace_id, app_id, name, internal_name, position, hidden, roles, updated_by) \
         VALUES ($1, $2, $3, $4, (SELECT coalesce(max(position), 0) + 1 FROM meta.page WHERE app_id = $2), \
                 $5, $6::meta.role_token[], (SELECT meta.ctx_user()))",
    )
    .bind(workspace)
    .bind(app_id)
    .bind(&name)
    .bind(&internal_name)
    .bind(input.hidden)
    .bind(roles)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    announce(conn, workspace).await?;
    Ok(internal_name)
}

/// Changes a page that still has the revision `rev`. Returns its internal
/// name afterwards.
pub async fn update_page(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    page: i64,
    rev: i64,
    input: &PageInput,
) -> Result<String, Error> {
    let workspace = catalog.workspace.id;
    only_admins(conn, workspace).await?;
    let current = catalog
        .pages_all()
        .find(|p| p.id == page)
        .ok_or_else(no_page)?;
    let name = checked_name(&input.name)?;
    let roles = checked_roles(conn, workspace, input.roles.as_deref()).await?;
    let internal_name = internal_name(
        conn,
        current.app_id,
        &input.internal_name,
        &name,
        Some(&current.internal_name),
    )
    .await?;
    let done = sqlx::query(
        "UPDATE meta.page SET name = $3, internal_name = $4, hidden = $5, roles = $6::meta.role_token[], \
                rev = rev + 1, updated_by = (SELECT meta.ctx_user()), updated_at = now() \
         WHERE id = $1 AND rev = $2",
    )
    .bind(page)
    .bind(rev)
    .bind(&name)
    .bind(&internal_name)
    .bind(input.hidden)
    .bind(roles)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    if done.rows_affected() == 0 {
        return Err(Error::new(ErrorKind::Conflict, "page.conflict"));
    }
    announce(conn, workspace).await?;
    Ok(internal_name)
}

/// Puts a page at `index` among the pages of its app.
pub async fn move_page(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    page: i64,
    index: usize,
) -> Result<(), Error> {
    let workspace = catalog.workspace.id;
    only_admins(conn, workspace).await?;
    let current = catalog
        .pages_all()
        .find(|p| p.id == page)
        .ok_or_else(no_page)?;
    let mut order: Vec<i64> = catalog
        .pages(current.app_id)
        .map(|p| p.id)
        .filter(|id| *id != page)
        .collect();
    order.insert(index.min(order.len()), page);
    sqlx::query(
        "UPDATE meta.page p SET position = o.n FROM unnest($1::bigint[]) WITH ORDINALITY AS o(id, n) \
         WHERE p.id = o.id AND p.position <> o.n",
    )
    .bind(&order)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    announce(conn, workspace).await
}

/// Removes a page and its components.
pub async fn delete_page(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    page: i64,
) -> Result<(), Error> {
    let workspace = catalog.workspace.id;
    only_admins(conn, workspace).await?;
    let done = sqlx::query("DELETE FROM meta.page WHERE id = $1 AND workspace_id = $2")
        .bind(page)
        .bind(workspace)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    if done.rows_affected() == 0 {
        return Err(no_page());
    }
    announce(conn, workspace).await
}

/// The components of a page, parents before what they hold, each level in
/// its order. A component whose settings do not read (written by a newer
/// release) comes with empty settings.
pub async fn components(conn: &mut PgConnection, page: i64) -> Result<Vec<Component>, Error> {
    let rows = sqlx::query(
        "SELECT id, parent_id, slot, position, width, kind, def, rev FROM meta.component \
         WHERE page_id = $1 ORDER BY slot, position, id",
    )
    .bind(page)
    .fetch_all(conn)
    .await
    .map_err(internal)?;
    let mut all: Vec<Component> = rows
        .iter()
        .filter_map(|r| {
            let kind = Kind::parse(r.get::<String, _>("kind").as_str())?;
            Some(Component {
                id: r.get("id"),
                parent: r.get("parent_id"),
                slot: r.get("slot"),
                position: r.get("position"),
                width: r.get("width"),
                kind,
                def: decode(&r.get::<Json, _>("def")).unwrap_or_default(),
                rev: r.get("rev"),
            })
        })
        .collect();
    // Parents first: each level after the one that holds it.
    let mut ordered = Vec::with_capacity(all.len());
    let mut level: Vec<Option<i64>> = vec![None];
    while !level.is_empty() && !all.is_empty() {
        let (now, rest): (Vec<Component>, Vec<Component>) =
            all.into_iter().partition(|c| level.contains(&c.parent));
        level = now.iter().map(|c| Some(c.id)).collect();
        ordered.extend(now);
        all = rest;
    }
    Ok(ordered)
}

/// One component of a page.
pub async fn component(conn: &mut PgConnection, page: i64, id: i64) -> Result<Component, Error> {
    components(conn, page)
        .await?
        .into_iter()
        .find(|c| c.id == id)
        .ok_or_else(no_component)
}

/// How deep a component stands: 1 on the page itself.
fn depth(all: &[Component], mut parent: Option<i64>) -> usize {
    let mut depth = 1;
    while let Some(id) = parent {
        depth += 1;
        parent = all.iter().find(|c| c.id == id).and_then(|c| c.parent);
        if depth > DEPTH_MAX + 1 {
            break;
        }
    }
    depth
}

/// Whether `inner` is `outer` or held in it, at any depth.
fn within(all: &[Component], inner: Option<i64>, outer: i64) -> bool {
    let mut at = inner;
    let mut steps = 0;
    while let Some(id) = at {
        if id == outer {
            return true;
        }
        at = all.iter().find(|c| c.id == id).and_then(|c| c.parent);
        steps += 1;
        if steps > DEPTH_MAX + 1 {
            return true;
        }
    }
    false
}

/// Checks that `place` is somewhere a component (of depth `levels`) can go.
fn check_place(all: &[Component], place: &Place, levels: usize) -> Result<(), Error> {
    let wrong = || Error::new(ErrorKind::BadRequest, "component.place_not_valid");
    match place.parent {
        None if place.slot != 0 => return Err(wrong()),
        None => {}
        Some(parent) => {
            let holder = all.iter().find(|c| c.id == parent).ok_or_else(wrong)?;
            let slots = holder.kind.slots(&holder.def) as i32;
            if !holder.kind.holds() || place.slot < 0 || place.slot >= slots {
                return Err(wrong());
            }
        }
    }
    if depth(all, place.parent) + levels - 1 > DEPTH_MAX {
        return Err(Error::new(ErrorKind::BadRequest, "component.too_deep"));
    }
    Ok(())
}

/// Writes the order of the components at a place, `moved` at its index.
async fn arrange(
    conn: &mut PgConnection,
    all: &[Component],
    moved: i64,
    place: &Place,
) -> Result<(), Error> {
    let mut order: Vec<i64> = all
        .iter()
        .filter(|c| c.parent == place.parent && c.slot == place.slot && c.id != moved)
        .map(|c| c.id)
        .collect();
    order.insert(place.index.min(order.len()), moved);
    sqlx::query(
        "UPDATE meta.component c SET position = o.n - 1, parent_id = $2, slot = $3 \
         FROM unnest($1::bigint[]) WITH ORDINALITY AS o(id, n) WHERE c.id = o.id",
    )
    .bind(&order)
    .bind(place.parent)
    .bind(place.slot)
    .execute(conn)
    .await
    .map_err(internal)?;
    Ok(())
}

async fn touch_page(conn: &mut PgConnection, page: i64) -> Result<(), Error> {
    sqlx::query("UPDATE meta.page SET updated_by = (SELECT meta.ctx_user()), updated_at = now() WHERE id = $1")
        .bind(page)
        .execute(conn)
        .await
        .map_err(internal)?;
    Ok(())
}

/// A new component of a kind, with the settings it starts with, at a place
/// of a page. Returns its id.
pub async fn add_component(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    page: i64,
    kind: Kind,
    place: &Place,
) -> Result<i64, Error> {
    let workspace = catalog.workspace.id;
    only_admins(conn, workspace).await?;
    catalog
        .pages_all()
        .find(|p| p.id == page)
        .ok_or_else(no_page)?;
    let all = components(conn, page).await?;
    if all.len() as i64 >= COMPONENTS_MAX {
        return Err(Error::new(ErrorKind::Conflict, "component.too_many"));
    }
    check_place(&all, place, 1)?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO meta.component (workspace_id, page_id, parent_id, slot, kind, def, updated_by) \
         VALUES ($1, $2, $3, $4, $5, $6, (SELECT meta.ctx_user())) RETURNING id",
    )
    .bind(workspace)
    .bind(page)
    .bind(place.parent)
    .bind(place.slot)
    .bind(kind.as_str())
    .bind(encode(&kind.starting()))
    .fetch_one(&mut *conn)
    .await
    .map_err(internal)?;
    arrange(conn, &all, id, place).await?;
    touch_page(conn, page).await?;
    Ok(id)
}

/// Puts a component somewhere else on its page: into another holder, or
/// at another index where it is.
pub async fn place_component(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    page: i64,
    id: i64,
    place: &Place,
) -> Result<(), Error> {
    only_admins(conn, catalog.workspace.id).await?;
    let all = components(conn, page).await?;
    let moved = all.iter().find(|c| c.id == id).ok_or_else(no_component)?;
    if within(&all, place.parent, id) {
        return Err(Error::new(
            ErrorKind::BadRequest,
            "component.place_not_valid",
        ));
    }
    // How many levels the moved component brings along.
    let levels = all
        .iter()
        .filter(|c| within(&all, Some(c.id), moved.id))
        .map(|c| depth(&all, Some(c.id)) - depth(&all, Some(moved.id)) + 1)
        .max()
        .unwrap_or(1);
    check_place(&all, place, levels)?;
    arrange(conn, &all, id, place).await?;
    touch_page(conn, page).await
}

/// Makes a component `width` columns wide.
pub async fn resize_component(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    page: i64,
    id: i64,
    width: i32,
) -> Result<(), Error> {
    only_admins(conn, catalog.workspace.id).await?;
    if !(1..=COLUMNS).contains(&width) {
        return Err(Error::new(
            ErrorKind::BadRequest,
            "component.width_not_valid",
        ));
    }
    let done = sqlx::query("UPDATE meta.component SET width = $3 WHERE id = $1 AND page_id = $2")
        .bind(id)
        .bind(page)
        .bind(width)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    if done.rows_affected() == 0 {
        return Err(no_component());
    }
    touch_page(conn, page).await
}

/// Saves the settings of a component that still has the revision `rev`,
/// after checking them against the catalog. Tabs or sections that are
/// taken away take what they held along.
pub async fn configure_component(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    app_id: i64,
    page: i64,
    id: i64,
    rev: i64,
    def: &ComponentDef,
) -> Result<(), Error> {
    only_admins(conn, catalog.workspace.id).await?;
    let current = component(conn, page, id).await?;
    let def = check(catalog, app_id, current.kind, def)?;
    let done = sqlx::query(
        "UPDATE meta.component SET def = $3, rev = rev + 1, updated_by = (SELECT meta.ctx_user()), updated_at = now() \
         WHERE id = $1 AND rev = $2",
    )
    .bind(id)
    .bind(rev)
    .bind(encode(&def))
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    if done.rows_affected() == 0 {
        return Err(Error::new(ErrorKind::Conflict, "component.conflict"));
    }
    if current.kind.holds() {
        sqlx::query("DELETE FROM meta.component WHERE parent_id = $1 AND slot >= $2")
            .bind(id)
            .bind(current.kind.slots(&def) as i32)
            .execute(&mut *conn)
            .await
            .map_err(internal)?;
    }
    touch_page(conn, page).await
}

/// Removes a component and whatever it holds.
pub async fn remove_component(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    page: i64,
    id: i64,
) -> Result<(), Error> {
    only_admins(conn, catalog.workspace.id).await?;
    let done = sqlx::query("DELETE FROM meta.component WHERE id = $1 AND page_id = $2")
        .bind(id)
        .bind(page)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    if done.rows_affected() == 0 {
        return Err(no_component());
    }
    touch_page(conn, page).await
}

/// An active table of the app by internal name.
pub fn app_table<'c>(catalog: &'c WorkspaceCatalog, app_id: i64, name: &str) -> Option<&'c Table> {
    catalog
        .tables()
        .iter()
        .find(|t| t.internal_name == name && t.app_id == app_id && t.state == TableState::Active)
}

/// The settings as they are kept: trimmed, the keys of other kinds left
/// out, checked against the catalog.
pub fn check(
    catalog: &WorkspaceCatalog,
    app_id: i64,
    kind: Kind,
    given: &ComponentDef,
) -> Result<ComponentDef, Error> {
    let mut problems = Vec::new();
    let label = |text: &str| text_ok(text.trim(), LABEL_MAX, false);
    let mut def = ComponentDef {
        title: given.title.trim().to_string(),
        ..ComponentDef::default()
    };
    if !label(&def.title) {
        problems.push(FieldError::new("title", "component.text_not_valid"));
    }
    let table = || -> Result<&Table, FieldError> {
        app_table(catalog, app_id, given.table.trim())
            .ok_or_else(|| FieldError::new("table", "component.table_not_valid"))
    };
    let field_of = |table: &Table, name: &str| {
        table
            .fields
            .iter()
            .find(|f| f.internal_name == name && f.state == FieldState::Active)
            .cloned()
    };
    let param_ok = |name: &str| is_internal_name(name);
    match kind {
        Kind::Text => {
            def.text = given.text.trim_end().to_string();
            def.style = given.style;
            if !text_ok(&def.text, TEXT_MAX, true) {
                problems.push(FieldError::new("text", "component.text_not_valid"));
            }
        }
        Kind::Button => {
            def.label = given.label.trim().to_string();
            def.script = given.script.trim().to_string();
            if def.label.is_empty() || !label(&def.label) {
                problems.push(FieldError::new("label", "component.text_not_valid"));
            }
            let found = catalog
                .script(app_id, &def.script)
                .is_some_and(|s| s.kind == "button");
            if !found {
                problems.push(FieldError::new("script", "component.script_not_valid"));
            }
        }
        Kind::View | Kind::Metric => match table() {
            Err(problem) => problems.push(problem),
            Ok(table) => {
                def.table = table.internal_name.clone();
                def.view = given.view.trim().to_string();
                let needs_view = kind == Kind::View;
                if (needs_view || !def.view.is_empty())
                    && catalog.view(table.id, &def.view).is_none()
                {
                    problems.push(FieldError::new("view", "component.view_not_valid"));
                }
                if kind == Kind::View {
                    let rows = given.rows.unwrap_or(no50kyear_core::page::ROWS_DEFAULT);
                    if !(1..=ROWS_MAX).contains(&rows) {
                        problems.push(FieldError::new("rows", "component.rows_not_valid"));
                    }
                    def.rows = Some(rows);
                } else if let Some(measure) = &given.measure {
                    let fits = field_of(table, &measure.field).is_some_and(|f| {
                        f.ty == FieldType::Number
                            && matches!(
                                measure.aggregate,
                                Aggregate::Sum | Aggregate::Avg | Aggregate::Min | Aggregate::Max
                            )
                    });
                    if !fits {
                        problems.push(FieldError::new("measure", "component.measure_not_valid"));
                    }
                    def.measure = Some(measure.clone());
                }
                if given.filters.len() > FILTERS_MAX {
                    problems.push(FieldError::new("filters", "component.filter_not_valid"));
                }
                for filter in &given.filters {
                    let fits = field_of(table, filter.field.trim())
                        .is_some_and(|f| f.physical_column.is_some())
                        && PARAM_TESTS.contains(&filter.test.as_str())
                        && param_ok(filter.param.trim());
                    if !fits {
                        problems.push(FieldError::new("filters", "component.filter_not_valid"));
                        break;
                    }
                    def.filters.push(no50kyear_core::page::ParamFilter {
                        field: filter.field.trim().to_string(),
                        test: filter.test.clone(),
                        param: filter.param.trim().to_string(),
                    });
                }
            }
        },
        Kind::Input => {
            def.label = given.label.trim().to_string();
            def.param = given.param.trim().to_string();
            if !label(&def.label) {
                problems.push(FieldError::new("label", "component.text_not_valid"));
            }
            if !param_ok(&def.param) {
                problems.push(FieldError::new("param", "component.param_not_valid"));
            }
            if !given.field.trim().is_empty() {
                match table() {
                    Err(problem) => problems.push(problem),
                    Ok(table) => {
                        def.table = table.internal_name.clone();
                        def.field = given.field.trim().to_string();
                        let offers = field_of(table, &def.field).is_some_and(|f| {
                            matches!(
                                f.ty,
                                FieldType::Choice
                                    | FieldType::MultiChoice
                                    | FieldType::LinkOne
                                    | FieldType::User
                                    | FieldType::Bool
                            )
                        });
                        if !offers {
                            problems.push(FieldError::new("field", "component.field_not_valid"));
                        }
                    }
                }
            }
        }
        Kind::Custom => {
            def.script = given.script.trim().to_string();
            let found = catalog
                .script(app_id, &def.script)
                .is_some_and(|s| s.kind == "component");
            if !found {
                problems.push(FieldError::new("script", "component.custom_not_valid"));
            }
            match checked_props(&given.props) {
                Ok(props) => def.props = props,
                Err(problem) => problems.push(problem),
            }
        }
        Kind::Container => {}
        Kind::Tabs | Kind::Accordion => {
            def.sections = given
                .sections
                .iter()
                .map(|s| s.trim().to_string())
                .collect();
            if def.sections.is_empty()
                || def.sections.len() > SECTIONS_MAX
                || def.sections.iter().any(|s| !label(s))
            {
                problems.push(FieldError::new("sections", "component.sections_not_valid"));
            }
        }
    }
    if problems.is_empty() {
        Ok(def)
    } else {
        Err(Error::not_valid(problems))
    }
}

/// The values a page or a form gives the props of a custom component:
/// names a prop can have, at most [`no50kyear_script::PROPS_MAX`] of them,
/// text of at most [`TEXT_MAX`] characters; empty ones are left out.
pub fn checked_props(
    given: &std::collections::BTreeMap<String, String>,
) -> Result<std::collections::BTreeMap<String, String>, FieldError> {
    let props: std::collections::BTreeMap<String, String> = given
        .iter()
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .filter(|(_, v)| !v.is_empty())
        .collect();
    let fits = props.len() <= no50kyear_script::PROPS_MAX
        && props
            .iter()
            .all(|(k, v)| is_internal_name(k) && text_ok(v, TEXT_MAX, true));
    if fits {
        Ok(props)
    } else {
        Err(FieldError::new("props", "component.props_not_valid"))
    }
}
