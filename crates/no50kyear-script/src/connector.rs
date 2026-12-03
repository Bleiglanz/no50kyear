// SPDX-License-Identifier: MIT OR Apache-2.0

//! Calling a connection (plans 8.1 and 8.2, PROGRESS Q153, Q154): an action
//! of a [`ConnectionDef`] with an input, made into a request and sent
//! through [`Outbound`] — so only to the addresses the operator allows,
//! never to a private one by a host name, without redirects or cookies,
//! held to a size and to the connection's time.
//!
//! `{name}` in the action's path takes the input's value of that name
//! (a text, number or truth value; encoded as a part of a path); the rest of
//! the input goes as the query of a GET or DELETE (values that are no
//! object or list) and as the JSON body of the other methods. The secret
//! goes as the definition's authentication says; for OAuth 2 it is the
//! client's secret, with which a token is asked for and kept until shortly
//! before it runs out (and asked for again once if the service refuses it).
//! The answer is parsed as JSON where it is JSON, and is text otherwise.
//!
//! An action that reads a list is read a page at a time ([`read_page`]):
//! its records, and where the next page starts (a cursor, given back for
//! the next call).
//!
//! Every call gives a [`Trace`] for the log, whatever came of it. Who may
//! call is decided by the caller; this is only the call.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine;
use no50kyear_core::connection::{Auth, ConnectionDef, Paging, select};
use no50kyear_core::error::{Error, ErrorKind};
use reqwest::Url;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::http::{self, Outbound, Request};

/// The most of an answer the log keeps, in characters.
pub const EXCERPT_CHARS: usize = 2000;

/// What the other system answered.
#[derive(Debug, Clone)]
pub struct Answer {
    pub status: u16,
    /// JSON if the body is JSON, a string otherwise (or null if empty).
    pub body: Value,
    pub duration_ms: i32,
}

impl Answer {
    /// Whether the other system took it (2xx).
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// A page of a list.
#[derive(Debug, Clone)]
pub struct Page {
    pub status: u16,
    pub records: Vec<Value>,
    /// Where the next page starts; None after the last.
    pub next: Option<Value>,
    pub duration_ms: i32,
}

/// What the log keeps of a call: the request (method and address; never a
/// header, so never a secret), and of the answer its status, the beginning
/// of its body and how long it took. Empty where it did not get so far.
#[derive(Debug, Clone, Default)]
pub struct Trace {
    pub request: Option<String>,
    pub status: Option<u16>,
    pub excerpt: Option<String>,
    pub duration_ms: Option<i32>,
}

/// The bytes of a path part, with everything but the unreserved
/// characters of RFC 3986 percent-encoded.
fn encode_part(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn scalar_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// The request an action with this input makes, without sending it. For
/// OAuth 2 the token is not in it yet: [`send`] asks for it.
pub fn request(
    def: &ConnectionDef,
    secret: Option<&str>,
    action: &str,
    input: &Value,
) -> Result<Request, Error> {
    let found = def.action(action).ok_or_else(|| {
        Error::new(ErrorKind::NotFound, "connection.action_not_found").param("action", action)
    })?;
    let mut rest: Map<String, Value> = match input {
        Value::Null => Map::new(),
        Value::Object(o) => o.clone(),
        _ => {
            return Err(Error::new(
                ErrorKind::BadRequest,
                "connection.input_not_valid",
            ));
        }
    };
    // The path, its placeholders filled.
    let mut path = String::new();
    let mut tail = found.path.as_str();
    while let Some(open) = tail.find('{') {
        let close = open + tail[open..].find('}').unwrap_or(tail.len() - open);
        let name = &tail[open + 1..close];
        let value = rest
            .remove(name)
            .as_ref()
            .and_then(scalar_text)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                Error::new(ErrorKind::BadRequest, "connection.input_missing").param("name", name)
            })?;
        path.push_str(&tail[..open]);
        path.push_str(&encode_part(&value));
        tail = &tail[(close + 1).min(tail.len())..];
    }
    path.push_str(tail);
    let address = format!("{}{}", def.base_url.trim_end_matches('/'), path);
    let mut url = Url::parse(&address)
        .map_err(|_| Error::new(ErrorKind::BadRequest, "connection.base_not_valid"))?;
    let mut headers = vec![("accept".to_string(), "application/json".to_string())];
    let body = if found.method.has_body() {
        headers.push(("content-type".into(), "application/json".into()));
        Some(Value::Object(rest).to_string())
    } else {
        if !rest.is_empty() {
            let mut query = url.query_pairs_mut();
            for (name, value) in &rest {
                let Some(text) = scalar_text(value) else {
                    return Err(Error::new(
                        ErrorKind::BadRequest,
                        "connection.input_not_valid",
                    ));
                };
                query.append_pair(name, &text);
            }
        }
        None
    };
    let mut request = Request {
        method: found.method.as_str().to_string(),
        url: url.to_string(),
        headers,
        body,
        timeout: Some(def.timeout()),
    };
    authorize(def, secret, &mut request)?;
    Ok(request)
}

/// Puts the secret where the definition says; for OAuth 2 only checks
/// that there is one.
fn authorize(
    def: &ConnectionDef,
    secret: Option<&str>,
    request: &mut Request,
) -> Result<(), Error> {
    if !def.auth.needs_secret() {
        return Ok(());
    }
    let secret = secret
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::new(ErrorKind::NotValid, "connection.no_credentials"))?;
    let headers = &mut request.headers;
    match &def.auth {
        Auth::None | Auth::OAuth2 { .. } => {}
        Auth::Header { name } => headers.push((name.clone(), secret.to_string())),
        Auth::Bearer => headers.push(("authorization".into(), format!("Bearer {secret}"))),
        Auth::Basic { user } => {
            let pair = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{secret}"));
            headers.push(("authorization".into(), format!("Basic {pair}")));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- OAuth 2

/// Tokens of this process, by a hash of where and for whom they were
/// asked (the secret included, so a new secret asks anew), with when they
/// stop being used.
type Tokens = Mutex<HashMap<[u8; 32], (String, Instant)>>;

fn tokens() -> &'static Tokens {
    static TOKENS: OnceLock<Tokens> = OnceLock::new();
    TOKENS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The most tokens kept; beyond, the ones run out go, then all.
const TOKENS_MAX: usize = 1000;

fn token_key(token_url: &str, client_id: &str, scope: &str, secret: &str) -> [u8; 32] {
    let mut hash = Sha256::new();
    for part in [token_url, client_id, scope, secret] {
        hash.update(part.as_bytes());
        hash.update([0]);
    }
    hash.finalize().into()
}

/// A token for the client of `def` (OAuth 2 client credentials): the one
/// kept, unless `fresh` or it runs out, else asked for at the token
/// address. The trace is that request's, if one was made.
async fn token(
    outbound: &Outbound,
    (token_url, client_id, scope): (&String, &str, &str),
    timeout: Duration,
    secret: &str,
    fresh: bool,
    trace: &mut Trace,
) -> Result<String, Error> {
    let key = token_key(token_url, client_id, scope, secret);
    let now = Instant::now();
    if !fresh {
        let kept = tokens().lock().ok().and_then(|t| {
            t.get(&key)
                .filter(|(_, until)| *until > now)
                .map(|(token, _)| token.clone())
        });
        if let Some(token) = kept {
            return Ok(token);
        }
    }
    let mut body = String::from("grant_type=client_credentials");
    if !scope.is_empty() {
        body.push_str("&scope=");
        body.push_str(&encode_part(scope));
    }
    // RFC 6749 §2.3.1: both encoded as a form, then Basic.
    let pair = base64::engine::general_purpose::STANDARD.encode(format!(
        "{}:{}",
        encode_part(client_id),
        encode_part(secret)
    ));
    let request = Request {
        method: "POST".into(),
        url: token_url.to_string(),
        headers: vec![
            ("accept".into(), "application/json".into()),
            (
                "content-type".into(),
                "application/x-www-form-urlencoded".into(),
            ),
            ("authorization".into(), format!("Basic {pair}")),
        ],
        body: Some(body),
        timeout: Some(timeout),
    };
    let answer = traced(outbound, request, trace).await?;
    let failed = || {
        Error::new(ErrorKind::Busy, "connection.token_failed")
            .param("status", answer.status.to_string())
    };
    if !(200..300).contains(&answer.status) {
        return Err(failed());
    }
    let parsed: Value = serde_json::from_str(&answer.body).map_err(|_| failed())?;
    let token = parsed["access_token"]
        .as_str()
        .filter(|t| !t.is_empty() && !t.contains(char::is_control))
        .ok_or_else(failed)?
        .to_string();
    // Used until 30 seconds before it runs out, and for an hour at most.
    let lives = parsed["expires_in"].as_u64().unwrap_or(3600).min(3600);
    let until = now + Duration::from_secs(lives.saturating_sub(30));
    if let Ok(mut kept) = tokens().lock() {
        if kept.len() >= TOKENS_MAX {
            kept.retain(|_, (_, until)| *until > now);
            if kept.len() >= TOKENS_MAX {
                kept.clear();
            }
        }
        kept.insert(key, (token.clone(), until));
    }
    Ok(token)
}

// ---------------------------------------------------------------- sending

/// Sends one request and notes it in the trace.
async fn traced(
    outbound: &Outbound,
    request: Request,
    trace: &mut Trace,
) -> Result<http::Answer, Error> {
    *trace = Trace {
        request: Some(format!("{} {}", request.method, request.url)),
        ..Trace::default()
    };
    let started = Instant::now();
    let answer = outbound.send(request).await?;
    trace.duration_ms = Some(i32::try_from(started.elapsed().as_millis()).unwrap_or(i32::MAX));
    trace.status = Some(answer.status);
    trace.excerpt = Some(answer.body.chars().take(EXCERPT_CHARS).collect());
    Ok(answer)
}

/// Sends the request of an action, with a token first for OAuth 2 (and a
/// new one once if the service answers 401).
async fn send(
    outbound: &Outbound,
    def: &ConnectionDef,
    secret: Option<&str>,
    request: Request,
    trace: &mut Trace,
) -> Result<http::Answer, Error> {
    let (
        Auth::OAuth2 {
            token_url,
            client_id,
            scope,
        },
        Some(secret),
    ) = (&def.auth, secret)
    else {
        return traced(outbound, request, trace).await;
    };
    let client = (token_url, client_id.as_str(), scope.as_str());
    let mut fresh = false;
    loop {
        let token = token(outbound, client, def.timeout(), secret, fresh, trace).await?;
        let mut sent = request.clone();
        sent.headers
            .push(("authorization".into(), format!("Bearer {token}")));
        let answer = traced(outbound, sent, trace).await?;
        if answer.status == 401 && !fresh {
            fresh = true;
            continue;
        }
        return Ok(answer);
    }
}

fn parsed(body: &str) -> Value {
    if body.trim().is_empty() {
        Value::Null
    } else {
        serde_json::from_str(body).unwrap_or_else(|_| Value::String(body.to_string()))
    }
}

/// Calls `action` of the connection with `input`.
pub async fn invoke(
    outbound: &Outbound,
    def: &ConnectionDef,
    secret: Option<&str>,
    action: &str,
    input: &Value,
) -> (Trace, Result<Answer, Error>) {
    let mut trace = Trace::default();
    let result = async {
        let request = request(def, secret, action, input)?;
        let answer = send(outbound, def, secret, request, &mut trace).await?;
        Ok(Answer {
            status: answer.status,
            body: parsed(&answer.body),
            duration_ms: trace.duration_ms.unwrap_or(0),
        })
    }
    .await;
    (trace, result)
}

// ---------------------------------------------------------------- lists

/// The address `rel="next"` of a `Link` header, if there is one.
fn link_next(header: &str) -> Option<&str> {
    let mut rest = header;
    while let Some(open) = rest.find('<') {
        let close = open + rest[open..].find('>')?;
        let target = &rest[open + 1..close];
        let params_end = rest[close..].find('<').map_or(rest.len(), |n| close + n);
        let params = &rest[close + 1..params_end];
        let is_next = params.split(';').any(|p| {
            let p = p.trim().trim_end_matches(',').trim();
            p.split_once('=').is_some_and(|(name, value)| {
                name.trim().eq_ignore_ascii_case("rel")
                    && value
                        .trim()
                        .trim_matches('"')
                        .split_ascii_whitespace()
                        .any(|r| r.eq_ignore_ascii_case("next"))
            })
        });
        if is_next {
            return Some(target);
        }
        rest = &rest[params_end..];
    }
    None
}

/// Whether `url` is the base address of the connection or below it: the
/// next page of a `Link` header may not lead elsewhere.
fn below_base(def: &ConnectionDef, url: &Url) -> bool {
    let Ok(base) = Url::parse(&def.base_url) else {
        return false;
    };
    let path = base.path().trim_end_matches('/');
    url.scheme() == base.scheme()
        && url.host_str() == base.host_str()
        && url.port_or_known_default() == base.port_or_known_default()
        && url.username().is_empty()
        && url.password().is_none()
        && (url.path() == path || url.path().starts_with(&format!("{path}/")) || path.is_empty())
}

fn not_a_list(action: &str) -> Error {
    Error::new(ErrorKind::NotValid, "connection.not_a_list").param("action", action)
}

/// Reads one page of the list `action` reads, with `input`, from where
/// `cursor` says (the first page without one).
pub async fn read_page(
    outbound: &Outbound,
    def: &ConnectionDef,
    secret: Option<&str>,
    action: &str,
    input: &Value,
    cursor: Option<&Value>,
) -> (Trace, Result<Page, Error>) {
    let mut trace = Trace::default();
    let result = read(outbound, def, secret, action, input, cursor, &mut trace).await;
    (trace, result)
}

async fn read(
    outbound: &Outbound,
    def: &ConnectionDef,
    secret: Option<&str>,
    action: &str,
    input: &Value,
    cursor: Option<&Value>,
    trace: &mut Trace,
) -> Result<Page, Error> {
    let found = def.action(action).ok_or_else(|| {
        Error::new(ErrorKind::NotFound, "connection.action_not_found").param("action", action)
    })?;
    let records_at = found.records.as_deref().ok_or_else(|| not_a_list(action))?;
    let bad_cursor = || Error::new(ErrorKind::BadRequest, "connection.cursor_not_valid");
    let mut input = match input {
        Value::Null => Map::new(),
        Value::Object(o) => o.clone(),
        _ => {
            return Err(Error::new(
                ErrorKind::BadRequest,
                "connection.input_not_valid",
            ));
        }
    };
    // Where this page starts, as the paging counts.
    let mut at: u64 = 0;
    match (&found.paging, cursor) {
        (Paging::None | Paging::Link, _) => {}
        (
            Paging::Page {
                param,
                size_param,
                size,
            },
            _,
        ) => {
            at = match cursor {
                None => 1,
                Some(c) => c.as_u64().filter(|n| *n >= 1).ok_or_else(bad_cursor)?,
            };
            input.insert(param.clone(), at.into());
            if let (Some(name), Some(size)) = (size_param, size) {
                input.insert(name.clone(), (*size).into());
            }
        }
        (
            Paging::Offset {
                param,
                limit_param,
                limit,
            },
            _,
        ) => {
            at = match cursor {
                None => 0,
                Some(c) => c.as_u64().ok_or_else(bad_cursor)?,
            };
            input.insert(param.clone(), at.into());
            input.insert(limit_param.clone(), (*limit).into());
        }
        (Paging::Cursor { param, .. }, Some(c)) => {
            let token = scalar_text(c)
                .filter(|t| !t.is_empty())
                .ok_or_else(bad_cursor)?;
            input.insert(param.clone(), token.into());
        }
        (Paging::Cursor { .. }, None) => {}
    }
    let mut request = request(def, secret, action, &Value::Object(input))?;
    if matches!(found.paging, Paging::Link)
        && let Some(c) = cursor
    {
        // The next page is the address the service named, below the base.
        let url = c
            .as_str()
            .and_then(|u| Url::parse(u).ok())
            .filter(|u| below_base(def, u))
            .ok_or_else(bad_cursor)?;
        request.url = url.to_string();
    }
    let sent_to = Url::parse(&request.url).map_err(|_| bad_cursor())?;
    let answer = send(outbound, def, secret, request, trace).await?;
    if !(200..300).contains(&answer.status) {
        return Err(Error::new(ErrorKind::Busy, "connection.read_failed")
            .param("status", answer.status.to_string()));
    }
    let body: Value = serde_json::from_str(&answer.body)
        .map_err(|_| Error::new(ErrorKind::Busy, "connection.answer_not_json"))?;
    let records = select(records_at, &body)
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| {
            Error::new(ErrorKind::Busy, "connection.records_not_found").param("path", records_at)
        })?;
    let n = records.len() as u64;
    let next: Option<Value> = match &found.paging {
        Paging::None => None,
        Paging::Page { size, .. } => {
            let full = size.is_none_or(|s| n >= u64::from(s));
            (n > 0 && full).then(|| (at + 1).into())
        }
        Paging::Offset { limit, .. } => (n > 0 && n >= u64::from(*limit)).then(|| (at + n).into()),
        Paging::Cursor { next, .. } => select(next, &body)
            .and_then(scalar_text)
            .filter(|t| !t.is_empty())
            .filter(|t| cursor.and_then(scalar_text).as_deref() != Some(t.as_str()))
            .filter(|_| n > 0)
            .map(Value::String),
        Paging::Link => answer
            .headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("link"))
            .find_map(|(_, value)| link_next(value))
            .and_then(|target| sent_to.join(target).ok())
            .filter(|u| *u != sent_to)
            .map(|u| Value::String(u.to_string())),
    };
    Ok(Page {
        status: answer.status,
        records,
        next,
        duration_ms: trace.duration_ms.unwrap_or(0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use no50kyear_core::connection::{ActionDef, Method};
    use serde_json::json;

    fn def(auth: Auth) -> ConnectionDef {
        ConnectionDef {
            base_url: "https://api.example.org/v2/".into(),
            auth,
            actions: vec![
                ActionDef {
                    name: "customer".into(),
                    method: Method::Get,
                    path: "/customers/{id}/orders".into(),
                    records: None,
                    paging: Paging::None,
                },
                ActionDef {
                    name: "add".into(),
                    method: Method::Post,
                    path: "/items".into(),
                    records: None,
                    paging: Paging::None,
                },
            ],
            timeout_s: Some(20),
        }
    }

    fn header<'r>(r: &'r Request, name: &str) -> Option<&'r str> {
        r.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn the_path_takes_its_values_and_the_rest_goes_as_query_or_body() {
        let d = def(Auth::Bearer);
        let r = request(
            &d,
            Some("tok"),
            "customer",
            &json!({"id": "a/b c", "since": 2026, "open": true}),
        )
        .unwrap();
        assert_eq!(r.method, "GET");
        assert_eq!(
            r.url,
            "https://api.example.org/v2/customers/a%2Fb%20c/orders?open=true&since=2026"
        );
        assert_eq!(header(&r, "authorization"), Some("Bearer tok"));
        assert!(r.body.is_none());
        assert_eq!(r.timeout, Some(Duration::from_secs(20)));

        let r = request(
            &d,
            Some("tok"),
            "add",
            &json!({"name": "Bolt", "tags": [1]}),
        )
        .unwrap();
        assert_eq!(r.url, "https://api.example.org/v2/items");
        assert_eq!(
            serde_json::from_str::<Value>(r.body.as_deref().unwrap()).unwrap(),
            json!({"name": "Bolt", "tags": [1]})
        );
        assert_eq!(header(&r, "content-type"), Some("application/json"));
    }

    #[test]
    fn what_is_missing_or_not_fitting_is_refused() {
        let d = def(Auth::Bearer);
        let code = |r: Result<Request, Error>| r.unwrap_err().code;
        assert_eq!(
            code(request(&d, Some("t"), "customer", &json!({}))),
            "connection.input_missing"
        );
        assert_eq!(
            code(request(&d, Some("t"), "customer", &json!({"id": ""}))),
            "connection.input_missing"
        );
        assert_eq!(
            code(request(
                &d,
                Some("t"),
                "customer",
                &json!({"id": 1, "x": {"a": 1}})
            )),
            "connection.input_not_valid"
        );
        assert_eq!(
            code(request(&d, Some("t"), "add", &json!([1]))),
            "connection.input_not_valid"
        );
        assert_eq!(
            code(request(&d, Some("t"), "nothing", &Value::Null)),
            "connection.action_not_found"
        );
        assert_eq!(
            code(request(&d, None, "add", &Value::Null)),
            "connection.no_credentials"
        );
    }

    #[test]
    fn the_secret_goes_as_the_definition_says() {
        let r = request(
            &def(Auth::Header {
                name: "X-API-Key".into(),
            }),
            Some("k1"),
            "add",
            &Value::Null,
        )
        .unwrap();
        assert_eq!(header(&r, "x-api-key"), Some("k1"));
        assert_eq!(header(&r, "authorization"), None);
        let r = request(
            &def(Auth::Basic {
                user: "olga".into(),
            }),
            Some("pw"),
            "add",
            &Value::Null,
        )
        .unwrap();
        // base64("olga:pw")
        assert_eq!(header(&r, "authorization"), Some("Basic b2xnYTpwdw=="));
        let r = request(&def(Auth::None), None, "add", &Value::Null).unwrap();
        assert_eq!(header(&r, "authorization"), None);
    }

    #[test]
    fn the_next_page_of_a_link_header_stays_below_the_base() {
        assert_eq!(
            link_next(
                r#"<https://x.org/a?page=1>; rel="prev", <https://x.org/a?page=3>; rel="next""#
            ),
            Some("https://x.org/a?page=3")
        );
        assert_eq!(link_next(r#"</items?c=2>; rel=next"#), Some("/items?c=2"));
        assert_eq!(link_next(r#"<https://x.org/a>; rel="last""#), None);
        assert_eq!(link_next(""), None);
        let d = def(Auth::None);
        let below = |u: &str| below_base(&d, &Url::parse(u).unwrap());
        assert!(below("https://api.example.org/v2/items?page=2"));
        assert!(!below("https://api.example.org/v3/items"));
        assert!(!below("https://api.example.org/v2x"));
        assert!(!below("https://evil.test/v2/items"));
        assert!(!below("http://api.example.org/v2/items"));
    }
}
