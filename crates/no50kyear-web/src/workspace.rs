// SPDX-License-Identifier: MIT OR Apache-2.0

//! `/w/{ws}`: the workspace, its settings and its apps.
//!
//! Reading goes through the request transaction, so row-level security
//! decides what there is to see: a workspace the session is not a member of
//! answers 404 like one that does not exist (ADR 7 §6). Changes go to the
//! structure service, which checks the right again.

use crate::admin::{id, languages};
use crate::error::respond;
use crate::home::role_label;
use crate::page::{self, AppLink, Page, Problems, WorkspaceNav, chip, field, form_start, select};
use crate::session::{AppState, SessionTx, Visitor};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use maud::{Markup, html};
use no50kyear_auth::Principal;
use no50kyear_core::catalog::{App, COLORS, Labelled, WorkspaceCatalog};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n::{self, Locale};
use no50kyear_ddl::structure::{self, AppInput, Membership, WorkspaceInput};
use serde::Deserialize;
use std::sync::Arc;

/// What a request inside a workspace starts from.
pub(crate) struct Inside {
    pub(crate) principal: Principal,
    pub(crate) visitor: Visitor,
    pub(crate) membership: Membership,
    /// The catalog in the visitor's language: what pages show.
    pub(crate) catalog: Arc<WorkspaceCatalog>,
    /// The catalog as it was loaded, names in the workspace's main
    /// language: for the forms that edit a name.
    pub(crate) plain: Arc<WorkspaceCatalog>,
    /// Where the changes of records stood when this request began, before
    /// it read anything: a page that shows records opens its stream of
    /// live updates from here, so nothing between the two is missed.
    pub(crate) live_at: String,
    /// The tile source of maps, if the instance has one.
    pub(crate) map: Option<Arc<no50kyear_core::config::Map>>,
}

impl Inside {
    pub(crate) async fn open(
        state: &AppState,
        session: SessionTx,
        ws: &str,
    ) -> Result<Inside, Box<Response>> {
        Inside::open_with_tx(state, session, ws)
            .await
            .map(|(inside, _)| inside)
    }

    /// Like [`Inside::open`], and hands the request transaction on, for
    /// handlers that read or write records with it.
    pub(crate) async fn open_with_tx(
        state: &AppState,
        session: SessionTx,
        ws: &str,
    ) -> Result<(Inside, sqlx::Transaction<'static, sqlx::Postgres>), Box<Response>> {
        let SessionTx {
            principal,
            visitor,
            mut tx,
        } = session;
        let live_at = state.live.position_text();
        let found = async {
            let ws = id(ws)?;
            let membership = structure::membership(&mut tx, ws).await?;
            let catalog = state
                .catalog
                .get_in(&mut tx, ws, visitor.locale.into())
                .await?;
            Ok::<_, Error>((membership, catalog))
        }
        .await;
        match found {
            Ok((membership, catalog)) => Ok((
                Inside {
                    principal,
                    visitor,
                    membership,
                    catalog: catalog.shown,
                    plain: catalog.plain,
                    live_at,
                    map: state.map.clone(),
                },
                tx,
            )),
            Err(e) => Err(Box::new(respond(&e, &visitor))),
        }
    }

    pub(crate) fn ws(&self) -> i64 {
        self.membership.workspace.id
    }

    pub(crate) fn admin(&self) -> bool {
        self.membership.role.can_change_structure()
    }

    pub(crate) fn label(&self, app: &App) -> String {
        self.catalog
            .label(Labelled::App, app.id, self.visitor.locale.into(), &app.name)
            .to_string()
    }

    /// The apps this member sees. Hidden apps are listed for administrators only.
    pub(crate) fn apps(&self) -> impl Iterator<Item = &App> {
        self.catalog
            .apps()
            .iter()
            .filter(|a| a.visible_to(&self.membership.role_tokens) && (!a.hidden || self.admin()))
    }

    /// An app by its internal name, if this member may see it.
    pub(crate) fn app(&self, name: &str) -> Result<&App, Box<Response>> {
        self.catalog
            .app(name)
            .filter(|a| a.visible_to(&self.membership.role_tokens))
            .ok_or_else(|| {
                let e = Error::new(ErrorKind::NotFound, "app.not_found").param("app", name);
                Box::new(respond(&e, &self.visitor))
            })
    }

    pub(crate) fn nav(&self, current_app: Option<&str>) -> WorkspaceNav {
        let w = &self.membership.workspace;
        WorkspaceNav {
            id: w.id,
            name: w.name.clone(),
            icon: w.settings.icon.clone(),
            color: w.settings.color.clone(),
            admin: self.admin(),
            apps: self
                .apps()
                .map(|a| AppLink {
                    label: self.label(a),
                    internal_name: a.internal_name.clone(),
                    icon: a.icon.clone(),
                    color: a.color.clone(),
                })
                .collect(),
            current_app: current_app.map(str::to_string),
            bare: !self.admin()
                && current_app
                    .and_then(|name| self.catalog.app(name))
                    .is_some_and(|app| app.nav_hidden),
            on_open: current_app
                .and_then(|name| self.catalog.app(name))
                .and_then(|app| {
                    self.catalog
                        .scripts(app.id)
                        .find(|s| s.kind == "on_open" && s.published > 0)
                        .map(|s| {
                            crate::scripts::module_url(
                                w.id,
                                &app.internal_name,
                                &s.internal_name,
                                s.published,
                            )
                        })
                }),
            roles: self.membership.role_tokens.clone(),
            organization: self.membership.organization.id,
            branding: self.membership.branding.clone(),
        }
    }

    pub(crate) fn page(
        &self,
        title: &str,
        current_app: Option<&str>,
        content: Markup,
        panel: Option<Markup>,
    ) -> Response {
        let page = Page {
            title: format!("{title} · {}", self.membership.workspace.name),
            workspace: Some(self.nav(current_app)),
            content,
            panel,
        };
        page::render(StatusCode::OK, &self.visitor, &self.principal, page)
    }

    pub(crate) fn forbidden(&self) -> Response {
        respond(
            &Error::new(ErrorKind::Forbidden, "structure.forbidden"),
            &self.visitor,
        )
    }
}

pub(crate) fn color_label(l: Locale, color: &str) -> String {
    match color {
        "gray" => i18n::t(l, "color.gray"),
        "red" => i18n::t(l, "color.red"),
        "orange" => i18n::t(l, "color.orange"),
        "yellow" => i18n::t(l, "color.yellow"),
        "green" => i18n::t(l, "color.green"),
        "teal" => i18n::t(l, "color.teal"),
        "blue" => i18n::t(l, "color.blue"),
        "purple" => i18n::t(l, "color.purple"),
        "pink" => i18n::t(l, "color.pink"),
        other => other.to_string(),
    }
}

fn colors(l: Locale) -> Vec<(String, String)> {
    let mut all = vec![(String::new(), i18n::t(l, "color.none"))];
    all.extend(COLORS.iter().map(|c| (c.to_string(), color_label(l, c))));
    all
}

/// Icon and colour, the same two inputs for a workspace and for an app.
fn look(l: Locale, icon: &str, color: &str, problems: &Problems) -> Markup {
    html! {
        (field(&i18n::t(l, "form.icon"), "icon", "text", icon, false, problems))
        (select(&i18n::t(l, "form.color"), "color", &colors(l), color, problems))
    }
}

// ---------------------------------------------------------------- the workspace

#[derive(Deserialize, Default)]
pub struct NewApp {
    #[serde(default)]
    name: String,
}

fn new_app_form(l: Locale, csrf: &str, ws: i64, name: &str, problems: &Problems) -> Markup {
    let action = format!("/w/{ws}/apps");
    html! {
        form.nx-form method="post" action=(action) hx-post=(action) hx-target="this" hx-swap="outerHTML" {
            h2 { (i18n::t(l, "workspace.new_app")) }
            (form_start(csrf, problems))
            (field(&i18n::t(l, "form.name"), "name", "text", name, true, problems))
            button type="submit" { (i18n::t(l, "form.create")) }
        }
    }
}

/// How many recent changes and files the home page of a workspace shows.
const RECENT: i64 = 8;
const RECENT_FILES: i64 = 5;

pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let bookmarks = crate::collab::bookmarks_of(&inside, &mut tx).await;
    let l = inside.visitor.locale;
    let zone = crate::table::zone(&inside);
    // What happened lately, and the newest files, as the visitor sees them
    // (plan 7.8): the same reads as the history and the documents pages.
    // A failure leaves the section out rather than the page.
    let changes = no50kyear_records::history::workspace_history(
        &mut tx,
        &inside.catalog,
        &no50kyear_records::history::Scope::default(),
        RECENT,
        l,
        zone,
    )
    .await
    .map(|c| c.changes)
    .unwrap_or_default();
    let files = no50kyear_records::documents::recent(&mut tx, inside.ws(), RECENT_FILES)
        .await
        .unwrap_or_default();
    drop(tx);
    let w = &inside.membership.workspace;
    let content = html! {
        h1 { (w.name) }
        p.nx-note {
            (inside.membership.organization.name) " · " (role_label(l, inside.membership.role))
        }
        form.nx-search method="get" action={ "/w/" (w.id) "/search" } role="search" {
            input type="search" name="q" aria-label=(i18n::t(l, "search.title"))
              placeholder=(i18n::t(l, "form.search"));
            button type="submit" { (i18n::t(l, "form.search")) }
        }
        (bookmarks)
        section.nx-home-recent #nx-home-changes {
            h2 { (i18n::t(l, "workspace.recent_changes")) }
            @if changes.is_empty() {
                p.nx-empty { (i18n::t(l, "history.nothing")) }
            }
            ul {
                @for change in &changes {
                    @let table = inside.catalog.table_by_id(change.table_id);
                    @let app = table.and_then(|t| inside.catalog.apps().iter().find(|a| a.id == t.app_id));
                    @let label = change.label.clone().unwrap_or_else(|| format!("#{}", change.record));
                    li {
                        @match (table, app) {
                            (Some(table), Some(app)) if table.state == no50kyear_core::catalog::TableState::Active && change.entry.op != no50kyear_records::history::Op::Deleted => {
                                a href={ "/w/" (w.id) "/a/" (app.internal_name) "/t/" (table.internal_name) "/r/" (change.record) } { (label) }
                            }
                            _ => (label),
                        }
                        span.nx-note {
                            " · " (table.map_or("", |t| t.name.as_str()))
                            " · " @match change.entry.op {
                                no50kyear_records::history::Op::Created => (i18n::t(l, "history.created")),
                                no50kyear_records::history::Op::Changed => (i18n::t(l, "history.changed")),
                                no50kyear_records::history::Op::Deleted => (i18n::t(l, "history.deleted")),
                            }
                            " · " (change.entry.by_name.as_deref().unwrap_or("–"))
                            " · " (no50kyear_core::format::instant(l, change.entry.at, zone))
                        }
                    }
                }
            }
            p { a.nx-history-link href={ "/w/" (w.id) "/history" } { (i18n::t(l, "history.workspace")) } }
        }
        @if !files.is_empty() {
            section.nx-home-recent #nx-home-files {
                h2 { (i18n::t(l, "workspace.recent_files")) }
                ul {
                    @for f in &files {
                        li data-doc=(f.id) {
                            a href={ "/w/" (w.id) "/documents/files/" (f.id) } { (f.file_name) }
                            span.nx-note { " · " (no50kyear_core::format::instant(l, f.created_at, zone)) }
                        }
                    }
                }
                p { a href={ "/w/" (w.id) "/documents" } { (i18n::t(l, "documents.title")) } }
            }
        }
        h2 { (i18n::t(l, "workspace.apps")) }
        @if inside.apps().next().is_none() {
            p.nx-empty { (i18n::t(l, "workspace.no_apps")) }
        }
        @for a in inside.apps() {
            a.nx-card href={ "/w/" (w.id) "/a/" (a.internal_name) } data-app=(a.internal_name) {
                (chip(a.icon.as_deref(), a.color.as_deref(), &inside.label(a)))
                span.nx-card-name { (inside.label(a)) }
                @if a.hidden {
                    span.nx-card-note { (i18n::t(l, "app.hidden_note")) }
                }
            }
        }
        @if inside.admin() {
            (new_app_form(l, &inside.principal.csrf(), w.id, "", &Problems::none()))
            @let apps: Vec<(String, String)> = inside
                .apps()
                .map(|a| (a.internal_name.clone(), inside.label(a)))
                .collect();
            p { a.nx-templates-link href={ "/w/" (w.id) "/templates" } { (i18n::t(l, "template.gallery")) } }
            (crate::bundles::import_form(l, &inside.principal.csrf(), w.id, &apps, &Problems::none()))
        }
    };
    inside.page(&i18n::t(l, "workspace.apps"), None, content, None)
}

pub async fn create_app(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
    axum::Form(given): axum::Form<NewApp>,
) -> Response {
    let SessionTx {
        principal,
        visitor,
        tx,
    } = session;
    drop(tx);
    let ws = match id(&ws) {
        Ok(ws) => ws,
        Err(e) => return respond(&e, &visitor),
    };
    let input = AppInput {
        name: given.name.clone(),
        ..AppInput::default()
    };
    match structure::create_app(&state.db, &principal, ws, input).await {
        Ok(name) => page::go(&visitor, &format!("/w/{ws}/a/{name}")),
        Err(e) if Problems::belongs_in_form(&e) => {
            let l = visitor.locale;
            let form = new_app_form(
                l,
                &principal.csrf(),
                ws,
                &given.name,
                &Problems::of(&e, &visitor),
            );
            page::form_again(
                &e,
                &visitor,
                &principal,
                &i18n::t(l, "workspace.new_app"),
                form,
            )
        }
        Err(e) => respond(&e, &visitor),
    }
}

// ---------------------------------------------------------------- workspace settings

#[derive(Deserialize, Default)]
pub struct WorkspaceForm {
    #[serde(default)]
    name: String,
    #[serde(default)]
    internal_name: String,
    #[serde(default)]
    main_locale: String,
    #[serde(default)]
    icon: String,
    #[serde(default)]
    color: String,
}

fn settings_form(
    l: Locale,
    csrf: &str,
    ws: i64,
    given: &WorkspaceForm,
    problems: &Problems,
) -> Markup {
    html! {
        form.nx-form hx-patch={ "/w/" (ws) "/settings" } hx-target="this" hx-swap="outerHTML" {
            (form_start(csrf, problems))
            (field(&i18n::t(l, "form.name"), "name", "text", &given.name, true, problems))
            (field(&i18n::t(l, "form.internal_name"), "internal_name", "text", &given.internal_name, true, problems))
            (select(&i18n::t(l, "workspace.main_locale"), "main_locale", &languages(l), &given.main_locale, problems))
            (look(l, &given.icon, &given.color, problems))
            button type="submit" { (i18n::t(l, "form.save")) }
        }
    }
}

/// The sender of the workspace's mails (plan 6.5a).
#[derive(Deserialize, Default)]
pub struct MailForm {
    #[serde(default)]
    pub mail_sender_name: String,
    #[serde(default)]
    pub mail_reply_to: String,
}

fn mail_form(l: Locale, csrf: &str, ws: i64, given: &MailForm, problems: &Problems) -> Markup {
    html! {
        form.nx-form #nx-mail-sender hx-patch={ "/w/" (ws) "/settings/mail" } hx-target="this" hx-swap="outerHTML" {
            h2 { (i18n::t(l, "workspace.mail")) }
            p.nx-note { (i18n::t(l, "workspace.mail_hint")) }
            (form_start(csrf, problems))
            (field(&i18n::t(l, "workspace.mail_sender_name"), "mail_sender_name", "text", &given.mail_sender_name, false, problems))
            (field(&i18n::t(l, "workspace.mail_reply_to"), "mail_reply_to", "email", &given.mail_reply_to, false, problems))
            button type="submit" { (i18n::t(l, "form.save")) }
        }
    }
}

/// `PATCH /w/{ws}/settings/mail` — the sender of the workspace's mails.
pub async fn change_mail(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
    axum::Form(given): axum::Form<MailForm>,
) -> Response {
    let SessionTx {
        principal,
        visitor,
        tx,
    } = session;
    drop(tx);
    let ws = match id(&ws) {
        Ok(ws) => ws,
        Err(e) => return respond(&e, &visitor),
    };
    match structure::set_mail_sender(
        &state.db,
        &principal,
        ws,
        &given.mail_sender_name,
        &given.mail_reply_to,
    )
    .await
    {
        Ok(()) => page::go(&visitor, &format!("/w/{ws}/settings")),
        Err(e) if Problems::belongs_in_form(&e) => {
            let l = visitor.locale;
            let form = mail_form(
                l,
                &principal.csrf(),
                ws,
                &given,
                &Problems::of(&e, &visitor),
            );
            page::form_again(
                &e,
                &visitor,
                &principal,
                &i18n::t(l, "workspace.settings"),
                form,
            )
        }
        Err(e) => respond(&e, &visitor),
    }
}

pub async fn settings(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    if !inside.admin() {
        return inside.forbidden();
    }
    let l = inside.visitor.locale;
    let w = &inside.membership.workspace;
    let given = WorkspaceForm {
        name: w.name.clone(),
        internal_name: w.internal_name.clone(),
        main_locale: w.settings.main_locale.clone(),
        icon: w.settings.icon.clone().unwrap_or_default(),
        color: w.settings.color.clone().unwrap_or_default(),
    };
    let content = html! {
        h1 { (i18n::t(l, "workspace.settings")) }
        (settings_form(l, &inside.principal.csrf(), w.id, &given, &Problems::none()))
        (mail_form(l, &inside.principal.csrf(), w.id, &MailForm {
            mail_sender_name: w.settings.mail_sender_name.clone().unwrap_or_default(),
            mail_reply_to: w.settings.mail_reply_to.clone().unwrap_or_default(),
        }, &Problems::none()))
    };
    inside.page(&i18n::t(l, "workspace.settings"), None, content, None)
}

pub async fn change_settings(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
    axum::Form(given): axum::Form<WorkspaceForm>,
) -> Response {
    let SessionTx {
        principal,
        visitor,
        tx,
    } = session;
    drop(tx);
    let ws = match id(&ws) {
        Ok(ws) => ws,
        Err(e) => return respond(&e, &visitor),
    };
    let input = WorkspaceInput {
        name: given.name.clone(),
        internal_name: given.internal_name.clone(),
        main_locale: given.main_locale.clone(),
        icon: Some(given.icon.clone()),
        color: Some(given.color.clone()),
    };
    match structure::update_workspace(&state.db, &principal, ws, input).await {
        Ok(_) => page::go(&visitor, &format!("/w/{ws}/settings")),
        Err(e) if Problems::belongs_in_form(&e) => {
            let l = visitor.locale;
            let form = settings_form(
                l,
                &principal.csrf(),
                ws,
                &given,
                &Problems::of(&e, &visitor),
            );
            page::form_again(
                &e,
                &visitor,
                &principal,
                &i18n::t(l, "workspace.settings"),
                form,
            )
        }
        Err(e) => respond(&e, &visitor),
    }
}

// ---------------------------------------------------------------- an app

#[derive(Deserialize, Default)]
pub struct AppForm {
    #[serde(default)]
    name: String,
    #[serde(default)]
    internal_name: String,
    /// The label in the language that is not the workspace's main one.
    #[serde(default)]
    label_other: String,
    #[serde(default)]
    icon: String,
    #[serde(default)]
    color: String,
    #[serde(default)]
    hidden: Option<String>,
    #[serde(default)]
    nav_hidden: Option<String>,
    /// The other controls: who the app is for (`access_limit`, `access.<role>`).
    #[serde(flatten)]
    rest: std::collections::HashMap<String, String>,
}

impl AppForm {
    /// The roles the app is for; None: every member.
    fn access(&self) -> Option<Vec<String>> {
        crate::members::sent_roles(
            self.rest.iter().map(|(k, v)| (k.as_str(), v.as_str())),
            "access",
        )
    }
}

/// The language builder-given names can be translated into: the one that is
/// not the workspace's main language (ADR 8 §4).
impl Inside {
    /// The language of the workspace that is not its main one.
    pub(crate) fn other(&self) -> Locale {
        other_locale(&self.plain.workspace.settings.main_locale)
    }

    /// What a table, a field or a view is called in that language; empty if it has no name there.
    pub(crate) fn other_name(&self, object: Labelled, id: i64) -> String {
        self.plain
            .translation(object, id, self.other().into())
            .unwrap_or("")
            .to_string()
    }

    /// The control of a form for that name.
    pub(crate) fn other_name_field(&self, value: &str, problems: &Problems) -> Markup {
        let l = self.visitor.locale;
        let label = i18n::t_with(
            l,
            "form.name_in",
            &[("language", language_name(l, self.other()))],
        );
        field(&label, "label_other", "text", value, false, problems)
    }

    /// Writes that name after the form of a table, a field or a view was
    /// saved. `None`: the form did not ask for it.
    pub(crate) async fn save_other_name(
        &self,
        state: &AppState,
        object: structure::Named,
        id: i64,
        label: Option<&str>,
    ) -> Result<(), Error> {
        let Some(label) = label else {
            return Ok(());
        };
        structure::set_label(
            &state.db,
            &self.principal,
            self.ws(),
            object,
            id,
            self.other().code(),
            label,
        )
        .await
    }
}

fn other_locale(main: &str) -> Locale {
    if main == "de" { Locale::En } else { Locale::De }
}

fn language_name(l: Locale, of: Locale) -> String {
    match of {
        Locale::De => i18n::t(l, "language.de"),
        Locale::En => i18n::t(l, "language.en"),
    }
}

/// The settings of an app, shown in the right-hand panel.
#[allow(clippy::too_many_arguments)]
fn app_panel(
    l: Locale,
    csrf: &str,
    ws: i64,
    app: &str,
    main_locale: &str,
    given: &AppForm,
    roles: &[(String, String)],
    problems: &Problems,
) -> Markup {
    let other = other_locale(main_locale);
    let label_other = i18n::t_with(l, "app.name_in", &[("language", language_name(l, other))]);
    let label_problem = format!("label_{}", other.code());
    html! {
        section.nx-panel-body #nx-app-settings {
            header.nx-panel-head {
                h2 { (i18n::t(l, "app.settings")) }
                a.nx-panel-close href={ "/w/" (ws) "/a/" (app) } { (i18n::t(l, "form.close")) }
            }
            form.nx-form hx-patch={ "/w/" (ws) "/a/" (app) } hx-target="#nx-app-settings" hx-swap="outerHTML" {
                (form_start(csrf, problems))
                (field(&i18n::t(l, "form.name"), "name", "text", &given.name, true, problems))
                (field(&label_other, "label_other", "text", &given.label_other, false, problems))
                @if let Some(problem) = problems.field(&label_problem) {
                    span.nx-field-error role="alert" { (problem) }
                }
                (field(&i18n::t(l, "form.internal_name"), "internal_name", "text", &given.internal_name, true, problems))
                (look(l, &given.icon, &given.color, problems))
                label.nx-check {
                    input type="checkbox" name="hidden" value="1" checked[given.hidden.is_some()];
                    span { (i18n::t(l, "app.hidden")) }
                }
                label.nx-check {
                    input type="checkbox" name="nav_hidden" value="1" checked[given.nav_hidden.is_some()];
                    span { (i18n::t(l, "app.nav_hidden")) }
                }
                (crate::members::role_limit(
                    &i18n::t(l, "app.access"),
                    &i18n::t(l, "app.access_limit"),
                    "access",
                    roles,
                    given.access().as_deref(),
                ))
                @if let Some(problem) = problems.field("roles") {
                    span.nx-field-error role="alert" { (problem) }
                }
                button type="submit" { (i18n::t(l, "form.save")) }
            }
            form.nx-form hx-delete={ "/w/" (ws) "/a/" (app) } hx-confirm=(i18n::t(l, "app.delete_confirm")) {
                button.nx-danger type="submit" { (i18n::t(l, "app.delete")) }
            }
        }
    }
}

fn app_content(inside: &Inside, app: &App) -> Markup {
    let l = inside.visitor.locale;
    let ws = inside.ws();
    let settings = format!("/w/{ws}/a/{}/settings", app.internal_name);
    html! {
        h1 {
            (chip(app.icon.as_deref(), app.color.as_deref(), &inside.label(app)))
            " " (inside.label(app))
        }
        @if inside.admin() {
            p {
                a href=(settings) hx-get=(settings) hx-target="#nx-panel" hx-push-url="true" {
                    (i18n::t(l, "app.settings"))
                }
                " · "
                a href={ "/w/" (ws) "/a/" (app.internal_name) "/scripts" } { (i18n::t(l, "script.list")) }
                " · "
                (crate::model::link(l, ws, &app.internal_name))
                @if inside.membership.workspace.settings.ai.on {
                    " · "
                    a #nx-ai-propose href={ "/w/" (ws) "/a/" (app.internal_name) "/ai/structure" } { (i18n::t(l, "ai.structure_title")) }
                }
            }
            (crate::bundles::export_form(l, ws, &app.internal_name))
            (crate::templates::publish_form(l, &inside.principal.csrf(), ws, &app.internal_name, &inside.label(app), &crate::page::Problems::none()))
        }
        (crate::pages::pages_of(inside, app))
        (crate::table::tables_of(inside, app))
    }
}

pub async fn app(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, name)): Path<(String, String)>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    let app = match inside.app(&name) {
        Ok(app) => app,
        Err(answer) => return *answer,
    };
    inside.page(
        &inside.label(app),
        Some(&name),
        app_content(&inside, app),
        None,
    )
}

pub async fn app_settings(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, name)): Path<(String, String)>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    let app = match inside.app(&name) {
        Ok(app) => app,
        Err(answer) => return *answer,
    };
    if !inside.admin() {
        return inside.forbidden();
    }
    let l = inside.visitor.locale;
    let main = &inside.membership.workspace.settings.main_locale;
    let other = other_locale(main);
    let translated = inside
        .catalog
        .label(Labelled::App, app.id, other.into(), "");
    let given = AppForm {
        name: app.name.clone(),
        internal_name: app.internal_name.clone(),
        label_other: translated.to_string(),
        icon: app.icon.clone().unwrap_or_default(),
        color: app.color.clone().unwrap_or_default(),
        hidden: app.hidden.then(|| "1".to_string()),
        nav_hidden: app.nav_hidden.then(|| "1".to_string()),
        rest: match &app.access_roles {
            None => Default::default(),
            Some(roles) => std::iter::once(("access_limit".to_string(), "1".to_string()))
                .chain(
                    roles
                        .iter()
                        .map(|r| (format!("access.{r}"), "1".to_string())),
                )
                .collect(),
        },
    };
    let roles = crate::members::role_choices(&state, &inside).await;
    let panel = app_panel(
        l,
        &inside.principal.csrf(),
        inside.ws(),
        &name,
        main,
        &given,
        &roles,
        &Problems::none(),
    );
    inside.page(
        &i18n::t(l, "app.settings"),
        Some(&name),
        app_content(&inside, app),
        Some(panel),
    )
}

pub async fn change_app(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, name)): Path<(String, String)>,
    axum::Form(given): axum::Form<AppForm>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    let ws = inside.ws();
    let main = inside.membership.workspace.settings.main_locale.clone();
    let input = AppInput {
        name: given.name.clone(),
        internal_name: given.internal_name.clone(),
        icon: Some(given.icon.clone()),
        color: Some(given.color.clone()),
        hidden: given.hidden.is_some(),
        nav_hidden: given.nav_hidden.is_some(),
        access_roles: given.access(),
        translations: vec![(
            other_locale(&main).code().to_string(),
            given.label_other.clone(),
        )],
    };
    let (principal, visitor) = (&inside.principal, &inside.visitor);
    match structure::update_app(&state.db, principal, ws, &name, input).await {
        Ok(now) => page::go(visitor, &format!("/w/{ws}/a/{now}")),
        Err(e) if Problems::belongs_in_form(&e) => {
            let l = visitor.locale;
            let roles = crate::members::role_choices(&state, &inside).await;
            let panel = app_panel(
                l,
                &principal.csrf(),
                ws,
                &name,
                &main,
                &given,
                &roles,
                &Problems::of(&e, visitor),
            );
            page::form_again(&e, visitor, principal, &i18n::t(l, "app.settings"), panel)
        }
        Err(e) => respond(&e, visitor),
    }
}

pub async fn delete_app(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, name)): Path<(String, String)>,
) -> Response {
    let SessionTx {
        principal,
        visitor,
        tx,
    } = session;
    drop(tx);
    let done = match id(&ws) {
        Ok(ws) => structure::delete_app(&state.db, &principal, ws, &name)
            .await
            .map(|()| ws),
        Err(e) => Err(e),
    };
    match done {
        Ok(ws) => page::go(&visitor, &format!("/w/{ws}")),
        Err(e) => respond(&e, &visitor),
    }
}
