// SPDX-License-Identifier: MIT OR Apache-2.0

//! Versioned JSON documents stored in the catalog (ADR 6 §9).
//!
//! Every document is an object with an integer `"v"`. Reading accepts the
//! current version and upgrades older ones in memory; writing always produces
//! the current version. Unknown keys are ignored on read and refused on write.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocumentError {
    NotAnObject {
        kind: &'static str,
    },
    NoVersion {
        kind: &'static str,
    },
    /// Written by a newer release than this one.
    TooNew {
        kind: &'static str,
        found: u64,
        known: u32,
    },
    Invalid {
        kind: &'static str,
        reason: String,
    },
    UnknownKey {
        kind: &'static str,
        key: String,
    },
}

impl fmt::Display for DocumentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DocumentError::NotAnObject { kind } => write!(f, "{kind}: not a JSON object"),
            DocumentError::NoVersion { kind } => write!(f, "{kind}: no integer \"v\""),
            DocumentError::TooNew { kind, found, known } => {
                write!(
                    f,
                    "{kind}: version {found} is newer than this release understands ({known})"
                )
            }
            DocumentError::Invalid { kind, reason } => write!(f, "{kind}: {reason}"),
            DocumentError::UnknownKey { kind, key } => write!(f, "{kind}: unknown key \"{key}\""),
        }
    }
}

impl std::error::Error for DocumentError {}

/// A kind of stored document with its own version counter.
pub trait Document: Serialize + DeserializeOwned {
    /// Name used in messages, for example `field settings`.
    const KIND: &'static str;
    /// The version this release writes.
    const VERSION: u32;
    /// Keys of the current version, without `v`. Used to refuse unknown keys on write.
    const KEYS: &'static [&'static str];

    /// Rewrites a document of version `from` (older than `VERSION`) to `from + 1`.
    /// Kinds that only ever had one version keep the default.
    fn upgrade(from: u32, _body: &mut Map<String, Value>) -> Result<(), String> {
        Err(format!("no upgrade from version {from}"))
    }
}

fn version(kind: &'static str, map: &Map<String, Value>) -> Result<u64, DocumentError> {
    map.get("v")
        .and_then(Value::as_u64)
        .filter(|v| *v >= 1)
        .ok_or(DocumentError::NoVersion { kind })
}

/// Reads a stored document, upgrading an older version in memory.
pub fn decode<T: Document>(value: &Value) -> Result<T, DocumentError> {
    let kind = T::KIND;
    let mut map = value
        .as_object()
        .cloned()
        .ok_or(DocumentError::NotAnObject { kind })?;
    let found = version(kind, &map)?;
    if found > u64::from(T::VERSION) {
        return Err(DocumentError::TooNew {
            kind,
            found,
            known: T::VERSION,
        });
    }
    for from in found as u32..T::VERSION {
        T::upgrade(from, &mut map).map_err(|reason| DocumentError::Invalid { kind, reason })?;
    }
    map.remove("v");
    serde_json::from_value(Value::Object(map)).map_err(|e| DocumentError::Invalid {
        kind,
        reason: e.to_string(),
    })
}

/// Produces the stored form: the current version, `v` included.
pub fn encode<T: Document>(doc: &T) -> Value {
    let mut map = match serde_json::to_value(doc) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    };
    map.insert("v".into(), Value::from(T::VERSION));
    Value::Object(map)
}

/// Checks a document that came from outside (a form, the API) before it is stored:
/// current version, no unknown keys, and the content must parse.
pub fn validate_for_write<T: Document>(value: &Value) -> Result<T, DocumentError> {
    let kind = T::KIND;
    let map = value
        .as_object()
        .ok_or(DocumentError::NotAnObject { kind })?;
    let found = version(kind, map)?;
    if found != u64::from(T::VERSION) {
        return Err(DocumentError::Invalid {
            kind,
            reason: format!(
                "version {found} cannot be written; the current version is {}",
                T::VERSION
            ),
        });
    }
    if let Some(key) = map
        .keys()
        .find(|k| *k != "v" && !T::KEYS.contains(&k.as_str()))
    {
        return Err(DocumentError::UnknownKey {
            kind,
            key: key.clone(),
        });
    }
    decode(value)
}

/// A document whose content is defined by a later package (view and form
/// definitions): only the envelope is checked, the body is kept as it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Opaque {
    pub v: u32,
    pub body: Map<String, Value>,
}

impl Opaque {
    pub fn read(kind: &'static str, value: &Value) -> Result<Opaque, DocumentError> {
        let mut body = value
            .as_object()
            .cloned()
            .ok_or(DocumentError::NotAnObject { kind })?;
        let v = version(kind, &body)?;
        body.remove("v");
        Ok(Opaque {
            v: u32::try_from(v).map_err(|_| DocumentError::NoVersion { kind })?,
            body,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use serde_json::json;

    /// A kind with a history: v1 had `colour`, v2 renamed it to `color` and added `width`.
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Sample {
        color: String,
        #[serde(default)]
        width: u32,
    }

    impl Document for Sample {
        const KIND: &'static str = "sample";
        const VERSION: u32 = 2;
        const KEYS: &'static [&'static str] = &["color", "width"];
        fn upgrade(from: u32, body: &mut Map<String, Value>) -> Result<(), String> {
            match from {
                1 => {
                    let old = body.remove("colour").ok_or("v1 without colour")?;
                    body.insert("color".into(), old);
                    Ok(())
                }
                other => Err(format!("no upgrade from version {other}")),
            }
        }
    }

    #[test]
    fn the_current_version_is_read() {
        let doc: Sample = decode(&json!({"v": 2, "color": "red", "width": 3})).unwrap();
        assert_eq!(
            doc,
            Sample {
                color: "red".into(),
                width: 3
            }
        );
    }

    #[test]
    fn an_older_version_is_upgraded_in_memory() {
        let doc: Sample = decode(&json!({"v": 1, "colour": "red"})).unwrap();
        assert_eq!(
            doc,
            Sample {
                color: "red".into(),
                width: 0
            }
        );
    }

    #[test]
    fn a_newer_version_is_refused_with_both_numbers() {
        let err = decode::<Sample>(&json!({"v": 3, "color": "red"})).unwrap_err();
        assert_eq!(
            err,
            DocumentError::TooNew {
                kind: "sample",
                found: 3,
                known: 2
            }
        );
        assert_eq!(
            err.to_string(),
            "sample: version 3 is newer than this release understands (2)"
        );
    }

    #[test]
    fn unknown_keys_are_ignored_on_read() {
        let doc: Sample = decode(&json!({"v": 2, "color": "red", "added_later": true})).unwrap();
        assert_eq!(doc.color, "red");
    }

    #[test]
    fn documents_without_a_usable_version_are_refused() {
        for bad in [
            json!({}),
            json!({"v": "1"}),
            json!({"v": 0}),
            json!({"v": 1.5}),
            json!({"v": -1}),
        ] {
            assert_eq!(
                decode::<Sample>(&bad).unwrap_err(),
                DocumentError::NoVersion { kind: "sample" },
                "{bad}"
            );
        }
        assert_eq!(
            decode::<Sample>(&json!([1])).unwrap_err(),
            DocumentError::NotAnObject { kind: "sample" }
        );
    }

    #[test]
    fn a_broken_body_names_the_kind() {
        let err = decode::<Sample>(&json!({"v": 2, "color": 5})).unwrap_err();
        assert!(
            matches!(&err, DocumentError::Invalid { kind: "sample", .. }),
            "{err}"
        );
        assert!(
            decode::<Sample>(&json!({"v": 1}))
                .unwrap_err()
                .to_string()
                .contains("v1 without colour")
        );
    }

    #[test]
    fn writing_produces_the_current_version() {
        let stored = encode(&Sample {
            color: "red".into(),
            width: 3,
        });
        assert_eq!(stored, json!({"v": 2, "color": "red", "width": 3}));
        assert_eq!(decode::<Sample>(&stored).unwrap().width, 3);
    }

    #[test]
    fn input_for_writing_must_be_current_and_have_no_unknown_keys() {
        assert!(validate_for_write::<Sample>(&json!({"v": 2, "color": "red"})).is_ok());
        assert_eq!(
            validate_for_write::<Sample>(&json!({"v": 2, "color": "red", "colour": "x"}))
                .unwrap_err(),
            DocumentError::UnknownKey {
                kind: "sample",
                key: "colour".into()
            }
        );
        let old = validate_for_write::<Sample>(&json!({"v": 1, "colour": "red"})).unwrap_err();
        assert!(
            old.to_string().contains("version 1 cannot be written"),
            "{old}"
        );
    }

    #[test]
    fn an_opaque_document_keeps_its_body() {
        let doc = Opaque::read("view definition", &json!({"v": 4, "columns": ["a"]})).unwrap();
        assert_eq!(doc.v, 4);
        assert_eq!(Value::Object(doc.body), json!({"columns": ["a"]}));
        assert!(Opaque::read("view definition", &json!({"columns": []})).is_err());
    }
}
