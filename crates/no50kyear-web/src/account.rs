// SPDX-License-Identifier: MIT OR Apache-2.0

//! `/account`: the caller's own name, language, time zone and password,
//! the second step of signing in, and where they are signed in.

use crate::admin::languages;
use crate::cookie;
use crate::error::respond;
use crate::page::{self, Page, Problems, field, form_start, select};
use crate::session::{AppState, Current, Visitor};
use axum::extract::{Path, Query, State};
use axum::http::HeaderValue;
use axum::http::StatusCode;
use axum::http::header::SET_COOKIE;
use axum::response::Response;
use maud::{Markup, html};
use no50kyear_auth::{Principal, ProfileChange, SecondFactor, SessionInfo};
use no50kyear_core::error::Error;
use no50kyear_core::format;
use no50kyear_core::i18n::{self, Locale};
use serde::Deserialize;

#[derive(Deserialize, Default)]
pub struct AccountForm {
    /// Which of the two forms was sent: `profile` or `password`.
    #[serde(default)]
    form: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    locale: String,
    #[serde(default)]
    time_zone: String,
    #[serde(default)]
    current_password: String,
    #[serde(default)]
    new_password: String,
}

#[derive(Deserialize, Default)]
pub struct Done {
    #[serde(default)]
    done: String,
}

#[derive(Deserialize, Default)]
pub struct CodeForm {
    #[serde(default)]
    code: String,
    #[serde(default)]
    current_password: String,
}

fn profile_form(l: Locale, csrf: &str, given: &AccountForm, problems: &Problems) -> Markup {
    html! {
        form.nx-form hx-patch="/account" hx-target="this" hx-swap="outerHTML" {
            h2 { (i18n::t(l, "account.profile")) }
            (form_start(csrf, problems))
            input type="hidden" name="form" value="profile";
            (field(&i18n::t(l, "form.name"), "display_name", "text", &given.display_name, true, problems))
            (select(&i18n::t(l, "account.language"), "locale", &languages(l), &given.locale, problems))
            (field(&i18n::t(l, "account.time_zone"), "time_zone", "text", &given.time_zone, true, problems))
            button type="submit" { (i18n::t(l, "form.save")) }
        }
    }
}

/// Passwords are never put back into the form.
fn password_form(l: Locale, csrf: &str, problems: &Problems) -> Markup {
    html! {
        form.nx-form hx-patch="/account" hx-target="this" hx-swap="outerHTML" {
            h2 { (i18n::t(l, "account.password")) }
            (form_start(csrf, problems))
            input type="hidden" name="form" value="password";
            (field(&i18n::t(l, "account.current_password"), "current_password", "password", "", true, problems))
            (field(&i18n::t(l, "account.new_password"), "new_password", "password", "", true, problems))
            p.nx-note { (i18n::t(l, "account.password_hint")) }
            button type="submit" { (i18n::t(l, "account.change_password")) }
        }
    }
}

/// A field for a code: no autocompletion but the one for codes.
fn code_field(l: Locale, problems: &Problems) -> Markup {
    html! {
        label {
            (i18n::t(l, "account.code"))
            input type="text" name="code" required autocomplete="one-time-code" inputmode="numeric" maxlength="20" spellcheck="false"
                aria-invalid=[problems.field("code").map(|_| "true")];
            @if let Some(text) = problems.field("code") { span.nx-field-error { (text) } }
        }
    }
}

/// The second step of signing in: off, being set up, or on. Recovery codes
/// are shown here once, right after they were made.
fn second_factor_section(
    l: Locale,
    csrf: &str,
    state: &SecondFactor,
    codes: Option<&[String]>,
    problems: &Problems,
) -> Markup {
    html! {
        section.nx-form #nx-second-factor {
            h2 { (i18n::t(l, "account.second_factor")) }
            @if let Some(general) = &problems.general {
                p.nx-message-error role="alert" { (general) }
            }
            @if let Some(codes) = codes {
                div.nx-recovery-codes role="status" {
                    h3 { (i18n::t(l, "account.recovery_codes_title")) }
                    p { (i18n::t(l, "account.recovery_codes_text")) }
                    ol { @for code in codes { li { code { (code) } } } }
                }
            }
            @match state {
                SecondFactor::Off => {
                    p { (i18n::t(l, "account.second_factor_off_text")) }
                    form hx-post="/account/second-factor" hx-target="#nx-content" {
                        (form_start(csrf, &Problems::none()))
                        button type="submit" { (i18n::t(l, "account.second_factor_start")) }
                    }
                }
                SecondFactor::Enrolling(enrolment) => {
                    p { (i18n::t(l, "account.second_factor_scan")) }
                    img.nx-qr src={ "data:image/png;base64," (enrolment.qr_png_base64) }
                        alt=(i18n::t(l, "account.second_factor_qr")) width="200" height="200";
                    p { (i18n::t(l, "account.second_factor_key")) ": " code.nx-secret { (enrolment.secret) } }
                    form hx-put="/account/second-factor" hx-target="#nx-content" {
                        (form_start(csrf, &Problems::none()))
                        (code_field(l, problems))
                        button type="submit" { (i18n::t(l, "account.second_factor_confirm")) }
                    }
                    form hx-delete="/account/second-factor" hx-target="#nx-content" {
                        // No fields: htmx sends those of a DELETE in the address; the token goes in its header.
                        button type="submit" { (i18n::t(l, "account.second_factor_cancel")) }
                    }
                }
                SecondFactor::On { recovery_codes_left } => {
                    p { (i18n::t_with(l, "account.second_factor_on_text", &[("count", recovery_codes_left.to_string())])) }
                    form hx-post="/account/second-factor/recovery-codes" hx-target="#nx-content" {
                        h3 { (i18n::t(l, "account.recovery_codes_renew")) }
                        (form_start(csrf, &Problems::none()))
                        (code_field(l, problems))
                        button type="submit" { (i18n::t(l, "account.recovery_codes_renew")) }
                    }
                    // POST, not DELETE: htmx would put the password into the address.
                    form hx-post="/account/second-factor/off" hx-target="#nx-content" {
                        h3 { (i18n::t(l, "account.second_factor_remove")) }
                        (form_start(csrf, &Problems::none()))
                        p.nx-note { (i18n::t(l, "account.second_factor_remove_text")) }
                        (field(&i18n::t(l, "account.current_password"), "current_password", "password", "", true, problems))
                        button.nx-danger type="submit" { (i18n::t(l, "account.second_factor_remove")) }
                    }
                }
            }
        }
    }
}

/// A browser as people call it, from what it calls itself.
fn browser_name(l: Locale, user_agent: Option<&str>) -> String {
    let Some(ua) = user_agent else {
        return i18n::t(l, "account.session_unknown");
    };
    let browser = [
        ("Edg/", "Edge"),
        ("OPR/", "Opera"),
        ("Firefox/", "Firefox"),
        ("Chrome/", "Chrome"),
        ("Safari/", "Safari"),
    ]
    .iter()
    .find(|(mark, _)| ua.contains(mark))
    .map(|(_, name)| *name);
    let system = [
        ("Android", "Android"),
        ("iPhone", "iPhone"),
        ("iPad", "iPad"),
        ("Windows", "Windows"),
        ("Mac OS", "macOS"),
        ("Linux", "Linux"),
    ]
    .iter()
    .find(|(mark, _)| ua.contains(mark))
    .map(|(_, name)| *name);
    match (browser, system) {
        (Some(b), Some(s)) => format!("{b} · {s}"),
        (Some(b), None) => b.to_string(),
        (None, Some(s)) => s.to_string(),
        (None, None) => ua.chars().take(60).collect(),
    }
}

fn sessions_section(l: Locale, principal: &Principal, sessions: &[SessionInfo]) -> Markup {
    let zone: chrono_tz::Tz = principal.time_zone.parse().unwrap_or(chrono_tz::Tz::UTC);
    let when = |t: &chrono::DateTime<chrono::Utc>| format::instant(l, *t, zone);
    html! {
        section.nx-form #nx-sessions {
            h2 { (i18n::t(l, "account.sessions")) }
            p.nx-note { (i18n::t(l, "account.sessions_text")) }
            table.nx-sessions {
                thead { tr {
                    th { (i18n::t(l, "account.session_browser")) }
                    th { (i18n::t(l, "account.session_address")) }
                    th { (i18n::t(l, "account.session_since")) }
                    th { (i18n::t(l, "account.session_seen")) }
                    th {}
                } }
                tbody {
                    @for s in sessions {
                        tr data-session=(s.id) {
                            td title=[s.user_agent.as_deref()] { (browser_name(l, s.user_agent.as_deref())) }
                            td { (s.address.as_deref().unwrap_or("–")) }
                            td { (when(&s.created_at)) }
                            td { (when(&s.last_seen_at)) }
                            td {
                                @if s.current {
                                    span.nx-tag { (i18n::t(l, "account.session_this")) }
                                } @else {
                                    form hx-delete={ "/account/sessions/" (s.id) } hx-target="#nx-content" {
                        // No fields: htmx sends those of a DELETE in the address; the token goes in its header.
                                        button type="submit" { (i18n::t(l, "account.session_end")) }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            @if sessions.iter().any(|s| !s.current) {
                form hx-delete="/account/sessions" hx-target="#nx-content" {
                        // No fields: htmx sends those of a DELETE in the address; the token goes in its header.
                    button.nx-danger type="submit" { (i18n::t(l, "account.sessions_end_others")) }
                }
            }
        }
    }
}

/// The whole page, as it is now; `codes` and `problems` belong to the
/// section of the second step.
async fn account_page(
    state: &AppState,
    principal: &Principal,
    visitor: &Visitor,
    status: StatusCode,
    done: &str,
    codes: Option<&[String]>,
    problems: &Problems,
) -> Response {
    let l = visitor.locale;
    let csrf = principal.csrf();
    let (second, sessions) = match (
        state.auth.second_factor(principal).await,
        state.auth.sessions(principal).await,
    ) {
        (Ok(second), Ok(sessions)) => (second, sessions),
        (Err(e), _) | (_, Err(e)) => return respond(&e, visitor),
    };
    let given = AccountForm {
        display_name: principal.display_name.clone(),
        locale: principal.locale.clone(),
        time_zone: principal.time_zone.clone(),
        ..AccountForm::default()
    };
    let done_text = match done {
        "password" => Some(i18n::t(l, "account.password_changed")),
        "profile" => Some(i18n::t(l, "account.saved")),
        "second_factor_off" => Some(i18n::t(l, "account.second_factor_turned_off")),
        "sessions" => Some(i18n::t(l, "account.sessions_ended")),
        _ => None,
    };
    let content = html! {
        h1 { (i18n::t(l, "account.title")) }
        p.nx-note { (principal.email) }
        @if let Some(text) = done_text {
            p.nx-message-ok role="status" { (text) }
        }
        (profile_form(l, &csrf, &given, &Problems::none()))
        (password_form(l, &csrf, &Problems::none()))
        (second_factor_section(l, &csrf, &second, codes, problems))
        (sessions_section(l, principal, &sessions))
    };
    let page = Page {
        title: i18n::t(l, "account.title"),
        workspace: None,
        content,
        panel: None,
    };
    page::render(status, visitor, principal, page)
}

pub async fn show(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    Query(query): Query<Done>,
) -> Response {
    account_page(
        &state,
        &principal,
        &visitor,
        StatusCode::OK,
        &query.done,
        None,
        &Problems::none(),
    )
    .await
}

/// A refused action of the second step: the page again, with the message.
async fn refused(state: &AppState, principal: &Principal, visitor: &Visitor, e: Error) -> Response {
    if !Problems::belongs_in_form(&e) {
        return respond(&e, visitor);
    }
    let status = StatusCode::from_u16(e.status()).unwrap_or(StatusCode::UNPROCESSABLE_ENTITY);
    account_page(
        state,
        principal,
        visitor,
        status,
        "",
        None,
        &Problems::of(&e, visitor),
    )
    .await
}

/// POST: a new secret to set the app up with.
pub async fn start_second_factor(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
) -> Response {
    match state.auth.start_second_factor(&principal).await {
        Ok(_) => {
            account_page(
                &state,
                &principal,
                &visitor,
                StatusCode::OK,
                "",
                None,
                &Problems::none(),
            )
            .await
        }
        Err(e) => refused(&state, &principal, &visitor, e).await,
    }
}

/// PUT: the first code from the app turns it on; the recovery codes are shown once.
pub async fn confirm_second_factor(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    axum::Form(given): axum::Form<CodeForm>,
) -> Response {
    match state
        .auth
        .confirm_second_factor(&principal, &given.code)
        .await
    {
        Ok(codes) => {
            account_page(
                &state,
                &principal,
                &visitor,
                StatusCode::OK,
                "",
                Some(&codes),
                &Problems::none(),
            )
            .await
        }
        Err(e) => refused(&state, &principal, &visitor, e).await,
    }
}

/// DELETE: a set-up that was not confirmed is dropped (no fields: htmx
/// sends those of a DELETE in the address).
pub async fn cancel_second_factor(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
) -> Response {
    match state.auth.cancel_second_factor(&principal).await {
        Ok(()) => page::go(&visitor, "/account"),
        Err(e) => refused(&state, &principal, &visitor, e).await,
    }
}

/// POST …/off: off, with the password in the body.
pub async fn remove_second_factor(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    axum::Form(given): axum::Form<CodeForm>,
) -> Response {
    match state
        .auth
        .remove_second_factor(&principal, &given.current_password)
        .await
    {
        Ok(()) => page::go(&visitor, "/account?done=second_factor_off"),
        Err(e) => refused(&state, &principal, &visitor, e).await,
    }
}

/// POST: new recovery codes for a current code.
pub async fn renew_recovery_codes(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    axum::Form(given): axum::Form<CodeForm>,
) -> Response {
    match state
        .auth
        .renew_recovery_codes(&principal, &given.code)
        .await
    {
        Ok(codes) => {
            account_page(
                &state,
                &principal,
                &visitor,
                StatusCode::OK,
                "",
                Some(&codes),
                &Problems::none(),
            )
            .await
        }
        Err(e) => refused(&state, &principal, &visitor, e).await,
    }
}

/// DELETE …/sessions/{id}: one session ends. Ending this one is signing out.
pub async fn end_session(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    Path(id): Path<String>,
) -> Response {
    let current = match state.auth.sessions(&principal).await {
        Ok(sessions) => sessions.iter().any(|s| s.current && s.id == id),
        Err(e) => return respond(&e, &visitor),
    };
    if let Err(e) = state.auth.end_session(&principal, &id).await {
        return respond(&e, &visitor);
    }
    if current {
        let mut response = page::go(&visitor, "/login");
        if let Ok(value) = HeaderValue::from_str(&cookie::clear(cookie::SESSION, visitor.secure)) {
            response.headers_mut().append(SET_COOKIE, value);
        }
        return response;
    }
    page::go(&visitor, "/account")
}

/// DELETE …/sessions: every other session ends.
pub async fn end_other_sessions(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
) -> Response {
    match state.auth.end_other_sessions(&principal).await {
        Ok(_) => page::go(&visitor, "/account?done=sessions"),
        Err(e) => respond(&e, &visitor),
    }
}

pub async fn change(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    axum::Form(given): axum::Form<AccountForm>,
) -> Response {
    let l = visitor.locale;
    let csrf = principal.csrf();
    if given.form == "password" {
        let done = state
            .auth
            .change_password(&principal, &given.current_password, &given.new_password)
            .await;
        return match done {
            Ok(()) => page::go(&visitor, "/account?done=password"),
            Err(e) if Problems::belongs_in_form(&e) => {
                let problems = Problems::of(&e, &visitor).renamed("password", "new_password");
                let form = password_form(l, &csrf, &problems);
                page::form_again(&e, &visitor, &principal, &i18n::t(l, "account.title"), form)
            }
            Err(e) => respond(&e, &visitor),
        };
    }
    let change = ProfileChange {
        display_name: given.display_name.clone(),
        locale: given.locale.clone(),
        time_zone: given.time_zone.clone(),
    };
    match state.auth.update_profile(&principal, change).await {
        Ok(()) => page::go(&visitor, "/account?done=profile"),
        Err(e) if Problems::belongs_in_form(&e) => {
            let form = profile_form(l, &csrf, &given, &Problems::of(&e, &visitor));
            page::form_again(&e, &visitor, &principal, &i18n::t(l, "account.title"), form)
        }
        Err(e) => respond(&e, &visitor),
    }
}

#[cfg(test)]
mod tests {
    use super::browser_name;
    use no50kyear_core::i18n::Locale;

    #[test]
    fn browsers_are_named_as_people_call_them() {
        let l = Locale::En;
        for (ua, name) in [
            (
                "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0",
                "Firefox · Linux",
            ),
            (
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/138.0 Safari/537.36 Edg/138.0",
                "Edge · Windows",
            ),
            (
                "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1",
                "Safari · iPhone",
            ),
            ("curl/8.5.0", "curl/8.5.0"),
        ] {
            assert_eq!(browser_name(l, Some(ua)), name, "{ua}");
        }
    }
}
