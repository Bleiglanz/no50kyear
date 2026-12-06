// SPDX-License-Identifier: MIT OR Apache-2.0

//! The history of a workspace (`/w/{ws}/history`, ADR 7): what was
//! created, changed and deleted, newest first, narrowed by table, by who
//! did it and by day. What is shown is what `no50kyear-records` gives this
//! visitor: entries about records they may read, with the fields they may
//! read.

use std::collections::HashMap;

use crate::error::respond;
use crate::page::{self, encode};
use crate::session::{AppState, SessionTx};
use crate::table::zone;
use crate::workspace::Inside;
use axum::extract::{Path, Query, State};
use axum::response::Response;
use chrono::{NaiveDate, TimeZone};
use maud::html;
use no50kyear_core::catalog::{Field, TableState};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n;
use no50kyear_core::value::{OptionName, Reading, Value};
use no50kyear_records::Records;
use no50kyear_records::history::{Op, Scope, workspace_history};

/// Entries on one page.
const PAGE: i64 = 50;

#[derive(serde::Deserialize, Default)]
pub struct Narrowed {
    /// Internal name of a table.
    #[serde(default)]
    table: String,
    /// The id of a user.
    #[serde(default)]
    by: String,
    /// First and last day, as the browser's date control sends them.
    #[serde(default)]
    from: String,
    #[serde(default)]
    to: String,
    #[serde(default)]
    after: String,
}

pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
    Query(narrowed): Query<Narrowed>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let l = inside.visitor.locale;
    let zone = zone(&inside);
    let bad = || Error::new(ErrorKind::BadRequest, "request.not_valid");
    // A day is a day where the visitor is.
    let day = |text: &str, next: bool| -> Result<Option<chrono::DateTime<chrono::Utc>>, Error> {
        if text.is_empty() {
            return Ok(None);
        }
        let date: NaiveDate = text.parse().map_err(|_| bad())?;
        let date = if next {
            date.succ_opt().ok_or_else(bad)?
        } else {
            date
        };
        let start = date.and_hms_opt(0, 0, 0).ok_or_else(bad)?;
        Ok(zone
            .from_local_datetime(&start)
            .earliest()
            .map(|t| t.to_utc()))
    };
    let read = async {
        let scope = Scope {
            table: Some(narrowed.table.clone()).filter(|t| !t.is_empty()),
            by: match narrowed.by.as_str() {
                "" => None,
                id => Some(id.parse().map_err(|_| bad())?),
            },
            from: day(&narrowed.from, false)?,
            until: day(&narrowed.to, true)?,
            after: Some(narrowed.after.clone()).filter(|a| !a.is_empty()),
        };
        let found = workspace_history(&mut tx, &inside.catalog, &scope, PAGE, l, zone).await?;
        let people = no50kyear_records::people_of(&mut tx, inside.ws()).await?;
        // The options of the choice fields, for the tables that are still there.
        let mut options: HashMap<i64, Vec<OptionName>> = HashMap::new();
        for change in &found.changes {
            let Some(table) = inside.catalog.table_by_id(change.table_id) else {
                continue;
            };
            if table.state != TableState::Active
                || !table.fields.iter().any(|f| f.ty.has_options())
                || table.fields.iter().any(|f| options.contains_key(&f.id))
            {
                continue;
            }
            if let Ok(records) = Records::open(&mut tx, &inside.catalog, &table.internal_name).await
            {
                for field in table.fields.iter().filter(|f| f.ty.has_options()) {
                    options.insert(field.id, records.options(field, l.into()));
                }
            }
        }
        Ok::<_, Error>((found, people, options))
    }
    .await;
    let (found, people, options) = match read {
        Ok(read) => read,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let shown = |field: &Field, value: &Value| -> String {
        match value {
            Value::Null => i18n::t(l, "history.empty"),
            Value::Bool(true) => i18n::t(l, "field.yes"),
            Value::Bool(false) => i18n::t(l, "field.no"),
            other => other.show(&Reading {
                locale: l,
                zone,
                options: options.get(&field.id).map_or(&[], Vec::as_slice),
                people: &people,
                links: &[],
                files: &[],
            }),
        }
    };
    let address = format!("/w/{}/history", inside.ws());
    // The tables the visitor could narrow to: those of the apps open to them.
    let tables: Vec<(&str, &str)> = inside
        .apps()
        .flat_map(|app| {
            inside
                .catalog
                .tables()
                .iter()
                .filter(move |t| t.app_id == app.id && t.state == TableState::Active)
        })
        .map(|t| (t.internal_name.as_str(), t.name.as_str()))
        .collect();
    let more = found.next.as_deref().map(|next| {
        format!(
            "{address}?table={}&by={}&from={}&to={}&after={}",
            encode(&narrowed.table),
            encode(&narrowed.by),
            encode(&narrowed.from),
            encode(&narrowed.to),
            encode(next).replace('+', "%2B")
        )
    });
    let content = html! {
        h1 { (i18n::t(l, "history.workspace")) }
        form.nx-form.nx-history-filter method="get" action=(address) {
            label.nx-field {
                span.nx-field-label { (i18n::t(l, "history.table")) }
                select name="table" {
                    option value="" { (i18n::t(l, "history.all_tables")) }
                    @for (name, label) in &tables {
                        option value=(name) selected[*name == narrowed.table] { (label) }
                    }
                }
            }
            label.nx-field {
                span.nx-field-label { (i18n::t(l, "history.by")) }
                select name="by" {
                    option value="" { (i18n::t(l, "history.anyone")) }
                    @for person in &people {
                        option value=(person.id) selected[person.id.to_string() == narrowed.by] { (person.name) }
                    }
                }
            }
            (page::field(&i18n::t(l, "history.from"), "from", "date", &narrowed.from, false, &page::Problems::none()))
            (page::field(&i18n::t(l, "history.to"), "to", "date", &narrowed.to, false, &page::Problems::none()))
            button type="submit" { (i18n::t(l, "filter.apply")) }
        }
        @if found.changes.is_empty() {
            p.nx-empty { (i18n::t(l, "history.nothing")) }
        }
        ol.nx-history {
            @for change in &found.changes {
                @let table = inside.catalog.table_by_id(change.table_id);
                @let app = table.and_then(|t| inside.catalog.apps().iter().find(|a| a.id == t.app_id));
                li data-seq=(change.entry.seq) data-table=[table.map(|t| t.internal_name.as_str())] data-record=(change.record) {
                    p.nx-history-head {
                        span.nx-tag {
                            @match change.entry.op {
                                Op::Created => (i18n::t(l, "history.created")),
                                Op::Changed => (i18n::t(l, "history.changed")),
                                Op::Deleted => (i18n::t(l, "history.deleted")),
                            }
                        }
                        " " (no50kyear_core::format::instant(l, change.entry.at, zone))
                        " · " (change.entry.by_name.as_deref().unwrap_or("–"))
                        " · " (table.map_or("", |t| t.name.as_str())) " "
                        @let label = change.label.clone().unwrap_or_else(|| format!("#{}", change.record));
                        @match (table, app) {
                            (Some(table), Some(app)) if table.state == TableState::Active => {
                                a href={ "/w/" (inside.ws()) "/a/" (app.internal_name) "/t/" (table.internal_name) "/r/" (change.record) "/history" } { (label) }
                            }
                            _ => (label),
                        }
                        // The history of a deleted record offers to bring it back.
                        @if let (Op::Deleted, Some(table), Some(app)) = (change.entry.op, table, app) {
                            @if table.state == TableState::Active && inside.admin() {
                                " "
                                a.nx-undelete-link href={ "/w/" (inside.ws()) "/a/" (app.internal_name) "/t/" (table.internal_name) "/r/" (change.record) "/history" } {
                                    (i18n::t(l, "history.restore_deleted"))
                                }
                            }
                        }
                    }
                    dl {
                        @for field_change in &change.entry.fields {
                            @if let Some(field) = table.and_then(|t| t.fields.iter().find(|f| f.id == field_change.field_id)) {
                                dt { (field.name) }
                                dd data-f=(field.internal_name) {
                                    @match change.entry.op {
                                        Op::Created => (shown(field, &field_change.new)),
                                        Op::Deleted => (shown(field, &field_change.old)),
                                        Op::Changed => {
                                            span.nx-history-old { (shown(field, &field_change.old)) }
                                            " → "
                                            span.nx-history-new { (shown(field, &field_change.new)) }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        @if let Some(more) = &more {
            p { a.nx-history-more href=(more) { (i18n::t(l, "history.older")) } }
        }
    };
    inside.page(&i18n::t(l, "history.workspace"), None, content, None)
}
