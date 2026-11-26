// SPDX-License-Identifier: MIT OR Apache-2.0

//! `/account`: the caller's own name, language, time zone and password.

use crate::admin::languages;
use crate::error::respond;
use crate::page::{self, Page, Problems, field, form_start, select};
use crate::session::{AppState, Current};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use maud::{Markup, html};
use no50kyear_auth::ProfileChange;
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

pub async fn show(Current(principal, visitor): Current, Query(query): Query<Done>) -> Response {
    let l = visitor.locale;
    let csrf = principal.csrf();
    let given = AccountForm {
        display_name: principal.display_name.clone(),
        locale: principal.locale.clone(),
        time_zone: principal.time_zone.clone(),
        ..AccountForm::default()
    };
    let content = html! {
        h1 { (i18n::t(l, "account.title")) }
        p.nx-note { (principal.email) }
        @if query.done == "password" {
            p.nx-message-ok role="status" { (i18n::t(l, "account.password_changed")) }
        } @else if query.done == "profile" {
            p.nx-message-ok role="status" { (i18n::t(l, "account.saved")) }
        }
        (profile_form(l, &csrf, &given, &Problems::none()))
        (password_form(l, &csrf, &Problems::none()))
    };
    let page = Page {
        title: i18n::t(l, "account.title"),
        workspace: None,
        content,
        panel: None,
    };
    page::render(StatusCode::OK, &visitor, &principal, page)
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
