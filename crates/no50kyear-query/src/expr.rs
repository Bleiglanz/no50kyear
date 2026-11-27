// SPDX-License-Identifier: MIT OR Apache-2.0

//! The expression AST compiled to a condition in SQL (ADR 3 §5).
//!
//! - Negation is pushed to the leaves; a negated leaf gets its `IS NULL`
//!   arm, a positive one stays in its plain, indexable form.
//! - Columns of the outer table are always qualified: inside a subquery a
//!   bare `id` would be the subquery's.
//! - `any_linking` is a correlated `EXISTS`, `linked` an array comparison.
//! - What the session knows (user, roles, today, time zone) is read in
//!   scalar subqueries, once per statement.
//!
//! Identifiers come from the catalog: physical names it checked when it was
//! built. Literals are checked against their type and bound; whole numbers
//! and booleans, which are digits and words of this module, are written in.
//! Nothing is taken from the expression as SQL.

use no50kyear_core::catalog::{Field, FieldType, Table, WorkspaceCatalog};
use no50kyear_core::expr::{
    Expr, Mistake, Result, Ty, Unit, is_date, is_datetime, is_decimal, is_time, is_uuid,
};
use serde_json::Value;

/// Where a compiled condition reads what the session knows. Each is an SQL
/// expression that does not depend on the row.
#[derive(Debug, Clone)]
pub struct Session {
    /// The user: a `uuid`.
    pub user: String,
    /// The role tokens of the user in the workspace: a `text[]`, or NULL.
    pub roles: String,
    /// Today in the user's time zone: a `date`.
    pub today: String,
    /// The instant the statement counts as "now": a `timestamptz`.
    pub now: String,
    /// The user's time zone: its name as `text`.
    pub zone: String,
}

impl Session {
    /// The session of a request, as the functions of `meta` validate it
    /// (ADR 2 §1). Each lookup runs once per statement.
    pub fn of(workspace: i64) -> Session {
        Session {
            user: "(SELECT meta.ctx_user())".into(),
            roles: format!("(SELECT meta.ctx_roles({workspace}))"),
            today: "(SELECT meta.ctx_today())".into(),
            now: "(SELECT now())".into(),
            zone: "(SELECT meta.ctx_time_zone())".into(),
        }
    }
}

/// What an expression may name: the tables of a workspace and, of each, the
/// fields the caller may read. A table the caller may not read has none.
pub struct Scope<'s, 'a> {
    /// `ws_<n>`.
    pub schema: &'s str,
    pub catalog: &'a WorkspaceCatalog,
    pub fields: &'s dyn Fn(&'a Table) -> Vec<&'a Field>,
}

/// A condition in SQL with its bound values: `$1` … `$n` in `sql` are
/// `values[0]` … `values[n - 1]`, all text, each cast where it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compiled {
    pub sql: String,
    pub values: Vec<String>,
}

impl Compiled {
    /// Both conditions together. The values of `other` are numbered behind
    /// those of this one.
    pub fn and(mut self, other: &Compiled) -> Compiled {
        let offset = self.values.len();
        // Every placeholder of this module is written as `CAST($n AS type)`.
        let mut sql = String::with_capacity(other.sql.len());
        let mut rest = other.sql.as_str();
        while let Some(at) = rest.find("CAST($") {
            sql.push_str(&rest[..at + 6]);
            rest = &rest[at + 6..];
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            match rest[..digits].parse::<usize>() {
                Ok(n) => sql.push_str(&(n + offset).to_string()),
                Err(_) => sql.push_str(&rest[..digits]),
            }
            rest = &rest[digits..];
        }
        sql.push_str(rest);
        self.sql = format!("({}) AND ({sql})", self.sql);
        self.values.extend(other.values.iter().cloned());
        self
    }
}

macro_rules! mistake {
    ($($arg:tt)*) => { Mistake(format!($($arg)*)) };
}
macro_rules! bail {
    ($($arg:tt)*) => { return Err(Mistake(format!($($arg)*))) };
}

/// The condition `expr` on the rows of `table`. The outer columns are
/// qualified with the physical name of the table, so the condition fits a
/// statement that selects from it without an alias.
pub fn compile<'a>(
    expr: &Expr,
    table: &'a Table,
    scope: &Scope<'_, 'a>,
    session: &Session,
) -> Result<Compiled> {
    let mut compiler = Compiler {
        scope,
        session,
        values: Vec::new(),
        inline: false,
    };
    let alias = format!("{}.", table.physical_name);
    let sql = compiler.pred(expr, table, &alias, false, false)?;
    Ok(Compiled {
        sql,
        values: compiler.values,
    })
}

/// The condition `expr` as text that stands on its own, for a row-level
/// security policy of `table`: a policy cannot take parameters, so every
/// literal is written into it, quoted (ADR 2 §3). The columns of the table
/// are not qualified — in a policy they are the row's.
///
/// A literal is the one place where something a builder typed becomes SQL
/// text. It is checked against its type first; what is then written is an
/// escape string constant with quotes and backslashes doubled, cast to the
/// type. A literal with a NUL is refused.
pub fn compile_for_policy<'a>(
    expr: &Expr,
    table: &'a Table,
    scope: &Scope<'_, 'a>,
    session: &Session,
) -> Result<String> {
    let mut compiler = Compiler {
        scope,
        session,
        values: Vec::new(),
        inline: true,
    };
    compiler.pred(expr, table, "", false, false)
}

/// Whether a value depends on the row alone and nothing else: no session
/// (user, roles, today, now, time zone), no other table. What a generated
/// column may be made of (plan 5.3).
pub fn of_the_row(expr: &Expr) -> bool {
    match expr {
        Expr::Field { .. } | Expr::Lit { .. } | Expr::Const { .. } => true,
        Expr::Add { left, right }
        | Expr::Sub { left, right }
        | Expr::Mul { left, right }
        | Expr::Div { left, right }
        | Expr::Eq { left, right, .. }
        | Expr::Ne { left, right, .. }
        | Expr::Lt { left, right }
        | Expr::Le { left, right }
        | Expr::Gt { left, right }
        | Expr::Ge { left, right }
        | Expr::Contains { left, right, .. }
        | Expr::StartsWith { left, right, .. }
        | Expr::EndsWith { left, right, .. } => of_the_row(left) && of_the_row(right),
        Expr::Neg { arg }
        | Expr::Round { arg, .. }
        | Expr::Not { arg }
        | Expr::IsEmpty { arg }
        | Expr::DateAdd { arg, .. }
        | Expr::DateStart { arg, .. }
        | Expr::StartOf { arg }
        | Expr::EndOf { arg } => of_the_row(arg),
        Expr::Concat { args }
        | Expr::Coalesce { args }
        | Expr::And { args }
        | Expr::Or { args } => args.iter().all(of_the_row),
        Expr::In { value, list, .. }
        | Expr::HasAny { value, list }
        | Expr::HasAll { value, list } => of_the_row(value) && list.iter().all(of_the_row),
        Expr::If {
            cond,
            then,
            otherwise,
        } => of_the_row(cond) && of_the_row(then) && of_the_row(otherwise),
        Expr::CurrentUser
        | Expr::HasRole { .. }
        | Expr::Today { .. }
        | Expr::Now { .. }
        | Expr::DateOf { .. }
        | Expr::Linked { .. }
        | Expr::AnyLinking { .. } => false,
    }
}

/// A formula as the text of a generated column of `table` (plan 5.3): the
/// value and its type. Literals are written into it as for a policy; the
/// columns are the row's. Only what [`of_the_row`] allows.
pub fn compile_formula<'a>(
    expr: &Expr,
    table: &'a Table,
    scope: &Scope<'_, 'a>,
) -> Result<(String, Ty)> {
    if !of_the_row(expr) {
        bail!("a formula is made of the record's own fields");
    }
    let session = Session {
        user: String::new(),
        roles: String::new(),
        today: String::new(),
        now: String::new(),
        zone: String::new(),
    };
    let mut compiler = Compiler {
        scope,
        session: &session,
        values: Vec::new(),
        inline: true,
    };
    let value = compiler.val(expr, table, "")?;
    Ok((value.sql, value.ty))
}

/// The tables whose rows a condition on `table` reads besides its own: the
/// targets of `linked` and the tables of `any_linking`, by id. What the
/// check against rules that lead back to their own table walks (ADR 2 §10).
pub fn references(expr: &Expr, table: &Table, catalog: &WorkspaceCatalog, out: &mut Vec<i64>) {
    match expr {
        Expr::And { args } | Expr::Or { args } => {
            for arg in args {
                references(arg, table, catalog, out);
            }
        }
        Expr::Not { arg } => references(arg, table, catalog, out),
        Expr::Linked { via, .. } => {
            if let Some(link) = table
                .fields
                .iter()
                .find(|f| f.internal_name == *via)
                .and_then(|f| f.link.as_ref())
            {
                out.push(link.target_tbl_id);
            }
        }
        Expr::AnyLinking { table: child, .. } => {
            if let Some(child) = catalog.table(child) {
                out.push(child.id);
            }
        }
        _ => {}
    }
}

struct Compiler<'c, 'a> {
    scope: &'c Scope<'c, 'a>,
    session: &'c Session,
    values: Vec<String>,
    /// Literals are written into the text instead of being bound.
    inline: bool,
}

struct Val {
    sql: String,
    nullable: bool,
    ty: Ty,
}

fn lower(sql: &str) -> String {
    format!("lower({sql} COLLATE \"pg_unicode_fast\")")
}

/// `%`, `_` and `\` are ordinary characters in a text test (ADR 3 §3).
fn like_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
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

impl<'a> Compiler<'_, 'a> {
    /// A value bound as text and cast to `ty` where it stands.
    fn bind(&mut self, text: &str, ty: &str) -> String {
        if self.inline {
            // Checked by `lit` and `like` before it gets here: no NUL. An
            // escape string constant, in which a quote and a backslash are
            // written twice, means the same text whatever the server's
            // `standard_conforming_strings` says.
            let escaped = text.replace('\\', "\\\\").replace('\'', "''");
            return format!("CAST(E'{escaped}' AS {ty})");
        }
        self.values.push(text.to_string());
        format!("CAST(${} AS {ty})", self.values.len())
    }

    fn lit(&mut self, ty: Ty, v: &Value) -> Result<String> {
        Ok(match (ty, v) {
            (Ty::Text, Value::String(s)) if !s.is_empty() && !s.contains('\0') => {
                self.bind(s, "text")
            }
            (Ty::Number, Value::String(s)) if is_decimal(s) => self.bind(s, "numeric"),
            (Ty::Bool, Value::Bool(b)) => b.to_string(),
            (Ty::Date, Value::String(s)) if is_date(s) => self.bind(s, "date"),
            (Ty::Time, Value::String(s)) if is_time(s) => self.bind(s, "time"),
            (Ty::Datetime, Value::String(s)) if is_datetime(s) => self.bind(s, "timestamptz"),
            (Ty::User, Value::String(s)) if is_uuid(s) => self.bind(s, "uuid"),
            (Ty::Choice, Value::Number(n))
                if n.as_i64().is_some_and(|n| i32::try_from(n).is_ok()) =>
            {
                format!("{n}::int4")
            }
            (Ty::Link, Value::Number(n)) if n.is_i64() => format!("{n}::int8"),
            _ => bail!("literal {v} is not a valid {ty:?}"),
        })
    }

    /// A field of a table the caller may use, with its column.
    fn field(&self, table: &'a Table, name: &str) -> Result<(&'a Field, &'a str, Ty)> {
        let field = (self.scope.fields)(table)
            .into_iter()
            .find(|f| f.internal_name == name)
            .ok_or_else(|| mistake!("unknown field {name}"))?;
        let column = field
            .physical_column
            .as_deref()
            .ok_or_else(|| mistake!("unknown field {name}"))?;
        let ty = Ty::of(field.ty).ok_or_else(|| mistake!("unknown field {name}"))?;
        Ok((field, column, ty))
    }

    fn val(&mut self, e: &Expr, t: &'a Table, alias: &str) -> Result<Val> {
        Ok(match e {
            Expr::Field { name } => {
                let (field, column, ty) = self.field(t, name)?;
                // A rollup is worked out from the linked records (plan 5.3).
                if let Some(plan) = self.scope.catalog.rollup(field) {
                    return Ok(Val {
                        sql: crate::rollup_sql(&plan, self.scope.schema, alias),
                        nullable: true,
                        ty,
                    });
                }
                Val {
                    sql: format!("{alias}{column}"),
                    nullable: true,
                    ty,
                }
            }
            Expr::Lit { ty, value } => Val {
                sql: self.lit(*ty, value)?,
                nullable: false,
                ty: *ty,
            },
            Expr::CurrentUser => Val {
                sql: self.session.user.clone(),
                nullable: false,
                ty: Ty::User,
            },
            Expr::Today { offset_days } => Val {
                sql: format!("({} + {offset_days})", self.session.today),
                nullable: false,
                ty: Ty::Date,
            },
            Expr::Now { offset_minutes } => Val {
                sql: format!(
                    "({} + make_interval(mins => {offset_minutes}))",
                    self.session.now
                ),
                nullable: false,
                ty: Ty::Datetime,
            },
            Expr::DateAdd { arg, n, unit } => {
                let a = self.date_arg(arg, t, alias)?;
                let step = match unit {
                    Unit::Day => format!("days => {n}"),
                    Unit::Week => format!("weeks => {n}"),
                    Unit::Month => format!("months => {n}"),
                    Unit::Quarter => format!(
                        "months => {}",
                        n.checked_mul(3)
                            .ok_or_else(|| mistake!("date_add: too far"))?
                    ),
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
                    sql: format!("({} AT TIME ZONE {})::date", a.sql, self.session.zone),
                    nullable: a.nullable,
                    ty: Ty::Date,
                }
            }
            // Formulas (plan 5.3): `numeric` arithmetic, which is exact; a
            // quotient cut after `decimal::DIV_PLACES` places toward zero as
            // the Rust evaluator cuts it (`div` of integers is exact).
            Expr::Add { left, right }
            | Expr::Sub { left, right }
            | Expr::Mul { left, right }
            | Expr::Div { left, right } => {
                let (a, b) = (self.number(left, t, alias)?, self.number(right, t, alias)?);
                let sql = match e {
                    Expr::Add { .. } => format!("({} + {})", a.sql, b.sql),
                    Expr::Sub { .. } => format!("({} - {})", a.sql, b.sql),
                    Expr::Mul { .. } => format!("({} * {})", a.sql, b.sql),
                    _ => format!(
                        "(CASE WHEN {b} = 0 THEN NULL ELSE trim_scale(div({a} * 10000000000, {b}) * 0.0000000001) END)",
                        a = a.sql,
                        b = b.sql
                    ),
                };
                Val {
                    sql,
                    nullable: a.nullable || b.nullable || matches!(e, Expr::Div { .. }),
                    ty: Ty::Number,
                }
            }
            Expr::Neg { arg } => {
                let a = self.number(arg, t, alias)?;
                Val {
                    sql: format!("(- {})", a.sql),
                    ..a
                }
            }
            Expr::Round { arg, digits } => {
                if *digits > 10 {
                    bail!("round to 0 … 10 places");
                }
                let a = self.number(arg, t, alias)?;
                Val {
                    sql: format!("round({}, {digits})", a.sql),
                    ..a
                }
            }
            Expr::Concat { args } => {
                let mut parts = Vec::new();
                for arg in args {
                    let a = self.val(arg, t, alias)?;
                    if a.ty != Ty::Text {
                        bail!("concat needs text");
                    }
                    parts.push(format!("coalesce({}, '')", a.sql));
                }
                if parts.is_empty() {
                    parts.push("CAST('' AS text)".into());
                }
                // `||` of texts, which a generated column may use (`concat` may
                // not); empty is no value. `length`, not `NULLIF`: comparing
                // texts there would need a collation.
                let joined = parts.join(" || ");
                Val {
                    sql: format!("(CASE WHEN length({joined}) > 0 THEN {joined} END)"),
                    nullable: true,
                    ty: Ty::Text,
                }
            }
            Expr::If {
                cond,
                then,
                otherwise,
            } => {
                let (a, b) = (self.val(then, t, alias)?, self.val(otherwise, t, alias)?);
                if a.ty != b.ty || matches!(a.ty, Ty::Multi | Ty::Location | Ty::Span) {
                    bail!("if: both branches of one type");
                }
                let test = self.pred(cond, t, alias, false, false)?;
                Val {
                    sql: format!("(CASE WHEN {test} THEN {} ELSE {} END)", a.sql, b.sql),
                    nullable: a.nullable || b.nullable,
                    ty: a.ty,
                }
            }
            Expr::Coalesce { args } => {
                let mut parts: Vec<Val> = Vec::new();
                for arg in args {
                    let a = self.val(arg, t, alias)?;
                    if parts.first().is_some_and(|p| p.ty != a.ty)
                        || matches!(a.ty, Ty::Multi | Ty::Location | Ty::Span)
                    {
                        bail!("coalesce: arguments of one type");
                    }
                    parts.push(a);
                }
                let first = parts
                    .first()
                    .ok_or_else(|| mistake!("coalesce needs arguments"))?;
                Val {
                    sql: format!(
                        "coalesce({})",
                        parts
                            .iter()
                            .map(|p| p.sql.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    nullable: parts.iter().all(|p| p.nullable),
                    ty: first.ty,
                }
            }
            Expr::StartOf { arg } | Expr::EndOf { arg } => {
                let a = self.val(arg, t, alias)?;
                if a.ty != Ty::Span {
                    bail!("start_of and end_of need an appointment");
                }
                let end = if matches!(e, Expr::StartOf { .. }) {
                    "lower"
                } else {
                    "upper"
                };
                Val {
                    sql: format!("{end}({})", a.sql),
                    nullable: a.nullable,
                    ty: Ty::Datetime,
                }
            }
            other => bail!("{other:?} is not a value"),
        })
    }

    fn number(&mut self, arg: &Expr, t: &'a Table, alias: &str) -> Result<Val> {
        let a = self.val(arg, t, alias)?;
        if a.ty != Ty::Number {
            bail!("arithmetic on {:?}", a.ty);
        }
        Ok(a)
    }

    fn date_arg(&mut self, arg: &Expr, t: &'a Table, alias: &str) -> Result<Val> {
        let a = self.val(arg, t, alias)?;
        if a.ty != Ty::Date {
            bail!("date function on {:?}", a.ty);
        }
        Ok(a)
    }

    #[allow(clippy::too_many_arguments)]
    fn cmp(
        &mut self,
        l: &Expr,
        r: &Expr,
        op: &str,
        ci: bool,
        t: &'a Table,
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
        if l.ty == Ty::Location {
            bail!("location supports is_empty only");
        }
        if l.ty == Ty::Span {
            bail!("an appointment supports is_empty, start_of and end_of only");
        }
        let ordering = !matches!(op, "eq" | "ne");
        if ordering && !matches!(l.ty, Ty::Number | Ty::Date | Ty::Time | Ty::Datetime) {
            bail!("ordering comparison on {:?}", l.ty);
        }
        let plain = [(l.nullable, l.sql.clone()), (r.nullable, r.sql.clone())];
        if ci {
            if l.ty != Ty::Text {
                bail!("ci on {:?}", l.ty);
            }
            l.sql = lower(&l.sql);
            r.sql = lower(&r.sql);
        }
        // One positive operator and a flag that says whether it is negated.
        let (op, neg) = if op == "ne" { ("eq", !neg) } else { (op, neg) };
        let nulls: Vec<String> = plain
            .iter()
            .filter(|(nullable, _)| *nullable)
            .map(|(_, sql)| format!("{sql} IS NULL"))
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

    /// `contains`, `starts_with`, `ends_with` as `LIKE` with an escaped pattern.
    #[allow(clippy::too_many_arguments)]
    fn like(
        &mut self,
        l: &Expr,
        r: &Expr,
        pre: &str,
        post: &str,
        ci: bool,
        t: &'a Table,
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
        if l.ty != Ty::Text || needle.is_empty() || needle.contains('\0') {
            bail!("text test needs a text value and a non-empty literal");
        }
        let pattern = format!("{pre}{}{post}", like_escape(needle));
        let pat = self.bind(&pattern, "text");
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

    fn pred(
        &mut self,
        e: &Expr,
        t: &'a Table,
        alias: &str,
        neg: bool,
        in_link: bool,
    ) -> Result<String> {
        Ok(match e {
            Expr::Const { value } => (*value != neg).to_string(),
            Expr::And { args } | Expr::Or { args } => {
                let is_and = matches!(e, Expr::And { .. }) != neg;
                if args.is_empty() {
                    return Ok(is_and.to_string());
                }
                let mut parts = Vec::with_capacity(args.len());
                for a in args {
                    parts.push(self.pred(a, t, alias, neg, in_link)?);
                }
                format!("({})", parts.join(if is_and { " AND " } else { " OR " }))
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
                if matches!(v.ty, Ty::Multi | Ty::Bool | Ty::Location | Ty::Span)
                    || (*ci && v.ty != Ty::Text)
                {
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
                    // Nothing is shared with no options; every option of none is held.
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
                // A location is a row value: `IS NOT NULL` would ask that
                // every part of it is there.
                if neg && v.ty == Ty::Location {
                    format!("NOT ({} IS NULL)", v.sql)
                } else {
                    format!("{} IS {}NULL", v.sql, if neg { "NOT " } else { "" })
                }
            }
            Expr::HasRole { roles } => {
                // A token is lower-case letters, digits and `_`: nothing in it to
                // quote. One that names no role of the workspace matches nobody.
                let token = |r: &String| {
                    !r.is_empty()
                        && r.len() <= 63
                        && r.chars()
                            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                };
                if let Some(bad) = roles.iter().find(|r| !token(r)) {
                    bail!("bad role token {bad:?}");
                }
                let list: Vec<String> = roles.iter().map(|r| format!("'{r}'")).collect();
                format!(
                    "{}coalesce({} && ARRAY[{}]::text[], false)",
                    if neg { "NOT " } else { "" },
                    self.session.roles,
                    list.join(", ")
                )
            }
            Expr::Linked { via, cond } => {
                if in_link {
                    bail!("only one hop is allowed");
                }
                let (field, column, ty) = self.field(t, via)?;
                let target = field
                    .link
                    .as_ref()
                    .filter(|_| ty == Ty::Link)
                    .and_then(|link| self.scope.catalog.table_by_id(link.target_tbl_id))
                    .ok_or_else(|| mistake!("{via} is not a link"))?;
                let inner = self.pred(cond, target, "l.", false, true)?;
                let col = format!("{alias}{column}");
                let from = format!("{}.{} l", self.scope.schema, target.physical_name);
                if neg {
                    format!(
                        "({col} IS NULL OR {col} <> ALL (ARRAY(SELECT l.id FROM {from} WHERE {inner})))"
                    )
                } else {
                    format!("{col} = ANY (ARRAY(SELECT l.id FROM {from} WHERE {inner}))")
                }
            }
            Expr::AnyLinking { table, via, cond } => {
                if in_link {
                    bail!("only one hop is allowed");
                }
                let child = self
                    .scope
                    .catalog
                    .table(table)
                    .ok_or_else(|| mistake!("unknown table {table}"))?;
                let (field, fk, ty) = self.field(child, via)?;
                let points_here = ty == Ty::Link
                    && field
                        .link
                        .as_ref()
                        .is_some_and(|link| link.target_tbl_id == t.id);
                if !points_here {
                    bail!("{table}.{via} does not link to this table");
                }
                let inner = self.pred(cond, child, "c.", false, true)?;
                format!(
                    "{}EXISTS (SELECT 1 FROM {}.{} c WHERE c.{fk} = {alias}id AND {inner})",
                    if neg { "NOT " } else { "" },
                    self.scope.schema,
                    child.physical_name
                )
            }
            other => bail!("{other:?} is not a condition"),
        })
    }
}

/// Whether a condition on `table` names a field: in a value, as the link
/// it follows, or in the condition it puts on the other table. A field
/// that a stored condition names cannot be renamed, retyped or removed
/// without the condition (ADR 3 §8).
pub fn names_field(expr: &Expr, table: &Table, catalog: &WorkspaceCatalog, field: i64) -> bool {
    value_names_field(expr, table, catalog, field)
        || condition_names_field(expr, table, catalog, field)
}

/// Whether a value (a formula) names a field of `table`.
pub fn value_names_field(
    expr: &Expr,
    table: &Table,
    catalog: &WorkspaceCatalog,
    field: i64,
) -> bool {
    value(expr, table, catalog, field)
}

fn value(expr: &Expr, table: &Table, catalog: &WorkspaceCatalog, field: i64) -> bool {
    match expr {
        Expr::Add { left, right }
        | Expr::Sub { left, right }
        | Expr::Mul { left, right }
        | Expr::Div { left, right } => {
            value(left, table, catalog, field) || value(right, table, catalog, field)
        }
        Expr::Neg { arg } | Expr::Round { arg, .. } => value(arg, table, catalog, field),
        Expr::Concat { args } | Expr::Coalesce { args } => {
            args.iter().any(|a| value(a, table, catalog, field))
        }
        Expr::If {
            cond,
            then,
            otherwise,
        } => {
            names_field(cond, table, catalog, field)
                || value(then, table, catalog, field)
                || value(otherwise, table, catalog, field)
        }
        Expr::Field { name } => table
            .fields
            .iter()
            .any(|f| f.id == field && f.internal_name == *name),
        Expr::DateAdd { arg, .. }
        | Expr::DateStart { arg, .. }
        | Expr::DateOf { arg }
        | Expr::StartOf { arg }
        | Expr::EndOf { arg } => value(arg, table, catalog, field),
        _ => false,
    }
}

/// Whether a condition names a field: in a value, as the link it follows,
/// or in the condition it puts on the other table.
fn condition_names_field(
    expr: &Expr,
    table: &Table,
    catalog: &WorkspaceCatalog,
    field: i64,
) -> bool {
    let via = |table: &Table, name: &str| {
        table
            .fields
            .iter()
            .find(|f| f.internal_name == name && f.link.is_some())
            .map(|f| (f.id, f.link.as_ref().map(|l| l.target_tbl_id)))
    };
    match expr {
        Expr::And { args } | Expr::Or { args } => args
            .iter()
            .any(|arg| names_field(arg, table, catalog, field)),
        Expr::Not { arg } => names_field(arg, table, catalog, field),
        Expr::Eq { left, right, .. }
        | Expr::Ne { left, right, .. }
        | Expr::Lt { left, right }
        | Expr::Le { left, right }
        | Expr::Gt { left, right }
        | Expr::Ge { left, right }
        | Expr::Contains { left, right, .. }
        | Expr::StartsWith { left, right, .. }
        | Expr::EndsWith { left, right, .. } => {
            value(left, table, catalog, field) || value(right, table, catalog, field)
        }
        Expr::In { value: tested, .. }
        | Expr::HasAny { value: tested, .. }
        | Expr::HasAll { value: tested, .. } => value(tested, table, catalog, field),
        Expr::IsEmpty { arg } => value(arg, table, catalog, field),
        Expr::Linked { via: name, cond } => match via(table, name) {
            Some((id, target)) => {
                id == field
                    || target
                        .and_then(|t| catalog.table_by_id(t))
                        .is_some_and(|t| names_field(cond, t, catalog, field))
            }
            None => false,
        },
        Expr::AnyLinking {
            table: child,
            via: name,
            cond,
        } => catalog.table(child).is_some_and(|child| {
            via(child, name).is_some_and(|(id, _)| id == field)
                || names_field(cond, child, catalog, field)
        }),
        _ => false,
    }
}

/// Whether a field of this type can stand in an expression at all.
pub fn usable(ty: FieldType) -> bool {
    Ty::of(ty).is_some()
}
