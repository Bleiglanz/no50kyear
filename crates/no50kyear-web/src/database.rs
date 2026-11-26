// SPDX-License-Identifier: MIT OR Apache-2.0

//! The read-only login to the database of a workspace
//! (`/w/{ws}/settings/database`), for its administrators: whether there
//! is one, how to connect with it, a button that makes it or gives it a
//! new password — shown this once — and one that removes it. What the
//! login is and may do is the business of `no50kyear-ddl::bi`.

use crate::error::respond;
use crate::page::{self, Problems, form_start};
use crate::session::{AppState, SessionTx};
use crate::workspace::Inside;
use axum::extract::{Path, State};
use axum::response::Response;
use maud::{Markup, html};
use no50kyear_core::i18n;
use no50kyear_ddl::bi::{self, Access};

fn content(inside: &Inside, access: &Access, password: Option<&str>) -> Markup {
    let l = inside.visitor.locale;
    let address = format!("/w/{}/settings/database", inside.ws());
    html! {
        h1 { (i18n::t(l, "database.title")) }
        p { (i18n::t(l, "database.what")) }
        // What it means, before anything is made.
        p.nx-message-warning #nx-database-warning { (i18n::t(l, "database.past_the_rules")) }
        @if let Some(password) = password {
            div.nx-message-ok role="status" #nx-database-password {
                p { (i18n::t(l, "database.made")) }
                p { code { (password) } }
            }
        }
        @if access.exists {
            dl.nx-facts #nx-database-login {
                dt { (i18n::t(l, "database.user")) } dd { code { (access.role) } }
                dt { (i18n::t(l, "database.database")) } dd { code { (access.database) } }
                dt { (i18n::t(l, "database.schema")) } dd { code { (access.schema) } }
            }
            p.nx-note { (i18n::t(l, "database.where")) }
        } @else {
            p.nx-empty { (i18n::t(l, "database.none")) }
        }
        @if access.possible {
            form.nx-form method="post" action=(address) hx-post=(address) hx-target="#nx-content"
              hx-confirm=[access.exists.then(|| i18n::t(l, "database.renew_confirm"))] {
                (form_start(&inside.principal.csrf(), &Problems::none()))
                button type="submit" {
                    @if access.exists { (i18n::t(l, "database.renew")) } @else { (i18n::t(l, "database.make")) }
                }
            }
        } @else {
            p.nx-note #nx-database-not-possible {
                (i18n::t(l, "database.not_possible")) " "
                code { "ALTER ROLE no50kyear_owner CREATEROLE;" }
            }
        }
        @if access.exists && access.possible {
            form.nx-inline hx-delete=(address) hx-confirm=(i18n::t(l, "database.remove_confirm")) {
                button.nx-danger type="submit" { (i18n::t(l, "database.remove")) }
            }
        }
    }
}

async fn render(state: &AppState, inside: &Inside, password: Option<&str>) -> Response {
    let l = inside.visitor.locale;
    match bi::access(&state.db, &inside.principal, inside.ws()).await {
        Ok(access) => inside.page(
            &i18n::t(l, "database.title"),
            None,
            content(inside, &access, password),
            None,
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}

pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    render(&state, &inside, None).await
}

/// Makes the login, or gives it a new password. The answer is the page
/// with the password, which is shown this once.
pub async fn make(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    match bi::make(&state.db, &inside.principal, inside.ws()).await {
        Ok(password) => render(&state, &inside, Some(&password)).await,
        Err(e) => respond(&e, &inside.visitor),
    }
}

pub async fn remove(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    match bi::remove(&state.db, &inside.principal, inside.ws()).await {
        Ok(()) => page::go(
            &inside.visitor,
            &format!("/w/{}/settings/database", inside.ws()),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}
