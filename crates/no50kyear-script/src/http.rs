// SPDX-License-Identifier: MIT OR Apache-2.0

//! `nx.http` (plan 5.5, FINAL-project §6.4): a request a script of a page
//! makes to another server, made by this server for it.
//!
//! Only to the addresses the operator allows (`scripts.http_allow`), each the
//! beginning of an address compared part by part — scheme, host, port, then
//! the path at a `/` — never as text. Redirects are not followed (the answer
//! is the redirect), no cookies are kept or passed on, nothing of the
//! visitor's request goes along but what the script set, and both ways are
//! held to a size; a request ends after [`TIMEOUT`].
//!
//! Who may ask is decided by the caller (the visitor of an app); this is
//! only the call.

use std::time::Duration;

use no50kyear_core::error::{Error, ErrorKind};
use reqwest::Url;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};

/// The longest a request may take, connecting included.
pub const TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// The most a body may have, sent or answered.
pub const MAX_BYTES: usize = 2 * 1024 * 1024;
/// At most this many headers set by a script.
const MAX_HEADERS: usize = 30;

/// Headers a script may not set: they belong to the connection, would
/// pretend to be the visitor's, or speak for a proxy.
const REFUSED: &[&str] = &[
    "host",
    "cookie",
    "connection",
    "content-length",
    "transfer-encoding",
    "te",
    "trailer",
    "upgrade",
    "keep-alive",
    "expect",
    "forwarded",
    "x-forwarded-for",
    "x-forwarded-host",
    "x-forwarded-proto",
    "x-real-ip",
];

/// What a script asks for.
#[derive(Debug, Clone, Default)]
pub struct Request {
    /// GET when empty.
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

/// What the other server answered: status, headers but cookies, the body as
/// text.
#[derive(Debug, Clone)]
pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

/// The client and the addresses it may reach.
pub struct Outbound {
    allow: Vec<Url>,
    client: Option<reqwest::Client>,
}

impl Outbound {
    /// Nothing is allowed: `nx.http` refuses every address.
    pub fn none() -> Outbound {
        Outbound {
            allow: Vec::new(),
            client: None,
        }
    }

    /// The addresses of `scripts.http_allow`, already checked by the
    /// configuration. An entry that still does not parse is left out.
    pub fn new(allow: &[String]) -> Result<Outbound, String> {
        let allow: Vec<Url> = allow
            .iter()
            .filter_map(|a| Url::parse(a).ok())
            .filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
            .collect();
        if allow.is_empty() {
            return Ok(Outbound::none());
        }
        // TLS as for the database and the S3 store: rustls with ring.
        // Whoever came first has installed it already.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT)
            .connect_timeout(CONNECT_TIMEOUT)
            .user_agent(concat!("no50kyear/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| format!("the HTTP client for scripts: {e}"))?;
        Ok(Outbound {
            allow,
            client: Some(client),
        })
    }

    /// Whether any address is allowed.
    pub fn enabled(&self) -> bool {
        self.client.is_some()
    }

    /// Whether this address is below one of the allowed ones.
    pub fn allows(&self, url: &Url) -> bool {
        url.username().is_empty()
            && url.password().is_none()
            && self.allow.iter().any(|a| below(url, a))
    }

    /// Whether an address given as text is allowed.
    pub fn allows_address(&self, url: &str) -> bool {
        Url::parse(url.trim()).is_ok_and(|u| self.allows(&u))
    }

    /// Makes the request, if its address is allowed.
    pub async fn send(&self, request: Request) -> Result<Answer, Error> {
        let not_valid = || Error::new(ErrorKind::BadRequest, "script.http_not_valid");
        let url = Url::parse(request.url.trim()).map_err(|_| not_valid())?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(not_valid());
        }
        let Some(client) = self.client.as_ref().filter(|_| self.allows(&url)) else {
            return Err(Error::new(ErrorKind::Forbidden, "script.http_not_allowed")
                .param("url", url.as_str()));
        };
        let method = match request.method.to_ascii_uppercase().as_str() {
            "" | "GET" => reqwest::Method::GET,
            "POST" => reqwest::Method::POST,
            "PUT" => reqwest::Method::PUT,
            "PATCH" => reqwest::Method::PATCH,
            "DELETE" => reqwest::Method::DELETE,
            "HEAD" => reqwest::Method::HEAD,
            _ => return Err(not_valid()),
        };
        if request.headers.len() > MAX_HEADERS {
            return Err(not_valid());
        }
        let mut headers = HeaderMap::new();
        for (name, value) in &request.headers {
            let name = HeaderName::from_bytes(name.trim().as_bytes()).map_err(|_| not_valid())?;
            let refused = REFUSED.contains(&name.as_str())
                || name.as_str().starts_with("proxy-")
                || name.as_str().starts_with("sec-");
            if refused {
                return Err(not_valid());
            }
            let value = HeaderValue::from_str(value).map_err(|_| not_valid())?;
            headers.append(name, value);
        }
        let mut call = client.request(method, url.clone()).headers(headers);
        if let Some(body) = request.body {
            if body.len() > MAX_BYTES {
                return Err(Error::new(ErrorKind::TooLarge, "script.http_too_large"));
            }
            call = call.body(body);
        }
        let failed = |e: reqwest::Error| {
            tracing::info!(host = url.host_str().unwrap_or(""), error = %e, "nx.http failed");
            Error::new(ErrorKind::Busy, "script.http_failed")
        };
        let mut response = call.send().await.map_err(failed)?;
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .filter(|(name, _)| name.as_str() != "set-cookie")
            .filter_map(|(name, value)| {
                value
                    .to_str()
                    .ok()
                    .map(|v| (name.as_str().to_string(), v.to_string()))
            })
            .collect();
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(failed)? {
            if body.len() + chunk.len() > MAX_BYTES {
                return Err(Error::new(ErrorKind::TooLarge, "script.http_too_large"));
            }
            body.extend_from_slice(&chunk);
        }
        tracing::info!(
            host = url.host_str().unwrap_or(""),
            status,
            bytes = body.len(),
            "nx.http"
        );
        Ok(Answer {
            status,
            headers,
            body: String::from_utf8_lossy(&body).into_owned(),
        })
    }
}

/// Whether `url` is `allowed` or below it: same scheme, host and port, and
/// its path is the allowed path or goes on from it at a `/`.
fn below(url: &Url, allowed: &Url) -> bool {
    if url.scheme() != allowed.scheme()
        || url.host_str() != allowed.host_str()
        || url.port_or_known_default() != allowed.port_or_known_default()
    {
        return false;
    }
    let base = allowed.path();
    let path = url.path();
    base == "/"
        || path == base
        || (base.ends_with('/') && path.starts_with(base))
        || (path.starts_with(base) && path[base.len()..].starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allows(allow: &[&str], url: &str) -> bool {
        let allow: Vec<String> = allow.iter().map(|a| a.to_string()).collect();
        Outbound::new(&allow)
            .unwrap()
            .allows(&Url::parse(url).unwrap())
    }

    #[test]
    fn an_address_is_allowed_only_below_an_allowed_one() {
        let api = ["https://api.example.org/v2"];
        assert!(allows(&api, "https://api.example.org/v2"));
        assert!(allows(&api, "https://api.example.org/v2/items?x=1"));
        assert!(allows(&api, "https://API.example.org:443/v2/items"));
        assert!(!allows(&api, "https://api.example.org/v20"));
        assert!(!allows(&api, "https://api.example.org/"));
        assert!(!allows(&api, "http://api.example.org/v2"));
        assert!(!allows(&api, "https://api.example.org:8443/v2"));
        assert!(!allows(&api, "https://api.example.org.evil.test/v2"));
        assert!(!allows(&api, "https://evil.test/api.example.org/v2"));
        assert!(!allows(&api, "https://user@api.example.org/v2"));
        assert!(!allows(&api, "https://api.example.org/v2/../admin"));
        let host = ["http://127.0.0.1:8080"];
        assert!(allows(&host, "http://127.0.0.1:8080/anything"));
        assert!(!allows(&host, "http://127.0.0.1:8081/anything"));
        assert!(!allows(&[], "https://api.example.org/v2"));
    }
}
