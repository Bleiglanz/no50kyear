// SPDX-License-Identifier: MIT OR Apache-2.0

//! The documents area of a workspace (plan 7.4, PROGRESS Q147), for its
//! members: `/w/{ws}/documents` shows the folders at the top or the
//! folders and files of one folder (`?folder=`), or the files whose name or
//! text has the words of `?q=` — filed ones in folders the visitor sees
//! and those of records they read. `…/documents/files/{doc}` shows a file
//! with the records that hold it and its links. Administrators and editors
//! make, rename and remove folders, file what they uploaded
//! (`assets/js/documents.js` uploads through `POST /w/{ws}/files` and
//! files it here), move files and take them out.
//!
//! A link (`…/files/{doc}/shares`, and `nx.files.share` through
//! `/_nx/w/{ws}/files/{doc}/shares`) is made by whoever may have the file
//! and gives it to anyone who has the address `/f/{token}` until it
//! expires or is ended; the token is shown once and kept as its SHA-256.
//! The address is left out of the log like that of a public link.

use crate::error::respond;
use crate::files::{address, deliver, reachable};
use crate::members::{role_choices, role_limit, sent_roles};
use crate::page::{self, Problems, field, form_start};
use crate::session::{AppState, SessionTx, Visitor};
use crate::workspace::Inside;
use axum::extract::{Path, Query, State};
use axum::http::header::{CACHE_CONTROL, REFERRER_POLICY};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use maud::{Markup, html};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::format;
use no50kyear_core::i18n::{self, Locale};
use no50kyear_records::documents::{self, Filed, Folder, Holder, Share};
use serde::Deserialize;

type Tx = sqlx::Transaction<'static, sqlx::Postgres>;

fn base(ws: i64) -> String {
    format!("/w/{ws}/documents")
}

fn number(text: &str) -> Result<i64, Error> {
    text.parse()
        .map_err(|_| Error::new(ErrorKind::NotFound, "file.not_found"))
}

fn size(l: Locale, bytes: i64) -> String {
    i18n::t_with(
        l,
        "documents.size_kb",
        &[("size", format::integer(l, (bytes + 1023) / 1024))],
    )
}

async fn opened(
    state: &AppState,
    session: SessionTx,
    ws: &str,
) -> Result<(Inside, Tx), Box<Response>> {
    Inside::open_with_tx(state, session, ws).await
}

#[derive(Deserialize, Default)]
pub struct Wanted {
    #[serde(default)]
    folder: String,
    #[serde(default)]
    q: String,
}

fn crumbs(l: Locale, ws: i64, trail: &[Folder]) -> Markup {
    html! {
        nav.nx-crumbs aria-label=(i18n::t(l, "documents.where")) {
            a href=(base(ws)) { (i18n::t(l, "documents.title")) }
            @for f in trail {
                " / "
                a href={ (base(ws)) "?folder=" (f.id) } { (f.name) }
            }
        }
    }
}

fn file_rows(inside: &Inside, files: &[Filed], all: &[Folder], show_folder: bool) -> Markup {
    let l = inside.visitor.locale;
    let ws = inside.ws();
    let zone = crate::table::zone(inside);
    html! {
        @for f in files {
            tr data-doc=(f.id) {
                td { a href={ (base(ws)) "/files/" (f.id) } { (f.file_name) } }
                @if show_folder {
                    td {
                        @match f.folder.and_then(|id| all.iter().find(|x| x.id == id)) {
                            Some(folder) => a href={ (base(ws)) "?folder=" (folder.id) } { (folder.name) },
                            None => span.nx-note { (i18n::t(l, "documents.in_records")) },
                        }
                    }
                }
                td { (size(l, f.size_bytes)) }
                td { (format::instant(l, f.created_at, zone)) }
                td { a href=(address(ws, f.id, &f.file_name)) download { (i18n::t(l, "documents.download")) } }
            }
        }
    }
}

/// `GET /w/{ws}/documents` — the top, a folder, or what a search found.
pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
    Query(wanted): Query<Wanted>,
) -> Response {
    let (inside, mut tx) = match opened(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let l = inside.visitor.locale;
    let workspace = inside.ws();
    let shown = async {
        let all = documents::folders(&mut tx, workspace).await?;
        let writer = documents::may_write(&mut tx, workspace).await?;
        let words = wanted.q.trim().to_string();
        if !words.is_empty() {
            let catalog = state.catalog.get(&mut tx, workspace).await?;
            let found = documents::search(&mut tx, &catalog, &words).await?;
            return Ok::<_, Error>((all, writer, None, Vec::new(), found, Some(words)));
        }
        let here = match wanted.folder.trim() {
            "" => None,
            id => Some(documents::folder(&mut tx, workspace, number(id)?).await?),
        };
        let files = match &here {
            Some(f) => documents::list(&mut tx, workspace, f.id).await?,
            None => Vec::new(),
        };
        Ok((all, writer, here, files, Vec::new(), None))
    }
    .await;
    drop(tx);
    let (all, writer, here, files, found, words) = match shown {
        Ok(shown) => shown,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let roles = if inside.admin() {
        role_choices(&state, &inside).await
    } else {
        Vec::new()
    };
    let title = match &here {
        Some(f) => f.name.clone(),
        None => i18n::t(l, "documents.title"),
    };
    let trail = here
        .as_ref()
        .map(|f| documents::path(&all, f.id))
        .unwrap_or_default();
    let children: Vec<&Folder> = all
        .iter()
        .filter(|f| f.parent == here.as_ref().map(|h| h.id))
        .collect();
    let csrf = inside.principal.csrf();
    let content = html! {
        (crumbs(l, workspace, &trail))
        h1 { (title) }
        form.nx-row role="search" method="get" action=(base(workspace)) {
            input type="search" name="q" value=[words.as_deref()]
              aria-label=(i18n::t(l, "documents.search")) placeholder=(i18n::t(l, "documents.search"));
            button type="submit" { (i18n::t(l, "documents.search")) }
        }
        @if let Some(words) = &words {
            p.nx-note { (i18n::t_with(l, "documents.found", &[("count", found.len().to_string()), ("words", words.clone())])) }
            @if !found.is_empty() {
                table.nx-documents {
                    thead { tr {
                        th { (i18n::t(l, "form.name")) } th { (i18n::t(l, "documents.folder")) }
                        th { (i18n::t(l, "documents.size")) } th { (i18n::t(l, "documents.added")) } th {}
                    } }
                    tbody { (file_rows(&inside, &found, &all, true)) }
                }
            }
        } @else {
            @if children.is_empty() && files.is_empty() {
                @if here.is_some() {
                    p.nx-note { (i18n::t(l, "documents.empty")) }
                } @else {
                    p.nx-note { (i18n::t(l, "documents.none")) }
                }
            } @else {
                table.nx-documents {
                    thead { tr {
                        th { (i18n::t(l, "form.name")) } th { (i18n::t(l, "documents.size")) }
                        th { (i18n::t(l, "documents.added")) } th {}
                    } }
                    tbody {
                        @for f in &children {
                            tr.nx-folder {
                                td colspan="4" { a href={ (base(workspace)) "?folder=" (f.id) } { "📁 " (f.name) } }
                            }
                        }
                        (file_rows(&inside, &files, &all, false))
                    }
                }
            }
            @if writer {
                @if let Some(f) = &here {
                    div.nx-row {
                        label.nx-field {
                            span.nx-field-label { (i18n::t(l, "documents.upload")) }
                            input type="file" multiple data-nx-documents=(base(workspace))
                              data-upload={ "/w/" (workspace) "/files" } data-folder=(f.id)
                              data-failed=(i18n::t(l, "documents.upload_failed"));
                        }
                    }
                }
                form.nx-form method="post" action={ (base(workspace)) "/folders" } {
                    (form_start(&csrf, &Problems::none()))
                    @if let Some(f) = &here { input type="hidden" name="parent" value=(f.id); }
                    div.nx-row {
                        (field(&i18n::t(l, "documents.new_folder"), "name", "text", "", true, &Problems::none()))
                        button type="submit" { (i18n::t(l, "documents.make_folder")) }
                    }
                }
                @if let Some(f) = &here {
                    details.nx-folder-settings {
                        summary { (i18n::t(l, "documents.folder_settings")) }
                        form.nx-form method="post" action={ (base(workspace)) "/folders/" (f.id) } {
                            (form_start(&csrf, &Problems::none()))
                            (field(&i18n::t(l, "form.name"), "name", "text", &f.name, true, &Problems::none()))
                            @if inside.admin() {
                                (role_limit(&i18n::t(l, "documents.readers"), &i18n::t(l, "documents.readers_limit"),
                                    "read", &roles, f.read_roles.as_deref()))
                            }
                            button type="submit" { (i18n::t(l, "form.save")) }
                        }
                        form.nx-inline method="post" action={ (base(workspace)) "/folders/" (f.id) "/delete" } {
                            (form_start(&csrf, &Problems::none()))
                            button.nx-danger type="submit" { (i18n::t(l, "documents.delete_folder")) }
                        }
                    }
                }
            }
        }
    };
    inside.page(&title, None, content, None)
}

#[derive(Deserialize, Default)]
pub struct NewFolder {
    #[serde(default)]
    name: String,
    #[serde(default)]
    parent: String,
}

/// `POST /w/{ws}/documents/folders` — a new folder; then it is shown.
pub async fn create_folder(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
    axum::Form(given): axum::Form<NewFolder>,
) -> Response {
    let (inside, mut tx) = match opened(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let made = async {
        let parent = match given.parent.trim() {
            "" => None,
            id => Some(number(id)?),
        };
        let id = documents::create_folder(&mut tx, inside.ws(), parent, &given.name).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(id)
    }
    .await;
    match made {
        Ok(id) => page::go(
            &inside.visitor,
            &format!("{}?folder={id}", base(inside.ws())),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// `POST /w/{ws}/documents/folders/{folder}` — renames a folder and, for
/// administrators, sets who reads it.
pub async fn change_folder(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, folder)): Path<(String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let (inside, mut tx) = match opened(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let done = async {
        let id = number(&folder)?;
        let name = pairs
            .iter()
            .find(|(k, _)| k == "name")
            .map_or("", |(_, v)| v.as_str());
        let roles = sent_roles(pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())), "read");
        documents::change_folder(&mut tx, inside.ws(), id, name, roles.as_deref()).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(id)
    }
    .await;
    match done {
        Ok(id) => page::go(
            &inside.visitor,
            &format!("{}?folder={id}", base(inside.ws())),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// `POST /w/{ws}/documents/folders/{folder}/delete` — removes an empty
/// folder; then the one above is shown.
pub async fn delete_folder(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, folder)): Path<(String, String)>,
) -> Response {
    let (inside, mut tx) = match opened(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let done = async {
        let id = number(&folder)?;
        let parent = documents::folder(&mut tx, inside.ws(), id).await?.parent;
        documents::delete_folder(&mut tx, inside.ws(), id).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(parent)
    }
    .await;
    match done {
        Ok(Some(parent)) => page::go(
            &inside.visitor,
            &format!("{}?folder={parent}", base(inside.ws())),
        ),
        Ok(None) => page::go(&inside.visitor, &base(inside.ws())),
        Err(e) => respond(&e, &inside.visitor),
    }
}

#[derive(Deserialize, Default)]
pub struct Filing {
    #[serde(default)]
    document: String,
    #[serde(default)]
    folder: String,
}

/// `POST /w/{ws}/documents/files` — files a document in a folder: one the
/// visitor uploaded (or any, for an administrator), or one filed already
/// (a move). Answers 204.
pub async fn file(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
    axum::Form(given): axum::Form<Filing>,
) -> Response {
    let (inside, mut tx) = match opened(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let done = async {
        let document = number(&given.document)?;
        let folder = number(&given.folder)?;
        let granted = matches!(
            state.files.find(&mut tx, inside.ws(), document).await?,
            no50kyear_files::Found::Granted(_)
        );
        documents::file(&mut tx, inside.ws(), document, folder, granted).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(folder)
    }
    .await;
    match done {
        Ok(folder) => page::go(
            &inside.visitor,
            &format!("{}?folder={folder}", base(inside.ws())),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// `POST /w/{ws}/documents/files/{doc}/out` — takes a file out of the
/// area; the folder it was in is shown.
pub async fn unfile(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, doc)): Path<(String, String)>,
) -> Response {
    let (inside, mut tx) = match opened(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let done = async {
        let document = number(&doc)?;
        let folder: Option<i64> = sqlx::query_scalar(
            "SELECT folder_id FROM meta.document WHERE workspace_id = $1 AND id = $2",
        )
        .bind(inside.ws())
        .bind(document)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Error::internal)?
        .flatten();
        documents::unfile(&mut tx, inside.ws(), document).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(folder)
    }
    .await;
    match done {
        Ok(Some(folder)) => page::go(
            &inside.visitor,
            &format!("{}?folder={folder}", base(inside.ws())),
        ),
        Ok(None) => page::go(&inside.visitor, &base(inside.ws())),
        Err(e) => respond(&e, &inside.visitor),
    }
}

fn holder_links(l: Locale, ws: i64, holders: &[Holder]) -> Markup {
    html! {
        @if holders.is_empty() {
            p.nx-note { (i18n::t(l, "documents.no_records")) }
        } @else {
            ul.nx-holders {
                @for h in holders {
                    li { a href={ "/w/" (ws) "/a/" (h.app) "/t/" (h.table) "/r/" (h.record) } {
                        (h.table_name) " #" (h.record)
                    } }
                }
            }
        }
    }
}

fn share_list(inside: &Inside, document: i64, shares: &[Share]) -> Markup {
    let l = inside.visitor.locale;
    let zone = crate::table::zone(inside);
    let ws = inside.ws();
    html! {
        @if shares.is_empty() {
            p.nx-note { (i18n::t(l, "documents.no_links")) }
        } @else {
            ul {
                @for s in shares {
                    li { (i18n::t_with(l, "documents.link_until", &[("until", format::instant(l, s.expires_at, zone))])) }
                }
            }
            form.nx-inline method="post" action={ (base(ws)) "/files/" (document) "/shares/end" } {
                (form_start(&inside.principal.csrf(), &Problems::none()))
                button.nx-danger type="submit" { (i18n::t(l, "documents.end_links")) }
            }
        }
    }
}

/// `GET /w/{ws}/documents/files/{doc}` — a file: where it is filed, the
/// records that hold it, its links.
pub async fn file_page(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, doc)): Path<(String, String)>,
) -> Response {
    let (inside, mut tx) = match opened(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let workspace = inside.ws();
    let found = async {
        let id = number(&doc)?;
        let (document, _) = reachable(&state, &mut tx, workspace, id).await?;
        let catalog = state.catalog.get(&mut tx, workspace).await?;
        let holders = documents::holders(&mut tx, &catalog, &[id])
            .await?
            .remove(&id)
            .unwrap_or_default();
        let all = documents::folders(&mut tx, workspace).await?;
        let folder: Option<i64> = sqlx::query_scalar(
            "SELECT folder_id FROM meta.document WHERE workspace_id = $1 AND id = $2",
        )
        .bind(workspace)
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(Error::internal)?;
        let shares = documents::shares(&mut tx, workspace, id).await?;
        let writer = documents::may_write(&mut tx, workspace).await?;
        Ok::<_, Error>((document, holders, all, folder, shares, writer))
    }
    .await;
    drop(tx);
    let (document, holders, all, folder, shares, writer) = match found {
        Ok(found) => found,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let l = inside.visitor.locale;
    let zone = crate::table::zone(&inside);
    let csrf = inside.principal.csrf();
    let trail = folder
        .filter(|id| all.iter().any(|f| f.id == *id))
        .map(|id| documents::path(&all, id))
        .unwrap_or_default();
    let content = html! {
        (crumbs(l, workspace, &trail))
        h1 { (document.file_name) }
        p.nx-note {
            (size(l, document.size_bytes)) " · " (document.content_type) " · "
            (format::instant(l, document.created_at, zone))
        }
        p { a href=(address(workspace, document.id, &document.file_name)) download { (i18n::t(l, "documents.download")) } }
        h2 { (i18n::t(l, "documents.records")) }
        (holder_links(l, workspace, &holders))
        @if writer && !all.is_empty() {
            h2 { (i18n::t(l, "documents.file_in")) }
            form.nx-form.nx-row method="post" action={ (base(workspace)) "/files" } {
                (form_start(&csrf, &Problems::none()))
                input type="hidden" name="document" value=(document.id);
                select name="folder" aria-label=(i18n::t(l, "documents.folder")) {
                    @for f in &all {
                        option value=(f.id) selected[folder == Some(f.id)] {
                            (documents::path(&all, f.id).iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(" / "))
                        }
                    }
                }
                button type="submit" { (i18n::t(l, "documents.file_here")) }
            }
            @if folder.is_some() {
                form.nx-inline method="post" action={ (base(workspace)) "/files/" (document.id) "/out" } {
                    (form_start(&csrf, &Problems::none()))
                    button.nx-danger type="submit" { (i18n::t(l, "documents.take_out")) }
                }
                p.nx-note { (i18n::t(l, "documents.take_out_hint")) }
            }
        }
        h2 { (i18n::t(l, "documents.links")) }
        p.nx-note { (i18n::t(l, "documents.links_hint")) }
        (share_list(&inside, document.id, &shares))
        form.nx-form.nx-row method="post" action={ (base(workspace)) "/files/" (document.id) "/shares" }
          hx-post={ (base(workspace)) "/files/" (document.id) "/shares" } hx-target="this" hx-swap="outerHTML" {
            (form_start(&csrf, &Problems::none()))
            (field(&i18n::t(l, "documents.days"), "days", "number", "7", true, &Problems::none()))
            button type="submit" { (i18n::t(l, "documents.share")) }
        }
    };
    inside.page(&document.file_name, None, content, None)
}

#[derive(Deserialize, Default)]
pub struct Sharing {
    #[serde(default)]
    days: String,
}

/// Makes a link to a file the visitor may have; its address and its end.
async fn make_share(
    state: &AppState,
    inside: &Inside,
    tx: &mut Tx,
    doc: &str,
    days: &str,
) -> Result<(String, chrono::DateTime<chrono::Utc>), Error> {
    let id = number(doc)?;
    reachable(state, tx, inside.ws(), id).await?;
    let days = days.trim().parse().unwrap_or(0);
    let (token, until) = documents::share(tx, inside.ws(), id, days).await?;
    // The address on this server; the browser makes it whole (as a public
    // link's, `shares.rs`).
    Ok((format!("/f/{token}"), until))
}

/// `POST /w/{ws}/documents/files/{doc}/shares` — a new link, shown this
/// once.
pub async fn share(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, doc)): Path<(String, String)>,
    axum::Form(given): axum::Form<Sharing>,
) -> Response {
    let (inside, mut tx) = match opened(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let made = async {
        let made = make_share(&state, &inside, &mut tx, &doc, &given.days).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(made)
    }
    .await;
    let l = inside.visitor.locale;
    match made {
        Ok((url, until)) => {
            let zone = crate::table::zone(&inside);
            let shown = html! {
                div.nx-share-made {
                    p { (i18n::t_with(l, "documents.link_made", &[("until", format::instant(l, until, zone))])) }
                    p { a.nx-share-link href=(url) rel="noreferrer" { (i18n::t(l, "documents.the_link")) } }
                    p.nx-note { (i18n::t(l, "documents.link_once")) }
                }
            };
            let mut response = (StatusCode::OK, shown).into_response();
            response
                .headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// `POST /w/{ws}/documents/files/{doc}/shares/end` — ends the links the
/// visitor may end; the file is shown again.
pub async fn unshare(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, doc)): Path<(String, String)>,
) -> Response {
    let (inside, mut tx) = match opened(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let done = async {
        let id = number(&doc)?;
        reachable(&state, &mut tx, inside.ws(), id).await?;
        documents::unshare(&mut tx, inside.ws(), id).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(id)
    }
    .await;
    match done {
        Ok(id) => page::go(
            &inside.visitor,
            &format!("{}/files/{id}", base(inside.ws())),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}

#[derive(Deserialize, Default)]
pub struct SharingJson {
    #[serde(default)]
    days: Option<i64>,
}

/// `POST /_nx/w/{ws}/files/{doc}/shares` — `nx.files.share(id, { days })`:
/// `{ url, expires }`.
pub async fn share_json(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, doc)): Path<(String, String)>,
    body: axum::body::Bytes,
) -> Response {
    let (inside, mut tx) = match opened(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let made = async {
        let asked: SharingJson = if body.is_empty() {
            SharingJson::default()
        } else {
            serde_json::from_slice(&body)
                .map_err(|_| Error::new(ErrorKind::BadRequest, "request.not_valid"))?
        };
        let days = asked.days.unwrap_or(7).to_string();
        let made = make_share(&state, &inside, &mut tx, &doc, &days).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(made)
    }
    .await;
    match made {
        Ok((url, until)) => {
            axum::Json(serde_json::json!({ "url": url, "expires": until.to_rfc3339() }))
                .into_response()
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// `DELETE /_nx/w/{ws}/files/{doc}/shares` — `nx.files.unshare(id)`:
/// `{ ended }`.
pub async fn unshare_json(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, doc)): Path<(String, String)>,
) -> Response {
    let (inside, mut tx) = match opened(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let done = async {
        let id = number(&doc)?;
        reachable(&state, &mut tx, inside.ws(), id).await?;
        let ended = documents::unshare(&mut tx, inside.ws(), id).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(ended)
    }
    .await;
    match done {
        Ok(ended) => axum::Json(serde_json::json!({ "ended": ended })).into_response(),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// `GET /f/{token}` — the file of a valid link, to anyone who has it.
/// Never kept, never sent on as a referrer, not for search engines.
pub async fn shared(
    State(state): State<AppState>,
    visitor: Visitor,
    Path(token): Path<String>,
    headers: HeaderMap,
) -> Response {
    let found = async {
        let mut conn = state.db.app.acquire().await.map_err(Error::internal)?;
        state.files.shared(&mut conn, &token).await
    }
    .await;
    let mut response = match found {
        Ok(document) => deliver(&state, &visitor, document, false, &headers).await,
        Err(e) => respond(&e, &visitor),
    };
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    headers.insert(
        HeaderName::from_static("x-robots-tag"),
        HeaderValue::from_static("noindex, nofollow"),
    );
    response
}
