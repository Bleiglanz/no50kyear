// SPDX-License-Identifier: MIT OR Apache-2.0

//! The search over a whole workspace (`/w/{ws}/search`, ADR 7): the typed
//! words are looked for in every table the visitor may read, in the fields
//! they may read, and the first records of each table are shown by their
//! labels. Reads are the visitor's own (`Records`), table by table, so the
//! rules of each table decide what is found.

use crate::error::respond;
use crate::session::{AppState, SessionTx};
use crate::table::zone;
use crate::workspace::Inside;
use axum::extract::{Path, Query, State};
use axum::response::Response;
use maud::html;
use no50kyear_core::catalog::TableState;
use no50kyear_core::error::Error;
use no50kyear_core::i18n;
use no50kyear_records::{PageRequest, Records};

/// Records shown of one table; one more is read to know that there are more.
const SHOWN: usize = 5;

#[derive(serde::Deserialize)]
pub struct Searched {
    #[serde(default)]
    q: String,
}

/// The records found in one table.
struct Found {
    app: String,
    table: String,
    table_name: String,
    view: Option<String>,
    records: Vec<(i64, String)>,
    more: bool,
}

pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
    Query(searched): Query<Searched>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let l = inside.visitor.locale;
    let q = searched.q.trim();
    let read = async {
        let mut found = Vec::new();
        if !q.chars().any(char::is_alphanumeric) {
            return Ok::<_, Error>(found);
        }
        for app in inside.apps() {
            for table in inside
                .catalog
                .tables()
                .iter()
                .filter(|t| t.app_id == app.id && t.state == TableState::Active)
            {
                // A table that is not for this visitor is passed over without a word.
                let Ok(mut records) =
                    Records::open(&mut tx, &inside.catalog, &table.internal_name).await
                else {
                    continue;
                };
                records.search(q);
                let request = PageRequest {
                    limit: SHOWN as u32 + 1,
                    ..PageRequest::default()
                };
                let page = records.page(&mut tx, &request).await?;
                if page.records.is_empty() {
                    continue;
                }
                let ids: Vec<i64> = page.records.iter().take(SHOWN).map(|r| r.id).collect();
                let names = records.names(&mut tx, &ids, l, zone(&inside)).await?;
                found.push(Found {
                    app: app.internal_name.clone(),
                    table: table.internal_name.clone(),
                    table_name: table.name.clone(),
                    view: inside
                        .catalog
                        .views(table.id)
                        .next()
                        .map(|v| v.internal_name.clone()),
                    // In the order they were found; a record without a label is its number.
                    records: ids
                        .iter()
                        .map(|id| {
                            let label = names
                                .iter()
                                .find(|(known, label)| known == id && !label.is_empty())
                                .map_or_else(|| format!("#{id}"), |(_, label)| label.clone());
                            (*id, label)
                        })
                        .collect(),
                    more: page.records.len() > SHOWN,
                });
            }
        }
        Ok(found)
    }
    .await;
    let found = match read {
        Ok(found) => found,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let address = format!("/w/{}/search", inside.ws());
    let content = html! {
        h1 { (i18n::t(l, "search.title")) }
        form.nx-search method="get" action=(address) role="search" {
            input type="search" name="q" value=(q) autofocus aria-label=(i18n::t(l, "search.title"))
              placeholder=(i18n::t(l, "form.search"));
            button type="submit" { (i18n::t(l, "form.search")) }
        }
        @if !q.is_empty() && found.is_empty() {
            p.nx-empty { (i18n::t(l, "search.nothing")) }
        }
        @for hit in &found {
            @let base = format!("/w/{}/a/{}/t/{}", inside.ws(), hit.app, hit.table);
            section.nx-search-table data-table=(hit.table) {
                h2 { (hit.table_name) }
                ul {
                    @for (id, label) in &hit.records {
                        li { a href={ (base) "/r/" (id) } { (label) } }
                    }
                }
                @if let (true, Some(view)) = (hit.more, &hit.view) {
                    p {
                        a.nx-search-more href={ (base) "/v/" (view) "?q=" (crate::page::encode(q).replace('/', "%2F")) } {
                            (i18n::t(l, "search.more"))
                        }
                    }
                }
            }
        }
    };
    inside.page(&i18n::t(l, "search.title"), None, content, None)
}
