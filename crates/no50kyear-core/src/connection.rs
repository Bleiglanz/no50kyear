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

use serde::{Deserialize, Serialize};

use crate::catalog::is_internal_name;
use crate::error::FieldError;

/// The most actions a connection has.
pub const ACTIONS_MAX: usize = 50;
/// The longest address or path.
const ADDRESS_MAX: usize = 2000;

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
}

impl Auth {
    pub fn kind(&self) -> &'static str {
        match self {
            Auth::None => "none",
            Auth::Header { .. } => "header",
            Auth::Bearer => "bearer",
            Auth::Basic { .. } => "basic",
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
            _ => {}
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
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def(base: &str, actions: Vec<ActionDef>) -> ConnectionDef {
        ConnectionDef {
            base_url: base.into(),
            auth: Auth::Bearer,
            actions,
        }
    }

    fn action(name: &str, path: &str) -> ActionDef {
        ActionDef {
            name: name.into(),
            method: Method::Get,
            path: path.into(),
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
}
