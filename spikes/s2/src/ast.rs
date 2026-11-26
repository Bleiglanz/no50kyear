//! Spike S2: expression AST v0, SQL compiler, Rust evaluator. Throwaway code.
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
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ty {
    Text,
    Number,
    Bool,
    Date,
    User,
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
    },
    Ne {
        left: Box<Expr>,
        right: Box<Expr>,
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
    /// One hop over a link-one field: the linked record exists and satisfies `where`.
    Linked {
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
                ty: Ty::Number,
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
    /// EXISTS (SELECT 1 FROM target l WHERE l.id = col AND cond)
    Exists,
    /// col IN (SELECT l.id FROM target l WHERE cond)
    In,
    /// col = ANY (ARRAY(SELECT l.id FROM target l WHERE cond))
    Array,
}

pub struct Compiler<'a> {
    pub schema: &'a Schema,
    pub strategy: LinkStrategy,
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

impl Compiler<'_> {
    pub fn predicate(&self, e: &Expr, table: &str) -> Result<String> {
        let t = self
            .schema
            .get(table)
            .ok_or_else(|| anyhow!("unknown table {table}"))?;
        self.pred(e, t, "", false, false)
    }

    fn lit(&self, ty: Ty, v: &Value) -> Result<String> {
        Ok(match (ty, v) {
            (Ty::Text, Value::String(s)) => quote_text(s)?,
            (Ty::Number, Value::Number(n)) => {
                let f = n
                    .as_f64()
                    .filter(|f| f.is_finite())
                    .ok_or_else(|| anyhow!("bad number"))?;
                format!("{f}::numeric")
            }
            (Ty::Bool, Value::Bool(b)) => b.to_string(),
            (Ty::Date, Value::String(s)) if is_date(s) => format!("DATE '{s}'"),
            (Ty::User, Value::String(s)) if is_uuid(s) => format!("'{s}'::uuid"),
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
            other => bail!("{other:?} is not a value"),
        })
    }

    fn cmp(
        &self,
        l: &Expr,
        r: &Expr,
        op: &str,
        t: &Table,
        alias: &str,
        neg: bool,
    ) -> Result<String> {
        let (l, r) = (self.val(l, t, alias)?, self.val(r, t, alias)?);
        if l.ty != r.ty {
            bail!("type mismatch: {:?} vs {:?}", l.ty, r.ty);
        }
        let ordering = !matches!(op, "eq" | "ne");
        if ordering && !matches!(l.ty, Ty::Number | Ty::Date) {
            bail!("ordering comparison on {:?}", l.ty);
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
            Expr::Eq { left, right } => self.cmp(left, right, "eq", t, alias, neg)?,
            Expr::Ne { left, right } => self.cmp(left, right, "ne", t, alias, neg)?,
            Expr::Lt { left, right } => self.cmp(left, right, "lt", t, alias, neg)?,
            Expr::Le { left, right } => self.cmp(left, right, "le", t, alias, neg)?,
            Expr::Gt { left, right } => self.cmp(left, right, "gt", t, alias, neg)?,
            Expr::Ge { left, right } => self.cmp(left, right, "ge", t, alias, neg)?,
            Expr::In { value, list } => {
                let v = self.val(value, t, alias)?;
                let mut items = vec![];
                for l in list {
                    match l {
                        Expr::Lit { ty, value } if *ty == v.ty => items.push(self.lit(*ty, value)?),
                        _ => bail!("in-list needs literals of type {:?}", v.ty),
                    }
                }
                if items.is_empty() {
                    return Ok(neg.to_string());
                }
                let list = items.join(", ");
                if !neg {
                    format!("{} IN ({list})", v.sql)
                } else if v.nullable {
                    format!("({0} NOT IN ({list}) OR {0} IS NULL)", v.sql)
                } else {
                    format!("{} NOT IN ({list})", v.sql)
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
                    (LinkStrategy::In, false) => {
                        format!("{col} IN (SELECT l.id FROM {tn} l WHERE {inner})")
                    }
                    (LinkStrategy::In, true) => {
                        format!(
                            "({col} IS NULL OR {col} NOT IN (SELECT l.id FROM {tn} l WHERE {inner}))"
                        )
                    }
                    (LinkStrategy::Array, false) => {
                        format!("{col} = ANY (ARRAY(SELECT l.id FROM {tn} l WHERE {inner}))")
                    }
                    (LinkStrategy::Array, true) => format!(
                        "({col} IS NULL OR {col} <> ALL (ARRAY(SELECT l.id FROM {tn} l WHERE {inner})))"
                    ),
                }
            }
            other => bail!("{other:?} is not a condition"),
        })
    }
}

/// Wraps a row-independent expression in a scalar subquery so that PostgreSQL
/// evaluates it once per statement (InitPlan) instead of once per row.
/// S2_PLAIN=1 switches this off, to measure the difference.
pub fn once(sql: &str) -> String {
    if std::env::var("S2_PLAIN").is_ok() {
        sql.to_string()
    } else {
        format!("(SELECT {sql})")
    }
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

// ---------------------------------------------------------------- simplification

/// Resolves role checks against known roles and folds constants. Used to hand
/// the planner the same condition as the policy, minus the parts that are
/// already decided for this request.
pub fn simplify(e: &Expr, roles: &[String]) -> Expr {
    match e {
        Expr::HasRole { roles: want } => Expr::Const {
            value: want.iter().any(|r| roles.contains(r)),
        },
        Expr::Not { arg } => match simplify(arg, roles) {
            Expr::Const { value } => Expr::Const { value: !value },
            x => Expr::Not { arg: Box::new(x) },
        },
        Expr::And { args } | Expr::Or { args } => {
            let is_and = matches!(e, Expr::And { .. });
            let mut out = vec![];
            for a in args {
                match simplify(a, roles) {
                    Expr::Const { value } if value == is_and => {}
                    Expr::Const { value } => return Expr::Const { value },
                    x => out.push(x),
                }
            }
            match out.len() {
                0 => Expr::Const { value: is_and },
                1 => out.remove(0),
                _ if is_and => Expr::And { args: out },
                _ => Expr::Or { args: out },
            }
        }
        Expr::Linked { via, cond } => match simplify(cond, roles) {
            Expr::Const { value: false } => Expr::Const { value: false },
            c => Expr::Linked {
                via: via.clone(),
                cond: Box::new(c),
            },
        },
        other => other.clone(),
    }
}

// ---------------------------------------------------------------- Rust evaluator

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Record {
    pub fields: HashMap<String, Value>,
    #[serde(default)]
    pub linked: HashMap<String, Option<Box<Record>>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Ctx {
    pub user: String,
    pub roles: Vec<String>,
    pub today: String,
}

/// Days since 1970-01-01 for an ISO date, if valid.
pub fn civil_to_days(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let (y, m, d): (i64, i64, i64) = (
        s[0..4].parse().ok()?,
        s[5..7].parse().ok()?,
        s[8..10].parse().ok()?,
    );
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let dim = [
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
    ];
    if !(1..=12).contains(&m) || d < 1 || d > dim[(m - 1) as usize] {
        return None;
    }
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146097 + doe - 719468)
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

fn value(e: &Expr, rec: &Record, ctx: &Ctx) -> Result<Value> {
    Ok(match e {
        Expr::Field { name } => rec.fields.get(name).cloned().unwrap_or(Value::Null),
        Expr::Lit { value, .. } => value.clone(),
        Expr::CurrentUser => Value::String(ctx.user.clone()),
        Expr::Today { offset_days } => {
            let d = civil_to_days(&ctx.today).ok_or_else(|| anyhow!("bad today"))?;
            Value::String(days_to_civil(d + offset_days))
        }
        other => bail!("{other:?} is not a value"),
    })
}

fn order(l: &Value, r: &Value) -> Option<std::cmp::Ordering> {
    match (l, r) {
        (Value::Number(a), Value::Number(b)) => a.as_f64()?.partial_cmp(&b.as_f64()?),
        (Value::String(a), Value::String(b)) => Some(a.cmp(b)), // ISO dates only
        _ => None,
    }
}

fn same(l: &Value, r: &Value) -> bool {
    match (l, r) {
        (Value::Null, Value::Null) => true,
        (Value::Null, _) | (_, Value::Null) => false,
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (a, b) => a == b,
    }
}

pub fn eval(e: &Expr, rec: &Record, ctx: &Ctx) -> Result<bool> {
    use std::cmp::Ordering::*;
    let ord = |l: &Expr, r: &Expr, ok: &[std::cmp::Ordering]| -> Result<bool> {
        Ok(order(&value(l, rec, ctx)?, &value(r, rec, ctx)?).is_some_and(|o| ok.contains(&o)))
    };
    Ok(match e {
        Expr::Const { value } => *value,
        Expr::And { args } => {
            for a in args {
                if !eval(a, rec, ctx)? {
                    return Ok(false);
                }
            }
            true
        }
        Expr::Or { args } => {
            for a in args {
                if eval(a, rec, ctx)? {
                    return Ok(true);
                }
            }
            false
        }
        Expr::Not { arg } => !eval(arg, rec, ctx)?,
        Expr::Eq { left, right } => same(&value(left, rec, ctx)?, &value(right, rec, ctx)?),
        Expr::Ne { left, right } => !same(&value(left, rec, ctx)?, &value(right, rec, ctx)?),
        Expr::Lt { left, right } => ord(left, right, &[Less])?,
        Expr::Le { left, right } => ord(left, right, &[Less, Equal])?,
        Expr::Gt { left, right } => ord(left, right, &[Greater])?,
        Expr::Ge { left, right } => ord(left, right, &[Greater, Equal])?,
        Expr::In { value: v, list } => {
            let v = value(v, rec, ctx)?;
            if v.is_null() {
                return Ok(false);
            }
            for l in list {
                if same(&v, &value(l, rec, ctx)?) {
                    return Ok(true);
                }
            }
            false
        }
        Expr::IsEmpty { arg } => value(arg, rec, ctx)?.is_null(),
        Expr::HasRole { roles } => roles.iter().any(|r| ctx.roles.contains(r)),
        Expr::Linked { via, cond } => match rec.linked.get(via) {
            Some(Some(target)) => eval(cond, target, ctx)?,
            _ => false,
        },
        other => bail!("{other:?} is not a condition"),
    })
}
