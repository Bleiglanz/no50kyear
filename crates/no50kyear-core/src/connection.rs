// SPDX-License-Identifier: MIT OR Apache-2.0

//! A connection of a workspace to another system (plan 8.1, PROGRESS Q153):
//! what it is (its kind) and how it is reached, without its credentials,
//! which are sealed apart ([`crate::seal`]).
//!
//! The one kind there is, `rest`, is a web service: a base address, a way
//! to authenticate, and named actions — a method and a path below the base
//! address. An action is invoked with an input object: `{name}` in the path
//! takes the input's value of that name; the rest of the input goes as the
//! query of a GET or DELETE and as the JSON body of the other methods.
//!
//! An action that reads a list (plan 8.2, PROGRESS Q154) says where in the
//! answer its records are ([`ActionDef::records`], a path like
//! `data.items`) and how it goes on to the next page ([`Paging`]).

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::catalog::is_internal_name;
use crate::error::FieldError;

/// The most actions a connection has.
pub const ACTIONS_MAX: usize = 50;
/// The longest address or path.
const ADDRESS_MAX: usize = 2000;
/// How long a request waits unless the connection says otherwise, and the
/// most it may say, in seconds.
pub const TIMEOUT_DEFAULT_S: u16 = 15;
pub const TIMEOUT_MAX_S: u16 = 60;
/// The most records a page may be asked for.
pub const PAGE_SIZE_MAX: u32 = 1000;

/// How a connection is defined: its kind and its settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionDef {
    /// The address every action's path is below
    /// (`https://api.example.org/v2`).
    pub base_url: String,
    #[serde(default)]
    pub auth: Auth,
    #[serde(default)]
    pub actions: Vec<ActionDef>,
    /// How long a request may take, in seconds (1 to [`TIMEOUT_MAX_S`]);
    /// [`TIMEOUT_DEFAULT_S`] if not set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_s: Option<u16>,
}

/// How the credentials go with a request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Auth {
    /// Nothing: the service is open, or the address carries what it needs.
    #[default]
    None,
    /// The secret as the value of a header of this name (`X-API-Key`).
    Header { name: String },
    /// `Authorization: Bearer <secret>`.
    Bearer,
    /// `Authorization: Basic` with this user and the secret as password.
    Basic { user: String },
    /// OAuth 2 client credentials (RFC 6749 §4.4): a token is asked for at
    /// `token_url` with this client and the secret as its password, and
    /// sent as `Authorization: Bearer`.
    #[serde(rename = "oauth2")]
    OAuth2 {
        token_url: String,
        client_id: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        scope: String,
    },
}

impl Auth {
    pub fn kind(&self) -> &'static str {
        match self {
            Auth::None => "none",
            Auth::Header { .. } => "header",
            Auth::Bearer => "bearer",
            Auth::Basic { .. } => "basic",
            Auth::OAuth2 { .. } => "oauth2",
        }
    }

    /// Whether requests need the secret.
    pub fn needs_secret(&self) -> bool {
        !matches!(self, Auth::None)
    }
}

/// The methods an action can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl Method {
    pub const ALL: [Method; 5] = [
        Method::Get,
        Method::Post,
        Method::Put,
        Method::Patch,
        Method::Delete,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
        }
    }

    pub fn parse(text: &str) -> Option<Method> {
        Method::ALL
            .into_iter()
            .find(|m| m.as_str().eq_ignore_ascii_case(text.trim()))
    }

    /// Whether the input goes as a JSON body rather than as the query.
    pub fn has_body(self) -> bool {
        matches!(self, Method::Post | Method::Put | Method::Patch)
    }
}

/// A named request of a connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionDef {
    /// How scripts and automations name it: an internal name.
    pub name: String,
    pub method: Method,
    /// Below the base address, starting with `/` (or empty: the base
    /// address itself); `{name}` takes a value of the input.
    #[serde(default)]
    pub path: String,
    /// For an action that reads a list: where its records are in the
    /// answer (`data.items`; empty: the answer is the list).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub records: Option<String>,
    /// How such an action goes on to the next page.
    #[serde(default, skip_serializing_if = "Paging::is_none")]
    pub paging: Paging,
}

/// How a list goes on to its next page. The parameters go in the query.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Paging {
    /// One page is all.
    #[default]
    None,
    /// Pages numbered from 1 in `param`; `size` records a page in
    /// `size_param`, if the service wants it said.
    Page {
        param: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size_param: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<u32>,
    },
    /// The number of records to skip in `param` and `limit` in
    /// `limit_param`.
    Offset {
        param: String,
        limit_param: String,
        limit: u32,
    },
    /// The answer has a token for the next page at the path `next`, sent
    /// back in `param`.
    Cursor { param: String, next: String },
    /// The header `Link` names the next page (`rel="next"`, RFC 8288).
    Link,
}

impl Paging {
    pub fn is_none(&self) -> bool {
        matches!(self, Paging::None)
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Paging::None => "none",
            Paging::Page { .. } => "page",
            Paging::Offset { .. } => "offset",
            Paging::Cursor { .. } => "cursor",
            Paging::Link => "link",
        }
    }
}

/// The parts of a path into a JSON value: `data.items`, `$.data.items`,
/// `results.0`; the empty path (or `$`) is the value itself. None if it is
/// not such a path.
fn path_parts(path: &str) -> Option<Vec<&str>> {
    let path = path.trim();
    let path = path.strip_prefix('$').unwrap_or(path);
    let path = path.strip_prefix('.').unwrap_or(path);
    if path.is_empty() {
        return Some(Vec::new());
    }
    if path.len() > 500 {
        return None;
    }
    let parts: Vec<&str> = path.split('.').collect();
    parts
        .iter()
        .all(|p| {
            !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        })
        .then_some(parts)
}

/// Whether text is a path into a JSON value ([`select`]).
pub fn path_ok(path: &str) -> bool {
    path_parts(path).is_some()
}

/// The part of `value` at `path` (a key of an object, or the index of a
/// list where the part is a number).
pub fn select<'v>(path: &str, value: &'v Value) -> Option<&'v Value> {
    let mut at = value;
    for part in path_parts(path)? {
        at = match at {
            Value::Object(o) => o.get(part)?,
            Value::Array(a) => a.get(part.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(at)
}

/// Whether text can be the name of a parameter of the query.
fn param_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'[' | b']'))
}

impl ActionDef {
    /// The names of the input the path takes, in order.
    pub fn placeholders(&self) -> Vec<&str> {
        placeholders(&self.path).unwrap_or_default()
    }
}

/// The `{name}` parts of a path; None if a brace is not closed or a name
/// is not an internal name.
fn placeholders(path: &str) -> Option<Vec<&str>> {
    let mut out = Vec::new();
    let mut rest = path;
    while let Some(open) = rest.find(['{', '}']) {
        if rest.as_bytes()[open] == b'}' {
            return None;
        }
        let after = &rest[open + 1..];
        let close = after.find('}')?;
        let name = &after[..close];
        if !is_internal_name(name) {
            return None;
        }
        out.push(name);
        rest = &after[close + 1..];
    }
    Some(out)
}

/// Headers that are not a credential's place: they belong to the
/// connection or the proxy.
const REFUSED_HEADERS: &[&str] = &[
    "host",
    "cookie",
    "connection",
    "content-length",
    "content-type",
    "transfer-encoding",
    "te",
    "trailer",
    "upgrade",
    "keep-alive",
    "expect",
    "forwarded",
];

fn header_name_ok(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    !name.is_empty()
        && name.len() <= 100
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && !REFUSED_HEADERS.contains(&lower.as_str())
        && !lower.starts_with("proxy-")
        && !lower.starts_with("sec-")
}

/// Whether text is an address a base can be: http or https with a host,
/// no user or password, no query and no fragment.
fn base_ok(url: &str) -> bool {
    let rest = match url.split_once("://") {
        Some(("http" | "https", rest)) => rest,
        _ => return false,
    };
    let host = rest.split('/').next().unwrap_or("");
    url.len() <= ADDRESS_MAX
        && !host.is_empty()
        && !host.contains('@')
        && !url.contains(['?', '#', ' ', '\t', '\n', '\r'])
}

impl ConnectionDef {
    /// The action of this name.
    pub fn action(&self, name: &str) -> Option<&ActionDef> {
        self.actions.iter().find(|a| a.name == name)
    }

    /// Whether the definition can be saved; the first problem otherwise.
    pub fn check(&self) -> Result<(), FieldError> {
        if !base_ok(&self.base_url) {
            return Err(FieldError::new("base_url", "connection.base_not_valid"));
        }
        match &self.auth {
            Auth::Header { name } if !header_name_ok(name) => {
                return Err(FieldError::new(
                    "auth_header",
                    "connection.header_not_valid",
                ));
            }
            Auth::Basic { user } if user.is_empty() || user.contains(':') || user.len() > 200 => {
                return Err(FieldError::new("auth_user", "connection.user_not_valid"));
            }
            Auth::OAuth2 {
                token_url,
                client_id,
                scope,
            } => {
                if !base_ok(token_url) {
                    return Err(FieldError::new(
                        "auth_token_url",
                        "connection.token_url_not_valid",
                    ));
                }
                if client_id.is_empty()
                    || client_id.len() > 200
                    || client_id.contains(char::is_control)
                {
                    return Err(FieldError::new(
                        "auth_client_id",
                        "connection.client_id_not_valid",
                    ));
                }
                if scope.len() > 500 || scope.contains(char::is_control) {
                    return Err(FieldError::new("auth_scope", "connection.scope_not_valid"));
                }
            }
            _ => {}
        }
        if self.timeout_s.is_some_and(|t| t == 0 || t > TIMEOUT_MAX_S) {
            return Err(FieldError::new("timeout", "connection.timeout_not_valid"));
        }
        if self.actions.len() > ACTIONS_MAX {
            return Err(FieldError::new("actions", "connection.too_many_actions"));
        }
        for (n, action) in self.actions.iter().enumerate() {
            if !is_internal_name(&action.name) {
                return Err(FieldError::new(
                    format!("a.{n}.name"),
                    "connection.action_name_not_valid",
                ));
            }
            if self.actions[..n].iter().any(|a| a.name == action.name) {
                return Err(FieldError::new(
                    format!("a.{n}.name"),
                    "connection.action_name_taken",
                ));
            }
            let path_ok = (action.path.is_empty() || action.path.starts_with('/'))
                && action.path.len() <= ADDRESS_MAX
                && !action
                    .path
                    .contains(['?', '#', ' ', '\t', '\n', '\r', '\\'])
                && !action.path.split('/').any(|part| part == "..")
                && placeholders(&action.path).is_some();
            if !path_ok {
                return Err(FieldError::new(
                    format!("a.{n}.path"),
                    "connection.path_not_valid",
                ));
            }
            action_reads_ok(n, action)?;
        }
        Ok(())
    }

    /// How long a request may take.
    pub fn timeout(&self) -> Duration {
        Duration::from_secs(u64::from(
            self.timeout_s
                .unwrap_or(TIMEOUT_DEFAULT_S)
                .clamp(1, TIMEOUT_MAX_S),
        ))
    }
}

/// Whether what an action says about reading a list fits together.
fn action_reads_ok(n: usize, action: &ActionDef) -> Result<(), FieldError> {
    if let Some(records) = &action.records
        && !path_ok(records)
    {
        return Err(FieldError::new(
            format!("a.{n}.records"),
            "connection.records_not_valid",
        ));
    }
    if action.records.is_none() && !action.paging.is_none() {
        return Err(FieldError::new(
            format!("a.{n}.records"),
            "connection.paging_needs_records",
        ));
    }
    if action.records.is_some() && action.method != Method::Get {
        return Err(FieldError::new(
            format!("a.{n}.method"),
            "connection.read_needs_get",
        ));
    }
    let size_ok = |size: u32| (1..=PAGE_SIZE_MAX).contains(&size);
    let fits = match &action.paging {
        Paging::None | Paging::Link => true,
        Paging::Page {
            param,
            size_param,
            size,
        } => {
            param_ok(param)
                && size_param.as_deref().is_none_or(param_ok)
                && size.is_none_or(size_ok)
                && size_param.is_some() == size.is_some()
        }
        Paging::Offset {
            param,
            limit_param,
            limit,
        } => param_ok(param) && param_ok(limit_param) && size_ok(*limit),
        Paging::Cursor { param, next } => {
            param_ok(param) && path_ok(next) && !next.trim().is_empty()
        }
    };
    if !fits {
        return Err(FieldError::new(
            format!("a.{n}.paging"),
            "connection.paging_not_valid",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def(base: &str, actions: Vec<ActionDef>) -> ConnectionDef {
        ConnectionDef {
            base_url: base.into(),
            auth: Auth::Bearer,
            actions,
            timeout_s: None,
        }
    }

    fn action(name: &str, path: &str) -> ActionDef {
        ActionDef {
            name: name.into(),
            method: Method::Get,
            path: path.into(),
            records: None,
            paging: Paging::None,
        }
    }

    #[test]
    fn a_definition_is_checked_before_it_is_saved() {
        let ok = def(
            "https://api.example.org/v2",
            vec![action("customer", "/customers/{id}"), action("all", "")],
        );
        assert_eq!(ok.check(), Ok(()));
        assert_eq!(ok.actions[0].placeholders(), vec!["id"]);
        let code = |d: ConnectionDef| d.check().unwrap_err().code;
        for base in [
            "ftp://example.org",
            "https://",
            "https://me:pw@example.org",
            "https://example.org/?a=1",
            "https://example.org/#x",
            "example.org",
        ] {
            assert_eq!(
                code(def(base, vec![])),
                "connection.base_not_valid",
                "{base}"
            );
        }
        for path in [
            "customers",
            "/a/{id",
            "/a/}",
            "/a/{Id}",
            "/../x",
            "/a?b=1",
            "/a b",
        ] {
            assert_eq!(
                code(def("https://x.org", vec![action("a", path)])),
                "connection.path_not_valid",
                "{path}"
            );
        }
        assert_eq!(
            code(def(
                "https://x.org",
                vec![action("a", ""), action("a", "/b")]
            )),
            "connection.action_name_taken"
        );
        assert_eq!(
            code(def("https://x.org", vec![action("Big", "")])),
            "connection.action_name_not_valid"
        );
        let mut header = def("https://x.org", vec![]);
        header.auth = Auth::Header {
            name: "Cookie".into(),
        };
        assert_eq!(code(header.clone()), "connection.header_not_valid");
        header.auth = Auth::Header {
            name: "X-API-Key".into(),
        };
        assert_eq!(header.check(), Ok(()));
        header.auth = Auth::Basic { user: "a:b".into() };
        assert_eq!(code(header), "connection.user_not_valid");
    }

    #[test]
    fn the_json_names_kind_method_and_path() {
        let d: ConnectionDef = serde_json::from_value(serde_json::json!({
            "base_url": "https://x.org",
            "auth": {"kind": "header", "name": "X-Key"},
            "actions": [{"name": "add", "method": "POST", "path": "/items"}]
        }))
        .unwrap();
        assert_eq!(d.actions[0].method, Method::Post);
        assert!(d.actions[0].method.has_body());
        assert_eq!(d.auth.kind(), "header");
        assert_eq!(Method::parse("patch"), Some(Method::Patch));
        assert!(
            serde_json::from_value::<ConnectionDef>(serde_json::json!({
                "base_url": "https://x.org", "other": 1
            }))
            .is_err()
        );
    }

    #[test]
    fn a_list_says_where_its_records_are_and_how_it_pages() {
        let body = serde_json::json!({"data": {"items": [{"id": 1}, {"id": 2}]}, "next": "c2"});
        assert_eq!(
            select("data.items.1.id", &body),
            Some(&serde_json::json!(2))
        );
        assert_eq!(select("$.next", &body), Some(&serde_json::json!("c2")));
        assert_eq!(select("", &body), Some(&body));
        assert_eq!(select("data.nothing", &body), None);
        assert!(!path_ok("data..items"));
        assert!(!path_ok("data[0]"));

        let code = |a: ActionDef| def("https://x.org", vec![a]).check().unwrap_err().code;
        let mut list = action("all", "/items");
        list.records = Some("data.items".into());
        list.paging = Paging::Page {
            param: "page".into(),
            size_param: Some("per_page".into()),
            size: Some(100),
        };
        assert_eq!(def("https://x.org", vec![list.clone()]).check(), Ok(()));
        let mut bad = list.clone();
        bad.records = Some("data items".into());
        assert_eq!(code(bad), "connection.records_not_valid");
        let mut bad = list.clone();
        bad.method = Method::Post;
        assert_eq!(code(bad), "connection.read_needs_get");
        let mut bad = list.clone();
        bad.records = None;
        assert_eq!(code(bad), "connection.paging_needs_records");
        for paging in [
            Paging::Page {
                param: "page".into(),
                size_param: None,
                size: Some(10),
            },
            Paging::Offset {
                param: "offset".into(),
                limit_param: "limit".into(),
                limit: 0,
            },
            Paging::Offset {
                param: "a b".into(),
                limit_param: "limit".into(),
                limit: 10,
            },
            Paging::Cursor {
                param: "after".into(),
                next: String::new(),
            },
        ] {
            let mut bad = list.clone();
            bad.paging = paging;
            assert_eq!(code(bad), "connection.paging_not_valid");
        }

        let mut d = def("https://x.org", vec![]);
        d.timeout_s = Some(61);
        assert_eq!(d.check().unwrap_err().code, "connection.timeout_not_valid");
        d.timeout_s = Some(30);
        assert_eq!(d.timeout(), Duration::from_secs(30));
        d.auth = Auth::OAuth2 {
            token_url: "https://login.x.org/token".into(),
            client_id: String::new(),
            scope: String::new(),
        };
        assert_eq!(
            d.check().unwrap_err().code,
            "connection.client_id_not_valid"
        );
        let json = serde_json::to_value(Auth::OAuth2 {
            token_url: "https://login.x.org/token".into(),
            client_id: "app".into(),
            scope: String::new(),
        })
        .unwrap();
        assert_eq!(
            json,
            serde_json::json!({"kind": "oauth2", "token_url": "https://login.x.org/token", "client_id": "app"})
        );
    }
}
