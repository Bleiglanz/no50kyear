// SPDX-License-Identifier: MIT OR Apache-2.0

//! The DDL engine: tables, scalar fields, and choice fields with their options.
//!
//! A [`Change`] is planned into catalog writes and SQL statements, each with
//! a [`Class`]. [`plan`] runs the whole change in a transaction and rolls it
//! back, which yields the exact statements for the confirmation dialog;
//! [`apply`] runs the same and commits (ADR 1 §5). Statements that must not
//! run inside the transaction (index builds, validating a constraint,
//! refreshing the search column) become follow-ups, run by [`crate::followup`].
//!
//! Every identifier in a statement is a physical name this engine made
//! (`ws_<n>`, `t_<n>`, `f_<n>`) or an internal name the catalog has checked;
//! values (defaults) are quoted here. Nothing comes from a request as text.
//!
//! A choice column holds the id of an option (`integer`), a multiple-choice
//! column several (`integer[]`), a user column the id of a user (`uuid`).
//! None of them has a foreign key into `meta`: the record service checks
//! what is written, and this engine deletes an option only while no record
//! holds it (PROGRESS Q89).
//!
//! The type of a field in a table that has records changes in three steps
//! (ADR 1 §6): *expand* — a new column, kept in step by a trigger, with a
//! catalog row of its own in the state `pending`; *backfill* — the rows
//! there are, in small batches, as a follow-up; *contract* — the field
//! takes the new column and the old one goes to the trash, as a follow-up
//! too ([`contract`]). Until then the field reads and writes as before.
//!
//! A link from one table to another is a `bigint` column with a foreign key
//! (made `NOT VALID`, validated and indexed afterwards) and a field without
//! a column on the other table, which lists the records that link here. A
//! link between many and many is a junction table with a field on each
//! side. Either way one relation, two fields, made, trashed, restored and
//! purged together.
//!
//! Not here yet: files.

use crate::structure::{
    self, Actor, Tx, app_id, checked_internal_name, checked_name, done, free_name, internal,
};
use no50kyear_auth::Principal;
use no50kyear_catalog::Db;
use no50kyear_catalog::cache::announce_change;
use no50kyear_core::catalog::{
    COLORS, ChoiceSource, FieldSettings, FieldType, Locale, NoOverlap, OnDelete, is_icon,
    is_physical_column, is_physical_table, is_schema_name,
};
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use no50kyear_core::value::{CHOICE_SEPARATOR, CHOICES_MAX, is_email, is_phone, is_url};
use no50kyear_jobs::NewJob;
use serde_json::{Value, json};
use sqlx::Row;

mod automations;
mod links;
mod rules;
mod syncs;

pub use links::{ShareInput, share, unshare};
pub use rules::RuleInput;

/// The job that runs the follow-ups of a workspace.
pub const FOLLOWUP_JOB: &str = "structure.followups";

/// How heavy a statement is (ADR 1 §6). The class of a change is the highest
/// of its statements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    /// Catalog only, or a statement that does not depend on the number of rows.
    Instant,
    /// Reads the whole table without blocking writers; runs as a follow-up.
    Scan,
    /// Rewrites every row in batches; runs as a follow-up.
    Rewrite,
    /// Takes something away from users. Needs confirmation.
    Destructive,
}

impl Class {
    pub fn as_str(self) -> &'static str {
        match self {
            Class::Instant => "instant",
            Class::Scan => "scan",
            Class::Rewrite => "rewrite",
            Class::Destructive => "destructive",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    pub sql: String,
    pub class: Class,
    /// Runs after the transaction, as a follow-up.
    pub later: bool,
}

/// What a change does, as shown before it is confirmed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub class: Class,
    pub statements: Vec<Statement>,
    /// A change of type: the values there are that have no form in the new
    /// type. The field will be empty in those records; the old values stay
    /// in the column that goes to the trash.
    pub unconvertible: i64,
}

/// A change that was applied.
#[derive(Debug, Clone)]
pub struct Applied {
    pub plan: Plan,
    pub migration_id: i64,
    /// Internal name of the table afterwards (None: it was purged).
    pub table: Option<String>,
    /// Internal name of the field afterwards, for changes of one field.
    pub field: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct TableInput {
    pub name: String,
    /// Empty: made from the name.
    pub internal_name: String,
    pub icon: Option<String>,
    /// The field that stands for a record of the table where it is linked:
    /// its internal name. None leaves it as it is, an empty name takes it
    /// away (the first text field then stands for the record).
    pub display_field: Option<String>,
    /// A new table only: it starts with a field for several files of this
    /// name — the attachments of its records (ADR 11).
    pub attachments: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FieldInput {
    pub name: String,
    /// Empty: made from the name.
    pub internal_name: String,
    pub ty: FieldType,
    pub required: bool,
    pub unique: bool,
    pub indexed: bool,
    pub searchable: bool,
    /// The default in its canonical form (ADR 3): a string for text, a
    /// decimal string for numbers, a boolean, ISO strings for dates and
    /// times. None: no default.
    pub default: Option<Value>,
    /// Choice fields: the options, in their order. None leaves them as
    /// they are. An option of the field that is not listed is deleted,
    /// which is refused while a record holds it.
    pub options: Option<Vec<OptionInput>>,
    /// Link fields: where the link goes. Needed when the field is made;
    /// afterwards only what happens on deletion can change.
    pub link: Option<LinkInput>,
    /// Who may read and write the field, beyond what the rules of the
    /// table say. None leaves it as it is (for a new field: no limit).
    pub roles: Option<FieldRoles>,
    /// What the type says beyond itself (no overlap of appointments). None
    /// leaves them as they are; what does not belong to the type is dropped.
    pub settings: Option<FieldSettings>,
}

/// The roles a field is for. Administrators always may; for everyone else
/// the rule of the table comes first, and this narrows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FieldRoles {
    /// The roles that see the field. None: whoever sees the record.
    pub readable: Option<Vec<String>>,
    /// The roles that change the field. None: whoever may change the record.
    pub writable: Option<Vec<String>>,
}

/// The other end of a link field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkInput {
    /// Internal name of the table the field links to.
    pub target: String,
    /// A `link_many` field only: both sides hold many (a junction table).
    /// Otherwise the other table gets the `link_one` field of the relation.
    pub many_to_many: bool,
    /// What happens to the records that link to a record when it is deleted.
    pub on_delete: OnDelete,
    /// The name of the field the other table gets. Empty: the name of this table.
    pub reverse_name: String,
}

impl LinkInput {
    pub fn to(target: &str) -> LinkInput {
        LinkInput {
            target: target.to_string(),
            many_to_many: false,
            on_delete: OnDelete::Restrict,
            reverse_name: String::new(),
        }
    }
}

/// One option of a choice field.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OptionInput {
    /// None: a new option.
    pub id: Option<i32>,
    /// The label in the main language of the workspace.
    pub label: String,
    /// (language, label) in the other languages. An empty label is none.
    pub translations: Vec<(String, String)>,
    /// One of the colours of [`COLORS`].
    pub color: Option<String>,
    /// Kept in the records that hold it, not offered for new ones.
    pub archived: bool,
    /// Shown before the label (`catalog::is_icon`); None or empty: none.
    pub icon: Option<String>,
}

impl OptionInput {
    pub fn new(label: &str) -> OptionInput {
        OptionInput {
            label: label.to_string(),
            ..OptionInput::default()
        }
    }
}

/// Most options a choice field can have.
pub const OPTIONS_MAX: usize = 500;
/// Longest label of an option, in characters.
pub const OPTION_LABEL_MAX: usize = 100;

impl FieldInput {
    pub fn new(name: &str, ty: FieldType) -> FieldInput {
        FieldInput {
            name: name.to_string(),
            internal_name: String::new(),
            ty,
            required: false,
            unique: false,
            indexed: false,
            searchable: false,
            default: None,
            options: None,
            link: None,
            roles: None,
            settings: None,
        }
    }
}

/// One structure change. Tables are addressed by their internal name, which
/// is unique in a workspace; fields by theirs within the table.
#[derive(Debug, Clone)]
pub enum Change {
    CreateTable {
        app: String,
        table: TableInput,
    },
    /// Name, internal name and icon: catalog only.
    UpdateTable {
        table: String,
        input: TableInput,
    },
    /// Takes the table away from users and keeps it; reversible.
    TrashTable {
        table: String,
    },
    RestoreTable {
        table: String,
    },
    /// Drops a trashed table with its records. Cannot be undone.
    PurgeTable {
        table: String,
    },
    AddField {
        table: String,
        field: FieldInput,
    },
    UpdateField {
        table: String,
        field: String,
        input: FieldInput,
    },
    /// Takes the field away from users and keeps the column; reversible.
    TrashField {
        table: String,
        field: String,
    },
    RestoreField {
        table: String,
        field: String,
    },
    /// Drops the column of a trashed field. Cannot be undone.
    PurgeField {
        table: String,
        field: String,
    },
    /// The permission rules of a table, all of them: who may read, create,
    /// edit and delete its records, and under which condition. An action
    /// without a rule is for administrators only.
    SetRules {
        table: String,
        rules: Vec<RuleInput>,
    },
}

/// The field types there are so far and their column types.
pub fn column_type(ty: FieldType) -> Option<&'static str> {
    match ty {
        FieldType::Text
        | FieldType::Multiline
        | FieldType::RichText
        | FieldType::Email
        | FieldType::Phone
        | FieldType::Url => Some("text"),
        FieldType::Choice => Some("integer"),
        FieldType::MultiChoice => Some("integer[]"),
        FieldType::User => Some("uuid"),
        // The id of the record it links to. A `link_many` field has no column.
        FieldType::LinkOne => Some("bigint"),
        // The id of its document (`meta.document`); several files have no column.
        FieldType::File | FieldType::Signature => Some("bigint"),
        // The ids of its documents in their order (ADR 11).
        FieldType::Files => Some("bigint[]"),
        FieldType::Number => Some("numeric"),
        FieldType::Bool => Some("boolean"),
        FieldType::Date => Some("date"),
        FieldType::Time => Some("time"),
        FieldType::Datetime => Some("timestamptz"),
        // Address, latitude, longitude in one value (migration 13).
        FieldType::Location => Some("meta.location"),
        // The id of a record of the source table, or the ids of several,
        // ascending; no foreign key (PROGRESS Q122).
        FieldType::DynamicChoice => Some("bigint"),
        FieldType::DynamicMultiChoice => Some("bigint[]"),
        // Whole seconds, written as such (plan 5.1).
        FieldType::Duration => Some("interval"),
        // From a start up to an end (plan 5.1); `meta.field.settings` may
        // hold it to "no two overlap".
        FieldType::Appointment => Some("tstzrange"),
        // `#rrggbb`; the name of an icon (`no50kyear_core::icon`).
        FieldType::Color | FieldType::Icon => Some("text"),
        _ => None,
    }
}

/// The condition "the column has a value", for the constraint of a field
/// that is required. A location is a row value, for which `IS NOT NULL`
/// would ask that every part is there.
fn has_value(column: &str, ty: FieldType) -> String {
    if ty == FieldType::Location {
        format!("NOT ({column} IS NULL)")
    } else {
        format!("{column} IS NOT NULL")
    }
}

/// Names a field cannot have: the system columns of every table, which sit
/// next to the fields in the readable view.
pub const RESERVED_FIELD_NAMES: [&str; 8] = [
    "id",
    "created_at",
    "created_by",
    "updated_at",
    "updated_by",
    "rev",
    "search",
    "search_text",
];

// ---------------------------------------------------------------- SQL text

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn canonical_decimal(s: &str) -> bool {
    let unsigned = s.strip_prefix('-').unwrap_or(s);
    let (whole, fraction) = match unsigned.split_once('.') {
        Some((w, f)) => (w, Some(f)),
        None => (unsigned, None),
    };
    let digits = |d: &str| !d.is_empty() && d.len() <= 100 && d.bytes().all(|b| b.is_ascii_digit());
    digits(whole) && fraction.is_none_or(digits)
}

/// The default as an SQL literal of the column type, or None if the value
/// does not fit the type.
pub fn default_literal(ty: FieldType, value: &Value) -> Option<String> {
    match (ty, value) {
        (FieldType::Text | FieldType::Multiline, Value::String(s)) => {
            (!s.contains('\0') && s.len() <= 10_000).then(|| quoted(s))
        }
        (FieldType::Email, Value::String(s)) => is_email(s).then(|| quoted(s)),
        (FieldType::Phone, Value::String(s)) => is_phone(s).then(|| quoted(s)),
        (FieldType::Url, Value::String(s)) => is_url(s).then(|| quoted(s)),
        (FieldType::Color, Value::String(s)) => {
            no50kyear_core::value::is_color(s).then(|| quoted(s))
        }
        (FieldType::Icon, Value::String(s)) => no50kyear_core::icon::path(s).map(|_| quoted(s)),
        (FieldType::Duration, Value::Number(n)) => n
            .as_i64()
            .filter(|s| s.abs() <= no50kyear_core::format::DURATION_MAX)
            .map(|s| format!("'{s} seconds'::interval")),
        // The ids of options: digits only. That they are options of the
        // field is checked where the options are known.
        (FieldType::Choice, value) => default_options(value)
            .filter(|ids| ids.len() == 1 && value.is_number())
            .map(|ids| ids[0].to_string()),
        (FieldType::MultiChoice, value) => default_options(value)
            .filter(|ids| !ids.is_empty() && value.is_array())
            .map(|ids| {
                let all: Vec<String> = ids.iter().map(i32::to_string).collect();
                format!("'{{{}}}'::integer[]", all.join(","))
            }),
        (FieldType::Number, Value::String(s)) => canonical_decimal(s).then(|| s.clone()),
        (FieldType::Bool, Value::Bool(b)) => Some(b.to_string()),
        (FieldType::Date, Value::String(s)) => chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
            .ok()
            .map(|d| format!("'{}'::date", d.format("%Y-%m-%d"))),
        (FieldType::Time, Value::String(s)) => chrono::NaiveTime::parse_from_str(s, "%H:%M:%S")
            .or_else(|_| chrono::NaiveTime::parse_from_str(s, "%H:%M"))
            .ok()
            .map(|t| format!("'{}'::time", t.format("%H:%M:%S"))),
        (FieldType::Datetime, Value::String(s)) => {
            chrono::DateTime::parse_from_rfc3339(s).ok().map(|t| {
                format!(
                    "'{}'::timestamptz",
                    t.to_utc().format("%Y-%m-%dT%H:%M:%S%.fZ")
                )
            })
        }
        _ => None,
    }
}

/// The option ids of a default in its canonical form: one number, or an
/// ascending list of them without repetition.
fn default_options(value: &Value) -> Option<Vec<i32>> {
    let id = |v: &Value| {
        v.as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .filter(|n| *n > 0)
    };
    match value {
        Value::Number(_) => id(value).map(|n| vec![n]),
        Value::Array(all) => {
            let ids: Vec<i32> = all.iter().map(id).collect::<Option<_>>()?;
            (ids.len() <= CHOICES_MAX && ids.windows(2).all(|pair| pair[0] < pair[1]))
                .then_some(ids)
        }
        _ => None,
    }
}

/// A field as the statements need it.
#[derive(Debug, Clone)]
struct Column {
    name: String,
    internal_name: String,
    searchable: bool,
    ty: FieldType,
}

/// The function behind the search trigger: the searchable fields of the
/// table as one text (`search_text`, found by with a trigram index — a
/// search inside words) and as its words (`search`, a `tsvector`, ADR 1
/// §7). `simple` because the content is in any language. Migration 7
/// writes the same function for tables made before it.
fn search_function(schema: &str, table: &str, columns: &[Column]) -> String {
    let parts: Vec<String> = columns
        .iter()
        .filter(|c| c.searchable)
        .map(|c| no50kyear_query::search_text(&format!("NEW.{}", c.name), c.ty))
        .collect();
    let body = if parts.is_empty() {
        "NEW.search := NULL; NEW.search_text := NULL;".to_string()
    } else {
        format!(
            "NEW.search_text := concat_ws(' ', {}); \
             NEW.search := to_tsvector('simple', coalesce(NEW.search_text, ''));",
            parts.join(", ")
        )
    };
    format!(
        "CREATE OR REPLACE FUNCTION {schema}.{table}_search() RETURNS trigger LANGUAGE plpgsql AS $nx$ \
         BEGIN {body} RETURN NEW; END $nx$"
    )
}

/// Refreshes `search` and `search_text` of the rows with an id in
/// `[$1, $2)`. Touches nothing else: no `rev`, no `updated_at`.
fn search_backfill(schema: &str, table: &str, columns: &[Column]) -> String {
    let parts: Vec<String> = columns
        .iter()
        .filter(|c| c.searchable)
        .map(|c| no50kyear_query::search_text(&c.name, c.ty))
        .collect();
    let (words, text) = if parts.is_empty() {
        ("NULL".to_string(), "NULL".to_string())
    } else {
        let text = format!("concat_ws(' ', {})", parts.join(", "));
        (format!("to_tsvector('simple', {text})"), text)
    };
    format!(
        "UPDATE {schema}.{table} SET search = {words}, search_text = {text} WHERE id >= $1 AND id < $2 \
         AND (search IS DISTINCT FROM {words} OR search_text IS DISTINCT FROM {text})"
    )
}

fn role_list(roles: &[&str]) -> String {
    let all: Vec<String> = roles.iter().map(|r| quoted(r)).collect();
    format!("ARRAY[{}]::text[]", all.join(", "))
}

/// What `no50kyear_app` may do with the table itself: read and delete rows, set
/// `created_by` on insert and the bookkeeping columns on update. Field
/// columns are granted one by one; `id` and `created_at` never (ADR 2 §2).
fn table_grants(schema: &str, table: &str) -> Vec<String> {
    let on = format!("ON {schema}.{table} TO no50kyear_app");
    vec![
        format!("GRANT SELECT, DELETE {on}"),
        format!("GRANT INSERT (created_by) {on}"),
        // `pos`: where the record stands on the boards of the table (migration 12 for older tables).
        format!("GRANT UPDATE (rev, updated_at, updated_by, pos) {on}"),
    ]
}

/// The trigger that writes every change of a field into the history of the
/// workspace. Its argument is the catalog id of the table.
fn history_trigger(schema: &str, table: &str, table_id: i64) -> String {
    history_trigger_without(schema, table, table_id, &[])
}

/// The history trigger of a table that leaves out the columns of running
/// type changes: what happens in them is no change of a record (migration 4).
fn history_trigger_without(schema: &str, table: &str, table_id: i64, skip: &[String]) -> String {
    let skip = if skip.is_empty() {
        String::new()
    } else {
        format!(", '{}'", skip.join(","))
    };
    format!(
        "CREATE TRIGGER nx_history AFTER INSERT OR UPDATE OR DELETE ON {schema}.{table} \
         FOR EACH ROW EXECUTE FUNCTION meta.record_history('{table_id}'{skip})"
    )
}

/// How a value of one type becomes a value of another: an SQL expression
/// over `src`, the old column. It gives NULL for what has no form in the
/// new type and never raises, whatever the settings of the session. `to`
/// is the catalog id of the field that will hold the result (its options
/// are what a text is matched against). None: there is no such conversion,
/// and the type changes only while the table is empty.
fn conversion(old: FieldType, new: FieldType, src: &str, to: i64) -> Option<String> {
    let t = format!("btrim({src})");
    let from_text = |pattern: &str, ty: &str| {
        format!("CASE WHEN {t} ~ '{pattern}' AND pg_input_is_valid({t}, '{ty}') THEN {t}::{ty} END")
    };
    let text = matches!(new, FieldType::Text | FieldType::Multiline);
    match (old, new) {
        (old, FieldType::Number) if old.is_text() => {
            Some(from_text("^-?[0-9]{1,40}(\\.[0-9]{1,20})?$", "numeric"))
        }
        (old, FieldType::Bool) if old.is_text() => Some(format!(
            "CASE WHEN lower({t}) IN ('true', 'yes', 'ja', '1') THEN true \
             WHEN lower({t}) IN ('false', 'no', 'nein', '0') THEN false END"
        )),
        (old, FieldType::Date) if old.is_text() => {
            Some(from_text("^[0-9]{4}-[0-9]{2}-[0-9]{2}$", "date"))
        }
        (old, FieldType::Time) if old.is_text() => {
            Some(from_text("^[0-9]{2}:[0-9]{2}(:[0-9]{2})?$", "time"))
        }
        // With its offset, so that the time zone of the session has no say.
        (old, FieldType::Datetime) if old.is_text() => Some(from_text(
            "^[0-9]{4}-[0-9]{2}-[0-9]{2}[T ][0-9]{2}:[0-9]{2}(:[0-9]{2})?(Z|[+-][0-9]{2}:[0-9]{2})$",
            "timestamptz",
        )),
        (old, FieldType::Choice) if old.is_text() => Some(format!(
            "(SELECT o.id FROM meta.choice_option o WHERE o.field_id = {to} AND lower(o.label) = lower({t}) \
              ORDER BY o.archived, o.position, o.id LIMIT 1)"
        )),
        (FieldType::Number | FieldType::Bool, _) if text => Some(format!("{src}::text")),
        (FieldType::Date, _) if text => Some(format!("to_char({src}, 'YYYY-MM-DD')")),
        (FieldType::Time, _) if text => Some(format!("to_char({src}, 'HH24:MI:SS')")),
        (FieldType::Datetime, _) if text => Some(format!(
            "to_char({src} AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')"
        )),
        (FieldType::Choice, _) if text => Some(format!(
            "(SELECT o.label FROM meta.choice_option o WHERE o.id = {src})"
        )),

        (FieldType::MultiChoice, _) if text => Some(format!(
            "(SELECT string_agg(o.label, '; ' ORDER BY o.position, o.id) FROM meta.choice_option o \
              WHERE o.id = ANY ({src}))"
        )),
        (FieldType::Choice, FieldType::MultiChoice) => {
            Some(format!("CASE WHEN {src} IS NOT NULL THEN ARRAY[{src}] END"))
        }
        (FieldType::MultiChoice, FieldType::Choice) => Some(format!(
            "CASE WHEN cardinality({src}) = 1 THEN {src}[1] END"
        )),
        _ => None,
    }
}

/// What the database itself holds a column of this type to (PROGRESS Q89
/// a): the form of an e-mail address, a phone number, a web address — not
/// stricter than `no50kyear_core::value`, which is what the pages say no
/// with — and that a choice is an option and a user a user. (name of the
/// constraint, the statement that adds it without looking at the rows
/// there are.) Only columns in use have it; a multiple choice is an array
/// and cannot.
/// The catalog tables that columns of every workspace reference: options
/// (`f_<n>_ref` of a choice) and people (of a user field). A foreign key to
/// one of them, made or dropped, locks it `SHARE ROW EXCLUSIVE`; two
/// structure changes that had both written options before asking for that
/// lock waited for each other (PROGRESS Q158 a). So a change takes the lock
/// before it writes there or adds or drops such a key — always options
/// before people — and changes of other workspaces that need it wait their
/// turn instead. Taking it again in the same transaction costs nothing.
pub(crate) async fn lock_shared(
    tx: &mut sqlx::PgConnection,
    people_too: bool,
) -> Result<(), Error> {
    let sql = if people_too {
        "LOCK TABLE meta.choice_option, meta.usr IN SHARE ROW EXCLUSIVE MODE"
    } else {
        "LOCK TABLE meta.choice_option IN SHARE ROW EXCLUSIVE MODE"
    };
    // Waiting here holds back only other changes of structure (no reader,
    // no record) and changes of people, so longer than the change's own
    // lock timeout: a restore holds the lock for its whole transaction, on a
    // busy server for half a minute and more. A real cycle is still found
    // by PostgreSQL's deadlock check. The change's own timeout applies again after.
    let own: String = sqlx::query_scalar("SELECT current_setting('lock_timeout')")
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    sqlx::query("SELECT set_config('lock_timeout', '300s', true)")
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    sqlx::query(sql).execute(&mut *tx).await.map_err(internal)?;
    sqlx::query("SELECT set_config('lock_timeout', $1, true)")
        .bind(own)
        .execute(&mut *tx)
        .await
        .map(|_| ())
        .map_err(internal)
}

/// Whether a statement adds or drops a key to a table of [`lock_shared`],
/// and whether to people.
fn shares_keys(sql: &str) -> Option<bool> {
    if sql.contains("REFERENCES meta.usr") {
        Some(true)
    } else if sql.contains("REFERENCES meta.choice_option") {
        Some(false)
    } else if sql.contains("DROP CONSTRAINT") && sql.contains("_ref") {
        // A key of a choice or a user field: which, the text does not say.
        Some(true)
    } else {
        None
    }
}

fn column_constraint(
    schema: &str,
    table: &str,
    column: &str,
    ty: FieldType,
) -> Option<(String, String)> {
    let on = format!("ALTER TABLE {schema}.{table}");
    let form = |pattern: &str| {
        (
            format!("{column}_ck"),
            format!("{on} ADD CONSTRAINT {column}_ck CHECK ({column} ~ '{pattern}') NOT VALID"),
        )
    };
    let reference = |target: &str| {
        (
            format!("{column}_ref"),
            format!(
                "{on} ADD CONSTRAINT {column}_ref FOREIGN KEY ({column}) REFERENCES {target} (id) NOT VALID"
            ),
        )
    };
    match ty {
        FieldType::Email => Some(form(
            "^[^@[:space:]<>\",]+@[^@[:space:]<>\",]+\\.[^@[:space:]<>\",]+$",
        )),
        FieldType::Phone => Some(form("^\\+?[0-9 ()/.-]*[0-9][0-9 ()/.-]*$")),
        FieldType::Url => Some(form("^https?://[^[:space:]<>\"\\\\]+$")),
        FieldType::Color => Some(form("^#[0-9a-f]{6}$")),
        // Two ends, the start in and the end out, as `value::span` writes it.
        FieldType::Appointment => Some((
            format!("{column}_ck"),
            format!(
                "{on} ADD CONSTRAINT {column}_ck CHECK (NOT isempty({column}) AND NOT lower_inf({column}) \
                 AND NOT upper_inf({column}) AND lower_inc({column}) AND NOT upper_inc({column})) NOT VALID"
            ),
        )),
        FieldType::Icon => Some(form("^[a-z][a-z0-9_]{0,39}$")),
        // Whole seconds within `format::DURATION_MAX`, no months or days part.
        FieldType::Duration => Some((
            format!("{column}_ck"),
            format!(
                "{on} ADD CONSTRAINT {column}_ck CHECK (\
                 {column} BETWEEN interval '-1000000 hours' AND interval '1000000 hours' \
                 AND date_part('year', {column}) = 0 AND date_part('month', {column}) = 0 \
                 AND date_part('day', {column}) = 0) NOT VALID"
            ),
        )),
        FieldType::Choice => Some(reference("meta.choice_option")),
        FieldType::User => Some(reference("meta.usr")),
        // Both coordinates or none, within their ranges (`value::Point::is_valid`;
        // NaN is greater than every number in PostgreSQL, so it is out of range).
        FieldType::Location => Some((
            format!("{column}_ck"),
            format!(
                "{on} ADD CONSTRAINT {column}_ck CHECK (\
                 (({column}).lat IS NULL) = (({column}).lon IS NULL) \
                 AND ({column}).lat BETWEEN -90 AND 90 AND ({column}).lon BETWEEN -180 AND 180) NOT VALID"
            ),
        )),
        _ => None,
    }
}

/// Adds the constraint of the column's type, if it has one; the rows
/// there are are checked afterwards.
async fn constrain(
    work: &mut Work,
    physical: &str,
    column: &str,
    ty: FieldType,
) -> Result<(), Error> {
    let schema = work.schema.clone();
    if let Some((name, add)) = column_constraint(&schema, physical, column, ty) {
        work.run(Class::Instant, add).await?;
        work.later(
            "validate",
            Class::Scan,
            format!("ALTER TABLE {schema}.{physical} VALIDATE CONSTRAINT {name}"),
        );
    }
    Ok(())
}

/// Takes the constraint of the column's type away, with its check of the
/// rows if that has not run.
async fn unconstrain(work: &mut Work, physical: &str, column: &str) -> Result<(), Error> {
    work.cancel_followups(&[
        format!("{column}_ck"),
        format!("{column}_ref"),
        format!("{column}_ex"),
    ])
    .await?;
    for name in ["ck", "ref", "ex"] {
        let sql = format!(
            "ALTER TABLE {}.{physical} DROP CONSTRAINT IF EXISTS {column}_{name}",
            work.schema
        );
        work.run(Class::Instant, sql).await?;
    }
    Ok(())
}

/// What takes a column out of use and keeps its values: everything that
/// would get in the way of rows written without it goes, and it gets the
/// name of a trashed column.
fn retire_column(schema: &str, physical: &str, column: &str) -> Vec<String> {
    let on = format!("ALTER TABLE {schema}.{physical}");
    vec![
        format!(
            "REVOKE INSERT ({column}), UPDATE ({column}) ON {schema}.{physical} FROM no50kyear_app"
        ),
        format!("{on} ALTER COLUMN {column} DROP NOT NULL"),
        format!("{on} ALTER COLUMN {column} DROP DEFAULT"),
        format!("{on} DROP CONSTRAINT IF EXISTS {column}_nn"),
        format!("{on} DROP CONSTRAINT IF EXISTS {column}_uq"),
        // A column out of use is held to nothing: its options can go.
        format!("{on} DROP CONSTRAINT IF EXISTS {column}_ck"),
        format!("{on} DROP CONSTRAINT IF EXISTS {column}_ref"),
        format!("{on} DROP CONSTRAINT IF EXISTS {column}_ex"),
        format!("DROP INDEX IF EXISTS {schema}.{column}_uq"),
        format!("DROP INDEX IF EXISTS {schema}.{column}_ix"),
        format!("{on} RENAME COLUMN {column} TO _trash_{column}"),
    ]
}

/// Who reads the history of a table's records: whoever can read the record
/// itself (the subquery runs under that table's own policies), and
/// administrators also for records that were deleted.
fn history_policy(schema: &str, table: &str, table_id: i64, workspace: i64) -> String {
    let admin = format!(
        "((SELECT meta.ctx_roles({workspace})) && {})",
        role_list(&["admin"])
    );
    format!(
        "CREATE POLICY nx_history_{bare} ON {schema}.history FOR SELECT TO no50kyear_app USING (tbl = {table_id} \
         AND (EXISTS (SELECT FROM {schema}.{table} r WHERE r.id = rec_id) OR {admin}))",
        bare = bare(table)
    )
}

/// Who reads, writes and removes the comments of a table's records
/// (plan 5.6; migration 20 writes the same for the tables there were):
/// whoever can read the record reads them and writes one as themselves,
/// its author or an administrator removes one. The subquery runs under the
/// table's own policies.
fn comment_policies(schema: &str, table: &str, table_id: i64, workspace: i64) -> Vec<String> {
    let bare = bare(table);
    let visible = format!("EXISTS (SELECT FROM {schema}.{table} r WHERE r.id = rec_id)");
    let admin = format!(
        "((SELECT meta.ctx_roles({workspace})) && {})",
        role_list(&["admin"])
    );
    let mut all = drop_comment_policies(schema, table);
    all.extend([
        format!(
            "CREATE POLICY nx_comment_read_{bare} ON {schema}.comment FOR SELECT TO no50kyear_app \
             USING (tbl = {table_id} AND {visible})"
        ),
        format!(
            "CREATE POLICY nx_comment_add_{bare} ON {schema}.comment FOR INSERT TO no50kyear_app \
             WITH CHECK (tbl = {table_id} AND author = (SELECT meta.ctx_user()) AND {visible})"
        ),
        format!(
            "CREATE POLICY nx_comment_del_{bare} ON {schema}.comment FOR DELETE TO no50kyear_app \
             USING (tbl = {table_id} AND {visible} AND (author = (SELECT meta.ctx_user()) OR {admin}))"
        ),
    ]);
    all
}

fn drop_comment_policies(schema: &str, table: &str) -> Vec<String> {
    let bare = bare(table);
    ["read", "add", "del"]
        .iter()
        .map(|what| format!("DROP POLICY IF EXISTS nx_comment_{what}_{bare} ON {schema}.comment"))
        .collect()
}

fn drop_history_policy(schema: &str, table: &str) -> String {
    format!(
        "DROP POLICY IF EXISTS nx_history_{} ON {schema}.history",
        bare(table)
    )
}

fn column_grant(schema: &str, table: &str, column: &str) -> String {
    format!("GRANT INSERT ({column}), UPDATE ({column}) ON {schema}.{table} TO no50kyear_app")
}

/// The view for psql and BI tools: readable names instead of `t_17.f_203`
/// (ADR 1 §2). It checks the caller's rights, not the owner's.
fn readable_view(schema: &str, table: &str, internal_name: &str, columns: &[Column]) -> String {
    let mut list = vec![
        "id".to_string(),
        "created_at".to_string(),
        "created_by".to_string(),
        "updated_at".to_string(),
        "updated_by".to_string(),
        "rev".to_string(),
    ];
    list.extend(
        columns
            .iter()
            .map(|c| format!("{} AS \"{}\"", c.name, c.internal_name)),
    );
    format!(
        "CREATE VIEW {schema}_v.\"{internal_name}\" WITH (security_invoker = true) AS SELECT {} FROM {schema}.{table}",
        list.join(", ")
    )
}

// ---------------------------------------------------------------- the work

/// A structure change in progress: the transaction, and what it did.
struct Work {
    tx: Tx,
    actor: Actor,
    workspace: i64,
    schema: String,
    statements: Vec<Statement>,
    /// (kind, statement) of the follow-ups, in order.
    followups: Vec<(&'static str, String)>,
    /// Values a change of type cannot carry over.
    unconvertible: i64,
    /// The tables this transaction made (`ws_<n>.t_<m>`): nobody else sees
    /// them before the commit, so a batch settles their follow-ups in it.
    created: std::collections::HashSet<String>,
    /// The structure log entries this transaction wrote, in order.
    migrations: Vec<i64>,
}

/// A table as the engine reads it for a change.
#[derive(Debug, Clone)]
struct TableRow {
    id: i64,
    name: String,
    internal_name: String,
    /// `t_<n>`, or `_trash_t_<n>`.
    physical_name: String,
    trashed: bool,
}

/// A relation as the engine reads it for a change of one of its fields.
/// Side a of a link to one record is the field with the column, in
/// `a_table`; side b is the list of those links, in `b_table`. A relation
/// of many to many has `junction` instead of `a_column`.
#[derive(Debug, Clone)]
struct LinkRow {
    relation: i64,
    /// Type and name of the field the change named.
    here_type: FieldType,
    here_name: String,
    /// Catalog id of that field.
    here_field: i64,
    trashed: bool,
    a_field: i64,
    b_field: i64,
    a_table: TableRow,
    b_table: TableRow,
    a_column: Option<String>,
    junction: Option<String>,
}

#[derive(Debug, Clone)]
struct FieldRow {
    id: i64,
    internal_name: String,
    /// `f_<n>`, or `_trash_f_<n>`.
    column: String,
    ty: FieldType,
    trashed: bool,
    required: bool,
    unique: bool,
    indexed: bool,
    searchable: bool,
    default: Option<Value>,
    settings: Value,
}

fn no_table(name: &str) -> Error {
    Error::new(ErrorKind::NotFound, "table.not_found").param("table", name)
}

fn type_change_running() -> Error {
    Error::new(ErrorKind::Conflict, "field.type_change_running")
}

fn no_field(name: &str) -> Error {
    Error::new(ErrorKind::NotFound, "field.not_found").param("field", name)
}

fn one(field: FieldError) -> Error {
    Error::not_valid(vec![field])
}

/// The base of a physical name without the trash prefix.
fn bare(physical: &str) -> &str {
    physical.strip_prefix("_trash_").unwrap_or(physical)
}

impl Work {
    async fn start(db: &Db, who: &Principal, workspace: i64) -> Result<Work, Error> {
        let (mut tx, actor) = structure::begin(db, who).await?;
        // Locks the workspace row and checks that the caller is its administrator.
        structure::for_apps(&mut tx, &actor, workspace).await?;
        let schema: String =
            sqlx::query_scalar("SELECT schema_name FROM meta.workspace WHERE id = $1")
                .bind(workspace)
                .fetch_one(&mut *tx)
                .await
                .map_err(internal)?;
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT FROM pg_namespace WHERE nspname = $1)")
                .bind(&schema)
                .fetch_one(&mut *tx)
                .await
                .map_err(internal)?;
        if !is_schema_name(&schema) || !exists {
            return Err(Error::internal(std::io::Error::other(format!(
                "workspace {workspace} has no schema {schema:?}"
            ))));
        }
        Ok(Work {
            tx,
            actor,
            workspace,
            schema,
            statements: Vec::new(),
            followups: Vec::new(),
            unconvertible: 0,
            created: Default::default(),
            migrations: Vec::new(),
        })
    }

    /// A change the system makes on its own: the last step of a change an
    /// administrator started. Locks the workspace like any other change.
    async fn system(db: &Db, workspace: i64) -> Result<Option<Work>, Error> {
        let mut tx = db.owner().begin().await.map_err(internal)?;
        sqlx::query("SET LOCAL lock_timeout = '10s'")
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        let schema: Option<String> =
            sqlx::query_scalar("SELECT schema_name FROM meta.workspace WHERE id = $1 FOR UPDATE")
                .bind(workspace)
                .fetch_optional(&mut *tx)
                .await
                .map_err(internal)?;
        let Some(schema) = schema.filter(|s| is_schema_name(s)) else {
            return Ok(None);
        };
        Ok(Some(Work {
            tx,
            actor: Actor {
                user_id: uuid::Uuid::nil(),
                instance_admin: false,
            },
            workspace,
            schema,
            statements: Vec::new(),
            followups: Vec::new(),
            unconvertible: 0,
            created: Default::default(),
            migrations: Vec::new(),
        }))
    }

    /// The relation a field of a table is one side of; None if the field
    /// is no link (or does not exist). Found whatever its state.
    async fn link(&mut self, table: i64, field: &str) -> Result<Option<LinkRow>, Error> {
        let row = sqlx::query(
            "SELECT h.id AS here_id, h.type AS here_type, h.state AS here_state, h.internal_name::text AS here_name, \
                    r.id AS relation, r.kind, r.junction_name, \
                    a.id AS a_id, a.tbl_id AS a_tbl, a.physical_column AS a_column, \
                    b.id AS b_id, b.tbl_id AS b_tbl \
             FROM meta.field h JOIN meta.relation r ON r.id = h.relation_id \
             JOIN meta.field a ON a.relation_id = r.id AND a.relation_side = 'a' \
             JOIN meta.field b ON b.relation_id = r.id AND b.relation_side = 'b' \
             WHERE h.tbl_id = $1 AND h.internal_name = $2 AND h.state <> 'pending'",
        )
        .bind(table)
        .bind(field)
        .fetch_optional(&mut *self.tx)
        .await
        .map_err(internal)?;
        let Some(row) = row else { return Ok(None) };
        let here: String = row.get("here_type");
        let a_column: Option<String> = row.get("a_column");
        let junction: Option<String> = row.get("junction_name");
        let relation: i64 = row.get("relation");
        let sound = a_column.as_deref().is_none_or(is_physical_column)
            && junction.as_deref().is_none_or(is_physical_table)
            && (a_column.is_some() != junction.is_some());
        let (Some(here_type), true) = (FieldType::parse(&here), sound) else {
            return Err(Error::internal(std::io::Error::other(format!(
                "relation {relation}: {here:?}, column {a_column:?}, junction {junction:?}"
            ))));
        };
        let mut tables = Vec::new();
        for side in ["a_tbl", "b_tbl"] {
            let found = sqlx::query(
                "SELECT id, name, internal_name::text, physical_name, state FROM meta.tbl WHERE id = $1",
            )
            .bind(row.get::<i64, _>(side))
            .fetch_one(&mut *self.tx)
            .await
            .map_err(internal)?;
            let physical: String = found.get("physical_name");
            if !is_physical_table(&physical) {
                return Err(Error::internal(std::io::Error::other(format!(
                    "relation {relation}: table {physical:?}"
                ))));
            }
            tables.push(TableRow {
                id: found.get("id"),
                name: found.get("name"),
                internal_name: found.get("internal_name"),
                physical_name: physical,
                trashed: found.get::<String, _>("state") == "trash",
            });
        }
        let b_table = tables.pop().expect("two tables");
        let a_table = tables.pop().expect("two tables");
        Ok(Some(LinkRow {
            relation,
            here_type,
            here_name: row.get("here_name"),
            here_field: row.get("here_id"),
            trashed: row.get::<String, _>("here_state") == "trash",
            a_field: row.get("a_id"),
            b_field: row.get("b_id"),
            a_table,
            b_table,
            a_column,
            junction,
        }))
    }

    /// Whether the type of this field is being changed: its new column is
    /// there and not yet in use.
    async fn changing(&mut self, field: i64) -> Result<bool, Error> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM meta.field WHERE replaces_field_id = $1 AND state = 'pending')",
        )
        .bind(field)
        .fetch_one(&mut *self.tx)
        .await
        .map_err(internal)
    }

    /// Makes the history trigger of a table again, so that it leaves out
    /// the columns of the type changes that are running now.
    async fn history_trigger(&mut self, table: &TableRow) -> Result<(), Error> {
        let skip: Vec<String> = sqlx::query_scalar(
            "SELECT physical_column FROM meta.field WHERE tbl_id = $1 AND state = 'pending' ORDER BY id",
        )
        .bind(table.id)
        .fetch_all(&mut *self.tx)
        .await
        .map_err(internal)?;
        if skip.iter().any(|c| !is_physical_column(c)) {
            return Err(Error::internal(std::io::Error::other(format!(
                "pending columns of table {}: {skip:?}",
                table.id
            ))));
        }
        let schema = self.schema.clone();
        let physical = &table.physical_name;
        self.run(
            Class::Instant,
            format!("DROP TRIGGER IF EXISTS nx_history ON {schema}.{physical}"),
        )
        .await?;
        self.run(
            Class::Instant,
            history_trigger_without(&schema, physical, table.id, &skip),
        )
        .await
    }

    /// Runs a statement in the transaction and records it.
    async fn run(&mut self, class: Class, sql: String) -> Result<(), Error> {
        if let Some(people) = shares_keys(&sql) {
            lock_shared(&mut self.tx, people).await?;
        }
        sqlx::query(sqlx::AssertSqlSafe(sql.clone()))
            .execute(&mut *self.tx)
            .await
            .map_err(internal)?;
        if let Some(made) = sql.strip_prefix("CREATE TABLE ")
            && let Some(name) = made.split_whitespace().next()
        {
            self.created.insert(name.to_string());
        }
        self.statements.push(Statement {
            sql,
            class,
            later: false,
        });
        Ok(())
    }

    /// Records a statement to run after the transaction.
    fn later(&mut self, kind: &'static str, class: Class, sql: String) {
        self.statements.push(Statement {
            sql: sql.clone(),
            class,
            later: true,
        });
        self.followups.push((kind, sql));
    }

    async fn table(&mut self, name: &str) -> Result<TableRow, Error> {
        let row = sqlx::query(
            "SELECT id, name, internal_name::text, physical_name, state FROM meta.tbl \
             WHERE workspace_id = $1 AND internal_name = $2",
        )
        .bind(self.workspace)
        .bind(name)
        .fetch_optional(&mut *self.tx)
        .await
        .map_err(internal)?
        .ok_or_else(|| no_table(name))?;
        let table = TableRow {
            id: row.get("id"),
            name: row.get("name"),
            internal_name: row.get("internal_name"),
            physical_name: row.get("physical_name"),
            trashed: row.get::<String, _>("state") == "trash",
        };
        if !is_physical_table(&table.physical_name) {
            return Err(Error::internal(std::io::Error::other(format!(
                "table {name} has the physical name {:?}",
                table.physical_name
            ))));
        }
        Ok(table)
    }

    /// A table users can work with.
    async fn active_table(&mut self, name: &str) -> Result<TableRow, Error> {
        let table = self.table(name).await?;
        if table.trashed {
            return Err(no_table(name));
        }
        Ok(table)
    }

    /// The fields of a table that have a column and are not part of a
    /// running type change, by position.
    async fn fields(&mut self, table: i64) -> Result<Vec<FieldRow>, Error> {
        let rows = sqlx::query(
            "SELECT id, internal_name::text, physical_column, type, state, required, unique_values, indexed, \
                    searchable, default_value, settings \
             FROM meta.field WHERE tbl_id = $1 AND state <> 'pending' AND physical_column IS NOT NULL \
             ORDER BY position, id",
        )
        .bind(table)
        .fetch_all(&mut *self.tx)
        .await
        .map_err(internal)?;
        let mut found = Vec::new();
        for row in &rows {
            let column: String = row.get("physical_column");
            let ty: String = row.get("type");
            let (Some(ty), true) = (FieldType::parse(&ty), is_physical_column(&column)) else {
                return Err(Error::internal(std::io::Error::other(format!(
                    "field {} of table {table}: type {ty:?}, column {column:?}",
                    row.get::<i64, _>("id")
                ))));
            };
            found.push(FieldRow {
                id: row.get("id"),
                internal_name: row.get("internal_name"),
                column,
                ty,
                trashed: row.get::<String, _>("state") == "trash",
                required: row.get("required"),
                unique: row.get("unique_values"),
                indexed: row.get("indexed"),
                searchable: row.get("searchable"),
                default: row.get("default_value"),
                settings: row.get("settings"),
            });
        }
        Ok(found)
    }

    async fn field(&mut self, table: i64, name: &str) -> Result<FieldRow, Error> {
        self.fields(table)
            .await?
            .into_iter()
            .find(|f| f.internal_name == name)
            .ok_or_else(|| no_field(name))
    }

    /// The active fields as the statements need them.
    async fn columns(&mut self, table: i64) -> Result<Vec<Column>, Error> {
        Ok(self
            .fields(table)
            .await?
            .into_iter()
            .filter(|f| !f.trashed)
            .map(|f| Column {
                name: f.column,
                internal_name: f.internal_name,
                searchable: f.searchable,
                ty: f.ty,
            })
            .collect())
    }

    async fn snapshot(&mut self, table: i64) -> Result<Value, Error> {
        let found: Option<Value> = sqlx::query_scalar(
            "SELECT jsonb_build_object('tbl', to_jsonb(t), 'fields', \
               coalesce((SELECT jsonb_agg(to_jsonb(f) ORDER BY f.id) FROM meta.field f WHERE f.tbl_id = t.id), '[]'), \
               'options', \
               coalesce((SELECT jsonb_agg(to_jsonb(o) ORDER BY o.field_id, o.position, o.id) FROM meta.choice_option o \
                         JOIN meta.field f ON f.id = o.field_id WHERE f.tbl_id = t.id), '[]'), \
               'rules', \
               coalesce((SELECT jsonb_agg(to_jsonb(r) ORDER BY r.action) FROM meta.permission_rule r \
                         WHERE r.tbl_id = t.id), '[]')) \
             FROM meta.tbl t WHERE t.id = $1",
        )
        .bind(table)
        .fetch_optional(&mut *self.tx)
        .await
        .map_err(internal)?;
        Ok(found.unwrap_or(Value::Null))
    }

    async fn drop_view(&mut self, internal_name: &str) -> Result<(), Error> {
        let sql = format!("DROP VIEW IF EXISTS {}_v.\"{internal_name}\"", self.schema);
        self.run(Class::Instant, sql).await
    }

    async fn create_view(&mut self, table: &TableRow) -> Result<(), Error> {
        let columns = self.columns(table.id).await?;
        let sql = readable_view(
            &self.schema,
            &table.physical_name,
            &table.internal_name,
            &columns,
        );
        self.run(Class::Instant, sql).await
    }

    /// Replaces the search function after the set of searchable fields
    /// changed, and schedules the refresh of the rows there are.
    async fn search_changed(&mut self, table: &TableRow, refresh: bool) -> Result<(), Error> {
        let columns = self.columns(table.id).await?;
        let sql = search_function(&self.schema, bare(&table.physical_name), &columns);
        self.run(Class::Instant, sql).await?;
        if refresh {
            let sql = search_backfill(&self.schema, &table.physical_name, &columns);
            self.later("backfill", Class::Rewrite, sql);
        }
        Ok(())
    }

    /// Whether the table has at least one row. Takes the lock that keeps it so.
    async fn has_rows(&mut self, table: &TableRow) -> Result<bool, Error> {
        let lock = format!(
            "LOCK TABLE {}.{} IN SHARE ROW EXCLUSIVE MODE",
            self.schema, table.physical_name
        );
        sqlx::query(sqlx::AssertSqlSafe(lock))
            .execute(&mut *self.tx)
            .await
            .map_err(internal)?;
        let sql = format!(
            "SELECT EXISTS (SELECT FROM {}.{})",
            self.schema, table.physical_name
        );
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .fetch_one(&mut *self.tx)
            .await
            .map_err(internal)
    }

    /// Follow-ups of earlier changes that have not run are of no use once
    /// the setting they serve is taken back. `names` are the identifiers
    /// their statements carry: `f_12_uq`, `f_12_ix`, `f_12_nn`, or the column
    /// itself.
    async fn cancel_followups(&mut self, names: &[String]) -> Result<(), Error> {
        sqlx::query(
            "DELETE FROM meta.structure_followup WHERE workspace_id = $1 AND state <> 'ready' \
             AND kind IN ('index', 'validate', 'set_not_null') \
             AND EXISTS (SELECT FROM unnest($2::text[]) n WHERE statement ~ ('\\m' || n || '\\M'))",
        )
        .bind(self.workspace)
        .bind(names)
        .execute(&mut *self.tx)
        .await
        .map_err(internal)?;
        Ok(())
    }

    fn class(&self) -> Class {
        self.statements
            .iter()
            .map(|s| s.class)
            .max()
            .unwrap_or(Class::Instant)
    }
}

// ---------------------------------------------------------------- input

fn checked_table(input: &TableInput) -> Result<(String, Option<String>, Option<String>), Error> {
    let mut fields = Vec::new();
    let name = checked_name(&input.name, &mut fields);
    let internal_name = checked_internal_name(&input.internal_name, &mut fields);
    let icon = input
        .icon
        .as_deref()
        .map(str::trim)
        .filter(|i| !i.is_empty())
        .map(String::from);
    if icon.as_deref().is_some_and(|i| !is_icon(i)) {
        fields.push(FieldError::new("icon", "structure.icon_not_valid"));
    }
    done(fields)?;
    Ok((name, internal_name, icon))
}

/// (name, given internal name, column type, default literal)
type CheckedField = (String, Option<String>, &'static str, Option<String>);

/// What of a field input can be checked without the database: the name, the
/// type, and that the settings fit the type. Returns (name, given internal
/// name, column type, default literal).
fn checked_field(input: &FieldInput) -> Result<CheckedField, Error> {
    let mut fields = Vec::new();
    let name = checked_name(&input.name, &mut fields);
    let internal_name = checked_internal_name(&input.internal_name, &mut fields);
    if internal_name
        .as_deref()
        .is_some_and(|n| RESERVED_FIELD_NAMES.contains(&n))
    {
        fields.push(FieldError::new(
            "internal_name",
            "structure.internal_name_reserved",
        ));
    }
    let column_type = column_type(input.ty);
    if column_type.is_none() {
        fields.push(FieldError::new("type", "field.type_not_available"));
    }
    // An index entry has a size limit that long text does not respect.
    if matches!(input.ty, FieldType::Multiline | FieldType::RichText)
        && (input.unique || input.indexed)
    {
        fields.push(FieldError::new("type", "field.no_index_on_long_text"));
    }
    // A place is not a key, and nothing looks one up by equality.
    if input.ty == FieldType::Location && (input.unique || input.indexed) {
        fields.push(FieldError::new("type", "field.no_index_on_location"));
    }
    // Equal appointments are rare; overlapping ones are what "no overlap" is for.
    if input.ty == FieldType::Appointment && input.unique {
        fields.push(FieldError::new("unique", "field.no_unique_on_appointment"));
    }
    if input.ty == FieldType::Bool && input.unique {
        fields.push(FieldError::new("unique", "field.no_unique_on_yes_no"));
    }
    if input.ty == FieldType::Files && input.unique {
        fields.push(FieldError::new("unique", "field.no_unique_on_files"));
    }
    if input.ty == FieldType::DynamicMultiChoice && input.unique {
        fields.push(FieldError::new("unique", "field.no_unique_on_multi_choice"));
    }
    if input.ty == FieldType::MultiChoice && input.unique {
        fields.push(FieldError::new("unique", "field.no_unique_on_multi_choice"));
    }
    // The search reads the words of a record; an option or a user is an id there.
    if input.searchable
        && matches!(
            input.ty,
            FieldType::Choice
                | FieldType::MultiChoice
                | FieldType::User
                | FieldType::LinkOne
                | FieldType::File
                | FieldType::Files
                | FieldType::Duration
                | FieldType::Color
                | FieldType::Icon
                | FieldType::Appointment
                | FieldType::Signature
                | FieldType::DynamicChoice
                | FieldType::DynamicMultiChoice
        )
    {
        fields.push(FieldError::new("searchable", "field.search_needs_text"));
    }
    if let Some(options) = input.options.as_deref().filter(|_| input.ty.has_options()) {
        check_options(options, &mut fields);
    }
    let literal = match &input.default {
        None | Some(Value::Null) => None,
        Some(value) => {
            let literal = default_literal(input.ty, value);
            if literal.is_none() {
                fields.push(FieldError::new("default", "field.default_not_valid"));
            }
            literal
        }
    };
    done(fields)?;
    Ok((name, internal_name, column_type.unwrap_or("text"), literal))
}

const TABLE_NAME_EXISTS: &str =
    "SELECT EXISTS (SELECT FROM meta.tbl WHERE workspace_id = $1 AND internal_name = $2)";
const FIELD_NAME_EXISTS: &str = "SELECT EXISTS (SELECT FROM meta.field WHERE tbl_id = $1 AND internal_name = $2 AND state <> 'pending')";

/// A free internal name for a field: not taken in the table, and not one of
/// the system columns.
async fn field_name(
    work: &mut Work,
    table: i64,
    given: Option<String>,
    label: &str,
) -> Result<String, Error> {
    let label = match &given {
        None if RESERVED_FIELD_NAMES
            .contains(&no50kyear_core::catalog::internal_name_from(label, "field").as_str()) =>
        {
            format!("{label} 2")
        }
        _ => label.to_string(),
    };
    free_name(
        &mut work.tx,
        FIELD_NAME_EXISTS,
        table,
        given,
        &label,
        "field",
    )
    .await
}

async fn next_physical(work: &mut Work, prefix: &str) -> Result<String, Error> {
    let n: i64 = sqlx::query_scalar("SELECT nextval('meta.phys_seq')")
        .fetch_one(&mut *work.tx)
        .await
        .map_err(internal)?;
    Ok(format!("{prefix}_{n}"))
}

// ---------------------------------------------------------------- the changes

/// What a change touched: the table whose snapshot goes into the log, and
/// the names for the answer.
struct Touched {
    table_id: Option<i64>,
    before: Value,
    table: Option<String>,
    field: Option<String>,
}

async fn create_table(work: &mut Work, app: &str, input: &TableInput) -> Result<Touched, Error> {
    let (name, internal_name, icon) = checked_table(input)?;
    let app = app_id(&mut work.tx, work.workspace, app).await?;
    let internal_name = free_name(
        &mut work.tx,
        TABLE_NAME_EXISTS,
        work.workspace,
        internal_name,
        &name,
        "table",
    )
    .await?;
    let physical = next_physical(work, "t").await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO meta.tbl (workspace_id, app_id, name, internal_name, physical_name, icon, position) \
         VALUES ($1, $2, $3, $4, $5, $6, \
                 (SELECT coalesce(max(position), 0) + 1 FROM meta.tbl WHERE workspace_id = $1 AND app_id = $2)) \
         RETURNING id",
    )
    .bind(work.workspace)
    .bind(app)
    .bind(&name)
    .bind(&internal_name)
    .bind(&physical)
    .bind(&icon)
    .fetch_one(&mut *work.tx)
    .await
    .map_err(internal)?;
    // The baseline rules: every member reads, editors change (Q24). Admins
    // may always. Step 2 lets builders change these rows.
    sqlx::query(
        "INSERT INTO meta.permission_rule (workspace_id, tbl_id, action, roles) VALUES \
         ($1, $2, 'read', '{editor,viewer}'), ($1, $2, 'create', '{editor}'), \
         ($1, $2, 'edit', '{editor}'), ($1, $2, 'delete', '{editor}')",
    )
    .bind(work.workspace)
    .bind(id)
    .execute(&mut *work.tx)
    .await
    .map_err(internal)?;
    // The view every table starts with: all fields, in their order.
    sqlx::query(
        "INSERT INTO meta.view (workspace_id, tbl_id, name, internal_name, is_default, def, updated_by) \
         VALUES ($1, $2, $3, 'all', true, '{\"v\": 1, \"columns\": []}', $4)",
    )
    .bind(work.workspace)
    .bind(id)
    .bind(&name)
    .bind(work.actor.user_id)
    .execute(&mut *work.tx)
    .await
    .map_err(internal)?;

    let schema = work.schema.clone();
    work.run(
        Class::Instant,
        format!(
            "CREATE TABLE {schema}.{physical} ( \
               id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, \
               created_at timestamptz NOT NULL DEFAULT now(), \
               created_by uuid NOT NULL, \
               updated_at timestamptz NOT NULL DEFAULT now(), \
               updated_by uuid, \
               rev bigint NOT NULL DEFAULT 1, \
               search tsvector, \
               search_text text, \
               pos jsonb)"
        ),
    )
    .await?;
    work.run(
        Class::Instant,
        format!(
            "ALTER TABLE {schema}.{physical} ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY"
        ),
    )
    .await?;
    // The policies, made from the rules just written (ADR 2 §2).
    rules::refresh(work, &[id]).await?;
    for sql in table_grants(&schema, &physical) {
        work.run(Class::Instant, sql).await?;
    }
    work.run(Class::Instant, search_function(&schema, &physical, &[]))
        .await?;
    work.run(
        Class::Instant,
        format!(
            "CREATE TRIGGER nx_search BEFORE INSERT OR UPDATE ON {schema}.{physical} \
             FOR EACH ROW EXECUTE FUNCTION {schema}.{physical}_search()"
        ),
    )
    .await?;
    work.run(
        Class::Instant,
        format!("CREATE INDEX {physical}_search ON {schema}.{physical} USING gin (search)"),
    )
    .await?;
    work.run(
        Class::Instant,
        format!(
            "CREATE INDEX {physical}_search_text ON {schema}.{physical} USING gin (search_text gin_trgm_ops)"
        ),
    )
    .await?;
    // History: every change of a field is written down, and can be read by
    // whoever can read the record. (The grant is repeated for workspaces
    // made before the history was readable.)
    work.run(Class::Instant, history_trigger(&schema, &physical, id))
        .await?;
    work.run(
        Class::Instant,
        format!("GRANT SELECT ON {schema}.history TO no50kyear_app"),
    )
    .await?;
    let workspace = work.workspace;
    work.run(
        Class::Instant,
        history_policy(&schema, &physical, id, workspace),
    )
    .await?;
    for sql in comment_policies(&schema, &physical, id, workspace) {
        work.run(Class::Instant, sql).await?;
    }
    let table = TableRow {
        id,
        name,
        internal_name: internal_name.clone(),
        physical_name: physical,
        trashed: false,
    };
    work.create_view(&table).await?;
    Ok(Touched {
        table_id: Some(id),
        before: Value::Null,
        table: Some(internal_name),
        field: None,
    })
}

async fn update_table(work: &mut Work, name: &str, input: &TableInput) -> Result<Touched, Error> {
    let mut table = work.active_table(name).await?;
    let before = work.snapshot(table.id).await?;
    let (new_name, internal_name, icon) = checked_table(input)?;
    let internal_name = match internal_name {
        Some(given) if given != table.internal_name => {
            if let Some(automation) =
                automations::naming_table(work, table.id, &table.internal_name).await?
            {
                return Err(automations::table_used(&automation));
            }
            free_name(
                &mut work.tx,
                TABLE_NAME_EXISTS,
                work.workspace,
                Some(given),
                &new_name,
                "table",
            )
            .await?
        }
        _ => table.internal_name.clone(),
    };
    sqlx::query("UPDATE meta.tbl SET name = $2, internal_name = $3, icon = $4 WHERE id = $1")
        .bind(table.id)
        .bind(&new_name)
        .bind(&internal_name)
        .bind(&icon)
        .execute(&mut *work.tx)
        .await
        .map_err(internal)?;
    if let Some(display) = &input.display_field {
        // A field with a value of its own: links and lists of links are shown by theirs.
        let field: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM meta.field WHERE tbl_id = $1 AND internal_name = $2 AND state = 'active' \
             AND type NOT IN ('link_one', 'link_many', 'multiline', 'file', 'files', 'rich_text', 'location', \
             'color', 'icon', 'appointment', 'signature', 'dynamic_choice', 'dynamic_multi_choice')",
        )
        .bind(table.id)
        .bind(display.trim())
        .fetch_optional(&mut *work.tx)
        .await
        .map_err(internal)?;
        if field.is_none() && !display.trim().is_empty() {
            return Err(one(FieldError::new(
                "display_field",
                "table.display_field_not_valid",
            )));
        }
        sqlx::query("UPDATE meta.tbl SET display_field_id = $2 WHERE id = $1")
            .bind(table.id)
            .bind(field)
            .execute(&mut *work.tx)
            .await
            .map_err(internal)?;
    }
    // The readable view carries the internal name.
    if internal_name != table.internal_name {
        work.drop_view(&table.internal_name.clone()).await?;
        table.internal_name = internal_name.clone();
        work.create_view(&table).await?;
    }
    table.name = new_name;
    Ok(Touched {
        table_id: Some(table.id),
        before,
        table: Some(internal_name),
        field: None,
    })
}

async fn trash_table(work: &mut Work, name: &str) -> Result<Touched, Error> {
    let table = work.active_table(name).await?;
    // The trigger and the follow-ups of a running type change name the table as it is.
    let changing: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM meta.field WHERE tbl_id = $1 AND state = 'pending')",
    )
    .bind(table.id)
    .fetch_one(&mut *work.tx)
    .await
    .map_err(internal)?;
    if changing {
        return Err(type_change_running());
    }
    // A foreign key of a table in the trash would still hold on to the
    // records it points at; the links go first, by hand.
    let linked: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM meta.field WHERE relation_id IS NOT NULL AND (tbl_id = $1 OR target_tbl_id = $1))",
    )
    .bind(table.id)
    .fetch_one(&mut *work.tx)
    .await
    .map_err(internal)?;
    if linked {
        return Err(Error::new(ErrorKind::Conflict, "table.has_links"));
    }
    if let Some(automation) =
        automations::naming_table(work, table.id, &table.internal_name).await?
    {
        return Err(automations::table_used(&automation));
    }
    let before = work.snapshot(table.id).await?;
    let schema = work.schema.clone();
    let physical = &table.physical_name;
    work.drop_view(&table.internal_name).await?;
    // The policy reads the table, which is about to be closed to requests.
    work.run(Class::Destructive, drop_history_policy(&schema, physical))
        .await?;
    for sql in drop_comment_policies(&schema, physical) {
        work.run(Class::Destructive, sql).await?;
    }
    work.run(
        Class::Destructive,
        format!("REVOKE ALL ON {schema}.{physical} FROM no50kyear_app"),
    )
    .await?;
    work.run(
        Class::Destructive,
        format!("ALTER TABLE {schema}.{physical} RENAME TO _trash_{physical}"),
    )
    .await?;
    sqlx::query(
        "UPDATE meta.tbl SET state = 'trash', physical_name = '_trash_' || physical_name, trashed_at = now() WHERE id = $1",
    )
    .bind(table.id)
    .execute(&mut *work.tx)
    .await
    .map_err(internal)?;
    Ok(Touched {
        table_id: Some(table.id),
        before,
        table: Some(table.internal_name),
        field: None,
    })
}

async fn restore_table(work: &mut Work, name: &str) -> Result<Touched, Error> {
    let mut table = work.table(name).await?;
    if !table.trashed {
        return Err(no_table(name));
    }
    let before = work.snapshot(table.id).await?;
    let schema = work.schema.clone();
    let physical = bare(&table.physical_name).to_string();
    work.run(
        Class::Instant,
        format!(
            "ALTER TABLE {schema}.{} RENAME TO {physical}",
            table.physical_name
        ),
    )
    .await?;
    sqlx::query(
        "UPDATE meta.tbl SET state = 'active', physical_name = $2, trashed_at = NULL WHERE id = $1",
    )
    .bind(table.id)
    .bind(&physical)
    .execute(&mut *work.tx)
    .await
    .map_err(internal)?;
    table.physical_name = physical.clone();
    table.trashed = false;
    for sql in table_grants(&schema, &physical) {
        work.run(Class::Instant, sql).await?;
    }
    let workspace = work.workspace;
    work.run(
        Class::Instant,
        history_policy(&schema, &physical, table.id, workspace),
    )
    .await?;
    for sql in comment_policies(&schema, &physical, table.id, workspace) {
        work.run(Class::Instant, sql).await?;
    }
    for column in work.columns(table.id).await? {
        work.run(
            Class::Instant,
            column_grant(&schema, &physical, &column.name),
        )
        .await?;
    }
    work.create_view(&table).await?;
    Ok(Touched {
        table_id: Some(table.id),
        before,
        table: Some(table.internal_name),
        field: None,
    })
}

async fn purge_table(work: &mut Work, name: &str) -> Result<Touched, Error> {
    let table = work.table(name).await?;
    if !table.trashed {
        return Err(Error::new(ErrorKind::Conflict, "table.not_trashed"));
    }
    let before = work.snapshot(table.id).await?;
    let schema = work.schema.clone();
    // Dropped already when the table went into the trash; here for tables trashed before 1.10.
    work.run(
        Class::Destructive,
        drop_history_policy(&schema, &table.physical_name),
    )
    .await?;
    for sql in drop_comment_policies(&schema, &table.physical_name) {
        work.run(Class::Destructive, sql).await?;
    }
    work.run(
        Class::Destructive,
        format!("DROP TABLE {schema}.{}", table.physical_name),
    )
    .await?;
    work.run(
        Class::Destructive,
        format!(
            "DROP FUNCTION IF EXISTS {schema}.{}_search()",
            bare(&table.physical_name)
        ),
    )
    .await?;
    let fields: Vec<i64> = sqlx::query_scalar("SELECT id FROM meta.field WHERE tbl_id = $1")
        .bind(table.id)
        .fetch_all(&mut *work.tx)
        .await
        .map_err(internal)?;
    delete_options(work, &fields).await?;
    sqlx::query("DELETE FROM meta.translation WHERE workspace_id = $1 AND ((object_kind = 'tbl' AND object_id = $2) \
                 OR (object_kind = 'field' AND object_id IN (SELECT id FROM meta.field WHERE tbl_id = $2)))")
        .bind(work.workspace)
        .bind(table.id)
        .execute(&mut *work.tx)
        .await
        .map_err(internal)?;
    sqlx::query("DELETE FROM meta.tbl WHERE id = $1")
        .bind(table.id)
        .execute(&mut *work.tx)
        .await
        .map_err(internal)?;
    Ok(Touched {
        table_id: None,
        before,
        table: None,
        field: None,
    })
}

/// Writes who a field is for, if the change says so.
async fn write_field_roles(work: &mut Work, field: i64, input: &FieldInput) -> Result<(), Error> {
    let Some(roles) = &input.roles else {
        return Ok(());
    };
    let workspace = work.workspace;
    let readable =
        structure::checked_roles(&mut work.tx, workspace, roles.readable.as_deref()).await?;
    let writable =
        structure::checked_roles(&mut work.tx, workspace, roles.writable.as_deref()).await?;
    sqlx::query(
        "UPDATE meta.field SET readable_roles = $2::text[]::meta.role_token[], \
                writable_roles = $3::text[]::meta.role_token[] WHERE id = $1",
    )
    .bind(field)
    .bind(&readable)
    .bind(&writable)
    .execute(&mut *work.tx)
    .await
    .map_err(internal)?;
    Ok(())
}

/// The statements that make an existing column required: a check that new
/// writes must pass at once, validated against the rows there are without
/// blocking them, then turned into `NOT NULL` (ADR 1 §6).
fn require_later(work: &mut Work, table: &str, column: &str) {
    let on = format!("ALTER TABLE {}.{table}", work.schema);
    work.later(
        "validate",
        Class::Scan,
        format!("{on} VALIDATE CONSTRAINT {column}_nn"),
    );
    work.later(
        "set_not_null",
        Class::Instant,
        format!("{on} ALTER COLUMN {column} SET NOT NULL"),
    );
    work.later(
        "set_not_null",
        Class::Instant,
        format!("{on} DROP CONSTRAINT IF EXISTS {column}_nn"),
    );
}

fn unique_later(work: &mut Work, table: &str, column: &str) {
    let schema = &work.schema;
    let create =
        format!("CREATE UNIQUE INDEX CONCURRENTLY {column}_uq ON {schema}.{table} ({column})");
    let attach = format!(
        "ALTER TABLE {schema}.{table} ADD CONSTRAINT {column}_uq UNIQUE USING INDEX {column}_uq"
    );
    work.later("index", Class::Scan, create);
    work.later("index", Class::Instant, attach);
}

fn index_later(work: &mut Work, table: &str, column: &str, ty: FieldType) {
    let schema = &work.schema;
    let sql = if matches!(
        ty,
        FieldType::MultiChoice | FieldType::Files | FieldType::DynamicMultiChoice
    ) {
        // "Has any / all of these options" is answered from an inverted index.
        format!("CREATE INDEX CONCURRENTLY {column}_ix ON {schema}.{table} USING gin ({column})")
    } else if ty == FieldType::Appointment {
        // "Overlaps this week" and "contains this moment" are answered from a GiST index.
        format!("CREATE INDEX CONCURRENTLY {column}_ix ON {schema}.{table} USING gist ({column})")
    } else {
        format!("CREATE INDEX CONCURRENTLY {column}_ix ON {schema}.{table} ({column}, id)")
    };
    work.later("index", Class::Scan, sql);
}

/// What of the options can be checked without the database.
fn check_options(options: &[OptionInput], fields: &mut Vec<FieldError>) {
    if options.len() > OPTIONS_MAX {
        fields.push(FieldError::new("options", "field.too_many_options"));
    }
    let label_ok = |label: &str| {
        !label.is_empty()
            && label.chars().count() <= OPTION_LABEL_MAX
            && !label.starts_with('#')
            && !label
                .chars()
                .any(|c| c.is_control() || c == CHOICE_SEPARATOR)
    };
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut note = |language: &str, label: &str, fields: &mut Vec<FieldError>| {
        let key = (language.to_string(), label.to_lowercase());
        if seen.contains(&key) {
            fields.push(FieldError::new("options", "field.option_label_twice"));
        }
        seen.push(key);
    };
    for option in options {
        let label = option.label.trim();
        if !label_ok(label) {
            fields.push(FieldError::new("options", "field.option_label_not_valid"));
        }
        note("", label, fields);
        for (locale, text) in &option.translations {
            let text = text.trim();
            if Locale::parse(locale).is_none() {
                fields.push(FieldError::new("options", "structure.locale_not_valid"));
            } else if !text.is_empty() {
                if !label_ok(text) {
                    fields.push(FieldError::new("options", "field.option_label_not_valid"));
                }
                note(locale, text, fields);
            }
        }
        if option
            .color
            .as_deref()
            .is_some_and(|c| !c.is_empty() && !COLORS.contains(&c))
        {
            fields.push(FieldError::new("options", "structure.color_not_valid"));
        }
        if option
            .icon
            .as_deref()
            .map(str::trim)
            .is_some_and(|i| !i.is_empty() && !no50kyear_core::catalog::is_icon(i))
        {
            fields.push(FieldError::new("options", "structure.icon_not_valid"));
        }
    }
    fields.dedup_by(|a, b| a.field == b.field && a.code == b.code);
}

/// Writes the options of a choice field as given: new ones are made, the
/// listed ones changed and put in the given order, the others deleted.
/// An option that a record holds is not deleted; it can be archived.
async fn write_options(
    work: &mut Work,
    table: &TableRow,
    field_id: i64,
    column: &str,
    ty: FieldType,
    options: &[OptionInput],
) -> Result<(), Error> {
    lock_shared(&mut work.tx, false).await?;
    let existing: Vec<i32> =
        sqlx::query_scalar("SELECT id FROM meta.choice_option WHERE field_id = $1")
            .bind(field_id)
            .fetch_all(&mut *work.tx)
            .await
            .map_err(internal)?;
    let kept: Vec<i32> = options.iter().filter_map(|o| o.id).collect();
    if kept.iter().any(|id| !existing.contains(id))
        || kept
            .iter()
            .enumerate()
            .any(|(i, id)| kept[..i].contains(id))
    {
        return Err(one(FieldError::new("options", "field.option_not_found")));
    }
    let gone: Vec<i32> = existing
        .iter()
        .copied()
        .filter(|id| !kept.contains(id))
        .collect();
    if !gone.is_empty() {
        // Physical names of this engine; the ids are bound.
        let test = if ty == FieldType::MultiChoice {
            format!("{column} && $1")
        } else {
            format!("{column} = ANY ($1)")
        };
        let sql = format!(
            "SELECT EXISTS (SELECT FROM {}.{} WHERE {test})",
            work.schema, table.physical_name
        );
        let held: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .bind(&gone)
            .fetch_one(&mut *work.tx)
            .await
            .map_err(internal)?;
        if held {
            return Err(one(FieldError::new("options", "field.option_in_use")));
        }
        sqlx::query("DELETE FROM meta.choice_option WHERE field_id = $1 AND id = ANY ($2)")
            .bind(field_id)
            .bind(&gone)
            .execute(&mut *work.tx)
            .await
            .map_err(internal)?;
        sqlx::query(
            "DELETE FROM meta.translation WHERE workspace_id = $1 AND object_kind = 'choice_option' \
             AND object_id = ANY ($2)",
        )
        .bind(work.workspace)
        .bind(gone.iter().map(|id| i64::from(*id)).collect::<Vec<_>>())
        .execute(&mut *work.tx)
        .await
        .map_err(internal)?;
    }
    for (position, option) in options.iter().enumerate() {
        let label = option.label.trim();
        let color = option.color.as_deref().filter(|c| !c.is_empty());
        let icon = option
            .icon
            .as_deref()
            .map(str::trim)
            .filter(|i| !i.is_empty());
        let id: i32 = match option.id {
            Some(id) => {
                sqlx::query(
                    "UPDATE meta.choice_option SET label = $3, color = $4, position = $5, archived = $6, icon = $7 \
                     WHERE field_id = $1 AND id = $2",
                )
                .bind(field_id)
                .bind(id)
                .bind(label)
                .bind(color)
                .bind(position as i32 + 1)
                .bind(option.archived)
                .bind(icon)
                .execute(&mut *work.tx)
                .await
                .map_err(internal)?;
                id
            }
            None => sqlx::query_scalar(
                "INSERT INTO meta.choice_option (workspace_id, field_id, label, color, position, archived, icon) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id",
            )
            .bind(work.workspace)
            .bind(field_id)
            .bind(label)
            .bind(color)
            .bind(position as i32 + 1)
            .bind(option.archived)
            .bind(icon)
            .fetch_one(&mut *work.tx)
            .await
            .map_err(internal)?,
        };
        sqlx::query(
            "DELETE FROM meta.translation WHERE workspace_id = $1 AND object_kind = 'choice_option' AND object_id = $2",
        )
        .bind(work.workspace)
        .bind(i64::from(id))
        .execute(&mut *work.tx)
        .await
        .map_err(internal)?;
        for (locale, text) in &option.translations {
            let text = text.trim();
            if text.is_empty() || text == label {
                continue;
            }
            sqlx::query(
                "INSERT INTO meta.translation (workspace_id, object_kind, object_id, locale, label) \
                 VALUES ($1, 'choice_option', $2, $3, $4) \
                 ON CONFLICT (workspace_id, object_kind, object_id, locale) DO UPDATE SET label = EXCLUDED.label",
            )
            .bind(work.workspace)
            .bind(i64::from(id))
            .bind(locale)
            .bind(text)
            .execute(&mut *work.tx)
            .await
            .map_err(internal)?;
        }
    }
    Ok(())
}

/// Deletes the options of fields with what was translated of them.
async fn delete_options(work: &mut Work, fields: &[i64]) -> Result<(), Error> {
    lock_shared(&mut work.tx, false).await?;
    sqlx::query(
        "DELETE FROM meta.translation WHERE workspace_id = $1 AND object_kind = 'choice_option' \
         AND object_id IN (SELECT id FROM meta.choice_option WHERE field_id = ANY ($2))",
    )
    .bind(work.workspace)
    .bind(fields)
    .execute(&mut *work.tx)
    .await
    .map_err(internal)?;
    sqlx::query("DELETE FROM meta.choice_option WHERE field_id = ANY ($1)")
        .bind(fields)
        .execute(&mut *work.tx)
        .await
        .map_err(internal)?;
    Ok(())
}

/// A default of a choice field names options the field offers.
async fn check_default_options(
    work: &mut Work,
    field_id: i64,
    default: Option<&Value>,
) -> Result<(), Error> {
    let Some(ids) = default.and_then(default_options) else {
        return Ok(());
    };
    let offered: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM meta.choice_option WHERE field_id = $1 AND id = ANY ($2) AND NOT archived",
    )
    .bind(field_id)
    .bind(&ids)
    .fetch_one(&mut *work.tx)
    .await
    .map_err(internal)?;
    if offered as usize == ids.len() {
        Ok(())
    } else {
        Err(one(FieldError::new("default", "field.default_not_valid")))
    }
}

/// A formula of a field as the text of its generated column (plan 5.3):
/// made of the record's own fields that are in use and not calculated
/// themselves (PostgreSQL computes a generated column from the others), of
/// the field's type, and refused with the field's message otherwise.
async fn formula_sql(
    work: &mut Work,
    table: i64,
    field: Option<i64>,
    ty: FieldType,
    formula: &Value,
) -> Result<String, Error> {
    let wrong = || one(FieldError::new("formula", "field.formula_not_valid"));
    if !matches!(
        ty,
        FieldType::Text
            | FieldType::Number
            | FieldType::Bool
            | FieldType::Date
            | FieldType::Time
            | FieldType::Datetime
    ) {
        return Err(one(FieldError::new("type", "field.formula_type_not_valid")));
    }
    let expr: no50kyear_core::expr::Expr =
        serde_json::from_value(formula.clone()).map_err(|_| wrong())?;
    let catalog = rules::catalog(work).await?;
    let found = catalog
        .tables()
        .iter()
        .find(|t| t.id == table)
        .ok_or_else(|| no_table(""))?;
    /// Gives a closure the signature a scope wants.
    fn fields_by<
        'a,
        F: Fn(&'a no50kyear_core::catalog::Table) -> Vec<&'a no50kyear_core::catalog::Field>,
    >(
        f: F,
    ) -> F {
        f
    }
    let usable = fields_by(|t| {
        t.fields
            .iter()
            .filter(|f| {
                f.state == no50kyear_core::catalog::FieldState::Active
                    && f.physical_column.is_some()
                    && f.settings.formula.is_none()
                    && f.settings.rollup.is_none()
                    && Some(f.id) != field
            })
            .collect()
    });
    let scope = no50kyear_query::Scope {
        schema: &catalog.workspace.schema_name,
        catalog: &catalog,
        fields: &usable,
    };
    let table = found;
    let (sql, got) =
        no50kyear_query::expr::compile_formula(&expr, table, &scope).map_err(|_| wrong())?;
    if Some(got) != no50kyear_core::expr::Ty::of(ty) {
        return Err(one(FieldError::new("formula", "field.formula_wrong_type")));
    }
    Ok(sql)
}

/// A calculated field of the table whose formula names this field, if there
/// is one: such a field keeps its name and type.
async fn formula_naming(work: &mut Work, table: i64, field: i64) -> Result<Option<String>, Error> {
    let catalog = rules::catalog(work).await?;
    let Some(found) = catalog.tables().iter().find(|t| t.id == table) else {
        return Ok(None);
    };
    Ok(found
        .fields
        .iter()
        .filter(|f| f.state == no50kyear_core::catalog::FieldState::Active && f.id != field)
        .find(|f| {
            f.settings
                .formula
                .as_ref()
                .and_then(|j| serde_json::from_value::<no50kyear_core::expr::Expr>(j.clone()).ok())
                .is_some_and(|e| {
                    no50kyear_query::expr::value_names_field(&e, found, &catalog, field)
                })
        })
        .map(|f| f.name.clone()))
}

fn used_in_formula(field: &str) -> Error {
    Error::new(ErrorKind::Conflict, "field.used_in_formula").param("field", field)
}

/// The types a field can have that "no overlap" is counted within: an
/// exclusion constraint compares it with `=`, which `btree_gist` offers.
fn overlap_scope_fits(ty: FieldType) -> bool {
    matches!(
        ty,
        FieldType::Text
            | FieldType::Email
            | FieldType::Phone
            | FieldType::Url
            | FieldType::Color
            | FieldType::Icon
            | FieldType::Number
            | FieldType::Date
            | FieldType::Choice
            | FieldType::User
            | FieldType::LinkOne
    )
}

/// "No overlap" as a field's stored settings have it.
fn no_overlap_of(settings: &Value) -> Option<NoOverlap> {
    serde_json::from_value(settings.get("no_overlap")?.clone()).ok()
}

/// The appointment field of a table whose "no overlap" is counted within
/// this field, if there is one: such a field keeps its name and type.
async fn overlap_scope_of(
    work: &mut Work,
    table: i64,
    field: &str,
) -> Result<Option<String>, Error> {
    let Some(id) = work
        .fields(table)
        .await?
        .into_iter()
        .filter(|f| !f.trashed && f.ty == FieldType::Appointment)
        .find(|f| no_overlap_of(&f.settings).and_then(|n| n.within).as_deref() == Some(field))
        .map(|f| f.id)
    else {
        return Ok(None);
    };
    // Named as people know it.
    sqlx::query_scalar("SELECT name FROM meta.field WHERE id = $1")
        .bind(id)
        .fetch_optional(&mut *work.tx)
        .await
        .map_err(internal)
}

fn overlap_scope_kept(appointment: &str) -> Error {
    Error::new(ErrorKind::Conflict, "field.overlap_scope_kept").param("field", appointment)
}

/// Whether a rollup fits: a list of links of the table, a field of the
/// linked records whose aggregate is of the field's type, a field that is
/// plain and holds nothing (its column is never read).
async fn check_rollup(
    work: &mut Work,
    table: &TableRow,
    column: &str,
    input: &FieldInput,
    rollup: &no50kyear_core::catalog::Rollup,
    existing: bool,
) -> Result<(), Error> {
    let wrong = || one(FieldError::new("rollup", "field.rollup_not_valid"));
    if input.required
        || input.unique
        || input.searchable
        || input.default.as_ref().is_some_and(|d| !d.is_null())
    {
        return Err(one(FieldError::new("rollup", "field.rollup_plain")));
    }
    let catalog = rules::catalog(work).await?;
    let here = catalog.table_by_id(table.id).ok_or_else(wrong)?;
    let via = here
        .active_fields()
        .find(|f| f.internal_name == rollup.via && f.ty == FieldType::LinkMany)
        .ok_or_else(wrong)?;
    let target = via
        .link
        .as_ref()
        .and_then(|l| catalog.table_by_id(l.target_tbl_id))
        .ok_or_else(wrong)?;
    let of = match &rollup.field {
        None => None,
        Some(name) => Some(
            target
                .active_fields()
                .find(|f| {
                    &f.internal_name == name
                        && f.physical_column.is_some()
                        && f.settings.rollup.is_none()
                })
                .ok_or_else(wrong)?
                .ty,
        ),
    };
    if rollup.aggregate.result(of) != Some(input.ty) {
        return Err(one(FieldError::new("rollup", "field.rollup_wrong_type")));
    }
    if existing {
        let held: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT EXISTS (SELECT 1 FROM {}.{} WHERE {column} IS NOT NULL)",
            work.schema, table.physical_name
        )))
        .fetch_one(&mut *work.tx)
        .await
        .map_err(internal)?;
        if held {
            return Err(one(FieldError::new("rollup", "field.rollup_needs_empty")));
        }
    }
    Ok(())
}

/// A rollup of the workspace that is made from this field (as its list of
/// links or as the field of the linked records): its name.
async fn rollup_naming(work: &mut Work, field: i64) -> Result<Option<String>, Error> {
    let catalog = rules::catalog(work).await?;
    let Some(named) = catalog.field_by_id(field) else {
        return Ok(None);
    };
    for table in catalog.tables() {
        for f in table.active_fields() {
            let Some(rollup) = &f.settings.rollup else {
                continue;
            };
            let Some(via) = table
                .active_fields()
                .find(|v| v.internal_name == rollup.via)
            else {
                continue;
            };
            let target = via.link.as_ref().map(|l| l.target_tbl_id);
            let uses = via.id == field
                || (Some(named.tbl_id) == target
                    && rollup.field.as_deref() == Some(named.internal_name.as_str()));
            if uses {
                return Ok(Some(f.name.clone()));
            }
        }
    }
    Ok(None)
}

/// The field of a table by internal name, in use: (type, table a link leads to).
async fn active_field(
    work: &mut Work,
    table: i64,
    name: &str,
) -> Result<Option<(FieldType, Option<i64>)>, Error> {
    let row: Option<(String, Option<i64>)> = sqlx::query_as(
        "SELECT type, target_tbl_id FROM meta.field WHERE tbl_id = $1 AND internal_name = $2 AND state = 'active'",
    )
    .bind(table)
    .bind(name)
    .fetch_optional(&mut *work.tx)
    .await
    .map_err(internal)?;
    Ok(row.and_then(|(ty, target)| FieldType::parse(&ty).map(|ty| (ty, target))))
}

/// Whether the source of a choice from a table leads somewhere: a table of
/// the workspace in use, a view of it, and fields to match that hold the
/// same kind of single value (a link: to the same table).
async fn check_source(work: &mut Work, here: i64, source: &ChoiceSource) -> Result<(), Error> {
    let table: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM meta.tbl WHERE workspace_id = $1 AND internal_name = $2 AND state = 'active'",
    )
    .bind(work.workspace)
    .bind(&source.table)
    .fetch_optional(&mut *work.tx)
    .await
    .map_err(internal)?;
    let Some(table) = table else {
        return Err(one(FieldError::new("source", "field.source_not_valid")));
    };
    if let Some(view) = &source.view {
        let found: Option<i64> =
            sqlx::query_scalar("SELECT id FROM meta.view WHERE tbl_id = $1 AND internal_name = $2")
                .bind(table)
                .bind(view)
                .fetch_optional(&mut *work.tx)
                .await
                .map_err(internal)?;
        if found.is_none() {
            return Err(one(FieldError::new("source", "field.source_not_valid")));
        }
    }
    if let Some(matching) = &source.matching {
        let there = active_field(work, table, &matching.there).await?;
        let mine = active_field(work, here, &matching.here).await?;
        let fits = match (there, mine) {
            (Some((a, a_to)), Some((b, b_to))) => {
                let (ta, tb) = (
                    no50kyear_core::expr::Ty::of(a),
                    no50kyear_core::expr::Ty::of(b),
                );
                ta.is_some()
                    && ta == tb
                    // Options are a field's own: no two fields share one.
                    && !matches!(
                        ta,
                        Some(no50kyear_core::expr::Ty::Choice
                            | no50kyear_core::expr::Ty::Multi
                            | no50kyear_core::expr::Ty::Location)
                    )
                    && (a != FieldType::LinkOne || a_to == b_to)
            }
            _ => false,
        };
        if !fits {
            return Err(one(FieldError::new("source", "field.matching_not_valid")));
        }
    }
    Ok(())
}

/// Writes the settings a field has after a change, and makes or drops what
/// they ask of the column. `old`: the field as it was, None for a new one.
/// `retyped`: the column has another type now (and none of its old constraints).
async fn settle_settings(
    work: &mut Work,
    table: &TableRow,
    field: i64,
    column: &str,
    input: &FieldInput,
    old: Option<&FieldRow>,
    retyped: bool,
) -> Result<(), Error> {
    let before: FieldSettings = old
        .and_then(|o| no50kyear_core::document::decode::<FieldSettings>(&o.settings).ok())
        .unwrap_or_default();
    let mut after = input.settings.clone().unwrap_or_else(|| before.clone());
    if input.ty != FieldType::Appointment {
        after.no_overlap = None;
    }
    // A rollup (plan 5.3): a number, text or date with nothing in its
    // column, worked out from a list of links of its table.
    if !matches!(
        input.ty,
        FieldType::Number | FieldType::Text | FieldType::Date | FieldType::Datetime
    ) || after.formula.is_some()
    {
        after.rollup = None;
    }
    if let Some(rollup) = &after.rollup
        && before.rollup.as_ref() != Some(rollup)
    {
        check_rollup(work, table, column, input, rollup, old.is_some()).await?;
    }
    if !input.ty.is_dynamic_choice() {
        after.source = None;
    } else if let Some(source) = &after.source {
        // Checked when it is set; without one the field offers nothing yet.
        if input.settings.is_some() {
            check_source(work, table.id, source).await?;
        }
    }
    // What is counted within must be another field of the table, in use, of a type `=` compares.
    let mut scope_column = None;
    if let Some(within) = after.no_overlap.as_ref().and_then(|n| n.within.as_deref()) {
        let found = work.fields(table.id).await?.into_iter().find(|f| {
            f.internal_name == within && !f.trashed && f.id != field && overlap_scope_fits(f.ty)
        });
        match found {
            Some(f) => scope_column = Some(f.column),
            None => {
                return Err(one(FieldError::new(
                    "no_overlap_within",
                    "field.overlap_scope_not_valid",
                )));
            }
        }
    }
    let had = if retyped || old.is_some_and(|o| o.ty != FieldType::Appointment) {
        None
    } else {
        before.no_overlap.clone()
    };
    let schema = work.schema.clone();
    let physical = &table.physical_name;
    if had != after.no_overlap {
        if had.is_some() {
            work.cancel_followups(&[format!("{column}_ex")]).await?;
            work.run(
                Class::Instant,
                format!("ALTER TABLE {schema}.{physical} DROP CONSTRAINT IF EXISTS {column}_ex"),
            )
            .await?;
        }
        if after.no_overlap.is_some() {
            // Built with the rows there are, which it checks: a follow-up
            // that fails while two of them overlap (structure log).
            let compared = match &scope_column {
                Some(scope) => format!("{scope} WITH =, {column} WITH &&"),
                None => format!("{column} WITH &&"),
            };
            work.later(
                "index",
                Class::Scan,
                format!(
                    "ALTER TABLE {schema}.{physical} ADD CONSTRAINT {column}_ex EXCLUDE USING gist ({compared})"
                ),
            );
        }
    }
    let stored = no50kyear_core::document::encode(&after);
    sqlx::query("UPDATE meta.field SET settings = $2 WHERE id = $1")
        .bind(field)
        .bind(stored)
        .execute(&mut *work.tx)
        .await
        .map_err(internal)?;
    Ok(())
}

/// A table whose settings keep file fields off it (release 1.2,
/// `TableSettings::no_files`) gets none: not added, not by a change of
/// type, not out of the trash.
async fn files_refused(work: &mut Work, table: i64, ty: FieldType) -> Result<(), Error> {
    if !matches!(ty, FieldType::File | FieldType::Files) {
        return Ok(());
    }
    let off: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM meta.tbl WHERE id = $1 AND settings @> '{\"no_files\": true}')",
    )
    .bind(table)
    .fetch_one(&mut *work.tx)
    .await
    .map_err(internal)?;
    if off {
        return Err(one(FieldError::new("type", "table.files_off")));
    }
    Ok(())
}

async fn add_field(work: &mut Work, table: &str, input: &FieldInput) -> Result<Touched, Error> {
    if input.ty.is_link() {
        return add_link(work, table, input).await;
    }
    let table = work.active_table(table).await?;
    files_refused(work, table.id, input.ty).await?;
    let before = work.snapshot(table.id).await?;
    // Every download asks which record holds the document: that needs the index.
    let input = &FieldInput {
        indexed: input.indexed || input.ty.holds_documents(),
        ..input.clone()
    };
    let (name, internal_name, column_type, default) = checked_field(input)?;
    let internal_name = field_name(work, table.id, internal_name, &name).await?;
    let has_rows = work.has_rows(&table).await?;
    // Every row there is would break the rule at once.
    if input.required && default.is_none() && has_rows {
        return Err(one(FieldError::new(
            "default",
            "field.required_needs_default",
        )));
    }
    let formula = input.settings.as_ref().and_then(|s| s.formula.clone());
    if formula.is_some() && (input.required || default.is_some() || input.searchable) {
        return Err(one(FieldError::new("formula", "field.calculated_plain")));
    }
    let generated = match &formula {
        Some(formula) => Some(formula_sql(work, table.id, None, input.ty, formula).await?),
        None => None,
    };
    let column = next_physical(work, "f").await?;
    let field_id: i64 = sqlx::query_scalar(
        "INSERT INTO meta.field (workspace_id, tbl_id, name, internal_name, physical_column, type, position, \
                                 required, unique_values, indexed, searchable, default_value) \
         VALUES ($1, $2, $3, $4, $5, $6, (SELECT coalesce(max(position), 0) + 1 FROM meta.field WHERE tbl_id = $2), \
                 $7, $8, $9, $10, $11) RETURNING id",
    )
    .bind(work.workspace)
    .bind(table.id)
    .bind(&name)
    .bind(&internal_name)
    .bind(&column)
    .bind(input.ty.as_str())
    .bind(input.required)
    .bind(input.unique)
    .bind(input.indexed)
    .bind(input.searchable)
    .bind(input.default.as_ref().filter(|v| !v.is_null()))
    .fetch_one(&mut *work.tx)
    .await
    .map_err(internal)?;
    write_field_roles(work, field_id, input).await?;
    if input.ty.has_options() {
        if let Some(options) = &input.options {
            // A new field has no options yet: none of the given ones can name one.
            write_options(work, &table, field_id, &column, input.ty, options).await?;
        }
        check_default_options(work, field_id, input.default.as_ref()).await?;
    }

    let schema = work.schema.clone();
    let physical = table.physical_name.clone();
    work.drop_view(&table.internal_name).await?;
    // A constant default and NOT NULL with it do not rewrite the table.
    let mut definition =
        format!("ALTER TABLE {schema}.{physical} ADD COLUMN {column} {column_type}");
    // Calculated: the database writes it, for the rows there are too (a rewrite).
    if let Some(sql) = &generated {
        definition.push_str(&format!(" GENERATED ALWAYS AS ({sql}) STORED"));
    }
    if let Some(default) = &default {
        definition.push_str(&format!(" DEFAULT {default}"));
    }
    if input.required {
        definition.push_str(" NOT NULL");
    }
    let class = if generated.is_some() && has_rows {
        Class::Rewrite
    } else {
        Class::Instant
    };
    work.run(class, definition).await?;
    work.run(Class::Instant, column_grant(&schema, &physical, &column))
        .await?;
    constrain(work, &physical, &column, input.ty).await?;
    settle_settings(work, &table, field_id, &column, input, None, false).await?;
    if input.unique {
        unique_later(work, &physical, &column);
    }
    if input.indexed {
        index_later(work, &physical, &column, input.ty);
    }
    if input.searchable {
        // Only a default gives the rows there are something to find.
        work.search_changed(&table, has_rows && default.is_some())
            .await?;
    }
    work.create_view(&table).await?;
    Ok(Touched {
        table_id: Some(table.id),
        before,
        table: Some(table.internal_name),
        field: Some(internal_name),
    })
}

async fn update_field(
    work: &mut Work,
    table: &str,
    field: &str,
    input: &FieldInput,
) -> Result<Touched, Error> {
    let table = work.active_table(table).await?;
    // A list of links has no column: only its names can change.
    if let Some(link) = work.link(table.id, field).await?
        && link.here_type == FieldType::LinkMany
    {
        return rename_link_many(work, &table, &link, input).await;
    }
    let old = work.field(table.id, field).await?;
    if old.trashed {
        return Err(no_field(field));
    }
    if work.changing(old.id).await? {
        return Err(type_change_running());
    }
    if input.ty != old.ty {
        files_refused(work, table.id, input.ty).await?;
    }
    // A link stays a link, to the table it was made for.
    if input.ty != old.ty && (input.ty.is_link() || old.ty.is_link()) {
        return Err(one(FieldError::new("type", "field.link_type_fixed")));
    }
    if old.ty == FieldType::LinkOne {
        if input.default.as_ref().is_some_and(|d| !d.is_null()) {
            return Err(one(FieldError::new("default", "field.default_not_valid")));
        }
        change_on_delete(work, &table, &old, input).await?;
    }
    let renamed =
        !input.internal_name.trim().is_empty() && input.internal_name.trim() != old.internal_name;
    if (renamed || input.ty != old.ty)
        && let Some(named_in) = rules::names(work, old.id).await?
    {
        return Err(rules::used_in_rule(&named_in));
    }
    if (renamed || input.ty != old.ty)
        && let Some(link) = links::names(work, old.id).await?
    {
        return Err(links::used_in_link(&link));
    }
    if (renamed || input.ty != old.ty)
        && let Some(automation) = automations::naming_field(work, old.id).await?
    {
        return Err(automations::field_used(&automation));
    }
    if (renamed || input.ty != old.ty) && syncs::names_field(work, old.id).await? {
        return Err(syncs::field_used());
    }
    if (renamed || input.ty != old.ty)
        && let Some(appointment) = overlap_scope_of(work, table.id, &old.internal_name).await?
    {
        return Err(overlap_scope_kept(&appointment));
    }
    if (renamed || input.ty != old.ty)
        && let Some(calculated) = formula_naming(work, table.id, old.id).await?
    {
        return Err(used_in_formula(&calculated));
    }
    if (renamed || input.ty != old.ty)
        && let Some(rollup) = rollup_naming(work, old.id).await?
    {
        return Err(used_in_formula(&rollup));
    }
    // A calculated field: its formula changes, or it stops being calculated
    // and keeps its values; a field is calculated from the start or never.
    let was = no50kyear_core::document::decode::<FieldSettings>(&old.settings)
        .ok()
        .and_then(|s| s.formula);
    let wants = match &input.settings {
        Some(settings) => settings.formula.clone(),
        None => was.clone(),
    };
    if wants.is_some() && was.is_none() {
        return Err(one(FieldError::new(
            "formula",
            "field.formula_on_new_field",
        )));
    }
    if was.is_some() && input.ty != old.ty {
        return Err(one(FieldError::new("type", "field.calculated_type_fixed")));
    }
    if wants.is_some()
        && (input.required
            || input.searchable
            || input.default.as_ref().is_some_and(|d| !d.is_null()))
    {
        return Err(one(FieldError::new("formula", "field.calculated_plain")));
    }
    let new_expression = match (&was, &wants) {
        (Some(before), Some(after)) if before != after => Some(Some(
            formula_sql(work, table.id, Some(old.id), input.ty, after).await?,
        )),
        (Some(_), None) => Some(None),
        _ => None,
    };
    let before = work.snapshot(table.id).await?;
    let (name, internal_name, column_type, default) = checked_field(input)?;
    // A foreign key without an index makes every deletion in the other table a
    // scan; a file without one, every download.
    let indexed = input.indexed
        || matches!(
            old.ty,
            FieldType::LinkOne | FieldType::File | FieldType::Files | FieldType::Signature
        );
    let input = &FieldInput {
        indexed,
        ..input.clone()
    };
    let internal_name = match internal_name {
        Some(given) if given != old.internal_name => {
            free_name(
                &mut work.tx,
                FIELD_NAME_EXISTS,
                table.id,
                Some(given),
                &name,
                "field",
            )
            .await?
        }
        _ => old.internal_name.clone(),
    };
    let schema = work.schema.clone();
    let physical = table.physical_name.clone();
    let column = old.column.clone();
    let on = format!("ALTER TABLE {schema}.{physical}");
    work.drop_view(&table.internal_name).await?;

    // The type. Text and multi-line text are the same column; anything else
    // is converted only while there is nothing to convert.
    let same_column = column_type == self::column_type(old.ty).unwrap_or("");
    // Text that is there may not have the form the new type asks for. And
    // rich text is HTML: plain text that became it would be read as markup,
    // HTML that became plain text would show its tags (PROGRESS Q116).
    let formed = matches!(
        input.ty,
        FieldType::Email
            | FieldType::Phone
            | FieldType::Url
            | FieldType::RichText
            | FieldType::Color
            | FieldType::Icon
    ) || old.ty == FieldType::RichText;
    if input.ty != old.ty && same_column && formed && work.has_rows(&table).await? {
        return Err(one(FieldError::new(
            "type",
            "field.type_change_needs_empty",
        )));
    }
    // What held the column to its old type goes before the type does: a
    // foreign key cannot follow a column into another type.
    if input.ty != old.ty && (same_column || !work.has_rows(&table).await?) {
        unconstrain(work, &physical, &column).await?;
    }
    if input.ty != old.ty && !same_column {
        if work.has_rows(&table).await? {
            // With records the type changes step by step, beside the field as it is.
            if conversion(old.ty, input.ty, &column, 0).is_none() {
                return Err(one(FieldError::new(
                    "type",
                    "field.type_change_needs_empty",
                )));
            }
            expand(work, &table, &old, input, &name, &internal_name).await?;
            work.create_view(&table).await?;
            return Ok(Touched {
                table_id: Some(table.id),
                before,
                table: Some(table.internal_name),
                field: Some(internal_name),
            });
        }
        work.run(
            Class::Instant,
            format!("{on} ALTER COLUMN {column} DROP DEFAULT"),
        )
        .await?;
        if old.unique {
            work.run(
                Class::Instant,
                format!("{on} DROP CONSTRAINT IF EXISTS {column}_uq"),
            )
            .await?;
            work.run(
                Class::Instant,
                format!("DROP INDEX IF EXISTS {schema}.{column}_uq"),
            )
            .await?;
        }
        if old.indexed {
            work.run(
                Class::Instant,
                format!("DROP INDEX IF EXISTS {schema}.{column}_ix"),
            )
            .await?;
        }
        work.cancel_followups(&[format!("{column}_uq"), format!("{column}_ix")])
            .await?;
        work.run(
            Class::Instant,
            format!("{on} ALTER COLUMN {column} TYPE {column_type} USING NULL::{column_type}"),
        )
        .await?;
    }
    let retyped = input.ty != old.ty && !same_column;
    // The constraint belongs to the type, too.
    if input.ty != old.ty {
        constrain(work, &physical, &column, input.ty).await?;
    }
    // The options belong to the type: a field that is no choice any more has none.
    if old.ty.has_options() && !(input.ty.has_options()) {
        delete_options(work, &[old.id]).await?;
    }
    if input.ty.has_options() {
        if let Some(options) = &input.options {
            write_options(work, &table, old.id, &column, input.ty, options).await?;
        }
        check_default_options(work, old.id, input.default.as_ref()).await?;
    }

    // The default.
    let default_changed =
        retyped || input.default.as_ref().filter(|v| !v.is_null()) != old.default.as_ref();
    if default_changed {
        match &default {
            Some(default) => {
                work.run(
                    Class::Instant,
                    format!("{on} ALTER COLUMN {column} SET DEFAULT {default}"),
                )
                .await?
            }
            None if !retyped => {
                work.run(
                    Class::Instant,
                    format!("{on} ALTER COLUMN {column} DROP DEFAULT"),
                )
                .await?
            }
            None => {}
        }
    }

    // Required.
    if input.required && !old.required {
        // The records there are that have no value get the default first, if
        // the field has one: that is what a default is for. This is a change
        // of those records like any other: a new revision, an entry in the history.
        if let Some(default) = &default {
            work.later(
                "backfill",
                Class::Rewrite,
                format!(
                    "UPDATE {schema}.{physical} SET {column} = {default}, rev = rev + 1, updated_at = now() \
                     WHERE id >= $1 AND id < $2 AND {column} IS NULL"
                ),
            );
        }
        work.run(
            Class::Instant,
            format!("{on} DROP CONSTRAINT IF EXISTS {column}_nn"),
        )
        .await?;
        work.run(
            Class::Instant,
            format!(
                "{on} ADD CONSTRAINT {column}_nn CHECK ({}) NOT VALID",
                has_value(&column, input.ty)
            ),
        )
        .await?;
        require_later(work, &physical, &column);
    } else if !input.required && old.required {
        work.cancel_followups(&[column.clone(), format!("{column}_nn")])
            .await?;
        work.run(
            Class::Instant,
            format!("{on} ALTER COLUMN {column} DROP NOT NULL"),
        )
        .await?;
        work.run(
            Class::Instant,
            format!("{on} DROP CONSTRAINT IF EXISTS {column}_nn"),
        )
        .await?;
    }

    // Unique and indexed. After a change of type both are built again.
    let had_unique = old.unique && !retyped;
    let had_index = old.indexed && !retyped;
    if input.unique && !had_unique {
        unique_later(work, &physical, &column);
    } else if !input.unique && had_unique {
        work.cancel_followups(&[format!("{column}_uq")]).await?;
        work.run(
            Class::Instant,
            format!("{on} DROP CONSTRAINT IF EXISTS {column}_uq"),
        )
        .await?;
        work.run(
            Class::Instant,
            format!("DROP INDEX IF EXISTS {schema}.{column}_uq"),
        )
        .await?;
    }
    if input.indexed && !had_index {
        index_later(work, &physical, &column, input.ty);
    } else if !input.indexed && had_index {
        work.cancel_followups(&[format!("{column}_ix")]).await?;
        work.run(
            Class::Instant,
            format!("DROP INDEX IF EXISTS {schema}.{column}_ix"),
        )
        .await?;
    }

    sqlx::query(
        "UPDATE meta.field SET name = $2, internal_name = $3, type = $4, required = $5, unique_values = $6, \
                indexed = $7, searchable = $8, default_value = $9 WHERE id = $1",
    )
    .bind(old.id)
    .bind(&name)
    .bind(&internal_name)
    .bind(input.ty.as_str())
    .bind(input.required)
    .bind(input.unique)
    .bind(input.indexed)
    .bind(input.searchable)
    .bind(input.default.as_ref().filter(|v| !v.is_null()))
    .execute(&mut *work.tx)
    .await
    .map_err(internal)?;

    match new_expression {
        Some(Some(sql)) => {
            work.run(
                Class::Rewrite,
                format!("{on} ALTER COLUMN {column} SET EXPRESSION AS ({sql})"),
            )
            .await?
        }
        Some(None) => {
            work.run(
                Class::Instant,
                format!("{on} ALTER COLUMN {column} DROP EXPRESSION"),
            )
            .await?
        }
        None => {}
    }
    write_field_roles(work, old.id, input).await?;
    settle_settings(work, &table, old.id, &column, input, Some(&old), retyped).await?;
    if input.searchable != old.searchable || (retyped && input.searchable) {
        work.search_changed(&table, true).await?;
    }
    work.create_view(&table).await?;
    Ok(Touched {
        table_id: Some(table.id),
        before,
        table: Some(table.internal_name),
        field: Some(internal_name),
    })
}

// ---------------------------------------------------------------- links

fn on_delete_sql(on_delete: OnDelete) -> &'static str {
    match on_delete {
        OnDelete::Restrict => "RESTRICT",
        OnDelete::SetNull => "SET NULL",
        OnDelete::Cascade => "CASCADE",
    }
}

/// The foreign key of a link column, not yet checked against the rows
/// there are (ADR 1 §6).
fn foreign_key(
    schema: &str,
    table: &str,
    column: &str,
    target: &str,
    on_delete: OnDelete,
) -> String {
    format!(
        "ALTER TABLE {schema}.{table} ADD CONSTRAINT {column}_fk FOREIGN KEY ({column}) \
         REFERENCES {schema}.{target} (id) ON DELETE {} NOT VALID",
        on_delete_sql(on_delete)
    )
}

fn validate_later(work: &mut Work, table: &str, column: &str) {
    let sql = format!(
        "ALTER TABLE {}.{table} VALIDATE CONSTRAINT {column}_fk",
        work.schema
    );
    work.later("validate", Class::Scan, sql);
}

/// Who reads and writes the rows of a junction table: whoever sees both
/// records it joins (the subqueries run under the rules of those tables),
/// and to write, has a role that edits.
fn junction_statements(
    schema: &str,
    junction: &str,
    a: &str,
    b: &str,
    workspace: i64,
) -> Vec<String> {
    let mut statements = vec![
        format!(
            "CREATE TABLE {schema}.{junction} ( \
               a_id bigint NOT NULL REFERENCES {schema}.{a} (id) ON DELETE CASCADE, \
               b_id bigint NOT NULL REFERENCES {schema}.{b} (id) ON DELETE CASCADE, \
               PRIMARY KEY (a_id, b_id))"
        ),
        format!("CREATE INDEX {junction}_b ON {schema}.{junction} (b_id, a_id)"),
        format!(
            "ALTER TABLE {schema}.{junction} ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY"
        ),
        format!("GRANT SELECT, INSERT, DELETE ON {schema}.{junction} TO no50kyear_app"),
    ];
    // Until the rules of the two tables say otherwise: editors join and part.
    statements.extend(rules::junction_policies(
        schema,
        junction,
        a,
        b,
        workspace,
        &["editor".to_string()],
    ));
    statements
}

/// The two names of one side of a relation.
struct Named<'a> {
    name: &'a str,
    /// None: made from the name.
    internal_name: Option<String>,
}

/// Writes the catalog row of one side of a relation and returns its id and
/// internal name.
#[allow(clippy::too_many_arguments)]
async fn link_field(
    work: &mut Work,
    table: &TableRow,
    named: Named<'_>,
    ty: FieldType,
    column: Option<&str>,
    relation: i64,
    side: &str,
    target: i64,
    flags: (bool, bool),
) -> Result<(i64, String), Error> {
    let internal_name = field_name(work, table.id, named.internal_name, named.name).await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO meta.field (workspace_id, tbl_id, name, internal_name, physical_column, type, position, \
                                 required, unique_values, indexed, relation_id, relation_side, target_tbl_id) \
         VALUES ($1, $2, $3, $4, $5, $6, (SELECT coalesce(max(position), 0) + 1 FROM meta.field WHERE tbl_id = $2), \
                 $7, $8, $9, $10, $11::\"char\", $12) RETURNING id",
    )
    .bind(work.workspace)
    .bind(table.id)
    .bind(named.name)
    .bind(&internal_name)
    .bind(column)
    .bind(ty.as_str())
    .bind(flags.0)
    .bind(flags.1)
    .bind(column.is_some())
    .bind(relation)
    .bind(side)
    .bind(target)
    .fetch_one(&mut *work.tx)
    .await
    .map_err(internal)?;
    Ok((id, internal_name))
}

/// A new link field. Whichever side is asked for, the relation gets both:
/// a link to one record and the list of those links on the other table, or
/// a list on each side with a junction table between them.
async fn add_link(work: &mut Work, table: &str, input: &FieldInput) -> Result<Touched, Error> {
    let table = work.active_table(table).await?;
    let before = work.snapshot(table.id).await?;
    let mut problems = Vec::new();
    let name = checked_name(&input.name, &mut problems);
    let given = checked_internal_name(&input.internal_name, &mut problems);
    if given
        .as_deref()
        .is_some_and(|n| RESERVED_FIELD_NAMES.contains(&n))
    {
        problems.push(FieldError::new(
            "internal_name",
            "structure.internal_name_reserved",
        ));
    }
    if input.default.as_ref().is_some_and(|d| !d.is_null()) {
        problems.push(FieldError::new("default", "field.default_not_valid"));
    }
    if input.searchable {
        problems.push(FieldError::new("searchable", "field.search_needs_text"));
    }
    let many = input.ty == FieldType::LinkMany;
    if many && (input.required || input.unique) {
        problems.push(FieldError::new("required", "field.link_many_has_no_rules"));
    }
    let Some(link) = input.link.as_ref().filter(|l| !l.target.trim().is_empty()) else {
        problems.push(FieldError::new("target", "field.link_needs_target"));
        return Err(Error::not_valid(problems));
    };
    if link.on_delete == OnDelete::SetNull && input.required && !many {
        problems.push(FieldError::new(
            "on_delete",
            "field.link_required_cannot_empty",
        ));
    }
    let reverse = link.reverse_name.trim();
    let reverse = if reverse.is_empty() {
        table.name.clone()
    } else {
        let mut ignored = Vec::new();
        let checked = checked_name(reverse, &mut ignored);
        if !ignored.is_empty() {
            problems.push(FieldError::new("reverse_name", "structure.name_not_valid"));
        }
        checked
    };
    done(problems)?;
    let target = match work.active_table(link.target.trim()).await {
        Ok(target) => target,
        Err(_) => {
            return Err(one(FieldError::new(
                "target",
                "field.link_target_not_found",
            )));
        }
    };
    let here = Named {
        name: &name,
        internal_name: given,
    };
    let there = Named {
        name: &reverse,
        internal_name: None,
    };
    let internal_name = match (input.ty, link.many_to_many) {
        (FieldType::LinkOne, _) => {
            link_to_one(work, &table, &target, here, there, input, link.on_delete)
                .await?
                .0
        }
        // The list is asked for: the link itself is the other table's field.
        (_, false) => {
            let plain = FieldInput::new(&reverse, FieldType::LinkOne);
            link_to_one(work, &target, &table, there, here, &plain, link.on_delete)
                .await?
                .1
        }
        (_, true) => many_to_many(work, &table, &target, here, there).await?,
    };
    if input.roles.is_some() {
        let made: i64 = sqlx::query_scalar(
            "SELECT id FROM meta.field WHERE tbl_id = $1 AND internal_name = $2 AND state = 'active'",
        )
        .bind(table.id)
        .bind(&internal_name)
        .fetch_one(&mut *work.tx)
        .await
        .map_err(internal)?;
        write_field_roles(work, made, input).await?;
    }
    Ok(Touched {
        table_id: Some(table.id),
        before,
        table: Some(table.internal_name),
        field: Some(internal_name),
    })
}

/// A link from `holder` to one record of `target`, and the list of those
/// links on `target`. Returns the internal names of the two fields.
async fn link_to_one(
    work: &mut Work,
    holder: &TableRow,
    target: &TableRow,
    one_side: Named<'_>,
    many_side: Named<'_>,
    input: &FieldInput,
    on_delete: OnDelete,
) -> Result<(String, String), Error> {
    // Every record there is would have no link at once.
    if input.required && work.has_rows(holder).await? {
        return Err(one(FieldError::new(
            "required",
            "field.link_required_later",
        )));
    }
    let schema = work.schema.clone();
    let relation: i64 = sqlx::query_scalar(
        "INSERT INTO meta.relation (workspace_id, kind, on_delete) VALUES ($1, 'one', $2) RETURNING id",
    )
    .bind(work.workspace)
    .bind(on_delete.as_str())
    .fetch_one(&mut *work.tx)
    .await
    .map_err(internal)?;
    let column = next_physical(work, "f").await?;
    let (_, one_name) = link_field(
        work,
        holder,
        one_side,
        FieldType::LinkOne,
        Some(&column),
        relation,
        "a",
        target.id,
        (input.required, input.unique),
    )
    .await?;
    let (_, many_name) = link_field(
        work,
        target,
        many_side,
        FieldType::LinkMany,
        None,
        relation,
        "b",
        holder.id,
        (false, false),
    )
    .await?;
    let physical = holder.physical_name.clone();
    work.drop_view(&holder.internal_name).await?;
    let mut definition = format!("ALTER TABLE {schema}.{physical} ADD COLUMN {column} bigint");
    if input.required {
        definition.push_str(" NOT NULL");
    }
    work.run(Class::Instant, definition).await?;
    work.run(
        Class::Instant,
        foreign_key(
            &schema,
            &physical,
            &column,
            &target.physical_name,
            on_delete,
        ),
    )
    .await?;
    work.run(Class::Instant, column_grant(&schema, &physical, &column))
        .await?;
    validate_later(work, &physical, &column);
    index_later(work, &physical, &column, FieldType::LinkOne);
    if input.unique {
        unique_later(work, &physical, &column);
    }
    work.create_view(holder).await?;
    // The write policies of the holder now look at the record the link points at.
    rules::refresh(work, &[holder.id]).await?;
    Ok((one_name, many_name))
}

/// A list of links on each of two tables, with a junction table between
/// them. Returns the internal name of the field on `here`.
async fn many_to_many(
    work: &mut Work,
    here: &TableRow,
    there: &TableRow,
    here_named: Named<'_>,
    there_named: Named<'_>,
) -> Result<String, Error> {
    let schema = work.schema.clone();
    let junction = next_physical(work, "t").await?;
    let relation: i64 = sqlx::query_scalar(
        "INSERT INTO meta.relation (workspace_id, kind, junction_name) VALUES ($1, 'many_to_many', $2) RETURNING id",
    )
    .bind(work.workspace)
    .bind(&junction)
    .fetch_one(&mut *work.tx)
    .await
    .map_err(internal)?;
    let (_, name) = link_field(
        work,
        here,
        here_named,
        FieldType::LinkMany,
        None,
        relation,
        "a",
        there.id,
        (false, false),
    )
    .await?;
    link_field(
        work,
        there,
        there_named,
        FieldType::LinkMany,
        None,
        relation,
        "b",
        here.id,
        (false, false),
    )
    .await?;
    let workspace = work.workspace;
    for sql in junction_statements(
        &schema,
        &junction,
        &here.physical_name,
        &there.physical_name,
        workspace,
    ) {
        work.run(Class::Instant, sql).await?;
    }
    // With the roles the rules of the two tables really have.
    rules::refresh(work, &[here.id]).await?;
    Ok(name)
}

/// Name and internal name of a list of links. It has nothing else to change.
async fn rename_link_many(
    work: &mut Work,
    table: &TableRow,
    link: &LinkRow,
    input: &FieldInput,
) -> Result<Touched, Error> {
    if link.trashed {
        return Err(no_field(&link.here_name));
    }
    if input.ty != FieldType::LinkMany {
        return Err(one(FieldError::new("type", "field.link_type_fixed")));
    }
    if input.required || input.unique || input.searchable {
        return Err(one(FieldError::new(
            "required",
            "field.link_many_has_no_rules",
        )));
    }
    let before = work.snapshot(table.id).await?;
    let mut problems = Vec::new();
    let name = checked_name(&input.name, &mut problems);
    let given = checked_internal_name(&input.internal_name, &mut problems);
    done(problems)?;
    let internal_name = match given {
        Some(given) if given != link.here_name => {
            if RESERVED_FIELD_NAMES.contains(&given.as_str()) {
                return Err(one(FieldError::new(
                    "internal_name",
                    "structure.internal_name_reserved",
                )));
            }
            free_name(
                &mut work.tx,
                FIELD_NAME_EXISTS,
                table.id,
                Some(given),
                &name,
                "field",
            )
            .await?
        }
        _ => link.here_name.clone(),
    };
    sqlx::query(
        "UPDATE meta.field SET name = $3, internal_name = $4 WHERE tbl_id = $1 AND internal_name = $2 AND state = 'active'",
    )
    .bind(table.id)
    .bind(&link.here_name)
    .bind(&name)
    .bind(&internal_name)
    .execute(&mut *work.tx)
    .await
    .map_err(internal)?;
    write_field_roles(work, link.here_field, input).await?;
    Ok(Touched {
        table_id: Some(table.id),
        before,
        table: Some(table.internal_name.clone()),
        field: Some(internal_name),
    })
}

/// What happens to the linking records when a linked one is deleted: the
/// foreign key is made again, unchecked, and validated afterwards.
async fn change_on_delete(
    work: &mut Work,
    table: &TableRow,
    old: &FieldRow,
    input: &FieldInput,
) -> Result<(), Error> {
    let Some(wanted) = input.link.as_ref().map(|l| l.on_delete) else {
        return Ok(());
    };
    let Some(link) = work.link(table.id, &old.internal_name).await? else {
        return Ok(());
    };
    if wanted == OnDelete::SetNull && input.required {
        return Err(one(FieldError::new(
            "on_delete",
            "field.link_required_cannot_empty",
        )));
    }
    let current: String = sqlx::query_scalar("SELECT on_delete FROM meta.relation WHERE id = $1")
        .bind(link.relation)
        .fetch_one(&mut *work.tx)
        .await
        .map_err(internal)?;
    if current == wanted.as_str() {
        return Ok(());
    }
    sqlx::query("UPDATE meta.relation SET on_delete = $2 WHERE id = $1")
        .bind(link.relation)
        .bind(wanted.as_str())
        .execute(&mut *work.tx)
        .await
        .map_err(internal)?;
    let schema = work.schema.clone();
    let physical = table.physical_name.clone();
    let column = old.column.clone();
    work.cancel_followups(&[format!("{column}_fk")]).await?;
    work.run(
        Class::Instant,
        format!("ALTER TABLE {schema}.{physical} DROP CONSTRAINT IF EXISTS {column}_fk"),
    )
    .await?;
    work.run(
        Class::Instant,
        foreign_key(
            &schema,
            &physical,
            &column,
            &link.b_table.physical_name,
            wanted,
        ),
    )
    .await?;
    validate_later(work, &physical, &column);
    Ok(())
}

/// Takes both fields of a relation away from users. The column keeps its
/// values, the junction table its rows; the foreign key of a column goes,
/// so that the records it points at can be deleted meanwhile.
async fn trash_link(work: &mut Work, table: &TableRow, link: &LinkRow) -> Result<Touched, Error> {
    if link.trashed {
        return Err(no_field(&link.here_name));
    }
    if work.changing(link.a_field).await? {
        return Err(type_change_running());
    }
    if let Some(named_in) = rules::names(work, link.a_field).await? {
        return Err(rules::used_in_rule(&named_in));
    }
    if let Some(named) = links::names(work, link.a_field).await? {
        return Err(links::used_in_link(&named));
    }
    for side in [link.a_field, link.b_field] {
        if let Some(automation) = automations::naming_field(work, side).await? {
            return Err(automations::field_used(&automation));
        }
    }
    // A rollup is made from the list of links of either side.
    for side in [link.a_field, link.b_field] {
        if let Some(rollup) = rollup_naming(work, side).await? {
            return Err(used_in_formula(&rollup));
        }
    }
    let before = work.snapshot(table.id).await?;
    let schema = work.schema.clone();
    match (&link.a_column, &link.junction) {
        (Some(column), _) => {
            let holder = &link.a_table;
            let physical = holder.physical_name.clone();
            work.drop_view(&holder.internal_name).await?;
            // The write policies look at the column that is about to go out of use.
            for policy in ["nx_create", "nx_edit"] {
                work.run(
                    Class::Destructive,
                    format!("DROP POLICY IF EXISTS {policy} ON {schema}.{physical}"),
                )
                .await?;
            }
            work.cancel_followups(&[
                column.clone(),
                format!("{column}_nn"),
                format!("{column}_uq"),
                format!("{column}_ix"),
                format!("{column}_fk"),
            ])
            .await?;
            work.run(
                Class::Destructive,
                format!("ALTER TABLE {schema}.{physical} DROP CONSTRAINT IF EXISTS {column}_fk"),
            )
            .await?;
            for sql in retire_column(&schema, &physical, column) {
                work.run(Class::Destructive, sql).await?;
            }
            sqlx::query(
                "UPDATE meta.field SET state = 'trash', physical_column = '_trash_' || physical_column, trashed_at = now(), \
                        required = false, unique_values = false, indexed = false WHERE id = $1",
            )
            .bind(link.a_field)
            .execute(&mut *work.tx)
            .await
            .map_err(internal)?;
            work.create_view(holder).await?;
            rules::refresh(work, &[holder.id]).await?;
        }
        (None, Some(junction)) => {
            work.run(
                Class::Destructive,
                format!("REVOKE ALL ON {schema}.{junction} FROM no50kyear_app"),
            )
            .await?;
            sqlx::query("UPDATE meta.field SET state = 'trash', trashed_at = now() WHERE id = $1")
                .bind(link.a_field)
                .execute(&mut *work.tx)
                .await
                .map_err(internal)?;
        }
        (None, None) => {}
    }
    sqlx::query("UPDATE meta.field SET state = 'trash', trashed_at = now() WHERE id = $1")
        .bind(link.b_field)
        .execute(&mut *work.tx)
        .await
        .map_err(internal)?;
    Ok(Touched {
        table_id: Some(table.id),
        before,
        table: Some(table.internal_name.clone()),
        field: Some(link.here_name.clone()),
    })
}

/// Brings both fields of a relation back. Links to records that were
/// deleted meanwhile are emptied before the foreign key is checked again.
async fn restore_link(work: &mut Work, table: &TableRow, link: &LinkRow) -> Result<Touched, Error> {
    if !link.trashed {
        return Err(no_field(&link.here_name));
    }
    if link.a_table.trashed || link.b_table.trashed {
        return Err(Error::new(ErrorKind::Conflict, "field.link_table_trashed"));
    }
    let before = work.snapshot(table.id).await?;
    let schema = work.schema.clone();
    match (&link.a_column, &link.junction) {
        (Some(trashed), _) => {
            let holder = &link.a_table;
            let physical = holder.physical_name.clone();
            let column = bare(trashed).to_string();
            let on_delete: String =
                sqlx::query_scalar("SELECT on_delete FROM meta.relation WHERE id = $1")
                    .bind(link.relation)
                    .fetch_one(&mut *work.tx)
                    .await
                    .map_err(internal)?;
            let on_delete = OnDelete::parse(&on_delete).unwrap_or(OnDelete::Restrict);
            work.drop_view(&holder.internal_name).await?;
            work.run(
                Class::Instant,
                format!("ALTER TABLE {schema}.{physical} RENAME COLUMN {trashed} TO {column}"),
            )
            .await?;
            work.run(Class::Instant, column_grant(&schema, &physical, &column))
                .await?;
            work.run(
                Class::Instant,
                foreign_key(
                    &schema,
                    &physical,
                    &column,
                    &link.b_table.physical_name,
                    on_delete,
                ),
            )
            .await?;
            // A change of those records like any other: a new revision, an entry in the history.
            work.later(
                "backfill",
                Class::Rewrite,
                format!(
                    "UPDATE {schema}.{physical} SET {column} = NULL, rev = rev + 1, updated_at = now() \
                     WHERE id >= $1 AND id < $2 AND {column} IS NOT NULL \
                       AND NOT EXISTS (SELECT FROM {schema}.{} x WHERE x.id = {column})",
                    link.b_table.physical_name
                ),
            );
            validate_later(work, &physical, &column);
            index_later(work, &physical, &column, FieldType::LinkOne);
            sqlx::query(
                "UPDATE meta.field SET state = 'active', physical_column = $2, trashed_at = NULL, indexed = true WHERE id = $1",
            )
            .bind(link.a_field)
            .bind(&column)
            .execute(&mut *work.tx)
            .await
            .map_err(internal)?;
            work.create_view(holder).await?;
            rules::refresh(work, &[holder.id]).await?;
        }
        (None, Some(junction)) => {
            work.run(
                Class::Instant,
                format!("GRANT SELECT, INSERT, DELETE ON {schema}.{junction} TO no50kyear_app"),
            )
            .await?;
            sqlx::query("UPDATE meta.field SET state = 'active', trashed_at = NULL WHERE id = $1")
                .bind(link.a_field)
                .execute(&mut *work.tx)
                .await
                .map_err(internal)?;
        }
        (None, None) => {}
    }
    sqlx::query("UPDATE meta.field SET state = 'active', trashed_at = NULL WHERE id = $1")
        .bind(link.b_field)
        .execute(&mut *work.tx)
        .await
        .map_err(internal)?;
    if link.junction.is_some() {
        rules::refresh(work, &[link.a_table.id]).await?;
    }
    Ok(Touched {
        table_id: Some(table.id),
        before,
        table: Some(table.internal_name.clone()),
        field: Some(link.here_name.clone()),
    })
}

/// Drops a trashed relation: the column or the junction table, both
/// fields. Cannot be undone.
async fn purge_link(work: &mut Work, table: &TableRow, link: &LinkRow) -> Result<Touched, Error> {
    if !link.trashed {
        return Err(Error::new(ErrorKind::Conflict, "field.not_trashed"));
    }
    let before = work.snapshot(table.id).await?;
    let schema = work.schema.clone();
    match (&link.a_column, &link.junction) {
        (Some(column), _) => {
            work.run(
                Class::Destructive,
                format!(
                    "ALTER TABLE {schema}.{} DROP COLUMN {column}",
                    link.a_table.physical_name
                ),
            )
            .await?;
        }
        (None, Some(junction)) => {
            work.run(
                Class::Destructive,
                format!("DROP TABLE {schema}.{junction}"),
            )
            .await?;
        }
        (None, None) => {}
    }
    sqlx::query(
        "DELETE FROM meta.translation WHERE workspace_id = $1 AND object_kind = 'field' AND object_id IN ($2, $3)",
    )
    .bind(work.workspace)
    .bind(link.a_field)
    .bind(link.b_field)
    .execute(&mut *work.tx)
    .await
    .map_err(internal)?;
    // Its two fields go with it.
    sqlx::query("DELETE FROM meta.relation WHERE id = $1")
        .bind(link.relation)
        .execute(&mut *work.tx)
        .await
        .map_err(internal)?;
    Ok(Touched {
        table_id: Some(table.id),
        before,
        table: Some(table.internal_name.clone()),
        field: None,
    })
}

/// The word a contract follow-up starts with; the rest names the table and
/// the new column: `CONTRACT ws_4.t_17 f_203`.
const CONTRACT: &str = "CONTRACT";

/// The first step of a change of type on a table with records: the new
/// column beside the old one, a trigger that keeps it in step with every
/// write, a catalog row for it in the state `pending`, and as follow-ups
/// the backfill of the rows there are, the contract, and what the new
/// column needs after that (required, unique, index, search).
///
/// Name and internal name of the field change at once; type, default and
/// the other settings with the contract.
async fn expand(
    work: &mut Work,
    table: &TableRow,
    old: &FieldRow,
    input: &FieldInput,
    name: &str,
    internal_name: &str,
) -> Result<(), Error> {
    let schema = work.schema.clone();
    let physical = table.physical_name.clone();
    let from = old.column.clone();
    let column = next_physical(work, "f").await?;
    sqlx::query("UPDATE meta.field SET name = $2, internal_name = $3 WHERE id = $1")
        .bind(old.id)
        .bind(name)
        .bind(internal_name)
        .execute(&mut *work.tx)
        .await
        .map_err(internal)?;
    let pending: i64 = sqlx::query_scalar(
        "INSERT INTO meta.field (workspace_id, tbl_id, name, internal_name, physical_column, type, position, state, \
                                 required, unique_values, indexed, searchable, default_value, replaces_field_id) \
         VALUES ($1, $2, $3, $4, $5, $6, (SELECT position FROM meta.field WHERE id = $12), 'pending', \
                 $7, $8, $9, $10, $11, $12) RETURNING id",
    )
    .bind(work.workspace)
    .bind(table.id)
    .bind(name)
    .bind(internal_name)
    .bind(&column)
    .bind(input.ty.as_str())
    .bind(input.required)
    .bind(input.unique)
    .bind(input.indexed)
    .bind(input.searchable)
    .bind(input.default.as_ref().filter(|v| !v.is_null()))
    .bind(old.id)
    .fetch_one(&mut *work.tx)
    .await
    .map_err(internal)?;

    // Options. Between a choice and a multiple choice they stay what they
    // are, with the field. Text that becomes a choice gets the options that
    // are given, or one for each value there is.
    let between_choices = old.ty.has_options() && input.ty.has_options();
    if between_choices {
        if let Some(options) = &input.options {
            write_options(work, table, old.id, &from, old.ty, options).await?;
        }
        check_default_options(work, old.id, input.default.as_ref()).await?;
    } else if input.ty.has_options() {
        match input.options.as_deref().filter(|o| !o.is_empty()) {
            Some(options) => {
                write_options(work, table, pending, &column, input.ty, options).await?
            }
            None => options_from_values(work, table, pending, &from).await?,
        }
        check_default_options(work, pending, input.default.as_ref()).await?;
    }

    let convert = |src: &str| conversion(old.ty, input.ty, src, pending).unwrap_or_default();
    // What the new type has no form for.
    let lost: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM {schema}.{physical} WHERE {from} IS NOT NULL AND ({}) IS NULL",
        convert(&from)
    )))
    .fetch_one(&mut *work.tx)
    .await
    .map_err(internal)?;
    if lost > 0 && input.required {
        return Err(one(FieldError::new(
            "required",
            "field.type_change_empties_required",
        )
        .param("count", lost)));
    }
    work.unconvertible = lost;

    work.run(
        Class::Instant,
        format!("ALTER TABLE {schema}.{physical} ADD COLUMN {column} {}", {
            column_type(input.ty).unwrap_or("text")
        }),
    )
    .await?;
    constrain(work, &physical, &column, input.ty).await?;
    let function = format!("{schema}.{}_sync_{column}", bare(&physical));
    work.run(
        Class::Instant,
        format!(
            "CREATE FUNCTION {function}() RETURNS trigger LANGUAGE plpgsql AS $nx$ \
             BEGIN NEW.{column} := {}; RETURN NEW; END $nx$",
            convert(&format!("NEW.{from}"))
        ),
    )
    .await?;
    work.run(
        Class::Instant,
        format!(
            "CREATE TRIGGER nx_sync_{column} BEFORE INSERT OR UPDATE OF {from} ON {schema}.{physical} \
             FOR EACH ROW EXECUTE FUNCTION {function}()"
        ),
    )
    .await?;
    work.history_trigger(table).await?;

    // The rows there are: touched in the new column only, so no revision
    // changes and nothing is written to the history. Values that are lost
    // make the change one to confirm.
    let value = convert(&from);
    work.later(
        "backfill",
        if lost > 0 {
            Class::Destructive
        } else {
            Class::Rewrite
        },
        format!(
            "UPDATE {schema}.{physical} SET {column} = {value} \
             WHERE id >= $1 AND id < $2 AND {from} IS NOT NULL AND {column} IS DISTINCT FROM {value}"
        ),
    );
    work.later(
        "contract",
        Class::Instant,
        format!("{CONTRACT} {schema}.{physical} {column}"),
    );
    // After the contract the new column is the field's.
    if input.required {
        require_later(work, &physical, &column);
    }
    if input.unique {
        unique_later(work, &physical, &column);
    }
    if input.indexed {
        index_later(work, &physical, &column, input.ty);
    }
    if input.searchable || old.searchable {
        let mut columns = work.columns(table.id).await?;
        for c in &mut columns {
            if c.name == from {
                c.name = column.clone();
                c.searchable = input.searchable;
            }
        }
        let sql = search_backfill(&schema, &physical, &columns);
        work.later("backfill", Class::Rewrite, sql);
    }
    Ok(())
}

/// One option for each value a text column holds, in the order of the
/// alphabet. Values that cannot be labels (too long, with the sign that
/// separates options) get none and will be empty.
async fn options_from_values(
    work: &mut Work,
    table: &TableRow,
    field: i64,
    column: &str,
) -> Result<(), Error> {
    lock_shared(&mut work.tx, false).await?;
    // Values that differ only in their capitals are one option, written the
    // way most records write it.
    let source = format!(
        "SELECT mode() WITHIN GROUP (ORDER BY btrim({column}) COLLATE \"C\") AS label FROM {}.{} \
         WHERE btrim({column}) <> '' AND char_length(btrim({column})) <= {OPTION_LABEL_MAX} \
           AND btrim({column}) !~ '[;[:cntrl:]]' AND left(btrim({column}), 1) <> '#' \
         GROUP BY lower(btrim({column}))",
        work.schema, table.physical_name
    );
    let labels: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM ({source}) v"
    )))
    .fetch_one(&mut *work.tx)
    .await
    .map_err(internal)?;
    if labels as usize > OPTIONS_MAX {
        return Err(one(FieldError::new(
            "type",
            "field.too_many_values_for_options",
        )
        .param("count", labels)
        .param("max", OPTIONS_MAX)));
    }
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO meta.choice_option (workspace_id, field_id, label, position) \
         SELECT $1, $2, v.label, row_number() OVER (ORDER BY lower(v.label), v.label) FROM ({source}) v"
    )))
    .bind(work.workspace)
    .bind(field)
    .execute(&mut *work.tx)
    .await
    .map_err(internal)?;
    Ok(())
}

/// The last step of a change of type, run as a follow-up after the
/// backfill: the field takes the new column with its type and settings,
/// the old column goes to the trash as a field of its own (so the old
/// values can be looked at, restored or purged), the trigger that kept the
/// two in step goes. `statement` is the follow-up's: `CONTRACT <table> <column>`.
///
/// Safe to run twice: a second run finds nothing pending and does nothing.
pub(crate) async fn contract(db: &Db, workspace: i64, statement: &str) -> Result<(), Error> {
    let column = statement.split_whitespace().nth(2).unwrap_or_default();
    if !statement.starts_with(CONTRACT) || !is_physical_column(column) {
        return Err(Error::internal(std::io::Error::other(format!(
            "not a contract follow-up: {statement:?}"
        ))));
    }
    let Some(mut work) = Work::system(db, workspace).await? else {
        return Ok(());
    };
    let row = sqlx::query(
        "SELECT n.id, n.tbl_id, n.type, n.required, n.unique_values, n.indexed, n.searchable, n.default_value, \
                o.id AS old_id, o.physical_column AS old_column, o.type AS old_type, o.internal_name::text AS old_name, \
                o.searchable AS old_searchable, t.internal_name::text AS table_name \
         FROM meta.field n JOIN meta.field o ON o.id = n.replaces_field_id JOIN meta.tbl t ON t.id = n.tbl_id \
         WHERE n.workspace_id = $1 AND n.physical_column = $2 AND n.state = 'pending'",
    )
    .bind(workspace)
    .bind(column)
    .fetch_optional(&mut *work.tx)
    .await
    .map_err(internal)?;
    let Some(row) = row else {
        // Done already, or the table is gone.
        return Ok(());
    };
    let (pending, old_id): (i64, i64) = (row.get("id"), row.get("old_id"));
    let old_column: String = row.get("old_column");
    let old_name: String = row.get("old_name");
    let (new_type, old_type): (String, String) = (row.get("type"), row.get("old_type"));
    let (Some(new_ty), Some(old_ty), true) = (
        FieldType::parse(&new_type),
        FieldType::parse(&old_type),
        is_physical_column(&old_column) && !old_column.starts_with("_trash_"),
    ) else {
        return Err(Error::internal(std::io::Error::other(format!(
            "pending field {pending}: {old_type:?} {old_column:?} to {new_type:?}"
        ))));
    };
    let table = work
        .active_table(&row.get::<String, _>("table_name"))
        .await?;
    let schema = work.schema.clone();
    let physical = table.physical_name.clone();
    let on = format!("ALTER TABLE {schema}.{physical}");
    let default: Option<Value> = row.get("default_value");
    let required: bool = row.get("required");

    work.drop_view(&table.internal_name).await?;
    work.run(
        Class::Instant,
        format!("DROP TRIGGER IF EXISTS nx_sync_{column} ON {schema}.{physical}"),
    )
    .await?;
    work.run(
        Class::Instant,
        format!(
            "DROP FUNCTION IF EXISTS {schema}.{}_sync_{column}()",
            bare(&physical)
        ),
    )
    .await?;
    // Index builds and validations of the old column that have not run are of no use now.
    work.cancel_followups(&[
        old_column.clone(),
        format!("{old_column}_nn"),
        format!("{old_column}_uq"),
        format!("{old_column}_ix"),
        format!("{old_column}_ck"),
        format!("{old_column}_ref"),
    ])
    .await?;
    for sql in retire_column(&schema, &physical, &old_column) {
        work.run(Class::Instant, sql).await?;
    }
    if let Some(literal) = default.as_ref().and_then(|d| default_literal(new_ty, d)) {
        work.run(
            Class::Instant,
            format!("{on} ALTER COLUMN {column} SET DEFAULT {literal}"),
        )
        .await?;
    }
    work.run(Class::Instant, column_grant(&schema, &physical, column))
        .await?;
    if required {
        // New writes must have a value at once; the rows there are are checked by the follow-ups.
        work.run(
            Class::Instant,
            format!(
                "{on} ADD CONSTRAINT {column}_nn CHECK ({}) NOT VALID",
                has_value(column, new_ty)
            ),
        )
        .await?;
    }

    // The catalog: the field takes the new column, the pending row becomes
    // the old column in the trash. Three steps, because a column has one row.
    sqlx::query(
        "UPDATE meta.field SET physical_column = '_trash_' || physical_column WHERE id = $1",
    )
    .bind(pending)
    .execute(&mut *work.tx)
    .await
    .map_err(internal)?;
    sqlx::query(
        "UPDATE meta.field SET physical_column = $2, type = $3, required = $4, unique_values = $5, indexed = $6, \
                searchable = $7, default_value = $8 WHERE id = $1",
    )
    .bind(old_id)
    .bind(column)
    .bind(new_ty.as_str())
    .bind(required)
    .bind(row.get::<bool, _>("unique_values"))
    .bind(row.get::<bool, _>("indexed"))
    .bind(row.get::<bool, _>("searchable"))
    .bind(&default)
    .execute(&mut *work.tx)
    .await
    .map_err(internal)?;
    let kept_as = free_name(
        &mut work.tx,
        FIELD_NAME_EXISTS,
        table.id,
        None,
        &format!("{old_name}_old"),
        "field",
    )
    .await?;
    sqlx::query(
        "UPDATE meta.field SET physical_column = $2, type = $3, state = 'trash', replaces_field_id = NULL, \
                trashed_at = now(), internal_name = $4, required = false, unique_values = false, indexed = false, \
                searchable = false, default_value = NULL WHERE id = $1",
    )
    .bind(pending)
    .bind(format!("_trash_{old_column}"))
    .bind(old_ty.as_str())
    .bind(&kept_as)
    .execute(&mut *work.tx)
    .await
    .map_err(internal)?;
    // Options go with the values that name them. Between a choice and a
    // multiple choice the values are the same options; they stay with the field.
    if !(old_ty.has_options() && new_ty.has_options()) {
        lock_shared(&mut work.tx, false).await?;
        sqlx::query(
            "UPDATE meta.choice_option SET field_id = CASE field_id WHEN $1 THEN $2 ELSE $1 END \
             WHERE field_id IN ($1, $2)",
        )
        .bind(old_id)
        .bind(pending)
        .execute(&mut *work.tx)
        .await
        .map_err(internal)?;
    }

    let columns = work.columns(table.id).await?;
    work.run(
        Class::Instant,
        search_function(&schema, bare(&physical), &columns),
    )
    .await?;
    work.history_trigger(&table).await?;
    work.create_view(&table).await?;
    // A policy holds on to the column it was made with.
    rules::refresh_all(&mut work).await?;
    announce_change(&mut work.tx, workspace)
        .await
        .map_err(internal)?;
    work.tx.commit().await.map_err(internal)?;
    Ok(())
}

async fn trash_field(work: &mut Work, table: &str, field: &str) -> Result<Touched, Error> {
    let table = work.active_table(table).await?;
    if let Some(link) = work.link(table.id, field).await? {
        return trash_link(work, &table, &link).await;
    }
    let old = work.field(table.id, field).await?;
    if old.trashed {
        return Err(no_field(field));
    }
    // The trigger of a running type change reads this column (ADR 1 §6).
    if work.changing(old.id).await? {
        return Err(type_change_running());
    }
    // A rule or a public link that names the field would be left without it.
    if let Some(named_in) = rules::names(work, old.id).await? {
        return Err(rules::used_in_rule(&named_in));
    }
    if let Some(link) = links::names(work, old.id).await? {
        return Err(links::used_in_link(&link));
    }
    if let Some(automation) = automations::naming_field(work, old.id).await? {
        return Err(automations::field_used(&automation));
    }
    if syncs::names_field(work, old.id).await? {
        return Err(syncs::field_used());
    }
    if let Some(appointment) = overlap_scope_of(work, table.id, &old.internal_name).await? {
        return Err(overlap_scope_kept(&appointment));
    }
    if let Some(calculated) = formula_naming(work, table.id, old.id).await? {
        return Err(used_in_formula(&calculated));
    }
    if let Some(rollup) = rollup_naming(work, old.id).await? {
        return Err(used_in_formula(&rollup));
    }
    let before = work.snapshot(table.id).await?;
    let schema = work.schema.clone();
    let physical = table.physical_name.clone();
    let column = old.column.clone();
    work.drop_view(&table.internal_name).await?;
    work.cancel_followups(&[
        column.clone(),
        format!("{column}_nn"),
        format!("{column}_uq"),
        format!("{column}_ix"),
        format!("{column}_ck"),
        format!("{column}_ref"),
        format!("{column}_ex"),
    ])
    .await?;
    // The column stays with its values; everything that would get in the way
    // of rows written without it goes.
    for sql in retire_column(&schema, &physical, &column) {
        work.run(Class::Destructive, sql).await?;
    }
    sqlx::query(
        "UPDATE meta.field SET state = 'trash', physical_column = '_trash_' || physical_column, trashed_at = now(), \
                required = false, unique_values = false, indexed = false, searchable = false, default_value = NULL \
         WHERE id = $1",
    )
    .bind(old.id)
    .execute(&mut *work.tx)
    .await
    .map_err(internal)?;
    // A table cannot name a field that is gone as the one that stands for its records.
    sqlx::query(
        "UPDATE meta.tbl SET display_field_id = NULL WHERE id = $1 AND display_field_id = $2",
    )
    .bind(table.id)
    .bind(old.id)
    .execute(&mut *work.tx)
    .await
    .map_err(internal)?;
    if old.searchable {
        work.search_changed(&table, true).await?;
    }
    work.create_view(&table).await?;
    Ok(Touched {
        table_id: Some(table.id),
        before,
        table: Some(table.internal_name),
        field: Some(old.internal_name),
    })
}

async fn restore_field(work: &mut Work, table: &str, field: &str) -> Result<Touched, Error> {
    let table = work.active_table(table).await?;
    if let Some(link) = work.link(table.id, field).await? {
        return restore_link(work, &table, &link).await;
    }
    let old = work.field(table.id, field).await?;
    if !old.trashed {
        return Err(no_field(field));
    }
    files_refused(work, table.id, old.ty).await?;
    let before = work.snapshot(table.id).await?;
    let schema = work.schema.clone();
    let physical = table.physical_name.clone();
    let column = bare(&old.column).to_string();
    work.drop_view(&table.internal_name).await?;
    work.run(
        Class::Instant,
        format!(
            "ALTER TABLE {schema}.{physical} RENAME COLUMN {} TO {column}",
            old.column
        ),
    )
    .await?;
    work.run(Class::Instant, column_grant(&schema, &physical, &column))
        .await?;
    // While it was out of use nothing held it to its type: an option it
    // names may be gone by now. Such a value is emptied, and then the
    // column is held to its type again.
    if old.ty == FieldType::Choice {
        work.run(
            Class::Scan,
            format!(
                "UPDATE {schema}.{physical} SET {column} = NULL WHERE {column} IS NOT NULL \
                 AND NOT EXISTS (SELECT FROM meta.choice_option o WHERE o.id = {column})"
            ),
        )
        .await?;
    }
    constrain(work, &physical, &column, old.ty).await?;
    // It comes back as a plain field; required, unique and the like are set again by hand.
    sqlx::query("UPDATE meta.field SET state = 'active', physical_column = $2, trashed_at = NULL WHERE id = $1")
        .bind(old.id)
        .bind(&column)
        .execute(&mut *work.tx)
        .await
        .map_err(internal)?;
    work.create_view(&table).await?;
    Ok(Touched {
        table_id: Some(table.id),
        before,
        table: Some(table.internal_name),
        field: Some(old.internal_name),
    })
}

async fn purge_field(work: &mut Work, table: &str, field: &str) -> Result<Touched, Error> {
    let table = work.active_table(table).await?;
    if let Some(link) = work.link(table.id, field).await? {
        return purge_link(work, &table, &link).await;
    }
    let old = work.field(table.id, field).await?;
    if !old.trashed {
        return Err(Error::new(ErrorKind::Conflict, "field.not_trashed"));
    }
    let before = work.snapshot(table.id).await?;
    let sql = format!(
        "ALTER TABLE {}.{} DROP COLUMN {}",
        work.schema, table.physical_name, old.column
    );
    work.run(Class::Destructive, sql).await?;
    delete_options(work, &[old.id]).await?;
    sqlx::query("DELETE FROM meta.translation WHERE workspace_id = $1 AND object_kind = 'field' AND object_id = $2")
        .bind(work.workspace)
        .bind(old.id)
        .execute(&mut *work.tx)
        .await
        .map_err(internal)?;
    sqlx::query("DELETE FROM meta.field WHERE id = $1")
        .bind(old.id)
        .execute(&mut *work.tx)
        .await
        .map_err(internal)?;
    Ok(Touched {
        table_id: Some(table.id),
        before,
        table: Some(table.internal_name),
        field: None,
    })
}

async fn perform(work: &mut Work, change: &Change) -> Result<Touched, Error> {
    match change {
        Change::CreateTable { app, table } => {
            let made = create_table(work, app, table).await?;
            if let (Some(name), Some(internal)) = (&table.attachments, &made.table) {
                // In the same change: the table is not there without it.
                add_field(work, internal, &FieldInput::new(name, FieldType::Files)).await?;
            }
            Ok(made)
        }
        Change::UpdateTable { table, input } => update_table(work, table, input).await,
        Change::TrashTable { table } => trash_table(work, table).await,
        Change::RestoreTable { table } => restore_table(work, table).await,
        Change::PurgeTable { table } => purge_table(work, table).await,
        Change::AddField { table, field } => add_field(work, table, field).await,
        Change::UpdateField {
            table,
            field,
            input,
        } => update_field(work, table, field, input).await,
        Change::TrashField { table, field } => trash_field(work, table, field).await,
        Change::RestoreField { table, field } => restore_field(work, table, field).await,
        Change::PurgeField { table, field } => purge_field(work, table, field).await,
        Change::SetRules { table, rules } => rules::set_rules(work, table, rules).await,
    }
}

/// Whether the read rule of a table makes PostgreSQL read all of it: its
/// condition has no index it could use (ADR 2 §5). Asked of the planner,
/// for tables large enough that it matters; small ones are always read
/// whole and say nothing. For workspace administrators.
pub async fn read_rule_scans(
    db: &Db,
    who: &Principal,
    workspace: i64,
    table: &str,
) -> Result<bool, Error> {
    /// Below this the planner reads the table whatever the condition.
    const ROWS_THAT_MATTER: i64 = 10_000;
    let mut work = Work::start(db, who, workspace).await?;
    let found = work.active_table(table).await?;
    let catalog = rules::catalog(&mut work).await?;
    let Some(read) = catalog
        .table_by_id(found.id)
        .and_then(|t| rules::read_condition(&catalog, t))
    else {
        return Ok(false);
    };
    let rows: Option<i64> = sqlx::query_scalar(
        "SELECT c.reltuples::bigint FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = $1 AND c.relname = $2",
    )
    .bind(&work.schema)
    .bind(&found.physical_name)
    .fetch_optional(&mut *work.tx)
    .await
    .map_err(internal)?;
    if rows.unwrap_or(0) < ROWS_THAT_MATTER {
        return Ok(false);
    }
    let plan: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "EXPLAIN (FORMAT JSON) SELECT 1 FROM {}.{} WHERE {read}",
        work.schema, found.physical_name
    )))
    .fetch_one(&mut *work.tx)
    .await
    .map(|plan: Value| plan.to_string())
    .map_err(internal)?;
    work.tx.rollback().await.map_err(internal)?;
    Ok(plan.contains("\"Seq Scan\""))
}

/// What a change would do, without doing it: the same transaction as
/// [`apply`], rolled back. For workspace administrators.
pub async fn plan(
    db: &Db,
    who: &Principal,
    workspace: i64,
    change: &Change,
) -> Result<Plan, Error> {
    let mut work = Work::start(db, who, workspace).await?;
    perform(&mut work, change).await?;
    let plan = Plan {
        class: work.class(),
        statements: work.statements.clone(),
        unconvertible: work.unconvertible,
    };
    work.tx.rollback().await.map_err(internal)?;
    Ok(plan)
}

/// Applies a change: catalog rows and statements in one transaction, the
/// entry in the structure log, the follow-ups and the job that runs them,
/// and the announcement that drops cached catalogs. A destructive change
/// needs `confirmed`; without it the answer is `structure.confirmation_needed`
/// and nothing has happened. For workspace administrators.
pub async fn apply(
    db: &Db,
    who: &Principal,
    workspace: i64,
    change: &Change,
    confirmed: bool,
) -> Result<Applied, Error> {
    let mut work = Work::start(db, who, workspace).await?;
    let applied = record(&mut work, change, confirmed).await?;
    work.tx.commit().await.map_err(internal)?;
    Ok(applied)
}

/// Several changes of one workspace in one transaction: all of them
/// happen, or — if the batch is dropped before [`Batch::commit`] — none.
/// For work that rebuilds a workspace (a restore). Nothing of it is seen
/// by anyone, and no follow-up of it runs, before the commit.
pub struct Batch {
    work: Work,
}

impl std::fmt::Debug for Batch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Batch({})", self.work.workspace)
    }
}

impl Batch {
    /// Locks the workspace like any change; workspace administrators only.
    pub async fn start(db: &Db, who: &Principal, workspace: i64) -> Result<Batch, Error> {
        Ok(Batch {
            work: Work::start(db, who, workspace).await?,
        })
    }

    /// Applies a change, destructive or not, without committing it.
    pub async fn apply(&mut self, change: &Change) -> Result<Applied, Error> {
        self.work.statements.clear();
        self.work.followups.clear();
        self.work.unconvertible = 0;
        record(&mut self.work, change, true).await
    }

    /// The transaction, for what the engine has no change for. Bound to
    /// the caller's session; it is the owner's connection.
    pub fn conn(&mut self) -> &mut sqlx::PgConnection {
        &mut self.work.tx
    }

    pub(crate) fn parts(&mut self) -> (&mut structure::Tx, &Actor) {
        (&mut self.work.tx, &self.work.actor)
    }

    pub fn workspace(&self) -> i64 {
        self.work.workspace
    }

    /// Settles in the transaction the follow-ups of the tables it made,
    /// then commits.
    pub async fn commit(mut self) -> Result<(), Error> {
        settle_new_tables(&mut self.work).await?;
        self.work.tx.commit().await.map_err(internal)
    }
}

/// The table a follow-up statement works on: `CREATE … INDEX … ON t`,
/// `ALTER TABLE t …`, `UPDATE t SET …`.
fn followup_table(sql: &str) -> Option<&str> {
    let words: Vec<&str> = sql.split_whitespace().collect();
    match words.first().copied()? {
        "CREATE" => words
            .iter()
            .position(|w| *w == "ON")
            .and_then(|at| words.get(at + 1).copied()),
        "ALTER" if words.get(1) == Some(&"TABLE") => words.get(2).copied(),
        "UPDATE" => words.get(1).copied(),
        _ => None,
    }
}

/// The follow-ups of tables a batch made (a restore, a bundle, a template)
/// run in its transaction before the commit, as they would after it, in
/// order — but without waiting: nobody else sees those tables yet, so an
/// index is built at once instead of concurrently, and nothing waits behind
/// other transactions of the instance (PROGRESS Q158 b). One that fails is
/// undone and left to the job, like a follow-up of any change, with the
/// rest of its change after it.
async fn settle_new_tables(work: &mut Work) -> Result<(), Error> {
    if work.created.is_empty() || work.migrations.is_empty() {
        return Ok(());
    }
    let rows = sqlx::query(
        "SELECT id, migration_id, kind, statement FROM meta.structure_followup \
         WHERE migration_id = ANY ($1) AND state = 'pending' ORDER BY migration_id, position",
    )
    .bind(&work.migrations)
    .fetch_all(&mut *work.tx)
    .await
    .map_err(internal)?;
    let mut held_back: Option<i64> = None;
    for row in rows {
        let (id, migration): (i64, i64) = (row.get("id"), row.get("migration_id"));
        let (kind, statement): (String, String) = (row.get("kind"), row.get("statement"));
        if held_back == Some(migration) {
            continue;
        }
        let ours = followup_table(&statement).is_some_and(|t| work.created.contains(t));
        if !ours || kind == "contract" {
            held_back = Some(migration);
            continue;
        }
        let now = statement.replacen(" CONCURRENTLY ", " ", 1);
        sqlx::query("SAVEPOINT nx_settle")
            .execute(&mut *work.tx)
            .await
            .map_err(internal)?;
        let done = if kind == "backfill" {
            // `UPDATE … WHERE id >= $1 AND id < $2`, over all rows at once.
            sqlx::query(sqlx::AssertSqlSafe(now))
                .bind(i64::MIN)
                .bind(i64::MAX)
                .execute(&mut *work.tx)
                .await
        } else {
            sqlx::query(sqlx::AssertSqlSafe(now))
                .execute(&mut *work.tx)
                .await
        };
        let end = if done.is_ok() {
            sqlx::query(
                "UPDATE meta.structure_followup SET state = 'ready', attempts = attempts + 1, \
                        finished_at = now() WHERE id = $1",
            )
            .bind(id)
            .execute(&mut *work.tx)
            .await
            .map_err(internal)?;
            "RELEASE SAVEPOINT nx_settle"
        } else {
            held_back = Some(migration);
            "ROLLBACK TO SAVEPOINT nx_settle"
        };
        sqlx::query(end)
            .execute(&mut *work.tx)
            .await
            .map_err(internal)?;
    }
    Ok(())
}

/// Performs a change on the transaction of `work` and writes what belongs
/// to it — the structure log, the follow-ups and their job, the
/// announcement — without committing.
async fn record(work: &mut Work, change: &Change, confirmed: bool) -> Result<Applied, Error> {
    let workspace = work.workspace;
    let touched = perform(work, change).await?;
    let class = work.class();
    if class == Class::Destructive && !confirmed {
        return Err(Error::new(
            ErrorKind::Conflict,
            "structure.confirmation_needed",
        ));
    }
    let after = match touched.table_id {
        Some(id) => work.snapshot(id).await?,
        None => Value::Null,
    };
    let statements: Vec<Value> = work
        .statements
        .iter()
        .map(|s| json!({ "sql": s.sql, "class": s.class.as_str(), "later": s.later }))
        .collect();
    let migration_id: i64 = sqlx::query_scalar(
        "INSERT INTO meta.structure_migration (workspace_id, actor, class, statements, before, after) \
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
    )
    .bind(workspace)
    .bind(work.actor.user_id)
    .bind(class.as_str())
    .bind(Value::Array(statements))
    .bind(&touched.before)
    .bind(&after)
    .fetch_one(&mut *work.tx)
    .await
    .map_err(internal)?;
    work.migrations.push(migration_id);
    for (position, (kind, sql)) in work.followups.iter().enumerate() {
        sqlx::query(
            "INSERT INTO meta.structure_followup (workspace_id, migration_id, position, kind, statement) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(workspace)
        .bind(migration_id)
        .bind(position as i32)
        .bind(kind)
        .bind(sql)
        .execute(&mut *work.tx)
        .await
        .map_err(internal)?;
    }
    if !work.followups.is_empty() {
        no50kyear_jobs::enqueue(
            &mut work.tx,
            &NewJob::new(Some(workspace), FOLLOWUP_JOB, json!({})),
        )
        .await
        .map_err(internal)?;
    }
    announce_change(&mut work.tx, workspace)
        .await
        .map_err(internal)?;
    let plan = Plan {
        class,
        statements: work.statements.clone(),
        unconvertible: work.unconvertible,
    };
    Ok(Applied {
        plan,
        migration_id,
        table: touched.table,
        field: touched.field,
    })
}

/// An entry of the structure log.
#[derive(Debug, Clone)]
pub struct LogEntry {
    pub id: i64,
    pub applied_at: chrono::DateTime<chrono::Utc>,
    /// Display name of who applied it; None if that user is gone.
    pub actor: Option<String>,
    pub class: String,
    pub statements: Vec<Statement>,
}

fn entry_from(row: &sqlx::postgres::PgRow) -> LogEntry {
    let statements: Value = row.get("statements");
    let statements = statements
        .as_array()
        .map(|all| {
            all.iter()
                .map(|s| Statement {
                    sql: s["sql"].as_str().unwrap_or_default().to_string(),
                    class: match s["class"].as_str() {
                        Some("scan") => Class::Scan,
                        Some("rewrite") => Class::Rewrite,
                        Some("destructive") => Class::Destructive,
                        _ => Class::Instant,
                    },
                    later: s["later"].as_bool().unwrap_or(false),
                })
                .collect()
        })
        .unwrap_or_default();
    LogEntry {
        id: row.get("id"),
        applied_at: row.get("applied_at"),
        actor: row.get("actor_name"),
        class: row.get("class"),
        statements,
    }
}

const LOG_COLUMNS: &str = "m.id, m.applied_at, m.class, m.statements, \
    (SELECT w.display_name FROM meta.workspace_members(m.workspace_id) w WHERE w.user_id = m.actor) AS actor_name";

/// The last structure changes of a workspace, newest first. Read through
/// the request transaction: row-level security shows them to members only.
pub async fn log(
    conn: &mut sqlx::PgConnection,
    workspace: i64,
    limit: i64,
) -> Result<Vec<LogEntry>, Error> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {LOG_COLUMNS} FROM meta.structure_migration m WHERE m.workspace_id = $1 ORDER BY m.id DESC LIMIT $2"
    )))
    .bind(workspace)
    .bind(limit)
    .fetch_all(conn)
    .await
    .map_err(internal)?;
    Ok(rows.iter().map(entry_from).collect())
}

/// One structure change. `structure.change_not_found` if the workspace has none with this id.
pub async fn log_entry(
    conn: &mut sqlx::PgConnection,
    workspace: i64,
    id: i64,
) -> Result<LogEntry, Error> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {LOG_COLUMNS} FROM meta.structure_migration m WHERE m.workspace_id = $1 AND m.id = $2"
    )))
    .bind(workspace)
    .bind(id)
    .fetch_optional(conn)
    .await
    .map_err(internal)?
    .as_ref()
    .map(entry_from)
    .ok_or_else(|| Error::new(ErrorKind::NotFound, "structure.change_not_found"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_become_literals_of_their_type_or_are_refused() {
        let lit = |ty, v: Value| default_literal(ty, &v);
        assert_eq!(
            lit(FieldType::Text, json!("it's")).as_deref(),
            Some("'it''s'")
        );
        assert_eq!(
            lit(FieldType::Multiline, json!("a\\'; DROP TABLE x; --")).as_deref(),
            Some("'a\\''; DROP TABLE x; --'")
        );
        assert_eq!(lit(FieldType::Text, json!("nul\0")), None);
        assert_eq!(lit(FieldType::Text, json!(5)), None);
        assert_eq!(
            lit(FieldType::Number, json!("-12.50")).as_deref(),
            Some("-12.50")
        );
        for bad in [
            "",
            "1e3",
            "1,5",
            "1.",
            ".5",
            "--1",
            "1; DROP TABLE x",
            "NaN",
            " 1",
        ] {
            assert_eq!(lit(FieldType::Number, json!(bad)), None, "{bad}");
        }
        assert_eq!(lit(FieldType::Number, json!(12.5)), None);
        assert_eq!(lit(FieldType::Bool, json!(true)).as_deref(), Some("true"));
        assert_eq!(lit(FieldType::Bool, json!("true")), None);
        assert_eq!(
            lit(FieldType::Date, json!("2026-11-22")).as_deref(),
            Some("'2026-11-22'::date")
        );
        assert_eq!(lit(FieldType::Date, json!("22.11.2026")), None);
        assert_eq!(lit(FieldType::Date, json!("2026-02-30")), None);
        assert_eq!(
            lit(FieldType::Time, json!("14:30")).as_deref(),
            Some("'14:30:00'::time")
        );
        assert_eq!(lit(FieldType::Time, json!("25:00")), None);
        assert_eq!(
            lit(FieldType::Datetime, json!("2026-11-22T14:30:00+01:00")).as_deref(),
            Some("'2026-11-22T13:30:00Z'::timestamptz")
        );
        assert_eq!(lit(FieldType::Datetime, json!("2026-11-22 14:30")), None);
        assert_eq!(
            lit(FieldType::Duration, json!(5400)).as_deref(),
            Some("'5400 seconds'::interval")
        );
        assert_eq!(lit(FieldType::Duration, json!("1:30")), None);
        assert_eq!(lit(FieldType::Duration, json!(3_600_000_001_i64)), None);
        assert_eq!(
            lit(FieldType::Color, json!("#1a73e8")).as_deref(),
            Some("'#1a73e8'")
        );
        assert_eq!(lit(FieldType::Color, json!("#1A73E8'")), None);
        assert_eq!(
            lit(FieldType::Icon, json!("star")).as_deref(),
            Some("'star'")
        );
        assert_eq!(lit(FieldType::Icon, json!("star'; --")), None);
        assert_eq!(lit(FieldType::Choice, json!("x")), None);
        assert_eq!(lit(FieldType::Choice, json!(12)).as_deref(), Some("12"));
        assert_eq!(lit(FieldType::Choice, json!([12])), None);
        assert_eq!(lit(FieldType::Choice, json!(0)), None);
        assert_eq!(
            lit(FieldType::MultiChoice, json!([3, 12])).as_deref(),
            Some("'{3,12}'::integer[]")
        );
        assert_eq!(lit(FieldType::MultiChoice, json!([12, 3])), None);
        assert_eq!(lit(FieldType::MultiChoice, json!(["3"])), None);
        assert_eq!(lit(FieldType::MultiChoice, json!([])), None);
        assert_eq!(
            lit(FieldType::Email, json!("ada@example.org")).as_deref(),
            Some("'ada@example.org'")
        );
        assert_eq!(lit(FieldType::Email, json!("ada")), None);
        assert_eq!(lit(FieldType::Url, json!("javascript:alert(1)")), None);
        assert_eq!(lit(FieldType::User, json!("x")), None);
    }

    #[test]
    fn the_search_function_names_the_searchable_columns_only() {
        let column = |name: &str, searchable| Column {
            name: name.into(),
            internal_name: name.into(),
            searchable,
            ty: FieldType::Text,
        };
        let columns = [
            column("f_1", true),
            column("f_2", false),
            column("f_3", true),
        ];
        let sql = search_function("ws_7", "t_9", &columns);
        assert!(sql.contains("ws_7.t_9_search()"));
        assert!(sql.contains("NEW.search_text := concat_ws(' ', NEW.f_1::text, NEW.f_3::text);"));
        assert!(sql.contains("to_tsvector('simple', coalesce(NEW.search_text, ''))"));
        assert!(search_function("ws_7", "t_9", &[]).contains("NEW.search := NULL;"));
        let fill = search_backfill("ws_7", "t_9", &columns);
        assert!(fill.starts_with("UPDATE ws_7.t_9 SET search = to_tsvector('simple', concat_ws(' ', f_1::text, f_3::text)), search_text = concat_ws(' ', f_1::text, f_3::text)"));
        assert!(fill.contains("WHERE id >= $1 AND id < $2"));
    }

    #[test]
    fn classes_are_ordered_by_weight() {
        assert!(Class::Instant < Class::Scan && Class::Scan < Class::Rewrite);
        assert!(Class::Rewrite < Class::Destructive);
    }
}
