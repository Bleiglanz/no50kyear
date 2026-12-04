// SPDX-License-Identifier: MIT OR Apache-2.0

//! The cookies of No50kyear. All are `HttpOnly` and `SameSite=Lax`.

use axum::http::HeaderMap;
use axum::http::header::COOKIE;

/// The browser session.
pub const SESSION: &str = "no50kyear_session";
/// The step between password and code of an account with a second factor:
/// a token of `meta.login_challenge`, for five minutes.
pub const CHALLENGE: &str = "no50kyear_challenge";
/// A login through the provider of single sign-on (plan 8.4), on its way
/// there and back: a token of `meta.oidc_login`, for ten minutes.
pub const SSO: &str = "no50kyear_sso";
/// A random value for visitors who are not logged in; the CSRF token of the
/// login form is derived from it.
pub const VISITOR: &str = "no50kyear_visitor";

/// The value of a cookie of the request. Values we set are tokens without
/// special characters; anything else is not ours and is ignored.
pub fn get(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(n, _)| *n == name)
        .map(|(_, value)| value.to_string())
        .filter(|value| {
            (1..=200).contains(&value.len())
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
}

/// A `Set-Cookie` value. `max_age` None: until the browser closes.
pub fn set(name: &str, value: &str, max_age: Option<u64>, secure: bool) -> String {
    let mut cookie = format!("{name}={value}; Path=/; HttpOnly; SameSite=Lax");
    if let Some(seconds) = max_age {
        cookie.push_str(&format!("; Max-Age={seconds}"));
    }
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

/// A `Set-Cookie` value that removes the cookie.
pub fn clear(name: &str, secure: bool) -> String {
    set(name, "", Some(0), secure)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn a_cookie_is_found_among_others() {
        let mut headers = HeaderMap::new();
        headers.append(
            COOKIE,
            HeaderValue::from_static("a=1; no50kyear_session=abc-DEF_9; b=2"),
        );
        headers.append(COOKIE, HeaderValue::from_static("no50kyear_visitor=xyz"));
        assert_eq!(get(&headers, SESSION).as_deref(), Some("abc-DEF_9"));
        assert_eq!(get(&headers, VISITOR).as_deref(), Some("xyz"));
        assert_eq!(get(&headers, "session"), None);
    }

    #[test]
    fn values_that_are_not_tokens_are_ignored() {
        for bad in [
            "no50kyear_session=",
            "no50kyear_session=a b",
            "no50kyear_session=\"x\"",
            "no50kyear_session=a%20b",
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(COOKIE, HeaderValue::from_str(bad).unwrap());
            assert_eq!(get(&headers, SESSION), None, "{bad}");
        }
    }

    #[test]
    fn attributes() {
        assert_eq!(
            set(SESSION, "t", Some(60), true),
            "no50kyear_session=t; Path=/; HttpOnly; SameSite=Lax; Max-Age=60; Secure"
        );
        assert_eq!(
            set(VISITOR, "t", None, false),
            "no50kyear_visitor=t; Path=/; HttpOnly; SameSite=Lax"
        );
        assert_eq!(
            clear(SESSION, false),
            "no50kyear_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0"
        );
    }
}
