// SPDX-License-Identifier: MIT OR Apache-2.0

//! Custom components (plan 7.3, FINAL-project §6.5, C7): where a page or a
//! form layout names a script of the kind `component`, the published
//! version is shown in one of two ways.
//!
//! * **Trusted** (the default, for what the app's administrators write): the
//!   custom element `<nx-component>` of `assets/js/components.js` fetches
//!   `/_nx/w/{ws}/a/{app}/components/{name}.json` — the template and the
//!   CSS of the version — puts them into a shadow root of its own, and
//!   calls the module (`…/scripts/{name}.js`, as a button's) with the root,
//!   the props, the page's parameters, the record of the form and `nx`. It
//!   runs as the visitor, like a button script: no more than they may do.
//! * **Sandboxed** (for code from elsewhere): an `<iframe sandbox>` of
//!   `…/components/{name}/frame`, a document with a policy of its own — an
//!   origin of its own, no network, no forms, no way to the page or the
//!   session. It reaches records only by messages to the page
//!   (`components.js`), which answers a few reading calls through `nx` as
//!   the visitor (`assets/js/sandbox.js` is the frame's side).
//!
//! A component that fails shows that in its place; the page goes on. What
//! is shown in a frame is the component's alone: the page puts nothing of
//! its own into it but the context (props, parameters, the record).

use crate::error::respond;
use crate::scripts::module_url;
use crate::session::{AppState, SessionTx};
use crate::workspace::Inside;
use axum::extract::{Path, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use maud::{DOCTYPE, Markup, PreEscaped, html};
use no50kyear_core::catalog::{App, Script};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n;
use no50kyear_script as script;
use std::collections::BTreeMap;

fn json_url(ws: i64, app: &str, name: &str, version: i32) -> String {
    format!("/_nx/w/{ws}/a/{app}/components/{name}.json?v={version}")
}

fn frame_url(ws: i64, app: &str, name: &str, version: i32) -> String {
    format!("/_nx/w/{ws}/a/{app}/components/{name}/frame?v={version}")
}

/// The published component of an app by internal name, as the catalog has
/// it.
fn published<'c>(inside: &'c Inside, app: &App, name: &str) -> Option<&'c Script> {
    inside
        .catalog
        .script(app.id, name)
        .filter(|s| s.kind == "component" && s.published > 0)
}

/// A custom component where a page or a form shows it: the element that
/// runs it, or a note that it is gone or not published. `table` and
/// `record` are those of a form.
pub(crate) fn custom(
    inside: &Inside,
    app: &App,
    name: &str,
    props: &BTreeMap<String, String>,
    table: Option<&str>,
    record: Option<i64>,
) -> Markup {
    let l = inside.visitor.locale;
    let Some(found) = published(inside, app, name) else {
        return html! { p.nx-note { (i18n::t(l, "component.custom_missing")) } };
    };
    // Only the props the version declares, so a value left from an older
    // one does not reach it.
    let given: BTreeMap<&str, &str> = props
        .iter()
        .filter(|(k, _)| found.props.contains(k))
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let props = serde_json::to_string(&given).unwrap_or_else(|_| "{}".into());
    let ws = inside.ws();
    if found.sandboxed {
        html! {
            iframe.nx-custom-frame sandbox="allow-scripts" title=(found.name)
              src=(frame_url(ws, &app.internal_name, &found.internal_name, found.published))
              data-props=(props) data-table=[table] data-record=[record] {}
        }
    } else {
        html! {
            nx-component.nx-custom
              data-src=(json_url(ws, &app.internal_name, &found.internal_name, found.published))
              data-props=(props) data-table=[table] data-record=[record]
              data-failed=(i18n::t(l, "component.custom_failed")) {}
        }
    }
}

/// The version that runs of a component, as the visitor reads it (members
/// read published versions, row-level security decides).
async fn running(
    tx: &mut sqlx::PgConnection,
    app: &App,
    name: &str,
    sandboxed: bool,
) -> Result<(script::Module, script::Version), Error> {
    let module = script::find(tx, app.id, name).await?;
    let gone = || Error::new(ErrorKind::NotFound, "script.not_found").param("script", name);
    if module.kind != script::Kind::Component {
        return Err(gone());
    }
    let version = script::version(tx, &module, None).await?;
    // Each way is for its own kind: the page never takes the template of a
    // sandboxed component in, nor a frame a trusted one.
    if version.parts.sandboxed != sandboxed {
        return Err(gone());
    }
    Ok((module, version))
}

fn kept(response: &mut Response) {
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
}

/// `GET /_nx/w/{ws}/a/{app}/components/{name}.json` — the template, the
/// CSS and the module of a trusted component's version that runs.
pub async fn parts(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, file)): Path<(String, String, String)>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let app = match inside.app(&app) {
        Ok(app) => app.clone(),
        Err(answer) => return *answer,
    };
    let name = file.strip_suffix(".json").unwrap_or("");
    match running(&mut tx, &app, name, false).await {
        Ok((module, version)) => {
            let body = serde_json::json!({
                "module": module_url(inside.ws(), &app.internal_name, &module.internal_name, version.version),
                "template": version.parts.template,
                "style": version.parts.style,
            });
            let mut response = (StatusCode::OK, axum::Json(body)).into_response();
            kept(&mut response);
            response
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// The policy of a frame: an origin of its own (`sandbox`), its own two
/// scripts — the bridge by the nonce, the component's module as the blob
/// the bridge makes of it — and nothing from the network but pictures and
/// fonts of this server.
fn frame_policy(nonce: &str) -> String {
    format!(
        "sandbox allow-scripts; \
         default-src 'none'; \
         script-src 'nonce-{nonce}' blob:; \
         style-src 'unsafe-inline'; \
         img-src 'self' data: blob:; \
         font-src 'self'; \
         connect-src 'none'; \
         base-uri 'none'; \
         form-action 'none'; \
         frame-ancestors 'self'"
    )
}

/// `GET /_nx/w/{ws}/a/{app}/components/{name}/frame` — the document of a
/// sandboxed component: its CSS, its template, its module as text for the
/// bridge, which runs it when the page has sent the context.
pub async fn frame(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, name)): Path<(String, String, String)>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let app = match inside.app(&app) {
        Ok(app) => app.clone(),
        Err(answer) => return *answer,
    };
    let (_, version) = match running(&mut tx, &app, &name, true).await {
        Ok(found) => found,
        Err(e) => return respond(&e, &inside.visitor),
    };
    drop(tx);
    let l = inside.visitor.locale;
    let nonce = no50kyear_auth::token::new_token();
    // The template and the CSS are the component's own markup, in a
    // document that is nothing but the component's; `</style` would only
    // end its own CSS early.
    let document = html! {
        (DOCTYPE)
        html lang=(l.code()) {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                style { (PreEscaped(version.parts.style.replace("</style", "<\\/style"))) }
                script nonce=(nonce) src=(crate::assets::url("js/sandbox.js")) {}
            }
            body {
                (PreEscaped(&version.parts.template))
                template #nx-source data-source=(version.source)
                  data-failed=(i18n::t(l, "component.custom_failed")) {}
            }
        }
    };
    let mut response = (StatusCode::OK, document).into_response();
    kept(&mut response);
    let headers = response.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    if let Ok(policy) = HeaderValue::from_str(&frame_policy(&nonce)) {
        headers.insert(CONTENT_SECURITY_POLICY, policy);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_an_origin_of_its_own_without_the_network() {
        let p = frame_policy("abc");
        assert!(p.starts_with("sandbox allow-scripts;"), "{p}");
        assert!(!p.contains("allow-same-origin"), "{p}");
        assert!(p.contains("script-src 'nonce-abc' blob:;"), "{p}");
        assert!(p.contains("connect-src 'none'"), "{p}");
        assert!(p.contains("form-action 'none'"), "{p}");
        assert!(!p.contains("unsafe-eval"), "{p}");
    }
}
