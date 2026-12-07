// SPDX-License-Identifier: MIT OR Apache-2.0

//! Tables and their fields in builder mode, and the structure log
//! (ADR 7: `…/t/{table}`, `…/t/{table}/fields`, `/w/{ws}/structure`).
//!
//! Every change goes to the DDL engine. A destructive one comes back as
//! `structure.confirmation_needed`; the answer is then the plan of the
//! change in the panel, with a button that sends the request again,
//! confirmed.

use crate::admin::id;
use crate::error::respond;
use crate::page::{self, Problems, chip, field, form_start, select};
use crate::session::{AppState, SessionTx};
use crate::workspace::Inside;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono_tz::Tz;
use maud::{Markup, html};
use no50kyear_core::catalog::{
    App, COLORS, ChoiceSource, Field, FieldSettings, FieldState, FieldType, Labelled, Matching,
    NoOverlap, OnDelete, Table, TableState,
};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::format;
use no50kyear_core::i18n::{self, Locale};
use no50kyear_ddl::engine::{
    self, Change, Class, FieldInput, LinkInput, OptionInput, Plan, TableInput,
};
use no50kyear_ddl::followup;
use serde::Deserialize;
use serde_json::Value;

/// The field types a builder can choose in this release.
pub(crate) const TYPES: [FieldType; 26] = [
    FieldType::Text,
    FieldType::Multiline,
    FieldType::RichText,
    FieldType::Number,
    FieldType::Bool,
    FieldType::Date,
    FieldType::Time,
    FieldType::Datetime,
    FieldType::Appointment,
    FieldType::Duration,
    FieldType::Choice,
    FieldType::MultiChoice,
    FieldType::DynamicChoice,
    FieldType::DynamicMultiChoice,
    FieldType::Email,
    FieldType::Phone,
    FieldType::Url,
    FieldType::User,
    FieldType::LinkOne,
    FieldType::LinkMany,
    FieldType::File,
    FieldType::Files,
    FieldType::Signature,
    FieldType::Location,
    FieldType::Color,
    FieldType::Icon,
];

pub fn type_label(l: Locale, ty: FieldType) -> String {
    match ty {
        FieldType::Text => i18n::t(l, "field.type.text"),
        FieldType::Multiline => i18n::t(l, "field.type.multiline"),
        FieldType::RichText => i18n::t(l, "field.type.rich_text"),
        FieldType::Location => i18n::t(l, "field.type.location"),
        FieldType::Number => i18n::t(l, "field.type.number"),
        FieldType::Bool => i18n::t(l, "field.type.bool"),
        FieldType::Date => i18n::t(l, "field.type.date"),
        FieldType::Time => i18n::t(l, "field.type.time"),
        FieldType::Datetime => i18n::t(l, "field.type.datetime"),
        FieldType::Choice => i18n::t(l, "field.type.choice"),
        FieldType::MultiChoice => i18n::t(l, "field.type.multi_choice"),
        FieldType::Email => i18n::t(l, "field.type.email"),
        FieldType::Phone => i18n::t(l, "field.type.phone"),
        FieldType::Url => i18n::t(l, "field.type.url"),
        FieldType::User => i18n::t(l, "field.type.user"),
        FieldType::LinkOne => i18n::t(l, "field.type.link_one"),
        FieldType::LinkMany => i18n::t(l, "field.type.link_many"),
        FieldType::File => i18n::t(l, "field.type.file"),
        FieldType::Files => i18n::t(l, "field.type.files"),
        FieldType::Duration => i18n::t(l, "field.type.duration"),
        FieldType::Color => i18n::t(l, "field.type.color"),
        FieldType::Icon => i18n::t(l, "field.type.icon"),
        FieldType::Appointment => i18n::t(l, "field.type.appointment"),
        FieldType::Signature => i18n::t(l, "field.type.signature"),
        FieldType::DynamicChoice => i18n::t(l, "field.type.dynamic_choice"),
        FieldType::DynamicMultiChoice => i18n::t(l, "field.type.dynamic_multi_choice"),
    }
}

fn class_label(l: Locale, class: &str) -> String {
    match class {
        "scan" => i18n::t(l, "structure.class.scan"),
        "rewrite" => i18n::t(l, "structure.class.rewrite"),
        "destructive" => i18n::t(l, "structure.class.destructive"),
        _ => i18n::t(l, "structure.class.instant"),
    }
}

pub(crate) fn zone(inside: &Inside) -> Tz {
    inside.principal.time_zone.parse().unwrap_or(Tz::UTC)
}

/// A default as typed, in the visitor's language, into its canonical form
/// (ADR 3). `Err` if the text is not a value of the type.
fn default_from_text(ty: FieldType, text: &str, l: Locale, zone: Tz) -> Result<Option<Value>, ()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let value = match ty {
        FieldType::Text | FieldType::Multiline => Value::String(text.to_string()),
        // Checked and tidied like a value of a record.
        FieldType::Email
        | FieldType::Phone
        | FieldType::Url
        | FieldType::Color
        | FieldType::Icon
        | FieldType::Duration => match no50kyear_core::value::Value::from_text(ty, text, l, zone) {
            Ok(value) if !value.is_null() => value.to_json(),
            _ => return Err(()),
        },
        // The control of a choice sends the id of the option.
        FieldType::Choice => Value::from(text.parse::<i32>().map_err(|_| ())?),
        FieldType::Number => Value::String(format::parse_number(l, text).ok_or(())?),
        FieldType::Bool => match text {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => return Err(()),
        },
        FieldType::Date => Value::String(format::parse_date(l, text).ok_or(())?.to_string()),
        FieldType::Time => Value::String(
            format::parse_time(text)
                .ok_or(())?
                .format("%H:%M:%S")
                .to_string(),
        ),
        FieldType::Datetime => {
            let local = format::parse_date_time(l, text).ok_or(())?;
            let instant = local.and_local_timezone(zone).earliest().ok_or(())?;
            Value::String(
                instant
                    .to_utc()
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            )
        }
        _ => return Err(()),
    };
    Ok(Some(value))
}

/// A stored default as the visitor would type it.
fn default_to_text(ty: FieldType, value: Option<&Value>, l: Locale, zone: Tz) -> String {
    let shown = match (ty, value) {
        (_, None) => None,
        (FieldType::Bool, Some(Value::Bool(b))) => Some(b.to_string()),
        (FieldType::Duration, Some(Value::Number(n))) => n.as_i64().map(format::duration),
        (FieldType::Icon, Some(Value::String(s))) => Some(no50kyear_core::icon::label(l, s)),
        (FieldType::Number, Some(Value::String(s))) => Some(format::decimal(l, s)),
        (FieldType::Date, Some(Value::String(s))) => s
            .parse::<chrono::NaiveDate>()
            .ok()
            .map(|d| format::date(l, d)),
        (FieldType::Time, Some(Value::String(s))) => {
            chrono::NaiveTime::parse_from_str(s, "%H:%M:%S")
                .ok()
                .map(format::time)
        }
        (FieldType::Datetime, Some(Value::String(s))) => chrono::DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|t| format::instant(l, t.to_utc(), zone)),
        (_, Some(Value::String(s))) => Some(s.clone()),
        (FieldType::Choice, Some(Value::Number(id))) => Some(id.to_string()),
        _ => None,
    };
    shown.unwrap_or_default()
}

// ---------------------------------------------------------------- finding things

/// What the addresses of this module have in common.
pub(crate) struct Place<'a> {
    pub(crate) inside: &'a Inside,
    pub(crate) app: &'a App,
    pub(crate) table: &'a Table,
}

impl Place<'_> {
    pub(crate) fn base(&self) -> String {
        format!(
            "/w/{}/a/{}/t/{}",
            self.inside.ws(),
            self.app.internal_name,
            self.table.internal_name
        )
    }
}

fn no_table(inside: &Inside) -> Box<Response> {
    let e = Error::new(ErrorKind::NotFound, "table.not_found");
    Box::new(respond(&e, &inside.visitor))
}

fn no_field(inside: &Inside) -> Box<Response> {
    let e = Error::new(ErrorKind::NotFound, "field.not_found");
    Box::new(respond(&e, &inside.visitor))
}

/// The table of an address, which must belong to the app of the address.
/// Trashed tables are found for administrators only, on request.
pub(crate) fn place<'a>(
    inside: &'a Inside,
    app: &str,
    table: &str,
    trashed_too: bool,
) -> Result<Place<'a>, Box<Response>> {
    let app = inside.app(app)?;
    let found = inside
        .catalog
        .tables()
        .iter()
        .find(|t| t.internal_name == table && t.app_id == app.id)
        .filter(|t| t.state == TableState::Active || (trashed_too && inside.admin()))
        .ok_or_else(|| no_table(inside))?;
    Ok(Place {
        inside,
        app,
        table: found,
    })
}

/// A field with a column, active or in the trash.
fn find_field<'a>(place: &Place<'a>, name: &str) -> Result<&'a Field, Box<Response>> {
    place
        .table
        .fields
        .iter()
        .find(|f| f.internal_name == name && f.state != FieldState::Pending)
        .ok_or_else(|| no_field(place.inside))
}

// ---------------------------------------------------------------- answers

/// The plan of a change that waits for confirmation, for the panel.
///
/// `again` is what the confirmed request sends once more: nothing for a
/// deletion, whose address says it all, the fields of the form for a change.
fn confirmation(
    l: Locale,
    plan: &Plan,
    method: &str,
    address: &str,
    again: &[(String, String)],
    references: &[String],
) -> Markup {
    html! {
        section.nx-panel-body #nx-confirm {
            header.nx-panel-head {
                h2 { (i18n::t(l, "structure.confirm_title")) }
            }
            p { (i18n::t(l, "structure.confirm_text")) }
            // What names the thing that goes: it stops working, or goes too.
            @if !references.is_empty() {
                p { (i18n::t(l, "reference.intro")) }
                ul.nx-references {
                    @for reference in references { li { (reference) } }
                }
            }
            @if plan.unconvertible > 0 {
                p.nx-message-error {
                    (i18n::t_with(l, "structure.unconvertible", &[("count", plan.unconvertible.to_string())]))
                }
            }
            ul.nx-statements {
                @for statement in &plan.statements {
                    li data-class=(statement.class.as_str()) { code { (statement.sql) } }
                }
            }
            @if method == "delete" {
                form.nx-form hx-delete=(address) {
                    button.nx-danger type="submit" { (i18n::t(l, "structure.confirm_yes")) }
                }
            } @else {
                form.nx-form hx-patch=(address) {
                    @for (name, value) in again.iter().filter(|(n, _)| n != "confirm") {
                        input type="hidden" name=(name) value=(value);
                    }
                    input type="hidden" name="confirm" value="1";
                    button.nx-danger type="submit" { (i18n::t(l, "structure.confirm_yes")) }
                }
            }
        }
    }
}

/// What names the field or the table a change removes, as lines for the
/// confirmation: views, the form, rules, labels and links.
fn references(inside: &Inside, change: &Change) -> Vec<String> {
    use no50kyear_core::catalog::Reference;
    let l = inside.visitor.locale;
    let catalog = &inside.catalog;
    let found = match change {
        Change::TrashField { table, field } | Change::PurgeField { table, field } => catalog
            .tables()
            .iter()
            .find(|t| t.internal_name == *table)
            .map(|t| catalog.references_to_field(t.id, field))
            .unwrap_or_default(),
        Change::TrashTable { table } | Change::PurgeTable { table } => catalog
            .tables()
            .iter()
            .find(|t| t.internal_name == *table)
            .map(|t| catalog.references_to_table(t.id))
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    found
        .into_iter()
        .map(|reference| match reference {
            Reference::View { table, view } => {
                i18n::t_with(l, "reference.view", &[("table", table), ("view", view)])
            }
            Reference::Form { table } => i18n::t_with(l, "reference.form", &[("table", table)]),
            Reference::Print { table, print } => {
                i18n::t_with(l, "reference.print", &[("table", table), ("print", print)])
            }
            Reference::Rule { table, action } => i18n::t_with(
                l,
                "reference.rule",
                &[("table", table), ("action", action.as_str().to_string())],
            ),
            Reference::Label { table } => i18n::t_with(l, "reference.label", &[("table", table)]),
            Reference::Link { table, field } => {
                i18n::t_with(l, "reference.link", &[("table", table), ("field", field)])
            }
        })
        .collect()
}

/// Applies a change. A destructive one that is not confirmed is answered
/// with its plan in the panel; `confirm_address` is where the confirmed
/// request goes.
async fn apply(
    state: &AppState,
    inside: &Inside,
    change: &Change,
    confirmed: bool,
    confirm_address: &str,
) -> Result<engine::Applied, Box<Response>> {
    let done = engine::apply(&state.db, &inside.principal, inside.ws(), change, confirmed).await;
    match done {
        Ok(applied) => Ok(applied),
        Err(e) if e.code == "structure.confirmation_needed" => {
            let plan = match engine::plan(&state.db, &inside.principal, inside.ws(), change).await {
                Ok(plan) => plan,
                Err(e) => return Err(Box::new(respond(&e, &inside.visitor))),
            };
            let body = confirmation(
                inside.visitor.locale,
                &plan,
                "delete",
                confirm_address,
                &[],
                &references(inside, change),
            );
            Err(Box::new(ask(body)))
        }
        Err(e) => Err(Box::new(respond(&e, &inside.visitor))),
    }
}

/// The answer that puts a confirmation into the panel.
fn ask(body: Markup) -> Response {
    let mut response = (StatusCode::CONFLICT, body).into_response();
    let headers = response.headers_mut();
    headers.insert("hx-retarget", HeaderValue::from_static("#nx-panel"));
    headers.insert("hx-reswap", HeaderValue::from_static("innerHTML"));
    headers.insert("cache-control", HeaderValue::from_static("no-store"));
    response
}

// ---------------------------------------------------------------- tables

#[derive(Deserialize, Default)]
pub struct NewTable {
    #[serde(default)]
    name: String,
    /// Set: the table starts with a field for the attachments of its records.
    #[serde(default)]
    attachments: Option<String>,
}

fn new_table_form(
    l: Locale,
    csrf: &str,
    ws: i64,
    app: &str,
    name: &str,
    problems: &Problems,
) -> Markup {
    let action = format!("/w/{ws}/a/{app}/tables");
    html! {
        form.nx-form method="post" action=(action) hx-post=(action) hx-target="this" hx-swap="outerHTML" {
            h2 { (i18n::t(l, "table.new")) }
            (form_start(csrf, problems))
            (field(&i18n::t(l, "form.name"), "name", "text", name, true, problems))
            label.nx-check {
                input type="checkbox" name="attachments" value="1";
                span { (i18n::t(l, "table.with_attachments")) }
            }
            button type="submit" { (i18n::t(l, "form.create")) }
        }
    }
}

/// The tables of an app, for its page: the active ones for every member
/// (in their order, without those hidden from the navigation), the order
/// and hiding, the trash and the form for a new one for administrators.
/// Members who do not build see none in an app that shows them its pages
/// only (`App::nav_hidden`).
pub(crate) fn tables_of(inside: &Inside, app: &App) -> Markup {
    let l = inside.visitor.locale;
    let ws = inside.ws();
    let admin = inside.admin();
    if app.nav_hidden && !admin {
        return html! {};
    }
    let of_app = |state: TableState| {
        inside
            .catalog
            .tables()
            .iter()
            .filter(move |t| t.app_id == app.id && t.state == state)
    };
    let listed = || of_app(TableState::Active).filter(|t| admin || !t.settings.nav_hidden);
    // Subtables (release 1.3) stand under the table their records belong
    // to, when it is listed; the others at the top, in their order.
    let shown: Vec<&Table> = listed().collect();
    let parent = |t: &Table| {
        inside
            .catalog
            .parent_of(t)
            .filter(|p| shown.iter().any(|s| s.id == p.id))
            .map(|p| p.id)
    };
    let mut ordered: Vec<(usize, &Table)> = Vec::new();
    fn place<'t>(
        at: &'t Table,
        depth: usize,
        shown: &[&'t Table],
        parent: &dyn Fn(&Table) -> Option<i64>,
        ordered: &mut Vec<(usize, &'t Table)>,
    ) {
        if ordered.iter().any(|(_, t)| t.id == at.id) || depth > 3 {
            return;
        }
        ordered.push((depth, at));
        for child in shown.iter().filter(|c| parent(c) == Some(at.id)) {
            place(child, depth + 1, shown, parent, ordered);
        }
    }
    for t in shown.iter().filter(|t| parent(t).is_none()) {
        place(t, 0, &shown, &parent, &mut ordered);
    }
    // A ring of subtables has no top: what is left stands at the top.
    for t in &shown {
        place(t, 0, &shown, &parent, &mut ordered);
    }
    // Each top table with what stands under it.
    let mut families: Vec<Vec<(usize, &Table)>> = Vec::new();
    for (depth, t) in ordered {
        match families.last_mut() {
            Some(family) if depth > 0 => family.push((depth, t)),
            _ => families.push(vec![(depth, t)]),
        }
    }
    let card = |depth: usize, t: &Table| {
        html! {
            a.nx-card href={ "/w/" (ws) "/a/" (app.internal_name) "/t/" (t.internal_name) } data-table=(t.internal_name)
              data-nav-hidden[t.settings.nav_hidden] data-depth=[(depth > 0).then_some(depth)] {
                (chip(t.icon.as_deref(), None, &t.name))
                span.nx-card-name { (t.name) }
                @if t.settings.nav_hidden {
                    span.nx-card-note { (i18n::t(l, "table.hidden_note")) }
                }
            }
        }
    };
    let arrange = format!("/w/{ws}/a/{}/tables/arrange", app.internal_name);
    html! {
        h2 { (i18n::t(l, "table.list")) }
        @if listed().next().is_none() {
            p.nx-empty { (i18n::t(l, "app.no_tables")) }
        }
        @for family in &families {
            @if let [(_, top)] = family.as_slice() {
                (card(0, top))
            } @else {
                div.nx-table-family {
                    (card(0, family[0].1))
                    div.nx-subtables aria-label=(i18n::t_with(l, "table.subtables", &[("table", family[0].1.name.clone())])) {
                        @for (depth, t) in &family[1..] { (card(*depth, t)) }
                    }
                }
            }
        }
        @if admin {
            @if of_app(TableState::Active).nth(1).is_some() {
                form.nx-form.nx-arrange method="post" action=(arrange) hx-post=(arrange) {
                    h2 { (i18n::t(l, "table.arrange")) }
                    (form_start(&inside.principal.csrf(), &Problems::none()))
                    table {
                        thead {
                            tr {
                                th { (i18n::t(l, "table.arrange_position")) }
                                th { (i18n::t(l, "form.name")) }
                                th { (i18n::t(l, "table.arrange_hidden")) }
                            }
                        }
                        tbody {
                            @for (n, t) in of_app(TableState::Active).enumerate() {
                                tr data-table=(t.internal_name) {
                                    td {
                                        input type="number" min="1" name={ "pos." (t.internal_name) } value=(n + 1)
                                          aria-label=(i18n::t(l, "table.arrange_position"));
                                    }
                                    td { (t.name) }
                                    td {
                                        input type="checkbox" name={ "hidden." (t.internal_name) } value="1"
                                          checked[t.settings.nav_hidden] aria-label=(i18n::t(l, "table.arrange_hidden"));
                                    }
                                }
                            }
                        }
                    }
                    button type="submit" { (i18n::t(l, "table.arrange_save")) }
                }
            }
            @if of_app(TableState::Trash).next().is_some() {
                h2 { (i18n::t(l, "structure.trash")) }
            }
            @for t in of_app(TableState::Trash) {
                @let address = format!("/w/{ws}/a/{}/t/{}", app.internal_name, t.internal_name);
                div.nx-row data-table=(t.internal_name) data-trashed {
                    span.nx-row-name { (t.name) }
                    code { (t.internal_name) }
                    form.nx-inline hx-patch=(address) {
                        input type="hidden" name="state" value="active";
                        button type="submit" { (i18n::t(l, "structure.restore")) }
                    }
                    form.nx-inline.nx-inline-next hx-delete={ (address) "?purge=1" } {
                        button.nx-danger type="submit" { (i18n::t(l, "structure.purge")) }
                    }
                }
            }
            (new_table_form(l, &inside.principal.csrf(), ws, &app.internal_name, "", &Problems::none()))
        }
    }
}

/// The order of an app's tables and which are hidden, as the form of
/// [`tables_of`] sends them (`pos.<table>`, `hidden.<table>`).
pub async fn arrange(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app)): Path<(String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    if let Err(answer) = inside.app(&app) {
        return *answer;
    }
    if !inside.admin() {
        return inside.forbidden();
    }
    let mut order: Vec<(i64, usize, String)> = Vec::new();
    let mut hidden: Vec<String> = Vec::new();
    for (at, (name, value)) in pairs.iter().enumerate() {
        if let Some(table) = name.strip_prefix("pos.") {
            let n = value.trim().parse::<i64>().unwrap_or(i64::MAX);
            order.push((n, at, table.to_string()));
        } else if let Some(table) = name.strip_prefix("hidden.") {
            hidden.push(table.to_string());
        }
    }
    order.sort();
    let order: Vec<String> = order.into_iter().map(|(_, _, t)| t).collect();
    let ws = inside.ws();
    match no50kyear_ddl::structure::arrange_tables(
        &state.db,
        &inside.principal,
        ws,
        &app,
        &order,
        &hidden,
    )
    .await
    {
        Ok(()) => page::go(&inside.visitor, &format!("/w/{ws}/a/{app}")),
        Err(e) => respond(&e, &inside.visitor),
    }
}

pub async fn create(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app)): Path<(String, String)>,
    axum::Form(given): axum::Form<NewTable>,
) -> Response {
    let SessionTx {
        principal,
        visitor,
        tx,
    } = session;
    drop(tx);
    let ws = match id(&ws) {
        Ok(ws) => ws,
        Err(e) => return respond(&e, &visitor),
    };
    let change = Change::CreateTable {
        app: app.clone(),
        table: TableInput {
            name: given.name.clone(),
            attachments: given
                .attachments
                .is_some()
                .then(|| i18n::t(visitor.locale, "table.attachments_field")),
            ..TableInput::default()
        },
    };
    match engine::apply(&state.db, &principal, ws, &change, false).await {
        Ok(done) => {
            let table = done.table.unwrap_or_default();
            page::go(&visitor, &format!("/w/{ws}/a/{app}/t/{table}/fields"))
        }
        Err(e) if Problems::belongs_in_form(&e) => {
            let l = visitor.locale;
            let form = new_table_form(
                l,
                &principal.csrf(),
                ws,
                &app,
                &given.name,
                &Problems::of(&e, &visitor),
            );
            page::form_again(&e, &visitor, &principal, &i18n::t(l, "table.new"), form)
        }
        Err(e) => respond(&e, &visitor),
    }
}

/// The table itself: its default view (ADR 7).
pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): Path<(String, String, String)>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    let place = match place(&inside, &app, &table, false) {
        Ok(place) => place,
        Err(answer) => return *answer,
    };
    let view = inside
        .catalog
        .views(place.table.id)
        .find(|v| v.is_default)
        .map_or("all", |v| v.internal_name.as_str());
    let to = format!("{}/v/{view}", place.base());
    let mut response = StatusCode::SEE_OTHER.into_response();
    if let Ok(value) = HeaderValue::from_str(&to) {
        response
            .headers_mut()
            .insert(axum::http::header::LOCATION, value);
    }
    response
}

#[derive(Deserialize, Default)]
pub struct TableForm {
    #[serde(default)]
    name: String,
    #[serde(default)]
    internal_name: String,
    #[serde(default)]
    icon: String,
    /// `active`: take the table out of the trash.
    #[serde(default)]
    state: String,
    /// Internal name of the field that stands for a record; empty: the first text field.
    #[serde(default)]
    display_field: Option<String>,
    /// The name in the workspace's other language.
    #[serde(default)]
    label_other: Option<String>,
}

/// The fields that can stand for a record of a table, for a select.
fn display_choices(l: Locale, table: &Table) -> Vec<(String, String)> {
    let mut all = vec![(String::new(), i18n::t(l, "table.display_field_first"))];
    all.extend(
        table
            .active_fields()
            .filter(|f| {
                f.physical_column.is_some()
                    && !matches!(
                        f.ty,
                        FieldType::LinkOne
                            | FieldType::Multiline
                            | FieldType::RichText
                            | FieldType::Location
                            | FieldType::Color
                            | FieldType::Icon
                            | FieldType::Appointment
                            | FieldType::Signature
                            | FieldType::DynamicChoice
                            | FieldType::DynamicMultiChoice
                    )
            })
            .map(|f| (f.internal_name.clone(), f.name.clone())),
    );
    all
}

fn table_form(
    l: Locale,
    csrf: &str,
    address: &str,
    given: &TableForm,
    display: &[(String, String)],
    other_name: Markup,
    problems: &Problems,
) -> Markup {
    html! {
        form.nx-form hx-patch=(address) hx-target="this" hx-swap="outerHTML" {
            h2 { (i18n::t(l, "table.settings")) }
            (form_start(csrf, problems))
            (field(&i18n::t(l, "form.name"), "name", "text", &given.name, true, problems))
            (other_name)
            (field(&i18n::t(l, "form.internal_name"), "internal_name", "text", &given.internal_name, true, problems))
            (field(&i18n::t(l, "form.icon"), "icon", "text", &given.icon, false, problems))
            (select(&i18n::t(l, "table.display_field"), "display_field", display, given.display_field.as_deref().unwrap_or(""), problems))
            button type="submit" { (i18n::t(l, "form.save")) }
        }
    }
}

pub async fn change(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): Path<(String, String, String)>,
    axum::Form(given): axum::Form<TableForm>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    let place = match place(&inside, &app, &table, true) {
        Ok(place) => place,
        Err(answer) => return *answer,
    };
    let (ws, l) = (inside.ws(), inside.visitor.locale);
    let change = if given.state == "active" {
        Change::RestoreTable {
            table: table.clone(),
        }
    } else {
        Change::UpdateTable {
            table: table.clone(),
            input: TableInput {
                name: given.name.clone(),
                internal_name: given.internal_name.clone(),
                icon: Some(given.icon.clone()),
                display_field: given.display_field.clone(),
                attachments: None,
            },
        }
    };
    let done = match engine::apply(&state.db, &inside.principal, ws, &change, false).await {
        Ok(done) => inside
            .save_other_name(
                &state,
                no50kyear_ddl::structure::Named::Table,
                place.table.id,
                given.label_other.as_deref(),
            )
            .await
            .map(|()| done),
        Err(e) => Err(e),
    };
    match done {
        Ok(done) => {
            let now = done.table.unwrap_or(table);
            page::go(&inside.visitor, &format!("/w/{ws}/a/{app}/t/{now}/fields"))
        }
        Err(e) if Problems::belongs_in_form(&e) => {
            let problems = Problems::of(&e, &inside.visitor);
            let form = table_form(
                l,
                &inside.principal.csrf(),
                &place.base(),
                &given,
                &display_choices(l, place.table),
                inside.other_name_field(given.label_other.as_deref().unwrap_or(""), &problems),
                &problems,
            );
            page::form_again(
                &e,
                &inside.visitor,
                &inside.principal,
                &i18n::t(l, "table.settings"),
                form,
            )
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

#[derive(Deserialize, Default)]
pub struct Removal {
    /// Set by the confirmation dialog.
    #[serde(default)]
    confirm: String,
    /// Drop for good what is in the trash.
    #[serde(default)]
    purge: String,
    #[serde(default)]
    back: String,
}

#[derive(Deserialize, Default)]
pub struct FieldsQuery {
    /// Set: the answer has the form for a new field in the panel.
    #[serde(default)]
    new: String,
    #[serde(default)]
    back: String,
}

/// Puts a table into the trash, or with `?purge=1` drops a trashed one.
pub async fn remove(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): Path<(String, String, String)>,
    Query(how): Query<Removal>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    let place = match place(&inside, &app, &table, true) {
        Ok(place) => place,
        Err(answer) => return *answer,
    };
    let purge = !how.purge.is_empty();
    let change = if purge {
        Change::PurgeTable {
            table: table.clone(),
        }
    } else {
        Change::TrashTable {
            table: table.clone(),
        }
    };
    let again = format!(
        "{}?confirm=1{}",
        place.base(),
        if purge { "&purge=1" } else { "" }
    );
    match apply(&state, &inside, &change, !how.confirm.is_empty(), &again).await {
        Ok(_) => page::go(&inside.visitor, &format!("/w/{}/a/{app}", inside.ws())),
        Err(answer) => *answer,
    }
}

// ---------------------------------------------------------------- fields

#[derive(Deserialize, Default)]
pub struct NewField {
    #[serde(default)]
    name: String,
    #[serde(default, rename = "type")]
    ty: String,
    /// The view the form was opened from, to go back to.
    #[serde(default)]
    back: String,
    /// Links: the internal name of the table the field links to.
    #[serde(default)]
    target: String,
    /// A list of links whose other side is a list too.
    #[serde(default)]
    many_to_many: Option<String>,
    /// Links: the name of the field the other table gets.
    #[serde(default)]
    reverse_name: String,
    /// Calculated by a formula, which is put together after.
    #[serde(default)]
    calculated: Option<String>,
}

/// The tables of the workspace a field can link to, for a select.
fn link_targets(l: Locale, inside: &Inside) -> Vec<(String, String)> {
    let mut all = vec![(String::new(), i18n::t(l, "field.link.no_target"))];
    all.extend(
        inside
            .catalog
            .tables()
            .iter()
            .filter(|t| t.state == TableState::Active)
            .map(|t| (t.internal_name.clone(), t.name.clone())),
    );
    all
}

/// Where to go after a change of a field: back to the view it was started
/// from, if that is a view of this table, else to the list of fields.
fn after(base: &str, back: &str) -> String {
    if back.starts_with(&format!("{base}/v/")) && crate::login::safe(back) == back {
        back.to_string()
    } else {
        format!("{base}/fields")
    }
}

fn back_field(back: &str) -> Markup {
    html! { @if !back.is_empty() { input type="hidden" name="back" value=(back); } }
}

fn types(l: Locale) -> Vec<(String, String)> {
    TYPES
        .iter()
        .map(|ty| (ty.as_str().to_string(), type_label(l, *ty)))
        .collect()
}

fn new_field_form(
    l: Locale,
    csrf: &str,
    base: &str,
    given: &NewField,
    targets: &[(String, String)],
    problems: &Problems,
) -> Markup {
    let action = format!("{base}/fields");
    let chosen = if given.ty.is_empty() {
        "text"
    } else {
        &given.ty
    };
    html! {
        form.nx-form method="post" action=(action) hx-post=(action) hx-target="this" hx-swap="outerHTML" {
            h2 { (i18n::t(l, "field.new")) }
            (form_start(csrf, problems))
            (back_field(&given.back))
            (field(&i18n::t(l, "form.name"), "name", "text", &given.name, true, problems))
            (select(&i18n::t(l, "field.type_label"), "type", &types(l), chosen, problems))
            // Read for the two link types only.
            fieldset.nx-link-setup {
                legend { (i18n::t(l, "field.link.setup")) }
                (select(&i18n::t(l, "field.link.target"), "target", targets, &given.target, problems))
                (field(&i18n::t(l, "field.link.reverse_name"), "reverse_name", "text", &given.reverse_name, false, problems))
                (check("many_to_many", &i18n::t(l, "field.link.many_to_many"), given.many_to_many.is_some()))
            }
            // Number, text, yes / no, date, time, date and time: calculated by a formula (plan 5.3).
            (check("calculated", &i18n::t(l, "formula.calculated"), given.calculated.is_some()))
            @if let Some(problem) = problems.field("formula") {
                span.nx-field-error role="alert" { (problem) }
            }
            button type="submit" { (i18n::t(l, "form.create")) }
        }
    }
}

fn check(name: &str, label: &str, on: bool) -> Markup {
    html! {
        label.nx-check {
            input type="checkbox" name=(name) value="1" checked[on];
            span { (label) }
        }
    }
}

/// One row of the option editor, as typed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OptionRow {
    /// Empty: a new option.
    id: String,
    label: String,
    /// (language, label) in the other languages.
    other: Vec<(String, String)>,
    color: String,
    icon: String,
    archived: bool,
    delete: bool,
    /// Where the option stands among the others; rows are put in this order.
    position: String,
}

/// The form of a field's settings, as sent. It has controls whose names
/// are numbered (the options) and one that comes several times (the
/// default of a multiple choice), so it is read from the pairs of the form.
#[derive(Default)]
pub struct FieldForm {
    name: String,
    /// The name in the workspace's other language; None: not asked for.
    label_other: Option<String>,
    internal_name: String,
    ty: String,
    required: Option<String>,
    unique: Option<String>,
    indexed: Option<String>,
    searchable: Option<String>,
    /// As typed, in the visitor's language. For a choice: the id of the option.
    default: String,
    /// Multiple choice: the ids of the options that are ticked.
    defaults: Vec<String>,
    /// Choice fields: the rows of the option editor.
    options: Vec<OptionRow>,
    /// Choice fields: new options, one per line, after the rows.
    options_bulk: String,
    /// The box held JSON that is no list of options (release 1.3).
    options_bad: bool,
    /// `active`: take the field out of the trash.
    state: String,
    back: String,
    /// Set by the confirmation dialog.
    confirm: bool,
    /// A link to one record: what happens when the linked record is deleted.
    on_delete: String,
    /// Links: the name of the table the field links to, to show it.
    target: String,
    /// Who may read the field; None: whoever sees the record.
    read_roles: Option<Vec<String>>,
    /// Who may write the field; None: whoever may change the record.
    write_roles: Option<Vec<String>>,
    /// An appointment: no two overlap (ticked), within the records with the
    /// same value of this field (internal name; empty: among all).
    no_overlap: Option<String>,
    no_overlap_within: String,
    /// The fields "no overlap" can be counted within: (internal name, name).
    /// Not sent; filled in for the form.
    scopes: Vec<(String, String)>,
    /// A choice from a table: `table` or `table/view` (internal names).
    source: String,
    /// `there=here`: only the records whose field there is this record's here.
    matching: String,
    /// What the two can be: (value, label). Not sent; filled in for the form.
    sources: Vec<(String, String)>,
    matchings: Vec<(String, String)>,
    /// A calculated field (plan 5.3): shown, not sent.
    calculated: bool,
    /// Sent: the field stops being calculated and keeps its values.
    stop_calculating: Option<String>,
    /// A rollup (plan 5.3): `via` or `via.field`, and the aggregate; the
    /// form had these controls.
    rollup_of: String,
    rollup_aggregate: String,
    rollup_shown: bool,
    /// What a rollup can be made of: (value, label). Not sent.
    rollups: Vec<(String, String)>,
}

impl FieldForm {
    fn read(pairs: &[(String, String)]) -> FieldForm {
        let mut form = FieldForm::default();
        let mut rows: Vec<(usize, OptionRow)> = Vec::new();
        for (name, value) in pairs {
            let on = || Some(value.clone());
            match name.as_str() {
                "name" => form.name = value.clone(),
                "label_other" => form.label_other = Some(value.clone()),
                "internal_name" => form.internal_name = value.clone(),
                "type" => form.ty = value.clone(),
                "required" => form.required = on(),
                "unique" => form.unique = on(),
                "indexed" => form.indexed = on(),
                "searchable" => form.searchable = on(),
                "default" => {
                    if !value.trim().is_empty() {
                        form.defaults.push(value.trim().to_string());
                        form.default = value.clone();
                    }
                }
                "state" => form.state = value.clone(),
                "back" => form.back = value.clone(),
                "confirm" => form.confirm = !value.is_empty(),
                "on_delete" => form.on_delete = value.clone(),
                "no_overlap" => form.no_overlap = on(),
                "no_overlap_within" => form.no_overlap_within = value.clone(),
                "source" => form.source = value.clone(),
                "stop_calculating" => form.stop_calculating = on(),
                "rollup_of" => {
                    form.rollup_of = value.clone();
                    form.rollup_shown = true;
                }
                "rollup_aggregate" => form.rollup_aggregate = value.clone(),
                "matching" => form.matching = value.clone(),
                "options_bulk" => form.options_bulk = value.clone(),
                other => {
                    // `o.<n>.<part>`: one control of row n of the option editor.
                    let mut parts = other.splitn(3, '.');
                    let (Some("o"), Some(n), Some(part)) =
                        (parts.next(), parts.next(), parts.next())
                    else {
                        continue;
                    };
                    let Ok(n) = n.parse::<usize>() else { continue };
                    if n >= engine::OPTIONS_MAX + 10 {
                        continue;
                    }
                    let at = match rows.iter().position(|(i, _)| *i == n) {
                        Some(at) => at,
                        None => {
                            rows.push((n, OptionRow::default()));
                            rows.len() - 1
                        }
                    };
                    let row = &mut rows[at].1;
                    match part {
                        "id" => row.id = value.clone(),
                        "label" => row.label = value.clone(),
                        "color" => row.color = value.clone(),
                        "icon" => row.icon = value.clone(),
                        "archived" => row.archived = true,
                        "delete" => row.delete = true,
                        "pos" => row.position = value.clone(),
                        _ => {
                            if let Some(locale) = part.strip_prefix("t.") {
                                row.other.push((locale.to_string(), value.clone()));
                            }
                        }
                    }
                }
            }
        }
        rows.sort_by_key(|(n, _)| *n);
        form.options = rows.into_iter().map(|(_, row)| row).collect();
        // Several new options at once: each line a row without a position,
        // so after the others; a line that is a label already is left out.
        // Or (release 1.3) a JSON list of labels or of objects with `label`,
        // `color` and `icon`, checked by the engine like rows.
        let bulk = form.options_bulk.trim();
        // JSON is meant when `[` is followed by `"`, `{` or `]`: "[A] Urgent"
        // is lines like any other text, `["S",` broken JSON that is refused.
        let lines = |bulk: &str| -> Vec<(String, String, String)> {
            bulk.lines()
                .map(|l| (l.to_string(), String::new(), String::new()))
                .collect()
        };
        let json = bulk
            .strip_prefix('[')
            .is_some_and(|rest| rest.trim_start().starts_with(['"', '{', ']']));
        let new: Vec<(String, String, String)> = if json {
            #[derive(serde::Deserialize)]
            #[serde(untagged)]
            enum Given {
                Label(String),
                Full {
                    label: String,
                    #[serde(default)]
                    color: String,
                    #[serde(default)]
                    icon: String,
                },
            }
            match serde_json::from_str::<Vec<Given>>(bulk) {
                Ok(given) => given
                    .into_iter()
                    .map(|g| match g {
                        Given::Label(label) => (label, String::new(), String::new()),
                        Given::Full { label, color, icon } => (label, color, icon),
                    })
                    .collect(),
                Err(_) => {
                    form.options_bad = true;
                    Vec::new()
                }
            }
        } else {
            lines(bulk)
        };
        for (label, color, icon) in new
            .into_iter()
            .map(|(l, c, i)| (l.trim().to_string(), c, i))
            .filter(|(l, _, _)| !l.is_empty())
            .take(engine::OPTIONS_MAX)
        {
            let known = form
                .options
                .iter()
                .any(|o| !o.delete && o.label.trim().eq_ignore_ascii_case(&label));
            if !known {
                form.options.push(OptionRow {
                    label,
                    color,
                    icon,
                    ..OptionRow::default()
                });
            }
        }
        if !form.options_bad {
            form.options_bulk.clear();
        }
        let controls = || pairs.iter().map(|(k, v)| (k.as_str(), v.as_str()));
        form.read_roles = crate::members::sent_roles(controls(), "read");
        form.write_roles = crate::members::sent_roles(controls(), "write");
        form
    }

    /// The options as the engine takes them: without the rows that are
    /// empty or marked for deletion, in the order of their positions.
    fn option_inputs(&self) -> Result<Vec<OptionInput>, ()> {
        let mut kept: Vec<(i64, usize, OptionInput)> = Vec::new();
        for (at, row) in self.options.iter().enumerate() {
            let id = match row.id.trim() {
                "" => None,
                id => Some(id.parse::<i32>().map_err(|_| ())?),
            };
            if row.delete || (id.is_none() && row.label.trim().is_empty()) {
                continue;
            }
            // A row without a position stays where it stands: behind the numbered ones.
            let position = row.position.trim().parse::<i64>().unwrap_or(i64::MAX);
            kept.push((
                position,
                at,
                OptionInput {
                    id,
                    label: row.label.clone(),
                    translations: row.other.clone(),
                    color: Some(row.color.clone()).filter(|c| !c.is_empty()),
                    archived: row.archived,
                    icon: Some(row.icon.trim().to_string()).filter(|i| !i.is_empty()),
                },
            ));
        }
        kept.sort_by_key(|(position, at, _)| (*position, *at));
        Ok(kept.into_iter().map(|(_, _, option)| option).collect())
    }
}

/// Empty rows the option editor offers for new options.
const NEW_OPTION_ROWS: usize = 3;

/// The colours an option can have, for a select.
fn colors(l: Locale) -> Vec<(String, String)> {
    let mut all = vec![(String::new(), i18n::t(l, "color.none"))];
    all.extend(COLORS.iter().map(|c| {
        (
            c.to_string(),
            i18n::message(l, &format!("color.{c}"), &[]).unwrap_or_else(|| c.to_string()),
        )
    }));
    all
}

/// The options of a choice field as a table of controls: one row for each
/// option there is, and a few empty ones for new options.
fn option_editor(l: Locale, given: &FieldForm, others: &[Locale], problems: &Problems) -> Markup {
    let colors = colors(l);
    let new = given.options.iter().filter(|o| o.id.is_empty()).count();
    let blank = OptionRow::default();
    let rows = given
        .options
        .iter()
        .chain(std::iter::repeat_n(
            &blank,
            NEW_OPTION_ROWS.saturating_sub(new),
        ))
        .enumerate();
    html! {
        fieldset.nx-options {
            legend { (i18n::t(l, "field.option.list")) }
            @if let Some(problem) = problems.field("options") {
                span.nx-field-error role="alert" { (problem) }
            }
            table {
                thead {
                    tr {
                        th { (i18n::t(l, "field.option.position")) }
                        th { (i18n::t(l, "field.option.label")) }
                        @for other in others {
                            th { (i18n::t_with(l, "field.option.label_in", &[("language", language(l, *other))])) }
                        }
                        th { (i18n::t(l, "field.option.color")) }
                        th { (i18n::t(l, "field.option.icon")) }
                        th { (i18n::t(l, "field.option.archived")) }
                        th { (i18n::t(l, "field.option.delete")) }
                    }
                }
                tbody {
                    @for (n, row) in rows {
                        @let name = |part: &str| format!("o.{n}.{part}");
                        @let position = if row.position.is_empty() && !row.id.is_empty() { (n + 1).to_string() } else { row.position.clone() };
                        tr data-new[row.id.is_empty()] {
                            td {
                                input type="hidden" name=(name("id")) value=(row.id);
                                input.nx-option-pos type="number" min="1" name=(name("pos")) value=(position)
                                  aria-label=(i18n::t(l, "field.option.position"));
                            }
                            td {
                                input type="text" name=(name("label")) value=(row.label) maxlength=(engine::OPTION_LABEL_MAX)
                                  aria-label=(i18n::t(l, "field.option.label"));
                            }
                            @for other in others {
                                @let code = other.code();
                                @let text = row.other.iter().find(|(c, _)| c == code).map_or("", |(_, t)| t.as_str());
                                td {
                                    input type="text" name=(name(&format!("t.{code}"))) value=(text) maxlength=(engine::OPTION_LABEL_MAX)
                                      aria-label=(i18n::t_with(l, "field.option.label_in", &[("language", language(l, *other))]));
                                }
                            }
                            td {
                                select name=(name("color")) aria-label=(i18n::t(l, "field.option.color")) {
                                    @for (value, text) in &colors {
                                        option value=(value) selected[*value == row.color] { (text) }
                                    }
                                }
                            }
                            td {
                                input.nx-option-icon type="text" name=(name("icon")) value=(row.icon) maxlength="32" size="3"
                                  aria-label=(i18n::t(l, "field.option.icon"));
                            }
                            td {
                                @if !row.id.is_empty() {
                                    input type="checkbox" name=(name("archived")) value="1" checked[row.archived]
                                      aria-label=(i18n::t(l, "field.option.archived"));
                                }
                            }
                            td {
                                @if !row.id.is_empty() {
                                    input type="checkbox" name=(name("delete")) value="1" checked[row.delete]
                                      aria-label=(i18n::t(l, "field.option.delete"));
                                }
                            }
                        }
                    }
                }
            }
            p.nx-note { (i18n::t(l, "field.option.hint")) }
            label.nx-options-bulk {
                span { (i18n::t(l, "field.option.bulk")) }
                textarea name="options_bulk" rows="4" { (given.options_bulk) }
                small.nx-note { (i18n::t(l, "field.option.bulk_hint")) }
            }
        }
    }
}

fn language(l: Locale, of: Locale) -> String {
    match of {
        Locale::De => i18n::t(l, "language.de"),
        Locale::En => i18n::t(l, "language.en"),
    }
}

/// The languages labels can be translated into: all but the one the names
/// of the workspace are written in.
fn other_languages(inside: &Inside) -> Vec<Locale> {
    let main = inside.catalog.workspace.settings.main_locale.as_str();
    Locale::ALL
        .into_iter()
        .filter(|l| l.code() != main)
        .collect()
}

/// The settings of a field, for the panel.
#[allow(clippy::too_many_arguments)]
fn field_panel(
    l: Locale,
    csrf: &str,
    base: &str,
    name: &str,
    given: &FieldForm,
    others: &[Locale],
    other_name: Markup,
    roles: &[(String, String)],
    problems: &Problems,
) -> Markup {
    let address = format!("{base}/fields/{name}");
    let yes_no = vec![
        (String::new(), i18n::t(l, "field.default_none")),
        ("true".to_string(), i18n::t(l, "field.yes")),
        ("false".to_string(), i18n::t(l, "field.no")),
    ];
    html! {
        section.nx-panel-body #nx-field-settings {
            header.nx-panel-head {
                h2 { (i18n::t(l, "field.settings")) }
                a.nx-panel-close href=(after(base, &given.back)) { (i18n::t(l, "form.close")) }
            }
            form.nx-form hx-patch=(address) hx-target="#nx-field-settings" hx-swap="outerHTML" {
                (form_start(csrf, problems))
                (back_field(&given.back))
                (field(&i18n::t(l, "form.name"), "name", "text", &given.name, true, problems))
                (other_name)
                (field(&i18n::t(l, "form.internal_name"), "internal_name", "text", &given.internal_name, true, problems))
                (select(&i18n::t(l, "field.type_label"), "type", &types(l), &given.ty, problems))
                // A number, text or date can sum up the records of a list of links.
                @if !given.calculated && matches!(given.ty.as_str(), "number" | "text" | "date" | "datetime") && !given.rollups.is_empty() {
                    fieldset.nx-field.nx-rollup {
                        legend.nx-field-label { (i18n::t(l, "rollup.title")) }
                        @let of: Vec<(String, String)> = std::iter::once((String::new(), i18n::t(l, "rollup.none")))
                            .chain(given.rollups.iter().cloned()).collect();
                        (select(&i18n::t(l, "rollup.of"), "rollup_of", &of, &given.rollup_of, problems))
                        @let aggregates: Vec<(String, String)> = ["count", "sum", "avg", "min", "max", "first", "concat"].iter()
                            .map(|a| (a.to_string(), rollup_label(l, a))).collect();
                        (select(&i18n::t(l, "rollup.aggregate"), "rollup_aggregate", &aggregates, &given.rollup_aggregate, problems))
                        @if let Some(problem) = problems.field("rollup") {
                            span.nx-field-error role="alert" { (problem) }
                        }
                    }
                }
                // A calculated field: its formula, and the way back to a field of its own.
                @if given.calculated {
                    p.nx-note {
                        (i18n::t(l, "formula.is_calculated")) " "
                        a.nx-formula-link href={ (address) "/formula" } hx-get={ (address) "/formula" } hx-target="#nx-panel" { (i18n::t(l, "formula.edit")) }
                    }
                    @if let Some(problem) = problems.field("formula") {
                        span.nx-field-error role="alert" { (problem) }
                    }
                    (check("stop_calculating", &i18n::t(l, "formula.stop"), false))
                }
                @let offered: Vec<&OptionRow> = given.options.iter()
                    .filter(|o| !o.id.is_empty() && !o.archived && !o.delete).collect();
                @if !given.target.is_empty() {
                    p.nx-note data-link-target { (i18n::t_with(l, "field.link.to", &[("table", given.target.clone())])) }
                }
                @match given.ty.as_str() {
                    "link_one" => {
                        @let actions = vec![
                            ("restrict".to_string(), i18n::t(l, "field.link.on_delete.restrict")),
                            ("set_null".to_string(), i18n::t(l, "field.link.on_delete.set_null")),
                            ("cascade".to_string(), i18n::t(l, "field.link.on_delete.cascade")),
                        ];
                        (select(&i18n::t(l, "field.link.on_delete_label"), "on_delete", &actions, &given.on_delete, problems))
                    }
                    "link_many" => {},
                    "bool" => (select(&i18n::t(l, "field.default"), "default", &yes_no, &given.default, problems)),
                    "choice" => {
                        (option_editor(l, given, others, problems))
                        @let choices: Vec<(String, String)> = std::iter::once((String::new(), i18n::t(l, "field.default_none")))
                            .chain(offered.iter().map(|o| (o.id.clone(), o.label.clone()))).collect();
                        (select(&i18n::t(l, "field.default"), "default", &choices, &given.default, problems))
                    }
                    "multi_choice" => {
                        (option_editor(l, given, others, problems))
                        @let choices: Vec<(String, String, bool)> = offered.iter()
                            .map(|o| (o.id.clone(), o.label.clone(), given.defaults.contains(&o.id))).collect();
                        fieldset.nx-field.nx-checks {
                            legend.nx-field-label { (i18n::t(l, "field.default")) }
                            @for (id, label, ticked) in &choices {
                                label.nx-check {
                                    input type="checkbox" name="default" value=(id) checked[*ticked];
                                    span { (label) }
                                }
                            }
                            @if let Some(problem) = problems.field("default") {
                                span.nx-field-error role="alert" { (problem) }
                            }
                        }
                    }
                    // Who a record belongs to is not the same for every record.
                    "user" => {},
                    // Its records come from a table: which, as which view filters them,
                    // and matching what. No default: what is on offer depends on the record.
                    "dynamic_choice" | "dynamic_multi_choice" => {
                        @let sources: Vec<(String, String)> = std::iter::once((String::new(), String::new()))
                            .chain(given.sources.iter().cloned()).collect();
                        (select(&i18n::t(l, "field.source"), "source", &sources, &given.source, problems))
                        @if !given.matchings.is_empty() {
                            @let matchings: Vec<(String, String)> = std::iter::once((String::new(), i18n::t(l, "field.matching_none")))
                                .chain(given.matchings.iter().cloned()).collect();
                            (select(&i18n::t(l, "field.matching"), "matching", &matchings, &given.matching, problems))
                        }
                    }
                    // An appointment has no default: no two records would start at the same time.
                    "appointment" => {
                        (check("no_overlap", &i18n::t(l, "field.no_overlap"), given.no_overlap.is_some()))
                        @let scopes: Vec<(String, String)> = std::iter::once((String::new(), i18n::t(l, "field.no_overlap_all")))
                            .chain(given.scopes.iter().cloned()).collect();
                        (select(&i18n::t(l, "field.no_overlap_within"), "no_overlap_within", &scopes, &given.no_overlap_within, problems))
                    }
                    _ => (field(&i18n::t(l, "field.default"), "default", "text", &given.default, false, problems)),
                }
                // A list of links has names and nothing else; a link is always indexed and never searched.
                @if given.ty != "link_many" {
                    (check("required", &i18n::t(l, "field.required"), given.required.is_some()))
                    @if let Some(problem) = problems.field("required") {
                        span.nx-field-error role="alert" { (problem) }
                    }
                    (check("unique", &i18n::t(l, "field.unique"), given.unique.is_some()))
                    @if let Some(problem) = problems.field("unique") {
                        span.nx-field-error role="alert" { (problem) }
                    }
                }
                @if let Some(problem) = problems.field("searchable") {
                    span.nx-field-error role="alert" { (problem) }
                }
                @if given.ty != "link_many" && given.ty != "link_one" {
                    (check("indexed", &i18n::t(l, "field.indexed"), given.indexed.is_some()))
                    (check("searchable", &i18n::t(l, "field.searchable"), given.searchable.is_some()))
                }
                (crate::members::role_limit(
                    &i18n::t(l, "field.read_roles"),
                    &i18n::t(l, "field.roles_limit"),
                    "read",
                    roles,
                    given.read_roles.as_deref(),
                ))
                (crate::members::role_limit(
                    &i18n::t(l, "field.write_roles"),
                    &i18n::t(l, "field.roles_limit"),
                    "write",
                    roles,
                    given.write_roles.as_deref(),
                ))
                @if let Some(problem) = problems.field("roles") {
                    span.nx-field-error role="alert" { (problem) }
                }
                button type="submit" { (i18n::t(l, "form.save")) }
            }
            form.nx-form hx-delete=(address) {
                (back_field(&given.back))
                button.nx-danger type="submit" { (i18n::t(l, "field.trash")) }
            }
        }
    }
}

fn rollup_label(l: Locale, aggregate: &str) -> String {
    match aggregate {
        "count" => i18n::t(l, "rollup.count"),
        "sum" => i18n::t(l, "rollup.sum"),
        "avg" => i18n::t(l, "rollup.avg"),
        "min" => i18n::t(l, "rollup.min"),
        "max" => i18n::t(l, "rollup.max"),
        "first" => i18n::t(l, "rollup.first"),
        _ => i18n::t(l, "rollup.concat"),
    }
}

fn flag(on: bool, label: String) -> Markup {
    html! { @if on { span.nx-tag { (label) } } }
}

fn fields_content(place: &Place) -> Markup {
    let inside = place.inside;
    let l = inside.visitor.locale;
    let base = place.base();
    let csrf = inside.principal.csrf();
    let table = place.table;
    let with_column = |state: FieldState| table.fields.iter().filter(move |f| f.state == state);
    // The form edits the name in the main language, whatever the reader's is.
    let given = TableForm {
        name: inside
            .plain
            .table_by_id(table.id)
            .map_or_else(|| table.name.clone(), |t| t.name.clone()),
        label_other: Some(inside.other_name(Labelled::Table, table.id)),
        internal_name: table.internal_name.clone(),
        icon: table.icon.clone().unwrap_or_default(),
        state: String::new(),
        display_field: table
            .display_field_id
            .and_then(|id| table.fields.iter().find(|f| f.id == id))
            .map(|f| f.internal_name.clone()),
    };
    html! {
        h1 { (chip(table.icon.as_deref(), None, &table.name)) " " (table.name) }
        p { a.nx-rules-link href={ (base) "/rules" } { (i18n::t(l, "rule.list")) } }
        p { a.nx-form-link href={ (base) "/forms/default" } { (i18n::t(l, "form_layout.link")) } }
        p { a.nx-print-link href={ (base) "/prints" } { (i18n::t(l, "print_layout.link")) } }
        p { a.nx-automations-link href={ (base) "/automations" } { (i18n::t(l, "automation.link")) } }
        p { a.nx-inbound-link href={ (base) "/inbound" } { (i18n::t(l, "inbound.link")) } }
        p { a.nx-sync-link href={ (base) "/sync" } { (i18n::t(l, "sync.link")) } }
        h2 { (i18n::t(l, "field.list")) }
        @if with_column(FieldState::Active).next().is_none() {
            p.nx-empty { (i18n::t(l, "field.none")) }
        }
        @for f in with_column(FieldState::Active) {
            @let address = format!("{base}/fields/{}", f.internal_name);
            div.nx-row data-field=(f.internal_name) {
                a.nx-row-name href=(address) hx-get=(address) hx-target="#nx-panel" hx-push-url="true" { (f.name) }
                code { (f.internal_name) }
                span.nx-note { (type_label(l, f.ty)) }
                @let target = link_target_name(inside, f);
                @if !target.is_empty() {
                    span.nx-note data-link-target { "→ " (target) }
                }
                @if let Some(next) = table.fields.iter().find(|n| n.replaces_field_id == Some(f.id)) {
                    span.nx-tag data-changing {
                        (i18n::t_with(l, "field.type_changing", &[("type", type_label(l, next.ty))]))
                    }
                }
                (flag(f.required, i18n::t(l, "field.required")))
                (flag(f.unique_values, i18n::t(l, "field.unique")))
                (flag(f.indexed, i18n::t(l, "field.indexed")))
                (flag(f.searchable, i18n::t(l, "field.searchable")))
            }
        }
        (new_field_form(l, &csrf, &base, &NewField::default(), &link_targets(l, inside), &Problems::none()))
        @if with_column(FieldState::Trash).next().is_some() {
            h2 { (i18n::t(l, "structure.trash")) }
        }
        @for f in with_column(FieldState::Trash) {
            @let address = format!("{base}/fields/{}", f.internal_name);
            div.nx-row data-field=(f.internal_name) data-trashed {
                span.nx-row-name { (f.name) }
                code { (f.internal_name) }
                span.nx-note { (type_label(l, f.ty)) }
                form.nx-inline hx-patch=(address) {
                    input type="hidden" name="state" value="active";
                    button type="submit" { (i18n::t(l, "structure.restore")) }
                }
                form.nx-inline.nx-inline-next hx-delete={ (address) "?purge=1" } {
                    button.nx-danger type="submit" { (i18n::t(l, "structure.purge")) }
                }
            }
        }
        (table_form(l, &csrf, &base, &given, &display_choices(l, table),
            inside.other_name_field(given.label_other.as_deref().unwrap_or(""), &Problems::none()), &Problems::none()))
        form.nx-form.nx-table-switches method="post" action={ (base) "/switches" } hx-post={ (base) "/switches" } {
            h2 { (i18n::t(l, "table.switches")) }
            (form_start(&csrf, &Problems::none()))
            label.nx-check {
                input type="checkbox" name="no_history" value="1" checked[table.settings.no_history];
                span { (i18n::t(l, "table.no_history")) }
            }
            label.nx-check {
                input type="checkbox" name="no_files" value="1" checked[table.settings.no_files];
                span { (i18n::t(l, "table.no_files")) }
            }
            button type="submit" { (i18n::t(l, "table.switches_save")) }
        }
        form.nx-form hx-delete=(base) {
            h2 { (i18n::t(l, "table.trash")) }
            p { (i18n::t(l, "table.trash_hint")) }
            button.nx-danger type="submit" { (i18n::t(l, "table.trash")) }
        }
    }
}

/// Opens the request, finds the table, and refuses everyone but administrators.
macro_rules! builder {
    ($state:expr, $session:expr, $ws:expr, $app:expr, $table:expr => $inside:ident, $place:ident) => {
        let $inside = match Inside::open(&$state, $session, &$ws).await {
            Ok(inside) => inside,
            Err(answer) => return *answer,
        };
        let $place = match place(&$inside, &$app, &$table, false) {
            Ok(place) => place,
            Err(answer) => return *answer,
        };
        if !$inside.admin() {
            return $inside.forbidden();
        }
    };
}

// Declared here, behind the macro it uses.
pub mod automations;
pub mod forms;
pub mod formula;
pub mod inbound;
pub mod prints;
pub mod rules;
pub mod sync;

#[derive(Deserialize, Default)]
pub struct SwitchesForm {
    #[serde(default)]
    no_history: Option<String>,
    #[serde(default)]
    no_files: Option<String>,
}

/// What a table keeps beside its records (release 1.2): its history of
/// changes, file fields.
pub async fn switches(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): Path<(String, String, String)>,
    axum::Form(given): axum::Form<SwitchesForm>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    let ws = inside.ws();
    let name = place.table.internal_name.clone();
    match no50kyear_ddl::structure::set_table_switches(
        &state.db,
        &inside.principal,
        ws,
        &name,
        given.no_history.is_some(),
        given.no_files.is_some(),
    )
    .await
    {
        Ok(()) => page::go(&inside.visitor, &format!("/w/{ws}/a/{app}/t/{name}/fields")),
        Err(e) => respond(&e, &inside.visitor),
    }
}

pub async fn fields(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): Path<(String, String, String)>,
    Query(query): Query<FieldsQuery>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    let l = inside.visitor.locale;
    // The form for a new field in the panel, as the grid's "+" asks for it.
    let panel = (!query.new.is_empty()).then(|| {
        let base = place.base();
        let given = NewField {
            back: query.back.clone(),
            ..NewField::default()
        };
        html! {
            section.nx-panel-body {
                header.nx-panel-head {
                    h2 { (i18n::t(l, "field.new")) }
                    a.nx-panel-close href=(after(&base, &query.back)) { (i18n::t(l, "form.close")) }
                }
                (new_field_form(l, &inside.principal.csrf(), &base, &given, &link_targets(l, &inside), &Problems::none()))
            }
        }
    });
    inside.page(
        &i18n::t(l, "field.list"),
        Some(&app),
        fields_content(&place),
        panel,
    )
}

pub async fn add_field(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): Path<(String, String, String)>,
    axum::Form(given): axum::Form<NewField>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    let l = inside.visitor.locale;
    let base = place.base();
    let again = |e: &Error| {
        let form = new_field_form(
            l,
            &inside.principal.csrf(),
            &base,
            &given,
            &link_targets(l, &inside),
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
    let Some(ty) = FieldType::parse(&given.ty) else {
        return again(&Error::not_valid(vec![no50kyear_core::FieldError::new(
            "type",
            "field.type_not_available",
        )]));
    };
    // A calculated field starts with a formula that is a value of its type;
    // the builder makes the real one.
    let formula = given.calculated.is_some().then(|| match ty {
        FieldType::Number => serde_json::json!({"op": "lit", "type": "number", "value": "0"}),
        FieldType::Bool => serde_json::json!({"op": "lit", "type": "bool", "value": false}),
        FieldType::Date => serde_json::json!({"op": "lit", "type": "date", "value": "2000-01-01"}),
        FieldType::Time => serde_json::json!({"op": "lit", "type": "time", "value": "00:00:00"}),
        FieldType::Datetime => {
            serde_json::json!({"op": "lit", "type": "datetime", "value": "2000-01-01T00:00:00Z"})
        }
        _ => serde_json::json!({"op": "concat", "args": []}),
    });
    // Text is what people search for; the other settings start off.
    let input = FieldInput {
        searchable: formula.is_none()
            && (ty.is_text() || matches!(ty, FieldType::RichText | FieldType::Location)),
        settings: formula.clone().map(|formula| FieldSettings {
            formula: Some(formula),
            ..FieldSettings::default()
        }),
        link: ty.is_link().then(|| LinkInput {
            target: given.target.clone(),
            many_to_many: given.many_to_many.is_some(),
            on_delete: OnDelete::Restrict,
            reverse_name: given.reverse_name.clone(),
        }),
        ..FieldInput::new(&given.name, ty)
    };
    let change = Change::AddField {
        table: table.clone(),
        field: input,
    };
    match engine::apply(&state.db, &inside.principal, inside.ws(), &change, false).await {
        // A calculated field: on to its formula.
        Ok(applied) if formula.is_some() => {
            let name = applied.field.unwrap_or_default();
            page::go(&inside.visitor, &format!("{base}/fields/{name}/formula"))
        }
        // A choice is of no use without options: on to its settings.
        Ok(applied) if ty.has_options() => {
            let name = applied.field.unwrap_or_default();
            let to = if given.back.is_empty() {
                format!("{base}/fields/{name}")
            } else {
                format!("{base}/fields/{name}?back={}", page::encode(&given.back))
            };
            page::go(&inside.visitor, &to)
        }
        Ok(_) => page::go(&inside.visitor, &after(&base, &given.back)),
        Err(e) if Problems::belongs_in_form(&e) => again(&e),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// The name of the table a link field leads to; empty for other fields.
fn link_target_name(inside: &Inside, field: &Field) -> String {
    field
        .link
        .as_ref()
        .and_then(|link| inside.catalog.table_by_id(link.target_tbl_id))
        .map(|t| t.name.clone())
        .unwrap_or_default()
}

/// The options of a field as the rows of the editor.
fn option_rows(inside: &Inside, field: &Field) -> Vec<OptionRow> {
    let others = other_languages(inside);
    inside
        .catalog
        .choice_options(field.id)
        .iter()
        .map(|o| OptionRow {
            id: o.id.to_string(),
            label: o.label.clone(),
            other: others
                .iter()
                .filter_map(|l| {
                    let label = inside.catalog.label(
                        Labelled::ChoiceOption,
                        i64::from(o.id),
                        (*l).into(),
                        "",
                    );
                    (!label.is_empty()).then(|| (l.code().to_string(), label.to_string()))
                })
                .collect(),
            color: o.color.clone().unwrap_or_default(),
            icon: o.icon.clone().unwrap_or_default(),
            archived: o.archived,
            delete: false,
            position: String::new(),
        })
        .collect()
}

impl FieldForm {
    /// The rollup as the form sends it; none where no list is chosen.
    fn rollup(&self) -> Option<no50kyear_core::catalog::Rollup> {
        let (via, field) = match self.rollup_of.split_once('.') {
            Some((via, field)) => (via, Some(field.to_string())),
            None => (self.rollup_of.as_str(), None),
        };
        if via.is_empty() {
            return None;
        }
        Some(no50kyear_core::catalog::Rollup {
            via: via.to_string(),
            field,
            aggregate: no50kyear_core::catalog::RollupAggregate::parse(&self.rollup_aggregate)
                .unwrap_or(no50kyear_core::catalog::RollupAggregate::Count),
        })
    }

    /// The source of a choice from a table as the form sends it.
    fn choice_source(&self) -> Option<ChoiceSource> {
        let (table, view) = match self.source.split_once('/') {
            Some((table, view)) => (table, Some(view.to_string())),
            None => (self.source.as_str(), None),
        };
        if table.is_empty() {
            return None;
        }
        Some(ChoiceSource {
            table: table.to_string(),
            view,
            matching: self.matching.split_once('=').map(|(there, here)| Matching {
                there: there.to_string(),
                here: here.to_string(),
            }),
        })
    }
}

/// What a rollup of a field of `table` can be made of: each list of links,
/// counted, and each field of the linked records that has a value of its
/// own: (`via` or `via.field`, label).
fn rollup_choices(inside: &Inside, table: &Table) -> Vec<(String, String)> {
    let mut all = Vec::new();
    for via in table
        .active_fields()
        .filter(|f| f.ty == FieldType::LinkMany)
    {
        all.push((via.internal_name.clone(), via.name.clone()));
        let Some(target) = via
            .link
            .as_ref()
            .and_then(|l| inside.catalog.table_by_id(l.target_tbl_id))
        else {
            continue;
        };
        for f in target.active_fields().filter(|f| {
            f.physical_column.is_some()
                && f.settings.rollup.is_none()
                && matches!(
                    f.ty,
                    FieldType::Number | FieldType::Text | FieldType::Date | FieldType::Datetime
                )
        }) {
            all.push((
                format!("{}.{}", via.internal_name, f.internal_name),
                format!("{} – {}", via.name, f.name),
            ));
        }
    }
    all
}

/// What the form of a choice from a table offers: the tables and their
/// views, and the pairs of fields of the chosen table and this one that
/// can be matched (the engine checks the same).
fn choice_sources(inside: &Inside, here: &Table, given: &mut FieldForm) {
    let catalog = &inside.catalog;
    given.sources = catalog
        .tables()
        .iter()
        .filter(|t| t.state == TableState::Active)
        .flat_map(|t| {
            std::iter::once((t.internal_name.clone(), t.name.clone())).chain(
                catalog.views(t.id).map(|v| {
                    (
                        format!("{}/{}", t.internal_name, v.internal_name),
                        format!("{} – {}", t.name, v.name),
                    )
                }),
            )
        })
        .collect();
    let chosen = given.source.split('/').next().unwrap_or_default();
    let Some(there) = catalog.table(chosen) else {
        given.matchings = Vec::new();
        return;
    };
    let kind = |f: &Field| {
        let ty = no50kyear_core::expr::Ty::of(f.ty)?;
        (!matches!(
            ty,
            no50kyear_core::expr::Ty::Choice
                | no50kyear_core::expr::Ty::Multi
                | no50kyear_core::expr::Ty::Location
        ))
        .then(|| (ty, f.link.as_ref().map(|l| l.target_tbl_id)))
    };
    given.matchings = there
        .active_fields()
        .filter_map(|a| kind(a).map(|k| (a, k)))
        .flat_map(|(a, k)| {
            here.active_fields()
                .filter(move |b| kind(b) == Some(k))
                .map(move |b| {
                    (
                        format!("{}={}", a.internal_name, b.internal_name),
                        format!("{}: {} = {}: {}", there.name, a.name, here.name, b.name),
                    )
                })
        })
        .collect();
}

/// The fields of a table that "no overlap" of an appointment can be
/// counted within: one value each that `=` compares (`engine` checks it).
fn overlap_scopes(table: &Table, appointment: &str) -> Vec<(String, String)> {
    table
        .active_fields()
        .filter(|f| f.internal_name != appointment)
        .filter(|f| {
            matches!(
                f.ty,
                FieldType::Text
                    | FieldType::Email
                    | FieldType::Phone
                    | FieldType::Url
                    | FieldType::Color
                    | FieldType::Icon
                    | FieldType::Number
                    | FieldType::Date
                    | FieldType::Choice
                    | FieldType::User
                    | FieldType::LinkOne
            )
        })
        .map(|f| (f.internal_name.clone(), f.name.clone()))
        .collect()
}

pub async fn field_settings(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, name)): Path<(String, String, String, String)>,
    Query(query): Query<FieldsQuery>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    let found = match find_field(&place, &name) {
        Ok(found) if found.state == FieldState::Active => found,
        Ok(_) => return *no_field(&inside),
        Err(answer) => return *answer,
    };
    let l = inside.visitor.locale;
    let on = |b: bool| b.then(|| "1".to_string());
    // The form edits the name in the main language, whatever the reader's is.
    let given = FieldForm {
        name: inside
            .plain
            .field_by_id(found.id)
            .map_or_else(|| found.name.clone(), |f| f.name.clone()),
        label_other: Some(inside.other_name(Labelled::Field, found.id)),
        internal_name: found.internal_name.clone(),
        ty: found.ty.as_str().to_string(),
        required: on(found.required),
        unique: on(found.unique_values),
        indexed: on(found.indexed),
        searchable: on(found.searchable),
        default: default_to_text(found.ty, found.default_value.as_ref(), l, zone(&inside)),
        defaults: match &found.default_value {
            Some(Value::Array(ids)) => ids.iter().map(|id| id.to_string()).collect(),
            _ => Vec::new(),
        },
        options: option_rows(&inside, found),
        options_bulk: String::new(),
        options_bad: false,
        state: String::new(),
        back: query.back.clone(),
        confirm: false,
        on_delete: found
            .link
            .as_ref()
            .and_then(|link| inside.catalog.relation(link.relation_id))
            .map(|r| r.on_delete.as_str().to_string())
            .unwrap_or_default(),
        target: link_target_name(&inside, found),
        read_roles: found.readable_roles.clone(),
        write_roles: found.writable_roles.clone(),
        no_overlap: on(found.settings.no_overlap.is_some()),
        no_overlap_within: found
            .settings
            .no_overlap
            .as_ref()
            .and_then(|n| n.within.clone())
            .unwrap_or_default(),
        scopes: overlap_scopes(place.table, &found.internal_name),
        source: found
            .settings
            .source
            .as_ref()
            .map(|s| match &s.view {
                Some(view) => format!("{}/{view}", s.table),
                None => s.table.clone(),
            })
            .unwrap_or_default(),
        matching: found
            .settings
            .source
            .as_ref()
            .and_then(|s| s.matching.as_ref())
            .map(|m| format!("{}={}", m.there, m.here))
            .unwrap_or_default(),
        sources: Vec::new(),
        matchings: Vec::new(),
        calculated: found.settings.formula.is_some(),
        stop_calculating: None,
        rollup_of: found
            .settings
            .rollup
            .as_ref()
            .map(|r| match &r.field {
                Some(f) => format!("{}.{f}", r.via),
                None => r.via.clone(),
            })
            .unwrap_or_default(),
        rollup_aggregate: found
            .settings
            .rollup
            .as_ref()
            .map(|r| r.aggregate.as_str().to_string())
            .unwrap_or_default(),
        rollup_shown: false,
        rollups: Vec::new(),
    };
    let mut given = given;
    choice_sources(&inside, place.table, &mut given);
    given.rollups = rollup_choices(&inside, place.table);
    let roles = crate::members::role_choices(&state, &inside).await;
    let panel = field_panel(
        l,
        &inside.principal.csrf(),
        &place.base(),
        &name,
        &given,
        &other_languages(&inside),
        inside.other_name_field(
            given.label_other.as_deref().unwrap_or(""),
            &Problems::none(),
        ),
        &roles,
        &Problems::none(),
    );
    inside.page(
        &i18n::t(l, "field.settings"),
        Some(&app),
        fields_content(&place),
        Some(panel),
    )
}

pub async fn change_field(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, name)): Path<(String, String, String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let mut given = FieldForm::read(&pairs);
    builder!(state, session, ws, app, table => inside, place);
    let found = match find_field(&place, &name) {
        Ok(found) => found,
        Err(answer) => return *answer,
    };
    given.target = link_target_name(&inside, found);
    given.scopes = overlap_scopes(place.table, &found.internal_name);
    given.calculated = found.settings.formula.is_some();
    choice_sources(&inside, place.table, &mut given);
    given.rollups = rollup_choices(&inside, place.table);
    let roles = crate::members::role_choices(&state, &inside).await;
    let l = inside.visitor.locale;
    let base = place.base();
    let again = |e: &Error| {
        let panel = field_panel(
            l,
            &inside.principal.csrf(),
            &base,
            &name,
            &given,
            &other_languages(&inside),
            inside.other_name_field(
                given.label_other.as_deref().unwrap_or(""),
                &Problems::of(e, &inside.visitor),
            ),
            &roles,
            &Problems::of(e, &inside.visitor),
        );
        page::form_again(
            e,
            &inside.visitor,
            &inside.principal,
            &i18n::t(l, "field.settings"),
            panel,
        )
    };
    let one = |field: no50kyear_core::FieldError| Error::not_valid(vec![field]);
    let change = if given.state == "active" {
        Change::RestoreField {
            table: table.clone(),
            field: name.clone(),
        }
    } else {
        let Some(ty) = FieldType::parse(&given.ty) else {
            return again(&one(no50kyear_core::FieldError::new(
                "type",
                "field.type_not_available",
            )));
        };
        let default = if ty == FieldType::MultiChoice {
            // The ticked options, in the one order a set of them has.
            let ids: Result<Vec<i32>, _> = given.defaults.iter().map(|id| id.parse()).collect();
            ids.map(|mut ids| {
                ids.sort_unstable();
                ids.dedup();
                (!ids.is_empty()).then(|| Value::from(ids))
            })
            .map_err(|_| ())
        } else {
            default_from_text(ty, &given.default, l, zone(&inside))
        };
        let Ok(default) = default else {
            return again(&one(no50kyear_core::FieldError::new(
                "default",
                "field.default_not_valid",
            )));
        };
        if given.options_bad {
            return again(&one(no50kyear_core::FieldError::new(
                "options",
                "field.options_json_not_valid",
            )));
        }
        let Ok(options) = given.option_inputs() else {
            return again(&one(no50kyear_core::FieldError::new(
                "options",
                "field.option_not_found",
            )));
        };
        Change::UpdateField {
            table: table.clone(),
            field: name.clone(),
            input: FieldInput {
                name: given.name.clone(),
                internal_name: given.internal_name.clone(),
                ty,
                required: given.required.is_some(),
                unique: given.unique.is_some(),
                indexed: given.indexed.is_some(),
                searchable: given.searchable.is_some(),
                default,
                options: ty.has_options().then_some(options),
                // The table a link leads to is fixed; what happens on deletion can change.
                link: (ty == FieldType::LinkOne).then(|| LinkInput {
                    on_delete: OnDelete::parse(&given.on_delete).unwrap_or(OnDelete::Restrict),
                    ..LinkInput::to("")
                }),
                roles: Some(engine::FieldRoles {
                    readable: given.read_roles.clone(),
                    writable: given.write_roles.clone(),
                }),
                // What the form shows changes; the rest stays as it is.
                settings: Some({
                    let mut settings = found.settings.clone();
                    if given.stop_calculating.is_some() {
                        // Not calculated any more: the column keeps the values it has.
                        settings.formula = None;
                    }
                    if ty == FieldType::Appointment {
                        settings.no_overlap = given.no_overlap.as_ref().map(|_| NoOverlap {
                            within: Some(given.no_overlap_within.clone()).filter(|w| !w.is_empty()),
                        });
                    }
                    if ty.is_dynamic_choice() {
                        settings.source = given.choice_source();
                    }
                    if given.rollup_shown {
                        settings.rollup = given.rollup();
                    }
                    settings
                }),
            },
        }
    };
    let done = engine::apply(
        &state.db,
        &inside.principal,
        inside.ws(),
        &change,
        given.confirm,
    )
    .await;
    let done = match done {
        // A field that goes to the trash or comes out of it keeps its names.
        Ok(done) if given.state.is_empty() => inside
            .save_other_name(
                &state,
                no50kyear_ddl::structure::Named::Field,
                found.id,
                given.label_other.as_deref(),
            )
            .await
            .map(|()| done),
        other => other,
    };
    match done {
        Ok(_) => page::go(&inside.visitor, &after(&base, &given.back)),
        // Values would be lost: the plan, and a button that sends the form once more.
        Err(e) if e.code == "structure.confirmation_needed" => {
            match engine::plan(&state.db, &inside.principal, inside.ws(), &change).await {
                Ok(plan) => ask(confirmation(
                    l,
                    &plan,
                    "patch",
                    &format!("{base}/fields/{name}"),
                    &pairs,
                    &[],
                )),
                Err(e) => respond(&e, &inside.visitor),
            }
        }
        Err(e) if Problems::belongs_in_form(&e) && given.state != "active" => again(&e),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// Puts a field into the trash, or with `?purge=1` drops a trashed one.
pub async fn remove_field(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, name)): Path<(String, String, String, String)>,
    Query(how): Query<Removal>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    if let Err(answer) = find_field(&place, &name) {
        return *answer;
    }
    let base = place.base();
    let purge = !how.purge.is_empty();
    let change = if purge {
        Change::PurgeField {
            table: table.clone(),
            field: name.clone(),
        }
    } else {
        Change::TrashField {
            table: table.clone(),
            field: name.clone(),
        }
    };
    let mut again = format!(
        "{base}/fields/{name}?confirm=1{}",
        if purge { "&purge=1" } else { "" }
    );
    if !how.back.is_empty() {
        again.push_str(&format!("&back={}", page::encode(&how.back)));
    }
    match apply(&state, &inside, &change, !how.confirm.is_empty(), &again).await {
        Ok(_) => page::go(&inside.visitor, &after(&base, &how.back)),
        Err(answer) => *answer,
    }
}

// ---------------------------------------------------------------- the structure log

fn when(inside: &Inside, at: chrono::DateTime<chrono::Utc>) -> String {
    format::instant(inside.visitor.locale, at, zone(inside))
}

fn statements(l: Locale, all: &[engine::Statement]) -> Markup {
    html! {
        ul.nx-statements {
            @for s in all {
                li data-class=(s.class.as_str()) {
                    code { (s.sql) }
                    @if s.later { " " span.nx-tag { (i18n::t(l, "structure.later")) } }
                    @if s.class != Class::Instant { " " span.nx-tag { (class_label(l, s.class.as_str())) } }
                }
            }
        }
    }
}

/// `/w/{ws}/structure`: the last structure changes and the follow-ups that are not done.
pub async fn log(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
) -> Response {
    let SessionTx {
        principal,
        visitor,
        mut tx,
    } = session;
    let read = async {
        let ws = id(&ws)?;
        let entries = engine::log(&mut tx, ws, 50).await?;
        let followups = followup::list(&mut tx, ws, 50).await?;
        Ok::<_, Error>((entries, followups))
    }
    .await;
    let session = SessionTx {
        principal,
        visitor,
        tx,
    };
    let (entries, followups) = match read {
        Ok(found) => found,
        Err(e) => return respond(&e, &session.visitor),
    };
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    if !inside.admin() {
        return inside.forbidden();
    }
    let l = inside.visitor.locale;
    let ws = inside.ws();
    let open: Vec<_> = followups.iter().filter(|f| f.state != "ready").collect();
    let content = html! {
        h1 { (i18n::t(l, "structure.log")) }
        @if !open.is_empty() {
            h2 { (i18n::t(l, "structure.followups")) }
            @for f in &open {
                div.nx-row data-followup=(f.id) data-state=(f.state) {
                    span.nx-tag {
                        @if f.state == "failed" { (i18n::t(l, "structure.followup_failed")) }
                        @else { (i18n::t(l, "structure.followup_pending")) }
                    }
                    code { (f.statement) }
                    @if let Some(error) = &f.error { span.nx-field-error { (error) } }
                }
            }
            @if open.iter().any(|f| f.state == "failed") {
                form.nx-form method="post" action={ "/w/" (ws) "/structure/followups" } hx-post={ "/w/" (ws) "/structure/followups" } {
                    input type="hidden" name=(crate::session::CSRF_FIELD) value=(inside.principal.csrf());
                    p { (i18n::t(l, "structure.retry_hint")) }
                    button type="submit" { (i18n::t(l, "structure.retry")) }
                }
            }
        }
        h2 { (i18n::t(l, "structure.changes")) }
        @if entries.is_empty() {
            p.nx-empty { (i18n::t(l, "structure.no_changes")) }
        }
        @for e in &entries {
            div.nx-row data-change=(e.id) {
                a.nx-row-name href={ "/w/" (ws) "/structure/" (e.id) } { (when(&inside, e.applied_at)) }
                span { (e.actor.as_deref().unwrap_or("–")) }
                span.nx-tag { (class_label(l, &e.class)) }
                span.nx-note {
                    (i18n::t_with(l, "structure.statement_count", &[("count", format::integer(l, e.statements.len() as i64))]))
                }
            }
        }
    };
    inside.page(&i18n::t(l, "structure.log"), None, content, None)
}

/// `/w/{ws}/structure/{migration}`: one structure change with its statements.
pub async fn log_entry(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, change)): Path<(String, String)>,
) -> Response {
    let SessionTx {
        principal,
        visitor,
        mut tx,
    } = session;
    let read = async {
        let (ws, change) = (id(&ws)?, id(&change)?);
        engine::log_entry(&mut tx, ws, change).await
    }
    .await;
    let session = SessionTx {
        principal,
        visitor,
        tx,
    };
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    if !inside.admin() {
        return inside.forbidden();
    }
    let entry = match read {
        Ok(entry) => entry,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let l = inside.visitor.locale;
    let content = html! {
        h1 { (i18n::t(l, "structure.change")) " " (entry.id) }
        p.nx-note {
            (when(&inside, entry.applied_at)) " · " (entry.actor.as_deref().unwrap_or("–")) " · " (class_label(l, &entry.class))
        }
        (statements(l, &entry.statements))
        p { a href={ "/w/" (inside.ws()) "/structure" } { (i18n::t(l, "structure.log")) } }
    };
    inside.page(&i18n::t(l, "structure.change"), None, content, None)
}

/// Puts the failed follow-ups back in line.
pub async fn retry_followups(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
) -> Response {
    let SessionTx {
        principal,
        visitor,
        tx,
    } = session;
    drop(tx);
    let done = match id(&ws) {
        Ok(ws) => followup::retry_failed(&state.db, &principal, ws)
            .await
            .map(|_| ws),
        Err(e) => Err(e),
    };
    match done {
        Ok(ws) => page::go(&visitor, &format!("/w/{ws}/structure")),
        Err(e) => respond(&e, &visitor),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_default_is_read_in_the_visitors_language_and_shown_back_the_same_way() {
        let berlin: Tz = "Europe/Berlin".parse().unwrap();
        for (ty, locale, typed, canonical, shown) in [
            (FieldType::Text, Locale::De, " neu ", json!("neu"), "neu"),
            (
                FieldType::Number,
                Locale::De,
                "1.234,50",
                json!("1234.50"),
                "1.234,50",
            ),
            (
                FieldType::Number,
                Locale::En,
                "1,234.50",
                json!("1234.50"),
                "1,234.50",
            ),
            (FieldType::Bool, Locale::De, "true", json!(true), "true"),
            (
                FieldType::Date,
                Locale::De,
                "3.2.2026",
                json!("2026-02-03"),
                "03.02.2026",
            ),
            (
                FieldType::Date,
                Locale::En,
                "2026-02-03",
                json!("2026-02-03"),
                "2026-02-03",
            ),
            (
                FieldType::Time,
                Locale::De,
                "9:05",
                json!("09:05:00"),
                "09:05",
            ),
            // Typed in the visitor's time zone, stored as an instant.
            (
                FieldType::Datetime,
                Locale::De,
                "3.2.2026 9:05",
                json!("2026-02-03T08:05:00Z"),
                "03.02.2026 09:05",
            ),
        ] {
            let read = default_from_text(ty, typed, locale, berlin).unwrap();
            assert_eq!(read, Some(canonical.clone()), "{typed}");
            assert_eq!(
                default_to_text(ty, Some(&canonical), locale, berlin),
                shown,
                "{typed}"
            );
        }
        assert_eq!(
            default_from_text(FieldType::Number, "  ", Locale::De, berlin),
            Ok(None)
        );
        for (ty, typed) in [
            (FieldType::Number, "abc"),
            (FieldType::Bool, "ja"),
            (FieldType::Date, "31.2.2026"),
            (FieldType::Time, "25:00"),
            (FieldType::Datetime, "3.2.2026"),
            (FieldType::Choice, "x"),
        ] {
            assert_eq!(
                default_from_text(ty, typed, Locale::De, berlin),
                Err(()),
                "{typed}"
            );
        }
        assert_eq!(
            default_to_text(FieldType::Number, None, Locale::De, berlin),
            ""
        );
    }
}
