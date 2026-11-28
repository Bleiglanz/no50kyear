// SPDX-License-Identifier: MIT OR Apache-2.0

//! Collaboration (plan 5.6): comments on records, the notifications of
//! mentions, and bookmarks.
//!
//! - `…/t/{table}/r/{record}/comments` — the comments of a record under its
//!   form (GET, a fragment the form fetches), a new one (POST), and
//!   `…/comments/{comment}` (DELETE). They are read and written through
//!   `Records`, as the visitor: the policies of the table decide.
//! - `/notifications` — what the visitor was told, in every workspace;
//!   `POST /notifications/{id}` marks one read and leads to its record,
//!   `POST /notifications/read` marks all; `/notifications/count` is the
//!   number in the top bar.
//! - `POST /w/{ws}/bookmarks` keeps the address the browser is at (htmx
//!   sends it as `HX-Current-URL`) with the title of the page;
//!   `DELETE /w/{ws}/bookmarks/{id}` removes one; the workspace's start page
//!   lists them.

use crate::error::{message, respond};
use crate::page::{self, Page, Problems, form_start};
use crate::session::{AppState, SessionTx};
use crate::table::{place, zone};
use crate::workspace::Inside;
use axum::extract::{Path, State};
use axum::http::header::{CACHE_CONTROL, REFERER};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use maud::{Markup, html};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::format;
use no50kyear_core::i18n;
use no50kyear_records::comments::Comment;
use no50kyear_records::{Records, bookmarks, comments, notifications, people_of};
use uuid::Uuid;

fn fragment(body: Markup) -> Response {
    let mut response = (StatusCode::OK, body).into_response();
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn lines(text: &str) -> Markup {
    html! {
        @for (at, line) in text.lines().enumerate() {
            @if at > 0 { br; }
            (line)
        }
    }
}

// ---------------------------------------------------------------- comments

type RecordPath = Path<(String, String, String, String)>;

struct Shown<'a> {
    inside: &'a Inside,
    base: String,
    comments: Vec<Comment>,
    /// (id, name) of the members who can be mentioned.
    people: Vec<(Uuid, String)>,
    me: Uuid,
}

fn comments_block(shown: &Shown, body: &str, problems: &Problems) -> Markup {
    let inside = shown.inside;
    let l = inside.visitor.locale;
    let zone = zone(inside);
    let address = format!("{}/comments", shown.base);
    html! {
        section.nx-comments #nx-comments {
            h3 { (i18n::t(l, "comment.title")) }
            @if shown.comments.is_empty() {
                p.nx-note { (i18n::t(l, "comment.none")) }
            }
            ol.nx-comment-list {
                @for c in &shown.comments {
                    li.nx-comment data-comment=(c.id) {
                        div.nx-comment-head {
                            strong {
                                @if c.author_name.is_empty() { (i18n::t(l, "field.former_member")) } @else { (c.author_name) }
                            }
                            " · " (format::instant(l, c.created_at, zone))
                            @if c.author == shown.me || inside.admin() {
                                " "
                                form.nx-inline hx-delete={ (address) "/" (c.id) } hx-target="#nx-comments" hx-swap="outerHTML"
                                  hx-confirm=(i18n::t(l, "comment.remove_confirm")) {
                                    button.nx-link type="submit" { (i18n::t(l, "comment.remove")) }
                                }
                            }
                        }
                        @if !c.mentions.is_empty() {
                            p.nx-comment-mentions {
                                @for (_, name) in &c.mentions {
                                    span.nx-mention { "@" @if name.is_empty() { (i18n::t(l, "field.former_member")) } @else { (name) } }
                                    " "
                                }
                            }
                        }
                        p.nx-comment-body { (lines(&c.body)) }
                    }
                }
            }
            form.nx-form hx-post=(address) hx-target="#nx-comments" hx-swap="outerHTML" {
                (form_start(&inside.principal.csrf(), problems))
                label.nx-field {
                    span.nx-field-label { (i18n::t(l, "comment.new")) }
                    textarea name="body" rows="3" required aria-invalid=[problems.field("body").map(|_| "true")] { (body) }
                    @if let Some(problem) = problems.field("body") {
                        span.nx-field-error role="alert" { (problem) }
                    }
                }
                @if !shown.people.is_empty() {
                    details.nx-mentions {
                        summary { (i18n::t(l, "comment.mention")) }
                        @for (id, name) in &shown.people {
                            label.nx-check {
                                input type="checkbox" name="mention" value=(id);
                                span { (name) }
                            }
                        }
                    }
                    @if let Some(problem) = problems.field("mentions") {
                        span.nx-field-error role="alert" { (problem) }
                    }
                }
                button type="submit" { (i18n::t(l, "comment.add")) }
            }
        }
    }
}

/// Reads what the block of comments shows.
async fn shown<'a>(
    inside: &'a Inside,
    tx: &mut sqlx::PgConnection,
    records: &Records<'_>,
    base: String,
    record: i64,
) -> Result<Shown<'a>, Error> {
    let comments = records.comments(tx, record).await?;
    let me = inside.principal.user_id;
    let people = people_of(tx, inside.ws())
        .await?
        .into_iter()
        .filter(|p| p.id != me)
        .map(|p| (p.id, p.name))
        .collect();
    Ok(Shown {
        inside,
        base,
        comments,
        people,
        me,
    })
}

macro_rules! record {
    ($state:expr, $session:expr, $ws:expr, $app:expr, $table:expr, $record:expr => $inside:ident, $tx:ident, $records:ident, $id:ident, $base:ident) => {
        let ($inside, mut $tx) = match Inside::open_with_tx(&$state, $session, &$ws).await {
            Ok(opened) => opened,
            Err(answer) => return *answer,
        };
        let table_name = match place(&$inside, &$app, &$table, false) {
            Ok(place) => place.table.internal_name.clone(),
            Err(answer) => return *answer,
        };
        let $records = match Records::open(&mut $tx, &$inside.catalog, &table_name).await {
            Ok(records) => records,
            Err(e) => return respond(&e, &$inside.visitor),
        };
        let Ok($id) = $record.parse::<i64>() else {
            return respond(&crate::view::bad_request(), &$inside.visitor);
        };
        let $base = format!("/w/{}/a/{}/t/{}/r/{}", $inside.ws(), $app, table_name, $id);
    };
}

/// `GET …/r/{record}/comments` — the comments of a record and the form for one more.
pub async fn list(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, record)): RecordPath,
) -> Response {
    record!(state, session, ws, app, table, record => inside, tx, records, id, base);
    match shown(&inside, &mut tx, &records, base, id).await {
        Ok(shown) => fragment(comments_block(&shown, "", &Problems::none())),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// `POST …/r/{record}/comments` — a new comment as the visitor; whoever
/// it mentions is told, and mailed if there is a mail server.
pub async fn add(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, record)): RecordPath,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    record!(state, session, ws, app, table, record => inside, tx, records, id, base);
    let body = pairs
        .iter()
        .find(|(n, _)| n == "body")
        .map_or("", |(_, v)| v.as_str());
    let mentions: Vec<Uuid> = pairs
        .iter()
        .filter(|(n, _)| n == "mention")
        .filter_map(|(_, v)| v.parse().ok())
        .collect();
    let written = records.add_comment(&mut tx, id, body, &mentions).await;
    let written = match written {
        Ok(written) => written,
        Err(e) if Problems::belongs_in_form(&e) => {
            return match shown(&inside, &mut tx, &records, base, id).await {
                Ok(shown) => {
                    let status = StatusCode::from_u16(e.status())
                        .unwrap_or(StatusCode::UNPROCESSABLE_ENTITY);
                    let block = comments_block(&shown, body, &Problems::of(&e, &inside.visitor));
                    (status, block).into_response()
                }
                Err(e) => respond(&e, &inside.visitor),
            };
        }
        Err(e) => return respond(&e, &inside.visitor),
    };
    let block = match shown(&inside, &mut tx, &records, base.clone(), id).await {
        Ok(shown) => comments_block(&shown, "", &Problems::none()),
        Err(e) => return respond(&e, &inside.visitor),
    };
    if let Err(e) = tx.commit().await {
        return respond(&Error::internal(e), &inside.visitor);
    }
    let table_name = records.table().name.clone();
    state
        .auth
        .mail_mention(
            &inside.principal,
            inside.ws(),
            &table_name,
            &written.told,
            &base,
        )
        .await;
    fragment(block)
}

/// `DELETE …/r/{record}/comments/{comment}` — removes a comment: one's own,
/// or any for an administrator.
pub async fn remove(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, record, comment)): Path<(String, String, String, String, String)>,
) -> Response {
    record!(state, session, ws, app, table, record => inside, tx, records, id, base);
    let Ok(comment) = comment.parse::<i64>() else {
        return respond(&crate::view::bad_request(), &inside.visitor);
    };
    let done = async {
        records.remove_comment(&mut tx, id, comment).await?;
        let shown = shown(&inside, &mut tx, &records, base, id).await?;
        let block = comments_block(&shown, "", &Problems::none());
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(block)
    }
    .await;
    match done {
        Ok(block) => fragment(block),
        Err(e) => respond(&e, &inside.visitor),
    }
}

// ---------------------------------------------------------------- notifications

/// Where a notification leads, and what it says: the table and app as the
/// visitor's catalog names them, and the comment if they may read it.
struct Told {
    n: notifications::Notification,
    table: String,
    address: Option<String>,
    body: Option<String>,
}

async fn told(state: &AppState, session: SessionTx) -> Result<(SessionTx, Vec<Told>), Error> {
    let SessionTx {
        principal,
        visitor,
        mut tx,
    } = session;
    let all = notifications::list(&mut tx).await?;
    let mut out = Vec::new();
    for n in all {
        let catalog = state
            .catalog
            .get_in(&mut tx, n.workspace_id, visitor.locale.into())
            .await
            .ok();
        let found = catalog.as_ref().and_then(|c| {
            let table = c.shown.table_by_id(n.tbl_id)?;
            let app = c.shown.apps().iter().find(|a| a.id == table.app_id)?;
            Some((
                table.name.clone(),
                app.internal_name.clone(),
                table.internal_name.clone(),
            ))
        });
        let body = match found {
            Some(_) => comments::readable_body(&mut tx, &n.schema, n.tbl_id, n.comment_id).await?,
            None => None,
        };
        out.push(Told {
            table: found.as_ref().map(|f| f.0.clone()).unwrap_or_default(),
            address: found.map(|(_, app, table)| {
                format!("/w/{}/a/{app}/t/{table}/r/{}", n.workspace_id, n.rec_id)
            }),
            body,
            n,
        });
    }
    Ok((
        SessionTx {
            principal,
            visitor,
            tx,
        },
        out,
    ))
}

/// `GET /notifications` — what the visitor was told, newest first.
pub async fn page(State(state): State<AppState>, session: SessionTx) -> Response {
    let visitor = session.visitor.clone();
    let (session, all) = match told(&state, session).await {
        Ok(found) => found,
        Err(e) => return respond(&e, &visitor),
    };
    let l = visitor.locale;
    let zone: chrono_tz::Tz = session
        .principal
        .time_zone
        .parse()
        .unwrap_or(chrono_tz::UTC);
    let content = html! {
        h1 { (i18n::t(l, "notification.title")) }
        @if all.iter().any(|t| !t.n.read) {
            form.nx-form method="post" action="/notifications/read" {
                input type="hidden" name=(crate::session::CSRF_FIELD) value=(session.principal.csrf());
                button type="submit" { (i18n::t(l, "notification.all_read")) }
            }
        }
        @if all.is_empty() {
            p.nx-empty { (i18n::t(l, "notification.none")) }
        }
        ol.nx-notifications {
            @for t in &all {
                li.nx-notification data-read[t.n.read] {
                    p {
                        strong {
                            (i18n::t_with(l, "notification.mention", &[
                                ("who", if t.n.actor.is_empty() { i18n::t(l, "field.former_member") } else { t.n.actor.clone() }),
                                ("workspace", t.n.workspace.clone()),
                            ]))
                        }
                        " · " (format::instant(l, t.n.created_at, zone))
                    }
                    @match &t.body {
                        Some(body) => {
                            p.nx-note { (t.table) }
                            blockquote.nx-comment-body { (lines(body)) }
                        }
                        None => p.nx-note { (i18n::t(l, "notification.not_readable")) },
                    }
                    @if t.address.is_some() && t.body.is_some() {
                        form.nx-inline method="post" action={ "/notifications/" (t.n.id) } {
                            input type="hidden" name=(crate::session::CSRF_FIELD) value=(session.principal.csrf());
                            button type="submit" { (i18n::t(l, "notification.open")) }
                        }
                    }
                }
            }
        }
    };
    let page = Page {
        title: i18n::t(l, "notification.title"),
        workspace: None,
        content,
        panel: None,
    };
    page::render(StatusCode::OK, &visitor, &session.principal, page)
}

/// `GET /notifications/count` — the link of the top bar with the number of
/// notifications not read.
pub async fn count(session: SessionTx) -> Response {
    let SessionTx {
        visitor, mut tx, ..
    } = session;
    let l = visitor.locale;
    match notifications::unread(&mut tx).await {
        Ok(n) => fragment(html! {
            (i18n::t(l, "notification.title"))
            @if n > 0 { " " span.nx-badge { (n) } }
        }),
        Err(e) => respond(&e, &visitor),
    }
}

/// `POST /notifications/{id}` — marks one read and leads to its record.
pub async fn open(
    State(state): State<AppState>,
    session: SessionTx,
    Path(id): Path<String>,
) -> Response {
    let Ok(id) = id.parse::<i64>() else {
        return respond(&crate::view::bad_request(), &session.visitor);
    };
    let SessionTx {
        visitor, mut tx, ..
    } = session;
    let marked = async {
        let n = notifications::mark_read(&mut tx, Some(id))
            .await?
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "notification.not_found"))?;
        let catalog = state.catalog.get(&mut tx, n.workspace_id).await?;
        let table = catalog
            .table_by_id(n.tbl_id)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "notification.not_found"))?;
        let app = catalog
            .apps()
            .iter()
            .find(|a| a.id == table.app_id)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "notification.not_found"))?;
        let to = format!(
            "/w/{}/a/{}/t/{}/r/{}",
            n.workspace_id, app.internal_name, table.internal_name, n.rec_id
        );
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(to)
    }
    .await;
    match marked {
        Ok(to) => page::go(&visitor, &to),
        Err(e) => respond(&e, &visitor),
    }
}

/// `POST /notifications/read` — marks all read.
pub async fn all_read(session: SessionTx) -> Response {
    let SessionTx {
        visitor, mut tx, ..
    } = session;
    let done = async {
        notifications::mark_read(&mut tx, None).await?;
        tx.commit().await.map_err(Error::internal)
    }
    .await;
    match done {
        Ok(()) => page::go(&visitor, "/notifications"),
        Err(e) => respond(&e, &visitor),
    }
}

// ---------------------------------------------------------------- bookmarks

/// The visitor's bookmarks in the workspace, for its start page.
pub(crate) async fn bookmarks_of(inside: &Inside, tx: &mut sqlx::PgConnection) -> Markup {
    let l = inside.visitor.locale;
    let all = match bookmarks::list(tx, inside.ws()).await {
        Ok(all) => all,
        Err(e) => {
            return html! { p.nx-note { (message(&e, l, &inside.visitor.request_id)) } };
        }
    };
    html! {
        section #nx-bookmarks {
            h2 { (i18n::t(l, "bookmark.list")) }
            @if all.is_empty() {
                p.nx-note { (i18n::t(l, "bookmark.none")) }
            }
            ul.nx-bookmarks {
                @for b in &all {
                    li {
                        a href=(b.path) { (b.title) }
                        " "
                        form.nx-inline hx-delete={ "/w/" (inside.ws()) "/bookmarks/" (b.id) } hx-target="#nx-bookmarks" hx-swap="outerHTML" {
                            button.nx-link type="submit" { (i18n::t(l, "bookmark.remove")) }
                        }
                    }
                }
            }
        }
    }
}

/// The address the browser is at: path and query, from htmx's
/// `HX-Current-URL` or else the referrer.
fn current_path(headers: &HeaderMap) -> Option<String> {
    let url = headers
        .get("hx-current-url")
        .or_else(|| headers.get(REFERER))?
        .to_str()
        .ok()?;
    let after_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
    let path = &after_scheme[after_scheme.find('/')?..];
    Some(path.to_string())
}

#[derive(serde::Deserialize, Default)]
pub struct NewBookmark {
    #[serde(default)]
    title: String,
}

/// `POST /w/{ws}/bookmarks` — keeps the address the browser is at.
pub async fn add_bookmark(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
    headers: HeaderMap,
    axum::Form(given): axum::Form<NewBookmark>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let l = inside.visitor.locale;
    let done = async {
        let path = current_path(&headers).ok_or_else(crate::view::bad_request)?;
        // The title of the page without the workspace it is in.
        let title = given
            .title
            .rsplit_once(" · ")
            .map_or(given.title.as_str(), |(t, _)| t);
        bookmarks::add(&mut tx, inside.ws(), title, &path).await?;
        tx.commit().await.map_err(Error::internal)
    }
    .await;
    match done {
        Ok(()) => fragment(html! {
            p.nx-message-ok role="status" { (i18n::t(l, "bookmark.kept")) }
        }),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// `DELETE /w/{ws}/bookmarks/{id}` — removes a bookmark of the visitor.
pub async fn remove_bookmark(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, id)): Path<(String, String)>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let done = async {
        let id = id.parse::<i64>().map_err(|_| crate::view::bad_request())?;
        bookmarks::remove(&mut tx, inside.ws(), id).await
    }
    .await;
    if let Err(e) = done {
        return respond(&e, &inside.visitor);
    }
    let block = bookmarks_of(&inside, &mut tx).await;
    if let Err(e) = tx.commit().await {
        return respond(&Error::internal(e), &inside.visitor);
    }
    fragment(block)
}
