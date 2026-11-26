//! Design package D1: expression AST v1, SQL compiler, Rust evaluator. Throwaway code,
//! grown from spikes/s2/src/ast.rs. New in v1: exact decimals, time and date-time,
//! choice / multi-choice / link types, case-insensitive text comparison, contains /
//! starts_with / ends_with, has_any / has_all, the reverse hop any_linking, date units.
//!
//! Semantics are two-valued. An empty operand never makes a result "unknown":
//! - eq: true if both sides are empty or both are equal; ne is its negation.
//! - lt / le / gt / ge / in: false if any operand is empty.
//! - linked: false if the link is empty or the target is not visible.
//!
//! The SQL compiler keeps positive atoms in their plain, indexable form and
//! pushes every negation down to the atoms, where it adds the IS NULL arms.

use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::HashMap;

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

fn no(b: &bool) -> bool {
    !*b
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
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
        #[serde(default)]
        offset_days: i64,
    },
    /// The current instant, supplied by the context.
    Now {
        #[serde(default)]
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
    /// Produced by `simplify`; also usable as "always" / "never".
    Const {
        value: bool,
    },
}

// ---------------------------------------------------------------- schema

#[derive(Clone, Debug)]
pub struct FieldDef {
    pub col: String,
    pub ty: Ty,
    /// Key of the target table in the schema, for link-one fields.
    pub target: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Table {
    pub sql_name: String,
    pub fields: HashMap<String, FieldDef>,
}

impl Table {
    pub fn new(sql_name: &str) -> Self {
        Table {
            sql_name: sql_name.into(),
            fields: HashMap::new(),
        }
    }
    pub fn field(mut self, name: &str, col: &str, ty: Ty) -> Self {
        self.fields.insert(
            name.into(),
            FieldDef {
                col: col.into(),
                ty,
                target: None,
            },
        );
        self
    }
    pub fn link(mut self, name: &str, col: &str, target: &str) -> Self {
        self.fields.insert(
            name.into(),
            FieldDef {
                col: col.into(),
                ty: Ty::Link,
                target: Some(target.into()),
            },
        );
        self
    }
}

pub type Schema = HashMap<String, Table>;

// ---------------------------------------------------------------- SQL compiler

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LinkStrategy {
    /// Correlated: EXISTS (SELECT 1 FROM other x WHERE x.key = col AND cond)
    Exists,
    /// Uncorrelated: col = ANY (ARRAY(SELECT x.key FROM other x WHERE cond))
    Array,
}

pub struct Compiler<'a> {
    pub schema: &'a Schema,
    pub strategy: LinkStrategy,
    /// Test hook: compile `contains` without escaping, to show the suite notices.
    pub broken: bool,
}

struct Val {
    sql: String,
    nullable: bool,
    ty: Ty,
}

pub fn quote_text(s: &str) -> Result<String> {
    if s.contains('\0') {
        bail!("NUL in text literal");
    }
    // standard_conforming_strings = on: only the quote needs doubling.
    Ok(format!("'{}'", s.replace('\'', "''")))
}

fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.chars().enumerate().all(|(i, c)| {
            if [8, 13, 18, 23].contains(&i) {
                c == '-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

fn is_date(s: &str) -> bool {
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
    s.len() == 20
        && s.is_char_boundary(10)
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

fn lower(sql: &str) -> String {
    format!("lower({sql} COLLATE \"pg_unicode_fast\")")
}

fn like_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

impl Compiler<'_> {
    pub fn predicate(&self, e: &Expr, table: &str) -> Result<String> {
        let t = self
            .schema
            .get(table)
            .ok_or_else(|| anyhow!("unknown table {table}"))?;
        // Outer columns are always qualified with the table name. An unqualified
        // `id` inside a subquery would mean the subquery's own table.
        let name = t.sql_name.rsplit('.').next().unwrap_or(&t.sql_name);
        self.pred(e, t, &format!("{name}."), false, false)
    }

    fn lit(&self, ty: Ty, v: &Value) -> Result<String> {
        Ok(match (ty, v) {
            (Ty::Text, Value::String(s)) if !s.is_empty() => quote_text(s)?,
            (Ty::Number, Value::String(s)) if is_decimal(s) => format!("{s}::numeric"),
            (Ty::Bool, Value::Bool(b)) => b.to_string(),
            (Ty::Date, Value::String(s)) if is_date(s) => format!("DATE '{s}'"),
            (Ty::Time, Value::String(s)) if is_time(s) => format!("TIME '{s}'"),
            (Ty::Datetime, Value::String(s)) if is_datetime(s) => format!("TIMESTAMPTZ '{s}'"),
            (Ty::User, Value::String(s)) if is_uuid(s) => format!("'{s}'::uuid"),
            (Ty::Choice, Value::Number(n)) if n.is_i64() => format!("{n}::int4"),
            (Ty::Link, Value::Number(n)) if n.is_i64() => format!("{n}::int8"),
            _ => bail!("literal {v} is not a valid {ty:?}"),
        })
    }

    fn val(&self, e: &Expr, t: &Table, alias: &str) -> Result<Val> {
        Ok(match e {
            Expr::Field { name } => {
                let f = t
                    .fields
                    .get(name)
                    .ok_or_else(|| anyhow!("unknown field {name}"))?;
                Val {
                    sql: format!("{alias}{}", f.col),
                    nullable: true,
                    ty: f.ty,
                }
            }
            Expr::Lit { ty, value } => Val {
                sql: self.lit(*ty, value)?,
                nullable: false,
                ty: *ty,
            },
            Expr::CurrentUser => Val {
                sql: once("nullif(current_setting('no50kyear.user_id', true), '')::uuid"),
                nullable: false,
                ty: Ty::User,
            },
            Expr::Today { offset_days } => Val {
                sql: once(&format!(
                    "(current_setting('no50kyear.today')::date + {offset_days})"
                )),
                nullable: false,
                ty: Ty::Date,
            },
            Expr::Now { offset_minutes } => Val {
                sql: once(&format!(
                    "(current_setting('no50kyear.now')::timestamptz + make_interval(mins => {offset_minutes}))"
                )),
                nullable: false,
                ty: Ty::Datetime,
            },
            Expr::DateAdd { arg, n, unit } => {
                let a = self.date_arg(arg, t, alias)?;
                let step = match unit {
                    Unit::Day => format!("days => {n}"),
                    Unit::Week => format!("weeks => {n}"),
                    Unit::Month => format!("months => {n}"),
                    Unit::Quarter => format!("months => {}", n * 3),
                    Unit::Year => format!("years => {n}"),
                };
                Val {
                    sql: format!("({} + make_interval({step}))::date", a.sql),
                    ..a
                }
            }
            Expr::DateStart { arg, unit } => {
                let a = self.date_arg(arg, t, alias)?;
                let u = match unit {
                    Unit::Day => bail!("date_start needs week, month, quarter or year"),
                    Unit::Week => "week",
                    Unit::Month => "month",
                    Unit::Quarter => "quarter",
                    Unit::Year => "year",
                };
                Val {
                    sql: format!("date_trunc('{u}', {}::timestamp)::date", a.sql),
                    ..a
                }
            }
            Expr::DateOf { arg } => {
                let a = self.val(arg, t, alias)?;
                if a.ty != Ty::Datetime {
                    bail!("date_of needs a date-time");
                }
                Val {
                    sql: format!(
                        "({} AT TIME ZONE {})::date",
                        a.sql,
                        once("current_setting('no50kyear.tz')")
                    ),
                    nullable: a.nullable,
                    ty: Ty::Date,
                }
            }
            other => bail!("{other:?} is not a value"),
        })
    }

    fn date_arg(&self, arg: &Expr, t: &Table, alias: &str) -> Result<Val> {
        let a = self.val(arg, t, alias)?;
        if a.ty != Ty::Date {
            bail!("date function on {:?}", a.ty);
        }
        Ok(a)
    }

    #[allow(clippy::too_many_arguments)]
    fn cmp(
        &self,
        l: &Expr,
        r: &Expr,
        op: &str,
        ci: bool,
        t: &Table,
        alias: &str,
        neg: bool,
    ) -> Result<String> {
        let (mut l, mut r) = (self.val(l, t, alias)?, self.val(r, t, alias)?);
        if l.ty != r.ty {
            bail!("type mismatch: {:?} vs {:?}", l.ty, r.ty);
        }
        if l.ty == Ty::Multi {
            bail!("multi-choice supports has_any, has_all and is_empty only");
        }
        let ordering = !matches!(op, "eq" | "ne");
        if ordering && !matches!(l.ty, Ty::Number | Ty::Date | Ty::Time | Ty::Datetime) {
            bail!("ordering comparison on {:?}", l.ty);
        }
        if ci {
            if l.ty != Ty::Text {
                bail!("ci on {:?}", l.ty);
            }
            l.sql = lower(&l.sql);
            r.sql = lower(&r.sql);
        }
        // Normalise to a positive operator and a negation flag.
        let (op, neg) = if op == "ne" { ("eq", !neg) } else { (op, neg) };
        let nulls: Vec<String> = [&l, &r]
            .iter()
            .filter(|v| v.nullable)
            .map(|v| format!("{} IS NULL", v.sql))
            .collect();
        Ok(match (op, neg) {
            ("eq", false) if l.nullable && r.nullable => {
                format!("({} IS NOT DISTINCT FROM {})", l.sql, r.sql)
            }
            ("eq", false) => format!("{} = {}", l.sql, r.sql),
            ("eq", true) if l.nullable && r.nullable => {
                format!("({} IS DISTINCT FROM {})", l.sql, r.sql)
            }
            ("eq", true) => with_nulls(format!("{} <> {}", l.sql, r.sql), &nulls),
            (o, false) => format!("{} {} {}", l.sql, sql_op(o, false), r.sql),
            (o, true) => with_nulls(format!("{} {} {}", l.sql, sql_op(o, true), r.sql), &nulls),
        })
    }

    /// contains / starts_with / ends_with as LIKE with an escaped literal pattern.
    #[allow(clippy::too_many_arguments)]
    fn like(
        &self,
        l: &Expr,
        r: &Expr,
        pre: &str,
        post: &str,
        ci: bool,
        t: &Table,
        alias: &str,
        neg: bool,
    ) -> Result<String> {
        let l = self.val(l, t, alias)?;
        let Expr::Lit {
            ty: Ty::Text,
            value: Value::String(needle),
        } = r
        else {
            bail!("text test needs a text literal on the right");
        };
        if l.ty != Ty::Text || needle.is_empty() {
            bail!("text test needs a text value and a non-empty literal");
        }
        let body = if self.broken {
            needle.clone()
        } else {
            like_escape(needle)
        };
        let pat = quote_text(&format!("{pre}{body}{post}"))?;
        let (lhs, pat) = if ci {
            (lower(&l.sql), lower(&pat))
        } else {
            (l.sql.clone(), pat)
        };
        Ok(match (neg, l.nullable) {
            (false, _) => format!("{lhs} LIKE {pat}"),
            (true, true) => format!("({lhs} NOT LIKE {pat} OR {} IS NULL)", l.sql),
            (true, false) => format!("{lhs} NOT LIKE {pat}"),
        })
    }

    fn pred(&self, e: &Expr, t: &Table, alias: &str, neg: bool, in_link: bool) -> Result<String> {
        Ok(match e {
            Expr::Const { value } => (*value != neg).to_string(),
            Expr::And { args } | Expr::Or { args } => {
                let is_and = matches!(e, Expr::And { .. }) != neg;
                if args.is_empty() {
                    return Ok(is_and.to_string());
                }
                let parts: Result<Vec<String>> = args
                    .iter()
                    .map(|a| self.pred(a, t, alias, neg, in_link))
                    .collect();
                format!("({})", parts?.join(if is_and { " AND " } else { " OR " }))
            }
            Expr::Not { arg } => self.pred(arg, t, alias, !neg, in_link)?,
            Expr::Eq { left, right, ci } => self.cmp(left, right, "eq", *ci, t, alias, neg)?,
            Expr::Ne { left, right, ci } => self.cmp(left, right, "ne", *ci, t, alias, neg)?,
            Expr::Lt { left, right } => self.cmp(left, right, "lt", false, t, alias, neg)?,
            Expr::Le { left, right } => self.cmp(left, right, "le", false, t, alias, neg)?,
            Expr::Gt { left, right } => self.cmp(left, right, "gt", false, t, alias, neg)?,
            Expr::Ge { left, right } => self.cmp(left, right, "ge", false, t, alias, neg)?,
            Expr::Contains { left, right, ci } => {
                self.like(left, right, "%", "%", *ci, t, alias, neg)?
            }
            Expr::StartsWith { left, right, ci } => {
                self.like(left, right, "", "%", *ci, t, alias, neg)?
            }
            Expr::EndsWith { left, right, ci } => {
                self.like(left, right, "%", "", *ci, t, alias, neg)?
            }
            Expr::In { value, list, ci } => {
                let v = self.val(value, t, alias)?;
                if matches!(v.ty, Ty::Multi | Ty::Bool) || (*ci && v.ty != Ty::Text) {
                    bail!("in-list on {:?}", v.ty);
                }
                let mut items = vec![];
                for l in list {
                    match l {
                        Expr::Lit { ty, value } if *ty == v.ty => {
                            let s = self.lit(*ty, value)?;
                            items.push(if *ci { lower(&s) } else { s });
                        }
                        _ => bail!("in-list needs literals of type {:?}", v.ty),
                    }
                }
                if items.is_empty() {
                    return Ok(neg.to_string());
                }
                let list = items.join(", ");
                let lhs = if *ci { lower(&v.sql) } else { v.sql.clone() };
                if !neg {
                    format!("{lhs} IN ({list})")
                } else if v.nullable {
                    format!("({lhs} NOT IN ({list}) OR {} IS NULL)", v.sql)
                } else {
                    format!("{lhs} NOT IN ({list})")
                }
            }
            Expr::HasAny { value, list } | Expr::HasAll { value, list } => {
                let any = matches!(e, Expr::HasAny { .. });
                let v = self.val(value, t, alias)?;
                if v.ty != Ty::Multi {
                    bail!("has_any / has_all need a multi-choice field");
                }
                let mut items = vec![];
                for l in list {
                    match l {
                        Expr::Lit {
                            ty: Ty::Choice,
                            value,
                        } => items.push(self.lit(Ty::Choice, value)?),
                        _ => bail!("has_any / has_all need choice literals"),
                    }
                }
                if items.is_empty() {
                    // Nothing shared with an empty list; every option of an empty list is held.
                    return Ok((any == neg).to_string());
                }
                let arr = format!("ARRAY[{}]", items.join(", "));
                let test = format!("{} {} {arr}", v.sql, if any { "&&" } else { "@>" });
                if neg {
                    format!("(NOT ({test}) OR {} IS NULL)", v.sql)
                } else {
                    test
                }
            }
            Expr::IsEmpty { arg } => {
                let v = self.val(arg, t, alias)?;
                if !v.nullable {
                    return Ok(neg.to_string());
                }
                format!("{} IS {}NULL", v.sql, if neg { "NOT " } else { "" })
            }
            Expr::HasRole { roles } => {
                for r in roles {
                    if r.is_empty()
                        || !r
                            .chars()
                            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                    {
                        bail!("bad role token {r:?}");
                    }
                }
                let list: Vec<String> = roles.iter().map(|r| format!("'{r}'")).collect();
                format!(
                    "{}{}",
                    if neg { "NOT " } else { "" },
                    once(&format!(
                        "coalesce(string_to_array(current_setting('no50kyear.roles', true), ',') && ARRAY[{}]::text[], false)",
                        list.join(", ")
                    ))
                )
            }
            Expr::Linked { via, cond } => {
                if in_link {
                    bail!("only one hop is allowed");
                }
                let f = t
                    .fields
                    .get(via)
                    .ok_or_else(|| anyhow!("unknown field {via}"))?;
                let key = f
                    .target
                    .as_ref()
                    .ok_or_else(|| anyhow!("{via} is not a link"))?;
                let tgt = self
                    .schema
                    .get(key)
                    .ok_or_else(|| anyhow!("unknown table {key}"))?;
                let inner = self.pred(cond, tgt, "l.", false, true)?;
                let (col, tn) = (format!("{alias}{}", f.col), &tgt.sql_name);
                match (self.strategy, neg) {
                    (LinkStrategy::Exists, n) => format!(
                        "{}EXISTS (SELECT 1 FROM {tn} l WHERE l.id = {col} AND {inner})",
                        if n { "NOT " } else { "" }
                    ),
                    (LinkStrategy::Array, false) => {
                        format!("{col} = ANY (ARRAY(SELECT l.id FROM {tn} l WHERE {inner}))")
                    }
                    (LinkStrategy::Array, true) => format!(
                        "({col} IS NULL OR {col} <> ALL (ARRAY(SELECT l.id FROM {tn} l WHERE {inner})))"
                    ),
                }
            }
            Expr::AnyLinking { table, via, cond } => {
                if in_link {
                    bail!("only one hop is allowed");
                }
                let child = self
                    .schema
                    .get(table)
                    .ok_or_else(|| anyhow!("unknown table {table}"))?;
                let f = child
                    .fields
                    .get(via)
                    .ok_or_else(|| anyhow!("unknown field {via}"))?;
                let points_here = f
                    .target
                    .as_ref()
                    .and_then(|k| self.schema.get(k))
                    .is_some_and(|tg| tg.sql_name == t.sql_name);
                if !points_here {
                    bail!("{table}.{via} does not link to this table");
                }
                let inner = self.pred(cond, child, "c.", false, true)?;
                let (fk, cn) = (&f.col, &child.sql_name);
                match (self.strategy, neg) {
                    (LinkStrategy::Exists, n) => format!(
                        "{}EXISTS (SELECT 1 FROM {cn} c WHERE c.{fk} = {alias}id AND {inner})",
                        if n { "NOT " } else { "" }
                    ),
                    // The array must not contain NULL, or <> ALL would be unknown.
                    (LinkStrategy::Array, n) => format!(
                        "{alias}id {} (ARRAY(SELECT c.{fk} FROM {cn} c WHERE c.{fk} IS NOT NULL AND {inner}))",
                        if n { "<> ALL" } else { "= ANY" }
                    ),
                }
            }
            other => bail!("{other:?} is not a condition"),
        })
    }
}

/// Wraps a row-independent expression in a scalar subquery so that PostgreSQL
/// evaluates it once per statement (InitPlan) instead of once per row.
pub fn once(sql: &str) -> String {
    format!("(SELECT {sql})")
}

fn sql_op(op: &str, neg: bool) -> &'static str {
    match (op, neg) {
        ("lt", false) | ("ge", true) => "<",
        ("le", false) | ("gt", true) => "<=",
        ("gt", false) | ("le", true) => ">",
        _ => ">=",
    }
}

fn with_nulls(base: String, nulls: &[String]) -> String {
    if nulls.is_empty() {
        base
    } else {
        format!("({base} OR {})", nulls.join(" OR "))
    }
}

// ---------------------------------------------------------------- references

/// Tables whose rows an expression reads besides its own: targets of `linked`
/// and sources of `any_linking`. Input for the policy cycle check.
pub fn references(e: &Expr, table: &str, schema: &Schema, out: &mut Vec<String>) {
    match e {
        Expr::And { args } | Expr::Or { args } => {
            args.iter().for_each(|a| references(a, table, schema, out))
        }
        Expr::Not { arg } => references(arg, table, schema, out),
        Expr::Linked { via, .. } => {
            if let Some(k) = schema
                .get(table)
                .and_then(|t| t.fields.get(via))
                .and_then(|f| f.target.clone())
            {
                out.push(k);
            }
        }
        Expr::AnyLinking { table: child, .. } => out.push(child.clone()),
        _ => {}
    }
}

// ---------------------------------------------------------------- Rust evaluator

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
                    .ok_or_else(|| anyhow!("unknown field {table}.{name}"))?
                    .ty;
                (ty, rec.fields.get(name).cloned().unwrap_or(Value::Null))
            }
            Expr::Lit { ty, value } => (*ty, value.clone()),
            Expr::CurrentUser => (Ty::User, Value::String(self.ctx.user.clone())),
            Expr::Today { offset_days } => {
                let d = civil_to_days(&self.ctx.today).ok_or_else(|| anyhow!("bad today"))?;
                (Ty::Date, Value::String(days_to_civil(d + offset_days)))
            }
            Expr::Now { offset_minutes } => {
                let t = parse_instant(&self.ctx.now).ok_or_else(|| anyhow!("bad now"))?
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
                    self.ctx.tz.parse().map_err(|_| anyhow!("bad time zone"))?;
                let d = v
                    .as_str()
                    .and_then(parse_instant)
                    .map(|t| t.with_timezone(&tz).date_naive().to_string());
                (Ty::Date, d.map_or(Value::Null, Value::String))
            }
            other => bail!("{other:?} is not a value"),
        })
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
        if lt != rt || lt == Ty::Multi || (ci && lt != Ty::Text) {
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
                } => want.push(value.as_i64().ok_or_else(|| anyhow!("bad choice"))?),
                _ => bail!("has_any / has_all need choice literals"),
            }
        }
        Ok((
            v.as_array()
                .map(|a| a.iter().filter_map(Value::as_i64).collect()),
            want,
        ))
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
                if matches!(ty, Ty::Multi | Ty::Bool) || (*ci && ty != Ty::Text) {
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
                    .ok_or_else(|| anyhow!("{via} is not a link"))?;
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
