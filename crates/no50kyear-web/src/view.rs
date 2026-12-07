// SPDX-License-Identifier: MIT OR Apache-2.0

//! The table view (ADR 7: `…/t/{table}/v/{view}`): a grid of records with
//! keyset paging, sorting by one column, one simple filter, and cell
//! editing through the batch endpoint (ADR 4 §2).
//!
//! The grid script (`assets/js/grid.js`) holds no data. It sends the text a
//! person typed for a cell together with the revision of its row; the
//! answer is the current state of every row of the batch as `<tr>`, with
//! the cells that were refused marked.

use crate::admin::id;
use crate::error::{message, respond};
use crate::page;
use crate::session::{AppState, SessionTx};
use crate::table::{Place, place, zone};
use crate::workspace::Inside;
use axum::Json;
use axum::extract::{Path, Query, RawQuery, State};
use axum::http::header::{CACHE_CONTROL, LOCATION};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use maud::{Markup, html};
use no50kyear_core::catalog::{
    Action, Aggregate, Field, FieldType, FormDef, FormItem, Table, View, ViewDef,
};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n::{self, Locale};
use no50kyear_core::value::{CHOICE_SEPARATOR, OptionName, Person, Reading, Value, phone_digits};
use no50kyear_query::{Filter, GroupRow, Test};
use no50kyear_records::links::LINKS_MAX;
use no50kyear_records::{PageRequest, Record, Records, groupable, sortable};
use serde::Deserialize;
use sqlx::{Acquire, Postgres, Transaction};
use std::collections::HashMap;

/// Records per page of the grid.
const PAGE: u32 = 50;
/// Most cells one batch may change (ADR 4 §2): a paste of a thousand cells
/// is one transaction of at most a thousand updates.
const BATCH_CELLS_MAX: usize = 1000;

#[derive(Deserialize, Default, Clone)]
pub struct ViewQuery {
    /// Internal name of the sort field, `-` in front for descending.
    #[serde(default)]
    sort: Option<String>,
    /// The filter: an expression of the AST v1 as JSON, base64url (ADR 7 §4).
    #[serde(default)]
    filter: Option<String>,
    #[serde(default)]
    after: Option<String>,
    /// Internal names of the fields to group by, with commas between them.
    #[serde(default)]
    group: Option<String>,
    /// Rows of one group only: the values of the group fields as a JSON
    /// array, base64url.
    #[serde(default, rename = "in")]
    within: Option<String>,
    /// With `in`: the group closed again, its head alone.
    #[serde(default)]
    fold: Option<String>,
    /// Opens the settings of the view in the panel.
    #[serde(default)]
    settings: Option<String>,
    /// What is searched for: the records that have these words (ADR 7 §4).
    #[serde(default)]
    q: Option<String>,
    /// A calendar: a day of the month or week it shows (`YYYY-MM-DD`).
    #[serde(default)]
    at: Option<String>,
    /// A calendar: `week`, else a month. A Gantt chart: `day` or `month`,
    /// else weeks.
    #[serde(default)]
    span: Option<String>,
}

pub(crate) fn bad_request() -> Error {
    Error::new(ErrorKind::BadRequest, "request.not_valid")
}

impl ViewQuery {
    /// The order: what the address says, else what the view has saved.
    /// (field, descending), first key first. An address that names an
    /// empty order means none.
    fn keys(&self, def: &ViewDef) -> Vec<(String, bool)> {
        match self.sort.as_deref() {
            Some(sort) => sort
                .split(',')
                .map(str::trim)
                .filter(|key| !key.is_empty())
                .map(|key| match key.strip_prefix('-') {
                    Some(name) => (name.to_string(), true),
                    None => (key.to_string(), false),
                })
                .collect(),
            None => def
                .sort
                .iter()
                .map(|key| (key.field.clone(), key.desc))
                .collect(),
        }
    }

    /// The fields the records are grouped by: the address, else the view.
    fn groups(&self, def: &ViewDef) -> Vec<String> {
        match self.group.as_deref() {
            Some(group) => group
                .split(',')
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(String::from)
                .collect(),
            None => def.group.clone(),
        }
    }

    /// The condition: the address, else the view. An address with an
    /// empty filter means none.
    fn condition(&self, def: &ViewDef) -> Result<Option<serde_json::Value>, Error> {
        match self.filter.as_deref() {
            Some(_) => self.expr(),
            None => Ok(def.filter.clone()),
        }
    }

    /// The filter as the expression it carries. A stored definition wraps
    /// it as `{"v": 1, "expr": …}`; both forms are read.
    fn expr(&self) -> Result<Option<serde_json::Value>, Error> {
        let Some(encoded) = self.filter.as_deref().filter(|f| !f.is_empty()) else {
            return Ok(None);
        };
        let bytes = URL_SAFE_NO_PAD.decode(encoded).map_err(|_| bad_request())?;
        let json: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| bad_request())?;
        Ok(Some(match json.get("expr") {
            Some(expr) if json.get("v").is_some() => expr.clone(),
            _ => json,
        }))
    }

    fn request(&self, def: &ViewDef) -> Result<PageRequest, Error> {
        let mut keys = self.keys(def).into_iter();
        let first = keys.next();
        Ok(PageRequest {
            descending: first.as_ref().is_some_and(|(_, descending)| *descending),
            sort: first.map(|(name, _)| name),
            then: keys.collect(),
            filter: self.condition(def)?,
            after: self.after.clone().filter(|a| !a.is_empty()),
            limit: PAGE,
        })
    }

    /// The query string for this view with another sort, filter or cursor;
    /// the groups stay. `Some("")` says "none" where the view has saved one.
    fn to(&self, sort: Option<&str>, filter: Option<&str>, after: Option<&str>) -> String {
        let mut parts = Vec::new();
        for (name, value, keep_empty) in [
            ("sort", sort, true),
            ("filter", filter, true),
            ("group", self.group.as_deref(), true),
            ("after", after, false),
            // Where a calendar stands: a date and a word, no escaping.
            ("at", self.at.as_deref(), false),
            ("span", self.span.as_deref(), false),
        ] {
            if let Some(value) = value.filter(|v| keep_empty || !v.is_empty()) {
                // Internal names, base64url and cursors need no escaping.
                parts.push(format!("{name}={value}"));
            }
        }
        // The search stays while the records are sorted, filtered and paged.
        if let Some(q) = self.q.as_deref().filter(|q| !q.trim().is_empty()) {
            parts.push(format!("q={}", page::encode(q).replace('/', "%2F")));
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!("?{}", parts.join("&"))
        }
    }
}

/// How many characters of rich text a cell, a card or an entry shows.
const RICH_SHOWN: usize = 200;

/// The control of a rich text in the record form: the HTML in a text area
/// that is sent with the form, and — once `assets/js/rich.js` has taken it
/// over — an editor beside it that writes into it. Without the script the
/// text area is the control; the server cleans whatever comes.
fn rich_editor(
    l: Locale,
    label: &str,
    name: &str,
    value: &str,
    required: bool,
    problems: &page::Problems,
) -> Markup {
    let problem = problems.field(name);
    let tools = [
        ("bold", "B", i18n::t(l, "rich.bold")),
        ("italic", "I", i18n::t(l, "rich.italic")),
        ("underline", "U", i18n::t(l, "rich.underline")),
        ("strikeThrough", "S", i18n::t(l, "rich.strike")),
        ("h2", "H2", i18n::t(l, "rich.heading")),
        ("h3", "H3", i18n::t(l, "rich.subheading")),
        ("p", "¶", i18n::t(l, "rich.paragraph")),
        ("insertUnorderedList", "•", i18n::t(l, "rich.bullets")),
        ("insertOrderedList", "1.", i18n::t(l, "rich.numbers")),
        ("blockquote", "❝", i18n::t(l, "rich.quote")),
        ("removeFormat", "⌫", i18n::t(l, "rich.plain")),
    ];
    html! {
        div.nx-field.nx-rich-field {
            span.nx-field-label { (label) }
            div.nx-rich data-for=(name) hidden {
                div.nx-rich-tools role="toolbar" aria-label=(i18n::t(l, "rich.tools")) {
                    @for (command, sign, text) in &tools {
                        button type="button" data-cmd=(command) title=(text) aria-label=(text) { (sign) }
                    }
                    input.nx-rich-url type="url" placeholder="https://…" aria-label=(i18n::t(l, "rich.address"));
                    button type="button" data-cmd="createLink" { (i18n::t(l, "rich.link")) }
                }
                // What is in it was cleaned when it was saved and is cleaned again here.
                div.nx-rich-area contenteditable="true" role="textbox" aria-multiline="true" aria-label=(label) {
                    (maud::PreEscaped(no50kyear_core::rich::clean(value)))
                }
            }
            textarea.nx-rich-source name=(name) rows="5" required[required] aria-label=(label)
              aria-invalid=[problem.map(|_| "true")] { (value) }
            @if let Some(problem) = problem {
                span.nx-field-error role="alert" { (problem) }
            }
        }
    }
}

/// The names of the two coordinate inputs of a location control, beside
/// the address, which has the name of the field.
fn coordinate_controls(name: &str) -> [String; 2] {
    [format!("{name}.lat"), format!("{name}.lon")]
}

/// The name of the input for the end of an appointment, beside the start,
/// which has the name of the field.
fn end_control(name: &str) -> String {
    format!("{name}.end")
}

/// The control of an appointment in the record form (plan 5.1): its start
/// and its end, each a date with time in the visitor's time zone.
fn appointment_control(
    l: Locale,
    label: &str,
    name: &str,
    parts: &[String; 2],
    required: bool,
    problems: &page::Problems,
) -> Markup {
    let problem = problems.field(name);
    html! {
        fieldset.nx-field.nx-appointment aria-required=[required.then_some("true")]
          aria-invalid=[problem.map(|_| "true")] {
            legend.nx-field-label { (label) }
            label {
                span { (i18n::t(l, "appointment.start")) }
                input type="datetime-local" name=(name) value=(parts[0]);
            }
            label {
                span { (i18n::t(l, "appointment.end")) }
                input type="datetime-local" name=(end_control(name)) value=(parts[1]);
            }
            @if let Some(problem) = problem {
                span.nx-field-error role="alert" { (problem) }
            }
        }
    }
}

/// The control of a location in the record form (plan 3.5): one line of
/// address and the two coordinates, checked by the server. With a tile
/// source a map beside them sets the point by a click
/// (`assets/js/location.js` loads Leaflet only then).
fn location_control(
    l: Locale,
    label: &str,
    name: &str,
    parts: &[String; 3],
    required: bool,
    problems: &page::Problems,
    map: Option<&no50kyear_core::config::Map>,
) -> Markup {
    let problem = problems.field(name);
    let [lat, lon] = coordinate_controls(name);
    html! {
        fieldset.nx-field.nx-location aria-required=[required.then_some("true")]
          aria-invalid=[problem.map(|_| "true")] {
            legend.nx-field-label { (label) }
            label.nx-location-address {
                span { (i18n::t(l, "location.address")) }
                input type="text" name=(name) value=(parts[0]) autocomplete="off";
            }
            div.nx-location-point {
                label {
                    span { (i18n::t(l, "location.lat")) }
                    input.nx-lat type="text" inputmode="decimal" name=(lat) value=(parts[1]) size="12";
                }
                label {
                    span { (i18n::t(l, "location.lon")) }
                    input.nx-lon type="text" inputmode="decimal" name=(lon) value=(parts[2]) size="12";
                }
            }
            @if let Some(map) = map {
                div.nx-map data-tiles=(map.tiles) data-attribution=(map.attribution)
                  data-leaflet-js=(crate::assets::url("vendor/leaflet.js"))
                  data-leaflet-css=(crate::assets::url("vendor/leaflet.css"))
                  role="application" aria-label=(i18n::t(l, "location.map")) {}
                span.nx-note { (i18n::t(l, "location.map_hint")) }
            }
            @if let Some(problem) = problem {
                span.nx-field-error role="alert" { (problem) }
            }
        }
    }
}

/// What every handler of a view starts from.
struct Grid<'a> {
    place: Place<'a>,
    view: &'a View,
    records: Records<'a>,
    /// The definition of the view as it is saved.
    def: ViewDef,
    /// The columns: the fields of the view the caller may read.
    columns: Vec<&'a Field>,
    /// The view's calculated columns (release 1.3), after the fields.
    formulas: Option<no50kyear_records::views::ViewFormulas>,
    /// The options of the choice fields, by field, as this visitor reads them.
    options: HashMap<i64, Vec<OptionName>>,
    /// The members of the workspace, if a field names users.
    people: Vec<Person>,
    /// What the linked records of the link fields are called, by field:
    /// those of the records about to be shown (`name_links`).
    links: HashMap<i64, Vec<(i64, String)>>,
    /// For the form of a record (`prepare_form`): the records each link
    /// field offers, as (value of the control, label), by field …
    choices: HashMap<i64, Vec<(String, String)>>,
    /// … and the records of each list of links of the record, by field.
    lists: HashMap<i64, Vec<(i64, String)>>,
    /// The documents the file fields of the records about to be shown
    /// hold (`name_links`), and their names in the form `Reading` takes.
    files: Vec<no50kyear_records::files::FileShown>,
    file_names: Vec<(i64, String)>,
    /// The colours of conditional formatting of the records about to be
    /// shown (`name_links`): record id → (field or none for the row, colour).
    colors: HashMap<i64, Vec<(Option<String>, String)>>,
}

impl<'a> Grid<'a> {
    async fn open(
        inside: &'a Inside,
        tx: &mut Transaction<'static, Postgres>,
        app: &str,
        table: &str,
        view: &str,
    ) -> Result<Grid<'a>, Box<Response>> {
        let place = place(inside, app, table, false)?;
        let fail = |e: &Error| Box::new(respond(e, &inside.visitor));
        let view = inside
            .catalog
            .view(place.table.id, view)
            .ok_or_else(|| fail(&Error::new(ErrorKind::NotFound, "view.not_found")))?;
        let records = Records::open(tx, &inside.catalog, table)
            .await
            .map_err(|e| fail(&e))?;
        // A view names its columns; one that names none shows every field.
        let def = view.definition();
        let readable = records.readable();
        let columns = if def.columns.is_empty() {
            readable
        } else {
            def.columns
                .iter()
                .filter_map(|c| {
                    readable
                        .iter()
                        .copied()
                        .find(|f| f.internal_name == c.field)
                })
                .collect()
        };
        let all = records.readable();
        let locale = inside.visitor.locale.into();
        let options = all
            .iter()
            .filter(|f| f.ty.has_options())
            .map(|f| (f.id, records.options(f, locale)))
            .collect();
        let people = if all.iter().any(|f| f.ty == FieldType::User) {
            records.people(tx).await.map_err(|e| fail(&e))?
        } else {
            Vec::new()
        };
        let formulas = if def.computed.is_empty() {
            None
        } else {
            Some(
                records
                    .view_formulas(tx, &def.computed)
                    .await
                    .map_err(|e| fail(&e))?,
            )
        };
        Ok(Grid {
            place,
            view,
            records,
            def,
            columns,
            formulas,
            options,
            people,
            links: HashMap::new(),
            choices: HashMap::new(),
            lists: HashMap::new(),
            files: Vec::new(),
            file_names: Vec::new(),
            colors: HashMap::new(),
        })
    }

    fn inside(&self) -> &'a Inside {
        self.place.inside
    }

    /// How many columns a row has: the tools, the fields, the calculated ones.
    fn width(&self) -> usize {
        self.columns.len() + 1 + self.formulas.as_ref().map_or(0, |f| f.len())
    }

    fn l(&self) -> Locale {
        self.inside().visitor.locale
    }

    fn address(&self) -> String {
        format!("{}/v/{}", self.place.base(), self.view.internal_name)
    }

    fn may_edit(&self, field: &Field) -> bool {
        self.records.may(Action::Edit) && self.records.may_write(field)
    }

    fn options(&self, field: &Field) -> &[OptionName] {
        self.options.get(&field.id).map_or(&[], Vec::as_slice)
    }

    /// What it takes to read and show a value of this field.
    fn reading(&self, field: &Field) -> Reading<'_> {
        Reading {
            locale: self.l(),
            zone: zone(self.inside()),
            options: self.options(field),
            people: &self.people,
            links: self.links.get(&field.id).map_or(&[], Vec::as_slice),
            files: &self.file_names,
        }
    }

    /// Looks up what the records linked from these records are called, so
    /// that `display` and `text` can name them. A linked record the visitor
    /// may not see keeps its number.
    async fn name_links(
        &mut self,
        tx: &mut sqlx::PgConnection,
        records: &[&Record],
    ) -> Result<(), Error> {
        let (l, zone) = (self.l(), zone(self.inside()));
        // Conditional formatting: which rule holds for which of them.
        if !self.def.formats.is_empty() {
            let ids: Vec<i64> = records.iter().map(|r| r.id).collect();
            let found = self
                .records
                .highlighted(tx, &self.def.formats, &ids)
                .await?;
            for (rule, holds) in self.def.formats.iter().zip(found) {
                for id in holds {
                    self.colors
                        .entry(id)
                        .or_default()
                        .push((rule.field.clone(), rule.color.clone()));
                }
            }
        }
        // The documents of the file fields, which are named like links are.
        let mut documents: Vec<i64> = self
            .records
            .readable()
            .iter()
            .filter(|f| f.ty.holds_documents())
            .flat_map(|f| records.iter().map(move |r| r.value(f.id)))
            .flat_map(|value| match value {
                Value::File(id) => vec![*id],
                Value::Files(ids) => ids.clone(),
                _ => Vec::new(),
            })
            .filter(|id| self.files.iter().all(|known| known.id != *id))
            .collect();
        documents.sort_unstable();
        documents.dedup();
        for shown in self.records.files(tx, &documents).await? {
            self.file_names.push((shown.id, shown.name.clone()));
            self.files.push(shown);
        }
        for field in self.records.readable() {
            if !field.ty.is_dynamic_choice() {
                continue;
            }
            let known = self.links.entry(field.id).or_default();
            let mut ids: Vec<i64> = records
                .iter()
                .flat_map(|r| match r.value(field.id) {
                    Value::Link(id) => vec![*id],
                    Value::Records(ids) => ids.clone(),
                    _ => Vec::new(),
                })
                .filter(|id| known.iter().all(|(k, _)| k != id))
                .collect();
            ids.sort_unstable();
            ids.dedup();
            if let Some(target) = self.records.source_table(field) {
                let names = target.names(tx, &ids, l, zone).await?;
                self.links.entry(field.id).or_default().extend(names);
            }
        }
        for field in self.records.readable() {
            if field.ty != FieldType::LinkOne {
                continue;
            }
            let known = self.links.entry(field.id).or_default();
            let mut ids: Vec<i64> = records
                .iter()
                .filter_map(|r| match r.value(field.id) {
                    Value::Link(id) => Some(*id),
                    _ => None,
                })
                .filter(|id| known.iter().all(|(k, _)| k != id))
                .collect();
            ids.sort_unstable();
            ids.dedup();
            if let Some(target) = self.records.linked_table(field) {
                let names = target.names(tx, &ids, l, zone).await?;
                self.links.entry(field.id).or_default().extend(names);
            }
        }
        Ok(())
    }

    /// Looks up what the records are called that values of a link or of a
    /// choice from a table name (in the history, where no record holds them).
    async fn name_values(
        &mut self,
        tx: &mut sqlx::PgConnection,
        values: &[(&Field, &Value)],
    ) -> Result<(), Error> {
        let (l, zone) = (self.l(), zone(self.inside()));
        let fields: Vec<&Field> = self.records.readable();
        for field in fields {
            let target = if field.ty == FieldType::LinkOne {
                self.records.linked_table(field)
            } else {
                self.records.source_table(field)
            };
            let Some(target) = target else { continue };
            let mut ids: Vec<i64> = values
                .iter()
                .filter(|(f, _)| f.id == field.id)
                .flat_map(|(_, v)| match v {
                    Value::Link(id) => vec![*id],
                    Value::Records(ids) => ids.clone(),
                    _ => Vec::new(),
                })
                .collect();
            ids.sort_unstable();
            ids.dedup();
            let names = target.names(tx, &ids, l, zone).await?;
            self.links.entry(field.id).or_default().extend(names);
        }
        Ok(())
    }

    /// Looks up what the linked records are called that groups are made of.
    async fn name_group_links(
        &mut self,
        tx: &mut sqlx::PgConnection,
        fields: &[&Field],
        groups: &[GroupRow],
    ) -> Result<(), Error> {
        let (l, zone) = (self.l(), zone(self.inside()));
        for (at, field) in fields.iter().enumerate() {
            if field.ty != FieldType::LinkOne {
                continue;
            }
            let mut ids: Vec<i64> = groups
                .iter()
                .filter_map(|g| match g.keys.get(at) {
                    Some(Value::Link(id)) => Some(*id),
                    _ => None,
                })
                .collect();
            ids.sort_unstable();
            ids.dedup();
            if let Some(target) = self.records.linked_table(field) {
                let names = target.names(tx, &ids, l, zone).await?;
                self.links.entry(field.id).or_default().extend(names);
            }
        }
        Ok(())
    }

    /// The records a link field offers, as (value of the control, label):
    /// those whose label contains `q`, and the one the field holds.
    async fn link_choices(
        &self,
        tx: &mut sqlx::PgConnection,
        field: &Field,
        held: &[i64],
        q: &str,
    ) -> Result<Vec<(String, String)>, Error> {
        let (l, zone) = (self.l(), zone(self.inside()));
        let Some(target) = self.records.linked_table(field) else {
            return Ok(Vec::new());
        };
        let mut found = target.choose(tx, q, false, LINKS_MAX, l, zone).await?;
        let missing: Vec<i64> = held
            .iter()
            .copied()
            .filter(|id| found.iter().all(|(f, _)| f != id))
            .collect();
        found.extend(target.names(tx, &missing, l, zone).await?);
        // One the visitor does not see stays what it is.
        found.extend(
            held.iter()
                .filter(|id| found.iter().all(|(f, _)| f != *id))
                .map(|id| (*id, String::new()))
                .collect::<Vec<_>>(),
        );
        Ok(found
            .into_iter()
            .map(|(id, label)| {
                let value = format!("#{id}");
                let label = if label.is_empty() {
                    value.clone()
                } else {
                    label
                };
                (value, label)
            })
            .collect())
    }

    /// What the form of a record needs beyond the record: the names of the
    /// records it links to, what its link fields offer, and its lists of links.
    async fn prepare_form(
        &mut self,
        tx: &mut sqlx::PgConnection,
        record: Option<&Record>,
    ) -> Result<(), Error> {
        let (l, zone) = (self.l(), zone(self.inside()));
        if let Some(record) = record {
            self.name_links(tx, &[record]).await?;
        }
        for field in self.records.readable() {
            if field.ty == FieldType::LinkOne {
                let held: Vec<i64> = match record.map(|r| r.value(field.id)) {
                    Some(Value::Link(id)) => vec![*id],
                    _ => Vec::new(),
                };
                let choices = self.link_choices(tx, field, &held, "").await?;
                self.choices.insert(field.id, choices);
            }
        }
        // A choice from a table offers what its source offers for this
        // record, and keeps what the record holds.
        for field in self.records.readable() {
            if !field.ty.is_dynamic_choice() {
                continue;
            }
            let here = |name: &str| -> Value {
                match (record, self.records.table().field(name)) {
                    (Some(r), Some(f)) => r.value(f.id).clone(),
                    _ => Value::Null,
                }
            };
            let mut offered = self
                .records
                .offered_records(tx, field, &here, l, zone)
                .await?;
            let held: Vec<(i64, String)> = self
                .links
                .get(&field.id)
                .map(|known| {
                    let ids: Vec<i64> = match record.map(|r| r.value(field.id)) {
                        Some(Value::Link(id)) => vec![*id],
                        Some(Value::Records(ids)) => ids.clone(),
                        _ => Vec::new(),
                    };
                    known
                        .iter()
                        .filter(|(id, _)| ids.contains(id))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            for (id, label) in held {
                if offered.iter().all(|(o, _)| *o != id) {
                    offered.push((id, label));
                }
            }
            let choices = offered
                .into_iter()
                .map(|(id, label)| {
                    let label = if label.is_empty() {
                        format!("#{id}")
                    } else {
                        label
                    };
                    (format!("#{id}"), label)
                })
                .collect();
            self.choices.insert(field.id, choices);
        }
        for field in self.records.link_lists() {
            let linked = match record {
                Some(record) => {
                    self.records
                        .linked(tx, field, record.id, LINKS_MAX, l, zone)
                        .await?
                }
                None => Vec::new(),
            };
            if self.records.is_set(field) {
                let held: Vec<i64> = linked.iter().map(|(id, _)| *id).collect();
                let choices = self.link_choices(tx, field, &held, "").await?;
                self.choices.insert(field.id, choices);
            }
            self.lists.insert(field.id, linked);
        }
        Ok(())
    }

    /// What was typed for a field, as a value of it. A link typed by the
    /// label of a record is looked up among the records the visitor sees.
    async fn read_typed(
        &self,
        tx: &mut sqlx::PgConnection,
        field: &Field,
        typed: &str,
    ) -> Result<Value, no50kyear_core::value::Refusal> {
        let text = typed.trim();
        if !(field.ty == FieldType::LinkOne || field.ty.is_dynamic_choice())
            || text.is_empty()
            || text
                .split(CHOICE_SEPARATOR)
                .all(|t| t.trim().starts_with('#'))
        {
            return self.read(field, typed);
        }
        let target = if field.ty.is_dynamic_choice() {
            self.records.source_table(field)
        } else {
            self.records.linked_table(field)
        };
        let Some(target) = target else {
            return Err(no50kyear_core::value::refusal("field.link_missing"));
        };
        // Each label by itself; a single one as typed.
        let parts: Vec<&str> = if field.ty == FieldType::DynamicMultiChoice {
            text.split(CHOICE_SEPARATOR).map(str::trim).collect()
        } else {
            vec![text]
        };
        let mut named = Vec::new();
        for part in parts
            .into_iter()
            .filter(|p| !p.is_empty() && !p.starts_with('#'))
        {
            named.extend(
                target
                    .choose(tx, part, true, 2, self.l(), zone(self.inside()))
                    .await
                    .map_err(|_| no50kyear_core::value::refusal("field.link_missing"))?,
            );
        }
        let with = Reading {
            links: &named,
            ..self.reading(field)
        };
        Value::read(field.ty, text, &with)
    }

    /// Where a record of a table of this workspace is shown.
    fn record_address(&self, table: &Table, id: i64) -> Option<String> {
        let inside = self.inside();
        let app = inside
            .catalog
            .apps()
            .iter()
            .find(|a| a.id == table.app_id)?;
        Some(format!(
            "/w/{}/a/{}/t/{}/r/{id}",
            inside.ws(),
            app.internal_name,
            table.internal_name
        ))
    }

    /// The table a link field leads to, if the visitor may read it.
    fn linked_table(&self, field: &Field) -> Option<&'a Table> {
        self.records.linked_table(field).map(|t| t.table())
    }

    /// The value as its text: what the visitor would type for it.
    fn text(&self, field: &Field, value: &Value) -> String {
        // Rich text reads as its words; its form control gets the HTML (`control_value`).
        if let (FieldType::RichText, Value::Text(html)) = (field.ty, value) {
            return no50kyear_core::rich::plain(html);
        }
        value.show_as(field.ty, &self.reading(field))
    }

    /// What was typed for a field, as a value of it.
    fn read(&self, field: &Field, typed: &str) -> Result<Value, no50kyear_core::value::Refusal> {
        Value::read(field.ty, typed, &self.reading(field))
    }

    /// The options of a choice field that can be chosen for a record that
    /// holds `value`: those on offer, and the archived ones it holds.
    fn choosable(&self, field: &Field, value: &Value) -> Vec<&OptionName> {
        let held: &[i32] = match value {
            Value::Choice(id) => std::slice::from_ref(id),
            Value::Choices(ids) => ids,
            _ => &[],
        };
        self.options(field)
            .iter()
            .filter(|o| !o.archived || held.contains(&o.id))
            .collect()
    }

    /// (value of the control, name) of the members a user field can name,
    /// with the user it holds if that one is no member any more.
    fn nameable(&self, value: &Value) -> Vec<(String, String)> {
        let mut all = vec![(String::new(), String::new())];
        all.extend(
            self.people
                .iter()
                .map(|p| (p.id.to_string(), p.name.clone())),
        );
        if let Value::User(id) = value
            && self.people.iter().all(|p| p.id != *id)
        {
            all.push((id.to_string(), i18n::t(self.l(), "field.former_member")));
        }
        all
    }

    /// A value as a reader sees it: options as coloured labels, addresses
    /// as links, a user by name.
    fn display(&self, field: &Field, value: &Value) -> Markup {
        let option = |id: &i32| {
            let known = self
                .inside()
                .catalog
                .choice_options(field.id)
                .iter()
                .find(|o| o.id == *id);
            let label = Value::Choice(*id).show(&self.reading(field));
            html! {
                span.nx-option data-color=[known.and_then(|o| o.color.as_deref())]
                  data-archived[known.is_some_and(|o| o.archived)] {
                    @if let Some(icon) = known.and_then(|o| o.icon.as_deref()) {
                        span.nx-option-icon aria-hidden="true" { (icon) } " "
                    }
                    (label)
                }
            }
        };
        match (field.ty, value) {
            // Its words, the first of them: the record form shows it whole.
            (FieldType::RichText, Value::Text(html)) => {
                let text = no50kyear_core::rich::plain(html).replace('\n', " ");
                let short: String = text.chars().take(RICH_SHOWN).collect();
                let more = text.chars().count() > RICH_SHOWN;
                html! { (short) @if more { "…" } }
            }
            (_, Value::Choice(id)) => option(id),
            (_, Value::Choices(ids)) => {
                // In the order of the options.
                let ordered: Vec<i32> = self
                    .options(field)
                    .iter()
                    .map(|o| o.id)
                    .filter(|id| ids.contains(id))
                    .chain(
                        ids.iter()
                            .copied()
                            .filter(|id| self.options(field).iter().all(|o| o.id != *id)),
                    )
                    .collect();
                // The sign between them is there for whoever copies the cell; it is not shown.
                html! {
                    @for (at, id) in ordered.iter().enumerate() {
                        @if at > 0 { span.nx-sep { (separator()) } }
                        (option(id))
                    }
                }
            }
            (_, Value::Records(ids)) => html! {
                @for (at, id) in ids.iter().enumerate() {
                    @if at > 0 { span.nx-sep { (separator()) } }
                    (self.display(field, &Value::Link(*id)))
                }
            },
            // To the record it links to, by its label.
            (_, Value::Link(id)) => {
                let label = self.text(field, value);
                let table = if field.ty.is_dynamic_choice() {
                    self.records.source_table(field).map(|t| t.table())
                } else {
                    self.linked_table(field)
                };
                match table.and_then(|t| self.record_address(t, *id)) {
                    Some(address) => html! { a.nx-link href=(address) { (label) } },
                    None => html! { (label) },
                }
            }
            // The picture itself; one that is gone is its number.
            (FieldType::Signature, Value::File(id)) => {
                match self.files.iter().find(|f| f.id == *id) {
                    Some(file) => html! {
                        img.nx-signature-img src=(crate::files::address(self.inside().ws(), file.id, &file.name))
                          alt=(field.name) loading="lazy";
                    },
                    None => html! { (self.text(field, value)) },
                }
            }
            // To the file itself, by its name; one that is gone is its number.
            (_, Value::File(id)) => match self.files.iter().find(|f| f.id == *id) {
                Some(file) => html! {
                    @let address = crate::files::address(self.inside().ws(), file.id, &file.name);
                    a.nx-file href=(address) data-doc=(file.id) data-type=(file.content_type)
                      target="_blank" rel="noopener" {
                        // The picture says nothing the name does not: no text of its own.
                        @if file.thumbnail {
                            img.nx-thumb src={ (address) "?thumb=1" } alt="" loading="lazy";
                        }
                        (file.name)
                    }
                },
                None => html! { (self.text(field, value)) },
            },
            (_, Value::Files(ids)) => html! {
                @for (at, id) in ids.iter().enumerate() {
                    @if at > 0 { span.nx-sep { (separator()) } }
                    (self.display(field, &Value::File(*id)))
                }
            },
            (FieldType::Email, Value::Text(address)) => {
                html! { a href={ "mailto:" (address) } { (address) } }
            }
            (FieldType::Phone, Value::Text(number)) => {
                html! { a href={ "tel:" (phone_digits(number)) } { (number) } }
            }
            (FieldType::Url, Value::Text(address)) => {
                html! { a href=(address) target="_blank" rel="noopener noreferrer" { (address) } }
            }
            (FieldType::Color, Value::Text(hex)) => html! { (swatch(hex)) " " (hex) },
            (FieldType::Icon, Value::Text(name)) => {
                html! { (icon(name)) " " span.nx-icon-name { (self.text(field, value)) } }
            }
            (_, value) => html! { (self.text(field, value)) },
        }
    }
}

/// The text between the options of a multiple choice.
fn separator() -> String {
    format!("{CHOICE_SEPARATOR} ")
}

/// Cells of an answer that were refused: (record id, field) with the text
/// that was typed and the message.
type Marks = HashMap<(i64, String), (&'static str, String, String)>;

/// How a field's cells are edited: in the script's own input, or with an
/// editor from the server.
fn kind(ty: FieldType) -> &'static str {
    match ty {
        FieldType::Text
        | FieldType::Email
        | FieldType::Phone
        | FieldType::Url
        | FieldType::Duration
        | FieldType::Appointment
        | FieldType::Color
        | FieldType::Icon => "text",
        FieldType::Number => "number",
        FieldType::Date => "date",
        FieldType::Time => "time",
        FieldType::Datetime => "datetime",
        FieldType::Bool => "bool",
        _ => "other",
    }
}

fn row(grid: &Grid, record: &Record, marks: &Marks) -> Markup {
    let inside = grid.inside();
    let l = grid.l();
    let zone = zone(inside);
    html! {
        @let colors = grid.colors.get(&record.id);
        @let row_color = colors.and_then(|c| c.iter().find(|(f, _)| f.is_none())).map(|(_, c)| c.as_str());
        tr #{ "r" (record.id) } data-id=(record.id) data-rev=(record.rev) data-color=[row_color] {
            td.nx-row-tools {
                @let open = format!("{}/r/{}", grid.address(), record.id);
                a.nx-row-open href=(open) hx-get=(open) hx-target="#nx-panel" hx-push-url="true"
                  aria-label=(i18n::t(l, "view.open_record")) title=(i18n::t(l, "view.open_record")) { "↗" }
                @if grid.records.may(Action::Delete) {
                    // Chosen for "delete the chosen ones": part of the form below the grid.
                    input.nx-row-pick type="checkbox" name="id" value=(record.id) form="nx-selected"
                      aria-label=(i18n::t(l, "view.pick_record"));
                    button.nx-row-delete type="button"
                      hx-delete={ (grid.place.base()) "/r/" (record.id) "?rev=" (record.rev) }
                      hx-target="closest tr" hx-swap="outerHTML"
                      hx-confirm=(i18n::t(l, "view.delete_confirm"))
                      aria-label=(i18n::t(l, "view.delete_record")) title=(i18n::t(l, "view.delete_record")) { "×" }
                }
                // Buttons of the view that run a script with this record (plan 5.5).
                @for action in &grid.def.actions {
                    (crate::scripts::button(inside, grid.place.app, &grid.place.table.internal_name,
                        &action.label, &action.script, Some(record.id), Some(&grid.view.internal_name)))
                }
            }
            @for field in &grid.columns {
                @let value = record.value(field.id);
                @let mark = marks.get(&(record.id, field.internal_name.clone()));
                @let shown = match (mark, value) {
                    // A refused cell shows what was typed, so that it can be corrected.
                    (Some((class, typed, _)), _) if *class == "nx-cell-error" => html! { (typed) },
                    (_, Value::Bool(true)) => html! { "✓" },
                    (_, Value::Bool(false)) => html! { "✗" },
                    (_, value) => grid.display(field, value),
                };
                // Where the cell does not read as what is typed for it, the
                // script finds that here (ADR 4 §4).
                @let raw = match value {
                    Value::Bool(_) => Some(value.to_text(l, zone)),
                    Value::Choices(_) => Some(grid.text(field, value)),
                    Value::User(id) => Some(id.to_string()),
                    Value::Link(id) | Value::File(id) => Some(format!("#{id}")),
                    Value::Files(_) | Value::Records(_) => Some(value.to_text(l, zone)),
                    _ => None,
                };
                // A file is put into a record in its form, not in a cell.
                @let cell_color = colors.and_then(|c| c.iter().find(|(f, _)| f.as_deref() == Some(field.internal_name.as_str()))).map(|(_, c)| c.as_str());
                td data-f=(field.internal_name) data-kind=(kind(field.ty)) data-color=[cell_color]
                  data-ro[!grid.may_edit(field) || (field.ty.holds_documents() || matches!(field.ty, FieldType::RichText | FieldType::Location))] data-raw=[raw]
                  class=[mark.map(|m| m.0)] title=[mark.map(|m| m.2.as_str())] { (shown) }
            }
            // Calculated in this view only; not a cell the grid edits.
            @if let Some(formulas) = &grid.formulas {
                @for value in formulas.values(record) {
                    @let kind = match value.as_ref().map(|(ty, _)| *ty) {
                        Some(no50kyear_core::expr::Ty::Number) => "number",
                        Some(no50kyear_core::expr::Ty::Bool) => "bool",
                        Some(no50kyear_core::expr::Ty::Date) => "date",
                        _ => "text",
                    };
                    td.nx-computed data-kind=(kind) { (computed_text(l, zone, value.as_ref())) }
                }
            }
        }
    }
}

/// What a calculated column shows: formatted for the visitor like a field
/// of its type.
fn computed_text(
    l: Locale,
    zone: chrono_tz::Tz,
    value: Option<&(no50kyear_core::expr::Ty, serde_json::Value)>,
) -> String {
    use no50kyear_core::expr::Ty;
    let Some((ty, value)) = value else {
        return String::new();
    };
    let text = match value {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Bool(b) => return if *b { "✓".into() } else { "✗".into() },
        serde_json::Value::Number(n) => n.to_string(),
        other => other.to_string(),
    };
    match ty {
        Ty::Number => no50kyear_core::format::decimal(l, &text),
        Ty::Bool => {
            if text == "true" {
                "✓".into()
            } else {
                "✗".into()
            }
        }
        Ty::Date => chrono::NaiveDate::parse_from_str(&text, "%Y-%m-%d")
            .map_or(text, |d| no50kyear_core::format::date(l, d)),
        Ty::Datetime => chrono::DateTime::parse_from_rfc3339(&text).map_or(text, |t| {
            no50kyear_core::format::instant(l, t.with_timezone(&chrono::Utc), zone)
        }),
        Ty::Time => chrono::NaiveTime::parse_from_str(&text, "%H:%M:%S")
            .or_else(|_| chrono::NaiveTime::parse_from_str(&text, "%H:%M"))
            .map_or(text, no50kyear_core::format::time),
        Ty::Text => text,
        // Ids and parts that need names: never shown raw (the formulas
        // cannot give them, `views::shown_plainly`).
        _ => String::new(),
    }
}

/// Rows of a page, and the row that loads the next page when it comes into view.
fn rows(grid: &Grid, query: &ViewQuery, records: &[Record], next: Option<&str>) -> Markup {
    let marks = Marks::new();
    html! {
        @for record in records { (row(grid, record, &marks)) }
        @if let Some(next) = next {
            @let within = query.within.as_deref().map(|key| format!("&in={key}")).unwrap_or_default();
            @let more = format!(
                "{}/rows{}{within}",
                grid.address(),
                query.to(query.sort.as_deref(), query.filter.as_deref(), Some(next))
            );
            tr.nx-more hx-get=(more) hx-trigger="intersect once" hx-swap="outerHTML" {
                td colspan=(grid.width()) { "…" }
            }
        }
    }
}

/// The label of a test by its name in the forms.
pub(crate) fn test_name_label(l: Locale, name: &str) -> String {
    TESTS
        .iter()
        .find(|(_, n)| *n == name)
        .map_or_else(|| name.to_string(), |(test, _)| test_label(l, *test))
}

fn test_label(l: Locale, test: Test) -> String {
    match test {
        Test::Eq => i18n::t(l, "filter.test.eq"),
        Test::Ne => i18n::t(l, "filter.test.ne"),
        Test::Lt => i18n::t(l, "filter.test.lt"),
        Test::Le => i18n::t(l, "filter.test.le"),
        Test::Gt => i18n::t(l, "filter.test.gt"),
        Test::Ge => i18n::t(l, "filter.test.ge"),
        Test::Contains => i18n::t(l, "filter.test.contains"),
        Test::StartsWith => i18n::t(l, "filter.test.starts_with"),
        Test::EndsWith => i18n::t(l, "filter.test.ends_with"),
        Test::IsEmpty => i18n::t(l, "filter.test.is_empty"),
        Test::NotEmpty => i18n::t(l, "filter.test.not_empty"),
        Test::In => i18n::t(l, "filter.test.in"),
        Test::HasAny => i18n::t(l, "filter.test.has_any"),
        Test::HasAll => i18n::t(l, "filter.test.has_all"),
        Test::HasNone => i18n::t(l, "filter.test.has_none"),
    }
}

const TESTS: [(Test, &str); 15] = [
    (Test::Contains, "contains"),
    (Test::Eq, "eq"),
    (Test::Ne, "ne"),
    (Test::StartsWith, "starts_with"),
    (Test::EndsWith, "ends_with"),
    (Test::Lt, "lt"),
    (Test::Le, "le"),
    (Test::Gt, "gt"),
    (Test::Ge, "ge"),
    (Test::IsEmpty, "is_empty"),
    (Test::NotEmpty, "not_empty"),
    (Test::In, "in"),
    (Test::HasAny, "has_any"),
    (Test::HasAll, "has_all"),
    (Test::HasNone, "has_none"),
];

/// The one filter of a view as a small form. It is sent with GET to
/// `…/filter`, which turns field, test and typed value into the expression
/// and leads back to the view.
/// The search box of a view: the records that have the typed words in a
/// searchable field. Order, filter and groups stay as they are.
fn search_form(grid: &Grid, query: &ViewQuery) -> Markup {
    let l = grid.l();
    let q = query.q.as_deref().unwrap_or("");
    html! {
        form.nx-search method="get" action=(grid.address()) role="search" {
            @for (name, value) in [("sort", &query.sort), ("filter", &query.filter), ("group", &query.group)] {
                @if let Some(value) = value {
                    input type="hidden" name=(name) value=(value);
                }
            }
            input type="search" name="q" value=(q) placeholder=(i18n::t(l, "form.search"))
              aria-label=(i18n::t_with(l, "view.search_in", &[("table", grid.place.table.name.clone())]));
            button type="submit" { (i18n::t(l, "form.search")) }
        }
    }
}

fn filter_form(grid: &Grid, query: &ViewQuery, current: Option<&Filter>) -> Markup {
    let l = grid.l();
    let field = current.map(|f| f.field.internal_name.as_str());
    let test = current.map(|f| f.test);
    let value = current
        .map(|f| grid.text(f.field, &f.value))
        .unwrap_or_default();
    html! {
        form.nx-filter method="get" action={ (grid.address()) "/filter" } {
            @if let Some(sort) = query.sort.as_deref() {
                input type="hidden" name="sort" value=(sort);
            }
            @if let Some(q) = query.q.as_deref().filter(|q| !q.is_empty()) {
                input type="hidden" name="q" value=(q);
            }
            @if let Some(group) = query.group.as_deref() {
                input type="hidden" name="group" value=(group);
            }
            select name="field" aria-label=(i18n::t(l, "filter.field")) {
                option value="" { (i18n::t(l, "filter.none")) }
                @for f in &grid.columns {
                    option value=(f.internal_name) selected[field == Some(f.internal_name.as_str())] { (f.name) }
                }
            }
            select name="test" aria-label=(i18n::t(l, "filter.test_label")) {
                @for (t, name) in TESTS {
                    option value=(name) selected[test == Some(t)] { (test_label(l, t)) }
                }
            }
            input type="text" name="value" value=(value) aria-label=(i18n::t(l, "filter.value"));
            button type="submit" { (i18n::t(l, "filter.apply")) }
            @if current.is_some() {
                // "No filter" has to be said where the view has one of its own.
                @let cleared = grid.def.filter.as_ref().map(|_| "");
                a href={ (grid.address()) (query.to(query.sort.as_deref(), cleared, None)) } {
                    (i18n::t(l, "filter.clear"))
                }
            }
        }
    }
}

fn head(grid: &Grid, query: &ViewQuery) -> Markup {
    let l = grid.l();
    let keys = query.keys(&grid.def);
    let here = format!(
        "{}{}",
        grid.address(),
        query.to(query.sort.as_deref(), query.filter.as_deref(), None)
    );
    let admin = grid.inside().admin();
    // "Not at all" has to be said where the view has an order of its own.
    let none = (!grid.def.sort.is_empty()).then(String::new);
    let width = |field: &Field| {
        grid.def
            .columns
            .iter()
            .find(|c| c.field == field.internal_name)
            .and_then(|c| c.width)
    };
    html! {
        colgroup {
            col;
            @for field in &grid.columns { col width=[width(field)]; }
            @if let Some(formulas) = &grid.formulas { @for _ in 0..formulas.len() { col; } }
        }
        thead {
            tr {
                th.nx-row-tools {}
                @for field in &grid.columns {
                    @let name = field.internal_name.as_str();
                    // One click sorts ascending, the next descending, the third not at all.
                    @let at = keys.iter().position(|(key, _)| key == name);
                    @let (next, arrow) = match at.map(|at| keys[at].1) {
                        Some(false) => (Some(format!("-{name}")), " ▲"),
                        Some(true) => (none.clone(), " ▼"),
                        None => (Some(name.to_string()), ""),
                    };
                    // With several keys the arrow says which one this is.
                    @let rank = at.filter(|_| keys.len() > 1).map(|at| (at + 1).to_string());
                    // An administrator drags a head to move its column and
                    // its edge to make it wider (assets/js/columns.js).
                    th data-f=(name) data-kind=(kind(field.ty)) data-w=[width(field)]
                      draggable=[admin.then_some("true")] {
                        @if admin { span.nx-col-resize aria-hidden="true" {} }
                        @if sortable(field.ty) {
                            a.nx-sort href={ (grid.address()) (query.to(next.as_deref(), query.filter.as_deref(), None)) } {
                                (field.name) (arrow) @if let Some(rank) = &rank { sup { (rank) } }
                            }
                        } @else {
                            span.nx-sort { (field.name) }
                        }
                        @if admin {
                            @let settings = format!("{}/fields/{name}?back={}", grid.place.base(), page::encode(&here));
                            a.nx-column-menu href=(settings) hx-get=(settings) hx-target="#nx-panel"
                              aria-label=(i18n::t(l, "field.settings")) title=(i18n::t(l, "field.settings")) { "⋯" }
                        }
                    }
                }
                @if let Some(formulas) = &grid.formulas {
                    @for (at, label) in formulas.labels().enumerate() {
                        th.nx-computed data-computed=(at) { (label) }
                    }
                }
                @if admin {
                    @let new = format!("{}/fields?new=1&back={}", grid.place.base(), page::encode(&here));
                    th.nx-new-column {
                        a href=(new) hx-get=(new) hx-target="#nx-panel"
                          aria-label=(i18n::t(l, "field.new")) title=(i18n::t(l, "field.new")) { "+" }
                    }
                }
            }
        }
    }
}

/// The records of a view as its body shows them: the rows of a page, or
/// the groups, closed, each to be opened on its own.
enum Body<'r> {
    Rows(&'r [Record], Option<&'r str>),
    Groups(&'r [GroupRow]),
    /// The view is a board or a calendar (`view::board`, `view::calendar`): made already.
    Made(&'r Markup),
}

/// The saved views of the table, to go from one to the other.
fn tabs(grid: &Grid, query: &ViewQuery) -> Markup {
    let l = grid.l();
    let inside = grid.inside();
    let base = grid.place.base();
    html! {
        nav.nx-views aria-label=(i18n::t(l, "view.list")) {
            @for view in inside.catalog.views(grid.place.table.id) {
                @let current = view.id == grid.view.id;
                a href={ (base) "/v/" (view.internal_name) } aria-current=[current.then_some("page")] { (view.name) }
            }
            @if inside.admin() {
                @let state = query.to(query.sort.as_deref(), query.filter.as_deref(), None);
                @let settings = format!("{}{}{}settings=1", grid.address(), state, if state.is_empty() { "?" } else { "&" });
                a.nx-view-settings href=(settings) hx-get=(settings) hx-target="#nx-panel"
                  aria-label=(i18n::t(l, "view.settings")) title=(i18n::t(l, "view.settings")) { "⚙" }
            }
        }
    }
}

fn content(grid: &Grid, query: &ViewQuery, filter: Option<&Filter>, body: Body) -> Markup {
    let l = grid.l();
    let table = grid.place.table;
    let base = grid.place.base();
    let patch = format!("{base}/records?view={}", grid.view.internal_name);
    let state = query.to(query.sort.as_deref(), query.filter.as_deref(), None);
    html! {
        (tabs(grid, query))
        div.nx-view-head {
            h1 { (page::chip(table.icon.as_deref(), None, &table.name)) " " (table.name) }
            (search_form(grid, query))
            (filter_form(grid, query, filter))
            @let builder = format!("{}/filter{}", grid.address(), state);
            a.nx-filter-more href=(builder) hx-get=(builder) hx-target="#nx-panel" { (i18n::t(l, "filter.more")) }
            @if grid.records.may(Action::Create) || grid.records.may(Action::Edit) {
                a.nx-import href={ (grid.place.base()) "/import" } { (i18n::t(l, "import.link")) }
            }
            // The records of the view as it is shown, as a file.
            span.nx-export {
                (i18n::t(l, "view.export")) " "
                @for format in ["csv", "xlsx", "json"] {
                    @let sign = if state.is_empty() { "?" } else { "&" };
                    a.nx-export-link href={ (grid.address()) "/export" (state) (sign) "format=" (format) } { (format.to_uppercase()) }
                    " "
                }
            }
            (print::view_forms(grid, &state))
            @if grid.records.may(Action::Create) {
                @let new = format!("{}/r/new{}", grid.address(), state);
                a.nx-add-record href=(new) hx-get=(new) hx-target="#nx-panel" hx-push-url="true" {
                    (i18n::t(l, "view.add_record"))
                }
            }
            // A board has no rows to tick and no "all that is shown" to change.
            @let rows_shown = !matches!(body, Body::Made(_));
            @if rows_shown && (grid.records.may(Action::Edit) || grid.records.may(Action::Delete)) {
                @let bulk = format!("{}/bulk{}", grid.address(), state);
                a.nx-bulk href=(bulk) hx-get=(bulk) hx-target="#nx-panel" { (i18n::t(l, "bulk.link")) }
            }
            @if rows_shown && grid.records.may(Action::Delete) {
                // The rows that are ticked belong to this form.
                form.nx-inline #nx-selected hx-delete={ (base) "/records" } hx-include=".nx-row-pick:checked"
                  hx-confirm=(i18n::t(l, "bulk.delete_confirm")) {
                    input type="hidden" name="back" value={ (grid.address()) (state) };
                    button.nx-danger type="submit" { (i18n::t(l, "bulk.delete_selected")) }
                }
            }
            @if grid.inside().admin() {
                a href={ (base) "/fields" } { (i18n::t(l, "field.list")) }
            }
        }
        div #nx-grid-msg role="status" {}
        // Shown by the page's script (assets/js/live.js) when the table has
        // records this page does not show.
        p.nx-note #nx-live-stale role="status" hidden {
            (i18n::t(l, "live.table_changed")) " "
            a href={ (grid.address()) (state) } { (i18n::t(l, "live.show_now")) }
        }
        @if let Body::Made(board) = &body {
            div.nx-scroller { (board) }
        } @else {
        div.nx-scroller {
            table #nx-grid tabindex="0" data-patch=(patch)
              data-editor={ (base) "/r/{id}/f/{f}" }
              data-msg-failed=(i18n::t(l, "view.save_failed"))
              data-msg-skipped=(i18n::t(l, "view.paste_skipped"))
              data-msg-clipped=(i18n::t(l, "view.paste_clipped"))
              data-msg-no-undo=(i18n::t(l, "view.undo_nothing"))
              data-freeze=(grid.def.frozen())
              data-live={ "/w/" (grid.inside().ws()) "/events?app=" (grid.place.app.internal_name) "&table=" (grid.place.table.internal_name) "&last=" (grid.inside().live_at) }
              data-row={ (grid.address()) "/row/{id}" (state) } {
                (head(grid, query))
                @match body {
                    Body::Made(_) => {}
                    Body::Rows(records, next) => tbody { (rows(grid, query, records, next)) },
                    Body::Groups(groups) => {
                        @for group in groups.iter().filter(|g| !g.total) {
                            (group_block(grid, query, group, None))
                        }
                    }
                }
                @if !grid.def.aggregates.is_empty() {
                    // The totals are worked out when the page is there.
                    tfoot {
                        tr hx-get={ (grid.address()) "/footer" (state) } hx-trigger="load" hx-swap="outerHTML" {
                            td colspan=(grid.width()) { "…" }
                        }
                    }
                }
            }
            // Hidden by the style sheet as soon as the grid has a row.
            p.nx-empty { (i18n::t(l, "view.no_records")) }
            @if grid.inside().admin() {
                // Sent by the head's script with the columns in their new order.
                form #nx-columns hidden hx-post={ (grid.address()) "/columns" } {
                    input type="hidden" name="rev" value=(grid.view.rev);
                    input type="hidden" name="back" value={ (grid.address()) (state) };
                }
            }
        }
        details.nx-help.nx-grid-keys {
            summary { (i18n::t(l, "view.keys")) }
            p { (i18n::t(l, "view.keys_text")) }
        }
        }
    }
}

/// The fields a view groups by, as the visitor may: readable ones that can be grouped by.
fn group_fields<'a>(grid: &Grid<'a>, query: &ViewQuery) -> Result<Vec<&'a Field>, Error> {
    let readable = grid.records.readable();
    let mut fields = Vec::new();
    for name in query.groups(&grid.def) {
        let field = readable
            .iter()
            .copied()
            .find(|f| f.internal_name == name && groupable(f.ty))
            .ok_or_else(|| Error::new(ErrorKind::BadRequest, "view.group_not_valid"))?;
        if fields.iter().all(|f: &&Field| f.id != field.id) {
            fields.push(field);
        }
    }
    Ok(fields)
}

/// What the footer says, in the order of the columns: (field, aggregate).
fn aggregates<'a>(grid: &Grid<'a>) -> Vec<(&'a Field, Aggregate)> {
    grid.columns
        .iter()
        .filter_map(|f| {
            grid.def
                .aggregates
                .get(&f.internal_name)
                .filter(|a| a.fits(f.ty))
                .map(|a| (*f, *a))
        })
        .collect()
}

fn aggregate_names(wanted: &[(&Field, Aggregate)]) -> Vec<(String, Aggregate)> {
    wanted
        .iter()
        .map(|(f, a)| (f.internal_name.clone(), *a))
        .collect()
}

pub(crate) fn aggregate_label(l: Locale, aggregate: Aggregate) -> String {
    match aggregate {
        Aggregate::Count => i18n::t(l, "view.aggregate.count"),
        Aggregate::Sum => i18n::t(l, "view.aggregate.sum"),
        Aggregate::Avg => i18n::t(l, "view.aggregate.avg"),
        Aggregate::Min => i18n::t(l, "view.aggregate.min"),
        Aggregate::Max => i18n::t(l, "view.aggregate.max"),
    }
}

/// The values of a group as the address carries them.
fn group_key(values: &[Value]) -> String {
    let json: Vec<serde_json::Value> = values.iter().map(Value::to_json).collect();
    URL_SAFE_NO_PAD.encode(serde_json::Value::from(json).to_string())
}

/// Reads [`group_key`] for these group fields.
fn group_values(fields: &[&Field], key: &str) -> Result<Vec<Value>, Error> {
    let read = || -> Option<Vec<Value>> {
        let bytes = URL_SAFE_NO_PAD.decode(key).ok()?;
        let json: Vec<serde_json::Value> = serde_json::from_slice(&bytes).ok()?;
        if json.len() != fields.len() {
            return None;
        }
        fields
            .iter()
            .zip(&json)
            .map(|(f, v)| Value::from_json(f.ty, v).ok())
            .collect()
    };
    read().ok_or_else(bad_request)
}

/// The condition "in this group", together with the one the view has.
fn group_condition(
    fields: &[&Field],
    values: &[Value],
    base: Option<serde_json::Value>,
) -> serde_json::Value {
    let mut args: Vec<serde_json::Value> = fields
        .iter()
        .zip(values)
        .map(|(field, value)| {
            Filter {
                field,
                test: if value.is_null() {
                    Test::IsEmpty
                } else {
                    Test::Eq
                },
                value: value.clone(),
                ci: false,
            }
            .to_ast()
        })
        .collect();
    args.extend(base);
    serde_json::json!({ "op": "and", "args": args })
}

/// One group as a body of the grid: its head — what it is, how many
/// records, what the footer says about them — and, when it is open, the
/// first of its rows. The head opens and closes the group.
fn group_block(
    grid: &Grid,
    query: &ViewQuery,
    group: &GroupRow,
    open: Option<(&[Record], Option<&str>)>,
) -> Markup {
    let l = grid.l();
    let fields = group_fields(grid, query).unwrap_or_default();
    let wanted = aggregates(grid);
    let key = group_key(&group.keys);
    let state = query.to(query.sort.as_deref(), query.filter.as_deref(), None);
    let toggle = format!(
        "{}/rows{}{}in={key}{}",
        grid.address(),
        state,
        if state.is_empty() { "?" } else { "&" },
        if open.is_some() { "&fold=1" } else { "" }
    );
    let inner = ViewQuery {
        within: Some(key.clone()),
        ..query.clone()
    };
    html! {
        tbody.nx-group-body #{ "g-" (key) } data-open[open.is_some()] {
            tr.nx-group {
                td colspan=(grid.width()) {
                    a.nx-group-toggle href=(toggle) hx-get=(toggle) hx-target="closest tbody" hx-swap="outerHTML"
                      aria-expanded=(if open.is_some() { "true" } else { "false" }) {
                        (if open.is_some() { "▾ " } else { "▸ " })
                        @for (at, (field, value)) in fields.iter().zip(&group.keys).enumerate() {
                            @if at > 0 { " · " }
                            span.nx-group-field { (field.name) ": " }
                            @if value.is_null() { (i18n::t(l, "view.group_empty")) } @else { (grid.text(field, value)) }
                        }
                    }
                    " " span.nx-group-count { (i18n::t_with(l, "view.group_count", &[("count", group.count.to_string())])) }
                    @for ((field, aggregate), value) in wanted.iter().zip(&group.aggregates) {
                        " " span.nx-group-total data-f=(field.internal_name) {
                            (aggregate_label(l, *aggregate)) " " (field.name) ": " (grid.text(field, value))
                        }
                    }
                }
            }
            @if let Some((records, next)) = open {
                (rows(grid, &inner, records, next))
            }
        }
    }
}

/// Opens the workspace and the view, or returns the answer that says why not.
macro_rules! grid {
    ($state:expr, $session:expr, $ws:expr, $app:expr, $table:expr, $view:expr => $inside:ident, $tx:ident, $grid:ident) => {
        let ($inside, mut $tx) = match Inside::open_with_tx(&$state, $session, &$ws).await {
            Ok(opened) => opened,
            Err(answer) => return *answer,
        };
        #[allow(unused_mut)]
        let mut $grid = match Grid::open(&$inside, &mut $tx, &$app, &$table, &$view).await {
            Ok(grid) => grid,
            Err(answer) => return *answer,
        };
    };
}

/// A view that is a board, a calendar, a gallery, a chart or a pivot,
/// made; none for a grid.
async fn made(
    grid: &mut Grid<'_>,
    tx: &mut sqlx::PgConnection,
    query: &ViewQuery,
) -> Result<Option<Markup>, Error> {
    if grid.def.board.is_some() {
        board::read(grid, tx, query).await.map(Some)
    } else if grid.def.calendar.is_some() {
        calendar::read(grid, tx, query).await.map(Some)
    } else if grid.def.gallery.is_some() {
        gallery::read(grid, tx, query).await.map(Some)
    } else if grid.def.chart.is_some() {
        chart::read(grid, tx, query).await.map(Some)
    } else if grid.def.pivot.is_some() {
        pivot::read(grid, tx, query).await.map(Some)
    } else if grid.def.gantt.is_some() {
        gantt::read(grid, tx, query).await.map(Some)
    } else if grid.def.map.is_some() {
        map::read(grid, tx, query).await.map(Some)
    } else {
        Ok(None)
    }
}

// ---------------------------------------------------------------- on pages (plan 5.4)

/// What a component of a page asks of a view: which one, with which of
/// its filters by page parameters that have a value.
pub(crate) struct OnPage<'q> {
    pub(crate) app: &'q str,
    pub(crate) table: &'q str,
    /// Empty: the default view of the table, without its filter.
    pub(crate) view: &'q str,
    /// (field, test, value as typed) of every filter with a value.
    pub(crate) filters: Vec<(String, String, String)>,
    pub(crate) rows: u32,
    /// Where a calendar or Gantt chart stands (`at`, `span` of the page's
    /// address), as in the view's own address.
    pub(crate) at: Option<String>,
    pub(crate) span: Option<String>,
}

/// The view of a component, with its filter and the page's filters as
/// the condition of the address, as if they had been typed in the view.
async fn open_on_page<'a>(
    inside: &'a Inside,
    tx: &mut Transaction<'static, Postgres>,
    on: &OnPage<'_>,
) -> Result<(Grid<'a>, ViewQuery), Error> {
    let not_there = || Error::new(ErrorKind::NotFound, "view.not_found");
    let own_filter = !on.view.is_empty();
    let view = if own_filter {
        on.view.to_string()
    } else {
        let table = inside
            .catalog
            .tables()
            .iter()
            .find(|t| t.internal_name == on.table)
            .ok_or_else(not_there)?;
        let views: Vec<&View> = inside.catalog.views(table.id).collect();
        views
            .iter()
            .find(|v| v.is_default)
            .or(views.first())
            .map(|v| v.internal_name.clone())
            .ok_or_else(not_there)?
    };
    let grid = Grid::open(inside, tx, on.app, on.table, &view)
        .await
        .map_err(|_| not_there())?;
    let mut args = Vec::new();
    if let Some(filter) = grid.def.filter.clone().filter(|_| own_filter) {
        args.push(filter);
    }
    for (field, test, typed) in &on.filters {
        if let Some(expr) = leaf(&grid, tx, field, test, typed).await? {
            args.push(expr);
        }
    }
    let expr = match args.len() {
        0 => None,
        1 => args.pop(),
        _ => Some(serde_json::json!({ "op": "and", "args": args })),
    };
    let query = ViewQuery {
        // Empty says "no filter", in place of the one the view has saved.
        filter: Some(
            expr.map(|e| URL_SAFE_NO_PAD.encode(e.to_string()))
                .unwrap_or_default(),
        ),
        at: on.at.clone(),
        span: on.span.clone(),
        ..ViewQuery::default()
    };
    Ok((grid, query))
}

/// A view as a component of a page: a board, calendar, gallery, chart or
/// pivot table as its own page shows it, rows as a short table that leads
/// to the view.
pub(crate) async fn on_page(
    inside: &Inside,
    tx: &mut Transaction<'static, Postgres>,
    on: &OnPage<'_>,
) -> Result<Markup, Error> {
    let (mut grid, query) = open_on_page(inside, tx, on).await?;
    if let Some(made) = made(&mut grid, tx, &query).await? {
        return Ok(made);
    }
    let l = grid.l();
    let mut request = query.request(&grid.def)?;
    request.limit = on.rows.clamp(1, no50kyear_core::page::ROWS_MAX);
    let page = grid.records.page(tx, &request).await?;
    let shown: Vec<&Record> = page.records.iter().collect();
    grid.name_links(tx, &shown).await?;
    let all = format!(
        "{}{}",
        grid.address(),
        query.to(None, query.filter.as_deref(), None)
    );
    let table = grid.place.table;
    Ok(html! {
        @if page.records.is_empty() {
            p.nx-empty { (i18n::t(l, "view.no_records")) }
        } @else {
            table.nx-page-table {
                thead { tr { @for f in &grid.columns { th scope="col" { (f.name) } } } }
                tbody {
                    @for r in &page.records {
                        tr data-id=(r.id) data-rev=(r.rev) {
                            @for (at, f) in grid.columns.iter().enumerate() {
                                td {
                                    @if at == 0 {
                                        @if let Some(to) = grid.record_address(table, r.id) {
                                            a href=(to) { (grid.display(f, r.value(f.id))) }
                                        } @else { (grid.display(f, r.value(f.id))) }
                                    } @else {
                                        (grid.display(f, r.value(f.id)))
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        p.nx-page-more { a href=(all) { (i18n::t_with(l, "component.open_view", &[("view", grid.view.name.clone())])) } }
    })
}

/// A metric of a page: the number of records of the view with the page's
/// filters, or an aggregate of a field of them, as text, and what it is.
pub(crate) async fn metric_on_page(
    inside: &Inside,
    tx: &mut Transaction<'static, Postgres>,
    on: &OnPage<'_>,
    measure: Option<&no50kyear_core::catalog::Measure>,
) -> Result<(String, String), Error> {
    let (grid, query) = open_on_page(inside, tx, on).await?;
    let filter = query.condition(&grid.def)?;
    let groups = grid
        .records
        .groups(tx, filter.as_ref(), &[], &chart::wanted(measure))
        .await?;
    let value = match groups.iter().find(|g| g.total) {
        Some(total) => chart::shown(&grid, measure, &chart::group_value(measure, total)).0,
        None if measure.is_none() => no50kyear_core::format::decimal(grid.l(), "0"),
        None => String::new(),
    };
    Ok((value, chart::measure_name(&grid, measure)))
}

/// What an input of a page offers for a field: (value as the filter reads
/// it, label) — the options of a choice, yes and no, the members, or the
/// records a link can lead to, as the visitor may read them.
pub(crate) async fn offered_on_page(
    inside: &Inside,
    tx: &mut Transaction<'static, Postgres>,
    on: &OnPage<'_>,
    field: &str,
) -> Result<Vec<(String, String)>, Error> {
    let (grid, _) = open_on_page(inside, tx, on).await?;
    let field = grid
        .records
        .readable()
        .into_iter()
        .find(|f| f.internal_name == field)
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "view.not_found"))?;
    Ok(match field.ty {
        FieldType::Choice | FieldType::MultiChoice => grid
            .options(field)
            .iter()
            .filter(|o| !o.archived)
            .map(|o| (o.label.clone(), o.label.clone()))
            .collect(),
        FieldType::Bool => [true, false]
            .into_iter()
            .map(|b| {
                let text = grid.text(field, &Value::Bool(b));
                (text.clone(), text)
            })
            .collect(),
        FieldType::User => grid
            .people
            .iter()
            .map(|p| (p.id.to_string(), p.name.clone()))
            .collect(),
        FieldType::LinkOne => grid.link_choices(tx, field, &[], "").await?,
        _ => Vec::new(),
    })
}

// Declared here, behind the macro they use.
pub mod board;
pub(crate) mod builder;
pub mod calendar;
mod chart;
pub mod computed;
pub mod export;
mod gallery;
pub mod gantt;
pub mod map;
mod pivot;
pub mod print;
mod settings;

type ViewPath = Path<(String, String, String, String)>;

pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
    Query(query): Query<ViewQuery>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    grid.records.search(query.q.as_deref().unwrap_or(""));
    if grid.def.kind() != no50kyear_core::catalog::ViewKind::Table {
        let made = async {
            let filter = query.request(&grid.def)?.filter;
            let made = made(&mut grid, &mut tx, &query).await?.unwrap_or_default();
            Ok::<_, Error>((filter, made))
        }
        .await;
        let (filter, board) = match made {
            Ok(made) => made,
            Err(e) => return respond(&e, &inside.visitor),
        };
        let filter = filter
            .as_ref()
            .and_then(|expr| grid.records.simple_filter(expr));
        let body = content(&grid, &query, filter.as_ref(), Body::Made(&board));
        let panel = match (query.settings.is_some(), inside.admin()) {
            (true, true) => Some(settings::panel(&grid, &query, &page::Problems::none(), &[])),
            _ => None,
        };
        return inside.page(&grid.place.table.name, Some(&app), body, panel);
    }
    let read = async {
        let request = query.request(&grid.def)?;
        let groups = group_fields(&grid, &query)?;
        let filter = request
            .filter
            .as_ref()
            .and_then(|expr| grid.records.simple_filter(expr));
        if groups.is_empty() {
            let page = grid.records.page(&mut tx, &request).await?;
            let shown: Vec<&Record> = page.records.iter().collect();
            grid.name_links(&mut tx, &shown).await?;
            return Ok::<_, Error>((filter, Some(page), Vec::new()));
        }
        // Grouped: the groups with their numbers; the rows come when one is opened.
        let by: Vec<String> = groups.iter().map(|f| f.internal_name.clone()).collect();
        let found = grid
            .records
            .groups(
                &mut tx,
                request.filter.as_ref(),
                &by,
                &aggregate_names(&aggregates(&grid)),
            )
            .await?;
        grid.name_group_links(&mut tx, &groups, &found).await?;
        Ok((filter, None, found))
    }
    .await;
    let (filter, page, groups) = match read {
        Ok(read) => read,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let body = match &page {
        Some(page) => Body::Rows(&page.records, page.next.as_deref()),
        None => Body::Groups(&groups),
    };
    let body = content(&grid, &query, filter.as_ref(), body);
    let panel = match (query.settings.is_some(), inside.admin()) {
        (true, true) => Some(settings::panel(&grid, &query, &page::Problems::none(), &[])),
        _ => None,
    };
    inside.page(&grid.place.table.name, Some(&app), body, panel)
}

/// The next page of rows, for the row at the end of the grid.
pub async fn more(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
    Query(query): Query<ViewQuery>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    grid.records.search(query.q.as_deref().unwrap_or(""));
    let read = async {
        let mut request = query.request(&grid.def)?;
        let Some(key) = query.within.as_deref() else {
            let page = grid.records.page(&mut tx, &request).await?;
            let shown: Vec<&Record> = page.records.iter().collect();
            grid.name_links(&mut tx, &shown).await?;
            return Ok::<_, Error>(rows(&grid, &query, &page.records, page.next.as_deref()));
        };
        // The rows of one group: the condition of the view and "in this group".
        let groups = group_fields(&grid, &query)?;
        let values = group_values(&groups, key)?;
        let condition = group_condition(&groups, &values, request.filter.take());
        request.filter = Some(condition.clone());
        if request.after.is_some() {
            let page = grid.records.page(&mut tx, &request).await?;
            let shown: Vec<&Record> = page.records.iter().collect();
            grid.name_links(&mut tx, &shown).await?;
            return Ok(rows(&grid, &query, &page.records, page.next.as_deref()));
        }
        // The group itself, opened or closed: its head is counted anew.
        let by: Vec<String> = groups.iter().map(|f| f.internal_name.clone()).collect();
        let found = grid
            .records
            .groups(
                &mut tx,
                Some(&condition),
                &by,
                &aggregate_names(&aggregates(&grid)),
            )
            .await?;
        grid.name_group_links(&mut tx, &groups, &found).await?;
        let Some(group) = found.iter().find(|g| !g.total) else {
            // Nothing is in it any more.
            return Ok(html! {});
        };
        if query.fold.is_some() {
            return Ok(group_block(&grid, &query, group, None));
        }
        let page = grid.records.page(&mut tx, &request).await?;
        let shown: Vec<&Record> = page.records.iter().collect();
        grid.name_links(&mut tx, &shown).await?;
        Ok(group_block(
            &grid,
            &query,
            group,
            Some((&page.records, page.next.as_deref())),
        ))
    }
    .await;
    match read {
        Ok(body) => fragment(StatusCode::OK, body),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// One row of the grid as it is now, for a page that was told that the
/// record changed (live updates): the same row the view would show, read
/// as the visitor. A record that is gone, or that the visitor may not read,
/// is an empty answer — the page takes the row away.
pub async fn one_row(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view, record)): Path<(String, String, String, String, i64)>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    let read = async {
        let record = match grid.records.get(&mut tx, record).await {
            Ok(record) => record,
            Err(e) if e.kind == ErrorKind::NotFound => return Ok(html! {}),
            Err(e) => return Err(e),
        };
        grid.name_links(&mut tx, &[&record]).await?;
        Ok::<_, Error>(row(&grid, &record, &Marks::new()))
    }
    .await;
    match read {
        Ok(body) => fragment(StatusCode::OK, body),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// The totals of the view: how many records the filter leaves, and under
/// each column what the view wants to know about it.
pub async fn footer(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
    Query(query): Query<ViewQuery>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    grid.records.search(query.q.as_deref().unwrap_or(""));
    let l = grid.l();
    let wanted = aggregates(&grid);
    let read = async {
        let filter = query.condition(&grid.def)?;
        grid.records
            .groups(&mut tx, filter.as_ref(), &[], &aggregate_names(&wanted))
            .await
    }
    .await;
    let totals = match read {
        Ok(rows) => rows.into_iter().find(|g| g.total),
        Err(e) => return respond(&e, &inside.visitor),
    };
    let body = html! {
        tr.nx-footer {
            td.nx-row-tools {
                @if let Some(totals) = &totals {
                    (i18n::t_with(l, "view.group_count", &[("count", totals.count.to_string())]))
                }
            }
            @for field in &grid.columns {
                @let at = wanted.iter().position(|(f, _)| f.id == field.id);
                td data-f=(field.internal_name) {
                    @if let (Some(at), Some(totals)) = (at, &totals) {
                        span.nx-footer-label { (aggregate_label(l, wanted[at].1)) " " }
                        (grid.text(field, &totals.aggregates[at]))
                    }
                }
            }
        }
    };
    fragment(StatusCode::OK, body)
}

fn fragment(status: StatusCode, body: Markup) -> Response {
    let mut response = (status, body).into_response();
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Turns the filter form into the expression and leads back to the view.
/// One test of one field as an expression: the field by its internal
/// name, the test by its name in the forms, the value as it was typed.
/// None for a row of a form that names no field.
async fn leaf(
    grid: &Grid<'_>,
    tx: &mut sqlx::PgConnection,
    field: &str,
    test: &str,
    typed: &str,
) -> Result<Option<serde_json::Value>, Error> {
    if field.is_empty() {
        return Ok(None);
    }
    let not_valid = || Error::new(ErrorKind::BadRequest, "view.filter_value_not_valid");
    let field = grid
        .records
        .readable()
        .into_iter()
        .find(|f| f.internal_name == field && f.physical_column.is_some())
        .ok_or_else(bad_request)?;
    let test = TESTS
        .iter()
        .find(|(_, name)| *name == test)
        .map(|(test, _)| *test)
        .ok_or_else(bad_request)?;
    if !test.fits(field.ty) {
        return Err(Error::new(
            ErrorKind::BadRequest,
            "view.filter_test_not_for_type",
        ));
    }
    let text = field.ty.is_text();
    let value = match test {
        Test::IsEmpty | Test::NotEmpty => Value::Null,
        // Text is searched as typed; other values are read in the visitor's language.
        _ if text && !typed.trim().is_empty() => Value::Text(typed.trim().to_string()),
        // One option or several, by their labels.
        Test::In | Test::HasAny | Test::HasAll | Test::HasNone => {
            Value::read(FieldType::MultiChoice, typed, &grid.reading(field))
                .map_err(|_| not_valid())?
        }
        _ => grid
            .read_typed(tx, field, typed)
            .await
            .map_err(|_| not_valid())?,
    };
    if value.is_null() && !matches!(test, Test::IsEmpty | Test::NotEmpty) {
        return Err(not_valid());
    }
    // People search text without thinking about capitals.
    let filter = Filter {
        field,
        test,
        value,
        ci: text,
    };
    Ok(Some(filter.to_ast()))
}

/// The filter of a view (GET `…/filter`). With the fields of the quick
/// filter — field, test, value — it turns them into the expression and
/// leads back to the view. Without them it is the builder in the panel.
pub async fn filter(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
    Query(sent): Query<Vec<(String, String)>>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    let given = |name: &str| {
        sent.iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    };
    let Some(field) = given("field") else {
        let roles = crate::members::role_choices(&state, &inside).await;
        return builder::answer(&grid, &mut tx, &roles, &sent).await;
    };
    let built = leaf(
        &grid,
        &mut tx,
        field,
        given("test").unwrap_or(""),
        given("value").unwrap_or(""),
    )
    .await;
    match built {
        Ok(expr) => {
            let carried = ViewQuery {
                group: given("group").map(String::from),
                q: given("q").map(String::from),
                ..ViewQuery::default()
            };
            let filter = match expr {
                Some(expr) => Some(URL_SAFE_NO_PAD.encode(expr.to_string())),
                // "No filter" has to be said where the view has one of its own.
                None => grid.def.filter.as_ref().map(|_| String::new()),
            };
            let to = format!(
                "{}{}",
                grid.address(),
                carried.to(given("sort"), filter.as_deref(), None)
            );
            let mut response = StatusCode::SEE_OTHER.into_response();
            if let Ok(value) = HeaderValue::from_str(&to) {
                response.headers_mut().insert(LOCATION, value);
            }
            response
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// `POST …/v/{view}/filter/ai` — a filter from a sentence (plan 5.9 c).
pub async fn filter_from_words(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
    axum::Form(sent): axum::Form<Vec<(String, String)>>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    let _ = &inside;
    builder::from_words(&state, &grid, tx, &sent).await
}

pub use settings::{create_view, delete_view, save_columns, save_view};

// ---------------------------------------------------------------- writing

#[derive(Deserialize, Default)]
pub struct OfView {
    #[serde(default)]
    view: String,
}

#[derive(Deserialize)]
pub struct Batch {
    rows: Vec<BatchRow>,
}

#[derive(Deserialize)]
pub struct BatchRow {
    id: i64,
    rev: i64,
    /// Field internal name → the text that was typed.
    set: HashMap<String, String>,
}

type TablePath = Path<(String, String, String)>;

fn view_name(of: &OfView) -> &str {
    if of.view.is_empty() { "all" } else { &of.view }
}

/// The batch endpoint (ADR 4 §2): cells as typed text with the revision of
/// their rows. One savepoint: all rows are written or none. The answer is
/// the current state of every row of the batch; 409 if a row had moved on,
/// 422 if a value was not valid.
pub async fn batch(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): TablePath,
    Query(of): Query<OfView>,
    Json(batch): Json<Batch>,
) -> Response {
    grid!(state, session, ws, app, table, view_name(&of) => inside, tx, grid);
    let l = grid.l();
    let cells: usize = batch.rows.iter().map(|r| r.set.len()).sum();
    if cells > BATCH_CELLS_MAX {
        let e =
            Error::new(ErrorKind::TooLarge, "view.batch_too_large").param("max", BATCH_CELLS_MAX);
        return respond(&e, &inside.visitor);
    }
    let mut marks = Marks::new();
    let mut mark =
        |id: i64, field: &str, class: &'static str, typed: &str, e: &Error, code: Option<&str>| {
            let text = match code {
                Some(code) => i18n::message(l, &format!("error.{code}"), &[]),
                None => None,
            }
            .unwrap_or_else(|| message(e, l, &inside.visitor.request_id));
            marks.insert((id, field.to_string()), (class, typed.to_string(), text));
        };
    let (mut conflict, mut invalid) = (false, false);
    let mut fatal: Option<Error> = None;

    let mut point = match tx.begin().await {
        Ok(point) => point,
        Err(e) => return respond(&Error::internal(e), &inside.visitor),
    };
    for given in &batch.rows {
        // The text of each cell, read as a value of its field.
        let mut changes = Vec::new();
        for (name, typed) in &given.set {
            let field = grid.records.table().field(name);
            let read = match field {
                Some(field) => Some(grid.read_typed(&mut point, field, typed).await),
                None => None,
            };
            match read {
                Some(Ok(value)) => changes.push((name.clone(), value)),
                Some(Err(code)) => {
                    invalid = true;
                    mark(
                        given.id,
                        name,
                        "nx-cell-error",
                        typed,
                        &bad_request(),
                        Some(code),
                    );
                }
                None => fatal = Some(Error::new(ErrorKind::NotFound, "field.not_found")),
            }
        }
        if changes.len() != given.set.len() {
            continue;
        }
        match grid
            .records
            .update(&mut point, given.id, given.rev, &changes)
            .await
        {
            Ok(_) => {}
            Err(e) if e.kind == ErrorKind::Conflict => {
                conflict = true;
                for (name, typed) in &given.set {
                    mark(given.id, name, "nx-cell-conflict", typed, &e, None);
                }
            }
            Err(e) if e.kind == ErrorKind::NotValid && !e.fields.is_empty() => {
                invalid = true;
                for problem in &e.fields {
                    let typed = given
                        .set
                        .get(&problem.field)
                        .map(String::as_str)
                        .unwrap_or("");
                    mark(
                        given.id,
                        &problem.field,
                        "nx-cell-error",
                        typed,
                        &e,
                        Some(problem.code),
                    );
                }
            }
            Err(e) => fatal = Some(e),
        }
    }
    let failed = conflict || invalid || fatal.is_some();
    let ended = if failed {
        point.rollback().await
    } else {
        point.commit().await
    };
    if let Err(e) = ended {
        return respond(&Error::internal(e), &inside.visitor);
    }
    // Not allowed, not found, or broken: an error like any other, nothing written.
    if let Some(e) = fatal {
        return respond(&e, &inside.visitor);
    }

    let mut current = Vec::new();
    for given in &batch.rows {
        match grid.records.get(&mut tx, given.id).await {
            Ok(record) => current.push(record),
            Err(e) if e.kind == ErrorKind::NotFound => {}
            Err(e) => return respond(&e, &inside.visitor),
        }
    }
    let shown: Vec<&Record> = current.iter().collect();
    if let Err(e) = grid.name_links(&mut tx, &shown).await {
        return respond(&e, &inside.visitor);
    }
    if !failed && let Err(e) = tx.commit().await {
        return respond(&Error::internal(e), &inside.visitor);
    }
    let status = match (conflict, invalid) {
        (true, _) => StatusCode::CONFLICT,
        (false, true) => StatusCode::UNPROCESSABLE_ENTITY,
        _ => StatusCode::OK,
    };
    let note = match status {
        StatusCode::CONFLICT => Some(i18n::t(l, "error.record.conflict")),
        StatusCode::UNPROCESSABLE_ENTITY => Some(i18n::t(l, "view.not_saved")),
        _ => None,
    };
    let body = html! {
        @for record in &current { (row(&grid, record, &marks)) }
        div #nx-grid-msg role="status" class=[note.as_ref().map(|_| "nx-message-error")] {
            @if let Some(note) = &note { (note) }
        }
    };
    fragment(status, body)
}

/// A new record. From the grid (no form): with the defaults of its fields,
/// answered with its row for the top of the grid. From the record form
/// (`_form` set): with the values of the form, then on to the view.
pub async fn add(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): TablePath,
    Query(of): Query<OfView>,
    axum::Form(typed): axum::Form<Vec<(String, String)>>,
) -> Response {
    grid!(state, session, ws, app, table, view_name(&of) => inside, tx, grid);
    let from_form = typed.iter().any(|(n, _)| n == "_form");
    if from_form && let Err(e) = grid.prepare_form(&mut tx, None).await {
        return respond(&e, &inside.visitor);
    }
    let values = match form_values(&grid, &mut tx, &typed)
        .await
        .and_then(|values| {
            if from_form {
                held_to_layout(&grid, None, values)
            } else {
                Ok(values)
            }
        }) {
        Ok(values) => values,
        Err(e) => return form_refused(&grid, None, &typed, &e),
    };
    let created = async {
        let made = grid.records.create(&mut tx, &values).await?;
        save_sets(&grid, &mut tx, made.id, &typed).await?;
        Ok::<_, Error>(made)
    }
    .await;
    let made = match created {
        Ok(made) => made,
        Err(e) if from_form && page::Problems::belongs_in_form(&e) => {
            return form_refused(&grid, None, &typed, &e);
        }
        // Required fields without a default: such a record needs the form.
        Err(e) if e.kind == ErrorKind::NotValid && !e.fields.is_empty() => {
            let names: Vec<&str> = e
                .fields
                .iter()
                .filter_map(|p| grid.records.table().field(&p.field))
                .map(|f| f.name.as_str())
                .collect();
            let e = Error::new(ErrorKind::NotValid, "view.new_needs_values")
                .param("fields", names.join(", "));
            return respond(&e, &inside.visitor);
        }
        Err(e) => return respond(&e, &inside.visitor),
    };
    if let Err(e) = grid.name_links(&mut tx, &[&made]).await {
        return respond(&e, &inside.visitor);
    }
    if let Err(e) = tx.commit().await {
        return respond(&Error::internal(e), &inside.visitor);
    }
    if from_form {
        let to = back_to(&grid, typed_value(&typed, "back")).unwrap_or_else(|| grid.address());
        return page::go(&inside.visitor, &to);
    }
    fragment(StatusCode::OK, row(&grid, &made, &Marks::new()))
}

#[derive(Deserialize, Default)]
pub struct Rev {
    #[serde(default)]
    rev: Option<i64>,
    /// From the record form: the view to go to afterwards.
    #[serde(default)]
    back: String,
}

/// Deletes a record that still has the revision its row showed.
pub async fn remove(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, record)): ViewPath,
    Query(rev): Query<Rev>,
) -> Response {
    grid!(state, session, ws, app, table, "all" => inside, tx, grid);
    let done = async {
        grid.records.delete(&mut tx, id(&record)?, rev.rev).await?;
        tx.commit().await.map_err(Error::internal)
    }
    .await;
    match done {
        // From the form: on to the view. From the grid: an empty answer takes the row out.
        Ok(()) => match back_to(&grid, &rev.back) {
            Some(to) => page::go(&inside.visitor, &to),
            None => fragment(StatusCode::OK, html! {}),
        },
        Err(e) => respond(&e, &inside.visitor),
    }
}

#[derive(Deserialize)]
pub struct Exported {
    #[serde(default)]
    format: String,
}

/// The fields a change of many records can set: those of the view that
/// the visitor may write and that are typed like a cell.
fn bulk_fields<'g>(grid: &'g Grid) -> Vec<&'g Field> {
    grid.columns
        .iter()
        .copied()
        .filter(|f| grid.may_edit(f) && !f.ty.holds_documents())
        .collect()
}

fn bulk_panel(
    grid: &Grid,
    query: &ViewQuery,
    count: usize,
    typed: (&str, &str),
    problem: Option<&str>,
) -> Markup {
    let l = grid.l();
    let state = query.to(query.sort.as_deref(), query.filter.as_deref(), None);
    let address = format!("{}/bulk{}", grid.address(), state);
    html! {
        section.nx-panel-body #nx-bulk {
            header.nx-panel-head {
                h2 { (i18n::t(l, "bulk.title")) }
                a.nx-panel-close href={ (grid.address()) (state) } { (i18n::t(l, "form.close")) }
            }
            @let shown = no50kyear_core::format::integer(l, count as i64);
            p.nx-note #nx-bulk-count {
                (i18n::t_with(l, "bulk.count", &[("n", shown.clone())]))
            }
            @if let Some(problem) = problem {
                p.nx-message-error role="alert" { (problem) }
            }
            @if grid.records.may(Action::Edit) {
            form.nx-form hx-post=(address) hx-target="#nx-bulk" hx-swap="outerHTML"
              hx-confirm=(i18n::t(l, "bulk.confirm")) {
                (page::form_start(&grid.inside().principal.csrf(), &page::Problems::none()))
                label.nx-field {
                    span.nx-field-label { (i18n::t(l, "bulk.field")) }
                    select name="field" required {
                        @for f in bulk_fields(grid) {
                            option value=(f.internal_name) selected[f.internal_name == typed.0] { (f.name) }
                        }
                    }
                }
                label.nx-field {
                    span.nx-field-label { (i18n::t(l, "bulk.value")) }
                    input type="text" name="value" value=(typed.1);
                    span.nx-note { (i18n::t(l, "bulk.value_hint")) }
                }
                button type="submit" { (i18n::t(l, "bulk.apply")) }
            }
            }
            // Deleting them all: the confirmation names the number, and the
            // number travels along — if the view shows another number by
            // then, nothing is deleted.
            @if grid.records.may(Action::Delete) && count > 0 {
                @let sign = if state.is_empty() { "?" } else { "&" };
                form.nx-form #nx-bulk-delete hx-delete={ (address) (sign) "count=" (count) }
                  hx-target="#nx-bulk" hx-swap="outerHTML"
                  hx-confirm=(i18n::t_with(l, "bulk.delete_all_confirm", &[("n", shown.clone())])) {
                    h3 { (i18n::t(l, "bulk.delete_all_title")) }
                    button.nx-danger type="submit" { (i18n::t_with(l, "bulk.delete_all", &[("n", shown)])) }
                }
            }
        }
    }
}

/// The form for one change to every record the view shows (with its
/// filter and search), in the panel.
pub async fn bulk_form(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
    Query(query): Query<ViewQuery>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    grid.records.search(query.q.as_deref().unwrap_or(""));
    if !grid.records.may(Action::Edit) && !grid.records.may(Action::Delete) {
        return respond(
            &Error::new(ErrorKind::Forbidden, "record.forbidden"),
            &inside.visitor,
        );
    }
    let counted = async {
        let request = query.request(&grid.def)?;
        grid.records.count_all(&mut tx, &request).await
    }
    .await;
    match counted {
        Ok(count) => fragment(
            StatusCode::OK,
            bulk_panel(&grid, &query, count, ("", ""), None),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}

#[derive(Deserialize, Default)]
pub struct BulkChange {
    #[serde(default)]
    field: String,
    #[serde(default)]
    value: String,
}

/// Sets one field of every record the view shows: all of them or none.
pub async fn bulk_apply(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
    Query(query): Query<ViewQuery>,
    axum::Form(change): axum::Form<BulkChange>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    grid.records.search(query.q.as_deref().unwrap_or(""));
    let l = grid.l();
    let done = async {
        let request = query.request(&grid.def)?;
        let field = bulk_fields(&grid)
            .into_iter()
            .find(|f| f.internal_name == change.field)
            .ok_or_else(|| Error::new(ErrorKind::Forbidden, "field.not_writable"))?;
        let value = grid
            .read_typed(&mut tx, field, &change.value)
            .await
            .map_err(|code| {
                Error::not_valid(vec![no50kyear_core::FieldError::refused(
                    field.internal_name.clone(),
                    code,
                )])
            })?;
        let changed = grid
            .records
            .update_all(&mut tx, &request, &[(field.internal_name.clone(), value)])
            .await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(changed)
    }
    .await;
    match done {
        Ok(_) => page::go(
            &inside.visitor,
            &format!(
                "{}{}",
                grid.address(),
                query.to(query.sort.as_deref(), query.filter.as_deref(), None)
            ),
        ),
        // What is wrong with the value, or with one of the records, is said in the panel.
        Err(e)
            if matches!(
                e.kind,
                ErrorKind::NotValid
                    | ErrorKind::Conflict
                    | ErrorKind::Forbidden
                    | ErrorKind::TooLarge
            ) =>
        {
            let problem = message(&e, l, &inside.visitor.request_id);
            let status =
                StatusCode::from_u16(e.kind.status()).unwrap_or(StatusCode::UNPROCESSABLE_ENTITY);
            fragment(
                status,
                bulk_panel(
                    &grid,
                    &query,
                    0,
                    (&change.field, &change.value),
                    Some(&problem),
                ),
            )
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

#[derive(Deserialize, Default)]
pub struct Confirmed {
    #[serde(default)]
    count: usize,
}

/// Deletes every record the view shows, with its filter and search: all
/// of them or none, and only if they are as many as the visitor confirmed.
pub async fn bulk_delete(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
    Query(query): Query<ViewQuery>,
    Query(confirmed): Query<Confirmed>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    grid.records.search(query.q.as_deref().unwrap_or(""));
    let l = grid.l();
    let done = async {
        let request = query.request(&grid.def)?;
        let deleted = grid
            .records
            .delete_all(&mut tx, &request, confirmed.count)
            .await;
        match deleted {
            Ok(n) => {
                tx.commit().await.map_err(Error::internal)?;
                Ok(Ok(n))
            }
            // The panel again, with the number the view shows now.
            Err(e) => {
                let count = grid.records.count_all(&mut tx, &request).await.unwrap_or(0);
                Ok::<_, Error>(Err((e, count)))
            }
        }
    }
    .await;
    match done {
        Ok(Ok(_)) => page::go(
            &inside.visitor,
            &format!(
                "{}{}",
                grid.address(),
                query.to(query.sort.as_deref(), query.filter.as_deref(), None)
            ),
        ),
        Ok(Err((e, count)))
            if matches!(
                e.kind,
                ErrorKind::Conflict | ErrorKind::Forbidden | ErrorKind::TooLarge
            ) =>
        {
            let problem = message(&e, l, &inside.visitor.request_id);
            let status = StatusCode::from_u16(e.kind.status()).unwrap_or(StatusCode::CONFLICT);
            fragment(
                status,
                bulk_panel(&grid, &query, count, ("", ""), Some(&problem)),
            )
        }
        Ok(Err((e, _))) | Err(e) => respond(&e, &inside.visitor),
    }
}

/// Deletes the records whose numbers the address names (`?id=…&id=…`):
/// all of them or none.
pub async fn delete_selected(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): TablePath,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    grid!(state, session, ws, app, table, "all" => inside, tx, grid);
    let back = pairs
        .iter()
        .find(|(name, _)| name == "back")
        .map_or("", |(_, v)| v.as_str());
    let done = async {
        let ids = pairs
            .iter()
            .filter(|(name, _)| name == "id")
            .map(|(_, value)| id(value))
            .collect::<Result<Vec<i64>, Error>>()?;
        if ids.is_empty() {
            return Err(Error::new(ErrorKind::BadRequest, "bulk.nothing_selected"));
        }
        grid.records.delete_many(&mut tx, &ids).await?;
        tx.commit().await.map_err(Error::internal)
    }
    .await;
    match done {
        Ok(()) => page::go(
            &inside.visitor,
            &back_to(&grid, back).unwrap_or_else(|| grid.address()),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}

#[derive(Deserialize, Default)]
pub struct Duplicating {
    /// Set: the copy takes along what the lists of the record hold.
    #[serde(default)]
    lists: Option<String>,
}

/// Makes a copy of a record and leads to it.
pub async fn duplicate(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, record)): ViewPath,
    axum::Form(how): axum::Form<Duplicating>,
) -> Response {
    grid!(state, session, ws, app, table, "all" => inside, tx, grid);
    let done = async {
        let copy = grid
            .records
            .duplicate(
                &mut tx,
                id(&record)?,
                how.lists.is_some(),
                grid.l(),
                zone(&inside),
            )
            .await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(copy.id)
    }
    .await;
    match done {
        Ok(copy) => page::go(&inside.visitor, &format!("{}/r/{copy}", grid.place.base())),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// The records of a view as a file (ADR 7): filter, order and search as
/// the address says them, the columns of the view, every record and not
/// only a page. Whoever reads the view may export it; it is written into
/// the audit log.
pub async fn export(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
    Query(query): Query<ViewQuery>,
    Query(wanted): Query<Exported>,
    RawQuery(raw): RawQuery,
) -> Response {
    use no50kyear_records::export::{EXPORT_DIRECT_MAX, Format, record_export};
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    grid.records.search(query.q.as_deref().unwrap_or(""));
    let written = async {
        let format = Format::parse(&wanted.format).ok_or_else(bad_request)?;
        let request = query.request(&grid.def)?;
        let sheet = grid
            .records
            .sheet(
                &mut tx,
                &request,
                &grid.columns,
                grid.l(),
                zone(&inside),
                EXPORT_DIRECT_MAX,
            )
            .await?;
        let bytes = sheet.write(format)?;
        record_export(&mut tx, inside.ws(), &table, format, sheet.rows.len()).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>((format, bytes))
    }
    .await;
    match written {
        Ok((format, bytes)) => {
            // Internal names: letters, digits and underscores.
            let name = format!("{table}-{view}.{}", format.extension());
            (
                StatusCode::OK,
                [
                    (
                        axum::http::header::CONTENT_TYPE,
                        format.content_type().to_string(),
                    ),
                    (
                        axum::http::header::CONTENT_DISPOSITION,
                        format!("attachment; filename=\"{name}\""),
                    ),
                    (
                        axum::http::header::X_CONTENT_TYPE_OPTIONS,
                        "nosniff".to_string(),
                    ),
                ],
                bytes,
            )
                .into_response()
        }
        // More records than a request writes: a page that offers to have
        // the file made by a job.
        Err(e) if e.code == "export.too_large" => {
            let title = i18n::t_with(
                grid.l(),
                "export.title",
                &[("table", grid.place.table.name.clone())],
            );
            let format = Format::parse(&wanted.format).unwrap_or(Format::Csv);
            inside.page(
                &title,
                Some(&app),
                export::offer(&inside, &grid, raw.as_deref(), format),
                None,
            )
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// The controls of a form in their places: as the saved layout puts them
/// — tabs, sections of columns, headings, separators — or, without one,
/// one under the other. A field the layout names and the visitor may not
/// read is simply not there; a field the layout leaves out is not shown.
fn arrange(
    layout: Option<&FormDef>,
    controls: &[(String, Markup)],
    lists: &[(String, Markup)],
    button: &dyn Fn(&str, &str) -> Markup,
    component: &dyn Fn(&str, &std::collections::BTreeMap<String, String>) -> Markup,
    embedded: &dyn Fn(&str) -> Markup,
    condition: &dyn Fn(&serde_json::Value) -> Option<String>,
) -> Markup {
    let Some(def) = layout else {
        return html! {
            @for (_, control) in controls { (control) }
            @for (_, list) in lists { (list) }
        };
    };
    let find = |all: &[(String, Markup)], name: &str| {
        all.iter()
            .find(|(n, _)| n == name)
            .map(|(_, markup)| markup.clone())
    };
    let tabbed = def.tabs.len() > 1;
    html! {
        div.nx-form-layout {
            @for (at, tab) in def.tabs.iter().enumerate() {
                @let sections = html! {
                    @for section in &tab.sections {
                        @let shown_if = section.visible_if.as_ref().and_then(condition);
                        fieldset.nx-form-section.nx-cond[shown_if.is_some()] data-columns=(section.columns) data-visible-if=[shown_if] {
                            @if !section.label.is_empty() { legend { (section.label) } }
                            @for item in &section.items {
                                @match item {
                                    FormItem::Field { field, width, .. } => {
                                        @if let Some(control) = find(controls, field) {
                                            div.nx-form-item data-span=(width) { (control) }
                                        }
                                    }
                                    FormItem::Links { field } => {
                                        @if let Some(list) = find(lists, field) {
                                            div.nx-form-item data-span=(section.columns) { (list) }
                                        }
                                    }
                                    FormItem::Embedded { field } => {
                                        div.nx-form-item data-span=(section.columns) { (embedded(field)) }
                                    }
                                    FormItem::Heading { text } => {
                                        h3.nx-form-heading data-span=(section.columns) { (text) }
                                    }
                                    FormItem::Separator => hr.nx-form-separator data-span=(section.columns);,
                                    FormItem::Button { label, script } => {
                                        div.nx-form-item data-span="1" { (button(label, script)) }
                                    }
                                    FormItem::Component { script, props } => {
                                        div.nx-form-item data-span=(section.columns) { (component(script, props)) }
                                    }
                                }
                            }
                        }
                    }
                };
                // Tabs without a script: of the parts with one name the browser keeps one open.
                @if tabbed {
                    details.nx-form-tab name="nx-form-tab" open[at == 0] {
                        summary { (tab.label) }
                        (sections)
                    }
                } @else {
                    (sections)
                }
            }
        }
    }
}

/// The editor of one cell for field types the grid script does not edit
/// itself: a control named `value`, which the script reads and sends
/// through the batch endpoint.
pub async fn editor(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, record, field)): Path<(String, String, String, String, String)>,
) -> Response {
    grid!(state, session, ws, app, table, "all" => inside, tx, grid);
    let l = grid.l();
    let found = async {
        let record = grid.records.get(&mut tx, id(&record)?).await?;
        let field = grid
            .columns
            .iter()
            .copied()
            .find(|f| f.internal_name == field)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "field.not_found"))?;
        if !grid.may_edit(field) {
            return Err(Error::new(ErrorKind::Forbidden, "field.not_writable"));
        }
        Ok((record, field))
    }
    .await;
    let (record, field) = match found {
        Ok(found) => found,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let value = record.value(field.id);
    let links = match (field.ty, value) {
        (FieldType::LinkOne, Value::Link(id)) => {
            grid.link_choices(&mut tx, field, &[*id], "").await
        }
        (FieldType::LinkOne, _) => grid.link_choices(&mut tx, field, &[], "").await,
        _ => Ok(Vec::new()),
    };
    let links = match links {
        Ok(links) => links,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let body = html! {
        @match field.ty {
            // The value of a linked record is its number: `#12`.
            FieldType::LinkOne => {
                @let chosen = value.to_text(l, zone(&inside));
                select name="value" aria-label=(field.name) {
                    option value="" selected[value.is_null()] { "" }
                    @for (id, label) in &links {
                        option value=(id) selected[*id == chosen] { (label) }
                    }
                }
            }
            FieldType::Bool => {
                select name="value" aria-label=(field.name) {
                    option value="" selected[value.is_null()] { "" }
                    option value="true" selected[value == &Value::Bool(true)] { (i18n::t(l, "field.yes")) }
                    option value="false" selected[value == &Value::Bool(false)] { (i18n::t(l, "field.no")) }
                }
            }
            FieldType::Multiline => {
                textarea name="value" rows="6" aria-label=(field.name) { (grid.text(field, value)) }
            }
            // The value of an option is its label: what is typed for it.
            FieldType::Choice => {
                @let chosen = grid.text(field, value);
                select name="value" aria-label=(field.name) {
                    option value="" selected[value.is_null()] { "" }
                    @for o in grid.choosable(field, value) {
                        option value=(o.label) selected[o.label == chosen] { (o.label) }
                    }
                }
            }
            FieldType::MultiChoice => {
                @let held: &[i32] = match value { Value::Choices(ids) => ids, _ => &[] };
                select name="value" multiple size="8" data-sep=(separator()) aria-label=(field.name) {
                    @for o in grid.choosable(field, value) {
                        option value=(o.label) selected[held.contains(&o.id)] { (o.label) }
                    }
                }
            }
            FieldType::User => {
                @let chosen = match value { Value::User(id) => id.to_string(), _ => String::new() };
                select name="value" aria-label=(field.name) {
                    @for (id, name) in grid.nameable(value) {
                        option value=(id) selected[id == chosen] { (name) }
                    }
                }
            }
            _ => {
                input type="text" name="value" value=(grid.text(field, value)) aria-label=(field.name);
            }
        }
    };
    fragment(StatusCode::OK, body)
}

// ---------------------------------------------------------------- the record form

/// The heading of a record: the heading of the page when the record is the
/// page, a second-level one in the panel beside a view.
fn record_heading(title: &str, visitor: &crate::session::Visitor) -> Markup {
    // An htmx request fills the panel; a plain one gets the record as the page.
    html! {
        @if visitor.htmx { h2 { (title) } } @else { h1 { (title) } }
    }
}

/// The name of the form control of a field. The prefix keeps field names
/// apart from the form's own controls (`rev`, `back`, the CSRF token).
fn control(field: &Field) -> String {
    format!("f.{}", field.internal_name)
}

/// The colours a colour field offers in the record form (any other can be
/// typed in a cell or sent through the API).
const PALETTE: [&str; 16] = [
    "#d93025", "#e8710a", "#f9ab00", "#188038", "#12857b", "#1a73e8", "#3949ab", "#8e24aa",
    "#d01884", "#795548", "#5f6368", "#000000", "#f28b82", "#fdd663", "#81c995", "#8ab4f8",
];

/// The colours the form offers: the palette, and the colour the record
/// holds if it is another.
fn palette(value: &str) -> Vec<(String, String, Markup)> {
    let mut offered: Vec<(String, String, Markup)> = PALETTE
        .iter()
        .map(|hex| (hex.to_string(), hex.to_string(), swatch(hex)))
        .collect();
    if !PALETTE.contains(&value) && no50kyear_core::value::is_color(value) {
        offered.push((value.to_string(), value.to_string(), swatch(value)));
    }
    offered
}

/// A square of a colour. Drawn, not styled: a colour of a record never
/// becomes CSS. `hex` is a checked colour (`value::is_color`).
fn swatch(hex: &str) -> Markup {
    html! {
        svg.nx-swatch viewBox="0 0 16 16" width="16" height="16" aria-hidden="true" {
            rect x="0.5" y="0.5" width="15" height="15" rx="3" fill=(hex) stroke="currentColor" stroke-opacity="0.3" {}
        }
    }
}

/// An icon of the fixed set, drawn in the colour of the text.
pub(crate) fn icon(name: &str) -> Markup {
    html! {
        @if let Some(path) = no50kyear_core::icon::path(name) {
            svg.nx-icon viewBox="0 0 24 24" width="18" height="18" aria-hidden="true"
              fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" {
                path d=(path) {}
            }
        }
    }
}

/// A choice among drawn things (colours, icons): one radio button each,
/// "none" first, and what the record holds if it is not among them.
fn pictures(
    label: &str,
    name: &str,
    none: &str,
    offered: &[(String, String, Markup)],
    value: &str,
    problems: &page::Problems,
) -> Markup {
    let problem = problems.field(name);
    html! {
        fieldset.nx-field.nx-pictures aria-invalid=[problem.map(|_| "true")] {
            legend.nx-field-label { (label) }
            label.nx-picture title=(none) {
                input type="radio" name=(name) value="" checked[value.is_empty()];
                span.nx-picture-none { (none) }
            }
            @for (sent, title, drawn) in offered {
                label.nx-picture title=(title) {
                    input type="radio" name=(name) value=(sent) checked[sent == value] aria-label=(title);
                    (drawn)
                }
            }
            @if let Some(problem) = problem {
                span.nx-field-error role="alert" { (problem) }
            }
        }
    }
}

/// The conditions the layout gives a field: (shown if, changed if).
fn layout_conditions<'d>(
    layout: Option<&'d FormDef>,
    name: &str,
) -> (Option<&'d serde_json::Value>, Option<&'d serde_json::Value>) {
    layout
        .into_iter()
        .flat_map(|def| &def.tabs)
        .flat_map(|tab| &tab.sections)
        .flat_map(|section| section.items.iter().map(move |item| (section, item)))
        .find_map(|(section, item)| match item {
            FormItem::Field {
                field,
                visible_if,
                editable_if,
                ..
            } if field == name => Some((
                visible_if.as_ref(),
                editable_if.as_ref(),
                section.visible_if.as_ref(),
            )),
            _ => None,
        })
        .map_or((None, None), |(visible, editable, section)| {
            // A field of a hidden section is hidden; the server holds both.
            (visible.or(section), editable)
        })
}

/// The condition of the section a field stands in, if it has one.
fn section_condition<'d>(layout: Option<&'d FormDef>, name: &str) -> Option<&'d serde_json::Value> {
    layout
        .into_iter()
        .flat_map(|def| &def.tabs)
        .flat_map(|tab| &tab.sections)
        .find(|section| {
            section
                .items
                .iter()
                .any(|item| matches!(item, FormItem::Field { field, .. } if field == name))
        })
        .and_then(|section| section.visible_if.as_ref())
}

/// A condition of the layout as the script of the form reads it: which
/// control, which test, and the value as that control holds it (an option
/// by its label, a date in ISO form). The server decides again on save.
fn client_condition(grid: &Grid, condition: &serde_json::Value) -> Option<String> {
    let filter = grid.records.simple_filter(condition)?;
    let test = TESTS.iter().find(|(t, _)| *t == filter.test)?.1;
    let kind = match filter.field.ty {
        FieldType::Number => "number",
        FieldType::Date | FieldType::Time | FieldType::Datetime => "iso",
        _ => "text",
    };
    let value = if filter.value.is_null() {
        String::new()
    } else {
        control_value(grid, filter.field, &filter.value)
    };
    Some(
        serde_json::json!({
            "c": control(filter.field),
            "t": test,
            "v": value,
            "k": kind,
            "d": if grid.l() == Locale::De { "," } else { "." },
        })
        .to_string(),
    )
}

/// The values a form sends, held to the conditions of the layout (plan
/// 5.3) for the record as it will be: a field that is not shown keeps what
/// it holds; a field that may not be changed now is refused if changed.
fn held_to_layout(
    grid: &Grid,
    current: Option<&Record>,
    values: Vec<(String, Value)>,
) -> Result<Vec<(String, Value)>, Error> {
    let layout = grid
        .inside()
        .catalog
        .form_for(grid.place.table.id, &grid.inside().membership.role_tokens)
        .map(|(_, def)| def);
    let Some(layout) = layout else {
        return Ok(values);
    };
    let readable = grid.records.readable();
    let table = grid.place.table.internal_name.clone();
    let mut types = no50kyear_core::expr::Types::new();
    let mut record = no50kyear_core::expr::Record::default();
    let own = types.entry(table.clone()).or_default();
    for field in &readable {
        let Some(ty) = no50kyear_core::expr::Ty::of(field.ty) else {
            continue;
        };
        own.insert(
            field.internal_name.clone(),
            no50kyear_core::expr::FieldType { ty, target: None },
        );
        let value = values
            .iter()
            .find(|(n, _)| n == &field.internal_name)
            .map(|(_, v)| v.clone())
            .or_else(|| current.map(|r| r.value(field.id).clone()))
            .unwrap_or(Value::Null);
        record
            .fields
            .insert(field.internal_name.clone(), value.to_json());
    }
    let zone = zone(grid.inside());
    let now = chrono::Utc::now();
    let ctx = no50kyear_core::expr::Ctx {
        user: grid.inside().principal.user_id.to_string(),
        roles: Vec::new(),
        today: now.with_timezone(&zone).date_naive().to_string(),
        now: now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        tz: zone.to_string(),
    };
    let eval = no50kyear_core::expr::Eval {
        types: &types,
        ctx: &ctx,
    };
    // A condition that cannot be decided does not stand in the way.
    let holds = |c: &serde_json::Value| {
        serde_json::from_value::<no50kyear_core::expr::Expr>(c.clone())
            .ok()
            .and_then(|e| eval.eval(&e, &record, &table).ok())
            .unwrap_or(true)
    };
    let mut kept = Vec::with_capacity(values.len());
    let mut problems = Vec::new();
    for (name, value) in values {
        let (visible, editable) = layout_conditions(Some(&layout), &name);
        let section = section_condition(Some(&layout), &name);
        if visible.is_some_and(|c| !holds(c)) || section.is_some_and(|c| !holds(c)) {
            continue;
        }
        let before = current
            .and_then(|r| {
                readable
                    .iter()
                    .find(|f| f.internal_name == name)
                    .map(|f| r.value(f.id).clone())
            })
            .unwrap_or(Value::Null);
        if editable.is_some_and(|c| !holds(c)) && value != before {
            problems.push(no50kyear_core::FieldError::new(
                name.clone(),
                "field.not_changeable_now",
            ));
            continue;
        }
        kept.push((name, value));
    }
    if problems.is_empty() {
        Ok(kept)
    } else {
        Err(Error::not_valid(problems))
    }
}

/// A value as the form control of its type wants it: the browser's date,
/// time and date-time inputs speak ISO, whatever the language; an option
/// is its label, a user their id.
fn control_value(grid: &Grid, field: &Field, value: &Value) -> String {
    let zone = zone(grid.inside());
    match value {
        Value::Date(d) => d.format("%Y-%m-%d").to_string(),
        Value::Time(t) => t.format("%H:%M").to_string(),
        Value::Instant(t) => t.with_timezone(&zone).format("%Y-%m-%dT%H:%M").to_string(),
        Value::Bool(b) => b.to_string(),
        Value::User(id) => id.to_string(),
        Value::Link(id) => format!("#{id}"),
        // The number of the document, which the upload control keeps hidden.
        Value::File(id) => id.to_string(),
        Value::Files(ids) => ids
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(&separator()),
        Value::Records(ids) => ids
            .iter()
            .map(|id| format!("#{id}"))
            .collect::<Vec<_>>()
            .join(&separator()),
        // The HTML, for the editor.
        Value::Text(html) if field.ty == FieldType::RichText => html.clone(),
        // The name, which the radio buttons send.
        Value::Text(name) if field.ty == FieldType::Icon => name.clone(),
        other => grid.text(field, other),
    }
}

/// What a form sent for a control. A group of check boxes sends one entry
/// for each box that is ticked; together they are the text of the value.
fn typed_text(typed: &[(String, String)], name: &str) -> Option<String> {
    let mut all = typed.iter().filter(|(n, _)| n == name).peekable();
    all.peek()?;
    Some(
        all.map(|(_, text)| text.trim())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join(&separator()),
    )
}

/// What a record is called in headings: its first one-line text, or its number.
fn record_title(grid: &Grid, record: Option<&Record>) -> String {
    let l = grid.l();
    let Some(record) = record else {
        return i18n::t(l, "record.new");
    };
    grid.records
        .readable()
        .iter()
        .filter(|f| f.ty == FieldType::Text)
        .find_map(|f| match record.value(f.id) {
            Value::Text(text) => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_else(|| i18n::t_with(l, "record.title", &[("id", record.id.to_string())]))
}

/// The form of one record, for the panel: every readable field in the
/// order of the catalog, saved as a whole with the revision it was read
/// with. `typed` is what came with a refused submission, to show it again.
fn record_panel(
    grid: &Grid,
    record: Option<&Record>,
    typed: &[(String, String)],
    problems: &page::Problems,
    back: &str,
) -> Markup {
    let inside = grid.inside();
    let l = grid.l();
    let zone = zone(inside);
    let base = grid.place.base();
    let fields = grid.records.readable();
    let empty = Value::Null;
    let may_save = match record {
        Some(_) => grid.records.may(Action::Edit),
        None => grid.records.may(Action::Create),
    };
    let yes_no = vec![
        (String::new(), String::new()),
        ("true".to_string(), i18n::t(l, "field.yes")),
        ("false".to_string(), i18n::t(l, "field.no")),
    ];
    let close = if back.is_empty() {
        grid.address()
    } else {
        back.to_string()
    };
    // Beside a view (there is a way back to it) the record is a panel; alone it is the page.
    let title = record_title(grid, record);
    let heading = if back.is_empty() {
        record_heading(&title, &inside.visitor)
    } else {
        html! { h2 { (title) } }
    };
    let shown = |field: &Field| -> String {
        let name = control(field);
        match typed_text(typed, &name) {
            Some(text) => text,
            None => record.map_or(String::new(), |r| {
                control_value(grid, field, r.value(field.id))
            }),
        }
    };
    // A location has three inputs: what was typed in them, or the value.
    let place_parts = |field: &Field| -> [String; 3] {
        let name = control(field);
        let [lat, lon] = coordinate_controls(&name);
        if [&name, &lat, &lon]
            .iter()
            .any(|n| typed.iter().any(|(t, _)| t == *n))
        {
            return [&name, &lat, &lon].map(|n| typed_value(typed, n).to_string());
        }
        match record.map(|r| r.value(field.id)) {
            Some(Value::Location(place)) => [
                place.address.clone().unwrap_or_default(),
                place.point.map(|p| p.lat.to_string()).unwrap_or_default(),
                place.point.map(|p| p.lon.to_string()).unwrap_or_default(),
            ],
            _ => Default::default(),
        }
    };
    // An appointment has two inputs: what was typed in them, or its ends
    // as the browser's inputs speak them.
    let span_parts = |field: &Field| -> [String; 2] {
        let name = control(field);
        let end = end_control(&name);
        if [&name, &end]
            .iter()
            .any(|n| typed.iter().any(|(t, _)| t == *n))
        {
            return [&name, &end].map(|n| typed_value(typed, n).to_string());
        }
        match record.map(|r| r.value(field.id)) {
            Some(Value::Span(start, end)) => {
                [start, end].map(|t| t.with_timezone(&zone).format("%Y-%m-%dT%H:%M").to_string())
            }
            _ => Default::default(),
        }
    };
    // The saved layout of the form, if the table has one this release reads.
    let layout = inside
        .catalog
        .form_for(grid.place.table.id, &inside.membership.role_tokens)
        .map(|(_, def)| def);
    // What the layout says about a field: another label, "not changed here".
    let laid = |name: &str| -> (Option<String>, bool) {
        layout
            .iter()
            .flat_map(|def| &def.tabs)
            .flat_map(|tab| &tab.sections)
            .flat_map(|section| &section.items)
            .find_map(|item| match item {
                FormItem::Field {
                    field,
                    label,
                    read_only,
                    ..
                } if field == name => Some((label.clone(), *read_only)),
                _ => None,
            })
            .unwrap_or((None, false))
    };
    let mut controls: Vec<(String, Markup)> = Vec::new();
    for field in &fields {
        let (label, fixed) = laid(&field.internal_name);
        let renamed;
        let field: &Field = match label {
            Some(label) => {
                renamed = Field {
                    name: label,
                    ..(**field).clone()
                };
                &renamed
            }
            None => field,
        };
        controls.push((field.internal_name.clone(), html! {
            @let name = control(field);
            @let value = shown(field);
            @if !may_save || fixed || !grid.records.may_write(field) {
                // Not to be changed by this user: the value as text.
                div.nx-field {
                    span.nx-field-label { (field.name) }
                    span.nx-field-value data-f=(field.internal_name) {
                        @match record.map(|r| r.value(field.id)) {
                            None => {},
                            Some(Value::Bool(true)) => (i18n::t(l, "field.yes")),
                            Some(Value::Bool(false)) => (i18n::t(l, "field.no")),
                            // Clean when it was written; cleaned again before it is shown.
                            Some(Value::Text(html)) if field.ty == FieldType::RichText => {
                                div.nx-rich-view { (maud::PreEscaped(no50kyear_core::rich::clean(html))) }
                            }
                            Some(other) => (grid.display(field, other)),
                        }
                    }
                }
            } @else {
                @match field.ty {
                    FieldType::Multiline => (page::textarea(&field.name, &name, &value, field.required, problems)),
                    FieldType::RichText => (rich_editor(l, &field.name, &name, &value, field.required, problems)),
                    FieldType::Appointment => (appointment_control(l, &field.name, &name, &span_parts(field), field.required, problems)),
                    FieldType::Location => (location_control(l, &field.name, &name, &place_parts(field), field.required, problems, inside.map.as_deref())),
                    FieldType::Bool => (page::select(&field.name, &name, &yes_no, &value, problems)),
                    FieldType::Date => (page::field(&field.name, &name, "date", &value, field.required, problems)),
                    FieldType::Time => (page::field(&field.name, &name, "time", &value, field.required, problems)),
                    FieldType::Datetime => (page::field(&field.name, &name, "datetime-local", &value, field.required, problems)),
                    FieldType::Email => (page::field(&field.name, &name, "email", &value, field.required, problems)),
                    FieldType::Phone => (page::field(&field.name, &name, "tel", &value, field.required, problems)),
                    FieldType::Color => {
                        @let offered: Vec<(String, String, Markup)> = palette(&value);
                        (pictures(&field.name, &name, &i18n::t(l, "color.none"), &offered, &value, problems))
                    }
                    FieldType::Icon => {
                        @let offered: Vec<(String, String, Markup)> = no50kyear_core::icon::ICONS.iter()
                            .map(|(n, _)| (n.to_string(), no50kyear_core::icon::label(l, n), icon(n))).collect();
                        (pictures(&field.name, &name, &i18n::t(l, "icon.none"), &offered, &value, problems))
                    }
                    FieldType::Choice => {
                        @let held = record.map_or(&empty, |r| r.value(field.id));
                        @let options: Vec<(String, String)> = std::iter::once((String::new(), String::new()))
                            .chain(grid.choosable(field, held).iter().map(|o| (o.label.clone(), o.label.clone()))).collect();
                        (page::select(&field.name, &name, &options, &value, problems))
                    }
                    FieldType::MultiChoice => {
                        @let held = record.map_or(&empty, |r| r.value(field.id));
                        @let chosen: Vec<&str> = value.split(CHOICE_SEPARATOR).map(str::trim).collect();
                        @let options: Vec<(String, bool)> = grid.choosable(field, held).iter()
                            .map(|o| (o.label.clone(), chosen.contains(&o.label.as_str()))).collect();
                        (page::checks(&field.name, &name, &options, problems))
                    }
                    FieldType::User => {
                        @let held = record.map_or(&empty, |r| r.value(field.id));
                        (page::select(&field.name, &name, &grid.nameable(held), &value, problems))
                    }
                    // The control holds the number of a document. Choosing a file
                    // uploads it (assets/js/files.js) and puts its number there;
                    // saving the form puts it into the record.
                    FieldType::File => {
                        @let held = value.parse::<i64>().ok().map(Value::File);
                        div.nx-field.nx-file-control data-upload={ "/w/" (inside.ws()) "/files" }
                          data-msg-failed=(i18n::t(l, "file.upload_failed")) {
                            span.nx-field-label { (field.name) }
                            input type="hidden" name=(name) value=(value);
                            span.nx-file-shown {
                                @if let Some(held) = &held { (grid.display(field, held)) }
                            }
                            input type="file" aria-label=(field.name)
                              aria-invalid=[problems.field(&name).map(|_| "true")];
                            button type="button" data-file-clear { (i18n::t(l, "file.remove")) }
                            span.nx-file-message.nx-field-error role="alert" {}
                            @if let Some(problem) = problems.field(&name) {
                                span.nx-field-error role="alert" { (problem) }
                            }
                        }
                    }
                    // The same control with `data-many`: each chosen file is added
                    // to the numbers the control holds, each can be taken out again.
                    FieldType::Files => {
                        @let held: Vec<i64> = value.split(CHOICE_SEPARATOR)
                            .filter_map(|part| part.trim().parse().ok()).collect();
                        div.nx-field.nx-file-control data-many data-sep=(separator())
                          data-upload={ "/w/" (inside.ws()) "/files" }
                          data-msg-failed=(i18n::t(l, "file.upload_failed")) {
                            span.nx-field-label { (field.name) }
                            input type="hidden" name=(name) value=(value);
                            span.nx-file-shown {
                                @for id in &held {
                                    span.nx-file-item data-item=(id) {
                                        (grid.display(field, &Value::File(*id)))
                                        button type="button" data-file-drop aria-label=(i18n::t(l, "file.remove")) { "×" }
                                    }
                                }
                            }
                            input type="file" multiple aria-label=(field.name)
                              aria-invalid=[problems.field(&name).map(|_| "true")];
                            // What a new file gets beside it, for the script to copy.
                            template { button type="button" data-file-drop aria-label=(i18n::t(l, "file.remove")) { "×" } }
                            span.nx-file-message.nx-field-error role="alert" {}
                            @if let Some(problem) = problems.field(&name) {
                                span.nx-field-error role="alert" { (problem) }
                            }
                        }
                    }
                    // A pad to draw on (assets/js/signature.js): what is drawn is
                    // uploaded as a PNG, and its number goes into the hidden control.
                    FieldType::Signature => {
                        @let held = value.parse::<i64>().ok().map(Value::File);
                        fieldset.nx-field.nx-signature data-upload={ "/w/" (inside.ws()) "/files" }
                          data-msg-failed=(i18n::t(l, "file.upload_failed"))
                          aria-invalid=[problems.field(&name).map(|_| "true")] {
                            legend.nx-field-label { (field.name) }
                            input type="hidden" name=(name) value=(value);
                            @if let Some(held) = &held {
                                span.nx-signature-held { (grid.display(field, held)) }
                            }
                            canvas.nx-signature-pad role="img" aria-label=(i18n::t_with(l, "signature.pad", &[("field", field.name.clone())])) {}
                            button type="button" data-signature-clear { (i18n::t(l, "signature.clear")) }
                            span.nx-file-message.nx-field-error role="alert" {}
                            @if let Some(problem) = problems.field(&name) {
                                span.nx-field-error role="alert" { (problem) }
                            }
                        }
                    }
                    FieldType::DynamicChoice => {
                        @let options: Vec<(String, String)> = std::iter::once((String::new(), String::new()))
                            .chain(grid.choices.get(&field.id).cloned().unwrap_or_default()).collect();
                        (page::select(&field.name, &name, &options, &value, problems))
                    }
                    FieldType::DynamicMultiChoice => {
                        @let chosen: Vec<String> = value.split(CHOICE_SEPARATOR).map(|t| t.trim().to_string()).collect();
                        label.nx-field {
                            span.nx-field-label { (field.name) }
                            input type="hidden" name=(name) value="";
                            select name=(name) multiple size="6" aria-invalid=[problems.field(&name).map(|_| "true")] {
                                @for (value, label) in grid.choices.get(&field.id).map_or(&[][..], Vec::as_slice) {
                                    option value=(value) selected[chosen.contains(value)] { (label) }
                                }
                            }
                            @if let Some(problem) = problems.field(&name) {
                                span.nx-field-error role="alert" { (problem) }
                            }
                        }
                    }
                    FieldType::LinkOne => {
                        @let options: Vec<(String, String)> = std::iter::once((String::new(), String::new()))
                            .chain(grid.choices.get(&field.id).cloned().unwrap_or_default()).collect();
                        // The search fills the select with the records that match.
                        div.nx-link-picker {
                            (page::select(&field.name, &name, &options, &value, problems))
                            input.nx-link-search type="search" name="q" autocomplete="off"
                              placeholder=(i18n::t(l, "form.search")) aria-label=(i18n::t_with(l, "form.search_in", &[("field", field.name.clone())]))
                              hx-get={ (base) "/pick/" (field.internal_name) } hx-trigger="input changed delay:300ms"
                              hx-target="previous select" hx-swap="innerHTML";
                        }
                    }
                    _ => (page::field(&field.name, &name, "text", &value, field.required, problems)),
                }
            }
        }));
    }
    // Conditions of the layout (plan 5.3): the control says when it is
    // shown and when it may be changed, for `assets/js/conditions.js`.
    let controls: Vec<(String, Markup)> = controls
        .into_iter()
        .map(|(name, markup)| {
            let (visible, editable) = layout_conditions(layout.as_ref(), &name);
            if visible.is_none() && editable.is_none() {
                return (name, markup);
            }
            let client = |c: Option<&serde_json::Value>| c.and_then(|c| client_condition(grid, c));
            let wrapped = html! {
                div.nx-cond data-visible-if=[client(visible)] data-editable-if=[client(editable)] { (markup) }
            };
            (name, wrapped)
        })
        .collect();
    // The lists of links: the records joined with this one are a control of
    // the form; the records that link here are shown, and lead to themselves.
    let lists = grid.records.link_lists();
    let mut list_controls: Vec<(String, Markup)> = Vec::new();
    for field in &lists {
        list_controls.push((field.internal_name.clone(), html! {
            @if grid.records.is_set(field) && may_save && grid.records.may_write(field) {
                @let name = control(field);
                @let chosen: Vec<String> = match typed_text(typed, &name) {
                    Some(text) => text.split(CHOICE_SEPARATOR).map(|t| t.trim().to_string()).collect(),
                    None => grid.lists.get(&field.id).map(|all| all.iter().map(|(id, _)| format!("#{id}")).collect()).unwrap_or_default(),
                };
                label.nx-field {
                    span.nx-field-label { (field.name) }
                    input type="hidden" name=(name) value="";
                    select name=(name) multiple size="6" aria-invalid=[problems.field(&name).map(|_| "true")] {
                        @for (value, label) in grid.choices.get(&field.id).map_or(&[][..], Vec::as_slice) {
                            option value=(value) selected[chosen.contains(value)] { (label) }
                        }
                    }
                    @if let Some(problem) = problems.field(&name) {
                        span.nx-field-error role="alert" { (problem) }
                    }
                }
            }
        }));
    }
    // The lists that are shown, not chosen: the records that link here.
    let mut linked_controls: Vec<(String, Markup)> = Vec::new();
    for field in &lists {
        linked_controls.push((field.internal_name.clone(), html! {
            @if record.is_some() && !(grid.records.is_set(field) && may_save && grid.records.may_write(field)) {
                @let target = grid.linked_table(field);
                div.nx-field.nx-linked data-f=(field.internal_name) {
                    span.nx-field-label { (field.name) }
                    @let all = grid.lists.get(&field.id).map_or(&[][..], Vec::as_slice);
                    // The records that link here, as a small grid with a few of
                    // their fields: loaded into this place. What stands here
                    // until then, and without script, is the list of their labels.
                    @let list = record.filter(|_| !grid.records.is_set(field))
                        .map(|r| format!("{base}/r/{}/list/{}", r.id, field.internal_name));
                    // Into itself: the form around it swaps the whole panel.
                    div.nx-linked-list hx-get=[list.as_ref()] hx-trigger=[list.as_ref().map(|_| "load")]
                      hx-target=[list.as_ref().map(|_| "this")] hx-swap=[list.as_ref().map(|_| "innerHTML")] {
                    @if all.is_empty() {
                        span.nx-note { (i18n::t(l, "record.no_links")) }
                    }
                    ul {
                        @for (id, label) in all {
                            @let text = if label.is_empty() { format!("#{id}") } else { label.clone() };
                            li {
                                @match target.and_then(|t| grid.record_address(t, *id)) {
                                    Some(address) => a.nx-link href=(address) { (text) },
                                    None => (text),
                                }
                            }
                        }
                    }
                    }
                }
            }
        }));
    }
    // A list is one thing in a layout, whichever of the two it is.
    let list_controls: Vec<(String, Markup)> = list_controls
        .into_iter()
        .zip(linked_controls)
        .map(|((name, chosen), (_, shown))| (name, html! { (chosen) (shown) }))
        .collect();
    // A button of the layout runs a script with this record (plan 5.5).
    let button = |label: &str, script: &str| {
        crate::scripts::button(
            grid.inside(),
            grid.place.app,
            &grid.place.table.internal_name,
            label,
            script,
            record.map(|r| r.id),
            None,
        )
    };
    let component = |script: &str, props: &std::collections::BTreeMap<String, String>| {
        crate::components::custom(
            grid.inside(),
            grid.place.app,
            script,
            props,
            Some(&grid.place.table.internal_name),
            record.map(|r| r.id),
        )
    };
    // A linked record shown in the form (release 1.2): its card, loaded
    // into its place as the visitor reads it.
    let embedded = |name: &str| -> Markup {
        let Some(field) = grid
            .records
            .readable()
            .into_iter()
            .find(|f| f.internal_name == name && f.ty == FieldType::LinkOne)
        else {
            return html! {};
        };
        let target = grid.linked_table(field);
        let linked = record.and_then(|r| match r.value(field.id) {
            Value::Link(id) => Some(*id),
            _ => None,
        });
        let card = target
            .zip(linked)
            .and_then(|(t, id)| grid.record_address(t, id))
            .map(|a| format!("{a}/card"));
        html! {
            div.nx-field.nx-embedded data-f=(field.internal_name) {
                span.nx-field-label { (field.name) }
                @match card {
                    Some(card) => div.nx-embedded-card hx-get=(card) hx-trigger="load" hx-target="this" hx-swap="innerHTML" {},
                    None => span.nx-note { (i18n::t(l, "record.no_links")) },
                }
            }
        }
    };
    let condition = |c: &serde_json::Value| client_condition(grid, c);
    let inputs = arrange(
        layout.as_ref(),
        &controls,
        &list_controls,
        &button,
        &component,
        &embedded,
        &condition,
    );
    html! {
        section.nx-panel-body #nx-record {
            header.nx-panel-head {
                (heading)
                a.nx-panel-close href=(close) { (i18n::t(l, "form.close")) }
            }
            @if let Some(r) = record { (record_tabs(grid, r.id, back, false)) }
            @if let Some(r) = record {
                // Shown by the page's script when the record changes
                // elsewhere while this form is open (assets/js/live.js).
                @let again = format!("{}/r/{}", grid.address(), r.id);
                p.nx-note #nx-live-record role="status" hidden data-record=(r.id) data-rev=(r.rev) {
                    (i18n::t(l, "live.record_changed")) " "
                    a href=(again) hx-get=(again) hx-target="#nx-panel" { (i18n::t(l, "live.record_reload")) }
                }
            }
            @if may_save {
                @let address = match record {
                    Some(r) => format!("{base}/r/{}", r.id),
                    None => format!("{base}/records?view={}", grid.view.internal_name),
                };
                form.nx-form hx-patch=[record.map(|_| address.clone())] hx-post=[record.is_none().then(|| address.clone())]
                  hx-target="#nx-record" hx-swap="outerHTML" {
                    (page::form_start(&inside.principal.csrf(), problems))
                    input type="hidden" name="_form" value="1";
                    input type="hidden" name="back" value=(back);
                    @if let Some(r) = record {
                        // The revision the form was filled from: a save with an older one is refused.
                        input type="hidden" name="rev" value=(typed.iter().find(|(n, _)| n == "rev").map_or(r.rev.to_string(), |(_, v)| v.clone()));
                    }
                    (inputs)
                    button type="submit" { (i18n::t(l, "form.save")) }
                }
            } @else {
                div.nx-form { (inputs) }
            }
            @if let Some(r) = record {
                p.nx-note {
                    (i18n::t_with(l, "record.changed", &[("when", no50kyear_core::format::instant(l, r.updated_at, zone))]))
                }
                (print::links(grid, r.id))
                @if grid.records.may(Action::Create) {
                    form.nx-form.nx-duplicate hx-post={ (base) "/r/" (r.id) "/duplicate" } {
                        @if !lists.is_empty() {
                            label.nx-check {
                                input type="checkbox" name="lists" value="1";
                                span { (i18n::t(l, "record.duplicate_lists")) }
                            }
                        }
                        button type="submit" { (i18n::t(l, "record.duplicate")) }
                    }
                }
                @if grid.records.may(Action::Delete) {
                    form.nx-form hx-delete={ (base) "/r/" (r.id) "?rev=" (r.rev) "&back=" (page::encode(&close)) }
                      hx-confirm=(i18n::t(l, "view.delete_confirm")) {
                        button.nx-danger type="submit" { (i18n::t(l, "view.delete_record")) }
                    }
                }
                // The comments (plan 5.6), fetched by themselves.
                div #nx-comments hx-get={ (base) "/r/" (r.id) "/comments" } hx-trigger="load" hx-target="this" hx-swap="outerHTML" {}
            }
        }
    }
}

/// The record of an address: a number, or `new` for the form of a new one.
async fn record_of(
    grid: &Grid<'_>,
    tx: &mut Transaction<'static, Postgres>,
    segment: &str,
) -> Result<Option<Record>, Error> {
    if segment == "new" {
        if !grid.records.may(Action::Create) {
            return Err(Error::new(ErrorKind::Forbidden, "record.forbidden"));
        }
        return Ok(None);
    }
    Ok(Some(grid.records.get(tx, id(segment)?).await?))
}

/// The view with one record open in the panel; for an htmx request that
/// targets the panel, the panel alone.
pub async fn show_record(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view, record)): Path<(String, String, String, String, String)>,
    Query(query): Query<ViewQuery>,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    grid.records.search(query.q.as_deref().unwrap_or(""));
    // A new record can come with values in its address (`f.<field>=…`, as
    // the form would send them): the link of a record that is added from
    // the list of another one. They are only what the form shows first.
    let given: Vec<(String, String)> = if record == "new" {
        pairs
            .iter()
            .filter(|(name, _)| name.starts_with("f."))
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    let read = async {
        let record = record_of(&grid, &mut tx, &record).await?;
        let request = query.request(&grid.def)?;
        let filter = request
            .filter
            .as_ref()
            .and_then(|expr| grid.records.simple_filter(expr));
        let page = grid.records.page(&mut tx, &request).await?;
        Ok::<_, Error>((record, filter, page))
    }
    .await;
    let (record, filter, page) = match read {
        Ok(read) => read,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let shown: Vec<&Record> = page.records.iter().collect();
    let prepared = async {
        grid.name_links(&mut tx, &shown).await?;
        grid.prepare_form(&mut tx, record.as_ref()).await?;
        // A linked record that is given must be among those the control offers.
        for field in grid.records.readable() {
            let held: Vec<i64> = given
                .iter()
                .filter(|(name, _)| field.ty == FieldType::LinkOne && *name == control(field))
                .filter_map(|(_, value)| value.strip_prefix('#')?.parse().ok())
                .collect();
            if !held.is_empty() {
                let choices = grid.link_choices(&mut tx, field, &held, "").await?;
                grid.choices.insert(field.id, choices);
            }
        }
        Ok::<_, Error>(())
    }
    .await;
    if let Err(e) = prepared {
        return respond(&e, &inside.visitor);
    }
    // Where the form leads when it is saved or closed: the view, or —
    // for a record added from another one — that record, in this workspace.
    let within = format!("/w/{}/", inside.ws());
    let back = match pairs.iter().find(|(name, _)| name == "back") {
        Some((_, to)) if record.is_none() && to.starts_with(&within) && !to.contains("//") => {
            to.clone()
        }
        _ => format!(
            "{}{}",
            grid.address(),
            query.to(query.sort.as_deref(), query.filter.as_deref(), None)
        ),
    };
    let panel = record_panel(
        &grid,
        record.as_ref(),
        &given,
        &page::Problems::none(),
        &back,
    );
    // Behind the panel: the view as it is, a grid, a board or a calendar.
    let board = match made(&mut grid, &mut tx, &query).await {
        Ok(made) => made,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let body = content(
        &grid,
        &query,
        filter.as_ref(),
        match &board {
            Some(board) => Body::Made(board),
            None => Body::Rows(&page.records, page.next.as_deref()),
        },
    );
    inside.page(
        &record_title(&grid, record.as_ref()),
        Some(&app),
        body,
        Some(panel),
    )
}

/// The record on a page of its own (ADR 7: `…/t/{table}/r/{record}`).
pub async fn record(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, record)): ViewPath,
) -> Response {
    grid!(state, session, ws, app, table, "all" => inside, tx, grid);
    let record = match record_of(&grid, &mut tx, &record).await {
        Ok(record) => record,
        Err(e) => return respond(&e, &inside.visitor),
    };
    if let Err(e) = grid.prepare_form(&mut tx, record.as_ref()).await {
        return respond(&e, &inside.visitor);
    }
    let body = record_panel(&grid, record.as_ref(), &[], &page::Problems::none(), "");
    inside.page(
        &record_title(&grid, record.as_ref()),
        Some(&app),
        body,
        None,
    )
}

/// Most records the small grid of a list shows.
const LIST_SHOWN: u32 = 50;
/// Most fields of them it shows.
const LIST_FIELDS: usize = 4;

/// The records that link to a record, as a small grid (`…/r/{record}/list/{field}`):
/// a few of their fields — the first of their table's view the visitor
/// reads, without the link back — each record leading to itself, and a
/// link that opens a new record of that table with the link filled in.
/// Read as the visitor, through the table of those records: its rules and
/// field permissions hold. A fragment of the record form.
pub async fn linked_list(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, record, field)): Path<(String, String, String, String, String)>,
) -> Response {
    grid!(state, session, ws, app, table, "all" => inside, tx, grid);
    let l = grid.l();
    let found = async {
        let missing = || Error::new(ErrorKind::NotFound, "field.not_found");
        let record = record_of(&grid, &mut tx, &record)
            .await?
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "record.not_found"))?;
        // A list of the records that link here: not a set that is chosen.
        let list = grid
            .records
            .link_lists()
            .into_iter()
            .find(|f| f.internal_name == field && !grid.records.is_set(f))
            .ok_or_else(missing)?;
        let target = grid.linked_table(list).ok_or_else(missing)?;
        let holder = inside.catalog.other_side(list).ok_or_else(missing)?;
        let target_app = inside
            .catalog
            .apps()
            .iter()
            .find(|a| a.id == target.app_id)
            .ok_or_else(missing)?;
        Ok::<_, Error>((record, target, holder, target_app.internal_name.clone()))
    }
    .await;
    let (record, target, holder, target_app) = match found {
        Ok(found) => found,
        Err(e) => return respond(&e, &inside.visitor),
    };
    // The table of the linking records, as the visitor may use it. An app
    // that is closed to them answers as a table that is not there.
    let mut linking =
        match Grid::open(&inside, &mut tx, &target_app, &target.internal_name, "all").await {
            Ok(linking) => linking,
            Err(answer) => return *answer,
        };
    let filter = no50kyear_query::Filter {
        field: holder,
        test: no50kyear_query::Test::Eq,
        value: Value::Link(record.id),
        ci: false,
    }
    .to_ast();
    let read = async {
        let page = linking
            .records
            .page(
                &mut tx,
                &PageRequest {
                    filter: Some(filter.clone()),
                    limit: LIST_SHOWN,
                    ..PageRequest::default()
                },
            )
            .await?;
        let shown: Vec<&Record> = page.records.iter().collect();
        linking.name_links(&mut tx, &shown).await?;
        Ok::<_, Error>(page)
    }
    .await;
    let page = match read {
        Ok(page) => page,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let columns: Vec<&Field> = linking
        .columns
        .iter()
        .copied()
        .filter(|f| {
            f.id != holder.id
                && !matches!(
                    f.ty,
                    FieldType::Multiline
                        | FieldType::RichText
                        | FieldType::File
                        | FieldType::Files
                        | FieldType::LinkMany
                )
        })
        .take(LIST_FIELDS)
        .collect();
    let here = format!("{}/r/{}", grid.place.base(), record.id);
    // Rows changed in place (release 1.3), through the card's editor.
    let editable = linking.records.may(Action::Edit)
        && card_columns(&linking)
            .iter()
            .any(|f| card_editable(&linking, f));
    let add =
        (linking.records.may(Action::Create) && linking.records.may_write(holder)).then(|| {
            format!(
                "{}/r/new?{}=%23{}&back={}",
                linking.address(),
                control(holder),
                record.id,
                page::encode(&here)
            )
        });
    fragment(
        StatusCode::OK,
        html! {
            @if page.records.is_empty() {
                span.nx-note { (i18n::t(l, "record.no_links")) }
            } @else {
                table.nx-linked-grid {
                    thead { tr {
                        @if editable { th.nx-linked-tools {} }
                        @for column in &columns { th { (column.name) } }
                    } }
                    tbody {
                        @for linked in &page.records {
                            @let address = grid.record_address(target, linked.id);
                            tr data-id=(linked.id) {
                                @if editable {
                                    td.nx-linked-tools {
                                        @let card = format!("{}/r/{}/card?edit=1&row=1", linking.place.base(), linked.id);
                                        button.nx-card-edit type="button" hx-get=(card) hx-target="closest tr" hx-swap="outerHTML"
                                          aria-label=(i18n::t(l, "record.edit_here")) title=(i18n::t(l, "record.edit_here")) { "✎" }
                                    }
                                }
                                @for (at, column) in columns.iter().enumerate() {
                                    @let text = linking.text(column, linked.value(column.id));
                                    td data-f=(column.internal_name) {
                                        // The first field leads to the record.
                                        @match (at, &address) {
                                            (0, Some(address)) => a.nx-link href=(address) {
                                                @if text.is_empty() { "#" (linked.id) } @else { (text) }
                                            },
                                            _ => (text),
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                @if page.next.is_some() {
                    p.nx-note { (i18n::t_with(l, "record.more_linked", &[("n", no50kyear_core::format::integer(l, i64::from(LIST_SHOWN)))])) }
                }
            }
            @if let Some(add) = &add {
                a.nx-add-linked href=(add) { (i18n::t_with(l, "record.add_linked", &[("table", target.name.clone())])) }
            }
        },
    )
}

/// The values of a submitted form, read in the visitor's language: one per
/// field that has a control in it and may be written.
async fn form_values(
    grid: &Grid<'_>,
    tx: &mut sqlx::PgConnection,
    typed: &[(String, String)],
) -> Result<Vec<(String, Value)>, Error> {
    let mut values = Vec::new();
    let mut problems = Vec::new();
    for field in grid.records.readable() {
        let name = control(field);
        if field.ty == FieldType::Location {
            // Three inputs; a form without any of them leaves the value as it is.
            let [lat, lon] = coordinate_controls(&name);
            if ![&name, &lat, &lon]
                .iter()
                .any(|n| typed.iter().any(|(t, _)| t == *n))
            {
                continue;
            }
            match no50kyear_core::value::location(
                typed_value(typed, &name),
                typed_value(typed, &lat),
                typed_value(typed, &lon),
            ) {
                Ok(value) => values.push((field.internal_name.clone(), value)),
                Err(code) => problems.push(no50kyear_core::FieldError::refused(
                    field.internal_name.clone(),
                    code,
                )),
            }
            continue;
        }
        if field.ty == FieldType::Appointment {
            // Two inputs; a form without them leaves the value as it is.
            let end = end_control(&name);
            if ![&name, &end]
                .iter()
                .any(|n| typed.iter().any(|(t, _)| t == *n))
            {
                continue;
            }
            match no50kyear_core::value::appointment(
                typed_value(typed, &name),
                typed_value(typed, &end),
                grid.l(),
                zone(grid.inside()),
            ) {
                Ok(value) => values.push((field.internal_name.clone(), value)),
                Err(code) => problems.push(no50kyear_core::FieldError::refused(
                    field.internal_name.clone(),
                    code,
                )),
            }
            continue;
        }
        let Some(text) = typed_text(typed, &name) else {
            continue;
        };
        match grid.read_typed(tx, field, &text).await {
            Ok(value) => values.push((field.internal_name.clone(), value)),
            Err(code) => problems.push(no50kyear_core::FieldError::refused(
                field.internal_name.clone(),
                code,
            )),
        }
    }
    if problems.is_empty() {
        Ok(values)
    } else {
        Err(Error::not_valid(problems))
    }
}

/// Writes the lists of links a form sent: for each relation of many to many
/// with a control in it, the records ticked there are the ones joined now.
async fn save_sets(
    grid: &Grid<'_>,
    tx: &mut sqlx::PgConnection,
    record: i64,
    typed: &[(String, String)],
) -> Result<(), Error> {
    for field in grid.records.link_lists() {
        if !grid.records.is_set(field) {
            continue;
        }
        let Some(text) = typed_text(typed, &control(field)) else {
            continue;
        };
        let ids: Option<Vec<i64>> = text
            .split(CHOICE_SEPARATOR)
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(|part| part.strip_prefix('#').and_then(|n| n.parse::<i64>().ok()))
            .collect();
        let Some(ids) = ids else {
            return Err(Error::not_valid(vec![no50kyear_core::FieldError::new(
                field.internal_name.clone(),
                "field.link_missing",
            )]));
        };
        grid.records.set_linked(tx, field, record, &ids).await?;
    }
    Ok(())
}

fn typed_value<'t>(typed: &'t [(String, String)], name: &str) -> &'t str {
    typed
        .iter()
        .find(|(n, _)| n == name)
        .map_or("", |(_, v)| v.as_str())
}

/// Where a saved or deleted record leads: back to the view it was opened
/// from, if `back` is a view of this table.
fn back_to(grid: &Grid, back: &str) -> Option<String> {
    let views = format!("{}/v/", grid.place.base());
    (back.starts_with(&views) && crate::login::safe(back) == back).then(|| back.to_string())
}

/// The form again after a refused save: the messages next to their fields,
/// what was typed still in them.
fn form_refused(
    grid: &Grid,
    record: Option<&Record>,
    typed: &[(String, String)],
    e: &Error,
) -> Response {
    let inside = grid.inside();
    let mut problems = page::Problems::of(e, &inside.visitor);
    for field in grid.records.readable() {
        problems = problems.renamed(&field.internal_name, &control(field));
    }
    for field in grid.records.link_lists() {
        problems = problems.renamed(&field.internal_name, &control(field));
    }
    let panel = record_panel(grid, record, typed, &problems, typed_value(typed, "back"));
    page::form_again(
        e,
        &inside.visitor,
        &inside.principal,
        &record_title(grid, record),
        panel,
    )
}

/// Saves the form of a record: all its fields at once, if the record still
/// has the revision the form was filled from.
pub async fn save_record(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, record)): ViewPath,
    axum::Form(typed): axum::Form<Vec<(String, String)>>,
) -> Response {
    grid!(state, session, ws, app, table, "all" => inside, tx, grid);
    let current = async { grid.records.get(&mut tx, id(&record)?).await }.await;
    let current = match current {
        Ok(current) => current,
        Err(e) => return respond(&e, &inside.visitor),
    };
    if let Err(e) = grid.prepare_form(&mut tx, Some(&current)).await {
        return respond(&e, &inside.visitor);
    }
    let saved = async {
        let rev: i64 = typed_value(&typed, "rev")
            .parse()
            .map_err(|_| bad_request())?;
        let values = form_values(&grid, &mut tx, &typed).await?;
        let values = held_to_layout(&grid, Some(&current), values)?;
        let saved = grid
            .records
            .update(&mut tx, current.id, rev, &values)
            .await?;
        save_sets(&grid, &mut tx, current.id, &typed).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(saved)
    }
    .await;
    match saved {
        Ok(saved) => {
            let to = back_to(&grid, typed_value(&typed, "back"))
                .unwrap_or_else(|| format!("{}/r/{}", grid.place.base(), saved.id));
            page::go(&inside.visitor, &to)
        }
        Err(e) if page::Problems::belongs_in_form(&e) => {
            form_refused(&grid, Some(&current), &typed, &e)
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

#[derive(Deserialize, Default)]
pub struct Search {
    #[serde(default)]
    q: String,
}

/// The records a link field offers whose label contains what was typed:
/// the options of its select in the record form.
pub async fn link_options(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, field)): ViewPath,
    Query(search): Query<Search>,
) -> Response {
    grid!(state, session, ws, app, table, "all" => inside, tx, grid);
    let found = async {
        let field = grid
            .records
            .readable()
            .into_iter()
            .find(|f| f.internal_name == field && f.ty == FieldType::LinkOne)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "field.not_found"))?;
        grid.link_choices(&mut tx, field, &[], &search.q).await
    }
    .await;
    match found {
        Ok(choices) => fragment(
            StatusCode::OK,
            html! {
                option value="" { "" }
                @for (value, label) in &choices {
                    option value=(value) { (label) }
                }
            },
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}

// ---------------------------------------------------------------- the history tab

/// The two tabs of a record in the panel.
fn record_tabs(grid: &Grid, id: i64, back: &str, history: bool) -> Markup {
    let l = grid.l();
    let base = grid.place.base();
    let record = match back_to(grid, back) {
        // Opened from a view: its address with the record, so that the grid stays.
        Some(view) => {
            let (path, query) = view
                .split_once('?')
                .map_or((view.as_str(), ""), |(p, q)| (p, q));
            format!(
                "{path}/r/{id}{}{query}",
                if query.is_empty() { "" } else { "?" }
            )
        }
        None => format!("{base}/r/{id}"),
    };
    let entries = format!("{base}/r/{id}/history?back={}", page::encode(back));
    html! {
        nav.nx-tabs {
            a href=(record) hx-get=(record) hx-target="#nx-panel" aria-current=[(!history).then_some("page")] {
                (i18n::t(l, "record.tab"))
            }
            a href=(entries) hx-get=(entries) hx-target="#nx-panel" aria-current=[history.then_some("page")] {
                (i18n::t(l, "history.tab"))
            }
        }
    }
}

fn history_value(grid: &Grid, field: &Field, value: &Value) -> String {
    let l = grid.l();
    match value {
        Value::Null => i18n::t(l, "history.empty"),
        Value::Bool(true) => i18n::t(l, "field.yes"),
        Value::Bool(false) => i18n::t(l, "field.no"),
        other => grid.text(field, other),
    }
}

#[derive(Deserialize, Default)]
pub struct Back {
    #[serde(default)]
    back: String,
}

/// The history of a record: who changed which field when, from what to
/// what, with a button to put an earlier value back.
pub async fn history(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, record)): ViewPath,
    Query(query): Query<Back>,
) -> Response {
    use no50kyear_records::history::Op;
    grid!(state, session, ws, app, table, "all" => inside, tx, grid);
    let read = async {
        let id = id(&record)?;
        let entries = grid.records.history(&mut tx, id, 200).await?;
        // The records the values name, by their labels.
        let fields = grid.records.table().fields.clone();
        let values: Vec<(&Field, &Value)> = entries
            .iter()
            .flat_map(|e| &e.fields)
            .filter_map(|c| {
                let field = fields.iter().find(|f| f.id == c.field_id)?;
                Some([(field, &c.old), (field, &c.new)])
            })
            .flatten()
            .collect();
        grid.name_values(&mut tx, &values).await?;
        // The record itself may be gone; its history is still there for administrators.
        let current = match grid.records.get(&mut tx, id).await {
            Ok(record) => Some(record),
            Err(e) if e.kind == ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        Ok::<_, Error>((id, entries, current))
    }
    .await;
    let (id, entries, current) = match read {
        Ok(read) => read,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let l = grid.l();
    let zone = zone(&inside);
    let base = grid.place.base();
    let close = back_to(&grid, &query.back).unwrap_or_else(|| grid.address());
    let title = match &current {
        Some(record) => record_title(&grid, Some(record)),
        None => i18n::t_with(l, "record.title", &[("id", id.to_string())]),
    };
    let field_of = |field_id: i64| {
        grid.records
            .table()
            .fields
            .iter()
            .find(|f| f.id == field_id)
    };
    let panel = html! {
        section.nx-panel-body #nx-record {
            header.nx-panel-head {
                (record_heading(&title, &inside.visitor))
                a.nx-panel-close href=(close) { (i18n::t(l, "form.close")) }
            }
            @if current.is_some() { (record_tabs(&grid, id, &query.back, true)) }
            ol.nx-history {
                @for entry in &entries {
                    li data-seq=(entry.seq) {
                        p.nx-history-head {
                            span.nx-tag {
                                @match entry.op {
                                    Op::Created => (i18n::t(l, "history.created")),
                                    Op::Changed => (i18n::t(l, "history.changed")),
                                    Op::Deleted => (i18n::t(l, "history.deleted")),
                                }
                            }
                            " " (no50kyear_core::format::instant(l, entry.at, zone))
                            " · " (entry.by_name.as_deref().unwrap_or("–"))
                        }
                        // A record that is gone comes back as a new one, from its last entry.
                        @if entry.op == Op::Deleted && current.is_none() && Some(entry.seq) == entries.first().map(|e| e.seq)
                            && grid.records.may(no50kyear_core::catalog::Action::Create) {
                            form.nx-inline.nx-undelete hx-post={ (base) "/r/" (id) "/undelete" } {
                                button type="submit" { (i18n::t(l, "history.restore_deleted")) }
                            }
                        }
                        dl {
                            @for change in &entry.fields {
                                @if let Some(field) = field_of(change.field_id) {
                                    dt { (field.name) }
                                    dd data-f=(field.internal_name) {
                                        @match entry.op {
                                            Op::Created => (history_value(&grid, field, &change.new)),
                                            Op::Deleted => (history_value(&grid, field, &change.old)),
                                            Op::Changed => {
                                                span.nx-history-old { (history_value(&grid, field, &change.old)) }
                                                " → "
                                                span.nx-history-new { (history_value(&grid, field, &change.new)) }
                                            }
                                        }
                                        // Putting a value back is an edit of the record as it is now.
                                        @if let (Op::Changed, Some(now)) = (entry.op, &current) {
                                            @if grid.may_edit(field) && grid.records.table().field(&field.internal_name).is_some()
                                                && now.value(field.id) != &change.old {
                                                form.nx-inline hx-post={ (base) "/r/" (id) "/history" } {
                                                    input type="hidden" name="seq" value=(entry.seq);
                                                    input type="hidden" name="field" value=(field.internal_name);
                                                    input type="hidden" name="rev" value=(now.rev);
                                                    input type="hidden" name="back" value=(query.back);
                                                    button type="submit" { (i18n::t(l, "history.restore")) }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    };
    // On a page of its own the history is the content; from a view it fills the panel.
    if inside.visitor.htmx {
        inside.page(
            &i18n::t(l, "history.tab"),
            Some(&app),
            html! {},
            Some(panel),
        )
    } else {
        inside.page(&i18n::t(l, "history.tab"), Some(&app), panel, None)
    }
}

/// Brings a deleted record back as a new record (release 1.2) and opens
/// the history of the new one.
pub async fn undelete(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, record)): ViewPath,
) -> Response {
    grid!(state, session, ws, app, table, "all" => inside, tx, grid);
    let done = async {
        let id = id(&record)?;
        let made = grid.records.restore_deleted(&mut tx, id).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(made.id)
    }
    .await;
    match done {
        Ok(made) => page::go(
            &inside.visitor,
            &format!("{}/r/{made}/history", grid.place.base()),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}

#[derive(Deserialize, Default)]
pub struct Restore {
    #[serde(default)]
    seq: i64,
    #[serde(default)]
    field: String,
    #[serde(default)]
    rev: i64,
    #[serde(default)]
    back: String,
}

/// Puts back the value a field had before one entry of the history.
pub async fn restore(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, record)): ViewPath,
    axum::Form(given): axum::Form<Restore>,
) -> Response {
    grid!(state, session, ws, app, table, "all" => inside, tx, grid);
    let done = async {
        let id = id(&record)?;
        grid.records
            .restore(&mut tx, id, given.rev, given.seq, &given.field)
            .await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(id)
    }
    .await;
    match done {
        Ok(id) => {
            let to = format!(
                "{}/r/{id}/history?back={}",
                grid.place.base(),
                page::encode(&given.back)
            );
            page::go(&inside.visitor, &to)
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

#[derive(Deserialize, Default)]
pub struct CardQuery {
    /// The editor of the card's fields instead of the card (release 1.3).
    #[serde(default)]
    edit: Option<String>,
    /// The editor as a row of the list of linking records.
    #[serde(default)]
    row: Option<String>,
}

/// The fields a card shows: those of the view `all` the visitor reads,
/// without long texts, files and lists.
fn card_columns<'a>(grid: &Grid<'a>) -> Vec<&'a Field> {
    grid.columns
        .iter()
        .copied()
        .filter(|f| {
            !matches!(
                f.ty,
                FieldType::Multiline
                    | FieldType::RichText
                    | FieldType::File
                    | FieldType::Files
                    | FieldType::Signature
                    | FieldType::LinkMany
            )
        })
        .take(LIST_FIELDS * 2)
        .collect()
}

/// Whether a field is changed in the card's editor: a value typed or
/// chosen in one control, which the visitor may write.
fn card_editable(grid: &Grid, field: &Field) -> bool {
    grid.may_edit(field)
        && field.settings.formula.is_none()
        && field.settings.rollup.is_none()
        && matches!(
            field.ty,
            FieldType::Text
                | FieldType::Email
                | FieldType::Phone
                | FieldType::Url
                | FieldType::Number
                | FieldType::Date
                | FieldType::Time
                | FieldType::Datetime
                | FieldType::Choice
                | FieldType::Bool
        )
}

/// The prefix of the controls of a record's card editor: apart from the
/// controls of the form around it, which do not read them, and from other
/// card editors open in it — htmx sends all of them with every save.
fn card_prefix(record: i64) -> String {
    format!("card.{record}.")
}

fn card_view(grid: &Grid, record: &Record, card: &str) -> Markup {
    let l = grid.l();
    let columns = card_columns(grid);
    let address = grid.record_address(grid.place.table, record.id);
    let editable = grid.records.may(Action::Edit) && columns.iter().any(|f| card_editable(grid, f));
    html! {
        dl.nx-embedded-fields data-record=(record.id) {
            @for column in &columns {
                dt { (column.name) }
                dd data-f=(column.internal_name) { (grid.text(column, record.value(column.id))) }
            }
        }
        @if let Some(address) = address {
            a.nx-link href=(address) { (i18n::t(l, "record.open_linked")) }
        }
        @if editable {
            " "
            button.nx-card-edit type="button" hx-get={ (card) "?edit=1" } hx-target="closest .nx-embedded-card" hx-swap="innerHTML" {
                (i18n::t(l, "record.edit_here"))
            }
        }
    }
}

/// The editor of a card: the fields it may change, saved with the record's
/// revision by `PATCH …/card` — nothing of it goes with the form around it.
fn card_edit(
    grid: &Grid,
    record: &Record,
    card: &str,
    typed: &[(String, String)],
    problems: &page::Problems,
) -> Markup {
    let l = grid.l();
    let columns = card_columns(grid);
    let shown = |field: &Field| {
        typed_text(typed, &control(field))
            .unwrap_or_else(|| control_value(grid, field, record.value(field.id)))
    };
    html! {
        div.nx-embedded-edit data-record=(record.id) {
            input type="hidden" name={ (card_prefix(record.id)) "rev" } value=(record.rev);
            @if let Some(general) = &problems.general {
                p.nx-message-error role="alert" { (general) }
            }
            @for column in &columns {
                @let name = format!("{}{}", card_prefix(record.id), control(column));
                @let problem = problems.field(&column.internal_name);
                label.nx-field data-f=(column.internal_name) {
                    span.nx-field-label { (column.name) }
                    @if !card_editable(grid, column) {
                        span { (grid.text(column, record.value(column.id))) }
                    } @else if column.ty == FieldType::Choice {
                        @let now = shown(column);
                        select name=(name) aria-invalid=[problem.map(|_| "true")] {
                            option value="" {}
                            @for option in grid.options(column).iter().filter(|o| !o.archived || o.label == now) {
                                option value=(option.label) selected[option.label == now] { (option.label) }
                            }
                        }
                    } @else if column.ty == FieldType::Bool {
                        @let now = match record.value(column.id) { Value::Bool(b) => b.to_string(), _ => String::new() };
                        @let now = typed_text(typed, &control(column)).unwrap_or(now);
                        select name=(name) {
                            option value="" {}
                            option value="true" selected[now == "true"] { (i18n::t(l, "field.yes")) }
                            option value="false" selected[now == "false"] { (i18n::t(l, "field.no")) }
                        }
                    } @else {
                        input type="text" name=(name) value=(shown(column)) aria-invalid=[problem.map(|_| "true")];
                    }
                    @if let Some(problem) = problem {
                        span.nx-field-error { (problem) }
                    }
                }
            }
            button type="button" hx-patch=(card) hx-include="closest .nx-embedded-card"
              hx-target="closest .nx-embedded-card" hx-swap="innerHTML" { (i18n::t(l, "form.save")) }
            " "
            button type="button" hx-get=(card) hx-target="closest .nx-embedded-card" hx-swap="innerHTML" {
                (i18n::t(l, "record.edit_cancel"))
            }
        }
    }
}

/// `GET …/t/{table}/r/{record}/card` (release 1.2): a record of this table
/// as a card, for the form of a record that links to it; `?edit=1` (1.3)
/// its editor, `&row=1` as a row of the list of linking records.
pub async fn card(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, record)): Path<(String, String, String, String)>,
    Query(asked): Query<CardQuery>,
) -> Response {
    grid!(state, session, ws, app, table, "all" => inside, tx, grid);
    let found = async {
        let record = record_of(&grid, &mut tx, &record)
            .await?
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "record.not_found"))?;
        grid.name_links(&mut tx, &[&record]).await?;
        Ok::<_, Error>(record)
    }
    .await;
    let record = match found {
        Ok(record) => record,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let card = format!("{}/r/{}/card", grid.place.base(), record.id);
    if asked.edit.is_none() {
        return fragment(StatusCode::OK, card_view(&grid, &record, &card));
    }
    if !grid.records.may(Action::Edit) {
        return respond(
            &Error::new(ErrorKind::Forbidden, "record.forbidden"),
            &inside.visitor,
        );
    }
    let edit = card_edit(&grid, &record, &card, &[], &page::Problems::none());
    match asked.row {
        // A row of its own under the grid's head: as wide as the grid.
        Some(_) => fragment(
            StatusCode::OK,
            html! {
                tr.nx-linked-edit data-id=(record.id) {
                    td colspan="99" { div.nx-embedded-card { (edit) } }
                }
            },
        ),
        None => fragment(StatusCode::OK, edit),
    }
}

/// `PATCH …/t/{table}/r/{record}/card` (release 1.3): the fields of the
/// card's editor saved with the revision it was read with, through
/// `Records::update` like the record's own form; the answer is the card,
/// or the editor again with what was refused.
pub async fn save_card(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, record)): Path<(String, String, String, String)>,
    axum::Form(sent): axum::Form<Vec<(String, String)>>,
) -> Response {
    grid!(state, session, ws, app, table, "all" => inside, tx, grid);
    let current = match record_of(&grid, &mut tx, &record).await {
        Ok(Some(current)) => current,
        Ok(None) => {
            return respond(
                &Error::new(ErrorKind::NotFound, "record.not_found"),
                &inside.visitor,
            );
        }
        Err(e) => return respond(&e, &inside.visitor),
    };
    // Only what this record's card editor sent, without its prefix.
    let prefix = card_prefix(current.id);
    let typed: Vec<(String, String)> = sent
        .iter()
        .filter_map(|(k, v)| {
            k.strip_prefix(prefix.as_str())
                .map(|k| (k.to_string(), v.clone()))
        })
        .collect();
    let card = format!("{}/r/{}/card", grid.place.base(), current.id);
    let saved = async {
        let rev: i64 = typed_value(&typed, "rev")
            .parse()
            .map_err(|_| bad_request())?;
        let editable: Vec<String> = card_columns(&grid)
            .into_iter()
            .filter(|f| card_editable(&grid, f))
            .map(|f| f.internal_name.clone())
            .collect();
        let values: Vec<(String, Value)> = form_values(&grid, &mut tx, &typed)
            .await?
            .into_iter()
            .filter(|(name, _)| editable.contains(name))
            .collect();
        let saved = grid
            .records
            .update(&mut tx, current.id, rev, &values)
            .await?;
        grid.name_links(&mut tx, &[&saved]).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(saved)
    }
    .await;
    match saved {
        Ok(saved) => fragment(StatusCode::OK, card_view(&grid, &saved, &card)),
        Err(e) if page::Problems::belongs_in_form(&e) => {
            let problems = page::Problems::of(&e, &inside.visitor);
            fragment(
                StatusCode::UNPROCESSABLE_ENTITY,
                card_edit(&grid, &current, &card, &typed, &problems),
            )
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}
