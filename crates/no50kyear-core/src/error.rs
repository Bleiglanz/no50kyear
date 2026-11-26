// SPDX-License-Identifier: MIT OR Apache-2.0

//! The one error type services return (ADR 9). HTML, fragments and REST each
//! render it in their own form; the code is the stable part.

use std::fmt;
use std::sync::Arc;

/// Decides the HTTP status. Nothing else about an error depends on HTTP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// Unreadable parameter or body.
    BadRequest,
    /// Not logged in.
    Unauthenticated,
    /// The object is visible, the action is not allowed.
    Forbidden,
    /// Does not exist, or the session may not see it.
    NotFound,
    /// Stale `rev`; the answer carries the current state.
    Conflict,
    /// Upload or batch over the limit.
    TooLarge,
    /// Validation failed; nothing was saved.
    NotValid,
    TooManyRequests,
    /// Lock timeout during a structure change; try again.
    Busy,
    /// A defect or an outage. Logged; the user sees a generic text.
    Internal,
}

impl ErrorKind {
    pub fn status(self) -> u16 {
        match self {
            ErrorKind::BadRequest => 400,
            ErrorKind::Unauthenticated => 401,
            ErrorKind::Forbidden => 403,
            ErrorKind::NotFound => 404,
            ErrorKind::Conflict => 409,
            ErrorKind::TooLarge => 413,
            ErrorKind::NotValid => 422,
            ErrorKind::TooManyRequests => 429,
            ErrorKind::Busy => 503,
            ErrorKind::Internal => 500,
        }
    }
}

/// Named values for the placeholders of a message.
pub type Params = Vec<(&'static str, String)>;

/// One field of one record that was not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldError {
    /// Set in batches: the record the field belongs to.
    pub record: Option<i64>,
    /// Internal name of the field.
    pub field: String,
    pub code: &'static str,
    pub params: Params,
}

impl FieldError {
    pub fn new(field: impl Into<String>, code: &'static str) -> Self {
        debug_assert!(is_code(code), "bad error code {code:?}");
        FieldError {
            record: None,
            field: field.into(),
            code,
            params: Vec::new(),
        }
    }

    /// A field error from a refusal of `no50kyear_core::value` (whose codes are
    /// written there, with `refusal("…")`).
    pub fn refused(field: impl Into<String>, code: crate::value::Refusal) -> Self {
        FieldError {
            record: None,
            field: field.into(),
            code,
            params: Vec::new(),
        }
    }

    pub fn record(mut self, id: i64) -> Self {
        self.record = Some(id);
        self
    }

    pub fn param(mut self, name: &'static str, value: impl ToString) -> Self {
        self.params.push((name, value.to_string()));
        self
    }

    /// Key in the message catalogue (ADR 8).
    pub fn message_key(&self) -> String {
        format!("error.{}", self.code)
    }
}

#[derive(Debug, Clone)]
pub struct Error {
    pub kind: ErrorKind,
    /// Stable identifier such as `record.conflict`. Once released, a code keeps its meaning.
    pub code: &'static str,
    pub params: Params,
    pub fields: Vec<FieldError>,
    /// What went wrong inside, for the log only. Never shown to the user.
    source: Option<Arc<dyn std::error::Error + Send + Sync>>,
}

impl Error {
    pub fn new(kind: ErrorKind, code: &'static str) -> Self {
        debug_assert!(is_code(code), "bad error code {code:?}");
        Error {
            kind,
            code,
            params: Vec::new(),
            fields: Vec::new(),
            source: None,
        }
    }

    /// An error from a refusal whose code is written elsewhere with
    /// `refusal("…")` (`no50kyear_core::value`).
    pub fn refused(kind: ErrorKind, code: crate::value::Refusal) -> Self {
        Error {
            kind,
            code,
            params: Vec::new(),
            fields: Vec::new(),
            source: None,
        }
    }

    /// A defect or outage; the cause goes to the log, not to the user.
    pub fn internal(source: impl std::error::Error + Send + Sync + 'static) -> Self {
        Error {
            source: Some(Arc::new(source)),
            ..Error::new(ErrorKind::Internal, "internal")
        }
    }

    /// A validation failure made of field errors.
    pub fn not_valid(fields: Vec<FieldError>) -> Self {
        Error {
            fields,
            ..Error::new(ErrorKind::NotValid, "record.not_valid")
        }
    }

    pub fn param(mut self, name: &'static str, value: impl ToString) -> Self {
        self.params.push((name, value.to_string()));
        self
    }

    pub fn field(mut self, field: FieldError) -> Self {
        self.fields.push(field);
        self
    }

    pub fn status(&self) -> u16 {
        self.kind.status()
    }

    /// Key in the message catalogue (ADR 8).
    pub fn message_key(&self) -> String {
        format!("error.{}", self.code)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.code)?;
        for (name, value) in &self.params {
            write!(f, " {name}={value}")?;
        }
        if !self.fields.is_empty() {
            let names: Vec<&str> = self.fields.iter().map(|x| x.field.as_str()).collect();
            write!(f, " fields={}", names.join(","))?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_deref()
            .map(|e| e as &(dyn std::error::Error + 'static))
    }
}

/// Codes are dotted lower-case words: `record.conflict`, `field.not_a_number`.
pub fn is_code(code: &str) -> bool {
    !code.is_empty()
        && code.split('.').all(|part| {
            part.starts_with(|c: char| c.is_ascii_lowercase())
                && part
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error as _;

    #[test]
    fn every_kind_has_the_status_of_adr_9() {
        use ErrorKind::*;
        let table = [
            (BadRequest, 400),
            (Unauthenticated, 401),
            (Forbidden, 403),
            (NotFound, 404),
            (Conflict, 409),
            (TooLarge, 413),
            (NotValid, 422),
            (TooManyRequests, 429),
            (Busy, 503),
            (Internal, 500),
        ];
        for (kind, status) in table {
            assert_eq!(kind.status(), status);
        }
    }

    #[test]
    fn codes_are_dotted_lower_case() {
        for ok in [
            "internal",
            "record.conflict",
            "field.not_a_number",
            "auth.totp2.required",
        ] {
            assert!(is_code(ok), "{ok}");
        }
        for bad in [
            "",
            "Record.conflict",
            "record..conflict",
            "record.",
            "record conflict",
            "1record",
            "record.-x",
        ] {
            assert!(!is_code(bad), "{bad}");
        }
    }

    #[test]
    fn validation_error_carries_fields_and_parameters() {
        let e = Error::not_valid(vec![
            FieldError::new("stock", "field.not_a_number")
                .param("input", "teuer")
                .record(7),
            FieldError::new("name", "field.required"),
        ])
        .param("invalid", 2)
        .param("total", 5);
        assert_eq!(e.status(), 422);
        assert_eq!(e.message_key(), "error.record.not_valid");
        assert_eq!(e.fields[0].message_key(), "error.field.not_a_number");
        assert_eq!(e.fields[0].record, Some(7));
        assert_eq!(
            e.to_string(),
            "record.not_valid invalid=2 total=5 fields=stock,name"
        );
    }

    #[test]
    fn internal_error_keeps_its_cause_out_of_the_text() {
        let cause = std::io::Error::other("connection reset by peer at 10.0.0.5");
        let e = Error::internal(cause);
        assert_eq!(e.status(), 500);
        assert_eq!(e.to_string(), "internal");
        assert!(e.source().unwrap().to_string().contains("connection reset"));
    }
}
