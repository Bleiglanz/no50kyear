// SPDX-License-Identifier: MIT OR Apache-2.0

//! Templates (plan 7.5, PROGRESS Q148): the gallery of a workspace — the
//! starter templates that come with the binary and those its organization
//! published — from which an administrator installs an app, with or without
//! its sample records; publishing an app as a template of the
//! organization; removing one. The services (`no50kyear-ddl::templates`,
//! the import of `no50kyear-files`) check who may do what.

use crate::admin::id;
use crate::error::respond;
use crate::page::{self, Problems, field, form_start, textarea};
use crate::session::{AppState, SessionTx};
use crate::workspace::Inside;
use axum::extract::{Path, State};
use axum::response::Response;
use maud::{Markup, html};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n::{self, Locale};
use no50kyear_ddl::templates::{self, NewTemplate, Template};
use serde::Deserialize;

/// The starter templates that come with the binary: (name in forms, file).
const STARTERS: [(&str, &str); 2] = [
    ("inventory", "templates/inventory.zip"),
    ("tasks", "templates/tasks.zip"),
];

fn starter_name(l: Locale, starter: &str) -> String {
    match starter {
        "inventory" => i18n::t(l, "template.starter_inventory"),
        _ => i18n::t(l, "template.starter_tasks"),
    }
}

fn starter_hint(l: Locale, starter: &str) -> String {
    match starter {
        "inventory" => i18n::t(l, "template.starter_inventory_hint"),
        _ => i18n::t(l, "template.starter_tasks_hint"),
    }
}

/// The form that installs a template: its records if it has them.
fn install_form(l: Locale, csrf: &str, ws: i64, which: (&str, String), records: bool) -> Markup {
    let action = format!("/w/{ws}/templates/install");
    html! {
        form.nx-inline.nx-template-install method="post" action=(action) hx-post=(action) {
            (form_start(csrf, &Problems::none()))
            input type="hidden" name=(which.0) value=(which.1);
            @if records {
                label.nx-check {
                    input type="checkbox" name="records" value="1" checked;
                    span { (i18n::t(l, "template.with_records")) }
                }
            }
            button type="submit" { (i18n::t(l, "template.install")) }
        }
    }
}

fn gallery(inside: &Inside, published: &[Template]) -> Markup {
    let l = inside.visitor.locale;
    let ws = inside.ws();
    let csrf = inside.principal.csrf();
    html! {
        h1 { (i18n::t(l, "template.gallery")) }
        p.nx-note { (i18n::t(l, "template.gallery_hint")) }
        h2 { (i18n::t(l, "template.starters")) }
        @for (starter, file) in STARTERS {
            @if crate::assets::content(file).is_some() {
                div.nx-row.nx-template data-starter=(starter) {
                    span.nx-row-name { (starter_name(l, starter)) }
                    span.nx-note { (starter_hint(l, starter)) }
                    (install_form(l, &csrf, ws, ("starter", starter.to_string()), true))
                }
            }
        }
        h2 { (i18n::t(l, "template.published")) }
        @if published.is_empty() {
            p.nx-empty { (i18n::t(l, "template.none_published")) }
        }
        @for t in published {
            div.nx-row.nx-template data-template=(t.id) {
                span.nx-row-name { (t.name) }
                @if !t.description.is_empty() {
                    span.nx-note { (t.description) }
                }
                span.nx-note {
                    (i18n::t_with(l, "template.of_app", &[("app", t.app_name.clone())]))
                    @if let Some(by) = &t.made_by {
                        " · " (i18n::t_with(l, "template.by", &[("name", by.clone())]))
                    }
                }
                (install_form(l, &csrf, ws, ("template", t.id.to_string()), t.with_data))
                @if t.removable {
                    form.nx-inline hx-delete={ "/w/" (ws) "/templates/" (t.id) }
                      hx-confirm=(i18n::t(l, "template.remove_confirm")) {
                        button.nx-danger type="submit" { (i18n::t(l, "template.remove")) }
                    }
                }
            }
        }
        p { a href={ "/w/" (ws) } { (i18n::t(l, "bundle.back")) } }
    }
}

/// `GET /w/{ws}/templates`: the gallery, for administrators of the workspace.
pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
) -> Response {
    let (inside, tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    drop(tx);
    match templates::list(&state.db, &inside.principal, inside.ws()).await {
        Ok(published) => {
            let l = inside.visitor.locale;
            inside.page(
                &i18n::t(l, "template.gallery"),
                None,
                gallery(&inside, &published),
                None,
            )
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

#[derive(Deserialize, Default)]
pub struct Install {
    #[serde(default)]
    starter: String,
    #[serde(default)]
    template: String,
    #[serde(default)]
    records: String,
}

/// `POST /w/{ws}/templates/install`: a template as a new app; then its page.
pub async fn install(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
    axum::Form(given): axum::Form<Install>,
) -> Response {
    let SessionTx {
        principal,
        visitor,
        tx,
    } = session;
    drop(tx);
    let done = async {
        let ws = id(&ws)?;
        let content = if given.template.is_empty() {
            STARTERS
                .iter()
                .find(|(name, _)| *name == given.starter)
                .and_then(|(_, file)| crate::assets::content(file))
                .ok_or_else(|| Error::new(ErrorKind::NotFound, "template.not_found"))?
        } else {
            let template = given
                .template
                .parse()
                .map_err(|_| Error::new(ErrorKind::NotFound, "template.not_found"))?;
            templates::content(&state.db, &principal, ws, template).await?
        };
        let (_, app) = state
            .files
            .import_app(
                &state.db,
                &principal,
                std::io::Cursor::new(content),
                ws,
                None,
                !given.records.is_empty(),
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

/// `DELETE /w/{ws}/templates/{template}`.
pub async fn remove(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, template)): Path<(String, String)>,
) -> Response {
    let SessionTx {
        principal,
        visitor,
        tx,
    } = session;
    drop(tx);
    let done = async {
        let ws = id(&ws)?;
        let template = template
            .parse()
            .map_err(|_| Error::new(ErrorKind::NotFound, "template.not_found"))?;
        templates::remove(&state.db, &principal, ws, template).await?;
        Ok::<_, Error>(ws)
    }
    .await;
    match done {
        Ok(ws) => page::go(&visitor, &format!("/w/{ws}/templates")),
        Err(e) => respond(&e, &visitor),
    }
}

/// The form on an app's page that publishes it as a template.
pub(crate) fn publish_form(
    l: Locale,
    csrf: &str,
    ws: i64,
    app: &str,
    name: &str,
    problems: &Problems,
) -> Markup {
    let action = format!("/w/{ws}/a/{app}/template");
    html! {
        details.nx-template-publish open[problems.general.is_some() || problems.field("name").is_some()] {
            summary { (i18n::t(l, "template.publish")) }
            form.nx-form method="post" action=(action) hx-post=(action) hx-target="closest details" hx-swap="outerHTML" {
                (form_start(csrf, problems))
                p.nx-note { (i18n::t(l, "template.publish_hint")) }
                (field(&i18n::t(l, "form.name"), "name", "text", name, true, problems))
                (textarea(&i18n::t(l, "template.description"), "description", "", false, problems))
                label.nx-check {
                    input type="checkbox" name="data" value="1";
                    span { (i18n::t(l, "bundle.with_data")) }
                }
                button type="submit" { (i18n::t(l, "template.publish_button")) }
            }
        }
    }
}

#[derive(Deserialize, Default)]
pub struct Publish {
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    data: String,
}

/// `POST /w/{ws}/a/{app}/template`: the app's bundle kept as a template of
/// the organization; then the gallery.
pub async fn publish(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app)): Path<(String, String)>,
    axum::Form(given): axum::Form<Publish>,
) -> Response {
    let (inside, tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    drop(tx);
    let ws = inside.ws();
    let app_name = match inside.app(&app) {
        Ok(found) => inside.label(found),
        Err(answer) => return *answer,
    };
    let data = !given.data.is_empty();
    let done = async {
        let bundle = state
            .files
            .export_app(&state.db, &inside.principal, ws, &app, data)
            .await?;
        templates::publish(
            &state.db,
            &inside.principal,
            ws,
            NewTemplate {
                name: given.name.clone(),
                description: given.description.clone(),
                app_name,
                with_data: data,
            },
            &bundle,
        )
        .await
    }
    .await;
    match done {
        Ok(_) => page::go(&inside.visitor, &format!("/w/{ws}/templates")),
        Err(e) if Problems::belongs_in_form(&e) => {
            let l = inside.visitor.locale;
            let form = publish_form(
                l,
                &inside.principal.csrf(),
                ws,
                &app,
                &given.name,
                &Problems::of(&e, &inside.visitor),
            );
            page::form_again(
                &e,
                &inside.visitor,
                &inside.principal,
                &i18n::t(l, "template.publish"),
                form,
            )
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}
