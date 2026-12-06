// SPDX-License-Identifier: MIT OR Apache-2.0

//! `nx.http` (plan 5.5, FINAL-project §6.4): a request a script of a page
//! makes to another server, made by this server for it.
//!
//! Only to the addresses the operator allows (`scripts.http_allow`), each the
//! beginning of an address compared part by part — scheme, host, port, then
//! the path at a `/` — never as text. Redirects are not followed (the answer
//! is the redirect), no cookies are kept or passed on, nothing of the
//! visitor's request goes along but what the script set, and both ways are
//! held to a size; a request ends after [`TIMEOUT`] unless it says a
//! shorter or longer time (at most [`TIMEOUT_MAX`]).
//!
//! A host name of the list must lead to a public address (plan 8.2,
//! PROGRESS Q154): what it resolves to is checked when the connection is
//! made, so a name that points — or is made to point — into the local
//! network, the loopback or the link-local range is refused
//! (`script.http_private`), unless the operator allows that
//! (`http.allow_private`). An address the list names by its number is
//! taken as named.
//!
//! Who may ask is decided by the caller (the visitor of an app); this is
//! only the call.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use no50kyear_core::error::{Error, ErrorKind};
use reqwest::Url;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};

/// The longest a request may take, connecting included, unless it says
/// otherwise.
pub const TIMEOUT: Duration = Duration::from_secs(15);
/// The longest a request may ask for.
pub const TIMEOUT_MAX: Duration = Duration::from_secs(60);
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
    /// How long it may take; [`TIMEOUT`] if not said.
    pub timeout: Option<Duration>,
}

impl Request {
    /// A request as a script gives it: `{url, method?, headers?: {name:
    /// text}, body?: text}`. None if it is not of that shape.
    pub fn from_json(json: &serde_json::Value) -> Option<Request> {
        use serde_json::Value as Json;
        let object = json.as_object()?;
        let text = |key: &str| -> Option<Option<String>> {
            match object.get(key) {
                None | Some(Json::Null) => Some(None),
                Some(Json::String(s)) => Some(Some(s.clone())),
                Some(_) => None,
            }
        };
        let url = text("url")??;
        let method = text("method")?.unwrap_or_default();
        let body = text("body")?;
        let mut headers = Vec::new();
        match object.get("headers") {
            None | Some(Json::Null) => {}
            Some(Json::Object(given)) => {
                for (name, value) in given {
                    headers.push((name.clone(), value.as_str()?.to_string()));
                }
            }
            Some(_) => return None,
        }
        Some(Request {
            method,
            url,
            headers,
            body,
            timeout: None,
        })
    }

    /// The request as `from_json` reads it.
    pub fn to_json(&self) -> serde_json::Value {
        let headers: serde_json::Map<String, serde_json::Value> = self
            .headers
            .iter()
            .map(|(n, v)| (n.clone(), serde_json::Value::String(v.clone())))
            .collect();
        serde_json::json!({
            "method": self.method,
            "url": self.url,
            "headers": headers,
            "body": self.body,
        })
    }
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

    /// The addresses of `http.allow`, already checked by the
    /// configuration; host names must lead to public addresses. An entry
    /// that still does not parse is left out.
    pub fn new(allow: &[String]) -> Result<Outbound, String> {
        Outbound::with_private(allow, false)
    }

    /// As [`Outbound::new`]; with `private`, host names may lead into
    /// private ranges too (`http.allow_private`).
    pub fn with_private(allow: &[String], private: bool) -> Result<Outbound, String> {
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
            // Never through a proxy from the environment: the proxy would
            // resolve the name, past the check of private addresses (Q159 g).
            .no_proxy()
            .timeout(TIMEOUT)
            .connect_timeout(CONNECT_TIMEOUT)
            .user_agent(concat!("no50kyear/", env!("CARGO_PKG_VERSION")))
            .dns_resolver(Guarded { private })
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
        let mut call = client
            .request(method, url.clone())
            .headers(headers)
            .timeout(request.timeout.unwrap_or(TIMEOUT).min(TIMEOUT_MAX));
        if let Some(body) = request.body {
            if body.len() > MAX_BYTES {
                return Err(Error::new(ErrorKind::TooLarge, "script.http_too_large"));
            }
            call = call.body(body);
        }
        let failed = |e: reqwest::Error| {
            tracing::info!(host = url.host_str().unwrap_or(""), error = %e, "nx.http failed");
            if refused_as_private(&e) {
                Error::new(ErrorKind::Forbidden, "script.http_private").param("url", url.as_str())
            } else {
                Error::new(ErrorKind::Busy, "script.http_failed")
            }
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

/// The resolver of the client: the system's, with the addresses that are
/// not public left out unless private ones are allowed.
struct Guarded {
    private: bool,
}

/// A host name that leads to no public address.
#[derive(Debug)]
struct PrivateAddress;

impl std::fmt::Display for PrivateAddress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the host leads to no public address")
    }
}

impl std::error::Error for PrivateAddress {}

impl Resolve for Guarded {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_string();
        let private = self.private;
        Box::pin(async move {
            let found: Vec<SocketAddr> =
                tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            if found.is_empty() {
                return Err(format!("{host} has no address").into());
            }
            let kept: Vec<SocketAddr> = found
                .into_iter()
                .filter(|a| private || public(a.ip()))
                .collect();
            if kept.is_empty() {
                return Err(Box::new(PrivateAddress) as Box<dyn std::error::Error + Send + Sync>);
            }
            Ok(Box::new(kept.into_iter()) as Addrs)
        })
    }
}

/// Whether the failure was the resolver's refusal of a private address.
fn refused_as_private(error: &reqwest::Error) -> bool {
    let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(e) = cause {
        if e.is::<PrivateAddress>() {
            return true;
        }
        cause = e.source();
    }
    false
}

/// Whether an address is one of the internet: not the loopback, a private,
/// shared, link-local, documentation, multicast or reserved range.
pub fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => public_v4(v4),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => public_v4(v4),
            None => public_v6(v6),
        },
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || a == 0
        || a >= 240
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (b == 18 || b == 19)))
}

fn public_v6(ip: Ipv6Addr) -> bool {
    let first = ip.segments()[0];
    // 64:ff9b::/96 carries an IPv4 address (NAT64).
    if ip.segments()[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        let o = ip.octets();
        return public_v4(Ipv4Addr::new(o[12], o[13], o[14], o[15]));
    }
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        || (first & 0xfe00) == 0xfc00
        || (first & 0xffc0) == 0xfe80
        || (first & 0xffc0) == 0xfec0
        || (first == 0x2001 && ip.segments()[1] == 0x0db8)
        || ip.to_ipv4().is_some())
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
    // A slash or backslash written as `%2F` / `%5C` is a separator to many
    // servers: below a base it could climb out of it (`/v2/..%2Fadmin`).
    let lower = path.to_ascii_lowercase();
    if base != "/" && (lower.contains("%2f") || lower.contains("%5c")) {
        return false;
    }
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
        assert!(!allows(&api, "https://api.example.org/v2/..%2Fadmin"));
        assert!(!allows(&api, "https://api.example.org/v2/..%5cadmin"));
        let host = ["http://127.0.0.1:8080"];
        assert!(allows(&host, "http://127.0.0.1:8080/anything"));
        assert!(!allows(&host, "http://127.0.0.1:8081/anything"));
        assert!(!allows(&[], "https://api.example.org/v2"));
    }

    #[test]
    fn only_addresses_of_the_internet_count_as_public() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "224.0.0.1",
            "::1",
            "::",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "64:ff9b::a00:1",
            "2001:db8::1",
        ] {
            assert!(!public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "93.184.216.34",
            "1.1.1.1",
            "2606:4700::1111",
            "::ffff:1.1.1.1",
        ] {
            assert!(public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[tokio::test]
    async fn a_host_name_that_leads_to_the_loopback_is_refused() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let allow = vec![format!("http://localhost:{port}")];
        let refused = Outbound::new(&allow)
            .unwrap()
            .send(Request {
                url: format!("http://localhost:{port}/x"),
                ..Request::default()
            })
            .await
            .unwrap_err();
        assert_eq!(refused.code, "script.http_private");
        // Allowed by the operator, the request goes out (and fails here, as
        // nothing answers in time).
        drop(listener);
        let other = Outbound::with_private(&allow, true)
            .unwrap()
            .send(Request {
                url: format!("http://localhost:{port}/x"),
                timeout: Some(Duration::from_secs(2)),
                ..Request::default()
            })
            .await
            .unwrap_err();
        assert_eq!(other.code, "script.http_failed");
    }
}
