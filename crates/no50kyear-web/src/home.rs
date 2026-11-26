// SPDX-License-Identifier: MIT OR Apache-2.0

//! `/`: the caller's workspaces, and the way to what they administer.

use crate::error::respond;
use crate::page::{self, Page, chip};
use crate::session::{AppState, SessionTx};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use maud::html;
use no50kyear_core::catalog::BaseRole;
use no50kyear_core::i18n::{self, Locale};
use no50kyear_ddl::structure;

pub fn role_label(l: Locale, role: BaseRole) -> String {
    match role {
        BaseRole::Admin => i18n::t(l, "role.admin"),
        BaseRole::Editor => i18n::t(l, "role.editor"),
        BaseRole::Viewer => i18n::t(l, "role.viewer"),
    }
}

pub async fn show(State(state): State<AppState>, session: SessionTx) -> Response {
    let SessionTx {
        principal,
        visitor,
        mut tx,
    } = session;
    let mine = match structure::memberships(&mut tx).await {
        Ok(found) => found,
        Err(e) => return respond(&e, &visitor),
    };
    drop(tx);
    let administered = match structure::organizations(&state.db, &principal).await {
        Ok(found) => found,
        Err(e) => return respond(&e, &visitor),
    };
    let l = visitor.locale;
    let content = html! {
        h1 { (i18n::t(l, "home.workspaces")) }
        @if mine.is_empty() {
            p.nx-empty { (i18n::t(l, "home.no_workspaces")) }
        }
        @for (i, m) in mine.iter().enumerate() {
            @if i == 0 || mine[i - 1].organization.id != m.organization.id {
                h2.nx-group { (m.organization.name) }
            }
            a.nx-card href={ "/w/" (m.workspace.id) } data-workspace=(m.workspace.id) {
                (chip(m.workspace.settings.icon.as_deref(), m.workspace.settings.color.as_deref(), &m.workspace.name))
                span.nx-card-name { (m.workspace.name) }
                span.nx-card-note { (role_label(l, m.role)) }
            }
        }
        @if !administered.is_empty() || principal.instance_admin {
            h2 { (i18n::t(l, "home.administration")) }
            ul.nx-list {
                @for o in &administered {
                    li { a href={ "/o/" (o.id) } data-organization=(o.id) { (o.name) } }
                }
                @if principal.instance_admin {
                    li { a href="/admin" { (i18n::t(l, "admin.title")) } }
                }
            }
        }
    };
    let page = Page {
        title: i18n::t(l, "home.title"),
        workspace: None,
        content,
        panel: None,
    };
    page::render(StatusCode::OK, &visitor, &principal, page)
}
