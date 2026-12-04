// SPDX-License-Identifier: MIT OR Apache-2.0

//! The expression AST, version 1 (ADR 3): the shape of filters, visibility
//! and permission conditions as they are stored, and the evaluator that
//! decides one for a record in memory.
//!
//! The shape is frozen (`docs/spec/expression-ast-v1.schema.json`); nodes
//! may be added, existing ones do not change their meaning. The SQL
//! compiler lives in `no50kyear-query`; both are held to the same vectors
//! (`docs/spec/expression-ast-v1.vectors.json`).
//!
//! Semantics are two-valued. An empty operand never makes a result "unknown":
//! - `eq`: true if both sides are empty or both are equal; `ne` is its negation.
//! - `lt` / `le` / `gt` / `ge` / `in` and the text tests: false if the tested operand is empty.
//! - `linked`: false if the link is empty or the target is not visible.

use crate::catalog::FieldType as CatalogType;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::fmt;

/// Why an expression cannot be evaluated or compiled: it is not well
/// formed for the tables it is about. The text is for logs and tests; a
/// user is told that the condition is not valid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mistake(pub String);

impl fmt::Display for Mistake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Mistake {}

pub type Result<T> = std::result::Result<T, Mistake>;

macro_rules! mistake {
    ($($arg:tt)*) => { $crate::expr::Mistake(format!($($arg)*)) };
}
macro_rules! bail {
    ($($arg:tt)*) => { return Err($crate::expr::Mistake(format!($($arg)*))) };
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ty {
    Text,
    Number,
    Bool,
    Date,
    Time,
    Datetime,
    User,
    /// Id of a choice option.
    Choice,
    /// Set of choice option ids; fields only, no literal.
    Multi,
    /// Id of a linked record.
    Link,
    /// A location (address and point); fields only, no literal, and only
    /// `is_empty` asks anything of it.
    Location,
    /// An appointment (a start and a later end); fields only, no literal:
    /// `is_empty`, `start_of` and `end_of` ask something of it.
    Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Day,
    Week,
    Month,
    Quarter,
    Year,
}

fn zero(n: &i64) -> bool {
    *n == 0
}

fn no(b: &bool) -> bool {
    !*b
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Expr {
    And {
        args: Vec<Expr>,
    },
    Or {
        args: Vec<Expr>,
    },
    Not {
        arg: Box<Expr>,
    },
    Eq {
        left: Box<Expr>,
        right: Box<Expr>,
        #[serde(default, skip_serializing_if = "no")]
        ci: bool,
    },
    Ne {
        left: Box<Expr>,
        right: Box<Expr>,
        #[serde(default, skip_serializing_if = "no")]
        ci: bool,
    },
    Lt {
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Le {
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Gt {
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Ge {
        left: Box<Expr>,
        right: Box<Expr>,
    },
    In {
        value: Box<Expr>,
        list: Vec<Expr>,
        #[serde(default, skip_serializing_if = "no")]
        ci: bool,
    },
    /// Text tests; `right` is a text literal.
    Contains {
        left: Box<Expr>,
        right: Box<Expr>,
        #[serde(default, skip_serializing_if = "no")]
        ci: bool,
    },
    StartsWith {
        left: Box<Expr>,
        right: Box<Expr>,
        #[serde(default, skip_serializing_if = "no")]
        ci: bool,
    },
    EndsWith {
        left: Box<Expr>,
        right: Box<Expr>,
        #[serde(default, skip_serializing_if = "no")]
        ci: bool,
    },
    /// Multi-choice field shares at least one option with the list.
    HasAny {
        value: Box<Expr>,
        list: Vec<Expr>,
    },
    /// Multi-choice field holds every option of the list.
    HasAll {
        value: Box<Expr>,
        list: Vec<Expr>,
    },
    IsEmpty {
        arg: Box<Expr>,
    },
    Field {
        name: String,
    },
    Lit {
        #[serde(rename = "type")]
        ty: Ty,
        value: Value,
    },
    CurrentUser,
    HasRole {
        roles: Vec<String>,
    },
    Today {
        #[serde(default, skip_serializing_if = "zero")]
        offset_days: i64,
    },
    /// The current instant, supplied by the context.
    Now {
        #[serde(default, skip_serializing_if = "zero")]
        offset_minutes: i64,
    },
    /// Date plus n units; month and year steps clamp to the end of the month.
    DateAdd {
        arg: Box<Expr>,
        n: i64,
        unit: Unit,
    },
    /// First day of the week (Monday), month, quarter or year of a date.
    DateStart {
        arg: Box<Expr>,
        unit: Unit,
    },
    /// Calendar date of an instant in the user's time zone.
    DateOf {
        arg: Box<Expr>,
    },
    /// The start of an appointment, an instant (added with plan 5.2).
    StartOf {
        arg: Box<Expr>,
    },
    /// The end of an appointment, an instant that is not part of it.
    EndOf {
        arg: Box<Expr>,
    },
    /// One hop over a link-one field: the linked record exists and satisfies `where`.
    Linked {
        via: String,
        #[serde(rename = "where")]
        cond: Box<Expr>,
    },
    /// The reverse hop: at least one visible record of `table` whose link-one
    /// field `via` points here satisfies `where`.
    AnyLinking {
        table: String,
        via: String,
        #[serde(rename = "where")]
        cond: Box<Expr>,
    },
    /// Always, or never.
    Const {
        value: bool,
    },
    // Formulas (plan 5.3, ADR 3 "Not in v1, designed to fit"): value nodes.
    // An empty operand gives an empty result.
    Add {
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Sub {
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Mul {
        left: Box<Expr>,
        right: Box<Expr>,
    },
    /// Cut after `decimal::DIV_PLACES` places toward zero; by zero: empty.
    Div {
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Neg {
        arg: Box<Expr>,
    },
    /// Half away from zero, to 0 … 10 places.
    Round {
        arg: Box<Expr>,
        digits: u8,
    },
    /// Texts one after the other; empty parts are skipped, all empty is empty.
    Concat {
        args: Vec<Expr>,
    },
    /// `then` where the condition holds, `else` where it does not; both of one type.
    If {
        cond: Box<Expr>,
        then: Box<Expr>,
        #[serde(rename = "else")]
        otherwise: Box<Expr>,
    },
    /// The first argument that has a value; all of one type.
    Coalesce {
        args: Vec<Expr>,
    },
}

impl Ty {
    /// The type a field of the catalog has in expressions; None for fields
    /// that cannot stand in one (lists of links, files).
    pub fn of(ty: CatalogType) -> Option<Ty> {
        Some(match ty {
            CatalogType::Text
            | CatalogType::Multiline
            | CatalogType::Email
            | CatalogType::Phone
            | CatalogType::Url
            | CatalogType::Color
            | CatalogType::Icon => Ty::Text,
            CatalogType::Number => Ty::Number,
            CatalogType::Bool => Ty::Bool,
            CatalogType::Date => Ty::Date,
            CatalogType::Time => Ty::Time,
            CatalogType::Datetime => Ty::Datetime,
            CatalogType::User => Ty::User,
            CatalogType::Choice => Ty::Choice,
            CatalogType::MultiChoice => Ty::Multi,
            CatalogType::LinkOne => Ty::Link,
            CatalogType::Location => Ty::Location,
            CatalogType::Appointment => Ty::Span,
            _ => return None,
        })
    }
}

// ---------------------------------------------------------------- literals

pub fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.chars().enumerate().all(|(i, c)| {
            if [8, 13, 18, 23].contains(&i) {
                c == '-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

pub fn is_date(s: &str) -> bool {
    s.len() == 10 && civil_to_days(s).is_some()
}

fn digits(s: &str, range: std::ops::RangeInclusive<u32>) -> bool {
    s.len() == 2
        && s.parse::<u32>().is_ok_and(|n| range.contains(&n))
        && s.bytes().all(|b| b.is_ascii_digit())
}

/// HH:MM:SS
pub fn is_time(s: &str) -> bool {
    let p: Vec<&str> = s.split(':').collect();
    s.len() == 8
        && p.len() == 3
        && digits(p[0], 0..=23)
        && digits(p[1], 0..=59)
        && digits(p[2], 0..=59)
}

/// YYYY-MM-DDTHH:MM:SSZ — UTC, second precision, nothing else.
pub fn is_datetime(s: &str) -> bool {
    // ASCII first: the parts below are cut by byte (a letter of two bytes
    // inside the time panicked — found by fuzzing, PROGRESS Q159 a).
    s.len() == 20
        && s.is_ascii()
        && is_date(&s[..10])
        && &s[10..11] == "T"
        && is_time(&s[11..19])
        && s.ends_with('Z')
}

/// Canonical decimal: optional minus, digits, optional fraction. No exponent.
pub fn is_decimal(s: &str) -> bool {
    let body = s.strip_prefix('-').unwrap_or(s);
    let (int, frac) = body
        .split_once('.')
        .map_or((body, None), |(i, f)| (i, Some(f)));
    let all = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    all(int) && frac.is_none_or(all) && s.len() <= 40
}

// ---------------------------------------------------------------- the evaluator

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Record {
    pub fields: HashMap<String, Value>,
    /// Link-one field → the linked record, if it exists and is visible.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub linked: HashMap<String, Option<Box<Record>>>,
    /// "table.via" → the visible records of `table` whose `via` points here.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub linking: HashMap<String, Vec<Record>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Ctx {
    pub user: String,
    pub roles: Vec<String>,
    pub today: String,
    pub now: String,
    pub tz: String,
}

/// Field types per table: what the evaluators need to know of the catalog.
pub type Types = HashMap<String, HashMap<String, FieldType>>;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FieldType {
    #[serde(rename = "type")]
    pub ty: Ty,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

/// Days since 1970-01-01 for an ISO date, if valid.
pub fn civil_to_days(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' || !s.is_ascii() {
        return None;
    }
    let (y, m, d): (i64, i64, i64) = (
        s[0..4].parse().ok()?,
        s[5..7].parse().ok()?,
        s[8..10].parse().ok()?,
    );
    if !(1..=12).contains(&m) || d < 1 || d > days_in_month(y, m) {
        return None;
    }
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146097 + doe - 719468)
}

fn days_in_month(y: i64, m: i64) -> i64 {
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ][(m - 1) as usize]
}

fn ymd(s: &str) -> Option<(i64, i64, i64)> {
    civil_to_days(s)?;
    Some((
        s[0..4].parse().ok()?,
        s[5..7].parse().ok()?,
        s[8..10].parse().ok()?,
    ))
}

pub fn days_to_civil(z: i64) -> String {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

/// Month steps keep the day and clamp it to the length of the target month.
fn add_months(s: &str, n: i64) -> Option<String> {
    let (y, m, d) = ymd(s)?;
    let total = y * 12 + (m - 1) + n;
    let (y2, m2) = (total.div_euclid(12), total.rem_euclid(12) + 1);
    Some(format!(
        "{y2:04}-{m2:02}-{:02}",
        d.min(days_in_month(y2, m2))
    ))
}

fn date_add(s: &str, n: i64, unit: Unit) -> Option<String> {
    match unit {
        Unit::Day => Some(days_to_civil(civil_to_days(s)? + n)),
        Unit::Week => Some(days_to_civil(civil_to_days(s)? + 7 * n)),
        Unit::Month => add_months(s, n),
        Unit::Quarter => add_months(s, 3 * n),
        Unit::Year => add_months(s, 12 * n),
    }
}

fn date_start(s: &str, unit: Unit) -> Option<String> {
    let (y, m, _) = ymd(s)?;
    Some(match unit {
        Unit::Day => return None,
        Unit::Week => {
            let days = civil_to_days(s)?;
            days_to_civil(days - (days + 3).rem_euclid(7)) // 1970-01-01 was a Thursday
        }
        Unit::Month => format!("{y:04}-{m:02}-01"),
        Unit::Quarter => format!("{y:04}-{:02}-01", (m - 1) / 3 * 3 + 1),
        Unit::Year => format!("{y:04}-01-01"),
    })
}

fn parse_instant(s: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    if !is_datetime(s) {
        return None;
    }
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.with_timezone(&chrono::Utc))
}

/// Exact comparison of canonical decimals.
pub fn decimal_cmp(a: &str, b: &str) -> Ordering {
    fn parts(s: &str) -> (bool, &str, &str) {
        let (neg, body) = s.strip_prefix('-').map_or((false, s), |b| (true, b));
        let (int, frac) = body.split_once('.').unwrap_or((body, ""));
        let (int, frac) = (int.trim_start_matches('0'), frac.trim_end_matches('0'));
        (neg && !(int.is_empty() && frac.is_empty()), int, frac)
    }
    let ((an, ai, af), (bn, bi, bf)) = (parts(a), parts(b));
    let magnitude = ai
        .len()
        .cmp(&bi.len())
        .then_with(|| ai.cmp(bi))
        .then_with(|| af.cmp(bf));
    match (an, bn) {
        (false, false) => magnitude,
        (true, true) => magnitude.reverse(),
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
    }
}

pub struct Eval<'a> {
    pub types: &'a Types,
    pub ctx: &'a Ctx,
}

type Typed = (Ty, Value);

impl Eval<'_> {
    fn value(&self, e: &Expr, rec: &Record, table: &str) -> Result<Typed> {
        Ok(match e {
            Expr::Field { name } => {
                let ty = self
                    .types
                    .get(table)
                    .and_then(|t| t.get(name))
                    .ok_or_else(|| mistake!("unknown field {table}.{name}"))?
                    .ty;
                (ty, rec.fields.get(name).cloned().unwrap_or(Value::Null))
            }
            Expr::Lit { ty, value } => (*ty, value.clone()),
            Expr::CurrentUser => (Ty::User, Value::String(self.ctx.user.clone())),
            Expr::Today { offset_days } => {
                let d = civil_to_days(&self.ctx.today).ok_or_else(|| mistake!("bad today"))?;
                (Ty::Date, Value::String(days_to_civil(d + offset_days)))
            }
            Expr::Now { offset_minutes } => {
                let t = parse_instant(&self.ctx.now).ok_or_else(|| mistake!("bad now"))?
                    + chrono::Duration::minutes(*offset_minutes);
                (
                    Ty::Datetime,
                    Value::String(t.format("%Y-%m-%dT%H:%M:%SZ").to_string()),
                )
            }
            Expr::DateAdd { arg, n, unit } => {
                let v = self
                    .date(arg, rec, table)?
                    .and_then(|d| date_add(&d, *n, *unit));
                (Ty::Date, v.map_or(Value::Null, Value::String))
            }
            Expr::DateStart { arg, unit } => {
                if *unit == Unit::Day {
                    bail!("date_start needs week, month, quarter or year");
                }
                let v = self
                    .date(arg, rec, table)?
                    .and_then(|d| date_start(&d, *unit));
                (Ty::Date, v.map_or(Value::Null, Value::String))
            }
            Expr::DateOf { arg } => {
                let (ty, v) = self.value(arg, rec, table)?;
                if ty != Ty::Datetime {
                    bail!("date_of needs a date-time");
                }
                let tz: chrono_tz::Tz =
                    self.ctx.tz.parse().map_err(|_| mistake!("bad time zone"))?;
                let d = v
                    .as_str()
                    .and_then(parse_instant)
                    .map(|t| t.with_timezone(&tz).date_naive().to_string());
                (Ty::Date, d.map_or(Value::Null, Value::String))
            }
            Expr::Add { left, right }
            | Expr::Sub { left, right }
            | Expr::Mul { left, right }
            | Expr::Div { left, right } => {
                let a = self.number(left, rec, table)?;
                let b = self.number(right, rec, table)?;
                let f = match e {
                    Expr::Add { .. } => crate::decimal::add,
                    Expr::Sub { .. } => crate::decimal::sub,
                    Expr::Mul { .. } => crate::decimal::mul,
                    _ => crate::decimal::div,
                };
                let v = a.zip(b).and_then(|(a, b)| f(&a, &b));
                (Ty::Number, v.map_or(Value::Null, Value::String))
            }
            Expr::Neg { arg } => {
                let v = self
                    .number(arg, rec, table)?
                    .and_then(|a| crate::decimal::neg(&a));
                (Ty::Number, v.map_or(Value::Null, Value::String))
            }
            Expr::Round { arg, digits } => {
                if *digits > 10 {
                    bail!("round to 0 … 10 places");
                }
                let v = self
                    .number(arg, rec, table)?
                    .and_then(|a| crate::decimal::round(&a, usize::from(*digits)));
                (Ty::Number, v.map_or(Value::Null, Value::String))
            }
            Expr::Concat { args } => {
                let mut out = String::new();
                for a in args {
                    let (ty, v) = self.value(a, rec, table)?;
                    if ty != Ty::Text {
                        bail!("concat needs text");
                    }
                    if let Some(s) = v.as_str() {
                        out.push_str(s);
                    }
                }
                (
                    Ty::Text,
                    if out.is_empty() {
                        Value::Null
                    } else {
                        Value::String(out)
                    },
                )
            }
            Expr::If {
                cond,
                then,
                otherwise,
            } => {
                let (a, b) = (
                    self.value(then, rec, table)?,
                    self.value(otherwise, rec, table)?,
                );
                if a.0 != b.0 || matches!(a.0, Ty::Multi | Ty::Location | Ty::Span) {
                    bail!("if: both branches of one type");
                }
                if self.eval(cond, rec, table)? { a } else { b }
            }
            Expr::Coalesce { args } => {
                let mut found: Option<Typed> = None;
                let mut ty: Option<Ty> = None;
                for a in args {
                    let (t, v) = self.value(a, rec, table)?;
                    if ty.is_some_and(|known| known != t)
                        || matches!(t, Ty::Multi | Ty::Location | Ty::Span)
                    {
                        bail!("coalesce: arguments of one type");
                    }
                    ty = Some(t);
                    if found.is_none() && !v.is_null() {
                        found = Some((t, v));
                    }
                }
                let ty = ty.ok_or_else(|| mistake!("coalesce needs arguments"))?;
                found.unwrap_or((ty, Value::Null))
            }
            Expr::StartOf { arg } | Expr::EndOf { arg } => {
                let (ty, v) = self.value(arg, rec, table)?;
                if ty != Ty::Span {
                    bail!("start_of and end_of need an appointment");
                }
                let key = if matches!(e, Expr::StartOf { .. }) {
                    "start"
                } else {
                    "end"
                };
                let t = v
                    .get(key)
                    .and_then(Value::as_str)
                    .and_then(parse_instant)
                    .map(|t| t.format("%Y-%m-%dT%H:%M:%SZ").to_string());
                (Ty::Datetime, t.map_or(Value::Null, Value::String))
            }
            other => bail!("{other:?} is not a value"),
        })
    }

    fn number(&self, arg: &Expr, rec: &Record, table: &str) -> Result<Option<String>> {
        let (ty, v) = self.value(arg, rec, table)?;
        if ty != Ty::Number {
            bail!("arithmetic on {ty:?}");
        }
        Ok(v.as_str().map(str::to_string))
    }

    fn date(&self, arg: &Expr, rec: &Record, table: &str) -> Result<Option<String>> {
        let (ty, v) = self.value(arg, rec, table)?;
        if ty != Ty::Date {
            bail!("date function on {ty:?}");
        }
        Ok(v.as_str().map(str::to_string))
    }

    /// Both values, type-checked; text lower-cased if asked.
    fn pair(
        &self,
        l: &Expr,
        r: &Expr,
        ci: bool,
        rec: &Record,
        table: &str,
    ) -> Result<(Ty, Value, Value)> {
        let ((lt, lv), (rt, rv)) = (self.value(l, rec, table)?, self.value(r, rec, table)?);
        if lt != rt || matches!(lt, Ty::Multi | Ty::Location | Ty::Span) || (ci && lt != Ty::Text) {
            bail!("bad comparison: {lt:?} vs {rt:?}");
        }
        Ok(if ci {
            (lt, fold(lv), fold(rv))
        } else {
            (lt, lv, rv)
        })
    }

    fn ord(&self, l: &Expr, r: &Expr, ok: &[Ordering], rec: &Record, table: &str) -> Result<bool> {
        let (ty, l, r) = self.pair(l, r, false, rec, table)?;
        if !matches!(ty, Ty::Number | Ty::Date | Ty::Time | Ty::Datetime) {
            bail!("ordering comparison on {ty:?}");
        }
        Ok(match (l.as_str(), r.as_str()) {
            (Some(a), Some(b)) => ok.contains(&if ty == Ty::Number {
                decimal_cmp(a, b)
            } else {
                a.cmp(b)
            }),
            _ => false,
        })
    }

    fn text_test(
        &self,
        l: &Expr,
        r: &Expr,
        ci: bool,
        rec: &Record,
        table: &str,
        f: fn(&str, &str) -> bool,
    ) -> Result<bool> {
        if !matches!(r, Expr::Lit { ty: Ty::Text, value: Value::String(s) } if !s.is_empty()) {
            bail!("text test needs a non-empty text literal on the right");
        }
        let (ty, l, r) = self.pair(l, r, ci, rec, table)?;
        if ty != Ty::Text {
            bail!("text test on {ty:?}");
        }
        Ok(match (l.as_str(), r.as_str()) {
            (Some(a), Some(b)) => f(a, b),
            _ => false,
        })
    }

    fn options(
        &self,
        value: &Expr,
        list: &[Expr],
        rec: &Record,
        table: &str,
    ) -> Result<(Option<Vec<i64>>, Vec<i64>)> {
        let (ty, v) = self.value(value, rec, table)?;
        if ty != Ty::Multi {
            bail!("has_any / has_all need a multi-choice field");
        }
        let mut want = vec![];
        for l in list {
            match l {
                Expr::Lit {
                    ty: Ty::Choice,
                    value,
                } => want.push(value.as_i64().ok_or_else(|| mistake!("bad choice"))?),
                _ => bail!("has_any / has_all need choice literals"),
            }
        }
        Ok((
            v.as_array()
                .map(|a| a.iter().filter_map(Value::as_i64).collect()),
            want,
        ))
    }

    /// The value of an expression for a record, with its type: a value
    /// node, or a condition as a yes / no (plan 6.1: what an automation
    /// writes).
    pub fn value_of(&self, e: &Expr, rec: &Record, table: &str) -> Result<(Ty, Value)> {
        self.value(e, rec, table).or_else(|first| {
            self.eval(e, rec, table)
                .map(|b| (Ty::Bool, Value::Bool(b)))
                .map_err(|_| first)
        })
    }

    pub fn eval(&self, e: &Expr, rec: &Record, table: &str) -> Result<bool> {
        use Ordering::*;
        Ok(match e {
            Expr::Const { value } => *value,
            Expr::And { args } => {
                for a in args {
                    if !self.eval(a, rec, table)? {
                        return Ok(false);
                    }
                }
                true
            }
            Expr::Or { args } => {
                for a in args {
                    if self.eval(a, rec, table)? {
                        return Ok(true);
                    }
                }
                false
            }
            Expr::Not { arg } => !self.eval(arg, rec, table)?,
            Expr::Eq { left, right, ci } => {
                let (ty, l, r) = self.pair(left, right, *ci, rec, table)?;
                same(ty, &l, &r)
            }
            Expr::Ne { left, right, ci } => {
                let (ty, l, r) = self.pair(left, right, *ci, rec, table)?;
                !same(ty, &l, &r)
            }
            Expr::Lt { left, right } => self.ord(left, right, &[Less], rec, table)?,
            Expr::Le { left, right } => self.ord(left, right, &[Less, Equal], rec, table)?,
            Expr::Gt { left, right } => self.ord(left, right, &[Greater], rec, table)?,
            Expr::Ge { left, right } => self.ord(left, right, &[Greater, Equal], rec, table)?,
            Expr::Contains { left, right, ci } => {
                self.text_test(left, right, *ci, rec, table, |a, b| a.contains(b))?
            }
            Expr::StartsWith { left, right, ci } => {
                self.text_test(left, right, *ci, rec, table, |a, b| a.starts_with(b))?
            }
            Expr::EndsWith { left, right, ci } => {
                self.text_test(left, right, *ci, rec, table, |a, b| a.ends_with(b))?
            }
            Expr::In { value, list, ci } => {
                let mut hit = false;
                for l in list {
                    let (ty, v, item) = self.pair(value, l, *ci, rec, table)?;
                    if ty == Ty::Bool || !matches!(l, Expr::Lit { .. }) {
                        bail!("bad in-list");
                    }
                    hit |= !v.is_null() && same(ty, &v, &item);
                }
                // Type errors must not depend on the list being empty.
                let (ty, _) = self.value(value, rec, table)?;
                if matches!(ty, Ty::Multi | Ty::Bool | Ty::Location | Ty::Span)
                    || (*ci && ty != Ty::Text)
                {
                    bail!("in-list on {ty:?}");
                }
                hit
            }
            Expr::HasAny { value, list } => {
                let (have, want) = self.options(value, list, rec, table)?;
                have.is_some_and(|h| want.iter().any(|w| h.contains(w)))
            }
            Expr::HasAll { value, list } => {
                let (have, want) = self.options(value, list, rec, table)?;
                want.is_empty() || have.is_some_and(|h| want.iter().all(|w| h.contains(w)))
            }
            Expr::IsEmpty { arg } => self.value(arg, rec, table)?.1.is_null(),
            Expr::HasRole { roles } => roles.iter().any(|r| self.ctx.roles.contains(r)),
            Expr::Linked { via, cond } => {
                let target = self
                    .types
                    .get(table)
                    .and_then(|t| t.get(via))
                    .and_then(|f| f.target.clone())
                    .ok_or_else(|| mistake!("{via} is not a link"))?;
                match rec.linked.get(via) {
                    Some(Some(r)) => self.eval(cond, r, &target)?,
                    _ => false,
                }
            }
            Expr::AnyLinking {
                table: child,
                via,
                cond,
            } => {
                let mut hit = false;
                for r in rec
                    .linking
                    .get(&format!("{child}.{via}"))
                    .map(Vec::as_slice)
                    .unwrap_or(&[])
                {
                    hit |= self.eval(cond, r, child)?;
                }
                hit
            }
            other => bail!("{other:?} is not a condition"),
        })
    }
}

fn fold(v: Value) -> Value {
    match v {
        Value::String(s) => Value::String(s.to_lowercase()),
        other => other,
    }
}

fn same(ty: Ty, l: &Value, r: &Value) -> bool {
    match (l, r) {
        (Value::Null, Value::Null) => true,
        (Value::Null, _) | (_, Value::Null) => false,
        (Value::String(a), Value::String(b)) if ty == Ty::Number => {
            decimal_cmp(a, b) == Ordering::Equal
        }
        (a, b) => a == b,
    }
}
