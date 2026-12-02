// SPDX-License-Identifier: MIT OR Apache-2.0

//! The backups of a workspace (plan 7.8, `/w/{ws}/settings/backups`), for
//! its administrators: the archives of the backup directory that belong to
//! it, newest first, a backup written now, one downloaded, one restored as
//! a new workspace of the organization, or put in the place of what this
//! workspace holds — after a confirmation. The archives are those of
//! `no50kyear backup` and of the nightly job; whatever is done with them
//! goes through `no50kyear-files` and `no50kyear-ddl` with the visitor as
//! the person who does it, which check the rights themselves (restoring as
//! new: an administrator of the organization). Writing and downloading are
//! in the audit log.

use crate::error::respond;
use crate::page::{self, Problems, form_start};
use crate::session::{AppState, SessionTx};
use crate::workspace::Inside;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE};
use axum::response::{IntoResponse, Response};
use maud::{Markup, html};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::{format, i18n};
use no50kyear_files::backup::{Backup, backup_named, backup_path, backups_of};
use serde::Deserialize;

fn address(inside: &Inside) -> String {
    format!("/w/{}/settings/backups", inside.ws())
}

fn content(inside: &Inside, dir: Option<&std::path::Path>, list: &[Backup]) -> Markup {
    let l = inside.visitor.locale;
    let here = address(inside);
    let zone = crate::table::zone(inside);
    html! {
        h1 { (i18n::t(l, "backups.title")) }
        p { (i18n::t(l, "backups.what")) }
        @if dir.is_none() {
            p.nx-empty #nx-backups-none { (i18n::t(l, "backups.no_directory")) }
        } @else {
            form.nx-form method="post" action=(here) hx-post=(here) hx-target="#nx-content" {
                (form_start(&inside.principal.csrf(), &Problems::none()))
                button type="submit" { (i18n::t(l, "backups.write")) }
            }
            @if list.is_empty() {
                p.nx-empty { (i18n::t(l, "backups.empty")) }
            } @else {
                table.nx-table #nx-backups {
                    thead { tr {
                        th { (i18n::t(l, "backups.made_at")) }
                        th { (i18n::t(l, "backups.size")) }
                        th { (i18n::t(l, "backups.restore_new")) }
                        th { (i18n::t(l, "backups.replace")) }
                    } }
                    tbody {
                        @for b in list {
                            @let at = format!("{here}/{}", b.name);
                            tr data-backup=(b.name) {
                                td { a href=(at) download { (format::instant(l, b.made_at, zone)) } }
                                td.nx-number { (i18n::t_with(l, "documents.size_kb", &[("size", format::integer(l, (b.bytes as i64 + 1023) / 1024))])) }
                                td {
                                    form.nx-inline method="post" action={ (at) "/restore" } hx-post={ (at) "/restore" } hx-target="#nx-content" {
                                        (form_start(&inside.principal.csrf(), &Problems::none()))
                                        input type="text" name="name" placeholder=(i18n::t(l, "backups.new_name"))
                                          aria-label=(i18n::t(l, "backups.new_name"));
                                        button type="submit" { (i18n::t(l, "backups.restore_new")) }
                                    }
                                }
                                td {
                                    form.nx-inline method="post" action={ (at) "/replace" } hx-post={ (at) "/replace" } hx-target="#nx-content"
                                      hx-confirm=(i18n::t(l, "backups.replace_confirm")) {
                                        (form_start(&inside.principal.csrf(), &Problems::none()))
                                        label.nx-check {
                                            input type="checkbox" name="confirm" value="1" required;
                                            span { (i18n::t(l, "backups.replace_understood")) }
                                        }
                                        button.nx-danger type="submit" { (i18n::t(l, "backups.replace")) }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            p.nx-note { (i18n::t(l, "backups.note")) }
        }
    }
}

fn render(state: &AppState, inside: &Inside) -> Response {
    let l = inside.visitor.locale;
    let dir = state.backups.as_deref().map(|d| d.as_path());
    let list = dir.map(|d| backups_of(d, inside.ws())).unwrap_or_default();
    inside.page(
        &i18n::t(l, "backups.title"),
        None,
        content(inside, dir, &list),
        None,
    )
}

/// The page is for administrators of the workspace, like every page of
/// its settings.
fn administers(inside: &Inside) -> Result<(), Error> {
    if inside.admin() {
        Ok(())
    } else {
        Err(Error::new(ErrorKind::Forbidden, "backups.not_allowed"))
    }
}

async fn opened(state: &AppState, session: SessionTx, ws: &str) -> Result<Inside, Box<Response>> {
    let inside = Inside::open(state, session, ws).await?;
    administers(&inside).map_err(|e| Box::new(respond(&e, &inside.visitor)))?;
    Ok(inside)
}

/// The directory, and the archive of this workspace by that name.
fn found(state: &AppState, inside: &Inside, name: &str) -> Result<std::path::PathBuf, Error> {
    state
        .backups
        .as_deref()
        .and_then(|dir| backup_named(dir, inside.ws(), name))
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "backups.not_found"))
}

pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
) -> Response {
    match opened(&state, session, &ws).await {
        Ok(inside) => render(&state, &inside),
        Err(answer) => *answer,
    }
}

/// Writes a backup of the workspace now, into the backup directory.
pub async fn write(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
) -> Response {
    let inside = match opened(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    let Some(dir) = state.backups.clone() else {
        return respond(
            &Error::new(ErrorKind::NotFound, "backups.not_found"),
            &inside.visitor,
        );
    };
    let ws = inside.ws();
    let path = backup_path(&dir, ws);
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string);
    if let Err(e) = no50kyear_ddl::backup::backups_allowed(
        &state.db,
        &inside.principal,
        ws,
        "workspace.backed_up",
        name.as_deref(),
    )
    .await
    {
        return respond(&e, &inside.visitor);
    }
    match state.files.backup(&state.db, ws, &path).await {
        Ok(_) => page::go(&inside.visitor, &address(&inside)),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// The archive itself, as a download.
pub async fn download(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, name)): Path<(String, String)>,
) -> Response {
    let inside = match opened(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    let path = match found(&state, &inside, &name) {
        Ok(path) => path,
        Err(e) => return respond(&e, &inside.visitor),
    };
    if let Err(e) = no50kyear_ddl::backup::backups_allowed(
        &state.db,
        &inside.principal,
        inside.ws(),
        "workspace.backup_downloaded",
        Some(&name),
    )
    .await
    {
        return respond(&e, &inside.visitor);
    }
    let file = match tokio::fs::File::open(&path).await {
        Ok(file) => file,
        Err(_) => {
            return respond(
                &Error::new(ErrorKind::NotFound, "backups.not_found"),
                &inside.visitor,
            );
        }
    };
    let length = file.metadata().await.map(|m| m.len()).unwrap_or(0);
    let chunks = futures_util::stream::unfold(file, |mut file| async move {
        use tokio::io::AsyncReadExt;
        let mut buffer = vec![0u8; 64 * 1024];
        match file.read(&mut buffer).await {
            Ok(0) => None,
            Ok(n) => {
                buffer.truncate(n);
                Some((
                    Ok::<_, std::io::Error>(axum::body::Bytes::from(buffer)),
                    file,
                ))
            }
            Err(e) => Some((Err(e), file)),
        }
    });
    (
        StatusCode::OK,
        [
            (CONTENT_TYPE, "application/zip".to_string()),
            (CONTENT_LENGTH, length.to_string()),
            (
                CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
        ],
        Body::from_stream(chunks),
    )
        .into_response()
}

#[derive(Deserialize)]
pub struct AsNew {
    #[serde(default)]
    name: String,
}

/// Restores an archive as a new workspace of the organization.
pub async fn restore(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, name)): Path<(String, String)>,
    axum::Form(given): axum::Form<AsNew>,
) -> Response {
    let inside = match opened(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    let path = match found(&state, &inside, &name) {
        Ok(path) => path,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let new_name = given.name.trim();
    match state
        .files
        .restore(
            &state.db,
            &inside.principal,
            &path,
            inside.membership.organization.id,
            (!new_name.is_empty()).then_some(new_name),
        )
        .await
    {
        Ok(restored) => page::go(
            &inside.visitor,
            &format!("/w/{}", restored.loaded.workspace),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}

#[derive(Deserialize)]
pub struct Replace {
    #[serde(default)]
    confirm: String,
}

/// Puts an archive in the place of what the workspace holds — only with
/// the box ticked that says what that means.
pub async fn replace(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, name)): Path<(String, String)>,
    axum::Form(given): axum::Form<Replace>,
) -> Response {
    let inside = match opened(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    if given.confirm != "1" {
        return respond(
            &Error::new(ErrorKind::BadRequest, "backups.not_confirmed"),
            &inside.visitor,
        );
    }
    let path = match found(&state, &inside, &name) {
        Ok(path) => path,
        Err(e) => return respond(&e, &inside.visitor),
    };
    match state
        .files
        .restore_over(&state.db, &inside.principal, &path, inside.ws())
        .await
    {
        Ok(_) => page::go(&inside.visitor, &format!("/w/{}", inside.ws())),
        Err(e) => respond(&e, &inside.visitor),
    }
}
