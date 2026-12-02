// SPDX-License-Identifier: MIT OR Apache-2.0

//! `/admin` (the organizations of the instance) and `/o/{org}` (one
//! organization and its workspaces). Who may do what is decided by the
//! structure service.

use crate::error::respond;
use crate::page::{self, Page, Problems, chip, field, form_start, select};
use crate::session::{AppState, Current, Visitor};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use maud::{Markup, html};
use no50kyear_auth::Principal;
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n::{self, Locale};
use no50kyear_ddl::structure::{self, OrganizationDetail, WorkspaceInput};
use serde::Deserialize;

/// A number in a path. Anything else is a page that does not exist.
pub fn id(segment: &str) -> Result<i64, Error> {
    segment
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0 && !segment.starts_with('+'))
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "page.not_found"))
}

pub fn languages(l: Locale) -> Vec<(String, String)> {
    vec![
        ("de".to_string(), i18n::t(l, "language.de")),
        ("en".to_string(), i18n::t(l, "language.en")),
    ]
}

#[derive(Deserialize, Default)]
pub struct Named {
    #[serde(default)]
    name: String,
}

// ---------------------------------------------------------------- /admin

fn organization_form(l: Locale, csrf: &str, name: &str, problems: &Problems) -> Markup {
    html! {
        form.nx-form method="post" action="/admin/organizations"
          hx-post="/admin/organizations" hx-target="this" hx-swap="outerHTML" {
            h2 { (i18n::t(l, "admin.new_organization")) }
            (form_start(csrf, problems))
            (field(&i18n::t(l, "form.name"), "name", "text", name, true, problems))
            button type="submit" { (i18n::t(l, "form.create")) }
        }
    }
}

pub async fn show(State(state): State<AppState>, Current(principal, visitor): Current) -> Response {
    if !principal.instance_admin {
        return respond(
            &Error::new(ErrorKind::Forbidden, "structure.forbidden"),
            &visitor,
        );
    }
    let all = match structure::organizations(&state.db, &principal).await {
        Ok(found) => found,
        Err(e) => return respond(&e, &visitor),
    };
    let l = visitor.locale;
    let content = html! {
        h1 { (i18n::t(l, "admin.title")) }
        h2 { (i18n::t(l, "admin.organizations")) }
        @if all.is_empty() {
            p.nx-empty { (i18n::t(l, "admin.no_organizations")) }
        }
        ul.nx-list {
            @for o in &all {
                li { a href={ "/o/" (o.id) } data-organization=(o.id) { (o.name) } }
            }
        }
        (organization_form(l, &principal.csrf(), "", &Problems::none()))
        p { a href="/admin/mail" { (i18n::t(l, "admin.mail_test")) } }
    };
    let page = Page {
        title: i18n::t(l, "admin.title"),
        workspace: None,
        content,
        panel: None,
    };
    page::render(StatusCode::OK, &visitor, &principal, page)
}

/// What a test mail came to.
enum Tried {
    Sent(String),
    Failed(String),
}

/// The page of the mail server (plan 6.5a): which one is configured, and a
/// test mail sent at once, with what the server said.
fn mail_page(
    state: &AppState,
    principal: &Principal,
    visitor: &Visitor,
    tried: Option<&Tried>,
) -> Response {
    let l = visitor.locale;
    let mailer = state.auth.mailer();
    let content = html! {
        h1 { (i18n::t(l, "admin.mail_title")) }
        p { a href="/admin" { (i18n::t(l, "admin.title")) } }
        @match mailer {
            Some(mailer) => p #nx-mail-server { (i18n::t(l, "admin.mail_server")) " " code { (mailer.server()) } }
            None => p.nx-note #nx-mail-server { (i18n::t(l, "admin.mail_none")) }
        }
        @match tried {
            Some(Tried::Sent(to)) => div.nx-message-ok role="status" { (i18n::t_with(l, "admin.mail_sent", &[("to", to.clone())])) }
            Some(Tried::Failed(problem)) => div.nx-message-error role="alert" {
                (i18n::t(l, "admin.mail_failed")) " " code { (problem) }
            }
            None => {}
        }
        @if mailer.is_some() {
            form.nx-form method="post" action="/admin/mail" {
                (form_start(&principal.csrf(), &Problems::none()))
                (field(&i18n::t(l, "admin.mail_to"), "to", "email", "", true, &Problems::none()))
                button type="submit" { (i18n::t(l, "admin.mail_send")) }
            }
        }
    };
    let page = Page {
        title: i18n::t(l, "admin.mail_title"),
        workspace: None,
        content,
        panel: None,
    };
    page::render(StatusCode::OK, visitor, principal, page)
}

/// `GET /admin/mail` — for administrators of the installation.
pub async fn mail(State(state): State<AppState>, Current(principal, visitor): Current) -> Response {
    if !principal.instance_admin {
        return respond(
            &Error::new(ErrorKind::Forbidden, "structure.forbidden"),
            &visitor,
        );
    }
    mail_page(&state, &principal, &visitor, None)
}

#[derive(Deserialize)]
pub struct TestMail {
    #[serde(default)]
    to: String,
}

/// `POST /admin/mail` — sends a test mail now, past the queue: what the
/// server answers is what the page is for.
pub async fn send_test_mail(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    axum::Form(given): axum::Form<TestMail>,
) -> Response {
    if !principal.instance_admin {
        return respond(
            &Error::new(ErrorKind::Forbidden, "structure.forbidden"),
            &visitor,
        );
    }
    let Some(mailer) = state.auth.mailer() else {
        return mail_page(&state, &principal, &visitor, None);
    };
    let l = visitor.locale;
    let to = given.to.trim().to_string();
    let tried = match mailer
        .send(
            &to,
            &i18n::t(l, "admin.mail_subject"),
            &i18n::t(l, "admin.mail_text"),
        )
        .await
    {
        Ok(()) => Tried::Sent(to),
        Err(problem) => Tried::Failed(problem),
    };
    mail_page(&state, &principal, &visitor, Some(&tried))
}

pub async fn create_organization(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    axum::Form(given): axum::Form<Named>,
) -> Response {
    match structure::create_organization(&state.db, &principal, &given.name).await {
        Ok(made) => page::go(&visitor, &format!("/o/{}", made.id)),
        Err(e) if Problems::belongs_in_form(&e) => {
            let l = visitor.locale;
            let form = organization_form(
                l,
                &principal.csrf(),
                &given.name,
                &Problems::of(&e, &visitor),
            );
            page::form_again(&e, &visitor, &principal, &i18n::t(l, "admin.title"), form)
        }
        Err(e) => respond(&e, &visitor),
    }
}

pub async fn delete_organization(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    Path(org): Path<String>,
) -> Response {
    let done = match id(&org) {
        Ok(org) => structure::delete_organization(&state.db, &principal, org).await,
        Err(e) => Err(e),
    };
    match done {
        Ok(()) => page::go(
            &visitor,
            if principal.instance_admin {
                "/admin"
            } else {
                "/"
            },
        ),
        Err(e) => respond(&e, &visitor),
    }
}

// ---------------------------------------------------------------- /o/{org}

fn rename_form(l: Locale, csrf: &str, org: i64, name: &str, problems: &Problems) -> Markup {
    html! {
        form.nx-form hx-patch={ "/o/" (org) } hx-target="this" hx-swap="outerHTML" {
            h2 { (i18n::t(l, "organization.rename")) }
            (form_start(csrf, problems))
            (field(&i18n::t(l, "form.name"), "name", "text", name, true, problems))
            button type="submit" { (i18n::t(l, "form.save")) }
        }
    }
}

#[derive(Deserialize, Default)]
pub struct NewWorkspace {
    #[serde(default)]
    name: String,
    #[serde(default)]
    internal_name: String,
    #[serde(default)]
    main_locale: String,
}

fn workspace_form(
    l: Locale,
    csrf: &str,
    org: i64,
    given: &NewWorkspace,
    problems: &Problems,
) -> Markup {
    let action = format!("/o/{org}/workspaces");
    let chosen = if given.main_locale.is_empty() {
        l.code()
    } else {
        &given.main_locale
    };
    html! {
        form.nx-form method="post" action=(action) hx-post=(action) hx-target="this" hx-swap="outerHTML" {
            h2 { (i18n::t(l, "organization.new_workspace")) }
            (form_start(csrf, problems))
            (field(&i18n::t(l, "form.name"), "name", "text", &given.name, true, problems))
            (field(&i18n::t(l, "form.internal_name_optional"), "internal_name", "text", &given.internal_name, false, problems))
            (select(&i18n::t(l, "workspace.main_locale"), "main_locale", &languages(l), chosen, problems))
            button type="submit" { (i18n::t(l, "form.create")) }
        }
    }
}

fn organization_page(
    visitor: &Visitor,
    principal: &Principal,
    detail: &OrganizationDetail,
) -> Page {
    let l = visitor.locale;
    let csrf = principal.csrf();
    let org = detail.organization.id;
    let content = html! {
        h1 { (detail.organization.name) }
        p {
            a href={ "/o/" (org) "/roles" } { (i18n::t(l, "role.list")) }
            " · "
            a href={ "/o/" (org) "/branding" } { (i18n::t(l, "branding.title")) }
        }
        h2 { (i18n::t(l, "organization.workspaces")) }
        // A workspace to look around in: the sample that comes with the program.
        form.nx-inline #nx-sample hx-post={ "/o/" (org) "/samples/inventory" } {
            button type="submit" { (i18n::t(l, "sample.install_inventory")) }
        }
        @if detail.workspaces.is_empty() {
            p.nx-empty { (i18n::t(l, "organization.no_workspaces")) }
        }
        @for w in &detail.workspaces {
            @let address = format!("/o/{org}/workspaces/{}", w.id);
            div.nx-row data-workspace=(w.id) data-archived[w.archived] {
                (chip(w.settings.icon.as_deref(), w.settings.color.as_deref(), &w.name))
                @if w.archived {
                    span.nx-row-name { (w.name) }
                    code { (w.internal_name) }
                    span.nx-note { (i18n::t(l, "organization.archived_note")) }
                    form.nx-inline hx-patch=(address) {
                        input type="hidden" name="state" value="active";
                        button type="submit" { (i18n::t(l, "organization.restore")) }
                    }
                    // Deleting takes the internal name, typed by hand.
                    form.nx-inline.nx-inline-next hx-delete=(address) {
                        input type="text" name="confirmation" required
                          aria-label=(i18n::t(l, "organization.delete_confirmation"))
                          placeholder=(i18n::t(l, "organization.delete_confirmation"));
                        button.nx-danger type="submit" { (i18n::t(l, "form.delete")) }
                    }
                } @else {
                    a.nx-row-name href={ "/w/" (w.id) } { (w.name) }
                    code { (w.internal_name) }
                    // Makes the caller an admin member, then opens the workspace.
                    form.nx-inline method="post" action={ (address) "/join" } hx-post={ (address) "/join" } {
                        input type="hidden" name=(crate::session::CSRF_FIELD) value=(csrf);
                        button type="submit" { (i18n::t(l, "organization.join")) }
                    }
                    form.nx-inline.nx-inline-next hx-patch=(address) {
                        input type="hidden" name="state" value="archived";
                        button.nx-danger type="submit" { (i18n::t(l, "organization.archive")) }
                    }
                }
            }
        }
        p.nx-note { (i18n::t(l, "organization.archive_hint")) }
        (workspace_form(l, &csrf, org, &NewWorkspace::default(), &Problems::none()))
        (rename_form(l, &csrf, org, &detail.organization.name, &Problems::none()))
        @if detail.may_delete {
            form.nx-form hx-delete={ "/admin/organizations/" (org) }
              hx-confirm=(i18n::t(l, "organization.delete_confirm")) {
                h2 { (i18n::t(l, "organization.delete")) }
                p { (i18n::t(l, "organization.delete_hint")) }
                button.nx-danger type="submit" { (i18n::t(l, "form.delete")) }
            }
        }
    };
    Page {
        title: detail.organization.name.clone(),
        workspace: None,
        content,
        panel: None,
    }
}

pub async fn organization(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    Path(org): Path<String>,
) -> Response {
    let detail = match id(&org) {
        Ok(org) => structure::organization(&state.db, &principal, org).await,
        Err(e) => Err(e),
    };
    match detail {
        Ok(detail) => page::render(
            StatusCode::OK,
            &visitor,
            &principal,
            organization_page(&visitor, &principal, &detail),
        ),
        Err(e) => respond(&e, &visitor),
    }
}

pub async fn rename_organization(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    Path(org): Path<String>,
    axum::Form(given): axum::Form<Named>,
) -> Response {
    let org = match id(&org) {
        Ok(org) => org,
        Err(e) => return respond(&e, &visitor),
    };
    match structure::rename_organization(&state.db, &principal, org, &given.name).await {
        Ok(_) => page::go(&visitor, &format!("/o/{org}")),
        Err(e) if Problems::belongs_in_form(&e) => {
            let l = visitor.locale;
            let form = rename_form(
                l,
                &principal.csrf(),
                org,
                &given.name,
                &Problems::of(&e, &visitor),
            );
            page::form_again(
                &e,
                &visitor,
                &principal,
                &i18n::t(l, "organization.rename"),
                form,
            )
        }
        Err(e) => respond(&e, &visitor),
    }
}

pub async fn create_workspace(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    Path(org): Path<String>,
    axum::Form(given): axum::Form<NewWorkspace>,
) -> Response {
    let org = match id(&org) {
        Ok(org) => org,
        Err(e) => return respond(&e, &visitor),
    };
    let input = WorkspaceInput {
        name: given.name.clone(),
        internal_name: given.internal_name.clone(),
        main_locale: given.main_locale.clone(),
        icon: None,
        color: None,
    };
    match structure::create_workspace(&state.db, &principal, org, input).await {
        Ok(made) => page::go(&visitor, &format!("/w/{}", made.id)),
        Err(e) if Problems::belongs_in_form(&e) => {
            let l = visitor.locale;
            let form = workspace_form(
                l,
                &principal.csrf(),
                org,
                &given,
                &Problems::of(&e, &visitor),
            );
            page::form_again(
                &e,
                &visitor,
                &principal,
                &i18n::t(l, "organization.new_workspace"),
                form,
            )
        }
        Err(e) => respond(&e, &visitor),
    }
}

/// The samples that come with the binary: (name in the address, file).
const SAMPLES: [(&str, &str); 1] = [("inventory", "samples/inventory.zip")];

/// Installs a sample as a new workspace of the organization: the bundle
/// is a backup, restored so that everything in it belongs to whoever
/// installs it.
pub async fn install_sample(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    Path((org, sample)): Path<(String, String)>,
) -> Response {
    let done = async {
        let org = id(&org)?;
        let content = SAMPLES
            .iter()
            .find(|(name, _)| *name == sample)
            .and_then(|(_, file)| crate::assets::content(file))
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "sample.not_found"))?;
        state
            .files
            .restore_from(
                &state.db,
                &principal,
                std::io::Cursor::new(content),
                org,
                None,
                true,
            )
            .await
    }
    .await;
    match done {
        Ok(restored) => page::go(&visitor, &format!("/w/{}", restored.loaded.workspace)),
        Err(e) => respond(&e, &visitor),
    }
}

/// The workspace of an address `/o/{org}/workspaces/{ws}`: both numbers,
/// after checking that the caller administers the organization and that the
/// workspace belongs to it. One of another organization is not there.
async fn addressed(
    state: &AppState,
    principal: &Principal,
    org: &str,
    ws: &str,
) -> Result<(i64, i64), Error> {
    let (org, ws) = (id(org)?, id(ws)?);
    let detail = structure::organization(&state.db, principal, org).await?;
    if !detail.workspaces.iter().any(|w| w.id == ws) {
        return Err(Error::new(ErrorKind::NotFound, "workspace.not_found"));
    }
    Ok((org, ws))
}

#[derive(Deserialize, Default)]
pub struct StateForm {
    #[serde(default)]
    state: String,
}

/// Archives a workspace (`state=archived`) or takes it back into use (`state=active`).
pub async fn change_workspace_state(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    Path((org, ws)): Path<(String, String)>,
    axum::Form(given): axum::Form<StateForm>,
) -> Response {
    let done = async {
        let (org, ws) = addressed(&state, &principal, &org, &ws).await?;
        let archived = match given.state.as_str() {
            "archived" => true,
            "active" => false,
            _ => return Err(Error::new(ErrorKind::BadRequest, "request.not_valid")),
        };
        structure::archive_workspace(&state.db, &principal, ws, archived).await?;
        Ok(org)
    }
    .await;
    match done {
        Ok(org) => page::go(&visitor, &format!("/o/{org}")),
        Err(e) => respond(&e, &visitor),
    }
}

/// Makes the caller an admin member of the workspace and opens it.
pub async fn join_workspace(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    Path((org, ws)): Path<(String, String)>,
) -> Response {
    let done = async {
        let (_, ws) = addressed(&state, &principal, &org, &ws).await?;
        structure::join_workspace(&state.db, &principal, ws).await?;
        Ok(ws)
    }
    .await;
    match done {
        Ok(ws) => page::go(&visitor, &format!("/w/{ws}")),
        Err(e) => respond(&e, &visitor),
    }
}

#[derive(Deserialize, Default)]
pub struct Confirmation {
    #[serde(default)]
    confirmation: String,
}

/// htmx sends the fields of a DELETE in the query string.
pub async fn delete_workspace(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    Path((org, ws)): Path<(String, String)>,
    Query(given): Query<Confirmation>,
) -> Response {
    let done = async {
        let (org, ws) = addressed(&state, &principal, &org, &ws).await?;
        structure::delete_workspace(&state.db, &principal, ws, &given.confirmation).await?;
        Ok(org)
    }
    .await;
    match done {
        Ok(org) => page::go(&visitor, &format!("/o/{org}")),
        Err(e) => respond(&e, &visitor),
    }
}
