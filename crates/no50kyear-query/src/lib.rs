// SPDX-License-Identifier: MIT OR Apache-2.0

//! The statements that read and write records of user tables.
//!
//! Every identifier comes from the catalog: the schema of the workspace, the
//! physical name of the table, the physical columns of its fields, all
//! checked when the catalog was built. Values are bound, never written into
//! the statement. Nothing here takes a name from a request.
//!
//! The statements are run by the caller on the request transaction of
//! `no50kyear_app`; row-level security decides which rows they see and change.

pub mod expr;

pub use expr::{Compiled, Scope, Session, compile, compile_for_policy};

use chrono::{DateTime, Utc};
use no50kyear_core::catalog::{Aggregate, Field, FieldType, Table};
use no50kyear_core::value::{Refusal, Value, refusal};
use sea_query::{
    Alias, Expr, ExprTrait, Order, PostgresQueryBuilder, Query, SelectStatement, SimpleExpr,
};
use sea_query_sqlx::{SqlxBinder, SqlxValues};
use sqlx::Row;
use sqlx::postgres::PgRow;
use uuid::Uuid;

/// A statement with its bound values, ready for `sqlx::query_with`.
pub type Built = (String, SqlxValues);

/// The table a statement works on.
#[derive(Debug, Clone, Copy)]
pub struct Target<'a> {
    /// `ws_<n>`, from `Workspace::schema_name`.
    pub schema: &'a str,
    pub table: &'a Table,
    /// The catalog, where a statement reads rollups (plan 5.3); without it
    /// a rollup reads as no value.
    pub catalog: Option<&'a no50kyear_core::catalog::WorkspaceCatalog>,
}

/// The value of a rollup for the row of `outer` (its qualifier, `t_1.` or
/// empty), as a subquery over the linked records — under their policies,
/// so a reader counts what they may see. Every name is the catalog's.
pub fn rollup_sql(plan: &no50kyear_core::catalog::RollupPlan, schema: &str, outer: &str) -> String {
    use no50kyear_core::catalog::{RollupAggregate as A, RollupLink};
    let from = match &plan.link {
        RollupLink::Column(key) => format!("{schema}.{} c WHERE c.{key} = {outer}id", plan.table),
        RollupLink::Junction(junction, own, theirs) => format!(
            "{schema}.{} c JOIN {schema}.{junction} j ON j.{theirs} = c.id WHERE j.{own} = {outer}id",
            plan.table
        ),
    };
    let col = plan.column.as_deref().map(|c| format!("c.{c}"));
    match (plan.aggregate, col) {
        (A::First, Some(col)) => {
            format!("(SELECT {col} FROM {from} AND {col} IS NOT NULL ORDER BY c.id LIMIT 1)")
        }
        (A::Count, None) => format!("(SELECT count(*)::numeric FROM {from})"),
        (A::Count, Some(col)) => format!("(SELECT count({col})::numeric FROM {from})"),
        (A::Sum, Some(col)) => format!("(SELECT sum({col}) FROM {from})"),
        (A::Avg, Some(col)) => format!("(SELECT trim_scale(round(avg({col}), 4)) FROM {from})"),
        (A::Min, Some(col)) => format!("(SELECT min({col}) FROM {from})"),
        (A::Max, Some(col)) => format!("(SELECT max({col}) FROM {from})"),
        (A::Concat, Some(col)) => {
            format!("(SELECT string_agg({col}, '; ' ORDER BY c.id) FROM {from})")
        }
        _ => "NULL".to_string(),
    }
}

/// One row of a user table: the system columns and the values of the
/// fields that were asked for, in that order.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredRow {
    pub id: i64,
    pub rev: i64,
    pub created_at: DateTime<Utc>,
    pub created_by: Uuid,
    pub updated_at: DateTime<Utc>,
    pub updated_by: Option<Uuid>,
    pub values: Vec<Value>,
}

/// What a link is ordered by: the table of the records it leads to and
/// the field that labels them — None if the caller may not read it; then
/// every linked record counts the same and the id decides.
#[derive(Debug, Clone, Copy)]
pub struct Linked<'a> {
    /// Physical name of the linked table.
    pub table: &'a str,
    pub label: Option<&'a Field>,
}

/// How a page is ordered: by one field, or by id when `field` is None.
/// Rows without a value in that field come last in both directions (ADR 4 §6).
///
/// A choice is ordered by the place of its option among the options, a
/// user by name, a link by the label of the linked record (`linked`) —
/// each read as the caller: what the caller may not see counts as empty.
#[derive(Debug, Clone, Copy)]
pub struct Sort<'a> {
    pub field: Option<&'a Field>,
    pub descending: bool,
    /// For a link field: what its records are ordered by.
    pub linked: Option<Linked<'a>>,
}

/// What a value of a field is ordered by, as an expression over the
/// stored value — the column, or the value of the row a page starts
/// behind. For most types the value itself; for a choice, a user and a
/// link what stands behind the id. Never NULL for a value that is there.
fn ordered(target: Target, field: &Field, linked: Option<Linked>, value: SimpleExpr) -> SimpleExpr {
    match field.ty {
        FieldType::Choice => Expr::cust_with_exprs(
            "coalesce((SELECT o.position FROM meta.choice_option o WHERE o.id = $1), 0)",
            [value],
        ),
        // The members of the workspace as the caller may know them, read
        // once for the statement; whoever is no member any more has no name.
        FieldType::User => Expr::cust_with_exprs(
            format!(
                "coalesce((SELECT jsonb_object_agg(m.user_id::text, lower(m.display_name)) \
                 FROM meta.workspace_members((SELECT w.id FROM meta.workspace w WHERE w.schema_name = '{}')) m) \
                 ->> ($1)::text, '')",
                target.schema
            ),
            [value],
        ),
        FieldType::LinkOne => {
            let label = linked.and_then(|l| Some((l.table, l.label?.physical_column.as_deref()?)));
            match label {
                // Names of the catalog.
                Some((table, column)) => Expr::cust_with_exprs(
                    format!(
                        "coalesce((SELECT lower(l.{column}::text) FROM {}.{table} l WHERE l.id = $1), '')",
                        target.schema
                    ),
                    [value],
                ),
                None => Expr::cust("''"),
            }
        }
        _ => value,
    }
}

/// The last row of the page before: where the next one starts.
#[derive(Debug, Clone, PartialEq)]
pub struct After {
    /// The value of the sort field in that row; `Null` in the part of the
    /// rows without a value, and when the order is by id.
    pub value: Value,
    pub id: i64,
}

/// What a simple filter tests: one field against one literal, with the
/// meaning of the expression AST (ADR 3 §2: two-valued, an empty field
/// fails every test but `Ne`, `IsEmpty`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Test {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Contains,
    StartsWith,
    EndsWith,
    IsEmpty,
    NotEmpty,
    /// A choice is one of the listed options.
    In,
    /// A multiple choice shares an option with the list.
    HasAny,
    /// A multiple choice holds every option of the list.
    HasAll,
    /// A multiple choice shares no option with the list.
    HasNone,
}

/// One leaf of the expression AST on a field of the table. The caller has
/// checked that test and value fit the type of the field (ADR 3 §3).
#[derive(Debug, Clone)]
pub struct Filter<'a> {
    pub field: &'a Field,
    pub test: Test,
    /// The literal; `Null` for `IsEmpty` and `NotEmpty`. The tests against
    /// a list of options carry it as `Choices`; there, and only there, it
    /// may be empty.
    pub value: Value,
    /// Text only: compare without regard to case.
    pub ci: bool,
}

/// The name of a field type in a literal of the expression AST.
fn literal_type(ty: FieldType) -> Option<&'static str> {
    match ty {
        FieldType::Text
        | FieldType::Multiline
        | FieldType::Email
        | FieldType::Phone
        | FieldType::Url
        | FieldType::Color
        | FieldType::Icon => Some("text"),
        FieldType::Choice | FieldType::MultiChoice => Some("choice"),
        FieldType::User => Some("user"),
        FieldType::LinkOne => Some("link"),
        FieldType::Number => Some("number"),
        FieldType::Bool => Some("bool"),
        FieldType::Date => Some("date"),
        FieldType::Time => Some("time"),
        FieldType::Datetime => Some("datetime"),
        _ => None,
    }
}

impl Test {
    fn op(self) -> &'static str {
        match self {
            Test::Eq => "eq",
            Test::Ne => "ne",
            Test::Lt => "lt",
            Test::Le => "le",
            Test::Gt => "gt",
            Test::Ge => "ge",
            Test::Contains => "contains",
            Test::StartsWith => "starts_with",
            Test::EndsWith => "ends_with",
            Test::IsEmpty | Test::NotEmpty => "is_empty",
            Test::In => "in",
            Test::HasAny | Test::HasNone => "has_any",
            Test::HasAll => "has_all",
        }
    }

    fn from_op(op: &str) -> Option<Test> {
        [
            Test::Eq,
            Test::Ne,
            Test::Lt,
            Test::Le,
            Test::Gt,
            Test::Ge,
            Test::Contains,
            Test::StartsWith,
            Test::EndsWith,
        ]
        .into_iter()
        .find(|t| t.op() == op)
    }

    /// Whether the test exists for fields of this type (ADR 3 §3).
    pub fn fits(self, ty: FieldType) -> bool {
        match self {
            Test::IsEmpty | Test::NotEmpty => literal_type(ty).is_some(),
            // A multiple choice has no literal of its own (ADR 3 §3).
            Test::Eq | Test::Ne => literal_type(ty).is_some() && ty != FieldType::MultiChoice,
            Test::Lt | Test::Le | Test::Gt | Test::Ge => matches!(
                ty,
                FieldType::Number | FieldType::Date | FieldType::Time | FieldType::Datetime
            ),
            Test::Contains | Test::StartsWith | Test::EndsWith => ty.is_text(),
            Test::In => ty == FieldType::Choice,
            Test::HasAny | Test::HasAll | Test::HasNone => ty == FieldType::MultiChoice,
        }
    }
}

impl<'a> Filter<'a> {
    /// Reads an expression of the AST v1 that is one test of one field
    /// against one literal: `eq`, `ne`, the orderings and the text tests
    /// with `left` a field and `right` a literal, `is_empty` of a field, and
    /// `not` of that. Everything else of the AST waits for its compiler
    /// (package 2.4) and is refused here. `fields` are those the caller may use.
    pub fn from_ast(expr: &serde_json::Value, fields: &[&'a Field]) -> Result<Filter<'a>, Refusal> {
        let unsupported = refusal("view.filter_not_supported");
        let object = expr.as_object().ok_or(unsupported)?;
        let op = object
            .get("op")
            .and_then(|o| o.as_str())
            .ok_or(unsupported)?;
        let allowed = |keys: &[&str]| object.keys().all(|k| keys.contains(&k.as_str()));
        let field_of = |node: Option<&serde_json::Value>| -> Result<&'a Field, Refusal> {
            let node = node.and_then(|n| n.as_object()).ok_or(unsupported)?;
            if node.get("op").and_then(|o| o.as_str()) != Some("field") || node.len() != 2 {
                return Err(unsupported);
            }
            let name = node
                .get("name")
                .and_then(|n| n.as_str())
                .ok_or(unsupported)?;
            fields
                .iter()
                .copied()
                .find(|f| f.internal_name == name && f.physical_column.is_some())
                .ok_or(refusal("view.filter_field_unknown"))
        };
        // `in`, `has_any`, `has_all`: a field against a list of option literals.
        let listed = |test: Test| -> Result<Filter<'a>, Refusal> {
            let not_valid = refusal("view.filter_not_valid");
            if !allowed(&["op", "value", "list"]) {
                return Err(unsupported);
            }
            let field = field_of(object.get("value"))?;
            if !test.fits(field.ty) {
                // `in` exists for every type; here only for choices so far.
                return Err(if test == Test::In {
                    unsupported
                } else {
                    not_valid
                });
            }
            let list = object
                .get("list")
                .and_then(|l| l.as_array())
                .ok_or(not_valid)?;
            let mut ids = Vec::new();
            for lit in list {
                let lit = lit.as_object().ok_or(not_valid)?;
                if lit.get("op").and_then(|o| o.as_str()) != Some("lit")
                    || lit.get("type").and_then(|t| t.as_str()) != Some("choice")
                {
                    return Err(not_valid);
                }
                match Value::from_json(FieldType::Choice, lit.get("value").ok_or(not_valid)?) {
                    Ok(Value::Choice(id)) => ids.push(id),
                    _ => return Err(not_valid),
                }
            }
            ids.sort_unstable();
            ids.dedup();
            Ok(Filter {
                field,
                test,
                value: Value::Choices(ids),
                ci: false,
            })
        };
        match op {
            "in" => listed(Test::In),
            "has_any" => listed(Test::HasAny),
            "has_all" => listed(Test::HasAll),
            "is_empty" if allowed(&["op", "arg"]) => Ok(Filter {
                field: field_of(object.get("arg"))?,
                test: Test::IsEmpty,
                value: Value::Null,
                ci: false,
            }),
            "not" if allowed(&["op", "arg"]) => {
                let inner = Filter::from_ast(object.get("arg").ok_or(unsupported)?, fields)?;
                match inner.test {
                    Test::IsEmpty => Ok(Filter {
                        test: Test::NotEmpty,
                        ..inner
                    }),
                    Test::HasAny => Ok(Filter {
                        test: Test::HasNone,
                        ..inner
                    }),
                    _ => Err(unsupported),
                }
            }
            _ => {
                let test = Test::from_op(op).ok_or(unsupported)?;
                if !allowed(&["op", "left", "right", "ci"]) {
                    return Err(unsupported);
                }
                let field = field_of(object.get("left"))?;
                let not_valid = refusal("view.filter_not_valid");
                let lit = object
                    .get("right")
                    .and_then(|r| r.as_object())
                    .ok_or(unsupported)?;
                if lit.get("op").and_then(|o| o.as_str()) != Some("lit") {
                    return Err(unsupported);
                }
                let ci = match object.get("ci") {
                    None => false,
                    Some(serde_json::Value::Bool(ci)) => *ci,
                    Some(_) => return Err(not_valid),
                };
                let text = field.ty.is_text();
                if !test.fits(field.ty)
                    || lit.get("type").and_then(|t| t.as_str()) != literal_type(field.ty)
                    || (ci && !text)
                {
                    return Err(not_valid);
                }
                let value = lit.get("value").ok_or(not_valid)?;
                // A literal is never empty, and a text literal is taken as it is.
                let value = match (text, value) {
                    (true, serde_json::Value::String(s)) if !s.is_empty() => Value::Text(s.clone()),
                    (true, _) => return Err(not_valid),
                    (false, value) => Value::from_json(field.ty, value).map_err(|_| not_valid)?,
                };
                if value.is_null() {
                    return Err(not_valid);
                }
                Ok(Filter {
                    field,
                    test,
                    value,
                    ci,
                })
            }
        }
    }

    /// The filter as an expression of the AST v1.
    pub fn to_ast(&self) -> serde_json::Value {
        let field = serde_json::json!({ "op": "field", "name": self.field.internal_name });
        match self.test {
            Test::IsEmpty => serde_json::json!({ "op": "is_empty", "arg": field }),
            Test::NotEmpty => {
                serde_json::json!({ "op": "not", "arg": { "op": "is_empty", "arg": field } })
            }
            Test::In | Test::HasAny | Test::HasAll | Test::HasNone => {
                let ids: &[i32] = match &self.value {
                    Value::Choices(ids) => ids,
                    _ => &[],
                };
                let list: Vec<serde_json::Value> = ids
                    .iter()
                    .map(|id| serde_json::json!({ "op": "lit", "type": "choice", "value": id }))
                    .collect();
                let node =
                    serde_json::json!({ "op": self.test.op(), "value": field, "list": list });
                if self.test == Test::HasNone {
                    serde_json::json!({ "op": "not", "arg": node })
                } else {
                    node
                }
            }
            test => {
                let value = match &self.value {
                    // Second precision, as the AST writes instants.
                    Value::Instant(t) => serde_json::Value::String(
                        t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                    ),
                    other => other.to_json(),
                };
                let mut node = serde_json::json!({
                    "op": test.op(),
                    "left": field,
                    "right": { "op": "lit", "type": literal_type(self.field.ty), "value": value },
                });
                if self.ci {
                    node["ci"] = serde_json::Value::Bool(true);
                }
                node
            }
        }
    }
}

/// A compiled condition as a part of a statement. Its columns are
/// qualified with the physical name of the table, which is what a statement
/// built here selects from.
pub fn where_of(compiled: &Compiled) -> SimpleExpr {
    Expr::cust_with_values(compiled.sql.clone(), compiled.values.clone())
}

fn name(s: &str) -> Alias {
    Alias::new(s)
}

fn table(target: Target) -> (Alias, Alias) {
    (name(target.schema), name(&target.table.physical_name))
}

/// The column of a field. Fields without a column (link-many) have no place
/// in these statements; the callers pass fields with one.
fn column(field: &Field) -> Alias {
    name(field.physical_column.as_deref().unwrap_or_default())
}

/// A value as a bound parameter of the column's type.
fn bound(ty: FieldType, value: &Value) -> SimpleExpr {
    match value {
        Value::Null => match ty {
            FieldType::Number => Expr::val(Option::<String>::None).cast_as("numeric"),
            FieldType::Bool => Expr::val(Option::<bool>::None),
            FieldType::Date => Expr::val(Option::<chrono::NaiveDate>::None),
            FieldType::Time => Expr::val(Option::<chrono::NaiveTime>::None),
            FieldType::Datetime => Expr::val(Option::<DateTime<Utc>>::None),
            FieldType::Choice => Expr::val(Option::<i32>::None),
            FieldType::MultiChoice => Expr::val(Option::<String>::None).cast_as("integer[]"),
            FieldType::Files => Expr::val(Option::<String>::None).cast_as("bigint[]"),
            FieldType::User => Expr::val(Option::<Uuid>::None),
            FieldType::LinkOne
            | FieldType::File
            | FieldType::Signature
            | FieldType::DynamicChoice => Expr::val(Option::<i64>::None),
            FieldType::DynamicMultiChoice => Expr::val(Option::<String>::None).cast_as("bigint[]"),
            FieldType::Location => Expr::cust("NULL::meta.location"),
            FieldType::Duration => Expr::cust("NULL::interval"),
            FieldType::Appointment => Expr::cust("NULL::tstzrange"),
            _ => Expr::val(Option::<String>::None),
        },
        // From the start in to the end out.
        Value::Span(start, end) => Expr::cust_with_values(
            "tstzrange($1::timestamptz, $2::timestamptz, '[)')",
            [*start, *end],
        ),
        // Whole seconds.
        Value::Duration(seconds) => {
            Expr::cust_with_values("($1::bigint * interval '1 second')", [*seconds])
        }
        // The three parts, each bound; a missing one is NULL.
        Value::Location(place) => Expr::cust_with_exprs(
            "ROW($1, $2, $3)::meta.location",
            [
                Expr::val(place.address.clone()).cast_as("text"),
                Expr::val(place.point.map(|p| p.lat)).cast_as("double precision"),
                Expr::val(place.point.map(|p| p.lon)).cast_as("double precision"),
            ],
        ),
        Value::Text(s) => Expr::val(s.as_str()),
        // Exact decimals travel as text; the database reads them.
        Value::Number(s) => Expr::val(s.as_str()).cast_as("numeric"),
        Value::Bool(b) => Expr::val(*b),
        Value::Date(d) => Expr::val(*d),
        Value::Time(t) => Expr::val(*t),
        Value::Instant(t) => Expr::val(*t),
        Value::Choice(id) => Expr::val(*id),
        // An array travels as its text, which holds digits and commas only.
        Value::Choices(ids) => {
            let all: Vec<String> = ids.iter().map(i32::to_string).collect();
            Expr::val(format!("{{{}}}", all.join(","))).cast_as("integer[]")
        }
        Value::User(id) => Expr::val(*id),
        Value::Link(id) | Value::File(id) => Expr::val(*id),
        // As an array of options: digits and commas only.
        Value::Files(ids) | Value::Records(ids) => {
            let all: Vec<String> = ids.iter().map(i64::to_string).collect();
            Expr::val(format!("{{{}}}", all.join(","))).cast_as("bigint[]")
        }
    }
}

/// The select list: system columns, then the fields. Numbers are read as
/// text, so that no digit is lost on the way; a location as its JSON.
fn select(target: Target, fields: &[&Field]) -> SelectStatement {
    let mut query = Query::select();
    for system in [
        "id",
        "rev",
        "created_at",
        "created_by",
        "updated_at",
        "updated_by",
    ] {
        query.column(name(system));
    }
    for field in fields {
        let col = column(field);
        // A rollup: worked out from the linked records, as the reader sees them.
        if let Some(plan) = target.catalog.and_then(|c| c.rollup(field)) {
            let sql = rollup_sql(
                &plan,
                target.schema,
                &format!("{}.", target.table.physical_name),
            );
            let sql = if field.ty == FieldType::Number {
                format!("CAST({sql} AS text)")
            } else {
                sql
            };
            query.expr_as(Expr::cust(sql), col);
            continue;
        }
        if field.ty == FieldType::Number {
            query.expr_as(Expr::col(col.clone()).cast_as("text"), col);
        } else if field.ty == FieldType::Location {
            query.expr_as(
                Expr::cust_with_exprs("to_jsonb($1)::text", [Expr::col(col.clone())]),
                col,
            );
        } else if field.ty == FieldType::Appointment {
            // Its two ends as JSON: instants with their offset, whatever the session's settings.
            query.expr_as(
                Expr::cust_with_exprs(
                    "CASE WHEN $1 IS NOT NULL THEN json_build_object('start', lower($1), 'end', upper($1))::text END",
                    [Expr::col(col.clone())],
                ),
                col,
            );
        } else if field.ty == FieldType::Duration {
            // Whole seconds, whatever the style of intervals in the session.
            query.expr_as(
                Expr::cust_with_exprs("extract(epoch FROM $1)::bigint", [Expr::col(col.clone())]),
                col,
            );
        } else {
            query.column(col);
        }
    }
    query.from(table(target));
    query
}

/// The row with this id.
pub fn select_one(target: Target, fields: &[&Field], id: i64) -> Built {
    select(target, fields)
        .and_where(Expr::col(name("id")).eq(id))
        .build_sqlx(PostgresQueryBuilder)
}

/// The rows with these ids, in no order: for the labels of linked records.
pub fn select_many(target: Target, fields: &[&Field], ids: &[i64]) -> Built {
    select(target, fields)
        .and_where(Expr::col(name("id")).is_in(ids.iter().copied()))
        .build_sqlx(PostgresQueryBuilder)
}

/// Most characters of a search that are looked at.
pub const SEARCH_MAX: usize = 200;

/// Shortest part of a search that is looked for inside words: a trigram
/// index answers nothing shorter.
pub const SEARCH_INSIDE_MIN: usize = 3;

/// The text of a column as the search reads it: rich text without its
/// tags, the entities `rich::clean` writes read back (the HTML is clean, so
/// a `<` in it starts a tag). The search trigger of `no50kyear-ddl::engine`
/// and `search_condition` both use this.
pub fn search_text(column: &str, ty: FieldType) -> String {
    if ty == FieldType::Location {
        // The address; a point has no words.
        return format!("({column}).address");
    }
    if ty == FieldType::RichText {
        format!(
            "replace(replace(replace(replace(replace(regexp_replace({column}, '<[^>]*>', ' ', 'g'), \
             '&lt;', '<'), '&gt;', '>'), '&quot;', '\"'), '&nbsp;', ' '), '&amp;', '&')"
        )
    } else {
        format!("{column}::text")
    }
}

/// The condition "the record has this text", in one of two ways.
///
/// By words: every word of `text` as it stands, the last one also as the
/// beginning of a word — what someone sees who is still typing. The words
/// are read by the parser that reads the records (configuration `simple`),
/// so a number, an address or a part number is found as it was written.
///
/// Inside words: every part of `text` between blanks is somewhere in the
/// text of the record, large or small letters alike ("olt" finds "Bolt").
/// Only if every part has [`SEARCH_INSIDE_MIN`] characters; shorter ones
/// are found as words or beginnings of words only.
///
/// `fields` None: the columns `search` and `search_text` of the table,
/// which have the words and the text of all its searchable fields, each
/// with an index. Some: the text of these columns only, read as the
/// statement runs — for a caller who may not read every searchable field,
/// and so may not find by it either.
///
/// None for a text without anything to search for.
pub fn search_condition(
    table: &Table,
    text: &str,
    fields: Option<&[&Field]>,
) -> Option<expr::Compiled> {
    let terms = search_terms(text)?;
    let t = &table.physical_name;
    let (words, whole) = match fields {
        None => (format!("{t}.search"), format!("{t}.search_text")),
        Some([]) => ("NULL::tsvector".to_string(), "NULL::text".to_string()),
        Some(fields) => {
            let whole = format!(
                "concat_ws(' ', {})",
                fields
                    .iter()
                    .filter_map(|f| Some((f.physical_column.as_deref()?, f.ty)))
                    .map(|(column, ty)| search_text(&format!("{t}.{column}"), ty))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            (format!("to_tsvector('simple', {whole})"), whole)
        }
    };
    // A text of signs only reads as no word at all (an empty query, whose
    // text is empty): NULL, which finds nothing. The condition is only
    // ever a part of WHERE, where NULL is no match. `meta.search_ids`
    // (migration 42) writes the same condition.
    let mut sql = format!(
        "{words} @@ (NULLIF(plainto_tsquery('simple', CAST($1 AS text))::text, '') || ':*')::tsquery"
    );
    if !terms.inside.is_empty() {
        let inside: Vec<String> = (0..terms.inside.len())
            .map(|at| format!("{whole} ILIKE CAST(${} AS text)", at + 2))
            .collect();
        sql = format!("({sql} OR ({}))", inside.join(" AND "));
    }
    let mut values = vec![terms.text];
    values.extend(terms.inside);
    Some(expr::Compiled { sql, values })
}

/// What a search looks for, as [`search_condition`] and
/// `meta.search_ids` take it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchTerms {
    /// The text, without control characters, at most [`SEARCH_MAX`]
    /// characters: its words are looked for as words and beginnings.
    pub text: String,
    /// A pattern for `ILIKE` per part of the text, its signs escaped, if
    /// every part is long enough to be looked for inside words; else none.
    pub inside: Vec<String>,
}

/// The terms of a search; None for a text without a letter or digit.
pub fn search_terms(text: &str) -> Option<SearchTerms> {
    let text: String = text
        .chars()
        .filter(|c| !c.is_control())
        .take(SEARCH_MAX)
        .collect();
    if !text.chars().any(char::is_alphanumeric) {
        return None;
    }
    let parts: Vec<&str> = text.split_whitespace().collect();
    let inside = if parts.iter().all(|p| p.chars().count() >= SEARCH_INSIDE_MIN) {
        // The part as it stands: its signs are text, not patterns.
        parts
            .iter()
            .map(|p| {
                format!(
                    "%{}%",
                    p.replace('\\', "\\\\")
                        .replace('%', "\\%")
                        .replace('_', "\\_")
                )
            })
            .collect()
    } else {
        Vec::new()
    };
    Some(SearchTerms { text, inside })
}

/// The records among these ids: what `meta.search_ids` found, as one
/// condition on the key (PROGRESS Q158 d).
pub fn among(table: &Table, ids: &[i64]) -> expr::Compiled {
    let list: Vec<String> = ids.iter().map(i64::to_string).collect();
    expr::Compiled {
        sql: format!("{}.id = ANY (CAST($1 AS bigint[]))", table.physical_name),
        values: vec![format!("{{{}}}", list.join(","))],
    }
}

/// Whether some record of the table the caller sees holds this document in
/// this file field: one row or none. The permission check of a download.
pub fn select_holding(target: Target, field: &Field, document: i64) -> Built {
    Query::select()
        .expr(Expr::val(1))
        .from((name(target.schema), name(&target.table.physical_name)))
        .and_where(if field.ty == FieldType::Files {
            // "The array holds it", which the inverted index of the column answers.
            Expr::cust_with_exprs(
                "$1 @> $2",
                [
                    Expr::col(column(field)),
                    Expr::val(format!("{{{document}}}")).cast_as("bigint[]"),
                ],
            )
        } else {
            Expr::col(column(field)).eq(document)
        })
        .limit(1)
        .build_sqlx(PostgresQueryBuilder)
}

/// The records the caller sees that hold any of these documents in this
/// file field, with what the field holds (`id`, `docs`: the column as it
/// is — a number, or an array for several files), at most `limit`: the
/// records a file of the documents area is attached to.
pub fn select_holders(target: Target, field: &Field, documents: &[i64], limit: u64) -> Built {
    // The numbers as one text, made an array by the statement.
    let wanted = documents
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let mut query = Query::select();
    query
        .column(name("id"))
        .from((name(target.schema), name(&target.table.physical_name)));
    query.expr_as(Expr::col(column(field)), name("docs"));
    if field.ty == FieldType::Files {
        query.and_where(Expr::cust_with_exprs(
            "$1 && string_to_array($2, ',')::bigint[]",
            [Expr::col(column(field)), Expr::val(wanted)],
        ));
    } else {
        query.and_where(Expr::cust_with_exprs(
            "$1 = ANY (string_to_array($2, ',')::bigint[])",
            [Expr::col(column(field)), Expr::val(wanted)],
        ));
    }
    query
        .order_by(name("id"), sea_query::Order::Asc)
        .limit(limit)
        .build_sqlx(PostgresQueryBuilder)
}

/// Which of these records the caller sees that meet the condition: for a
/// choice from a table, whether what is chosen is on offer.
pub fn select_ids_where(target: Target, condition: Option<&Compiled>, ids: &[i64]) -> Built {
    let mut query = Query::select();
    query
        .column(name("id"))
        .from((name(target.schema), name(&target.table.physical_name)))
        .and_where(Expr::col(name("id")).is_in(ids.iter().copied()));
    if let Some(condition) = condition {
        query.and_where(where_of(condition));
    }
    query.build_sqlx(PostgresQueryBuilder)
}

/// The ids of the records the caller sees where `condition` holds (all,
/// without one), in their order, at most `limit`.
pub fn select_ids_matching(target: Target, condition: Option<&Compiled>, limit: u64) -> Built {
    let mut query = Query::select();
    query
        .column(name("id"))
        .from((name(target.schema), name(&target.table.physical_name)));
    if let Some(condition) = condition {
        query.and_where(where_of(condition));
    }
    query
        .order_by(name("id"), sea_query::Order::Asc)
        .limit(limit)
        .build_sqlx(PostgresQueryBuilder)
}

/// The ids of the records the caller sees that link to a record through
/// this link field, in their order.
pub fn select_linking(target: Target, field: &Field, record: i64) -> Built {
    Query::select()
        .column(name("id"))
        .from((name(target.schema), name(&target.table.physical_name)))
        .and_where(Expr::col(column(field)).eq(record))
        .order_by(name("id"), sea_query::Order::Asc)
        .build_sqlx(PostgresQueryBuilder)
}

/// Which column of a junction table holds the records of the side that asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    A,
    B,
}

impl Side {
    fn columns(self) -> (&'static str, &'static str) {
        match self {
            Side::A => ("a_id", "b_id"),
            Side::B => ("b_id", "a_id"),
        }
    }
}

/// The ids of the records a record is joined with in a junction table.
/// `junction` is the name the catalog checked.
pub fn junction_select(schema: &str, junction: &str, own: Side, id: i64) -> Built {
    let (own, other) = own.columns();
    Query::select()
        .column(name(other))
        .from((name(schema), name(junction)))
        .and_where(Expr::col(name(own)).eq(id))
        .order_by(name(other), Order::Asc)
        .build_sqlx(PostgresQueryBuilder)
}

/// The joins of several records in a junction table: (own, other) pairs,
/// for the ids given on the own side. `junction` is the name the catalog
/// checked.
pub fn junction_pairs(schema: &str, junction: &str, own: Side, ids: &[i64]) -> Built {
    let (own, other) = own.columns();
    Query::select()
        .columns([name(own), name(other)])
        .from((name(schema), name(junction)))
        .and_where(Expr::col(name(own)).is_in(ids.iter().copied()))
        .order_by(name(own), Order::Asc)
        .order_by(name(other), Order::Asc)
        .build_sqlx(PostgresQueryBuilder)
}

/// Joins a record with others; a pair that is joined already stays as it is.
pub fn junction_insert(schema: &str, junction: &str, own: Side, id: i64, others: &[i64]) -> Built {
    let (own, other) = own.columns();
    let mut query = Query::insert();
    query
        .into_table((name(schema), name(junction)))
        .columns([name(own), name(other)]);
    for linked in others {
        query.values_panic([Expr::val(id), Expr::val(*linked)]);
    }
    query
        .on_conflict(
            sea_query::OnConflict::columns([name("a_id"), name("b_id")])
                .do_nothing()
                .to_owned(),
        )
        .build_sqlx(PostgresQueryBuilder)
}

/// Takes joins of a record away.
pub fn junction_delete(schema: &str, junction: &str, own: Side, id: i64, others: &[i64]) -> Built {
    let (own, other) = own.columns();
    Query::delete()
        .from_table((name(schema), name(junction)))
        .and_where(Expr::col(name(own)).eq(id))
        .and_where(Expr::col(name(other)).is_in(others.iter().copied()))
        .build_sqlx(PostgresQueryBuilder)
}

/// Which part of an ordered table a page statement reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The rows with a value in the sort field, in its order; or all rows
    /// when the order is by id.
    WithValue,
    /// The rows without a value in the sort field, by id.
    WithoutValue,
}

/// Up to `limit` rows of one part of the table in the order of `sort`,
/// starting behind `after`.
pub fn select_page(
    target: Target,
    fields: &[&Field],
    filter: Option<&Compiled>,
    sort: Sort,
    part: Part,
    after: Option<&After>,
    limit: u64,
) -> Built {
    let mut query = select(target, fields);
    if let Some(filter) = filter {
        query.and_where(where_of(filter));
    }
    let id = || Expr::col(name("id"));
    match (sort.field, part) {
        (None, _) => {
            if let Some(after) = after {
                query.and_where(if sort.descending {
                    id().lt(after.id)
                } else {
                    id().gt(after.id)
                });
            }
            let order = if sort.descending {
                Order::Desc
            } else {
                Order::Asc
            };
            query.order_by(name("id"), order);
        }
        (Some(field), Part::WithValue) => {
            // The column of the table, named with the table: a bare name in
            // ORDER BY would be the select list's column of that name, and a
            // number is selected there as text ("7" sorts after "250").
            let col = (name(&target.table.physical_name), column(field));
            let by = |value| ordered(target, field, sort.linked, value);
            query.and_where(Expr::col(col.clone()).is_not_null());
            if let Some(after) = after {
                let here = Expr::tuple([by(Expr::col(col.clone())), id()]);
                let there = Expr::tuple([by(bound(field.ty, &after.value)), Expr::val(after.id)]);
                query.and_where(if sort.descending {
                    here.lt(there)
                } else {
                    here.gt(there)
                });
            }
            let order = if sort.descending {
                Order::Desc
            } else {
                Order::Asc
            };
            query
                .order_by_expr(by(Expr::col(col)), order.clone())
                .order_by(name("id"), order);
        }
        (Some(field), Part::WithoutValue) => {
            query.and_where(Expr::col(column(field)).is_null());
            if let Some(after) = after {
                query.and_where(id().gt(after.id));
            }
            query.order_by(name("id"), Order::Asc);
        }
    }
    query.limit(limit).build_sqlx(PostgresQueryBuilder)
}

/// One key of an order of several keys.
#[derive(Debug, Clone, Copy)]
pub struct Key<'a> {
    pub field: &'a Field,
    pub descending: bool,
    /// For a link field: what its records are ordered by (see [`Sort`]).
    pub linked: Option<Linked<'a>>,
}

/// The last row of the page before, in an order of several keys: its value
/// in each key (`Null` where it has none) and its id.
#[derive(Debug, Clone, PartialEq)]
pub struct AfterKeys {
    pub values: Vec<Value>,
    pub id: i64,
}

/// The rows strictly behind `after` in the order of `keys` from `at` on:
/// behind in this key (rows without a value come last in both directions),
/// or the same in this key and behind in the rest; with all keys the same,
/// by id.
fn behind(target: Target, keys: &[Key], after: &AfterKeys, at: usize) -> SimpleExpr {
    let Some(key) = keys.get(at) else {
        return Expr::col(name("id")).gt(after.id);
    };
    let col = || Expr::col((name(&target.table.physical_name), column(key.field)));
    let by = |value: SimpleExpr| Expr::expr(ordered(target, key.field, key.linked, value));
    let rest = behind(target, keys, after, at + 1);
    match after.values.get(at).unwrap_or(&Value::Null) {
        Value::Null => col().is_null().and(rest),
        value => {
            let here = || by(col());
            let there = || ordered(target, key.field, key.linked, bound(key.field.ty, value));
            let further = if key.descending {
                here().lt(there())
            } else {
                here().gt(there())
            };
            further.or(col().is_null()).or(here().eq(there()).and(rest))
        }
    }
}

/// Up to `limit` rows in the order of several keys, starting behind
/// `after`. Rows without a value in a key come last among those that are
/// the same in the keys before it; the id decides at the end. One statement:
/// without an index that fits, PostgreSQL sorts what the filter leaves.
pub fn select_sorted(
    target: Target,
    fields: &[&Field],
    filter: Option<&Compiled>,
    keys: &[Key],
    after: Option<&AfterKeys>,
    limit: u64,
) -> Built {
    let mut query = select(target, fields);
    if let Some(filter) = filter {
        query.and_where(where_of(filter));
    }
    if let Some(after) = after {
        query.and_where(behind(target, keys, after, 0));
    }
    for key in keys {
        // Named with the table: a number is in the select list as text.
        let col = (name(&target.table.physical_name), column(key.field));
        query.order_by_expr(Expr::col(col.clone()).is_null(), Order::Asc);
        query.order_by_expr(
            ordered(target, key.field, key.linked, Expr::col(col)),
            if key.descending {
                Order::Desc
            } else {
                Order::Asc
            },
        );
    }
    query
        .order_by(name("id"), Order::Asc)
        .limit(limit)
        .build_sqlx(PostgresQueryBuilder)
}

/// Where a record stands among the cards of the board of a view: the
/// number its `pos` has for the view (a column every table has, migration
/// 12: an object, internal name of a view → number), or its id if it was
/// never moved there. The name of the view is bound, not written.
fn place(view: &str) -> SimpleExpr {
    Expr::cust_with_values(
        "coalesce((pos ->> $1)::double precision, id::double precision)",
        [view],
    )
}

/// Up to `limit` rows in the order of the board of a view (see [`place`]).
pub fn select_placed(
    target: Target,
    view: &str,
    fields: &[&Field],
    filter: Option<&Compiled>,
    limit: u64,
) -> Built {
    let mut query = select(target, fields);
    if let Some(filter) = filter {
        query.and_where(where_of(filter));
    }
    query
        .order_by_expr(place(view), Order::Asc)
        .order_by(name("id"), Order::Asc)
        .limit(limit)
        .build_sqlx(PostgresQueryBuilder)
}

/// The place of the first row the filter leaves that is not `except`:
/// behind the row `after` (its place and id) if given, else the first of
/// all. One column, `place`; no row if there is none.
pub fn select_place_next(
    target: Target,
    view: &str,
    filter: Option<&Compiled>,
    except: i64,
    after: Option<(f64, i64)>,
) -> Built {
    let mut query = Query::select();
    query
        .expr_as(place(view), name("place"))
        .from(table(target))
        .and_where(Expr::col(name("id")).ne(except));
    if let Some(filter) = filter {
        query.and_where(where_of(filter));
    }
    if let Some((at, id)) = after {
        query.and_where(
            Expr::expr(place(view)).gt(at).or(Expr::expr(place(view))
                .eq(at)
                .and(Expr::col(name("id")).gt(id))),
        );
    }
    query
        .order_by_expr(place(view), Order::Asc)
        .order_by(name("id"), Order::Asc)
        .limit(1)
        .build_sqlx(PostgresQueryBuilder)
}

/// The place of one row the filter leaves. One column, `place`.
pub fn select_place(target: Target, view: &str, filter: Option<&Compiled>, id: i64) -> Built {
    let mut query = Query::select();
    query
        .expr_as(place(view), name("place"))
        .from(table(target))
        .and_where(Expr::col(name("id")).eq(id));
    if let Some(filter) = filter {
        query.and_where(where_of(filter));
    }
    query.build_sqlx(PostgresQueryBuilder)
}

/// Puts the row with this id at a place on the board of a view. Nothing
/// else of the row changes: no revision, no history. Returns the id if a
/// row was changed — none if the caller may not change the record.
pub fn set_place(target: Target, view: &str, id: i64, at: f64) -> Built {
    Query::update()
        .table(table(target))
        .value(
            name("pos"),
            Expr::cust_with_values(
                "coalesce(pos, '{}'::jsonb) || jsonb_build_object($1::text, $2::double precision)",
                [sea_query::Value::from(view), sea_query::Value::from(at)],
            ),
        )
        .and_where(Expr::col(name("id")).eq(id))
        .returning_col(name("id"))
        .build_sqlx(PostgresQueryBuilder)
}

/// A view got another internal name: the places of its board go with it.
pub fn rename_places(target: Target, from: &str, to: &str) -> Built {
    Query::update()
        .table(table(target))
        .value(
            name("pos"),
            Expr::cust_with_values(
                "(pos - $1::text) || jsonb_build_object($2::text, pos -> $1::text)",
                [from, to],
            ),
        )
        .and_where(Expr::cust_with_values("pos ? $1::text", [from]))
        .build_sqlx(PostgresQueryBuilder)
}

/// One row of [`select_groups`]: a group with what the footer says about
/// it, or the totals of all rows.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupRow {
    /// The row of the totals; its `keys` are all `Null`.
    pub total: bool,
    /// The value of each group field (`Null`: the records without one).
    pub keys: Vec<Value>,
    /// Records in the group.
    pub count: i64,
    /// One value for each aggregate asked for, in that order.
    pub aggregates: Vec<Value>,
}

/// A column of the table as the group statements name it.
fn qualified(target: Target, field: &Field) -> String {
    format!(
        "{}.{}",
        target.table.physical_name,
        field.physical_column.as_deref().unwrap_or_default()
    )
}

/// The groups of the rows a filter leaves, by the values of `groups`, each
/// with its number of rows and the aggregates asked for; first of all the
/// row of the totals. Up to `limit` groups, in the order of their values
/// with the records that have none last.
///
/// The statement is text with the values of the filter as `$1` …; every
/// name in it is a physical name of the catalog.
pub fn select_groups(
    target: Target,
    groups: &[&Field],
    aggregates: &[(&Field, Aggregate)],
    filter: Option<&Compiled>,
    limit: u64,
) -> (String, Vec<String>) {
    // Numbers leave the database as text, with every digit.
    let shown = |field: &Field, value: String| match field.ty {
        FieldType::Number => format!("CAST({value} AS text)"),
        _ => value,
    };
    let mut list = Vec::new();
    for (at, field) in groups.iter().enumerate() {
        list.push(format!(
            "{} AS g{at}",
            shown(field, qualified(target, field))
        ));
    }
    list.push("count(*) AS n".to_string());
    for (at, (field, aggregate)) in aggregates.iter().enumerate() {
        let col = qualified(target, field);
        let value = match aggregate {
            Aggregate::Count => format!("CAST(count({col}) AS text)"),
            Aggregate::Sum => format!("CAST(sum({col}) AS text)"),
            Aggregate::Avg => format!("CAST(trim_scale(round(avg({col}), 4)) AS text)"),
            Aggregate::Min => shown(field, format!("min({col})")),
            Aggregate::Max => shown(field, format!("max({col})")),
        };
        list.push(format!("{value} AS a{at}"));
    }
    let by: Vec<String> = groups.iter().map(|f| qualified(target, f)).collect();
    let mut sql = if by.is_empty() {
        format!("SELECT true AS total, {}", list.join(", "))
    } else {
        format!(
            "SELECT (GROUPING({}) > 0) AS total, {}",
            by.join(", "),
            list.join(", ")
        )
    };
    sql.push_str(&format!(
        " FROM {}.{}",
        target.schema, target.table.physical_name
    ));
    let mut values = Vec::new();
    if let Some(filter) = filter {
        sql.push_str(&format!(" WHERE {}", filter.sql));
        values = filter.values.clone();
    }
    if !by.is_empty() {
        let order: Vec<String> = by
            .iter()
            .map(|col| format!("({col} IS NULL), {col}"))
            .collect();
        sql.push_str(&format!(
            " GROUP BY GROUPING SETS (({}), ()) ORDER BY 1 DESC, {} LIMIT {}",
            by.join(", "),
            order.join(", "),
            limit.saturating_add(1)
        ));
    }
    (sql, values)
}

/// Reads a row of [`select_groups`] made for the same groups and aggregates.
pub fn read_group(
    row: &PgRow,
    groups: &[&Field],
    aggregates: &[(&Field, Aggregate)],
) -> Result<GroupRow, sqlx::Error> {
    let total: bool = row.try_get("total")?;
    let mut keys = Vec::with_capacity(groups.len());
    for (at, field) in groups.iter().enumerate() {
        keys.push(if total {
            Value::Null
        } else {
            read_value(row, &format!("g{at}"), field.ty)?
        });
    }
    let mut values = Vec::with_capacity(aggregates.len());
    for (at, (field, aggregate)) in aggregates.iter().enumerate() {
        let col = format!("a{at}");
        values.push(match aggregate {
            Aggregate::Count | Aggregate::Sum | Aggregate::Avg => row
                .try_get::<Option<String>, _>(col.as_str())?
                .map_or(Value::Null, Value::Number),
            Aggregate::Min | Aggregate::Max => read_value(row, &col, field.ty)?,
        });
    }
    Ok(GroupRow {
        total,
        keys,
        count: row.try_get("n")?,
        aggregates: values,
    })
}

/// A new row. `created_by` is the user of the session, as the insert policy
/// demands; fields not named get their default. Returns the new id.
pub fn insert(target: Target, values: &[(&Field, Value)]) -> Built {
    let mut columns = vec![name("created_by")];
    let mut row: Vec<SimpleExpr> = vec![Expr::cust("(SELECT meta.ctx_user())")];
    for (field, value) in values {
        columns.push(column(field));
        row.push(bound(field.ty, value));
    }
    Query::insert()
        .into_table(table(target))
        .columns(columns)
        .values_panic(row)
        .returning_col(name("id"))
        .build_sqlx(PostgresQueryBuilder)
}

/// Changes fields of the row with this id if it still has this revision.
/// Bumps the revision and notes who and when. Returns the id if a row was
/// changed.
pub fn update(target: Target, id: i64, rev: i64, values: &[(&Field, Value)]) -> Built {
    let mut query = Query::update();
    query.table(table(target));
    for (field, value) in values {
        query.value(column(field), bound(field.ty, value));
    }
    query
        .value(name("rev"), Expr::col(name("rev")).add(1))
        .value(name("updated_at"), Expr::current_timestamp())
        .value(name("updated_by"), Expr::cust("(SELECT meta.ctx_user())"))
        .and_where(Expr::col(name("id")).eq(id))
        .and_where(Expr::col(name("rev")).eq(rev))
        .returning_col(name("id"))
        .build_sqlx(PostgresQueryBuilder)
}

/// Deletes the row with this id; with a revision, only if it still has it.
/// Returns the id if a row was deleted.
pub fn delete(target: Target, id: i64, rev: Option<i64>) -> Built {
    let mut query = Query::delete();
    query
        .from_table(table(target))
        .and_where(Expr::col(name("id")).eq(id));
    if let Some(rev) = rev {
        query.and_where(Expr::col(name("rev")).eq(rev));
    }
    query
        .returning_col(name("id"))
        .build_sqlx(PostgresQueryBuilder)
}

/// Reads a row of one of the select statements above; `fields` as given there.
pub fn read(row: &PgRow, fields: &[&Field]) -> Result<StoredRow, sqlx::Error> {
    let mut values = Vec::with_capacity(fields.len());
    for field in fields {
        let col = field.physical_column.as_deref().unwrap_or_default();
        values.push(read_value(row, col, field.ty)?);
    }
    Ok(StoredRow {
        id: row.try_get("id")?,
        rev: row.try_get("rev")?,
        created_at: row.try_get("created_at")?,
        created_by: row.try_get("created_by")?,
        updated_at: row.try_get("updated_at")?,
        updated_by: row.try_get("updated_by")?,
        values,
    })
}

/// The value of a field's type in the column `col` of a row. Numbers are
/// expected as text, as every statement here selects them.
pub fn read_value(row: &PgRow, col: &str, ty: FieldType) -> Result<Value, sqlx::Error> {
    {
        let value = match ty {
            FieldType::Number => row.try_get::<Option<String>, _>(col)?.map(Value::Number),
            FieldType::Bool => row.try_get::<Option<bool>, _>(col)?.map(Value::Bool),
            FieldType::Date => row
                .try_get::<Option<chrono::NaiveDate>, _>(col)?
                .map(Value::Date),
            FieldType::Time => row
                .try_get::<Option<chrono::NaiveTime>, _>(col)?
                .map(Value::Time),
            FieldType::Datetime => row
                .try_get::<Option<DateTime<Utc>>, _>(col)?
                .map(Value::Instant),
            FieldType::Choice => row.try_get::<Option<i32>, _>(col)?.map(Value::Choice),
            // What is stored is taken as it is: ascending, as the service writes it.
            FieldType::MultiChoice => row
                .try_get::<Option<Vec<i32>>, _>(col)?
                .filter(|ids| !ids.is_empty())
                .map(|mut ids| {
                    ids.sort_unstable();
                    ids.dedup();
                    Value::Choices(ids)
                }),
            FieldType::User => row.try_get::<Option<Uuid>, _>(col)?.map(Value::User),
            FieldType::LinkOne | FieldType::DynamicChoice => {
                row.try_get::<Option<i64>, _>(col)?.map(Value::Link)
            }
            FieldType::DynamicMultiChoice => row
                .try_get::<Option<Vec<i64>>, _>(col)?
                .filter(|ids| !ids.is_empty())
                .map(|mut ids| {
                    ids.sort_unstable();
                    ids.dedup();
                    Value::Records(ids)
                }),
            FieldType::Duration => row.try_get::<Option<i64>, _>(col)?.map(Value::Duration),
            FieldType::Appointment => row
                .try_get::<Option<String>, _>(col)?
                .and_then(|text| serde_json::from_str(&text).ok())
                .and_then(|json| Value::from_json(FieldType::Appointment, &json).ok())
                .filter(|v| !v.is_null()),
            FieldType::File | FieldType::Signature => {
                row.try_get::<Option<i64>, _>(col)?.map(Value::File)
            }
            FieldType::Files => row
                .try_get::<Option<Vec<i64>>, _>(col)?
                .filter(|ids| !ids.is_empty())
                .map(Value::Files),
            // As JSON, as the select lists read it; what is stored was checked.
            FieldType::Location => row
                .try_get::<Option<String>, _>(col)?
                .and_then(|text| serde_json::from_str(&text).ok())
                .and_then(|json| Value::from_json(FieldType::Location, &json).ok())
                .filter(|v| !v.is_null()),
            _ => row.try_get::<Option<String>, _>(col)?.map(Value::Text),
        };
        Ok(value.unwrap_or(Value::Null))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use no50kyear_core::catalog::{FieldSettings, FieldState, TableSettings, TableState};

    fn field(id: i64, column: &str, ty: FieldType) -> Field {
        Field {
            id,
            tbl_id: 1,
            name: column.into(),
            internal_name: column.into(),
            physical_column: Some(column.into()),
            ty,
            position: id as i32,
            state: FieldState::Active,
            required: false,
            unique_values: false,
            indexed: false,
            searchable: false,
            default_value: None,
            settings: FieldSettings::default(),
            readable_roles: None,
            writable_roles: None,
            link: None,
            replaces_field_id: None,
        }
    }

    fn items() -> Table {
        Table {
            id: 1,
            app_id: 1,
            name: "Items".into(),
            internal_name: "items".into(),
            physical_name: "t_17".into(),
            icon: None,
            position: 1,
            state: TableState::Active,
            display_field_id: None,
            settings: TableSettings::default(),
            fields: Vec::new(),
        }
    }

    const SYSTEM: &str = r#""id", "rev", "created_at", "created_by", "updated_at", "updated_by""#;

    #[test]
    fn the_holders_of_documents_are_asked_with_the_numbers_as_one_array() {
        let table = items();
        let target = Target {
            schema: "ws_4",
            table: &table,
            catalog: None,
        };
        let one = field(5, "f_5", FieldType::File);
        let (sql, _) = select_holders(target, &one, &[3, 1], 500);
        assert_eq!(
            sql,
            r#"SELECT "id", "f_5" AS "docs" FROM "ws_4"."t_17" WHERE "f_5" = ANY (string_to_array($1, ',')::bigint[]) ORDER BY "id" ASC LIMIT $2"#
        );
        let many = field(6, "f_6", FieldType::Files);
        let (sql, _) = select_holders(target, &many, &[3], 500);
        assert!(
            sql.contains(r#"WHERE "f_6" && string_to_array($1, ',')::bigint[]"#),
            "{sql}"
        );
    }

    #[test]
    fn statements_name_physical_objects_and_bind_every_value() {
        let table = items();
        let target = Target {
            schema: "ws_4",
            table: &table,
            catalog: None,
        };
        let (name, stock) = (
            field(1, "f_1", FieldType::Text),
            field(2, "f_2", FieldType::Number),
        );
        let fields = [&name, &stock];

        let (sql, _) = select_one(target, &fields, 7);
        assert_eq!(
            sql,
            format!(
                r#"SELECT {SYSTEM}, "f_1", CAST("f_2" AS text) AS "f_2" FROM "ws_4"."t_17" WHERE "id" = $1"#
            )
        );
        // A value with a quote in it is a parameter, whatever it says.
        let hostile = Value::Text("'; DROP TABLE x; --".into());
        let (sql, _) = insert(
            target,
            &[
                (&name, hostile.clone()),
                (&stock, Value::Number("1.50".into())),
            ],
        );
        assert_eq!(
            sql,
            r#"INSERT INTO "ws_4"."t_17" ("created_by", "f_1", "f_2") VALUES ((SELECT meta.ctx_user()), $1, CAST($2 AS numeric)) RETURNING "id""#
        );
        let (sql, _) = update(target, 7, 3, &[(&name, hostile), (&stock, Value::Null)]);
        assert_eq!(
            sql,
            r#"UPDATE "ws_4"."t_17" SET "f_1" = $1, "f_2" = CAST($2 AS numeric), "rev" = "rev" + $3, "updated_at" = CURRENT_TIMESTAMP, "updated_by" = (SELECT meta.ctx_user()) WHERE "id" = $4 AND "rev" = $5 RETURNING "id""#
        );
        let (sql, _) = delete(target, 7, Some(3));
        assert_eq!(
            sql,
            r#"DELETE FROM "ws_4"."t_17" WHERE "id" = $1 AND "rev" = $2 RETURNING "id""#
        );
        let (sql, _) = delete(target, 7, None);
        assert_eq!(
            sql,
            r#"DELETE FROM "ws_4"."t_17" WHERE "id" = $1 RETURNING "id""#
        );
    }

    #[test]
    fn a_number_is_ordered_as_a_number_though_it_is_selected_as_text() {
        let table = items();
        let target = Target {
            schema: "ws_4",
            table: &table,
            catalog: None,
        };
        let stock = field(2, "f_2", FieldType::Number);
        let sort = Sort {
            linked: None,
            field: Some(&stock),
            descending: true,
        };
        let (sql, _) = select_page(target, &[&stock], None, sort, Part::WithValue, None, 51);
        // The select list has the text; the order names the column of the table.
        assert!(sql.contains(r#"CAST("f_2" AS text) AS "f_2""#), "{sql}");
        assert!(
            sql.ends_with(r#"ORDER BY "t_17"."f_2" DESC, "id" DESC LIMIT $1"#),
            "{sql}"
        );
    }

    #[test]
    fn pages_are_ordered_with_empty_values_last_in_both_directions() {
        let table = items();
        let target = Target {
            schema: "ws_4",
            table: &table,
            catalog: None,
        };
        let stock = field(2, "f_2", FieldType::Number);
        let from = format!(r#"SELECT {SYSTEM} FROM "ws_4"."t_17""#);
        let page = |sort: Sort, part, after: Option<&After>| {
            select_page(target, &[], None, sort, part, after, 51).0
        };
        let after = After {
            value: Value::Number("12.5".into()),
            id: 40,
        };
        let by_id = |descending| Sort {
            linked: None,
            field: None,
            descending,
        };
        let by_stock = |descending| Sort {
            linked: None,
            field: Some(&stock),
            descending,
        };

        assert_eq!(
            page(by_id(false), Part::WithValue, None),
            format!(r#"{from} ORDER BY "id" ASC LIMIT $1"#)
        );
        assert_eq!(
            page(by_id(true), Part::WithValue, Some(&after)),
            format!(r#"{from} WHERE "id" < $1 ORDER BY "id" DESC LIMIT $2"#)
        );
        assert_eq!(
            page(by_stock(false), Part::WithValue, None),
            format!(
                r#"{from} WHERE "t_17"."f_2" IS NOT NULL ORDER BY "t_17"."f_2" ASC, "id" ASC LIMIT $1"#
            )
        );
        assert_eq!(
            page(by_stock(false), Part::WithValue, Some(&after)),
            format!(
                r#"{from} WHERE "t_17"."f_2" IS NOT NULL AND ("t_17"."f_2", "id") > (CAST($1 AS numeric), $2) ORDER BY "t_17"."f_2" ASC, "id" ASC LIMIT $3"#
            )
        );
        assert_eq!(
            page(by_stock(true), Part::WithValue, Some(&after)),
            format!(
                r#"{from} WHERE "t_17"."f_2" IS NOT NULL AND ("t_17"."f_2", "id") < (CAST($1 AS numeric), $2) ORDER BY "t_17"."f_2" DESC, "id" DESC LIMIT $3"#
            )
        );
        // The rows without a value follow by id, whichever way the others were ordered.
        for descending in [false, true] {
            assert_eq!(
                page(by_stock(descending), Part::WithoutValue, Some(&after)),
                format!(r#"{from} WHERE "f_2" IS NULL AND "id" > $1 ORDER BY "id" ASC LIMIT $2"#)
            );
        }
    }
}
