// SPDX-License-Identifier: MIT OR Apache-2.0

//! Who is asking: the session middleware, the CSRF check for every unsafe
//! method, and the extractors handlers use.

use crate::cookie;
use crate::error::respond;
use axum::body::Body;
use axum::extract::{FromRequest, FromRequestParts, Request, State};
use axum::http::header::{ACCEPT_LANGUAGE, CONTENT_TYPE, SET_COOKIE};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method};
use axum::middleware::Next;
use axum::response::Response;
use no50kyear_auth::{Auth, Principal, token};
use no50kyear_catalog::Db;
use no50kyear_core::config::SecureCookies;
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n::Locale;
use sqlx::{Postgres, Transaction};
use std::sync::Arc;

/// What the routes share. Cheap to clone.
#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub auth: Arc<Auth>,
    pub catalog: Arc<no50kyear_catalog::CatalogCache>,
    pub default_locale: Locale,
    pub secure_cookies: SecureCookies,
    /// Reverse proxies whose `X-Forwarded-For` is believed.
    pub trusted_proxies: Arc<Vec<std::net::IpAddr>>,
    /// The store of uploaded files.
    pub files: Arc<no50kyear_files::Files>,
    /// The changes of records, for the streams of open pages.
    pub live: Arc<crate::live::Hub>,
    /// The tile source of maps; None: locations are typed, with no map.
    pub map: Option<Arc<no50kyear_core::config::Map>>,
    /// What `nx.http` of page scripts may reach (`scripts.http_allow`).
    pub outbound: Arc<no50kyear_script::http::Outbound>,
    /// Who runs the instance (`server.imprint`), shown under the login.
    pub imprint: Option<Arc<str>>,
    /// The directory of the backups of workspaces (`backup.dir`); None:
    /// the backups page says there is none.
    pub backups: Option<Arc<std::path::PathBuf>>,
    /// The instance key that seals connector credentials (plan 8.1); None:
    /// none can be kept.
    pub key: Option<Arc<no50kyear_core::seal::Key>>,
    /// The language model of the AI module (plan 5.9), if the instance has one.
    pub ai: Option<Arc<no50kyear_script::ai::Provider>>,
}

/// Name of the form field and of the header that carry the CSRF token.
pub const CSRF_FIELD: &str = "_csrf";
pub const CSRF_HEADER: &str = "x-csrf-token";
/// A form is read into memory to find the token; larger bodies must use the header.
const FORM_LIMIT: usize = 1024 * 1024;

/// What the session middleware found out about a request.
#[derive(Clone)]
pub struct Visitor {
    pub principal: Option<Principal>,
    /// The cookie of a visitor who is not logged in.
    pub visitor_token: Option<String>,
    /// The session cookie as sent, valid or not.
    pub session_cookie: Option<String>,
    pub locale: Locale,
    pub secure: bool,
    pub request_id: String,
    pub htmx: bool,
    /// The id of the element an htmx request will swap (`HX-Target`).
    pub htmx_target: Option<String>,
    /// REST and script routes answer errors as JSON.
    pub wants_json: bool,
    /// Who runs the instance (`server.imprint`).
    pub imprint: Option<Arc<str>>,
}

impl Visitor {
    /// The CSRF token this visitor must send, if they can send one at all.
    pub fn csrf(&self) -> Option<String> {
        match (&self.principal, &self.visitor_token) {
            (Some(p), _) => Some(p.csrf()),
            (None, Some(t)) => Some(token::csrf(t)),
            (None, None) => None,
        }
    }
}

pub(crate) fn secure(state: &AppState, headers: &HeaderMap) -> bool {
    match state.secure_cookies {
        SecureCookies::Always => true,
        SecureCookies::Never => false,
        SecureCookies::Auto => headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.eq_ignore_ascii_case("https")),
    }
}

/// Looks the session up and puts a [`Visitor`] into the request. A session
/// cookie that is no longer valid is removed from the browser.
pub async fn load(State(state): State<AppState>, mut request: Request, next: Next) -> Response {
    let headers = request.headers();
    let session_cookie = cookie::get(headers, cookie::SESSION);
    let secure = secure(&state, headers);
    let accept = headers
        .get(ACCEPT_LANGUAGE)
        .and_then(|v| v.to_str().ok())
        .and_then(Locale::from_accept);
    let mut visitor = Visitor {
        principal: None,
        visitor_token: cookie::get(headers, cookie::VISITOR),
        session_cookie: session_cookie.clone(),
        locale: accept.unwrap_or(state.default_locale),
        secure,
        request_id: headers
            .get(crate::trace::REQUEST_ID)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string(),
        htmx: headers.contains_key("hx-request"),
        htmx_target: headers
            .get("hx-target")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string),
        imprint: state.imprint.clone(),
        wants_json: request.uri().path().starts_with("/api/")
            || request.uri().path().starts_with("/_nx/"),
    };
    let mut stale = false;
    if let Some(sent) = &session_cookie {
        match state.auth.authenticate(sent).await {
            Ok(Some(principal)) => {
                tracing::Span::current().record("actor", principal.user_id.to_string());
                // ADR 8 §2: the profile comes first.
                if let Some(locale) = Locale::from_code(&principal.locale) {
                    visitor.locale = locale;
                }
                visitor.principal = Some(principal);
            }
            Ok(None) => stale = true,
            Err(e) => return respond(&e, &visitor),
        }
    }
    request.extensions_mut().insert(visitor);
    let mut response = next.run(request).await;
    // Unless the handler set a new session cookie itself (login).
    let handler_set = response
        .headers()
        .get_all(SET_COOKIE)
        .iter()
        .any(|v| v.as_bytes().starts_with(cookie::SESSION.as_bytes()));
    if stale
        && !handler_set
        && let Ok(value) = HeaderValue::from_str(&cookie::clear(cookie::SESSION, secure))
    {
        response.headers_mut().append(SET_COOKIE, value);
    }
    response
}

/// For the records of page scripts (`no50kyear_api::browser_router`): the
/// visitor's session as the caller of the API handlers. Without a session
/// the answer is 401, as JSON.
pub async fn browser_caller(mut request: Request, next: Next) -> Response {
    let Some(visitor) = request.extensions().get::<Visitor>().cloned() else {
        return axum::response::IntoResponse::into_response(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
        );
    };
    let Some(principal) = visitor.principal.clone() else {
        let error = Error::new(ErrorKind::Unauthenticated, "auth.required");
        return respond(&error, &visitor);
    };
    request
        .extensions_mut()
        .insert(no50kyear_api::BrowserCaller {
            principal,
            locale: visitor.locale,
        });
    next.run(request).await
}

fn csrf_error() -> Error {
    Error::new(ErrorKind::Forbidden, "auth.csrf")
}

/// Refuses every request with an unsafe method that does not carry the CSRF
/// token of its session, in the header or in a form field.
pub async fn csrf(request: Request, next: Next) -> Response {
    if matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    ) {
        return next.run(request).await;
    }
    let Some(visitor) = request.extensions().get::<Visitor>().cloned() else {
        return next.run(request).await;
    };
    let from_header = request
        .headers()
        .get(CSRF_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let is_form = request
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/x-www-form-urlencoded"));

    let (given, request) = match from_header {
        Some(given) => (Some(given), request),
        None if is_form => {
            let (parts, body) = request.into_parts();
            let Ok(bytes) = axum::body::to_bytes(body, FORM_LIMIT).await else {
                let e = Error::new(ErrorKind::TooLarge, "request.too_large");
                return respond(&e, &visitor);
            };
            let probe = Request::builder()
                .method(Method::POST)
                .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(bytes.clone()))
                .expect("a plain request");
            let given = axum::Form::<Vec<(String, String)>>::from_request(probe, &())
                .await
                .ok()
                .and_then(|form| form.0.into_iter().find(|(name, _)| name == CSRF_FIELD))
                .map(|(_, value)| value);
            (given, Request::from_parts(parts, Body::from(bytes)))
        }
        None => (None, request),
    };

    let ok = match (&given, &visitor.principal, &visitor.visitor_token) {
        (Some(given), Some(principal), _) => principal.csrf_matches(given),
        (Some(given), None, Some(secret)) => token::csrf_matches(secret, given),
        _ => false,
    };
    if !ok {
        tracing::warn!("request refused: CSRF token missing or wrong");
        return respond(&csrf_error(), &visitor);
    }
    next.run(request).await
}

// ---------------------------------------------------------------- extractors

fn visitor_of(parts: &Parts) -> Visitor {
    parts
        .extensions
        .get::<Visitor>()
        .cloned()
        .expect("the session middleware is in front of every route")
}

impl<S: Send + Sync> FromRequestParts<S> for Visitor {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Response> {
        Ok(visitor_of(parts))
    }
}

/// The logged-in user. A request without a valid session is sent to the
/// login page (ADR 9 §2).
pub struct Current(pub Principal, pub Visitor);

fn encode(text: &str) -> String {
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

fn login_needed(parts: &Parts, visitor: &Visitor) -> Response {
    let path = parts.uri.path();
    let error = Error::new(ErrorKind::Unauthenticated, "auth.required");
    if visitor.wants_json || visitor.htmx {
        return respond(&error, visitor);
    }
    let target = if parts.method == Method::GET {
        let here = parts.uri.path_and_query().map_or(path, |pq| pq.as_str());
        format!("/login?next={}", encode(here))
    } else {
        "/login".to_string()
    };
    axum::response::Redirect::to(&target).into_response_with_no_store()
}

trait NoStore {
    fn into_response_with_no_store(self) -> Response;
}

impl<T: axum::response::IntoResponse> NoStore for T {
    fn into_response_with_no_store(self) -> Response {
        let mut response = self.into_response();
        response.headers_mut().insert(
            axum::http::header::CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        );
        response
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Current {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Response> {
        let visitor = visitor_of(parts);
        match visitor.principal.clone() {
            Some(principal) => Ok(Current(principal, visitor)),
            None => Err(login_needed(parts, &visitor)),
        }
    }
}

/// The logged-in user and the request transaction on the pool of
/// `no50kyear_app`, with `no50kyear.session` set (ADR 2 §1). Everything a handler
/// reads or writes for the user goes through `tx`.
pub struct SessionTx {
    pub principal: Principal,
    pub visitor: Visitor,
    pub tx: Transaction<'static, Postgres>,
}

impl FromRequestParts<AppState> for SessionTx {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Response> {
        let Current(principal, visitor) = Current::from_request_parts(parts, state).await?;
        match principal.begin(&state.db).await {
            Ok(tx) => Ok(SessionTx {
                principal,
                visitor,
                tx,
            }),
            Err(e) => Err(respond(&e, &visitor)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::encode;

    #[test]
    fn next_targets_are_encoded() {
        assert_eq!(
            encode("/w/1/a/2?sort=-name&q=a b"),
            "/w/1/a/2%3Fsort%3D-name%26q%3Da%20b"
        );
        assert_eq!(encode("/ä"), "/%C3%A4");
    }
}
