// SPDX-License-Identifier: MIT OR Apache-2.0

//! The value of one field of one record, typed.
//!
//! A value has three outside forms: the canonical JSON of ADR 3 (REST,
//! defaults, history), the text a person types and reads in their language
//! and time zone (grid, form, import), and the column in the database, which
//! `no50kyear-query` writes and reads.

use crate::catalog::FieldType;
use crate::format;
use crate::i18n::Locale;
use chrono::{DateTime, NaiveDate, NaiveTime, SecondsFormat, Utc};
use chrono_tz::Tz;
use serde_json::Value as Json;
use uuid::Uuid;

/// Longest text of a one-line text field, in characters.
pub const TEXT_MAX: usize = 10_000;
/// Longest long text, in characters.
pub const MULTILINE_MAX: usize = 1_000_000;
/// Most digits a number can have, before and after the point together.
pub const NUMBER_DIGITS_MAX: usize = 60;
/// Longest e-mail address, in bytes (RFC 5321).
pub const EMAIL_MAX: usize = 254;
/// Longest phone number, in characters.
pub const PHONE_MAX: usize = 40;
/// Longest web address, in bytes.
pub const URL_MAX: usize = 2000;
/// Most options a multiple-choice value can hold.
pub const CHOICES_MAX: usize = 200;
/// Most files one field of one record holds.
pub const FILES_MAX: usize = 50;
/// Longest address of a location, in characters.
pub const ADDRESS_MAX: usize = 1_000;

/// Ids of documents as the value of a field for several files: none twice,
/// in their order; none at all is no value.
pub fn files(ids: Vec<i64>) -> Result<Value, Refusal> {
    let mut kept: Vec<i64> = Vec::new();
    for id in ids {
        if id <= 0 {
            return Err(refusal("field.file_missing"));
        }
        if !kept.contains(&id) {
            kept.push(id);
        }
    }
    if kept.len() > FILES_MAX {
        return Err(refusal("field.too_many_files"));
    }
    Ok(if kept.is_empty() {
        Value::Null
    } else {
        Value::Files(kept)
    })
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// No value. Empty text is no value too.
    Null,
    Text(String),
    /// An exact decimal as a canonical string: `-1234.50` (ADR 3).
    Number(String),
    Bool(bool),
    Date(NaiveDate),
    Time(NaiveTime),
    Instant(DateTime<Utc>),
    /// The id of one option of a choice field.
    Choice(i32),
    /// The ids of the chosen options of a multiple-choice field: at least
    /// one, ascending, none twice. An empty set is no value (ADR 3 §3).
    Choices(Vec<i32>),
    /// A user of the instance.
    User(Uuid),
    /// The id of the record a link field points at.
    Link(i64),
    /// The id of the document (`meta.document`) a file field holds.
    File(i64),
    /// The ids of the documents of a field for several files: at least
    /// one, none twice, in the order they were put there. None at all is
    /// no value.
    Files(Vec<i64>),
    /// A location: an address, a point, or both. Neither is no value.
    Location(Place),
    /// An appointment: from its start up to (not including) its end, which
    /// is later than the start.
    Span(DateTime<Utc>, DateTime<Utc>),
    /// The ids of the records chosen in a choice of several from a table:
    /// at least one, ascending, none twice. A single one is a `Link`.
    Records(Vec<i64>),
    /// A duration in whole seconds, possibly negative, at most
    /// `format::DURATION_MAX` either way.
    Duration(i64),
}

/// A point on the earth: latitude and longitude in degrees (WGS 84),
/// latitude from -90 to 90, longitude from -180 to 180.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub lat: f64,
    pub lon: f64,
}

/// The value of a location field (plan 3.5): one line of address, a point,
/// or both. The column has the same three parts (`meta.location`).
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub address: Option<String>,
    pub point: Option<Point>,
}

impl Point {
    /// Whether both coordinates are numbers within their ranges.
    pub fn is_valid(&self) -> bool {
        self.lat.is_finite()
            && self.lon.is_finite()
            && (-90.0..=90.0).contains(&self.lat)
            && (-180.0..=180.0).contains(&self.lon)
    }

    /// `48.137154, 11.576124`: with a point, whatever the language — the
    /// way maps and devices write coordinates.
    pub fn to_text(&self) -> String {
        format!("{}, {}", self.lat, self.lon)
    }
}

/// One coordinate as a person types it: `48.137154`, or with a comma in
/// place of the point (`48,137154`). None if it is not a number.
pub fn coordinate(text: &str) -> Option<f64> {
    let text = text.trim();
    let text = if text.contains('.') {
        text.to_string()
    } else {
        text.replacen(',', ".", 1)
    };
    // Only digits, one sign in front, one point: no `inf`, `NaN` or `1e3`.
    let digits = text.strip_prefix(['-', '+']).unwrap_or(&text);
    if digits.is_empty()
        || !digits.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || digits.bytes().filter(|b| *b == b'.').count() > 1
    {
        return None;
    }
    text.parse::<f64>().ok().filter(|n| n.is_finite())
}

/// `lat, lon` as one text; None if it is not that.
fn point_of(text: &str) -> Option<Point> {
    let (lat, lon) = text.split_once(',')?;
    let point = Point {
        lat: coordinate(lat)?,
        lon: coordinate(lon)?,
    };
    // A comma in a coordinate would make three parts; the split took the first.
    (!lon.contains(',')).then_some(point)
}

fn checked_address(text: &str) -> Result<Option<String>, Refusal> {
    if text.contains('\0') {
        return Err(refusal("field.not_valid_text"));
    }
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() > ADDRESS_MAX {
        return Err(refusal("field.too_long"));
    }
    Ok((!text.is_empty()).then_some(text))
}

/// A location from its parts as the record form sends them: the address,
/// and the two coordinates as typed. Both coordinates or none.
pub fn location(address: &str, lat: &str, lon: &str) -> Result<Value, Refusal> {
    let address = checked_address(address)?;
    let point = match (lat.trim().is_empty(), lon.trim().is_empty()) {
        (true, true) => None,
        (false, false) => {
            let point = Point {
                lat: coordinate(lat).ok_or(refusal("field.not_coordinates"))?,
                lon: coordinate(lon).ok_or(refusal("field.not_coordinates"))?,
            };
            if !point.is_valid() {
                return Err(refusal("field.not_coordinates"));
            }
            Some(point)
        }
        _ => return Err(refusal("field.coordinates_incomplete")),
    };
    Ok(place(address, point))
}

fn place(address: Option<String>, point: Option<Point>) -> Value {
    if address.is_none() && point.is_none() {
        Value::Null
    } else {
        Value::Location(Place { address, point })
    }
}

/// A location in its text form: `address (lat, lon)`, the address alone,
/// or `lat, lon` alone.
fn location_of_text(text: &str) -> Result<Value, Refusal> {
    let text = text.trim();
    if let Some(point) = point_of(text) {
        if !point.is_valid() {
            return Err(refusal("field.not_coordinates"));
        }
        return Ok(place(None, Some(point)));
    }
    if let Some(inner) = text.strip_suffix(')')
        && let Some(at) = inner.rfind('(')
        && let Some(point) = point_of(&inner[at + 1..])
    {
        if !point.is_valid() {
            return Err(refusal("field.not_coordinates"));
        }
        return Ok(place(checked_address(&inner[..at])?, Some(point)));
    }
    Ok(place(checked_address(text)?, None))
}

/// A location in its canonical form: `{"address": …, "lat": …, "lon": …}`,
/// each part may be null or missing — what `to_jsonb` makes of the column.
fn location_of_json(json: &Json) -> Result<Value, Refusal> {
    let Json::Object(parts) = json else {
        return Err(refusal("field.not_a_location"));
    };
    if parts
        .keys()
        .any(|k| !matches!(k.as_str(), "address" | "lat" | "lon"))
    {
        return Err(refusal("field.not_a_location"));
    }
    let address = match parts.get("address") {
        None | Some(Json::Null) => None,
        Some(Json::String(s)) => checked_address(s)?,
        Some(_) => return Err(refusal("field.not_a_location")),
    };
    let number = |key: &str| match parts.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Number(n)) => n.as_f64().map(Some).ok_or(refusal("field.not_coordinates")),
        Some(_) => Err(refusal("field.not_coordinates")),
    };
    let point = match (number("lat")?, number("lon")?) {
        (None, None) => None,
        (Some(lat), Some(lon)) => {
            let point = Point { lat, lon };
            if !point.is_valid() {
                return Err(refusal("field.not_coordinates"));
            }
            Some(point)
        }
        _ => return Err(refusal("field.coordinates_incomplete")),
    };
    Ok(place(address, point))
}

/// An option of a choice field as people read and type it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionName {
    pub id: i32,
    /// The label in the reader's language.
    pub label: String,
    /// The label in the main language of the workspace.
    pub name: String,
    pub archived: bool,
}

/// A member of the workspace as people read and type them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub id: Uuid,
    pub name: String,
    pub email: String,
}

/// What it takes to turn a value into the words a person reads, and typed
/// words into a value: the language, the time zone, and the names behind
/// the ids — the options of the field in their order, the members of the
/// workspace.
#[derive(Debug, Clone, Copy)]
pub struct Reading<'a> {
    pub locale: Locale,
    pub zone: Tz,
    pub options: &'a [OptionName],
    pub people: &'a [Person],
    /// What the linked records of the field are called: (id, label), for
    /// the records the reader may see. A link is shown by its label and
    /// typed as `#<id>`; finding a record by its label takes the database
    /// and is the record service's.
    pub links: &'a [(i64, String)],
    /// What the files of the field are called: (document id, file name),
    /// for the documents of the records read. A file is shown by its name
    /// and written as `#<id>`; it gets there by an upload, never by typing.
    pub files: &'a [(i64, String)],
}

/// The sign between the options of a multiple-choice value in its text
/// form. No label contains it.
pub const CHOICE_SEPARATOR: char = ';';

/// Why a typed or sent value was not accepted: a code for `error.<code>`.
pub type Refusal = &'static str;

/// Marks a code where it is written, so that the check of the message
/// catalogues finds it (`no50kyear-core/tests/i18n_keys.rs`).
pub const fn refusal(code: &'static str) -> Refusal {
    code
}

fn canonical_number(s: &str) -> bool {
    let unsigned = s.strip_prefix('-').unwrap_or(s);
    let (whole, fraction) = match unsigned.split_once('.') {
        Some((w, f)) => (w, Some(f)),
        None => (unsigned, None),
    };
    let digits = |d: &str| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit());
    digits(whole) && fraction.is_none_or(digits)
}

/// An address a mail server would take: one `@`, something before it, a
/// domain of at least two labels after it. Deliberately loose; whether the
/// mailbox exists is not known here.
pub fn is_email(s: &str) -> bool {
    let Some((local, domain)) = s.rsplit_once('@') else {
        return false;
    };
    let label = |l: &str| {
        !l.is_empty()
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.chars().all(|c| c.is_alphanumeric() || c == '-')
    };
    s.len() <= EMAIL_MAX
        && !local.is_empty()
        && local.len() <= 64
        && !local.contains('@')
        && !s
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | '"' | ','))
        && domain.contains('.')
        && domain.split('.').all(label)
}

/// A phone number as people write it: digits with spaces, `+` in front,
/// brackets, hyphens, slashes and points between. At least three digits.
pub fn is_phone(s: &str) -> bool {
    let digits = s.chars().filter(char::is_ascii_digit).count();
    s.chars().count() <= PHONE_MAX
        && digits >= 3
        && s.chars()
            .all(|c| c.is_ascii_digit() || matches!(c, ' ' | '+' | '-' | '(' | ')' | '/' | '.'))
        && s.rfind('+').is_none_or(|at| at == 0)
}

/// The number of a phone field as a `tel:` address dials it.
pub fn phone_digits(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_digit() || *c == '+')
        .collect()
}

/// Ids of records as the value of a choice of several from a table:
/// ascending, none twice; none at all is no value.
pub fn records(mut ids: Vec<i64>) -> Result<Value, Refusal> {
    if ids.iter().any(|id| *id <= 0) {
        return Err(refusal("field.link_missing"));
    }
    ids.sort_unstable();
    ids.dedup();
    if ids.len() > CHOICES_MAX {
        return Err(refusal("field.too_many_options"));
    }
    Ok(if ids.is_empty() {
        Value::Null
    } else {
        Value::Records(ids)
    })
}

/// An appointment from its two ends; the end must be later than the start.
pub fn span(start: DateTime<Utc>, end: DateTime<Utc>) -> Result<Value, Refusal> {
    if end <= start {
        return Err(refusal("field.ends_before_start"));
    }
    Ok(Value::Span(start, end))
}

/// An instant typed in a time zone: the earlier of two, none where the
/// clocks skip it.
fn local_instant(local: chrono::NaiveDateTime, zone: Tz) -> Option<DateTime<Utc>> {
    local
        .and_local_timezone(zone)
        .earliest()
        .map(|t| t.to_utc())
}

/// An appointment from the two inputs of the record form (start, end),
/// each a date with time as typed. Both or none.
pub fn appointment(start: &str, end: &str, locale: Locale, zone: Tz) -> Result<Value, Refusal> {
    let read = |text: &str| {
        format::parse_date_time(locale, text)
            .and_then(|local| local_instant(local, zone))
            .ok_or(refusal("field.not_an_appointment"))
    };
    match (start.trim().is_empty(), end.trim().is_empty()) {
        (true, true) => Ok(Value::Null),
        (false, false) => span(read(start)?, read(end)?),
        _ => Err(refusal("field.appointment_incomplete")),
    }
}

/// An appointment as typed in one line, or as two instants of ISO 8601
/// with `/` between them (`2026-07-15T12:00:00Z/2026-07-15T13:30:00Z`), the
/// form of the export.
fn appointment_of_text(text: &str, locale: Locale, zone: Tz) -> Result<Value, Refusal> {
    let text = text.trim();
    if let Some((a, b)) = text.split_once('/')
        && let (Ok(a), Ok(b)) = (
            DateTime::parse_from_rfc3339(a.trim()),
            DateTime::parse_from_rfc3339(b.trim()),
        )
    {
        return span(a.to_utc(), b.to_utc());
    }
    let (from, to) = format::parse_span(locale, text).ok_or(refusal("field.not_an_appointment"))?;
    span(
        local_instant(from, zone).ok_or(refusal("field.not_an_appointment"))?,
        local_instant(to, zone).ok_or(refusal("field.not_an_appointment"))?,
    )
}

/// The canonical form: `{"start": …, "end": …}`, two instants of RFC 3339.
fn appointment_of_json(json: &Json) -> Result<Value, Refusal> {
    let Json::Object(parts) = json else {
        return Err(refusal("field.not_an_appointment"));
    };
    if parts.keys().any(|k| k != "start" && k != "end") {
        return Err(refusal("field.not_an_appointment"));
    }
    let instant = |key: &str| match parts.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(s)) => DateTime::parse_from_rfc3339(s)
            .map(|t| Some(t.to_utc()))
            .map_err(|_| refusal("field.not_an_appointment")),
        Some(_) => Err(refusal("field.not_an_appointment")),
    };
    match (instant("start")?, instant("end")?) {
        (None, None) => Ok(Value::Null),
        (Some(start), Some(end)) => span(start, end),
        _ => Err(refusal("field.appointment_incomplete")),
    }
}

/// A colour in its one form: `#` and six lower-case hex digits.
pub fn is_color(s: &str) -> bool {
    s.len() == 7
        && s.starts_with('#')
        && s[1..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A colour as typed: `#3a7bd5`, `3A7BD5` or the short `#37d`.
fn color_of_text(text: &str) -> Result<Value, Refusal> {
    let hex = text.trim().trim_start_matches('#').to_ascii_lowercase();
    let hex = if hex.len() == 3 {
        hex.chars().flat_map(|c| [c, c]).collect()
    } else {
        hex
    };
    let color = format!("#{hex}");
    if is_color(&color) {
        Ok(Value::Text(color))
    } else {
        Err(refusal("field.not_a_color"))
    }
}

/// A web address: `http` or `https`, a host, and nothing a browser would
/// not take as part of an address.
pub fn is_url(s: &str) -> bool {
    let rest = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"));
    let Some(rest) = rest else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let name = host.rsplit_once(':').map_or(host, |(n, port)| {
        if port.bytes().all(|b| b.is_ascii_digit()) {
            n
        } else {
            host
        }
    });
    s.len() <= URL_MAX
        && !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '[' | ']' | ':'))
        && !s
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | '"' | '\\'))
}

/// Text with a form. A web address typed without `https://` gets it.
fn formed_text(ty: FieldType, text: &str) -> Result<Value, Refusal> {
    if text.contains('\0') {
        return Err(refusal("field.not_valid_text"));
    }
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return Ok(Value::Null);
    }
    match ty {
        FieldType::Email if is_email(&text) => Ok(Value::Text(text)),
        FieldType::Email => Err(refusal("field.not_an_email")),
        FieldType::Phone if is_phone(&text) => Ok(Value::Text(text)),
        FieldType::Phone => Err(refusal("field.not_a_phone_number")),
        _ => {
            let address = if text.contains("://") || !text.contains('.') {
                text
            } else {
                format!("https://{text}")
            };
            if is_url(&address) {
                Ok(Value::Text(address))
            } else {
                Err(refusal("field.not_a_url"))
            }
        }
    }
}

/// The ids of a multiple-choice value in their one form: ascending, none
/// twice; none at all is no value.
pub fn choices(mut ids: Vec<i32>) -> Result<Value, Refusal> {
    ids.sort_unstable();
    ids.dedup();
    if ids.len() > CHOICES_MAX {
        return Err(refusal("field.too_many_options"));
    }
    Ok(if ids.is_empty() {
        Value::Null
    } else {
        Value::Choices(ids)
    })
}

fn option_by_text(options: &[OptionName], text: &str) -> Option<i32> {
    let text = text.trim();
    let by_id = text
        .strip_prefix('#')
        .and_then(|digits| digits.parse::<i32>().ok())
        .filter(|id| options.iter().any(|o| o.id == *id));
    let folded = text.to_lowercase();
    // The options on offer come before the archived ones of the same name.
    let ordered = || {
        options
            .iter()
            .filter(|o| !o.archived)
            .chain(options.iter().filter(|o| o.archived))
    };
    by_id
        .or_else(|| ordered().find(|o| o.label == text).map(|o| o.id))
        .or_else(|| ordered().find(|o| o.name == text).map(|o| o.id))
        .or_else(|| {
            ordered()
                .find(|o| o.label.to_lowercase() == folded || o.name.to_lowercase() == folded)
                .map(|o| o.id)
        })
}

/// `#12`, or a label that exactly one of the known records has.
fn link_by_text(links: &[(i64, String)], text: &str) -> Option<i64> {
    let text = text.trim();
    if let Some(id) = text
        .strip_prefix('#')
        .and_then(|digits| digits.parse::<i64>().ok())
    {
        return (id > 0).then_some(id);
    }
    let folded = text.to_lowercase();
    let mut named = links
        .iter()
        .filter(|(_, label)| label.to_lowercase() == folded);
    match (named.next(), named.next()) {
        (Some((id, _)), None) => Some(*id),
        _ => None,
    }
}

fn person_by_text(people: &[Person], text: &str) -> Option<Uuid> {
    let text = text.trim();
    let folded = text.to_lowercase();
    if let Ok(id) = text.parse::<Uuid>() {
        return Some(id);
    }
    if let Some(person) = people.iter().find(|p| p.email.to_lowercase() == folded) {
        return Some(person.id);
    }
    // A name stands for a person only if no one else has it.
    let mut named = people.iter().filter(|p| p.name.to_lowercase() == folded);
    match (named.next(), named.next()) {
        (Some(person), None) => Some(person.id),
        _ => None,
    }
}

fn checked_text(ty: FieldType, text: &str) -> Result<Value, Refusal> {
    if matches!(ty, FieldType::Email | FieldType::Phone | FieldType::Url) {
        return formed_text(ty, text);
    }
    if text.contains('\0') {
        return Err(refusal("field.not_valid_text"));
    }
    let (text, max) = match ty {
        // One line: line breaks from a paste become spaces.
        FieldType::Text => (text.replace(['\r', '\n'], " ").trim().to_string(), TEXT_MAX),
        // Browsers send the line breaks of a text area as CR LF; stored text has LF only.
        _ => (
            text.replace("\r\n", "\n")
                .replace('\r', "\n")
                .trim_end()
                .to_string(),
            MULTILINE_MAX,
        ),
    };
    if text.chars().count() > max {
        return Err(refusal("field.too_long"));
    }
    Ok(if text.is_empty() {
        Value::Null
    } else {
        Value::Text(text)
    })
}

/// Rich text as it is stored: cleaned (`rich::clean`); no value if it
/// has no text.
fn checked_rich(html: &str) -> Result<Value, Refusal> {
    if html.contains('\0') {
        return Err(refusal("field.not_valid_text"));
    }
    let clean = crate::rich::clean(html.trim());
    if clean.chars().count() > MULTILINE_MAX {
        return Err(refusal("field.too_long"));
    }
    Ok(if crate::rich::plain(&clean).is_empty() {
        Value::Null
    } else {
        Value::Text(clean)
    })
}

fn checked_number(canonical: String) -> Result<Value, Refusal> {
    if canonical.bytes().filter(u8::is_ascii_digit).count() > NUMBER_DIGITS_MAX {
        return Err(refusal("field.number_too_long"));
    }
    Ok(Value::Number(canonical))
}

impl Value {
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    /// Whether this value can be stored in a field of this type: the right
    /// kind, and within the limits. Values made by `from_text` and
    /// `from_json` always pass; this is for values built in code.
    pub fn check(&self, ty: FieldType) -> Result<(), Refusal> {
        match (ty, self) {
            (_, Value::Null) => Ok(()),
            (FieldType::Text, Value::Text(s)) if s.chars().count() > TEXT_MAX => {
                Err(refusal("field.too_long"))
            }
            (FieldType::Multiline, Value::Text(s)) if s.chars().count() > MULTILINE_MAX => {
                Err(refusal("field.too_long"))
            }
            (FieldType::Text | FieldType::Multiline, Value::Text(s)) if s.contains('\0') => {
                Err(refusal("field.not_valid_text"))
            }
            (FieldType::Text | FieldType::Multiline, Value::Text(_)) => Ok(()),
            (FieldType::RichText, Value::Text(s)) if s.chars().count() > MULTILINE_MAX => {
                Err(refusal("field.too_long"))
            }
            // Written only as `rich::clean` leaves it.
            (FieldType::RichText, Value::Text(s))
                if s.contains('\0') || !crate::rich::is_clean(s) =>
            {
                Err(refusal("field.not_valid_text"))
            }
            (FieldType::RichText, Value::Text(_)) => Ok(()),
            (FieldType::Email, Value::Text(s)) if !is_email(s) => {
                Err(refusal("field.not_an_email"))
            }
            (FieldType::Phone, Value::Text(s)) if !is_phone(s) => {
                Err(refusal("field.not_a_phone_number"))
            }
            (FieldType::Url, Value::Text(s)) if !is_url(s) => Err(refusal("field.not_a_url")),
            (FieldType::Email | FieldType::Phone | FieldType::Url, Value::Text(_)) => Ok(()),
            (FieldType::Choice, Value::Choice(id)) if *id > 0 => Ok(()),
            (FieldType::MultiChoice, Value::Choices(ids))
                if !ids.is_empty()
                    && ids.len() <= CHOICES_MAX
                    && ids[0] > 0
                    && ids.windows(2).all(|pair| pair[0] < pair[1]) =>
            {
                Ok(())
            }
            (FieldType::User, Value::User(_)) => Ok(()),
            (FieldType::LinkOne | FieldType::DynamicChoice, Value::Link(id)) if *id > 0 => Ok(()),
            (FieldType::DynamicMultiChoice, Value::Records(ids))
                if !ids.is_empty()
                    && ids.len() <= CHOICES_MAX
                    && ids[0] > 0
                    && ids.windows(2).all(|pair| pair[0] < pair[1]) =>
            {
                Ok(())
            }
            (FieldType::File | FieldType::Signature, Value::File(id)) if *id > 0 => Ok(()),
            (FieldType::Files, Value::Files(ids))
                if !ids.is_empty()
                    && ids.len() <= FILES_MAX
                    && ids.iter().all(|id| *id > 0)
                    && ids
                        .iter()
                        .enumerate()
                        .all(|(at, id)| !ids[..at].contains(id)) =>
            {
                Ok(())
            }
            (FieldType::Location, Value::Location(p))
                if (p.address.is_some() || p.point.is_some())
                    && p.point.is_none_or(|point| point.is_valid())
                    && p.address.as_ref().is_none_or(|a| {
                        checked_address(a).ok().flatten().as_deref() == Some(a.as_str())
                    }) =>
            {
                Ok(())
            }
            (FieldType::Color, Value::Text(s)) if is_color(s) => Ok(()),
            (FieldType::Color, Value::Text(_)) => Err(refusal("field.not_a_color")),
            (FieldType::Icon, Value::Text(s)) if crate::icon::path(s).is_some() => Ok(()),
            (FieldType::Icon, Value::Text(_)) => Err(refusal("field.not_an_icon")),
            (FieldType::Duration, Value::Duration(s)) if s.abs() <= format::DURATION_MAX => Ok(()),
            (FieldType::Appointment, Value::Span(start, end)) if start < end => Ok(()),
            (FieldType::Number, Value::Number(s)) if !canonical_number(s) => {
                Err(refusal("field.not_a_number"))
            }
            (FieldType::Number, Value::Number(s)) => checked_number(s.clone()).map(|_| ()),
            (FieldType::Bool, Value::Bool(_))
            | (FieldType::Date, Value::Date(_))
            | (FieldType::Time, Value::Time(_))
            | (FieldType::Datetime, Value::Instant(_)) => Ok(()),
            _ => Err(refusal("field.wrong_kind_of_value")),
        }
    }

    /// What a person typed, read in their language and time zone. Empty
    /// text is no value. `Err` names what is wrong.
    pub fn from_text(
        ty: FieldType,
        text: &str,
        locale: Locale,
        zone: Tz,
    ) -> Result<Value, Refusal> {
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        let trimmed = text.trim();
        match ty {
            FieldType::Text
            | FieldType::Multiline
            | FieldType::Email
            | FieldType::Phone
            | FieldType::Url => checked_text(ty, text),
            FieldType::RichText => checked_rich(text),
            FieldType::Location => location_of_text(text),
            FieldType::Color => color_of_text(text),
            FieldType::Appointment => appointment_of_text(text, locale, zone),
            FieldType::Icon => crate::icon::by_text(text)
                .map(|name| Value::Text(name.to_string()))
                .ok_or(refusal("field.not_an_icon")),
            FieldType::Duration => format::parse_duration(trimmed)
                .map(Value::Duration)
                .ok_or(refusal("field.not_a_duration")),
            FieldType::Number => checked_number(
                format::parse_number(locale, trimmed).ok_or(refusal("field.not_a_number"))?,
            ),
            FieldType::Bool => match trimmed {
                "true" | "1" | "on" => Ok(Value::Bool(true)),
                "false" | "0" | "off" => Ok(Value::Bool(false)),
                _ => Err(refusal("field.not_yes_or_no")),
            },
            FieldType::Date => format::parse_date(locale, trimmed)
                .map(Value::Date)
                .ok_or(refusal("field.not_a_date")),
            FieldType::Time => format::parse_time(trimmed)
                .map(Value::Time)
                .ok_or(refusal("field.not_a_time")),
            FieldType::Datetime => {
                let local = format::parse_date_time(locale, trimmed)
                    .ok_or(refusal("field.not_a_date_time"))?;
                // A local time that does not exist (the hour skipped in spring) is refused;
                // one that exists twice is read as the earlier.
                let instant = local
                    .and_local_timezone(zone)
                    .earliest()
                    .ok_or(refusal("field.not_a_date_time"))?;
                Ok(Value::Instant(instant.to_utc()))
            }
            _ => Err(refusal("field.type_not_available")),
        }
    }

    /// What a person typed, read with the names of the options and the
    /// members: an option by its label, several with `;` between them, a
    /// member by e-mail address or by a name no one else has. Whether the
    /// option is still on offer and the user still a member is for the
    /// record service to say.
    pub fn read(ty: FieldType, text: &str, with: &Reading) -> Result<Value, Refusal> {
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        match ty {
            FieldType::Choice => option_by_text(with.options, text)
                .map(Value::Choice)
                .ok_or(refusal("field.not_an_option")),
            FieldType::MultiChoice => {
                let mut ids = Vec::new();
                for part in text.split(CHOICE_SEPARATOR) {
                    if part.trim().is_empty() {
                        continue;
                    }
                    ids.push(
                        option_by_text(with.options, part).ok_or(refusal("field.not_an_option"))?,
                    );
                }
                choices(ids)
            }
            FieldType::User => person_by_text(with.people, text)
                .map(Value::User)
                .ok_or(refusal("field.not_a_member")),
            FieldType::LinkOne | FieldType::DynamicChoice => link_by_text(with.links, text)
                .map(Value::Link)
                .ok_or(refusal("field.link_missing")),
            FieldType::DynamicMultiChoice => {
                let mut ids = Vec::new();
                for part in text.split(CHOICE_SEPARATOR) {
                    if part.trim().is_empty() {
                        continue;
                    }
                    ids.push(link_by_text(with.links, part).ok_or(refusal("field.link_missing"))?);
                }
                records(ids)
            }
            // The number of an uploaded document, as the upload control sends it.
            FieldType::File | FieldType::Signature => text
                .trim()
                .trim_start_matches('#')
                .parse::<i64>()
                .ok()
                .filter(|id| *id > 0)
                .map(Value::File)
                .ok_or(refusal("field.file_missing")),
            FieldType::Files => {
                let mut ids = Vec::new();
                for part in text.split(CHOICE_SEPARATOR) {
                    let part = part.trim().trim_start_matches('#');
                    if part.is_empty() {
                        continue;
                    }
                    ids.push(
                        part.parse::<i64>()
                            .map_err(|_| refusal("field.file_missing"))?,
                    );
                }
                files(ids)
            }
            _ => Value::from_text(ty, text, with.locale, with.zone),
        }
    }

    /// The value as a person reads it, with the names behind the ids.
    /// `read` takes it back, except for a user who is no member any more.
    pub fn show(&self, with: &Reading) -> String {
        let label = |id: &i32| {
            with.options
                .iter()
                .find(|o| o.id == *id)
                .map_or_else(|| format!("#{id}"), |o| o.label.clone())
        };
        match self {
            Value::Choice(id) => label(id),
            Value::Choices(ids) => {
                // In the order of the options, not of their ids.
                let mut known: Vec<&OptionName> = with
                    .options
                    .iter()
                    .filter(|o| ids.contains(&o.id))
                    .collect();
                known.dedup_by_key(|o| o.id);
                let mut labels: Vec<String> = known.iter().map(|o| o.label.clone()).collect();
                labels.extend(
                    ids.iter()
                        .filter(|id| with.options.iter().all(|o| o.id != **id))
                        .map(label),
                );
                labels.join(&format!("{CHOICE_SEPARATOR} "))
            }
            Value::User(id) => with.people.iter().find(|p| p.id == *id).map_or_else(
                || crate::i18n::t(with.locale, "field.former_member"),
                |p| p.name.clone(),
            ),
            // A record without a label, or one the reader may not see, is its number.
            Value::Link(id) => with
                .links
                .iter()
                .find(|(known, label)| known == id && !label.is_empty())
                .map_or_else(|| format!("#{id}"), |(_, label)| label.clone()),
            Value::Records(ids) => ids
                .iter()
                .map(|id| Value::Link(*id).show(with))
                .collect::<Vec<_>>()
                .join(&format!("{CHOICE_SEPARATOR} ")),
            Value::File(id) => with
                .files
                .iter()
                .find(|(known, _)| known == id)
                .map_or_else(|| format!("#{id}"), |(_, name)| name.clone()),
            Value::Files(ids) => ids
                .iter()
                .map(|id| Value::File(*id).show(with))
                .collect::<Vec<_>>()
                .join(&format!("{CHOICE_SEPARATOR} ")),
            other => other.to_text(with.locale, with.zone),
        }
    }

    /// The value as a person reads it, for a field of this type: an icon
    /// by what it is called; everything else as `show` has it.
    pub fn show_as(&self, ty: FieldType, with: &Reading) -> String {
        match (ty, self) {
            (FieldType::Icon, Value::Text(name)) => crate::icon::label(with.locale, name),
            _ => self.show(with),
        }
    }

    /// The value as a person reads and types it. Options and users are
    /// ids here; `show` names them.
    pub fn to_text(&self, locale: Locale, zone: Tz) -> String {
        match self {
            Value::Choice(id) => format!("#{id}"),
            Value::Choices(ids) => ids
                .iter()
                .map(|id| format!("#{id}"))
                .collect::<Vec<_>>()
                .join(&format!("{CHOICE_SEPARATOR} ")),
            Value::User(id) => id.to_string(),
            Value::Link(id) | Value::File(id) => format!("#{id}"),
            Value::Files(ids) | Value::Records(ids) => ids
                .iter()
                .map(|id| format!("#{id}"))
                .collect::<Vec<_>>()
                .join(&format!("{CHOICE_SEPARATOR} ")),
            Value::Null => String::new(),
            Value::Location(Place { address, point }) => match (address, point) {
                (Some(a), Some(p)) => format!("{a} ({})", p.to_text()),
                (Some(a), None) => a.clone(),
                (None, Some(p)) => p.to_text(),
                (None, None) => String::new(),
            },
            Value::Text(s) => s.clone(),
            Value::Duration(seconds) => format::duration(*seconds),
            Value::Span(start, end) => format::span(locale, *start, *end, zone),
            Value::Number(s) => format::decimal(locale, s),
            Value::Bool(b) => b.to_string(),
            Value::Date(d) => format::date(locale, *d),
            Value::Time(t) => format::time(*t),
            Value::Instant(t) => format::instant(locale, *t, zone),
        }
    }

    /// The canonical form (ADR 3): strings for text, decimal strings for
    /// numbers, booleans, ISO dates and times, UTC instants.
    pub fn from_json(ty: FieldType, json: &Json) -> Result<Value, Refusal> {
        match (ty, json) {
            (_, Json::Null) => Ok(Value::Null),
            (FieldType::Text | FieldType::Multiline, Json::String(s)) => checked_text(ty, s),
            (FieldType::RichText, Json::String(s)) => checked_rich(s),
            (FieldType::Location, json) => location_of_json(json),
            (FieldType::Appointment, json) => appointment_of_json(json),
            (FieldType::Color, Json::String(s)) if is_color(s) => Ok(Value::Text(s.clone())),
            (FieldType::Color, _) => Err(refusal("field.not_a_color")),
            (FieldType::Icon, Json::String(s)) if crate::icon::path(s).is_some() => {
                Ok(Value::Text(s.clone()))
            }
            (FieldType::Icon, _) => Err(refusal("field.not_an_icon")),
            // Whole seconds (PROGRESS Q122).
            (FieldType::Duration, Json::Number(n)) => n
                .as_i64()
                .filter(|s| s.abs() <= format::DURATION_MAX)
                .map(Value::Duration)
                .ok_or(refusal("field.not_a_duration")),
            (FieldType::Duration, _) => Err(refusal("field.not_a_duration")),
            (FieldType::Email | FieldType::Phone | FieldType::Url, Json::String(s)) => {
                // The canonical form is exact: nothing is added to it.
                let value = formed_text(ty, s)?;
                match &value {
                    Value::Text(read) if ty == FieldType::Url && read != s.trim() => {
                        Err(refusal("field.not_a_url"))
                    }
                    _ => Ok(value),
                }
            }
            (FieldType::Email, _) => Err(refusal("field.not_an_email")),
            (FieldType::Phone, _) => Err(refusal("field.not_a_phone_number")),
            (FieldType::Url, _) => Err(refusal("field.not_a_url")),
            (FieldType::Choice, Json::Number(n)) => n
                .as_i64()
                .and_then(|id| i32::try_from(id).ok())
                .filter(|id| *id > 0)
                .map(Value::Choice)
                .ok_or(refusal("field.not_an_option")),
            (FieldType::Choice, _) => Err(refusal("field.not_an_option")),
            (FieldType::MultiChoice, Json::Array(all)) => {
                let ids: Option<Vec<i32>> = all
                    .iter()
                    .map(|n| {
                        n.as_i64()
                            .and_then(|id| i32::try_from(id).ok())
                            .filter(|id| *id > 0)
                    })
                    .collect();
                choices(ids.ok_or(refusal("field.not_an_option"))?)
            }
            (FieldType::MultiChoice, _) => Err(refusal("field.not_an_option")),
            (FieldType::User, Json::String(s)) => s
                .parse()
                .map(Value::User)
                .map_err(|_| refusal("field.not_a_member")),
            (FieldType::User, _) => Err(refusal("field.not_a_member")),
            (FieldType::LinkOne | FieldType::DynamicChoice, Json::Number(n)) => n
                .as_i64()
                .filter(|id| *id > 0)
                .map(Value::Link)
                .ok_or(refusal("field.link_missing")),
            (FieldType::LinkOne | FieldType::DynamicChoice, _) => {
                Err(refusal("field.link_missing"))
            }
            (FieldType::DynamicMultiChoice, Json::Array(items)) => records(
                items
                    .iter()
                    .map(|item| item.as_i64().ok_or(refusal("field.link_missing")))
                    .collect::<Result<_, _>>()?,
            ),
            (FieldType::DynamicMultiChoice, _) => Err(refusal("field.link_missing")),
            (FieldType::File | FieldType::Signature, Json::Number(n)) => n
                .as_i64()
                .filter(|id| *id > 0)
                .map(Value::File)
                .ok_or(refusal("field.file_missing")),
            (FieldType::File | FieldType::Signature, _) => Err(refusal("field.file_missing")),
            (FieldType::Files, Json::Array(items)) => files(
                items
                    .iter()
                    .map(|item| item.as_i64().ok_or(refusal("field.file_missing")))
                    .collect::<Result<_, _>>()?,
            ),
            (FieldType::Files, _) => Err(refusal("field.file_missing")),
            (FieldType::Number, Json::String(s)) if canonical_number(s) => {
                checked_number(s.clone())
            }
            (FieldType::Number, _) => Err(refusal("field.not_a_number")),
            (FieldType::Bool, Json::Bool(b)) => Ok(Value::Bool(*b)),
            (FieldType::Bool, _) => Err(refusal("field.not_yes_or_no")),
            (FieldType::Date, Json::String(s)) => NaiveDate::parse_from_str(s, "%Y-%m-%d")
                .map(Value::Date)
                .map_err(|_| refusal("field.not_a_date")),
            (FieldType::Time, Json::String(s)) => NaiveTime::parse_from_str(s, "%H:%M:%S")
                .or_else(|_| NaiveTime::parse_from_str(s, "%H:%M"))
                .map(Value::Time)
                .map_err(|_| refusal("field.not_a_time")),
            (FieldType::Datetime, Json::String(s)) => DateTime::parse_from_rfc3339(s)
                .map(|t| Value::Instant(t.to_utc()))
                .map_err(|_| refusal("field.not_a_date_time")),
            (FieldType::Date, _) => Err(refusal("field.not_a_date")),
            (FieldType::Time, _) => Err(refusal("field.not_a_time")),
            (FieldType::Datetime, _) => Err(refusal("field.not_a_date_time")),
            (FieldType::Text | FieldType::Multiline | FieldType::RichText, _) => {
                Err(refusal("field.not_valid_text"))
            }
            _ => Err(refusal("field.type_not_available")),
        }
    }

    pub fn to_json(&self) -> Json {
        match self {
            Value::Null => Json::Null,
            Value::Text(s) | Value::Number(s) => Json::String(s.clone()),
            Value::Bool(b) => Json::Bool(*b),
            Value::Date(d) => Json::String(d.format("%Y-%m-%d").to_string()),
            Value::Time(t) => Json::String(t.format("%H:%M:%S").to_string()),
            Value::Instant(t) => Json::String(t.to_rfc3339_opts(SecondsFormat::AutoSi, true)),
            Value::Choice(id) => Json::from(*id),
            Value::Choices(ids) => Json::from(ids.clone()),
            Value::User(id) => Json::String(id.to_string()),
            Value::Link(id) | Value::File(id) => Json::from(*id),
            Value::Duration(seconds) => Json::from(*seconds),
            Value::Span(start, end) => serde_json::json!({
                "start": start.to_rfc3339_opts(SecondsFormat::AutoSi, true),
                "end": end.to_rfc3339_opts(SecondsFormat::AutoSi, true),
            }),
            Value::Files(ids) | Value::Records(ids) => Json::from(ids.clone()),
            Value::Location(Place { address, point }) => serde_json::json!({
                "address": address,
                "lat": point.map(|p| p.lat),
                "lon": point.map(|p| p.lon),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Locale::{De, En};
    use serde_json::json;

    #[test]
    fn an_appointment_has_a_start_before_its_end_in_every_form() {
        let at = |s: &str| s.parse::<DateTime<Utc>>().unwrap();
        let read = |text: &str| Value::from_text(FieldType::Appointment, text, De, berlin());
        let meeting = Value::Span(at("2026-07-15T12:00:00Z"), at("2026-07-15T13:30:00Z"));
        assert_eq!(read("15.7.2026 14:00 – 15:30"), Ok(meeting.clone()));
        assert_eq!(
            read("2026-07-15T12:00:00Z/2026-07-15T13:30:00Z"),
            Ok(meeting.clone())
        );
        assert_eq!(meeting.to_text(De, berlin()), "15.07.2026 14:00 – 15:30");
        assert_eq!(read(&meeting.to_text(De, berlin())), Ok(meeting.clone()));
        assert_eq!(
            meeting.to_json(),
            json!({"start": "2026-07-15T12:00:00Z", "end": "2026-07-15T13:30:00Z"})
        );
        assert_eq!(
            Value::from_json(FieldType::Appointment, &meeting.to_json()),
            Ok(meeting.clone())
        );
        assert_eq!(
            read("15.7.2026 14:00 – 15.7.2026 14:00"),
            Err("field.ends_before_start")
        );
        assert_eq!(read("15.7.2026 14:00"), Err("field.not_an_appointment"));
        // 02:30 on the night the clocks go forward does not exist in Berlin.
        assert_eq!(
            read("29.3.2026 02:30 – 04:00"),
            Err("field.not_an_appointment")
        );
        for bad in [
            json!({"start": "2026-07-15T12:00:00Z"}),
            json!({"start": "2026-07-15T12:00:00Z", "end": "2026-07-15T11:00:00Z"}),
            json!({"start": "2026-07-15 12:00", "end": "2026-07-15T13:00:00Z"}),
            json!({"start": "2026-07-15T12:00:00Z", "end": "2026-07-15T13:00:00Z", "all_day": true}),
            json!("2026-07-15T12:00:00Z/2026-07-15T13:30:00Z"),
        ] {
            assert!(
                Value::from_json(FieldType::Appointment, &bad).is_err(),
                "{bad}"
            );
        }
        assert_eq!(
            appointment("2026-07-15T14:00", "2026-07-15T15:30", De, berlin()),
            Ok(meeting.clone())
        );
        assert_eq!(appointment("", "", De, berlin()), Ok(Value::Null));
        assert_eq!(
            appointment("2026-07-15T14:00", "", De, berlin()),
            Err("field.appointment_incomplete")
        );
        assert!(
            Value::Span(at("2026-07-15T12:00:00Z"), at("2026-07-15T12:00:00Z"))
                .check(FieldType::Appointment)
                .is_err()
        );
    }

    #[test]
    fn durations_colours_and_icons_in_their_three_forms() {
        let read = |ty, text: &str| Value::from_text(ty, text, De, berlin());
        assert_eq!(
            read(FieldType::Duration, "90 min"),
            Ok(Value::Duration(5400))
        );
        assert_eq!(
            read(FieldType::Duration, "1,5 h"),
            Ok(Value::Duration(5400))
        );
        assert_eq!(
            read(FieldType::Duration, "lange"),
            Err("field.not_a_duration")
        );
        assert_eq!(Value::Duration(5400).to_text(En, berlin()), "1:30");
        assert_eq!(Value::Duration(5400).to_json(), json!(5400));
        assert_eq!(
            Value::from_json(FieldType::Duration, &json!(5400)),
            Ok(Value::Duration(5400))
        );
        assert!(Value::from_json(FieldType::Duration, &json!("1:30")).is_err());
        assert!(Value::from_json(FieldType::Duration, &json!(1.5)).is_err());
        assert!(
            Value::Duration(format::DURATION_MAX + 1)
                .check(FieldType::Duration)
                .is_err()
        );

        assert_eq!(
            read(FieldType::Color, "#3A7BD5"),
            Ok(Value::Text("#3a7bd5".into()))
        );
        assert_eq!(
            read(FieldType::Color, "37d"),
            Ok(Value::Text("#3377dd".into()))
        );
        assert_eq!(read(FieldType::Color, "blau"), Err("field.not_a_color"));
        assert_eq!(read(FieldType::Color, "#12345g"), Err("field.not_a_color"));
        assert!(Value::from_json(FieldType::Color, &json!("#3A7BD5")).is_err());
        assert!(Value::Text("red".into()).check(FieldType::Color).is_err());
        assert!(
            Value::Text("#ff0000".into())
                .check(FieldType::Color)
                .is_ok()
        );

        assert_eq!(
            read(FieldType::Icon, "Stern"),
            Ok(Value::Text("star".into()))
        );
        assert_eq!(
            read(FieldType::Icon, "star"),
            Ok(Value::Text("star".into()))
        );
        assert_eq!(read(FieldType::Icon, "unicorn"), Err("field.not_an_icon"));
        assert!(Value::from_json(FieldType::Icon, &json!("Stern")).is_err());
        assert!(
            Value::Text("unicorn".into())
                .check(FieldType::Icon)
                .is_err()
        );
        let reading = Reading {
            locale: De,
            zone: berlin(),
            options: &[],
            people: &[],
            links: &[],
            files: &[],
        };
        assert_eq!(
            Value::Text("star".into()).show_as(FieldType::Icon, &reading),
            "Stern"
        );
    }

    fn berlin() -> Tz {
        "Europe/Berlin".parse().unwrap()
    }

    #[test]
    fn typed_text_becomes_a_value_of_the_fields_type() {
        let read = |ty, text: &str, l| Value::from_text(ty, text, l, berlin());
        assert_eq!(
            read(FieldType::Text, "  Hex bolt  ", De),
            Ok(Value::Text("Hex bolt".into()))
        );
        assert_eq!(
            read(FieldType::Text, "a\r\nb", De),
            Ok(Value::Text("a  b".into()))
        );
        assert_eq!(
            read(FieldType::Multiline, "a\nb\n", De),
            Ok(Value::Text("a\nb".into()))
        );
        assert_eq!(
            read(FieldType::Multiline, "a\r\nb\rc\r\n", De),
            Ok(Value::Text("a\nb\nc".into()))
        );
        assert_eq!(
            read(FieldType::Number, "1.234,50", De),
            Ok(Value::Number("1234.50".into()))
        );
        assert_eq!(
            read(FieldType::Number, "1,234.50", En),
            Ok(Value::Number("1234.50".into()))
        );
        assert_eq!(read(FieldType::Bool, "true", De), Ok(Value::Bool(true)));
        assert_eq!(read(FieldType::Bool, "off", De), Ok(Value::Bool(false)));
        assert_eq!(
            read(FieldType::Date, "3.2.2026", De),
            Ok(Value::Date(NaiveDate::from_ymd_opt(2026, 2, 3).unwrap()))
        );
        assert_eq!(
            read(FieldType::Time, "9:05", En),
            Ok(Value::Time(NaiveTime::from_hms_opt(9, 5, 0).unwrap()))
        );
        // Typed in Berlin in summer, stored as the instant two hours earlier in UTC.
        assert_eq!(
            read(FieldType::Datetime, "15.7.2026 14:00", De),
            Ok(Value::Instant("2026-07-15T12:00:00Z".parse().unwrap()))
        );
        // Empty is no value, for every type.
        for ty in [
            FieldType::Text,
            FieldType::Number,
            FieldType::Bool,
            FieldType::Date,
            FieldType::Datetime,
        ] {
            assert_eq!(read(ty, "   ", De), Ok(Value::Null));
        }
        for (ty, text, code) in [
            (FieldType::Number, "abc", "field.not_a_number"),
            (FieldType::Bool, "maybe", "field.not_yes_or_no"),
            (FieldType::Date, "31.2.2026", "field.not_a_date"),
            (FieldType::Time, "25:00", "field.not_a_time"),
            (FieldType::Datetime, "3.2.2026", "field.not_a_date_time"),
            // 02:30 on the night the clocks go forward does not exist in Berlin.
            (
                FieldType::Datetime,
                "29.3.2026 02:30",
                "field.not_a_date_time",
            ),
            (FieldType::Text, "nul\0", "field.not_valid_text"),
            (FieldType::LinkMany, "x", "field.type_not_available"),
        ] {
            assert_eq!(read(ty, text, De), Err(code), "{text}");
        }
        assert_eq!(
            read(FieldType::Text, &"x".repeat(TEXT_MAX + 1), De),
            Err("field.too_long")
        );
        assert!(read(FieldType::Multiline, &"x".repeat(TEXT_MAX + 1), De).is_ok());
        assert_eq!(
            read(FieldType::Number, &"9".repeat(61), De),
            Err("field.number_too_long")
        );
    }

    #[test]
    fn rich_text_is_cleaned_when_read_and_refused_when_it_is_not_clean() {
        let zone: Tz = "UTC".parse().unwrap();
        let cleaned = Value::from_text(
            FieldType::RichText,
            "<p onclick=\"x()\">a <b>b</b></p><script>c</script>",
            De,
            zone,
        );
        assert_eq!(cleaned, Ok(Value::Text("<p>a <b>b</b></p>".into())));
        assert_eq!(
            Value::from_text(FieldType::RichText, "<p><br></p>", De, zone),
            Ok(Value::Null)
        );
        assert_eq!(
            Value::from_json(
                FieldType::RichText,
                &Json::String("<i>x</i><img src=y>".into())
            ),
            Ok(Value::Text("<i>x</i>".into()))
        );
        assert!(
            Value::Text("<p>a</p>".into())
                .check(FieldType::RichText)
                .is_ok()
        );
        assert!(
            Value::Text("<p style=\"x\">a</p>".into())
                .check(FieldType::RichText)
                .is_err()
        );
        assert!(
            Value::Text("<script>x</script>".into())
                .check(FieldType::RichText)
                .is_err()
        );
    }

    #[test]
    fn a_value_is_shown_the_way_it_can_be_typed_back() {
        for (ty, text, locale) in [
            (FieldType::Text, "Hex bolt", De),
            (FieldType::Number, "1.234,50", De),
            (FieldType::Number, "-0.5", En),
            (FieldType::Bool, "true", De),
            (FieldType::Date, "03.02.2026", De),
            (FieldType::Date, "2026-02-03", En),
            (FieldType::Time, "09:05", De),
            (FieldType::Datetime, "15.07.2026 14:00", De),
            (FieldType::Datetime, "2026-12-31 23:30", En),
        ] {
            let value = Value::from_text(ty, text, locale, berlin()).unwrap();
            assert_eq!(value.to_text(locale, berlin()), text);
        }
        assert_eq!(Value::Null.to_text(De, berlin()), "");
    }

    #[test]
    fn the_canonical_form_is_read_and_written() {
        for (ty, json) in [
            (FieldType::Text, json!("a")),
            (FieldType::Number, json!("-12.50")),
            (FieldType::Bool, json!(false)),
            (FieldType::Date, json!("2026-02-03")),
            (FieldType::Time, json!("09:05:00")),
            (FieldType::Datetime, json!("2026-07-15T12:00:00Z")),
            (FieldType::Number, json!(null)),
        ] {
            let value = Value::from_json(ty, &json).unwrap();
            assert_eq!(value.to_json(), json, "{json}");
        }
        // An instant with an offset is the same instant; empty text is no value.
        assert_eq!(
            Value::from_json(FieldType::Datetime, &json!("2026-07-15T14:00:00+02:00"))
                .unwrap()
                .to_json(),
            json!("2026-07-15T12:00:00Z")
        );
        assert_eq!(
            Value::from_json(FieldType::Text, &json!("  ")),
            Ok(Value::Null)
        );
        for (ty, json, code) in [
            (FieldType::Number, json!(12.5), "field.not_a_number"),
            (FieldType::Number, json!("1,5"), "field.not_a_number"),
            (FieldType::Number, json!("1e3"), "field.not_a_number"),
            (FieldType::Bool, json!("true"), "field.not_yes_or_no"),
            (FieldType::Date, json!("3.2.2026"), "field.not_a_date"),
            (FieldType::Time, json!(905), "field.not_a_time"),
            (
                FieldType::Datetime,
                json!("2026-07-15 12:00"),
                "field.not_a_date_time",
            ),
            (FieldType::Text, json!(5), "field.not_valid_text"),
            (FieldType::LinkMany, json!(5), "field.type_not_available"),
        ] {
            assert_eq!(Value::from_json(ty, &json), Err(code), "{json}");
        }
    }

    fn reading<'a>(options: &'a [OptionName], people: &'a [Person]) -> Reading<'a> {
        Reading {
            locale: De,
            zone: "Europe/Berlin".parse().unwrap(),
            options,
            people,
            links: &[],
            files: &[],
        }
    }

    fn option(id: i32, label: &str, name: &str, archived: bool) -> OptionName {
        OptionName {
            id,
            label: label.into(),
            name: name.into(),
            archived,
        }
    }

    #[test]
    fn text_with_a_form_is_checked_and_tidied() {
        let read = |ty, text: &str| Value::from_text(ty, text, De, berlin());
        assert_eq!(
            read(FieldType::Email, "  ada@example.org "),
            Ok(Value::Text("ada@example.org".into()))
        );
        for bad in [
            "ada",
            "ada@",
            "@example.org",
            "ada@example",
            "a da@example.org",
            "ada@exa_mple.org",
            "ada@example..org",
            "a@b@example.org",
            "<ada@example.org>",
        ] {
            assert_eq!(
                read(FieldType::Email, bad),
                Err("field.not_an_email"),
                "{bad}"
            );
        }
        assert_eq!(
            read(FieldType::Phone, "+49 (0)30  1234-56"),
            Ok(Value::Text("+49 (0)30 1234-56".into()))
        );
        assert_eq!(
            phone_digits("+49 (0)30 1234-56"),
            "+490301234-56".replace('-', "")
        );
        for bad in ["12", "call me", "030+123", &"1".repeat(41)] {
            assert_eq!(
                read(FieldType::Phone, bad),
                Err("field.not_a_phone_number"),
                "{bad}"
            );
        }
        assert_eq!(
            read(FieldType::Url, "example.org/a?b=1"),
            Ok(Value::Text("https://example.org/a?b=1".into()))
        );
        assert_eq!(
            read(FieldType::Url, "http://server:8080/x"),
            Ok(Value::Text("http://server:8080/x".into()))
        );
        for bad in [
            "hello",
            "javascript:alert(1)",
            "ftp://example.org",
            "https://",
            "https://exa mple.org",
            "https://example.org/\"x",
            "https://<script>",
        ] {
            assert_eq!(read(FieldType::Url, bad), Err("field.not_a_url"), "{bad}");
        }
        // The canonical form takes an address only as it is stored.
        assert_eq!(
            Value::from_json(FieldType::Url, &json!("example.org")),
            Err("field.not_a_url")
        );
        assert_eq!(
            Value::from_json(FieldType::Url, &json!("https://example.org")),
            Ok(Value::Text("https://example.org".into()))
        );
        assert_eq!(
            Value::Text("nobody".into()).check(FieldType::Email),
            Err("field.not_an_email")
        );
        assert_eq!(Value::Text("a@b.de".into()).check(FieldType::Email), Ok(()));
    }

    #[test]
    fn options_are_read_by_their_label_and_shown_in_their_order() {
        let options = [
            option(7, "Offen", "Open", false),
            option(3, "Erledigt", "Done", false),
            option(5, "Alt", "Old", true),
        ];
        let with = reading(&options, &[]);
        let read = |ty, text: &str| Value::read(ty, text, &with);
        assert_eq!(read(FieldType::Choice, "Offen"), Ok(Value::Choice(7)));
        assert_eq!(read(FieldType::Choice, " open "), Ok(Value::Choice(7)));
        assert_eq!(read(FieldType::Choice, "#3"), Ok(Value::Choice(3)));
        assert_eq!(read(FieldType::Choice, "Alt"), Ok(Value::Choice(5)));
        assert_eq!(read(FieldType::Choice, ""), Ok(Value::Null));
        assert_eq!(read(FieldType::Choice, "Neu"), Err("field.not_an_option"));
        assert_eq!(read(FieldType::Choice, "#4"), Err("field.not_an_option"));
        assert_eq!(
            read(FieldType::MultiChoice, "Erledigt; Offen;; erledigt"),
            Ok(Value::Choices(vec![3, 7]))
        );
        assert_eq!(read(FieldType::MultiChoice, " ; "), Ok(Value::Null));
        assert_eq!(
            read(FieldType::MultiChoice, "Offen; Neu"),
            Err("field.not_an_option")
        );
        assert_eq!(Value::Choice(3).show(&with), "Erledigt");
        assert_eq!(Value::Choice(99).show(&with), "#99");
        // Shown in the order of the options, and read back the same.
        let shown = Value::Choices(vec![3, 5, 7]).show(&with);
        assert_eq!(shown, "Offen; Erledigt; Alt");
        assert_eq!(
            read(FieldType::MultiChoice, &shown),
            Ok(Value::Choices(vec![3, 5, 7]))
        );
        // An option on offer wins over an archived one of the same name.
        let twice = [option(1, "A", "A", true), option(2, "A", "A", false)];
        assert_eq!(
            Value::read(FieldType::Choice, "A", &reading(&twice, &[])),
            Ok(Value::Choice(2))
        );
    }

    #[test]
    fn a_member_is_read_by_address_or_by_a_name_no_one_else_has() {
        let id = |n: u128| Uuid::from_u128(n);
        let people = [
            Person {
                id: id(1),
                name: "Ada".into(),
                email: "ada@example.org".into(),
            },
            Person {
                id: id(2),
                name: "Kim".into(),
                email: "kim@example.org".into(),
            },
            Person {
                id: id(3),
                name: "Kim".into(),
                email: "kim2@example.org".into(),
            },
        ];
        let with = reading(&[], &people);
        let read = |text: &str| Value::read(FieldType::User, text, &with);
        assert_eq!(read("ADA@example.org"), Ok(Value::User(id(1))));
        assert_eq!(read("ada"), Ok(Value::User(id(1))));
        assert_eq!(read("Kim"), Err("field.not_a_member"));
        assert_eq!(read(&id(9).to_string()), Ok(Value::User(id(9))));
        assert_eq!(read("nobody"), Err("field.not_a_member"));
        assert_eq!(Value::User(id(1)).show(&with), "Ada");
        assert!(!Value::User(id(9)).show(&with).is_empty());
    }

    #[test]
    fn options_and_users_have_a_canonical_form() {
        for (ty, json) in [
            (FieldType::Choice, json!(4)),
            (FieldType::MultiChoice, json!([2, 9])),
            (
                FieldType::User,
                json!("00000000-0000-4000-8000-000000000001"),
            ),
            (FieldType::Email, json!("ada@example.org")),
            (FieldType::Phone, json!("030 1234")),
        ] {
            let value = Value::from_json(ty, &json).unwrap();
            assert_eq!(value.to_json(), json, "{json}");
            assert_eq!(value.check(ty), Ok(()), "{json}");
        }
        assert_eq!(
            Value::from_json(FieldType::MultiChoice, &json!([9, 2, 9])),
            Ok(Value::Choices(vec![2, 9]))
        );
        assert_eq!(
            Value::from_json(FieldType::MultiChoice, &json!([])),
            Ok(Value::Null)
        );
        for (ty, json, code) in [
            (FieldType::Choice, json!("4"), "field.not_an_option"),
            (FieldType::Choice, json!(0), "field.not_an_option"),
            (FieldType::Choice, json!(1.5), "field.not_an_option"),
            (FieldType::MultiChoice, json!(4), "field.not_an_option"),
            (
                FieldType::MultiChoice,
                json!([1, "2"]),
                "field.not_an_option",
            ),
            (FieldType::User, json!("ada"), "field.not_a_member"),
            (FieldType::User, json!(1), "field.not_a_member"),
            (FieldType::Email, json!(1), "field.not_an_email"),
        ] {
            assert_eq!(Value::from_json(ty, &json), Err(code), "{json}");
        }
        for (ty, value) in [
            (FieldType::MultiChoice, Value::Choices(vec![])),
            (FieldType::MultiChoice, Value::Choices(vec![2, 2])),
            (FieldType::MultiChoice, Value::Choices(vec![3, 2])),
            (FieldType::Choice, Value::Choices(vec![1])),
            (FieldType::User, Value::Text("x".into())),
        ] {
            assert_eq!(
                value.check(ty),
                Err("field.wrong_kind_of_value"),
                "{value:?}"
            );
        }
    }

    #[test]
    fn a_link_is_shown_by_its_label_and_typed_by_number_or_label() {
        let links = [
            (7, "Bolt".to_string()),
            (9, "Nut".to_string()),
            (10, "nut".to_string()),
            (11, String::new()),
        ];
        let with = Reading {
            links: &links,
            ..reading(&[], &[])
        };
        let read = |text: &str| Value::read(FieldType::LinkOne, text, &with);
        assert_eq!(read("#7"), Ok(Value::Link(7)));
        assert_eq!(read("#99"), Ok(Value::Link(99)));
        assert_eq!(read("bolt"), Ok(Value::Link(7)));
        assert_eq!(read("Nut"), Err("field.link_missing"));
        assert_eq!(read("#0"), Err("field.link_missing"));
        assert_eq!(read("Screw"), Err("field.link_missing"));
        assert_eq!(read(" "), Ok(Value::Null));
        assert_eq!(Value::Link(7).show(&with), "Bolt");
        assert_eq!(Value::Link(11).show(&with), "#11");
        assert_eq!(Value::Link(99).show(&with), "#99");
        assert_eq!(
            Value::from_json(FieldType::LinkOne, &json!(7)),
            Ok(Value::Link(7))
        );
        assert_eq!(Value::Link(7).to_json(), json!(7));
        assert_eq!(Value::Link(7).check(FieldType::LinkOne), Ok(()));
        assert_eq!(
            Value::from_json(FieldType::LinkOne, &json!("7")),
            Err("field.link_missing")
        );
        assert_eq!(
            Value::Link(7).check(FieldType::Number),
            Err("field.wrong_kind_of_value")
        );
    }

    #[test]
    fn a_file_is_the_number_of_its_document_and_shown_by_its_name() {
        let files = vec![(7, "plan.pdf".to_string())];
        let with = Reading {
            files: &files,
            ..reading(&[], &[])
        };
        let read = |text: &str| Value::read(FieldType::File, text, &with);
        assert_eq!(read("7"), Ok(Value::File(7)));
        assert_eq!(read(" #12 "), Ok(Value::File(12)));
        assert_eq!(read(""), Ok(Value::Null));
        // A name is not a way to get at a file.
        assert_eq!(read("plan.pdf"), Err("field.file_missing"));
        assert_eq!(read("0"), Err("field.file_missing"));
        assert_eq!(Value::File(7).show(&with), "plan.pdf");
        assert_eq!(Value::File(8).show(&with), "#8");
        assert_eq!(
            Value::from_json(FieldType::File, &json!(7)),
            Ok(Value::File(7))
        );
        assert_eq!(
            Value::from_json(FieldType::File, &json!("7")),
            Err("field.file_missing")
        );
        assert_eq!(Value::File(7).to_json(), json!(7));
        assert_eq!(Value::File(7).check(FieldType::File), Ok(()));
        assert!(Value::File(7).check(FieldType::LinkOne).is_err());
    }

    #[test]
    fn several_files_keep_their_order_and_none_comes_twice() {
        let names = vec![(7, "plan.pdf".to_string()), (3, "photo.jpg".to_string())];
        let with = Reading {
            files: &names,
            ..reading(&[], &[])
        };
        let read = |text: &str| Value::read(FieldType::Files, text, &with);
        assert_eq!(read("7; #3; 7"), Ok(Value::Files(vec![7, 3])));
        assert_eq!(read(" ; "), Ok(Value::Null));
        assert_eq!(read("7; plan"), Err("field.file_missing"));
        assert_eq!(read("0"), Err("field.file_missing"));
        let many: Vec<String> = (1..=FILES_MAX as i64 + 1).map(|n| n.to_string()).collect();
        assert_eq!(read(&many.join(";")), Err("field.too_many_files"));
        let value = Value::Files(vec![7, 3, 9]);
        assert_eq!(value.show(&with), "plan.pdf; photo.jpg; #9");
        assert_eq!(value.to_json(), json!([7, 3, 9]));
        assert_eq!(
            Value::from_json(FieldType::Files, &json!([7, 3, 7])),
            Ok(Value::Files(vec![7, 3]))
        );
        assert_eq!(
            Value::from_json(FieldType::Files, &json!([])),
            Ok(Value::Null)
        );
        assert_eq!(
            Value::from_json(FieldType::Files, &json!(7)),
            Err("field.file_missing")
        );
        assert_eq!(value.check(FieldType::Files), Ok(()));
        assert!(Value::Files(vec![7, 7]).check(FieldType::Files).is_err());
        assert!(Value::Files(vec![]).check(FieldType::Files).is_err());
        assert!(value.check(FieldType::File).is_err());
    }

    #[test]
    fn a_location_is_an_address_a_point_or_both() {
        let read = |text: &str| Value::from_text(FieldType::Location, text, De, berlin());
        let at = |address: Option<&str>, point: Option<(f64, f64)>| {
            Value::Location(Place {
                address: address.map(str::to_string),
                point: point.map(|(lat, lon)| Point { lat, lon }),
            })
        };
        // The text form: address, point, both — and back.
        assert_eq!(
            read("  Marienplatz   1,  München "),
            Ok(at(Some("Marienplatz 1, München"), None))
        );
        assert_eq!(
            read("48.137154, 11.576124"),
            Ok(at(None, Some((48.137154, 11.576124))))
        );
        let both = at(Some("Marienplatz 1"), Some((48.137154, -11.5)));
        assert_eq!(read("Marienplatz 1 (48.137154, -11.5)"), Ok(both.clone()));
        assert_eq!(
            both.to_text(De, berlin()),
            "Marienplatz 1 (48.137154, -11.5)"
        );
        assert_eq!(read(&both.to_text(En, berlin())), Ok(both.clone()));
        // Brackets that are no point stay in the address.
        assert_eq!(read("Hall (north)"), Ok(at(Some("Hall (north)"), None)));
        assert_eq!(read("91, 11"), Err("field.not_coordinates"));
        assert_eq!(read("Somewhere (48, 181)"), Err("field.not_coordinates"));
        assert_eq!(read(""), Ok(Value::Null));

        // The form: three inputs; a comma for the point is understood.
        assert_eq!(
            location("", "48,5", " 11 "),
            Ok(at(None, Some((48.5, 11.0))))
        );
        assert_eq!(location(" ", "", ""), Ok(Value::Null));
        assert_eq!(
            location("x", "48.1", ""),
            Err("field.coordinates_incomplete")
        );
        for bad in ["NaN", "inf", "1e3", "4 8", "--1", "48.1.2", "-"] {
            assert_eq!(
                location("", bad, "11"),
                Err("field.not_coordinates"),
                "{bad}"
            );
        }
        assert_eq!(
            location("", "-90", "180"),
            Ok(at(None, Some((-90.0, 180.0))))
        );
        assert_eq!(location("", "-90.0001", "0"), Err("field.not_coordinates"));
        assert_eq!(
            location(&"x".repeat(ADDRESS_MAX + 1), "", ""),
            Err("field.too_long")
        );

        // The canonical form is what PostgreSQL makes of the column.
        assert_eq!(
            both.to_json(),
            json!({"address": "Marienplatz 1", "lat": 48.137154, "lon": -11.5})
        );
        let json = |j| Value::from_json(FieldType::Location, &j);
        assert_eq!(json(both.to_json()), Ok(both.clone()));
        assert_eq!(
            json(json!({"address": "A", "lat": null, "lon": null})),
            Ok(at(Some("A"), None))
        );
        assert_eq!(
            json(json!({"lat": 1, "lon": 2})),
            Ok(at(None, Some((1.0, 2.0))))
        );
        assert_eq!(json(json!({})), Ok(Value::Null));
        assert_eq!(json(json!({"lat": 1})), Err("field.coordinates_incomplete"));
        assert_eq!(
            json(json!({"lat": "1", "lon": 2})),
            Err("field.not_coordinates")
        );
        assert_eq!(
            json(json!({"lat": 1, "lon": 2, "x": 3})),
            Err("field.not_a_location")
        );
        assert_eq!(json(json!("Marienplatz")), Err("field.not_a_location"));

        // Built in code: checked as it would have been read.
        assert!(both.check(FieldType::Location).is_ok());
        assert!(at(None, None).check(FieldType::Location).is_err());
        assert!(
            at(None, Some((f64::NAN, 0.0)))
                .check(FieldType::Location)
                .is_err()
        );
        assert!(
            at(Some(" padded "), None)
                .check(FieldType::Location)
                .is_err()
        );
        assert!(both.check(FieldType::Text).is_err());
    }
}
