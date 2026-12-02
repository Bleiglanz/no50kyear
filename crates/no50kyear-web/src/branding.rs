// SPDX-License-Identifier: MIT OR Apache-2.0

//! The branding of an organization (plan 7.8, `/o/{org}/branding`), for its
//! administrators: the colour of the navigation, the colour of the
//! background and a logo, shown on the pages of its workspaces. The logo
//! is read in the browser (`assets/js/branding.js`) into a field of the
//! form as base64, checked by `no50kyear-ddl::structure::set_branding`
//! (PNG, JPEG or WebP, 200 KB) and served by `/o/{org}/logo` to whoever
//! belongs to the organization.

use crate::admin::id;
use crate::error::respond;
use crate::page::{self, Page, Problems, form_start};
use crate::session::{AppState, Current};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use maud::{Markup, html};
use no50kyear_core::i18n::{self, Locale};
use no50kyear_ddl::structure::{self, Branding, Logo};
use serde::Deserialize;

fn colour_control(l: Locale, name: &str, label: &str, value: Option<&str>) -> Markup {
    html! {
        div.nx-row {
            label.nx-check {
                input type="checkbox" name={ (name) "_on" } value="1" checked[value.is_some()];
                span { (label) }
            }
            input type="color" name=(name) value=(value.unwrap_or("#1e3a5f")) aria-label=(label);
            span.nx-note { (i18n::t(l, "branding.colour_off")) }
        }
    }
}

fn form(l: Locale, csrf: &str, org: i64, branding: &Branding, problems: &Problems) -> Markup {
    let address = format!("/o/{org}/branding");
    html! {
        form.nx-form #nx-branding method="post" action=(address) hx-post=(address) hx-target="#nx-content" {
            (form_start(csrf, problems))
            (colour_control(l, "nav", &i18n::t(l, "branding.nav"), branding.nav.as_deref()))
            @if let Some(problem) = problems.field("nav") { p.nx-field-error { (problem) } }
            (colour_control(l, "background", &i18n::t(l, "branding.background"), branding.background.as_deref()))
            @if let Some(problem) = problems.field("background") { p.nx-field-error { (problem) } }
            fieldset.nx-view-part {
                legend { (i18n::t(l, "branding.logo")) }
                @if let Some(version) = &branding.logo {
                    img.nx-branding-logo src={ "/o/" (org) "/logo?v=" (version) } alt=(i18n::t(l, "branding.logo"));
                    label.nx-check {
                        input type="checkbox" name="logo_remove" value="1";
                        span { (i18n::t(l, "branding.logo_remove")) }
                    }
                }
                label.nx-field {
                    span.nx-field-label { (i18n::t(l, "branding.logo_choose")) }
                    // Not sent itself: the script puts the picture into `logo_data`.
                    input.nx-branding-file type="file" accept="image/png,image/jpeg,image/webp";
                }
                input type="hidden" name="logo_data" value="";
                p.nx-note { (i18n::t(l, "branding.logo_note")) }
                @if let Some(problem) = problems.field("logo") { p.nx-field-error { (problem) } }
            }
            button type="submit" { (i18n::t(l, "form.save")) }
        }
    }
}

fn branding_page(
    l: Locale,
    csrf: &str,
    org: i64,
    branding: &Branding,
    problems: &Problems,
) -> Page {
    Page {
        title: i18n::t(l, "branding.title"),
        workspace: None,
        content: html! {
            h1 { (i18n::t(l, "branding.title")) }
            p { a href={ "/o/" (org) } { (i18n::t(l, "branding.back")) } }
            p { (i18n::t(l, "branding.what")) }
            (form(l, csrf, org, branding, problems))
        },
        panel: None,
    }
}

pub async fn show(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    Path(org): Path<String>,
) -> Response {
    let org = match id(&org) {
        Ok(org) => org,
        Err(e) => return respond(&e, &visitor),
    };
    match structure::branding(&state.db, &principal, org).await {
        Ok(branding) => page::render(
            StatusCode::OK,
            &visitor,
            &principal,
            branding_page(
                visitor.locale,
                &principal.csrf(),
                org,
                &branding,
                &Problems::none(),
            ),
        ),
        Err(e) => respond(&e, &visitor),
    }
}

#[derive(Deserialize)]
pub struct Given {
    #[serde(default)]
    nav: String,
    #[serde(default)]
    nav_on: String,
    #[serde(default)]
    background: String,
    #[serde(default)]
    background_on: String,
    #[serde(default)]
    logo_data: String,
    #[serde(default)]
    logo_remove: String,
}

pub async fn save(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    Path(org): Path<String>,
    axum::Form(given): axum::Form<Given>,
) -> Response {
    let org = match id(&org) {
        Ok(org) => org,
        Err(e) => return respond(&e, &visitor),
    };
    let logo = if !given.logo_data.trim().is_empty() {
        // Whatever does not decode is no picture, which the check refuses.
        Logo::Set(
            base64::engine::general_purpose::STANDARD
                .decode(given.logo_data.trim())
                .unwrap_or_default(),
        )
    } else if given.logo_remove == "1" {
        Logo::Remove
    } else {
        Logo::Keep
    };
    let on = |flag: &str, value: &str| (flag == "1").then(|| value.to_string());
    let nav = on(&given.nav_on, &given.nav);
    let background = on(&given.background_on, &given.background);
    match structure::set_branding(
        &state.db,
        &principal,
        org,
        nav.as_deref(),
        background.as_deref(),
        logo,
    )
    .await
    {
        Ok(_) => page::go(&visitor, &format!("/o/{org}/branding")),
        Err(e) if Problems::belongs_in_form(&e) => {
            let l = visitor.locale;
            let shown = Branding {
                nav: nav.filter(|c| Branding::colour_ok(c)),
                background: background.filter(|c| Branding::colour_ok(c)),
                logo: None,
            };
            let content = form(
                l,
                &principal.csrf(),
                org,
                &shown,
                &Problems::of(&e, &visitor),
            );
            page::form_again(
                &e,
                &visitor,
                &principal,
                &i18n::t(l, "branding.title"),
                content,
            )
        }
        Err(e) => respond(&e, &visitor),
    }
}

/// The logo, for whoever belongs to the organization. Its address carries
/// its version, so it may be kept.
pub async fn logo(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    Path(org): Path<String>,
) -> Response {
    let org = match id(&org) {
        Ok(org) => org,
        Err(e) => return respond(&e, &visitor),
    };
    match structure::logo(&state.db, &principal, org).await {
        Ok((bytes, kind)) => (
            StatusCode::OK,
            [
                (CONTENT_TYPE, kind),
                (X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
                (CACHE_CONTROL, "private, max-age=86400".to_string()),
            ],
            bytes,
        )
            .into_response(),
        Err(e) => respond(&e, &visitor),
    }
}
