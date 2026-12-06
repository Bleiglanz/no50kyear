// SPDX-License-Identifier: MIT OR Apache-2.0

//! A synced table (plan 8.3, PROGRESS Q155): a table that takes its
//! records from a list a connection reads ([`crate::connection::ActionDef`]
//! with `records`), page by page, on a schedule or when asked.
//!
//! Each field is taken from a place in a remote record (a JSON Pointer,
//! `/customer/name`, as for inbound webhooks); one field is the key that
//! finds the record a remote one is about. A run goes the way of an import:
//! the same checks, the same automations. The fields a sync fills are read
//! only for everyone else while it only brings data in
//! ([`Direction::Import`]); a sync that sends ([`Direction::Export`],
//! [`Direction::Both`], plan 8.3b, PROGRESS Q156) keeps only its key so.
//!
//! Sending goes through two actions of the connection: one that makes a
//! remote record and answers with it (its key at the key's place), and one
//! that changes the record a key names. Their body is the remote record
//! built from the field values at the same places ([`SyncDef::remote`]).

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
    /// From the table to the other system; the table wins.
    Export,
    /// Both ways; who wins a conflict is [`Wins`].
    Both,
}

impl Direction {
    pub fn as_str(self) -> &'static str {
        match self {
            Direction::Import => "import",
            Direction::Export => "export",
            Direction::Both => "both",
        }
    }

    pub fn parse(name: &str) -> Option<Direction> {
        [Direction::Import, Direction::Export, Direction::Both]
            .into_iter()
            .find(|d| d.as_str() == name)
    }

    /// Whether a run reads the other system.
    pub fn pulls(self) -> bool {
        matches!(self, Direction::Import | Direction::Both)
    }

    /// Whether a run sends what changed in the table.
    pub fn pushes(self) -> bool {
        matches!(self, Direction::Export | Direction::Both)
    }
}

/// Who wins when a record changed on both sides since they last agreed
/// (the plan's "source wins", "target wins", "newest wins": the source is
/// the other system).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wins {
    /// The other system's values are taken.
    #[default]
    Remote,
    /// The table's values are sent.
    Table,
    /// The side changed last: the remote time at [`SyncDef::updated`]
    /// against the record's time of change.
    Newest,
}

impl Wins {
    pub fn as_str(self) -> &'static str {
        match self {
            Wins::Remote => "remote",
            Wins::Table => "table",
            Wins::Newest => "newest",
        }
    }

    pub fn parse(name: &str) -> Option<Wins> {
        [Wins::Remote, Wins::Table, Wins::Newest]
            .into_iter()
            .find(|w| w.as_str() == name)
    }

    fn is_remote(&self) -> bool {
        *self == Wins::Remote
    }
}

/// What a sync does about records that are gone on one side (release 1.2,
/// PROGRESS Q166 (6)).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Deletions {
    /// Nothing: a record stays on the other side.
    #[default]
    Keep,
    /// A record the other system no longer lists is deleted here — only
    /// after a run that read the whole list (not only what changed since),
    /// and never when the list was empty.
    Here,
    /// That, and a record deleted here is deleted there through the
    /// action [`SyncDef::delete`].
    Both,
}

impl Deletions {
    pub fn as_str(self) -> &'static str {
        match self {
            Deletions::Keep => "keep",
            Deletions::Here => "here",
            Deletions::Both => "both",
        }
    }

    pub fn parse(name: &str) -> Option<Deletions> {
        [Deletions::Keep, Deletions::Here, Deletions::Both]
            .into_iter()
            .find(|w| w.as_str() == name)
    }

    pub fn is_keep(&self) -> bool {
        *self == Deletions::Keep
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
    /// The action that makes a remote record (sending ways).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub create: Option<String>,
    /// The action that changes the remote record of a key (sending ways);
    /// a `{name}` in its path takes the value at `/name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<String>,
    /// Who wins a conflict (both ways).
    #[serde(default, skip_serializing_if = "Wins::is_remote")]
    pub wins: Wins,
    /// Where a remote record says when it was changed last (RFC 3339), for
    /// [`Wins::Newest`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated: Option<String>,
    /// What is done about a record gone on one side.
    #[serde(default, skip_serializing_if = "Deletions::is_keep")]
    pub deletions: Deletions,
    /// The action that deletes the remote record of a key
    /// ([`Deletions::Both`]); a `{name}` in its path as for `update`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete: Option<String>,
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

    /// The places of the fields in a remote record, the key first.
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.key.path.as_str()).chain(self.map.iter().map(|m| m.path.as_str()))
    }

    /// Whether nobody but the sync writes this field: every field it fills
    /// while it only brings data in, else its key, which the other system
    /// gives.
    pub fn holds(&self, field: &str) -> bool {
        match self.direction {
            Direction::Import => self.fills(field),
            Direction::Export | Direction::Both => self.key.field == field,
        }
    }

    /// The texts a remote record has at the sync's places, the key first:
    /// what a run compares with what it saw last.
    pub fn texts(&self, record: &Value) -> Vec<String> {
        self.paths().map(|p| text_at(record, p)).collect()
    }

    /// A remote record of field values (in the order of [`Self::fields`],
    /// null for none), each at its place. A place inside a list, or under a
    /// value that is not an object, is left out.
    pub fn remote(&self, values: &[Value]) -> Value {
        let mut record = Value::Object(Map::new());
        for (path, value) in self.paths().zip(values) {
            if !path.is_empty() {
                put_at(&mut record, path, value.clone());
            }
        }
        record
    }

    /// A remote record that has only the key, at its place: what the
    /// action that deletes is called with.
    pub fn key_only(&self, key: &str) -> Value {
        let mut record = Value::Object(Map::new());
        put_at(&mut record, &self.key.path, Value::String(key.to_string()));
        record
    }

    /// Whether each `{name}` in an action's path is the key, the only
    /// value the action that deletes is called with.
    pub fn key_placeholders_ok(&self, path: &str) -> bool {
        placeholders(path)
            .all(|name| format!("/{}", name.replace('~', "~0").replace('/', "~1")) == self.key.path)
    }

    /// Whether each `{name}` in an action's path is a value the sync
    /// sends: the one at the place `/name`.
    pub fn placeholders_ok(&self, path: &str) -> bool {
        placeholders(path).all(|name| {
            let place = format!("/{}", name.replace('~', "~0").replace('/', "~1"));
            self.paths().any(|p| p == place)
        })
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
        if self.direction.pushes() {
            if self.create.as_deref().is_none_or(str::is_empty) {
                return Err(FieldError::new("create", "sync.create_missing"));
            }
            if self.update.as_deref().is_none_or(str::is_empty) {
                return Err(FieldError::new("update", "sync.update_missing"));
            }
        }
        if let Some(updated) = &self.updated
            && (!pointer_ok(updated) || updated.is_empty())
        {
            return Err(FieldError::new("updated", "sync.path_not_valid"));
        }
        if self.direction == Direction::Both && self.wins == Wins::Newest && self.updated.is_none()
        {
            return Err(FieldError::new("updated", "sync.updated_missing"));
        }
        match self.deletions {
            Deletions::Keep => {}
            Deletions::Here if self.direction.pulls() => {}
            Deletions::Both
                if self.direction == Direction::Both
                    && self.delete.as_deref().is_some_and(|d| !d.is_empty()) => {}
            Deletions::Both if self.direction == Direction::Both => {
                return Err(FieldError::new("delete", "sync.delete_missing"));
            }
            _ => return Err(FieldError::new("deletions", "sync.deletions_not_valid")),
        }
        Ok(())
    }
}

/// The names of the `{name}` placeholders of an action's path.
fn placeholders(path: &str) -> impl Iterator<Item = &str> {
    path.split('{')
        .skip(1)
        .filter_map(|part| part.split_once('}').map(|(name, _)| name))
}

/// Puts `value` at the JSON Pointer `path` of `record`, making the objects
/// on the way.
fn put_at(record: &mut Value, path: &str, value: Value) {
    let parts: Vec<String> = path
        .split('/')
        .skip(1)
        .map(|p| p.replace("~1", "/").replace("~0", "~"))
        .collect();
    let mut at = record;
    for (n, part) in parts.iter().enumerate() {
        let Value::Object(object) = at else {
            return;
        };
        if n + 1 == parts.len() {
            object.insert(part.clone(), value);
            return;
        }
        at = object
            .entry(part.clone())
            .or_insert_with(|| Value::Object(Map::new()));
    }
}

/// A remote time of change, if `text` is one.
pub fn instant_of(text: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(text.trim())
        .ok()
        .map(|t| t.with_timezone(&chrono::Utc))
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
        assert_eq!(d.texts(&record), vec!["B-1", "", "2.5"]);
    }

    #[test]
    fn a_sync_that_sends_needs_its_actions_and_builds_remote_records() {
        let mut d = def();
        d.direction = Direction::Both;
        assert_eq!(d.check().unwrap_err().code, "sync.create_missing");
        d.create = Some("add".into());
        assert_eq!(d.check().unwrap_err().code, "sync.update_missing");
        d.update = Some("put".into());
        assert_eq!(d.check(), Ok(()));
        d.wins = Wins::Newest;
        assert_eq!(d.check().unwrap_err().code, "sync.updated_missing");
        d.updated = Some("/changed".into());
        assert_eq!(d.check(), Ok(()));
        // Only the key is the sync's alone when it sends.
        assert!(d.holds("sku") && !d.holds("name"));
        d.direction = Direction::Import;
        assert!(d.holds("name"));

        let built = d.remote(&[json!("B-1"), json!("Bolt"), json!(2.5)]);
        assert_eq!(
            built,
            json!({"sku": "B-1", "name": "Bolt", "price": {"amount": 2.5}})
        );
        assert_eq!(d.texts(&built), vec!["B-1", "Bolt", "2.5"]);
        assert!(d.placeholders_ok("/items/{sku}") && !d.placeholders_ok("/items/{id}"));
        assert!(d.placeholders_ok("/items"));
        assert_eq!(
            instant_of("2026-12-03T10:00:00+01:00")
                .unwrap()
                .to_rfc3339(),
            "2026-12-03T09:00:00+00:00"
        );
        // The definition reads back as written.
        let back: SyncDef = serde_json::from_value(serde_json::to_value(&d).unwrap()).unwrap();
        assert_eq!(back, d);
    }
}
