// SPDX-License-Identifier: MIT OR Apache-2.0

//! The bundle of an app (plan 7.5, PROGRESS Q148): exported as one archive
//! from the app's page, imported into a workspace as a new app from the
//! workspace's page. Both for administrators of the workspace; the
//! services (`no50kyear-files`, `no50kyear-ddl`) check that themselves.
//!
//! The archive to import is uploaded first like any file (the upload
//! control of `files.js`) and named by the number of its document, as an
//! import of records is: only its uploader can name it.

use crate::admin::id;
use crate::error::respond;
use crate::page::{self, Problems, field, form_start};
use crate::session::{AppState, Current, SessionTx};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use maud::{Markup, html};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n::{self, Locale};
use no50kyear_files::Found;
use serde::Deserialize;

#[derive(Deserialize, Default)]
pub struct Export {
    /// Set: with the records of the app's tables and their files.
    #[serde(default)]
    data: String,
}

/// The form on an app's page that downloads its bundle.
pub(crate) fn export_form(l: Locale, ws: i64, app: &str) -> Markup {
    html! {
        form.nx-inline.nx-bundle-export method="get" action={ "/w/" (ws) "/a/" (app) "/bundle" } {
            label.nx-check {
                input type="checkbox" name="data" value="1";
                span { (i18n::t(l, "bundle.with_data")) }
            }
            button type="submit" { (i18n::t(l, "bundle.export")) }
        }
    }
}

/// `GET /w/{ws}/a/{app}/bundle`: the bundle of the app, as a download.
pub async fn export(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    Path((ws, app)): Path<(String, String)>,
    Query(given): Query<Export>,
) -> Response {
    let made = async {
        let ws = id(&ws)?;
        state
            .files
            .export_app(&state.db, &principal, ws, &app, !given.data.is_empty())
            .await
    }
    .await;
    match made {
        // The app exists: its internal name is letters, digits and underscores.
        Ok(bytes) => (
            StatusCode::OK,
            [
                (CONTENT_TYPE, "application/zip".to_string()),
                (
                    CONTENT_DISPOSITION,
                    format!("attachment; filename=\"{app}.zip\""),
                ),
                (X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            ],
            bytes,
        )
            .into_response(),
        Err(e) => respond(&e, &visitor),
    }
}

/// The form on a workspace's page that imports a bundle as a new app.
pub(crate) fn import_form(l: Locale, csrf: &str, ws: i64, problems: &Problems) -> Markup {
    let action = format!("/w/{ws}/apps/import");
    html! {
        form.nx-form.nx-bundle-import method="post" action=(action) hx-post=(action) {
            h2 { (i18n::t(l, "bundle.import")) }
            (form_start(csrf, problems))
            p.nx-note { (i18n::t(l, "bundle.import_hint")) }
            div.nx-field.nx-file-control data-upload={ "/w/" (ws) "/files" }
              data-msg-failed=(i18n::t(l, "file.upload_failed")) {
                span.nx-field-label { (i18n::t(l, "bundle.file")) }
                input type="hidden" name="doc" value="";
                span.nx-file-shown {}
                input type="file" accept=".zip,application/zip" aria-label=(i18n::t(l, "bundle.file"));
                span.nx-file-message.nx-field-error role="alert" {}
            }
            (field(&i18n::t(l, "bundle.name_optional"), "name", "text", "", false, problems))
            button type="submit" { (i18n::t(l, "bundle.import_button")) }
        }
    }
}

#[derive(Deserialize, Default)]
pub struct Import {
    #[serde(default)]
    doc: String,
    #[serde(default)]
    name: String,
}

/// The content of an uploaded bundle: a document of the workspace that
/// the visitor uploaded.
pub(crate) async fn uploaded(
    state: &AppState,
    tx: &mut sqlx::PgConnection,
    ws: i64,
    doc: &str,
) -> Result<Vec<u8>, Error> {
    let missing = || Error::new(ErrorKind::BadRequest, "bundle.no_file");
    let doc: i64 = doc.trim().parse().map_err(|_| missing())?;
    let document = match state.files.find(tx, ws, doc).await? {
        Found::Granted(document) => document,
        Found::IfHeld(_) => return Err(missing()),
    };
    let mut content = state.files.read(&document).await?;
    let mut bytes = Vec::with_capacity(document.size_bytes.max(0) as usize);
    while let Some(part) = content.next().await {
        bytes.extend_from_slice(&part.map_err(Error::internal)?);
    }
    Ok(bytes)
}

/// `POST /w/{ws}/apps/import`: the uploaded bundle as a new app; then its page.
pub async fn import(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
    axum::Form(given): axum::Form<Import>,
) -> Response {
    let SessionTx {
        principal,
        visitor,
        mut tx,
    } = session;
    let done = async {
        let ws = id(&ws)?;
        let bytes = uploaded(&state, &mut tx, ws, &given.doc).await?;
        // The structure is made on the owner's connection; this one is not needed.
        drop(tx);
        let (_, app) = state
            .files
            .import_app(
                &state.db,
                &principal,
                std::io::Cursor::new(bytes),
                ws,
                Some(given.name.as_str()),
            )
            .await?;
        Ok::<_, Error>((ws, app))
    }
    .await;
    match done {
        Ok((ws, app)) => page::go(&visitor, &format!("/w/{ws}/a/{app}")),
        Err(e) => respond(&e, &visitor),
    }
}
