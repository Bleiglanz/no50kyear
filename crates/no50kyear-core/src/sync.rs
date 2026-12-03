// SPDX-License-Identifier: MIT OR Apache-2.0

//! A synced table (plan 8.3, PROGRESS Q155): a table that takes its
//! records from a list a connection reads ([`crate::connection::ActionDef`]
//! with `records`), page by page, on a schedule or when asked.
//!
//! Each field is taken from a place in a remote record (a JSON Pointer,
//! `/customer/name`, as for inbound webhooks); one field is the key that
//! finds the record a remote one is about. A run goes the way of an import:
//! the same checks, the same automations. The fields a sync fills are read
//! only for everyone else while it brings data in ([`Direction::Import`]).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::FieldError;

/// The most fields a sync fills.
pub const MAP_MAX: usize = 200;

/// Which way the records go.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// From the other system into the table; the other system wins.
    #[default]
    Import,
}

impl Direction {
    pub fn as_str(self) -> &'static str {
        match self {
            Direction::Import => "import",
        }
    }
}

/// A field and the place in a remote record its value comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mapped {
    /// The internal name of the field.
    pub field: String,
    /// A JSON Pointer into the remote record (`/name`, `/price/amount`).
    pub path: String,
}

/// When a sync runs by itself: a cron expression in a time zone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    pub cron: String,
    #[serde(default = "utc")]
    pub time_zone: String,
}

fn utc() -> String {
    "UTC".into()
}

/// What a sync does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SyncDef {
    /// The connection (internal name) and its action that reads a list.
    pub connection: String,
    pub action: String,
    /// What the action is always called with.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub input: Map<String, Value>,
    /// A parameter that gets the start of the last run that went well
    /// (RFC 3339), so a service that can gives only what changed since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    /// The field that finds the record (a unique text or number field) and
    /// where its value is in a remote record.
    pub key: Mapped,
    /// The other fields.
    #[serde(default)]
    pub map: Vec<Mapped>,
    #[serde(default)]
    pub direction: Direction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<Schedule>,
}

/// Whether text is a JSON Pointer (RFC 6901): empty, or `/` and parts.
pub fn pointer_ok(path: &str) -> bool {
    path.len() <= 500
        && (path.is_empty() || path.starts_with('/'))
        && !path.contains(char::is_control)
        && {
            // `~` only as `~0` or `~1`.
            let bytes = path.as_bytes();
            bytes
                .iter()
                .enumerate()
                .all(|(i, b)| *b != b'~' || matches!(bytes.get(i + 1), Some(b'0' | b'1')))
        }
}

/// Whether text can name a parameter of the query.
fn param_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'[' | b']'))
}

impl SyncDef {
    /// The fields the sync fills, the key first.
    pub fn fields(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.key.field.as_str()).chain(self.map.iter().map(|m| m.field.as_str()))
    }

    /// Whether the sync fills this field.
    pub fn fills(&self, field: &str) -> bool {
        self.fields().any(|f| f == field)
    }

    /// The first problem of the definition as such; whether the names
    /// exist is for the caller, who has the catalog.
    pub fn check(&self) -> Result<(), FieldError> {
        if self.key.field.is_empty() {
            return Err(FieldError::new("key", "sync.key_missing"));
        }
        if !pointer_ok(&self.key.path) || self.key.path.is_empty() {
            return Err(FieldError::new("key_path", "sync.path_not_valid"));
        }
        if self.map.len() > MAP_MAX {
            return Err(FieldError::new("map", "sync.path_not_valid"));
        }
        for (n, m) in self.map.iter().enumerate() {
            if !pointer_ok(&m.path) {
                return Err(FieldError::new(
                    format!("map.{}", m.field),
                    "sync.path_not_valid",
                ));
            }
            if self.fields().take(n + 1).any(|f| f == m.field) {
                return Err(FieldError::new(
                    format!("map.{}", m.field),
                    "sync.field_twice",
                ));
            }
        }
        if self.since.as_deref().is_some_and(|p| !param_ok(p)) {
            return Err(FieldError::new("since", "sync.since_not_valid"));
        }
        if self
            .input
            .values()
            .any(|v| matches!(v, Value::Object(_) | Value::Array(_)))
        {
            return Err(FieldError::new("input", "sync.input_not_valid"));
        }
        Ok(())
    }
}

/// The value at `path` of a remote record as the text an import reads:
/// a string as it is, a number or truth value as JSON, nothing as empty.
pub fn text_at(record: &Value, path: &str) -> String {
    match record.pointer(path) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn def() -> SyncDef {
        serde_json::from_value(json!({
            "connection": "erp", "action": "items",
            "key": {"field": "sku", "path": "/sku"},
            "map": [{"field": "name", "path": "/name"}, {"field": "price", "path": "/price/amount"}]
        }))
        .unwrap()
    }

    #[test]
    fn a_definition_names_its_places_by_json_pointer() {
        let d = def();
        assert_eq!(d.check(), Ok(()));
        assert_eq!(d.direction, Direction::Import);
        assert_eq!(d.fields().collect::<Vec<_>>(), vec!["sku", "name", "price"]);
        assert!(d.fills("price") && !d.fills("notes"));
        let code = |d: SyncDef| d.check().unwrap_err().code;
        let mut bad = def();
        bad.map[0].path = "name".into();
        assert_eq!(code(bad), "sync.path_not_valid");
        let mut bad = def();
        bad.map[1].field = "sku".into();
        assert_eq!(code(bad), "sync.field_twice");
        let mut bad = def();
        bad.key.path = String::new();
        assert_eq!(code(bad), "sync.path_not_valid");
        let mut bad = def();
        bad.since = Some("a b".into());
        assert_eq!(code(bad), "sync.since_not_valid");
        let mut bad = def();
        bad.input.insert("x".into(), json!([1]));
        assert_eq!(code(bad), "sync.input_not_valid");
        assert!(pointer_ok("/a~1b/~0c/0") && !pointer_ok("/a~b"));

        let record = json!({"sku": "B-1", "price": {"amount": 2.5}, "stock": 0, "gone": null});
        assert_eq!(text_at(&record, "/sku"), "B-1");
        assert_eq!(text_at(&record, "/price/amount"), "2.5");
        assert_eq!(text_at(&record, "/stock"), "0");
        assert_eq!(text_at(&record, "/gone"), "");
        assert_eq!(text_at(&record, "/nothing"), "");
    }
}
