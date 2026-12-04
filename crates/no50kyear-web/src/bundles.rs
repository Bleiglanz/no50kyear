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
use crate::workspace::Inside;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use maud::{Markup, html};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n::{self, Locale};
use no50kyear_ddl::bundle::{Comparison, Kind, Status};
use no50kyear_ddl::restore;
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

/// The form on a workspace's page that imports a bundle: as a new app, or
/// over one of `apps` ((internal name, name)) after a comparison.
pub(crate) fn import_form(
    l: Locale,
    csrf: &str,
    ws: i64,
    apps: &[(String, String)],
    problems: &Problems,
) -> Markup {
    let action = format!("/w/{ws}/apps/import");
    html! {
        // A plain post: what comes back is a page of its own (the comparison).
        form.nx-form.nx-bundle-import method="post" action=(action) {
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
            @if !apps.is_empty() {
                label.nx-field {
                    span.nx-field-label { (i18n::t(l, "bundle.into")) }
                    select name="into" {
                        option value="" selected { (i18n::t(l, "bundle.into_new")) }
                        @for (internal, name) in apps {
                            option value=(internal) {
                                (i18n::t_with(l, "bundle.into_app", &[("app", name.clone())]))
                            }
                        }
                    }
                }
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
    /// An app the bundle goes over; empty: a new app.
    #[serde(default)]
    into: String,
    /// Set: the comparison was seen, write it.
    #[serde(default)]
    confirm: String,
}

fn kind_label(l: Locale, kind: Kind) -> String {
    match kind {
        Kind::Table => i18n::t(l, "bundle.kind_table"),
        Kind::Field => i18n::t(l, "bundle.kind_field"),
        Kind::View => i18n::t(l, "bundle.kind_view"),
        Kind::Form => i18n::t(l, "bundle.kind_form"),
        Kind::Print => i18n::t(l, "bundle.kind_print"),
        Kind::Rules => i18n::t(l, "bundle.kind_rules"),
        Kind::Automation => i18n::t(l, "bundle.kind_automation"),
        Kind::Script => i18n::t(l, "bundle.kind_script"),
        Kind::Page => i18n::t(l, "bundle.kind_page"),
    }
}

fn status_label(l: Locale, status: Status) -> String {
    match status {
        Status::Added => i18n::t(l, "bundle.status_added"),
        Status::Changed => i18n::t(l, "bundle.status_changed"),
        Status::Same => i18n::t(l, "bundle.status_same"),
        Status::OnlyHere => i18n::t(l, "bundle.status_only_here"),
        Status::Differs => i18n::t(l, "bundle.status_differs"),
    }
}

/// What an import over an app would do, and the button that does it.
fn comparison(inside: &Inside, app: &str, label: &str, doc: &str, compared: &Comparison) -> Markup {
    let l = inside.visitor.locale;
    let ws = inside.ws();
    let action = format!("/w/{ws}/apps/import");
    let shown: Vec<_> = compared
        .items
        .iter()
        .filter(|i| i.status != Status::Same)
        .collect();
    let alike = compared.items.len() - shown.len();
    html! {
        h1 { (i18n::t_with(l, "bundle.compare_title", &[("app", label.to_string())])) }
        p.nx-note { (i18n::t(l, "bundle.compare_hint")) }
        @if !compared.elsewhere.is_empty() {
            p.nx-message-error role="alert" {
                (i18n::t_with(l, "error.bundle.tables_elsewhere", &[("tables", compared.elsewhere.join(", "))]))
            }
        }
        @if shown.is_empty() {
            p.nx-empty { (i18n::t(l, "bundle.nothing_to_do")) }
        } @else {
            table.nx-compare {
                thead { tr {
                    th { (i18n::t(l, "bundle.what")) }
                    th { (i18n::t(l, "bundle.which")) }
                    th { (i18n::t(l, "bundle.in_table")) }
                    th { (i18n::t(l, "bundle.outcome")) }
                } }
                tbody {
                    @for item in &shown {
                        tr data-status=(item.status.as_str()) data-kind=(item.kind.as_str()) {
                            td { (kind_label(l, item.kind)) }
                            td { (item.label) " " code { (item.name) } }
                            td { @if let Some(t) = &item.table { code { (t) } } }
                            td { (status_label(l, item.status)) }
                        }
                    }
                }
            }
        }
        @if alike > 0 {
            p.nx-note { (i18n::t_with(l, "bundle.alike", &[("n", no50kyear_core::format::integer(l, alike as i64))])) }
        }
        @if compared.elsewhere.is_empty() && compared.changes() {
            form.nx-form.nx-bundle-apply method="post" action=(action) hx-post=(action) {
                (form_start(&inside.principal.csrf(), &Problems::none()))
                input type="hidden" name="doc" value=(doc);
                input type="hidden" name="into" value=(app);
                input type="hidden" name="confirm" value="1";
                button type="submit" { (i18n::t(l, "bundle.apply")) }
            }
        }
        p { a href={ "/w/" (ws) } { (i18n::t(l, "bundle.back")) } }
    }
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
    let mut bytes = Vec::with_capacity(document.size_bytes.clamp(0, 1 << 26) as usize);
    while let Some(part) = content.next().await {
        bytes.extend_from_slice(&part.map_err(Error::internal)?);
    }
    Ok(bytes)
}

/// `POST /w/{ws}/apps/import`: the uploaded bundle as a new app, then its
/// page; with `into`, the comparison with that app, and with `confirm`
/// the bundle written over it.
pub async fn import(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
    axum::Form(given): axum::Form<Import>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let ws = inside.ws();
    let bytes = match uploaded(&state, &mut tx, ws, &given.doc).await {
        Ok(bytes) => bytes,
        Err(e) => return respond(&e, &inside.visitor),
    };
    // The structure is changed on the owner's connection; this one is not needed.
    drop(tx);
    let content = std::io::Cursor::new(bytes);
    let into = given.into.trim();
    if into.is_empty() {
        return match state
            .files
            .import_app(
                &state.db,
                &inside.principal,
                content,
                ws,
                Some(given.name.as_str()),
                true,
            )
            .await
        {
            Ok((_, app)) => page::go(&inside.visitor, &format!("/w/{ws}/a/{app}")),
            Err(e) => respond(&e, &inside.visitor),
        };
    }
    if given.confirm.is_empty() {
        let compared = restore::compare_over(&state.db, &inside.principal, content, ws, into).await;
        return match compared {
            Ok(compared) => {
                let l = inside.visitor.locale;
                let label = inside
                    .app(into)
                    .map(|a| inside.label(a))
                    .unwrap_or_else(|_| into.to_string());
                let content = comparison(&inside, into, &label, given.doc.trim(), &compared);
                inside.page(&i18n::t(l, "bundle.import"), None, content, None)
            }
            Err(e) => respond(&e, &inside.visitor),
        };
    }
    match restore::import_over(&state.db, &inside.principal, content, ws, into).await {
        Ok(_) => page::go(&inside.visitor, &format!("/w/{ws}/a/{into}")),
        Err(e) => respond(&e, &inside.visitor),
    }
}
