// SPDX-License-Identifier: MIT OR Apache-2.0

//! The data-model graph of an app (plan 7.6, PROGRESS Q149): its tables
//! with their fields and the relations between them, drawn as SVG on the
//! server, for the administrators of the workspace. A table stands where
//! it was put (`TableSettings::diagram`, saved by
//! `no50kyear_ddl::diagram::place`) or, until then, where the graph puts
//! it. Tables of other apps that a relation reaches are shown at the side,
//! greyed. Tables, fields and relations are made from the page through the
//! engine (`Change::CreateTable`, `Change::AddField`), as on the other
//! builder pages. The island `assets/js/model.js` moves tables and starts a
//! relation by dragging; it holds nothing and has no text for people.

use std::collections::HashMap;

use crate::error::respond;
use crate::page::{self, Problems, field, form_start, select};
use crate::session::{AppState, SessionTx};
use crate::table::type_label;
use crate::workspace::Inside;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use maud::{Markup, html};
use no50kyear_core::catalog::{App, FieldType, OnDelete, RelationSide, Spot, Table, TableState};
use no50kyear_core::error::{Error, FieldError};
use no50kyear_core::format;
use no50kyear_core::i18n::{self, Locale};
use no50kyear_ddl::diagram;
use no50kyear_ddl::engine::{self, Change, FieldInput, LinkInput, TableInput};
use serde::Deserialize;

/// A choice of a select: (value, label).
type Choice = (String, String);

/// The width of a table in the graph.
const WIDTH: i32 = 240;
/// The height of its title, and of one field.
const HEAD: i32 = 30;
const ROW: i32 = 20;
/// The fields a table shows; the rest are counted.
const ROWS_MAX: usize = 14;
/// Space between tables placed by the graph, and around it all.
const GAP: i32 = 60;
const MARGIN: i32 = 40;
/// Tables placed by the graph stand in rows of this many.
const PER_ROW: usize = 4;

/// One table as the graph draws it.
struct Node<'a> {
    table: &'a Table,
    spot: Spot,
    /// Of this app: moved, opened, linked from.
    own: bool,
    /// The app it is in, for a table of another app.
    app: Option<String>,
}

impl Node<'_> {
    fn rows(&self) -> usize {
        if self.own {
            self.table.active_fields().count()
        } else {
            0
        }
    }

    fn height(&self) -> i32 {
        let rows = self.rows().min(ROWS_MAX + 1);
        HEAD + ROW * rows as i32 + 8
    }

    /// Where the row of a field is, vertically; the title for a field not shown.
    fn row_y(&self, field: i64) -> i32 {
        self.table
            .active_fields()
            .take(ROWS_MAX)
            .position(|f| f.id == field)
            .map_or(self.spot.y + HEAD / 2, |at| {
                self.spot.y + HEAD + ROW * at as i32 + ROW / 2 + 4
            })
    }
}

/// A relation as the graph draws it: from the table that has the link
/// field of side a to the other.
struct Edge {
    from: i64,
    field: i64,
    to: i64,
    name: String,
    many_to_many: bool,
}

/// The tables of the app and those of other apps it is linked with, each
/// in its place; `moved` are spots that the request just saved.
fn layout<'a>(
    inside: &'a Inside,
    app: &App,
    moved: &[(String, Spot)],
) -> (Vec<Node<'a>>, Vec<Edge>) {
    let tables = inside.catalog.tables();
    let own: Vec<&Table> = tables
        .iter()
        .filter(|t| t.app_id == app.id && t.state == TableState::Active)
        .collect();
    let mut edges = Vec::new();
    for table in tables.iter().filter(|t| t.state == TableState::Active) {
        for f in table.active_fields() {
            let Some(link) = &f.link else { continue };
            if link.side != RelationSide::A {
                continue;
            }
            let Some(target) = inside
                .catalog
                .table_by_id(link.target_tbl_id)
                .filter(|t| t.state == TableState::Active)
            else {
                continue;
            };
            if table.app_id != app.id && target.app_id != app.id {
                continue;
            }
            edges.push(Edge {
                from: table.id,
                field: f.id,
                to: target.id,
                name: f.name.clone(),
                many_to_many: f.ty == FieldType::LinkMany,
            });
        }
    }
    let mut nodes: Vec<Node> = own
        .iter()
        .map(|t| Node {
            table: t,
            spot: moved
                .iter()
                .find(|(name, _)| *name == t.internal_name)
                .map(|(_, spot)| *spot)
                .or(t.settings.diagram)
                .unwrap_or_default(),
            own: true,
            app: None,
        })
        .collect();
    // Those not placed yet: in rows below the placed ones.
    let placed = |t: &Table| {
        t.settings.diagram.is_some() || moved.iter().any(|(name, _)| *name == t.internal_name)
    };
    let mut y = nodes
        .iter()
        .filter(|n| placed(n.table))
        .map(|n| n.spot.y + n.height() + GAP)
        .max()
        .unwrap_or(MARGIN);
    let unplaced: Vec<usize> = (0..nodes.len())
        .filter(|i| !placed(nodes[*i].table))
        .collect();
    for row in unplaced.chunks(PER_ROW) {
        let mut tallest = 0;
        for (column, i) in row.iter().enumerate() {
            nodes[*i].spot = Spot {
                x: MARGIN + column as i32 * (WIDTH + GAP),
                y,
            };
            tallest = tallest.max(nodes[*i].height());
        }
        y += tallest + GAP;
    }
    // The tables of other apps: a column to the right.
    let right = nodes
        .iter()
        .map(|n| n.spot.x + WIDTH + GAP)
        .max()
        .unwrap_or(MARGIN);
    let mut y = MARGIN;
    for edge in &edges {
        for end in [edge.from, edge.to] {
            if nodes.iter().any(|n| n.table.id == end) {
                continue;
            }
            let Some(table) = inside.catalog.table_by_id(end) else {
                continue;
            };
            let app = inside
                .catalog
                .apps()
                .iter()
                .find(|a| a.id == table.app_id)
                .map(|a| inside.label(a));
            let node = Node {
                table,
                spot: Spot { x: right, y },
                own: false,
                app,
            };
            y += node.height() + GAP / 2;
            nodes.push(node);
        }
    }
    (nodes, edges)
}

/// The tables of the app that have no place yet, where the graph draws
/// them now: saved with the first table that is put somewhere, so that the
/// others stay where they were seen instead of moving below it.
fn drawn_unplaced(inside: &Inside, app: &App) -> Vec<(String, Spot)> {
    layout(inside, app, &[])
        .0
        .iter()
        .filter(|n| n.own && n.table.settings.diagram.is_none())
        .map(|n| (n.table.internal_name.clone(), n.spot))
        .collect()
}

/// The line of a relation, from the row of its field to the title of the
/// table it leads to.
fn path(from: &Node, field: i64, to: &Node) -> String {
    let sy = from.row_y(field);
    let ty = to.spot.y + HEAD / 2;
    if from.table.id == to.table.id {
        let x = from.spot.x + WIDTH;
        return format!("M {x} {sy} C {} {sy}, {} {ty}, {x} {ty}", x + 50, x + 50);
    }
    let rightwards = to.spot.x + WIDTH / 2 >= from.spot.x + WIDTH / 2;
    let (sx, tx, bend) = if rightwards {
        (from.spot.x + WIDTH, to.spot.x, 60)
    } else {
        (from.spot.x, to.spot.x + WIDTH, -60)
    };
    format!(
        "M {sx} {sy} C {} {sy}, {} {ty}, {tx} {ty}",
        sx + bend,
        tx - bend
    )
}

/// The graph: the canvas the island works on, swapped as a whole.
fn canvas(inside: &Inside, app: &App, moved: &[(String, Spot)]) -> Markup {
    let l = inside.visitor.locale;
    let ws = inside.ws();
    let base = format!("/w/{ws}/a/{}", app.internal_name);
    let (nodes, edges) = layout(inside, app, moved);
    let by_id: HashMap<i64, &Node> = nodes.iter().map(|n| (n.table.id, n)).collect();
    let width = nodes
        .iter()
        .map(|n| n.spot.x + WIDTH + MARGIN + 60)
        .max()
        .unwrap_or(0)
        .max(800);
    let height = nodes
        .iter()
        .map(|n| n.spot.y + n.height() + MARGIN)
        .max()
        .unwrap_or(0)
        .max(400);
    html! {
        div #nx-model data-place={ (base) "/model/positions" } {
            svg.nx-model xmlns="http://www.w3.org/2000/svg" width=(width) height=(height)
              viewBox={ "0 0 " (width) " " (height) } role="img"
              aria-label=(i18n::t(l, "model.title")) {
                defs {
                    marker #nx-model-arrow viewBox="0 0 10 10" refX="10" refY="5"
                      markerWidth="8" markerHeight="8" orient="auto-start-reverse" {
                        path d="M 0 0 L 10 5 L 0 10 z" {}
                    }
                }
                @for edge in &edges {
                    @if let (Some(from), Some(to)) = (by_id.get(&edge.from), by_id.get(&edge.to)) {
                        g.nx-model-edge.nx-model-many[edge.many_to_many]
                          data-from=(from.table.internal_name) data-to=(to.table.internal_name)
                          aria-label={ (edge.name) " → " (to.table.name) } {
                            path d=(path(from, edge.field, to))
                              marker-end="url(#nx-model-arrow)"
                              marker-start=[edge.many_to_many.then_some("url(#nx-model-arrow)")] {}
                        }
                    }
                }
                @for node in &nodes {
                    (table_node(l, &base, node))
                }
            }
        }
    }
}

fn table_node(l: Locale, base: &str, node: &Node) -> Markup {
    let t = node.table;
    let fields: Vec<_> = t.active_fields().collect();
    let more = fields.len().saturating_sub(ROWS_MAX);
    html! {
        g.nx-model-table.nx-model-other[!node.own] data-table=(t.internal_name)
          transform={ "translate(" (node.spot.x) " " (node.spot.y) ")" } {
            rect.nx-model-box width=(WIDTH) height=(node.height()) rx="6" {}
            rect.nx-model-head width=(WIDTH) height=(HEAD) rx="6" {}
            @if node.own {
                a href={ (base) "/t/" (t.internal_name) "/fields" } {
                    text.nx-model-name x="10" y="20" { (t.name) }
                }
                circle.nx-model-handle cx=(WIDTH) cy=(HEAD / 2) r="6"
                  aria-label=(i18n::t(l, "model.link_hint")) {}
                @for (at, f) in fields.iter().take(ROWS_MAX).enumerate() {
                    @let y = HEAD + ROW * at as i32 + ROW / 2 + 8;
                    text.nx-model-field x="10" y=(y) data-field=(f.internal_name) { (f.name) }
                    text.nx-model-type x=(WIDTH - 10) y=(y) text-anchor="end" { (type_label(l, f.ty)) }
                }
                @if more > 0 {
                    text.nx-model-type x="10" y=(HEAD + ROW * ROWS_MAX as i32 + ROW / 2 + 8) {
                        (i18n::t_with(l, "model.more_fields", &[("count", format::integer(l, more as i64))]))
                    }
                }
            } @else {
                text.nx-model-name x="10" y="20" { (t.name) }
                @if let Some(app) = &node.app {
                    text.nx-model-type x="10" y=(HEAD + 14) {
                        (i18n::t_with(l, "model.other_app", &[("app", app.clone())]))
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------- forms

#[derive(Deserialize, Default)]
pub struct NewTable {
    #[serde(default)]
    name: String,
    /// Where it was asked for on the graph; empty: where the graph puts it.
    #[serde(default)]
    x: String,
    #[serde(default)]
    y: String,
}

#[derive(Deserialize, Default)]
pub struct NewField {
    #[serde(default)]
    table: String,
    #[serde(default)]
    name: String,
    #[serde(default, rename = "type")]
    ty: String,
}

#[derive(Deserialize, Default)]
pub struct NewRelation {
    #[serde(default)]
    from: String,
    #[serde(default)]
    to: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    reverse_name: String,
    /// `one` or `many_to_many`.
    #[serde(default)]
    kind: String,
}

fn own_tables(inside: &Inside, app: &App) -> Vec<(String, String)> {
    inside
        .catalog
        .tables()
        .iter()
        .filter(|t| t.app_id == app.id && t.state == TableState::Active)
        .map(|t| (t.internal_name.clone(), t.name.clone()))
        .collect()
}

fn all_tables(inside: &Inside) -> Vec<(String, String)> {
    inside
        .catalog
        .tables()
        .iter()
        .filter(|t| t.state == TableState::Active)
        .map(|t| (t.internal_name.clone(), t.name.clone()))
        .collect()
}

/// The types a field made here can have: links are relations.
fn types(l: Locale) -> Vec<(String, String)> {
    crate::table::TYPES
        .iter()
        .filter(|ty| !ty.is_link())
        .map(|ty| (ty.as_str().to_string(), type_label(l, *ty)))
        .collect()
}

fn table_form(l: Locale, csrf: &str, base: &str, given: &NewTable, problems: &Problems) -> Markup {
    let action = format!("{base}/model/tables");
    html! {
        form.nx-form.nx-model-new-table method="post" action=(action) hx-post=(action) hx-target="this" hx-swap="outerHTML" {
            h2 { (i18n::t(l, "table.new")) }
            (form_start(csrf, problems))
            input type="hidden" name="x" value=(given.x);
            input type="hidden" name="y" value=(given.y);
            (field(&i18n::t(l, "form.name"), "name", "text", &given.name, true, problems))
            button type="submit" { (i18n::t(l, "form.create")) }
        }
    }
}

fn field_form(
    l: Locale,
    csrf: &str,
    base: &str,
    tables: &[(String, String)],
    given: &NewField,
    problems: &Problems,
) -> Markup {
    let action = format!("{base}/model/fields");
    let chosen = if given.ty.is_empty() {
        "text"
    } else {
        &given.ty
    };
    html! {
        form.nx-form.nx-model-new-field method="post" action=(action) hx-post=(action) hx-target="this" hx-swap="outerHTML" {
            h2 { (i18n::t(l, "field.new")) }
            (form_start(csrf, problems))
            (select(&i18n::t(l, "model.table"), "table", tables, &given.table, problems))
            (field(&i18n::t(l, "form.name"), "name", "text", &given.name, true, problems))
            (select(&i18n::t(l, "field.type_label"), "type", &types(l), chosen, problems))
            button type="submit" { (i18n::t(l, "form.create")) }
        }
    }
}

fn relation_form(
    l: Locale,
    csrf: &str,
    base: &str,
    (own, all): (&[Choice], &[Choice]),
    given: &NewRelation,
    problems: &Problems,
) -> Markup {
    let action = format!("{base}/model/relations");
    let kinds = [
        ("one".to_string(), i18n::t(l, "model.kind_one")),
        ("many_to_many".to_string(), i18n::t(l, "model.kind_many")),
    ];
    let kind = if given.kind.is_empty() {
        "one"
    } else {
        &given.kind
    };
    html! {
        form.nx-form.nx-model-new-relation method="post" action=(action) hx-post=(action) hx-target="this" hx-swap="outerHTML" {
            h2 { (i18n::t(l, "model.new_relation")) }
            (form_start(csrf, problems))
            (select(&i18n::t(l, "model.from"), "from", own, &given.from, problems))
            (select(&i18n::t(l, "model.to"), "to", all, &given.to, problems))
            (select(&i18n::t(l, "model.kind"), "kind", &kinds, kind, problems))
            (field(&i18n::t(l, "form.name"), "name", "text", &given.name, true, problems))
            (field(&i18n::t(l, "field.link.reverse_name"), "reverse_name", "text", &given.reverse_name, false, problems))
            button type="submit" { (i18n::t(l, "form.create")) }
        }
    }
}

/// Opens the workspace and the app for an administrator; the request
/// transaction is ended, for the engine has its own.
async fn open(
    state: &AppState,
    session: SessionTx,
    ws: &str,
    app: &str,
) -> Result<(Inside, App), Box<Response>> {
    let (inside, tx) = Inside::open_with_tx(state, session, ws).await?;
    drop(tx);
    if !inside.admin() {
        return Err(Box::new(inside.forbidden()));
    }
    let found = inside.app(app)?.clone();
    Ok((inside, found))
}

/// `GET /w/{ws}/a/{app}/model`: the graph and the forms that make tables,
/// fields and relations.
pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app)): Path<(String, String)>,
) -> Response {
    let (inside, app) = match open(&state, session, &ws, &app).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let l = inside.visitor.locale;
    let csrf = inside.principal.csrf();
    let base = format!("/w/{}/a/{}", inside.ws(), app.internal_name);
    let own = own_tables(&inside, &app);
    let all = all_tables(&inside);
    let none = Problems::none();
    let content = html! {
        h1 { (i18n::t(l, "model.title")) " · " (inside.label(&app)) }
        p.nx-note { (i18n::t(l, "model.hint")) }
        p { a href=(base) { (i18n::t(l, "bundle.back")) } }
        @if own.is_empty() {
            p.nx-empty { (i18n::t(l, "app.no_tables")) }
        }
        div.nx-model-canvas { (canvas(&inside, &app, &[])) }
        div.nx-model-forms {
            (table_form(l, &csrf, &base, &NewTable::default(), &none))
            @if !own.is_empty() {
                (field_form(l, &csrf, &base, &own, &NewField::default(), &none))
                (relation_form(l, &csrf, &base, (&own, &all), &NewRelation::default(), &none))
            }
        }
    };
    inside.page(
        &i18n::t(l, "model.title"),
        Some(&app.internal_name),
        content,
        None,
    )
}

#[derive(Deserialize, Default)]
pub struct Placed {
    #[serde(default)]
    table: String,
    #[serde(default)]
    x: String,
    #[serde(default)]
    y: String,
}

fn spot(x: &str, y: &str) -> Option<Spot> {
    Some(Spot {
        x: x.trim().parse::<f64>().ok()?.round() as i32,
        y: y.trim().parse::<f64>().ok()?.round() as i32,
    })
}

/// `PUT /w/{ws}/a/{app}/model/positions`: a table moved; the canvas again.
pub async fn place(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app)): Path<(String, String)>,
    axum::Form(given): axum::Form<Placed>,
) -> Response {
    let (inside, app) = match open(&state, session, &ws, &app).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let Some(at) = spot(&given.x, &given.y) else {
        return respond(
            &Error::new(
                no50kyear_core::error::ErrorKind::BadRequest,
                "diagram.no_spot",
            ),
            &inside.visitor,
        );
    };
    let at = Spot {
        x: at.x.clamp(0, diagram::EDGE),
        y: at.y.clamp(0, diagram::EDGE),
    };
    let mut moved = drawn_unplaced(&inside, &app);
    moved.retain(|(name, _)| *name != given.table);
    moved.push((given.table, at));
    if let Err(e) = diagram::place(
        &state.db,
        &inside.principal,
        inside.ws(),
        &app.internal_name,
        &moved,
    )
    .await
    {
        return respond(&e, &inside.visitor);
    }
    (StatusCode::OK, canvas(&inside, &app, &moved)).into_response()
}

/// `POST /w/{ws}/a/{app}/model/tables`: a new table, where it was asked for.
pub async fn create_table(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app)): Path<(String, String)>,
    axum::Form(given): axum::Form<NewTable>,
) -> Response {
    let (inside, app) = match open(&state, session, &ws, &app).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let l = inside.visitor.locale;
    let ws = inside.ws();
    let base = format!("/w/{ws}/a/{}", app.internal_name);
    let change = Change::CreateTable {
        app: app.internal_name.clone(),
        table: TableInput {
            name: given.name.clone(),
            ..TableInput::default()
        },
    };
    let done = async {
        let made = engine::apply(&state.db, &inside.principal, ws, &change, false).await?;
        if let (Some(table), Some(at)) = (made.table, spot(&given.x, &given.y)) {
            let mut placed = drawn_unplaced(&inside, &app);
            placed.push((table, at));
            diagram::place(
                &state.db,
                &inside.principal,
                ws,
                &app.internal_name,
                &placed,
            )
            .await?;
        }
        Ok::<_, Error>(())
    }
    .await;
    match done {
        Ok(()) => page::go(&inside.visitor, &format!("{base}/model")),
        Err(e) if Problems::belongs_in_form(&e) => {
            let form = table_form(
                l,
                &inside.principal.csrf(),
                &base,
                &given,
                &Problems::of(&e, &inside.visitor),
            );
            page::form_again(
                &e,
                &inside.visitor,
                &inside.principal,
                &i18n::t(l, "table.new"),
                form,
            )
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// `POST /w/{ws}/a/{app}/model/fields`: a new field of a table of the app.
pub async fn create_field(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app)): Path<(String, String)>,
    axum::Form(given): axum::Form<NewField>,
) -> Response {
    let (inside, app) = match open(&state, session, &ws, &app).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let l = inside.visitor.locale;
    let ws = inside.ws();
    let base = format!("/w/{ws}/a/{}", app.internal_name);
    let own = own_tables(&inside, &app);
    let again = |e: &Error| {
        let form = field_form(
            l,
            &inside.principal.csrf(),
            &base,
            &own,
            &given,
            &Problems::of(e, &inside.visitor),
        );
        page::form_again(
            e,
            &inside.visitor,
            &inside.principal,
            &i18n::t(l, "field.new"),
            form,
        )
    };
    let Some(ty) = FieldType::parse(&given.ty).filter(|ty| !ty.is_link()) else {
        return again(&Error::not_valid(vec![FieldError::new(
            "type",
            "field.type_not_available",
        )]));
    };
    if !own.iter().any(|(name, _)| *name == given.table) {
        return again(&Error::not_valid(vec![FieldError::new(
            "table",
            "diagram.not_of_app",
        )]));
    }
    let input = FieldInput {
        searchable: ty.is_text() || matches!(ty, FieldType::RichText | FieldType::Location),
        ..FieldInput::new(&given.name, ty)
    };
    let change = Change::AddField {
        table: given.table.clone(),
        field: input,
    };
    match engine::apply(&state.db, &inside.principal, ws, &change, false).await {
        // A choice is of no use without options: on to its settings.
        Ok(made) if ty.has_options() => {
            let name = made.field.unwrap_or_default();
            page::go(
                &inside.visitor,
                &format!("{base}/t/{}/fields/{name}", given.table),
            )
        }
        Ok(_) => page::go(&inside.visitor, &format!("{base}/model")),
        Err(e) if Problems::belongs_in_form(&e) => again(&e),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// `POST /w/{ws}/a/{app}/model/relations`: a link from a table of the app
/// to any table of the workspace — to one record, or many to many.
pub async fn create_relation(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app)): Path<(String, String)>,
    axum::Form(given): axum::Form<NewRelation>,
) -> Response {
    let (inside, app) = match open(&state, session, &ws, &app).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let l = inside.visitor.locale;
    let ws = inside.ws();
    let base = format!("/w/{ws}/a/{}", app.internal_name);
    let own = own_tables(&inside, &app);
    let all = all_tables(&inside);
    let again = |e: &Error| {
        let form = relation_form(
            l,
            &inside.principal.csrf(),
            &base,
            (&own, &all),
            &given,
            &Problems::of(e, &inside.visitor),
        );
        page::form_again(
            e,
            &inside.visitor,
            &inside.principal,
            &i18n::t(l, "model.new_relation"),
            form,
        )
    };
    if !own.iter().any(|(name, _)| *name == given.from) {
        return again(&Error::not_valid(vec![FieldError::new(
            "from",
            "diagram.not_of_app",
        )]));
    }
    let many_to_many = given.kind == "many_to_many";
    let ty = if many_to_many {
        FieldType::LinkMany
    } else {
        FieldType::LinkOne
    };
    let input = FieldInput {
        link: Some(LinkInput {
            target: given.to.clone(),
            many_to_many,
            on_delete: OnDelete::Restrict,
            reverse_name: given.reverse_name.clone(),
        }),
        ..FieldInput::new(&given.name, ty)
    };
    let change = Change::AddField {
        table: given.from.clone(),
        field: input,
    };
    match engine::apply(&state.db, &inside.principal, ws, &change, false).await {
        Ok(_) => page::go(&inside.visitor, &format!("{base}/model")),
        Err(e) if Problems::belongs_in_form(&e) => again(&e),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// The link to the graph on an app's page.
pub(crate) fn link(l: Locale, ws: i64, app: &str) -> Markup {
    html! {
        a.nx-model-link href={ "/w/" (ws) "/a/" (app) "/model" } { (i18n::t(l, "model.title")) }
    }
}

#[cfg(test)]
mod tests {
    use super::spot;

    #[test]
    fn a_spot_is_read_from_the_numbers_the_island_sends() {
        assert_eq!(spot("12.6", " 40 ").map(|s| (s.x, s.y)), Some((13, 40)));
        assert_eq!(spot("", "4"), None);
        assert_eq!(spot("x", "4"), None);
    }
}
