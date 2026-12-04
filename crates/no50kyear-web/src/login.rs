// SPDX-License-Identifier: MIT OR Apache-2.0

//! `/login`, `/logout` and the start page.

use crate::cookie;
use crate::error::{message, respond};
use crate::page::{self, Problems};
use crate::session::{AppState, CSRF_FIELD, Visitor};
use axum::extract::{ConnectInfo, FromRequestParts, Query, State};
use axum::http::HeaderMap;
use axum::http::header::{CACHE_CONTROL, SET_COOKIE, USER_AGENT};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use maud::html;
use no50kyear_auth::{Device, Login, SignIn, token};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n;
use serde::Deserialize;
use std::net::{IpAddr, SocketAddr};

/// The address the connection comes from, where the server knows it.
pub struct Client(pub Option<IpAddr>);

/// The client of a connection that may have come through reverse proxies.
/// `forwarded` is the `X-Forwarded-For` header, which is believed only if
/// the connection itself comes from a trusted proxy; the client is then the
/// last address in it that is not a trusted proxy (anything further left
/// can be made up by the client).
pub fn client_address(peer: IpAddr, forwarded: Option<&str>, trusted: &[IpAddr]) -> IpAddr {
    if !trusted.contains(&peer) {
        return peer;
    }
    forwarded
        .into_iter()
        .flat_map(|header| header.rsplit(','))
        .map(|part| part.trim().parse::<IpAddr>())
        // An entry that is no address ends the chain that can be believed.
        .take_while(Result::is_ok)
        .flatten()
        .find(|address| !trusted.contains(address))
        .unwrap_or(peer)
}

impl FromRequestParts<AppState> for Client {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip());
        // Several headers of the name are one list.
        let forwarded: Vec<&str> = parts
            .headers
            .get_all("x-forwarded-for")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .collect();
        let forwarded = (!forwarded.is_empty()).then(|| forwarded.join(","));
        Ok(Client(peer.map(|peer| {
            client_address(peer, forwarded.as_deref(), &state.trusted_proxies)
        })))
    }
}

#[derive(Deserialize, Default)]
pub struct Next {
    #[serde(default)]
    next: String,
}

#[derive(Deserialize)]
pub struct Credentials {
    #[serde(default)]
    email: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    next: String,
}

/// Where to go after the login: a path on this server, or the start page.
pub(crate) fn safe(next: &str) -> &str {
    let local = next.starts_with('/')
        && !next.starts_with("//")
        && !next.contains('\\')
        && !next.chars().any(char::is_control);
    if local { next } else { "/" }
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn add_cookie(response: &mut Response, value: &str) {
    if let Ok(value) = HeaderValue::from_str(value) {
        response.headers_mut().append(SET_COOKIE, value);
    }
}

/// Who runs the instance, as the operator wrote it (`server.imprint`).
fn imprint(visitor: &Visitor) -> maud::Markup {
    html! {
        @if let Some(text) = visitor.imprint.as_deref() {
            footer.nx-imprint {
                @for (at, line) in text.lines().enumerate() {
                    @if at > 0 { br; }
                    (line)
                }
            }
        }
    }
}

fn form(
    visitor: &Visitor,
    secret: &str,
    email: &str,
    next: &str,
    error: Option<&Error>,
    sso: Option<&str>,
) -> maud::Markup {
    let locale = visitor.locale;
    let body = html! {
        main.nx-auth {
            h1 { (i18n::t(locale, "login.title")) }
            @if let Some(error) = error {
                p.nx-message-error role="alert" { (message(error, locale, &visitor.request_id)) }
            }
            form method="post" action="/login" {
                input type="hidden" name=(CSRF_FIELD) value=(token::csrf(secret));
                input type="hidden" name="next" value=(next);
                label {
                    (i18n::t(locale, "login.email"))
                    input type="email" name="email" value=(email) required autofocus autocomplete="username";
                }
                label {
                    (i18n::t(locale, "login.password"))
                    input type="password" name="password" required autocomplete="current-password";
                }
                button type="submit" { (i18n::t(locale, "login.submit")) }
            }
            // Single sign-on (plan 8.4): a form of its own, so that
            // starting it needs the CSRF token too.
            @if let Some(name) = sso {
                form.nx-sso method="post" action="/login/sso" {
                    input type="hidden" name=(CSRF_FIELD) value=(token::csrf(secret));
                    input type="hidden" name="next" value=(next);
                    button type="submit" { (i18n::t_with(locale, "login.sso", &[("provider", name.to_string())])) }
                }
            }
        }
    };
    page::bare(
        locale,
        &i18n::t(locale, "login.title"),
        None,
        html! { (body) (imprint(visitor)) },
    )
}

/// The form with a visitor cookie, which the CSRF token of the form is derived from.
fn form_response(
    state: &AppState,
    status: StatusCode,
    visitor: &Visitor,
    email: &str,
    next: &str,
    error: Option<&Error>,
) -> Response {
    let (secret, fresh) = match &visitor.visitor_token {
        Some(secret) => (secret.clone(), false),
        None => (token::new_token(), true),
    };
    let sso = state.auth.oidc().map(|p| p.name());
    let mut response = (status, form(visitor, &secret, email, next, error, sso)).into_response();
    if fresh {
        add_cookie(
            &mut response,
            &cookie::set(cookie::VISITOR, &secret, None, visitor.secure),
        );
    }
    if let Some((_, seconds)) =
        error.and_then(|e| e.params.iter().find(|(n, _)| *n == "retry_after"))
        && let Ok(value) = HeaderValue::from_str(seconds)
    {
        response
            .headers_mut()
            .insert(axum::http::header::RETRY_AFTER, value);
    }
    no_store(response)
}

pub async fn show(
    State(state): State<AppState>,
    visitor: Visitor,
    Query(query): Query<Next>,
) -> Response {
    if visitor.principal.is_some() {
        return no_store(Redirect::to(safe(&query.next)).into_response());
    }
    form_response(
        &state,
        StatusCode::OK,
        &visitor,
        "",
        safe(&query.next),
        None,
    )
}

/// Where a login comes from, as the session keeps it.
fn device(client: Option<IpAddr>, headers: &HeaderMap) -> Device {
    Device {
        address: client,
        user_agent: headers
            .get(USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string),
    }
}

/// The answer to a complete login: the session cookie, and on to `next`.
fn signed_in(state: &AppState, visitor: &Visitor, login: &Login, next: &str) -> Response {
    tracing::Span::current().record("actor", login.user_id.to_string());
    let mut response = Redirect::to(next).into_response();
    let lifetime = state.auth.settings().absolute.as_secs();
    add_cookie(
        &mut response,
        &cookie::set(
            cookie::SESSION,
            &login.token,
            Some(lifetime),
            visitor.secure,
        ),
    );
    add_cookie(
        &mut response,
        &cookie::clear(cookie::VISITOR, visitor.secure),
    );
    add_cookie(
        &mut response,
        &cookie::clear(cookie::CHALLENGE, visitor.secure),
    );
    no_store(response)
}

pub async fn submit(
    State(state): State<AppState>,
    visitor: Visitor,
    Client(client): Client,
    headers: HeaderMap,
    axum::Form(given): axum::Form<Credentials>,
) -> Response {
    let next = safe(&given.next);
    let login = state
        .auth
        .sign_in(
            &given.email,
            &given.password,
            client,
            &device(client, &headers),
            visitor.session_cookie.as_deref(),
        )
        .await;
    match login {
        Ok(SignIn::Session(login)) => signed_in(&state, &visitor, &login, next),
        // The password was right; the code is asked on a page of its own.
        Ok(SignIn::Code { challenge }) => {
            let mut response =
                Redirect::to(&format!("/login/code?next={}", page::encode(next))).into_response();
            add_cookie(
                &mut response,
                &cookie::set(cookie::CHALLENGE, &challenge, Some(300), visitor.secure),
            );
            no_store(response)
        }
        Err(e)
            if matches!(
                e.kind,
                ErrorKind::Unauthenticated | ErrorKind::TooManyRequests
            ) || e.code == "auth.password_login_off" =>
        {
            let status = StatusCode::from_u16(e.status()).unwrap_or(StatusCode::UNAUTHORIZED);
            // The address is kept, the password never.
            form_response(&state, status, &visitor, given.email.trim(), next, Some(&e))
        }
        Err(e) => respond(&e, &visitor),
    }
}

fn code_form(visitor: &Visitor, secret: &str, next: &str, error: Option<&Error>) -> maud::Markup {
    let locale = visitor.locale;
    let body = html! {
        main.nx-auth {
            h1 { (i18n::t(locale, "login.code_title")) }
            @if let Some(error) = error {
                p.nx-message-error role="alert" { (message(error, locale, &visitor.request_id)) }
            }
            p { (i18n::t(locale, "login.code_text")) }
            form method="post" action="/login/code" {
                input type="hidden" name=(CSRF_FIELD) value=(token::csrf(secret));
                input type="hidden" name="next" value=(next);
                label {
                    (i18n::t(locale, "login.code"))
                    input type="text" name="code" required autofocus autocomplete="one-time-code" inputmode="text" maxlength="20" spellcheck="false";
                }
                button type="submit" { (i18n::t(locale, "login.code_submit")) }
            }
            p { a href={ "/login?next=" (page::encode(next)) } { (i18n::t(locale, "login.start_again")) } }
        }
    };
    page::bare(
        locale,
        &i18n::t(locale, "login.code_title"),
        None,
        html! { (body) (imprint(visitor)) },
    )
}

fn code_response(
    status: StatusCode,
    visitor: &Visitor,
    next: &str,
    error: Option<&Error>,
) -> Response {
    let (secret, fresh) = match &visitor.visitor_token {
        Some(secret) => (secret.clone(), false),
        None => (token::new_token(), true),
    };
    let mut response = (status, code_form(visitor, &secret, next, error)).into_response();
    if fresh {
        add_cookie(
            &mut response,
            &cookie::set(cookie::VISITOR, &secret, None, visitor.secure),
        );
    }
    no_store(response)
}

#[derive(Deserialize)]
pub struct CodeForm {
    #[serde(default)]
    code: String,
    #[serde(default)]
    next: String,
}

/// The second step of a login with a second factor.
pub async fn show_code(
    visitor: Visitor,
    headers: HeaderMap,
    Query(query): Query<Next>,
) -> Response {
    if visitor.principal.is_some() {
        return no_store(Redirect::to(safe(&query.next)).into_response());
    }
    if cookie::get(&headers, cookie::CHALLENGE).is_none() {
        return no_store(
            Redirect::to(&format!("/login?next={}", page::encode(safe(&query.next))))
                .into_response(),
        );
    }
    code_response(StatusCode::OK, &visitor, safe(&query.next), None)
}

pub async fn submit_code(
    State(state): State<AppState>,
    visitor: Visitor,
    Client(client): Client,
    headers: HeaderMap,
    axum::Form(given): axum::Form<CodeForm>,
) -> Response {
    let next = safe(&given.next);
    let challenge = cookie::get(&headers, cookie::CHALLENGE).unwrap_or_default();
    let done = state
        .auth
        .complete_sign_in(
            &challenge,
            &given.code,
            client,
            &device(client, &headers),
            visitor.session_cookie.as_deref(),
        )
        .await;
    match done {
        Ok(login) => signed_in(&state, &visitor, &login, next),
        // Too old or too many tries: the password again.
        Err(e) if e.code == "auth.challenge_gone" => {
            let mut response = form_response(
                &state,
                StatusCode::UNAUTHORIZED,
                &visitor,
                "",
                next,
                Some(&e),
            );
            add_cookie(
                &mut response,
                &cookie::clear(cookie::CHALLENGE, visitor.secure),
            );
            response
        }
        Err(e) if Problems::belongs_in_form(&e) || e.kind == ErrorKind::TooManyRequests => {
            let status =
                StatusCode::from_u16(e.status()).unwrap_or(StatusCode::UNPROCESSABLE_ENTITY);
            code_response(status, &visitor, next, Some(&e))
        }
        Err(e) => respond(&e, &visitor),
    }
}

#[derive(Deserialize)]
pub struct SsoStart {
    #[serde(default)]
    next: String,
}

/// Starts a login through the provider (plan 8.4): the browser goes there
/// with a cookie that only the way back takes.
pub async fn sso_start(
    State(state): State<AppState>,
    visitor: Visitor,
    Client(client): Client,
    axum::Form(given): axum::Form<SsoStart>,
) -> Response {
    let next = safe(&given.next);
    match state.auth.start_sso(next, client).await {
        Ok((secret, address)) => {
            let mut response = Redirect::to(&address).into_response();
            add_cookie(
                &mut response,
                &cookie::set(cookie::SSO, &secret, Some(600), visitor.secure),
            );
            no_store(response)
        }
        Err(e) if e.code == "auth.sso_off" => respond(&e, &visitor),
        Err(e) => {
            let status = StatusCode::from_u16(e.status()).unwrap_or(StatusCode::BAD_GATEWAY);
            form_response(&state, status, &visitor, "", next, Some(&e))
        }
    }
}

#[derive(Deserialize)]
pub struct SsoBack {
    #[serde(default)]
    state: String,
    #[serde(default)]
    code: String,
    #[serde(default)]
    error: String,
}

/// The way back from the provider: the session, or the login form with
/// what went wrong.
pub async fn sso_back(
    State(state): State<AppState>,
    visitor: Visitor,
    Client(client): Client,
    headers: HeaderMap,
    Query(given): Query<SsoBack>,
) -> Response {
    let secret = cookie::get(&headers, cookie::SSO).unwrap_or_default();
    let done = if given.error.is_empty() {
        state
            .auth
            .finish_sso(
                &secret,
                &given.state,
                &given.code,
                &device(client, &headers),
                visitor.session_cookie.as_deref(),
            )
            .await
    } else {
        // The provider said no (the person cancelled, or may not use this
        // instance); what it says is not shown.
        tracing::info!(error = %given.error.chars().take(100).collect::<String>(), "oidc: the provider refused");
        Err(Error::new(ErrorKind::Unauthenticated, "auth.sso_refused"))
    };
    let mut response = match done {
        Ok((login, next)) => signed_in(&state, &visitor, &login, safe(&next)),
        Err(e) if e.code == "auth.sso_off" => respond(&e, &visitor),
        Err(e) => {
            let status = StatusCode::from_u16(e.status()).unwrap_or(StatusCode::UNAUTHORIZED);
            form_response(&state, status, &visitor, "", "/", Some(&e))
        }
    };
    add_cookie(&mut response, &cookie::clear(cookie::SSO, visitor.secure));
    response
}

pub async fn logout(State(state): State<AppState>, visitor: Visitor) -> Response {
    if let Some(sent) = &visitor.session_cookie
        && let Err(e) = state.auth.logout(sent).await
    {
        return respond(&e, &visitor);
    }
    let mut response = Redirect::to("/login").into_response();
    add_cookie(
        &mut response,
        &cookie::clear(cookie::SESSION, visitor.secure),
    );
    no_store(response)
}

#[cfg(test)]
mod tests {
    use super::safe;

    #[test]
    fn the_client_behind_trusted_proxies_is_the_last_address_they_did_not_add() {
        use super::client_address;
        let ip = |s: &str| s.parse::<std::net::IpAddr>().unwrap();
        let trusted = [ip("10.0.0.1"), ip("10.0.0.2")];
        // No proxy configured, or a connection that is not from one: the header is not believed.
        assert_eq!(
            client_address(ip("203.0.113.9"), Some("1.2.3.4"), &[]),
            ip("203.0.113.9")
        );
        assert_eq!(
            client_address(ip("203.0.113.9"), Some("1.2.3.4"), &trusted),
            ip("203.0.113.9")
        );
        // From a proxy: the address it saw.
        assert_eq!(
            client_address(ip("10.0.0.1"), Some("198.51.100.7"), &trusted),
            ip("198.51.100.7")
        );
        // Two proxies in a row, and a client that sent a header of its own.
        assert_eq!(
            client_address(
                ip("10.0.0.1"),
                Some("6.6.6.6, 198.51.100.7, 10.0.0.2"),
                &trusted
            ),
            ip("198.51.100.7")
        );
        // Nothing usable: the proxy itself.
        for header in [
            None,
            Some(""),
            Some("unknown"),
            Some("10.0.0.2"),
            Some("198.51.100.7, nonsense"),
        ] {
            assert_eq!(
                client_address(ip("10.0.0.1"), header, &trusted),
                ip("10.0.0.1"),
                "{header:?}"
            );
        }
        assert_eq!(
            client_address(ip("10.0.0.1"), Some("2001:db8::7"), &trusted),
            ip("2001:db8::7")
        );
    }

    #[test]
    fn only_local_paths_are_followed_after_login() {
        for good in ["/", "/w/1/a/2?sort=-name", "/account"] {
            assert_eq!(safe(good), good);
        }
        for bad in [
            "",
            "//evil.example",
            "https://evil.example/",
            "/\\evil.example",
            "javascript:alert(1)",
            "w/1",
            "/a\nb",
        ] {
            assert_eq!(safe(bad), "/", "{bad:?}");
        }
    }
}
