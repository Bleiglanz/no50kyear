// SPDX-License-Identifier: MIT OR Apache-2.0

//! Read-only public links to a view (plan 5.7, PROGRESS Q128).
//!
//! * `…/v/{view}/links` — the links of a view, for the administrators of
//!   the workspace: made (the address is shown this once, like an API
//!   key), listed and revoked. `POST /_nx/…/v/{view}/links` is the same for
//!   `nx.share.view()` of a page script, as JSON.
//! * `/p/{token}` — the link itself, for anyone who has the address: the
//!   records its policy lets through, in its order, with its columns, page
//!   by page, nothing to change. `/p/{token}/files/{doc}/{name}` — a file
//!   of a record it shows, if the link shows files.
//!
//! A link's request runs as the link's principal on its own transaction
//! (`meta.ctx_link()`), through the catalog cache and `Records` like every
//! view; it has no role in the workspace, so nothing else answers it.

use crate::error::respond;
use crate::files::deliver;
use crate::login::Client;
use crate::page::{self, Problems};
use crate::session::{AppState, SessionTx, Visitor};
use crate::table::{place, zone};
use crate::workspace::Inside;
use axum::extract::{Path, Query, State};
use axum::http::header::{CACHE_CONTROL, HeaderName, REFERRER_POLICY};
use axum::http::{HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;
use maud::{Markup, html};
use no50kyear_core::catalog::{FieldType, Labelled};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::share::PAGE_SIZE;
use no50kyear_core::value::{Reading, Value};
use no50kyear_core::{format, i18n};
use no50kyear_ddl::engine::{self, ShareInput};
use no50kyear_records::shares::{self, Share};
use no50kyear_records::{PageRequest, Records};
use serde::Deserialize;

fn given<'p>(pairs: &'p [(String, String)], name: &str) -> &'p str {
    pairs
        .iter()
        .find(|(n, _)| n == name)
        .map_or("", |(_, v)| v.as_str())
}

/// The end of the day a link is valid to, in the time zone of who sets it.
/// Empty: no end.
fn expiry(text: &str, zone: Tz) -> Result<Option<DateTime<Utc>>, Error> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let bad = || {
        Error::not_valid(vec![no50kyear_core::FieldError::new(
            "expires",
            "link.expiry_not_valid",
        )])
    };
    let day = NaiveDate::parse_from_str(text, "%Y-%m-%d").map_err(|_| bad())?;
    let next = day
        .succ_opt()
        .ok_or_else(bad)?
        .and_hms_opt(0, 0, 0)
        .ok_or_else(bad)?;
    let at = zone
        .from_local_datetime(&next)
        .earliest()
        .ok_or_else(bad)?
        .with_timezone(&Utc);
    Ok(Some(at))
}

/// Makes a link: its principal and token first, then its row and policy;
/// if the second part is refused the first is ended again. The address.
#[allow(clippy::too_many_arguments)]
async fn make(
    state: &AppState,
    inside: &Inside,
    table: &str,
    view: &str,
    label: &str,
    expires_at: Option<DateTime<Utc>>,
    files: bool,
    data: bool,
) -> Result<String, Error> {
    if !inside.admin() {
        return Err(Error::new(ErrorKind::Forbidden, "structure.forbidden"));
    }
    let (user, secret) = state
        .auth
        .create_link_principal(&inside.principal, inside.ws(), expires_at)
        .await?;
    let input = ShareInput {
        table: table.to_string(),
        view: view.to_string(),
        label: label.to_string(),
        expires_at,
        files,
        data,
        user,
    };
    match engine::share(&state.db, &inside.principal, inside.ws(), &input).await {
        Ok(_) => Ok(format!("/p/{secret}")),
        Err(e) => {
            let _ = state
                .auth
                .end_link_principal(&inside.principal, inside.ws(), user)
                .await;
            Err(e)
        }
    }
}

// ---------------------------------------------------------------- the links of a view

struct Made<'a> {
    address: Option<&'a str>,
    /// The link made gives its records as data too.
    data: bool,
    typed: &'a [(String, String)],
    problems: Problems,
}

async fn render(
    inside: Inside,
    mut tx: sqlx::Transaction<'static, sqlx::Postgres>,
    app: &str,
    table: &str,
    view: &str,
    made: Made<'_>,
    refused: Option<&Error>,
) -> Response {
    let l = inside.visitor.locale;
    let place = match place(&inside, app, table, false) {
        Ok(place) => place,
        Err(answer) => return *answer,
    };
    let Some(found) = inside.catalog.view(place.table.id, view) else {
        return respond(
            &Error::new(ErrorKind::NotFound, "view.not_found"),
            &inside.visitor,
        );
    };
    if !inside.admin() {
        return inside.forbidden();
    }
    let links = match shares::of_view(&mut tx, inside.ws(), found.id).await {
        Ok(links) => links,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let zone = zone(&inside);
    let address = format!("{}/v/{}/links", place.base(), found.internal_name);
    let title = i18n::t_with(l, "link.list", &[("view", found.name.clone())]);
    let problems = &made.problems;
    let body = html! {
        h1 { (title) }
        p.nx-note { (i18n::t(l, "link.hint")) }
        p { a href={ (place.base()) "/v/" (found.internal_name) } { (i18n::t(l, "link.back")) } }
        @if let Some(link) = made.address {
            div.nx-message-ok role="status" #nx-public-link {
                p { (i18n::t(l, "link.made")) }
                p { a href=(link) target="_blank" rel="noreferrer" { code { (link) } } }
                @if made.data {
                    p { (i18n::t(l, "link.data_at")) " " code { (link) "/data/records.csv" } " · " code { (link) "/data/records.json" } " · " code { (link) "/data/records.xlsx" } }
                }
            }
        }
        @if links.is_empty() {
            p.nx-empty { (i18n::t(l, "link.none")) }
        }
        @for link in &links {
            div.nx-row data-link=(link.id) {
                span.nx-row-name { (link.label) }
                span.nx-note {
                    (format::instant(l, link.created_at, zone)) " · "
                    @match link.expires_at {
                        Some(at) if at <= Utc::now() => (i18n::t(l, "link.expired")),
                        Some(at) => (i18n::t_with(l, "link.until", &[("at", format::instant(l, at, zone))])),
                        None => (i18n::t(l, "link.no_end")),
                    }
                    @if link.files { " · " (i18n::t(l, "link.with_files")) }
                    @if link.def.data { " · " (i18n::t(l, "link.with_data")) }
                }
                form.nx-inline hx-delete={ (address) "/" (link.id) } hx-confirm=(i18n::t(l, "link.revoke_confirm")) {
                    button.nx-danger type="submit" { (i18n::t(l, "link.revoke")) }
                }
            }
        }
        form.nx-form method="post" action=(address) hx-post=(address) hx-target="#nx-content" {
            h2 { (i18n::t(l, "link.new")) }
            (page::form_start(&inside.principal.csrf(), problems))
            (page::field(&i18n::t(l, "link.label"), "label", "text", given(made.typed, "label"), false, problems))
            (page::field(&i18n::t(l, "link.expires"), "expires", "date", given(made.typed, "expires"), false, problems))
            label.nx-check {
                input type="checkbox" name="files" value="1" checked[!given(made.typed, "files").is_empty()];
                span { (i18n::t(l, "link.files")) }
            }
            label.nx-check {
                input type="checkbox" name="data" value="1" checked[!given(made.typed, "data").is_empty()];
                span { (i18n::t(l, "link.data")) }
            }
            p.nx-note { (i18n::t(l, "link.what_shows")) }
            button type="submit" { (i18n::t(l, "form.create")) }
        }
    };
    let _ = tx.rollback().await;
    match refused {
        Some(error) => page::form_again(error, &inside.visitor, &inside.principal, &title, body),
        None => inside.page(&title, Some(app), body, None),
    }
}

pub async fn list(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): Path<(String, String, String, String)>,
) -> Response {
    let (inside, tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let made = Made {
        address: None,
        data: false,
        typed: &[],
        problems: Problems::none(),
    };
    render(inside, tx, &app, &table, &view, made, None).await
}

pub async fn create(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): Path<(String, String, String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let (inside, tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    // The address must name a table of this app.
    if let Err(answer) = place(&inside, &app, &table, false) {
        return *answer;
    }
    let made = async {
        let expires_at = expiry(given(&pairs, "expires"), zone(&inside))?;
        make(
            &state,
            &inside,
            &table,
            &view,
            given(&pairs, "label"),
            expires_at,
            !given(&pairs, "files").is_empty(),
            !given(&pairs, "data").is_empty(),
        )
        .await
    }
    .await;
    match made {
        Ok(address) => {
            let made = Made {
                address: Some(&address),
                data: !given(&pairs, "data").is_empty(),
                typed: &[],
                problems: Problems::none(),
            };
            render(inside, tx, &app, &table, &view, made, None).await
        }
        Err(e) if Problems::belongs_in_form(&e) => {
            let made = Made {
                address: None,
                data: false,
                typed: &pairs,
                problems: Problems::of(&e, &inside.visitor),
            };
            render(inside, tx, &app, &table, &view, made, Some(&e)).await
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

pub async fn revoke(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view, link)): Path<(String, String, String, String, String)>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let base = match place(&inside, &app, &table, false) {
        Ok(place) => place.base(),
        Err(answer) => return *answer,
    };
    let id: Result<i64, Error> = link
        .parse()
        .map_err(|_| Error::new(ErrorKind::NotFound, "link.not_found"));
    // It must be a link of this view.
    let share = match id {
        Ok(id) => shares::find(&mut tx, inside.ws(), id).await,
        Err(e) => Err(e),
    };
    let _ = tx.rollback().await;
    let done = async {
        let share = share?;
        let of_view = inside
            .catalog
            .tables()
            .iter()
            .find(|t| t.internal_name == table)
            .and_then(|t| inside.catalog.view(t.id, &view))
            .is_some_and(|v| v.id == share.view_id);
        if !of_view {
            return Err(Error::new(ErrorKind::NotFound, "link.not_found"));
        }
        let user = engine::unshare(&state.db, &inside.principal, inside.ws(), share.id).await?;
        state
            .auth
            .end_link_principal(&inside.principal, inside.ws(), user)
            .await
    }
    .await;
    match done {
        Ok(()) => page::go(&inside.visitor, &format!("{base}/v/{view}/links")),
        Err(e) => respond(&e, &inside.visitor),
    }
}

#[derive(Deserialize, Default)]
pub struct Asked {
    #[serde(default)]
    label: String,
    /// `YYYY-MM-DD`: valid to the end of that day.
    #[serde(default)]
    expires: String,
    #[serde(default)]
    files: bool,
    #[serde(default)]
    data: bool,
}

/// `nx.share.view(table, view, options)` of a page script: the same as the
/// form, as JSON. `{"url"}` is the address, shown this once.
pub async fn create_json(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): Path<(String, String, String, String)>,
    body: axum::body::Bytes,
) -> Response {
    let (inside, _tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    if let Err(answer) = place(&inside, &app, &table, false) {
        return *answer;
    }
    let made = async {
        let asked: Asked = serde_json::from_slice(&body)
            .map_err(|_| Error::new(ErrorKind::BadRequest, "request.not_valid"))?;
        let expires_at = expiry(&asked.expires, zone(&inside))?;
        make(
            &state,
            &inside,
            &table,
            &view,
            &asked.label,
            expires_at,
            asked.files,
            asked.data,
        )
        .await
    }
    .await;
    match made {
        Ok(address) => axum::Json(serde_json::json!({ "url": address })).into_response(),
        Err(e) => respond(&e, &inside.visitor),
    }
}

// ---------------------------------------------------------------- the link itself

/// The answer of a link: never kept by a cache, never sent on as a
/// referrer (the address is the secret), not for search engines.
fn private(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    headers.insert(
        HeaderName::from_static("x-robots-tag"),
        HeaderValue::from_static("noindex, nofollow"),
    );
    response
}

/// What a link's request starts from: its link, its transaction, its
/// catalog. A token that is no link's is `link.not_found`.
async fn opened(
    state: &AppState,
    visitor: &Visitor,
    client: &Client,
    token: &str,
) -> Result<
    (
        Share,
        sqlx::Transaction<'static, sqlx::Postgres>,
        no50kyear_catalog::cache::Shown,
        Tz,
    ),
    Error,
> {
    let none = || Error::new(ErrorKind::NotFound, "link.not_found");
    let (principal, workspace) = state
        .auth
        .authenticate_link(token, client.0)
        .await?
        .ok_or_else(none)?;
    let mut tx = principal.begin(&state.db).await?;
    let share = shares::current(&mut tx).await?.ok_or_else(none)?;
    if share.workspace_id != workspace {
        return Err(none());
    }
    let catalog = state
        .catalog
        .get_in(&mut tx, workspace, visitor.locale.into())
        .await
        .map_err(|_| none())?;
    let zone = principal.time_zone.parse().unwrap_or(Tz::UTC);
    Ok((share, tx, catalog, zone))
}

#[derive(Deserialize, Default)]
pub struct At {
    #[serde(default)]
    after: String,
}

pub async fn show(
    State(state): State<AppState>,
    visitor: Visitor,
    client: Client,
    Path(token): Path<String>,
    Query(at): Query<At>,
) -> Response {
    let l = visitor.locale;
    let built = async {
        let (share, mut tx, catalog, zone) = opened(&state, &visitor, &client, &token).await?;
        let catalog = catalog.shown;
        let records = Records::for_link(&mut tx, &catalog, &share).await?;
        let table = records.table();
        let columns = share.def.fields(table, share.files);
        // The record service shows what it may; the link what it names.
        let readable = records.readable();
        let columns: Vec<_> = columns
            .into_iter()
            .filter(|f| readable.iter().any(|r| r.id == f.id))
            .collect();
        let name_of = |id: i64| table.fields.iter().find(|f| f.id == id).map(|f| f.internal_name.clone());
        let mut keys = share.def.sort.iter().filter_map(|(id, desc)| name_of(*id).map(|n| (n, *desc)));
        let first = keys.next();
        let request = PageRequest {
            sort: first.as_ref().map(|(n, _)| n.clone()),
            descending: first.as_ref().is_some_and(|(_, d)| *d),
            then: keys.collect(),
            filter: share.def.filter.clone(),
            after: (!at.after.is_empty()).then(|| at.after.clone()),
            limit: PAGE_SIZE,
        };
        let found = records.page(&mut tx, &request).await?;
        // The names of the files its records hold, if it shows files.
        let mut documents: Vec<i64> = columns
            .iter()
            .filter(|f| f.ty.holds_documents())
            .flat_map(|f| found.records.iter().map(move |r| r.value(f.id)))
            .flat_map(|value| match value {
                Value::File(id) => vec![*id],
                Value::Files(ids) => ids.clone(),
                _ => Vec::new(),
            })
            .collect();
        documents.sort_unstable();
        documents.dedup();
        let file_names: Vec<(i64, String)> = records
            .files(&mut tx, &documents)
            .await?
            .into_iter()
            .map(|f| (f.id, f.name))
            .collect();
        let options: Vec<_> = columns.iter().map(|f| records.options(f, l.into())).collect();
        let _ = tx.rollback().await;
        let heading = |f: &no50kyear_core::catalog::Field| {
            catalog.label(Labelled::Field, f.id, l.into(), &f.name).to_string()
        };
        let cell = |at: usize, field: &no50kyear_core::catalog::Field, value: &Value| -> Markup {
            let reading = Reading {
                locale: l,
                zone,
                options: &options[at],
                people: &[],
                links: &[],
                files: &file_names,
            };
            let ids: Vec<i64> = match value {
                Value::File(id) => vec![*id],
                Value::Files(ids) => ids.clone(),
                _ => Vec::new(),
            };
            html! {
                @if field.ty.holds_documents() {
                    @for id in &ids {
                        @let name = file_names.iter().find(|(d, _)| d == id).map_or("file", |(_, n)| n.as_str());
                        a.nx-file href={ "/p/" (token) "/files/" (id) "/" (page::encode(name)) } rel="noreferrer" { (name) } " "
                    }
                } @else if field.ty == FieldType::RichText {
                    @if let Value::Text(text) = value { (no50kyear_core::rich::plain(text)) }
                } @else {
                    (value.show_as(field.ty, &reading))
                }
            }
        };
        let body = html! {
            main.nx-public {
                h1 { (share.label) }
                p.nx-note { (i18n::t(l, "link.public_note")) }
                @if found.records.is_empty() {
                    p.nx-empty { (i18n::t(l, "link.empty")) }
                } @else {
                    div.nx-public-table {
                        table {
                            thead { tr { @for f in &columns { th scope="col" { (heading(f)) } } } }
                            tbody {
                                @for record in &found.records {
                                    tr { @for (at, f) in columns.iter().enumerate() { td { (cell(at, f, record.value(f.id))) } } }
                                }
                            }
                        }
                    }
                }
                nav.nx-public-pages {
                    @if !at.after.is_empty() {
                        a href={ "/p/" (token) } { (i18n::t(l, "link.first_page")) }
                    }
                    @if let Some(next) = &found.next {
                        " " a href={ "/p/" (token) "?after=" (page::encode(next)) } { (i18n::t(l, "link.next_page")) }
                    }
                }
            }
        };
        Ok::<_, Error>(page::bare(l, &share.label, None, body))
    }
    .await;
    match built {
        Ok(markup) => private(markup.into_response()),
        Err(e) => private(respond(&e, &visitor)),
    }
}

pub async fn file(
    State(state): State<AppState>,
    visitor: Visitor,
    client: Client,
    Path((token, doc, _name)): Path<(String, String, String)>,
    Query(wanted): Query<crate::files::Wanted>,
    headers: HeaderMap,
) -> Response {
    let found = async {
        let none = || Error::new(ErrorKind::NotFound, "file.not_found");
        let (share, mut tx, catalog, _) = opened(&state, &visitor, &client, &token).await?;
        if !share.files {
            return Err(none());
        }
        let id: i64 = doc.parse().map_err(|_| none())?;
        let document = match state.files.find(&mut tx, share.workspace_id, id).await? {
            no50kyear_files::Found::Granted(document) => document,
            no50kyear_files::Found::IfHeld(pending) => {
                let held = shares::held(&mut tx, &catalog.plain, &share, pending.id()).await?;
                pending.grant(held)?
            }
        };
        let _ = tx.rollback().await;
        Ok::<_, Error>(document)
    }
    .await;
    match found {
        Ok(document) => {
            private(deliver(&state, &visitor, document, wanted.small(), &headers).await)
        }
        Err(e) => private(respond(&e, &visitor)),
    }
}

/// `GET /p/{token}/data/records.csv`, `…/records.json` (release 1.2) and `…/records.xlsx` (1.3):
/// the records of a link that gives them as data, as its page shows them —
/// the same fields, filter and order, read on the link's own policy — at
/// most `shares::DATA_MAX`. Files are named, not given.
pub async fn data(
    State(state): State<AppState>,
    visitor: Visitor,
    client: Client,
    Path((token, file)): Path<(String, String)>,
) -> Response {
    let l = visitor.locale;
    let built = async {
        let none = || Error::new(ErrorKind::NotFound, "link.not_found");
        let kind = match file.as_str() {
            "records.csv" => "csv",
            "records.json" => "json",
            // Release 1.3.
            "records.xlsx" => "xlsx",
            _ => return Err(none()),
        };
        let (share, mut tx, catalog, _) = opened(&state, &visitor, &client, &token).await?;
        if !share.def.data {
            return Err(none());
        }
        let catalog = catalog.shown;
        let records = Records::for_link(&mut tx, &catalog, &share).await?;
        let table = records.table();
        let readable = records.readable();
        let columns: Vec<_> = share
            .def
            .fields(table, share.files)
            .into_iter()
            .filter(|f| readable.iter().any(|r| r.id == f.id))
            .collect();
        let rows = records.link_data(&mut tx, &share, &columns).await?;
        let _ = tx.rollback().await;
        let name: String = share
            .label
            .chars()
            .map(|c| if c.is_alphanumeric() || "-_".contains(c) { c } else { '_' })
            .collect();
        if kind == "json" {
            let body = serde_json::json!({
                "label": share.label,
                "fields": columns.iter().map(|f| serde_json::json!({
                    "name": f.internal_name,
                    "label": catalog.label(Labelled::Field, f.id, l.into(), &f.name),
                })).collect::<Vec<_>>(),
                "records": rows.iter().map(|row| {
                    serde_json::Value::Object(columns.iter().zip(row).map(|(f, v)| (f.internal_name.clone(), v.clone())).collect())
                }).collect::<Vec<_>>(),
            });
            let mut answer = axum::Json(body).into_response();
            if let Ok(v) = HeaderValue::from_str(&format!("inline; filename=\"{name}.json\"")) {
                answer.headers_mut().insert(axum::http::header::CONTENT_DISPOSITION, v);
            }
            return Ok(answer);
        }
        // CSV as an export writes it: a byte order mark, formulas disarmed.
        let head: Vec<String> = columns
            .iter()
            .map(|f| catalog.label(Labelled::Field, f.id, l.into(), &f.name).to_string())
            .collect();
        let (out, kind_header) = if kind == "xlsx" {
            (
                shares::data_xlsx(&head, &rows)?,
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            )
        } else {
            (shares::data_csv(&head, &rows)?, "text/csv; charset=utf-8")
        };
        let mut answer = out.into_response();
        let headers = answer.headers_mut();
        headers.insert(
            axum::http::header::CONTENT_TYPE,
            HeaderValue::from_static(kind_header),
        );
        if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{name}.{kind}\"")) {
            headers.insert(axum::http::header::CONTENT_DISPOSITION, v);
        }
        Ok::<_, Error>(answer)
    }
    .await;
    match built {
        Ok(answer) => private(answer),
        Err(e) => private(respond(&e, &visitor)),
    }
}
