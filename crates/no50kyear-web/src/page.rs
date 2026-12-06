// SPDX-License-Identifier: MIT OR Apache-2.0

//! The frame around every screen, and the one place that decides between a
//! full page and a fragment (ADR 7 §2).
//!
//! ```text
//! ┌ header: main navigation ───────────────────────────────┐
//! ├ app navigation ┬ #nx-content ──────────┬ #nx-panel ────┤
//! │ (in a          │                       │ (settings,    │
//! │  workspace)    │                       │  later forms) │
//! └────────────────┴───────────────────────┴───────────────┘
//! ```
//!
//! A plain request gets the whole page. An htmx request that targets the
//! panel gets the panel; any other htmx request gets the content, with the
//! panel swapped out of band.

use crate::assets;
use crate::session::{CSRF_FIELD, CSRF_HEADER, Visitor};
use axum::http::header::{CACHE_CONTROL, LOCATION, VARY};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use maud::{DOCTYPE, Markup, html};
use no50kyear_auth::Principal;
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n::{self, Locale};

/// 204 would leave the page as it is; every other answer is swapped. Where an
/// error goes is decided by the server (`HX-Retarget`), not by its status.
/// htmx neither runs scripts it swaps in nor evaluates code from attributes:
/// the Content Security Policy would refuse both (`csp`), and nothing here
/// needs them.
const HTMX_CONFIG: &str = r#"{"defaultSettleDelay":0,"allowScriptTags":false,"allowEval":false,"responseHandling":[{"code":"204","swap":false},{"code":".*","swap":true}]}"#;

fn head(title: &str) -> Markup {
    let nonce = crate::csp::nonce();
    html! {
        head {
            meta charset="utf-8";
            meta name="viewport" content="width=device-width, initial-scale=1";
            meta name="htmx-config" content=(HTMX_CONFIG);
            title { (title) }
            link rel="stylesheet" href=(assets::url("css/base.css"));
            link rel="stylesheet" href=(assets::url("css/shell.css"));
            link rel="stylesheet" href=(assets::url("css/auth.css"));
            link rel="stylesheet" href=(assets::url("css/grid.css"));
            link rel="stylesheet" href=(assets::url("css/pages.css"));
            link rel="stylesheet" href=(assets::url("css/glass.css"));
            script nonce=(nonce) src=(assets::url("vendor/htmx.min.js")) defer {}
            script nonce=(nonce) type="module" src=(assets::url("js/grid.js")) {}
            script nonce=(nonce) type="module" src=(assets::url("js/files.js")) {}
            script nonce=(nonce) type="module" src=(assets::url("js/live.js")) {}
            script nonce=(nonce) src=(assets::url("vendor/sortable.min.js")) defer {}
            script nonce=(nonce) type="module" src=(assets::url("js/board.js")) {}
            script nonce=(nonce) type="module" src=(assets::url("js/calendar.js")) {}
            script nonce=(nonce) type="module" src=(assets::url("js/gantt.js")) {}
            script nonce=(nonce) type="module" src=(assets::url("js/mapview.js")) {}
            script nonce=(nonce) type="module" src=(assets::url("js/rich.js")) {}
            script nonce=(nonce) type="module" src=(assets::url("js/location.js")) {}
            script nonce=(nonce) type="module" src=(assets::url("js/signature.js")) {}
            script nonce=(nonce) type="module" src=(assets::url("js/conditions.js")) {}
            script nonce=(nonce) type="module" src=(assets::url("js/formdesign.js")) {}
            script nonce=(nonce) type="module" src=(assets::url("js/columns.js")) {}
            script nonce=(nonce) type="module" src=(assets::url("js/nx.js")) {}
            script nonce=(nonce) type="module" src=(assets::url("js/components.js")) {}
            script nonce=(nonce) type="module" src=(assets::url("js/documents.js")) {}
            script nonce=(nonce) type="module" src=(assets::url("js/editor.js")) {}
            script nonce=(nonce) type="module" src=(assets::url("js/pages.js")) {}
            script nonce=(nonce) type="module" src=(assets::url("js/model.js")) {}
            script nonce=(nonce) type="module" src=(assets::url("js/printcanvas.js")) {}
            script nonce=(nonce) type="module" src=(assets::url("js/branding.js")) {}
        }
    }
}

fn csrf_headers(csrf: Option<&str>) -> Option<String> {
    csrf.map(|token| serde_json::json!({ CSRF_HEADER: token }).to_string())
}

/// A page without the shell: the login, and errors.
pub fn bare(locale: Locale, title: &str, csrf: Option<&str>, body: Markup) -> Markup {
    html! {
        (DOCTYPE)
        html lang=(locale.code()) {
            (head(title))
            body hx-headers=[csrf_headers(csrf)] {
                (body)
                div #nx-messages aria-live="polite" {}
            }
        }
    }
}

/// The button that keeps the address shown as a bookmark of the
/// workspace; htmx sends the address (`HX-Current-URL`).
fn bookmark_form(l: Locale, ws: i64, title: &str) -> Markup {
    html! {
        form.nx-inline #nx-bookmark hx-post={ "/w/" (ws) "/bookmarks" } hx-target="#nx-messages" hx-swap="beforeend" {
            input #nx-bookmark-title type="hidden" name="title" value=(title);
            button.nx-link type="submit" title=(i18n::t(l, "bookmark.add_hint")) { "☆ " (i18n::t(l, "bookmark.add")) }
        }
    }
}

/// An app in the app navigation.
pub struct AppLink {
    pub label: String,
    pub internal_name: String,
    pub icon: Option<String>,
    pub color: Option<String>,
}

/// The workspace a screen belongs to: what the navigation shows of it.
pub struct WorkspaceNav {
    pub id: i64,
    pub name: String,
    pub icon: Option<String>,
    pub color: Option<String>,
    /// Administrators get the link to the settings.
    pub admin: bool,
    pub apps: Vec<AppLink>,
    /// Internal name of the app the screen is in.
    pub current_app: Option<String>,
    /// The app shows its pages only to this visitor: no app navigation
    /// (`App::nav_hidden`, release 1.2).
    pub bare: bool,
    /// The address of the app's published "on open" script (plan 5.5).
    pub on_open: Option<String>,
    /// The role tokens of the visitor in the workspace, for `nx.user`.
    pub roles: Vec<String>,
    /// The organization and its branding (plan 7.8).
    pub organization: i64,
    pub branding: no50kyear_ddl::structure::Branding,
}

/// Black or white, whichever reads better on a colour `#rrggbb`.
fn text_on(colour: &str) -> &'static str {
    let part = |i: usize| u8::from_str_radix(&colour[i..i + 2], 16).unwrap_or(0) as f64 / 255.0;
    let lin = |c: f64| {
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance = 0.2126 * lin(part(1)) + 0.7152 * lin(part(3)) + 0.0722 * lin(part(5));
    if luminance > 0.4 {
        "#111111"
    } else {
        "#ffffff"
    }
}

/// The style of the shell for an organization's colours: custom properties only.
fn brand_style(branding: &no50kyear_ddl::structure::Branding) -> Option<String> {
    let mut style = String::new();
    if let Some(c) = &branding.nav {
        style.push_str(&format!(
            "--nx-brand-nav:{c};--nx-brand-nav-text:{};",
            text_on(c)
        ));
    }
    if let Some(c) = &branding.background {
        style.push_str(&format!(
            "--nx-brand-side:{c};--nx-brand-side-text:{};",
            text_on(c)
        ));
    }
    (!style.is_empty()).then_some(style)
}

pub struct Page {
    pub title: String,
    pub workspace: Option<WorkspaceNav>,
    pub content: Markup,
    /// What the right-hand panel shows; None closes it.
    pub panel: Option<Markup>,
}

/// The coloured square with an icon, or with the first letter of the name.
pub fn chip(icon: Option<&str>, color: Option<&str>, name: &str) -> Markup {
    let letter: String = name.chars().take(1).flat_map(char::to_uppercase).collect();
    html! {
        span.nx-chip data-color=[color] aria-hidden="true" { (icon.unwrap_or(&letter)) }
    }
}

fn shell(visitor: &Visitor, principal: &Principal, page: &Page) -> Markup {
    let l = visitor.locale;
    let csrf = principal.csrf();
    html! {
        (DOCTYPE)
        html lang=(l.code()) {
            (head(&page.title))
            body.nx-shell hx-headers=[csrf_headers(Some(&csrf))]
              data-nx-ws=[page.workspace.as_ref().map(|w| w.id)]
              data-nx-app=[page.workspace.as_ref().and_then(|w| w.current_app.as_deref())]
              data-nx-on-open=[page.workspace.as_ref().and_then(|w| w.on_open.as_deref())]
              data-nx-user=[page.workspace.as_ref().map(|w| user_json(principal, &w.roles))]
              data-nx-ok=(i18n::t(l, "script.ok"))
              data-nx-cancel=(i18n::t(l, "script.cancel"))
              data-nx-failed=(i18n::t(l, "script.failed"))
              data-brand-nav[page.workspace.as_ref().is_some_and(|w| w.branding.nav.is_some())]
              data-brand-side[page.workspace.as_ref().is_some_and(|w| w.branding.background.is_some())]
              style=[page.workspace.as_ref().and_then(|w| brand_style(&w.branding))] {
                header.nx-top {
                    nav.nx-main aria-label=(i18n::t(l, "shell.main_navigation")) {
                        a.nx-brand href="/" { "No50kyear" }
                        @if let Some(ws) = &page.workspace {
                            @if let Some(version) = &ws.branding.logo {
                                img.nx-brand-logo src={ "/o/" (ws.organization) "/logo?v=" (version) } alt="";
                            }
                            a.nx-top-workspace href={ "/w/" (ws.id) } {
                                (chip(ws.icon.as_deref(), ws.color.as_deref(), &ws.name))
                                span { (ws.name) }
                            }
                        }
                    }
                    div.nx-user {
                        @if let Some(ws) = &page.workspace {
                            (bookmark_form(l, ws.id, &page.title))
                        }
                        a #nx-notify href="/notifications" hx-get="/notifications/count" hx-trigger="load, every 60s"
                          hx-target="this" hx-swap="innerHTML" { (i18n::t(l, "notification.title")) }
                        a href="/account" { (principal.display_name) }
                        form method="post" action="/logout" {
                            input type="hidden" name=(CSRF_FIELD) value=(csrf);
                            button.nx-link type="submit" { (i18n::t(l, "logout.submit")) }
                        }
                    }
                }
                div.nx-body {
                    @if let Some(ws) = page.workspace.as_ref().filter(|w| !w.bare) {
                        nav.nx-apps aria-label=(i18n::t(l, "shell.app_navigation")) {
                            ul {
                                @for app in &ws.apps {
                                    @let current = ws.current_app.as_deref() == Some(app.internal_name.as_str());
                                    li {
                                        a href={ "/w/" (ws.id) "/a/" (app.internal_name) }
                                          aria-current=[current.then_some("page")] {
                                            (chip(app.icon.as_deref(), app.color.as_deref(), &app.label))
                                            span { (app.label) }
                                        }
                                    }
                                }
                            }
                            a.nx-apps-documents href={ "/w/" (ws.id) "/documents" } {
                                (i18n::t(l, "documents.title"))
                            }
                            @if ws.admin {
                                a.nx-apps-settings href={ "/w/" (ws.id) "/settings" } {
                                    (i18n::t(l, "workspace.settings"))
                                }
                                a.nx-apps-settings href={ "/w/" (ws.id) "/settings/members" } {
                                    (i18n::t(l, "member.list"))
                                }
                                a.nx-apps-settings href={ "/w/" (ws.id) "/settings/api-keys" } {
                                    (i18n::t(l, "api_key.list"))
                                }
                                a.nx-apps-settings href={ "/w/" (ws.id) "/settings/webhooks" } {
                                    (i18n::t(l, "webhook.list"))
                                }
                                a.nx-apps-settings href={ "/w/" (ws.id) "/settings/connections" } {
                                    (i18n::t(l, "connection.list"))
                                }
                                a.nx-apps-settings href={ "/w/" (ws.id) "/settings/ai" } {
                                    (i18n::t(l, "ai.title"))
                                }
                                a.nx-apps-settings href={ "/w/" (ws.id) "/settings/backups" } {
                                    (i18n::t(l, "backups.title"))
                                }
                                a.nx-apps-settings href={ "/w/" (ws.id) "/settings/database" } {
                                    (i18n::t(l, "database.title"))
                                }
                                a.nx-apps-settings href={ "/w/" (ws.id) "/structure" } {
                                    (i18n::t(l, "structure.log"))
                                }
                                a.nx-apps-settings href={ "/w/" (ws.id) "/jobs" } {
                                    (i18n::t(l, "job.list"))
                                }
                            }
                        }
                    }
                    main #nx-content { (page.content) }
                    aside #nx-panel aria-label=(i18n::t(l, "shell.panel")) {
                        @if let Some(panel) = &page.panel { (panel) }
                    }
                }
                div #nx-messages aria-live="polite" {}
            }
        }
    }
}

/// Who `nx.user` is, for the scripts of the page.
fn user_json(principal: &Principal, roles: &[String]) -> String {
    serde_json::json!({
        "id": principal.user_id.to_string(),
        "name": principal.display_name,
        "email": principal.email,
        "roles": roles,
    })
    .to_string()
}

fn finish(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(VARY, HeaderValue::from_static("HX-Request"));
    response
}

/// The answer for a screen: the whole page, or the part an htmx request asked for.
pub fn render(
    status: StatusCode,
    visitor: &Visitor,
    principal: &Principal,
    page: Page,
) -> Response {
    let body = if !visitor.htmx {
        shell(visitor, principal, &page)
    } else if visitor.htmx_target.as_deref() == Some("nx-panel") {
        html! { @if let Some(panel) = &page.panel { (panel) } }
    } else {
        html! {
            title { (page.title) }
            (page.content)
            // The bookmark keeps the title of the page that is shown now.
            @if page.workspace.is_some() {
                input #nx-bookmark-title type="hidden" name="title" value=(page.title) hx-swap-oob="true";
            }
            aside #nx-panel hx-swap-oob="innerHTML" {
                @if let Some(panel) = &page.panel { (panel) }
            }
        }
    };
    finish((status, body).into_response())
}

/// A path with its query string as the value of a query parameter.
pub fn encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// After a change: the browser goes to `to`. htmx gets the address in a
/// header, a plain form a redirect.
pub fn go(visitor: &Visitor, to: &str) -> Response {
    let mut response = if visitor.htmx {
        StatusCode::NO_CONTENT.into_response()
    } else {
        StatusCode::SEE_OTHER.into_response()
    };
    if let Ok(value) = HeaderValue::from_str(to) {
        let name = if visitor.htmx {
            axum::http::HeaderName::from_static("hx-redirect")
        } else {
            LOCATION
        };
        response.headers_mut().insert(name, value);
    }
    finish(response)
}

// ---------------------------------------------------------------- forms

/// What was wrong with a submitted form, in the visitor's language.
#[derive(Default)]
pub struct Problems {
    /// Not about one field: a conflict, for example.
    pub general: Option<String>,
    fields: Vec<(String, String)>,
}

impl Problems {
    pub fn none() -> Problems {
        Problems::default()
    }

    /// Whether an error is shown in the form it came from (the others are
    /// answered by `error::respond`).
    pub fn belongs_in_form(error: &Error) -> bool {
        matches!(
            error.kind,
            ErrorKind::NotValid | ErrorKind::Conflict | ErrorKind::TooManyRequests
        )
    }

    pub fn of(error: &Error, visitor: &Visitor) -> Problems {
        let text = |code_key: String, params: &no50kyear_core::error::Params| {
            let params: Vec<(&str, String)> = params.iter().map(|(n, v)| (*n, v.clone())).collect();
            i18n::message(visitor.locale, &code_key, &params)
        };
        let fields: Vec<(String, String)> = error
            .fields
            .iter()
            .filter_map(|f| Some((f.field.clone(), text(f.message_key(), &f.params)?)))
            .collect();
        let general = if fields.is_empty() {
            Some(crate::error::message(
                error,
                visitor.locale,
                &visitor.request_id,
            ))
        } else {
            None
        };
        Problems { general, fields }
    }

    /// For a form whose input has another name than the field of the service.
    pub fn renamed(mut self, from: &str, to: &str) -> Problems {
        for (name, _) in &mut self.fields {
            if name == from {
                *name = to.to_string();
            }
        }
        self
    }

    pub fn field(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, text)| text.as_str())
    }
}

/// A labelled input with the message of its field under it.
pub fn field(
    label: &str,
    name: &str,
    kind: &str,
    value: &str,
    required: bool,
    problems: &Problems,
) -> Markup {
    let problem = problems.field(name);
    html! {
        label.nx-field {
            span.nx-field-label { (label) }
            input type=(kind) name=(name) value=(value) required[required]
              autocomplete=[(kind == "password").then_some("off")]
              aria-invalid=[problem.map(|_| "true")];
            @if let Some(problem) = problem {
                span.nx-field-error role="alert" { (problem) }
            }
        }
    }
}

/// A labelled text area with the message of its field under it.
pub fn textarea(
    label: &str,
    name: &str,
    value: &str,
    required: bool,
    problems: &Problems,
) -> Markup {
    let problem = problems.field(name);
    html! {
        label.nx-field {
            span.nx-field-label { (label) }
            textarea name=(name) rows="5" required[required] aria-invalid=[problem.map(|_| "true")] { (value) }
            @if let Some(problem) = problem {
                span.nx-field-error role="alert" { (problem) }
            }
        }
    }
}

/// A labelled choice among (value, label).
pub fn select(
    label: &str,
    name: &str,
    options: &[(String, String)],
    chosen: &str,
    problems: &Problems,
) -> Markup {
    let problem = problems.field(name);
    html! {
        label.nx-field {
            span.nx-field-label { (label) }
            select name=(name) aria-invalid=[problem.map(|_| "true")] {
                @for (value, text) in options {
                    option value=(value) selected[value == chosen] { (text) }
                }
            }
            @if let Some(problem) = problem {
                span.nx-field-error role="alert" { (problem) }
            }
        }
    }
}

/// A labelled group of check boxes, all with the name of the field: each
/// ticked one sends its value. The hidden control makes the field part of
/// the form when none is ticked. `options` are (value, ticked).
pub fn checks(label: &str, name: &str, options: &[(String, bool)], problems: &Problems) -> Markup {
    let problem = problems.field(name);
    html! {
        fieldset.nx-field.nx-checks aria-invalid=[problem.map(|_| "true")] {
            legend.nx-field-label { (label) }
            input type="hidden" name=(name) value="";
            @for (value, ticked) in options {
                label.nx-check {
                    input type="checkbox" name=(name) value=(value) checked[*ticked];
                    span { (value) }
                }
            }
            @if let Some(problem) = problem {
                span.nx-field-error role="alert" { (problem) }
            }
        }
    }
}

/// The hidden CSRF field and the general problem every form starts with.
pub fn form_start(csrf: &str, problems: &Problems) -> Markup {
    html! {
        input type="hidden" name=(CSRF_FIELD) value=(csrf);
        @if let Some(general) = &problems.general {
            p.nx-message-error role="alert" { (general) }
        }
    }
}

/// The answer to a form that was not accepted: htmx gets the form again, in
/// place, with the messages and what was typed; a plain request a page with it.
pub fn form_again(
    error: &Error,
    visitor: &Visitor,
    principal: &Principal,
    title: &str,
    form: Markup,
) -> Response {
    let status = StatusCode::from_u16(error.status()).unwrap_or(StatusCode::UNPROCESSABLE_ENTITY);
    if visitor.htmx {
        return finish((status, form).into_response());
    }
    let page = Page {
        title: title.to_string(),
        workspace: None,
        content: form,
        panel: None,
    };
    render(status, visitor, principal, page)
}
