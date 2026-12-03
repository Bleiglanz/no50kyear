// SPDX-License-Identifier: MIT OR Apache-2.0

//! Calling a connection (plan 8.1, PROGRESS Q153): an action of a
//! [`ConnectionDef`] with an input, made into a request and sent through
//! [`Outbound`] — so only to the addresses the operator allows, without
//! redirects or cookies, held to the same time and size.
//!
//! `{name}` in the action's path takes the input's value of that name
//! (a text, number or truth value; encoded as a part of a path); the rest of
//! the input goes as the query of a GET or DELETE (values that are no
//! object or list) and as the JSON body of the other methods. The secret
//! goes as the definition's authentication says. The answer is parsed as
//! JSON where it is JSON, and is text otherwise.
//!
//! Who may call is decided by the caller; this is only the call.

use std::time::Instant;

use base64::Engine;
use no50kyear_core::connection::{Auth, ConnectionDef};
use no50kyear_core::error::{Error, ErrorKind};
use reqwest::Url;
use serde_json::{Map, Value};

use crate::http::{Outbound, Request};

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

/// The request an action with this input makes, without sending it.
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
    if def.auth.needs_secret() {
        let secret = secret
            .filter(|s| !s.is_empty())
            .ok_or_else(|| Error::new(ErrorKind::NotValid, "connection.no_credentials"))?;
        match &def.auth {
            Auth::None => {}
            Auth::Header { name } => headers.push((name.clone(), secret.to_string())),
            Auth::Bearer => headers.push(("authorization".into(), format!("Bearer {secret}"))),
            Auth::Basic { user } => {
                let pair =
                    base64::engine::general_purpose::STANDARD.encode(format!("{user}:{secret}"));
                headers.push(("authorization".into(), format!("Basic {pair}")));
            }
        }
    }
    Ok(Request {
        method: found.method.as_str().to_string(),
        url: url.to_string(),
        headers,
        body,
    })
}

/// Calls `action` of the connection with `input`.
pub async fn invoke(
    outbound: &Outbound,
    def: &ConnectionDef,
    secret: Option<&str>,
    action: &str,
    input: &Value,
) -> Result<Answer, Error> {
    let request = request(def, secret, action, input)?;
    let started = Instant::now();
    let answer = outbound.send(request).await?;
    let duration_ms = i32::try_from(started.elapsed().as_millis()).unwrap_or(i32::MAX);
    let body = if answer.body.trim().is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&answer.body).unwrap_or(Value::String(answer.body))
    };
    Ok(Answer {
        status: answer.status,
        body,
        duration_ms,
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
                },
                ActionDef {
                    name: "add".into(),
                    method: Method::Post,
                    path: "/items".into(),
                },
            ],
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
}
