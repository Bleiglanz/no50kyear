// SPDX-License-Identifier: MIT OR Apache-2.0

//! The API keys of a workspace (`/w/{ws}/settings/api-keys`, under the
//! settings of ADR 7): made, listed and ended by those who manage the
//! workspace. A key is shown once, in the answer that makes it.

use crate::error::respond;
use crate::page::{self, Problems, field, form_start, select};
use crate::session::{AppState, SessionTx};
use crate::table::zone;
use crate::workspace::Inside;
use axum::extract::{Path, State};
use axum::response::Response;
use maud::{Markup, html};
use no50kyear_auth::ApiKey;
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::format;
use no50kyear_core::i18n;

fn given<'p>(pairs: &'p [(String, String)], name: &str) -> &'p str {
    pairs
        .iter()
        .find(|(n, _)| n == name)
        .map_or("", |(_, v)| v.as_str())
}

fn content(
    inside: &Inside,
    keys: &[ApiKey],
    made: Option<&str>,
    typed: &[(String, String)],
    problems: &Problems,
) -> Markup {
    let l = inside.visitor.locale;
    let zone = zone(inside);
    let address = format!("/w/{}/settings/api-keys", inside.ws());
    let roles = vec![
        ("viewer".to_string(), i18n::t(l, "member.role.viewer")),
        ("editor".to_string(), i18n::t(l, "member.role.editor")),
        ("admin".to_string(), i18n::t(l, "member.role.admin")),
    ];
    let role = |token: &str| {
        roles
            .iter()
            .find(|(t, _)| t == token)
            .map_or_else(|| token.to_string(), |(_, label)| label.clone())
    };
    html! {
        h1 { (i18n::t(l, "api_key.list")) }
        p.nx-note {
            (i18n::t_with(l, "api_key.hint", &[("address", format!("/api/v1/workspace/{}", inside.ws()))]))
        }
        @if let Some(key) = made {
            div.nx-message-ok role="status" #nx-api-key {
                p { (i18n::t(l, "api_key.made")) }
                p { code { (key) } }
            }
        }
        @if keys.is_empty() {
            p.nx-empty { (i18n::t(l, "api_key.none")) }
        }
        @for key in keys {
            div.nx-row data-key=(key.id) {
                span.nx-row-name { (key.name) }
                @if key.scopes.iter().any(|s| s == "structure") {
                    span.nx-tag { (i18n::t(l, "api_key.structure")) }
                }
                @if key.scopes.iter().any(|s| s == "mcp") {
                    span.nx-tag { (i18n::t(l, "api_key.mcp")) }
                }
                span.nx-note {
                    (role(&key.base_role)) " · " (format::instant(l, key.created_at, zone)) " · "
                    @match key.last_used_at {
                        Some(at) => (i18n::t_with(l, "api_key.used", &[("at", format::instant(l, at, zone))])),
                        None => (i18n::t(l, "api_key.never_used")),
                    }
                }
                form.nx-inline hx-delete={ (address) "/" (key.id) } hx-confirm=(i18n::t(l, "api_key.revoke_confirm")) {
                    button.nx-danger type="submit" { (i18n::t(l, "api_key.revoke")) }
                }
            }
        }
        form.nx-form method="post" action=(address) hx-post=(address) hx-target="#nx-content" {
            h2 { (i18n::t(l, "api_key.new")) }
            (form_start(&inside.principal.csrf(), problems))
            (field(&i18n::t(l, "form.name"), "name", "text", given(typed, "name"), true, problems))
            (select(&i18n::t(l, "member.base_role"), "base_role", &roles, given(typed, "base_role"), problems))
            label.nx-check {
                input type="checkbox" name="scope" value="structure" checked[given(typed, "scope") == "structure"];
                span { (i18n::t(l, "api_key.scope_structure")) }
            }
            label.nx-check {
                input type="checkbox" name="scope" value="mcp" checked[typed.iter().any(|(n, v)| n == "scope" && v == "mcp")];
                span { (i18n::t(l, "api_key.scope_mcp")) }
            }
            @if let Some(problem) = problems.field("scopes") {
                span.nx-field-error role="alert" { (problem) }
            }
            button type="submit" { (i18n::t(l, "form.create")) }
        }
    }
}

async fn render(
    state: &AppState,
    inside: &Inside,
    made: Option<&str>,
    refused: Option<(&Error, &[(String, String)])>,
) -> Response {
    let l = inside.visitor.locale;
    let keys = match state.auth.api_keys(&inside.principal, inside.ws()).await {
        Ok(keys) => keys,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let (typed, problems): (&[(String, String)], Problems) = match refused {
        Some((error, typed)) => (typed, Problems::of(error, &inside.visitor)),
        None => (&[], Problems::none()),
    };
    let body = content(inside, &keys, made, typed, &problems);
    match refused {
        Some((error, _)) => page::form_again(
            error,
            &inside.visitor,
            &inside.principal,
            &i18n::t(l, "api_key.list"),
            body,
        ),
        None => inside.page(&i18n::t(l, "api_key.list"), None, body, None),
    }
}

pub async fn list(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    render(&state, &inside, None, None).await
}

/// Makes a key. The answer is the page with the key, which is shown this once.
pub async fn create(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    let made = state
        .auth
        .create_api_key_with(
            &inside.principal,
            inside.ws(),
            given(&pairs, "name"),
            given(&pairs, "base_role"),
            &pairs
                .iter()
                .filter(|(n, _)| n == "scope")
                .map(|(_, v)| v.clone())
                .collect::<Vec<_>>(),
        )
        .await;
    match made {
        Ok((_, key)) => render(&state, &inside, Some(&key), None).await,
        Err(e) if Problems::belongs_in_form(&e) => {
            render(&state, &inside, None, Some((&e, &pairs))).await
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

pub async fn revoke(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, key)): Path<(String, String)>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    let done = async {
        let key = key
            .parse()
            .map_err(|_| Error::new(ErrorKind::NotFound, "api_key.not_found"))?;
        state
            .auth
            .revoke_api_key(&inside.principal, inside.ws(), key)
            .await
    }
    .await;
    match done {
        Ok(()) => page::go(
            &inside.visitor,
            &format!("/w/{}/settings/api-keys", inside.ws()),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}
