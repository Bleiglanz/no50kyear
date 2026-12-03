// SPDX-License-Identifier: MIT OR Apache-2.0

//! Import of records from a CSV, XLSX or JSON file.
//!
//! A file is read into rows of text ([`parse`]). A [`Plan`] says which
//! column goes into which field, how numbers and dates are written, and
//! what happens to a row: it becomes a new record, changes the record its
//! key names, or either. [`Records::import`] then does exactly what a
//! person typing the rows into the form would do — every record goes
//! through `create` and `update`, with their checks and the rules of the
//! table — and reports row by row. As a dry run it does all of that and
//! takes it back, so the report says what the database would say.

use std::collections::HashMap;
use std::io::Cursor;

use crate::{PageRequest, Record, Records, internal};
use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone};
use chrono_tz::Tz;
use no50kyear_core::catalog::{Action, Field, FieldState, FieldType};
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use no50kyear_core::i18n::Locale;
use no50kyear_core::value::{OptionName, Person, Reading, Value, refusal};
use sqlx::PgConnection;

/// Most rows an import writes within one request, all or nothing.
pub const ROWS_MAX: usize = 20_000;
/// Most rows a file may have: beyond [`ROWS_MAX`] it is imported by a job,
/// piece by piece ([`Records::import_each`]).
pub const ROWS_JOB_MAX: usize = 500_000;
pub const COLUMNS_MAX: usize = 200;

/// A file as rows of text: the names of its columns and its rows, each as
/// long as the header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

fn not_readable() -> Error {
    Error::new(ErrorKind::BadRequest, "import.not_readable")
}

fn too_large() -> Error {
    Error::new(ErrorKind::TooLarge, "import.too_large")
        .param("rows", ROWS_JOB_MAX)
        .param("columns", COLUMNS_MAX)
}

/// Reads a file by what it is: an XLSX workbook (its first sheet), a JSON
/// array of objects, or else CSV with commas, semicolons or tabs. The
/// first row names the columns.
pub fn parse(bytes: &[u8], file_name: &str) -> Result<Parsed, Error> {
    let name = file_name.to_lowercase();
    let table = if bytes.starts_with(b"PK") || name.ends_with(".xlsx") {
        xlsx(bytes)?
    } else if name.ends_with(".json") || bytes.trim_ascii_start().starts_with(b"[") {
        json(bytes)?
    } else {
        csv_rows(bytes)?
    };
    let mut rows = table.into_iter();
    let header: Vec<String> = rows
        .next()
        .ok_or_else(not_readable)?
        .into_iter()
        .map(|name| name.trim().to_string())
        .collect();
    // Names of columns are words; a file whose first row has control
    // characters is something else that happens to be bytes.
    if header.is_empty()
        || header.iter().all(String::is_empty)
        || header.iter().any(|name| name.chars().any(char::is_control))
    {
        return Err(not_readable());
    }
    if header.len() > COLUMNS_MAX {
        return Err(too_large());
    }
    let mut kept = Vec::new();
    for mut row in rows {
        // A row of nothing is the end of a sheet or a blank line, not a record.
        if row.iter().all(|cell| cell.trim().is_empty()) {
            continue;
        }
        row.resize(header.len(), String::new());
        if kept.len() == ROWS_JOB_MAX {
            return Err(too_large());
        }
        kept.push(row);
    }
    Ok(Parsed { header, rows: kept })
}

fn csv_rows(bytes: &[u8]) -> Result<Vec<Vec<String>>, Error> {
    let text = std::str::from_utf8(bytes).map_err(|_| not_readable())?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // The sign between the cells: the one the first line has most of.
    let first = text.lines().next().unwrap_or("");
    let delimiter = b",;\t"
        .iter()
        .copied()
        .max_by_key(|d| first.bytes().filter(|b| b == d).count())
        .unwrap_or(b',');
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delimiter)
        .from_reader(text.as_bytes());
    let mut rows = Vec::new();
    for record in reader.records() {
        let record = record.map_err(|_| not_readable())?;
        rows.push(
            record
                .iter()
                // What an export disarmed (`'=…`) is the text it was.
                .map(|cell| match cell.strip_prefix('\'') {
                    Some(rest) if rest.starts_with(['=', '+', '-', '@']) => rest.to_string(),
                    _ => cell.to_string(),
                })
                .collect(),
        );
        if rows.len() > ROWS_JOB_MAX + 1 {
            return Err(too_large());
        }
    }
    Ok(rows)
}

fn json(bytes: &[u8]) -> Result<Vec<Vec<String>>, Error> {
    let read: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| not_readable())?;
    let objects = read.as_array().ok_or_else(not_readable)?;
    if objects.len() > ROWS_JOB_MAX {
        return Err(too_large());
    }
    let mut header: Vec<String> = Vec::new();
    for object in objects {
        for key in object.as_object().ok_or_else(not_readable)?.keys() {
            if !header.contains(key) {
                header.push(key.clone());
            }
        }
    }
    let mut rows = vec![header.clone()];
    for object in objects {
        rows.push(
            header
                .iter()
                .map(|key| match object.get(key) {
                    None | Some(serde_json::Value::Null) => String::new(),
                    Some(serde_json::Value::String(s)) => s.clone(),
                    Some(other) => other.to_string(),
                })
                .collect(),
        );
    }
    Ok(rows)
}

fn xlsx(bytes: &[u8]) -> Result<Vec<Vec<String>>, Error> {
    use calamine::{Data, DataType, Reader, Xlsx};
    let mut workbook: Xlsx<_> =
        calamine::open_workbook_from_rs(Cursor::new(bytes)).map_err(|_| not_readable())?;
    let range = workbook
        .worksheet_range_at(0)
        .ok_or_else(not_readable)?
        .map_err(|_| not_readable())?;
    if range.height() > ROWS_JOB_MAX + 1 || range.width() > COLUMNS_MAX {
        return Err(too_large());
    }
    Ok(range
        .rows()
        .map(|row| {
            row.iter()
                .map(|cell| match cell {
                    Data::Empty | Data::Error(_) => String::new(),
                    Data::String(s) => s.clone(),
                    Data::Bool(b) => b.to_string(),
                    Data::Int(n) => n.to_string(),
                    // A whole number is written without ".0".
                    Data::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{f:.0}"),
                    Data::Float(f) => f.to_string(),
                    // Dates as ISO text; a date without a time as a date.
                    Data::DateTime(_) => match cell.as_datetime() {
                        Some(t) if t.time() == chrono::NaiveTime::MIN => {
                            t.date().format("%Y-%m-%d").to_string()
                        }
                        Some(t) => t.format("%Y-%m-%dT%H:%M:%S").to_string(),
                        None => String::new(),
                    },
                    Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
                })
                .collect()
        })
        .collect())
}

/// What happens to a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Every row is a new record.
    Append,
    /// Every row changes the record its key names; a row without one is refused.
    Update,
    /// A row changes the record its key names, or is a new record.
    Upsert,
}

impl Mode {
    pub fn parse(name: &str) -> Option<Mode> {
        match name {
            "append" => Some(Mode::Append),
            "update" => Some(Mode::Update),
            "upsert" => Some(Mode::Upsert),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Append => "append",
            Mode::Update => "update",
            Mode::Upsert => "upsert",
        }
    }
}

/// How an import is to be done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// For each column of the file: the internal name of the field it
    /// goes into, or None to leave it out. The key column may be mapped
    /// to `id`.
    pub mapping: Vec<Option<String>>,
    pub mode: Mode,
    /// What finds the record a row is about: `id`, or the internal name of
    /// a unique text or number field. Needed for update and upsert.
    pub key: Option<String>,
    /// The language numbers and dates are written in (`1.234,50` and
    /// `31.12.2026`, or `1,234.50` and `12/31/2026`). ISO dates are read
    /// whatever it is.
    pub style: Locale,
    /// Whether the automations of the table run for the rows (step6-goal
    /// Q7): only an administrator may import without them, and the
    /// caller writes that into the audit log
    /// ([`record_without_automations`]).
    pub automations: bool,
}

/// Why a row was not imported.
#[derive(Debug, Clone)]
pub struct Rejected {
    /// The number of the row in the file, the header being row 1.
    pub row: usize,
    pub error: Error,
}

/// What an import did, or would do.
#[derive(Debug, Clone, Default)]
pub struct Report {
    pub created: usize,
    pub changed: usize,
    /// Rows whose record has every value already.
    pub unchanged: usize,
    pub rejected: Vec<Rejected>,
    /// Whether the records were written. False for a dry run, and for a
    /// run that stopped because rows were rejected.
    pub applied: bool,
}

/// What is wrong with a plan; the code is written with `refusal("…")`
/// where the error is made.
fn plan_error(code: no50kyear_core::value::Refusal) -> Error {
    Error::not_valid(vec![FieldError::refused("plan", code)])
}

/// The fields of a row and what it is keyed by, as the plan resolves them.
struct Resolved<'a> {
    /// (column of the file, field).
    columns: Vec<(usize, &'a Field)>,
    /// The column that holds the key, and the field it names (None: `id`).
    key: Option<(usize, Option<&'a Field>)>,
}

/// The names behind ids, looked up once for an import.
struct Names {
    people: Vec<Person>,
    options: HashMap<i64, Vec<OptionName>>,
    /// (field id, text of the cell) → the linked record it names.
    links: HashMap<(i64, String), Option<i64>>,
}

impl<'a> Records<'a> {
    /// The fields an import can fill: those the caller may write, of a
    /// type that can be written as text. Files are not imported.
    pub fn importable(&self) -> Vec<&'a Field> {
        self.table
            .fields
            .iter()
            .filter(|f| f.state == FieldState::Active && f.physical_column.is_some())
            .filter(|f| !f.ty.holds_documents())
            .filter(|f| self.may_write(f))
            .collect()
    }

    /// The fields a row can be keyed by: unique text and number fields
    /// the caller may read.
    pub fn import_keys(&self) -> Vec<&'a Field> {
        self.readable()
            .into_iter()
            .filter(|f| f.unique_values && (f.ty.is_text() || f.ty == FieldType::Number))
            .collect()
    }

    fn resolve(&self, parsed: &Parsed, plan: &Plan) -> Result<Resolved<'a>, Error> {
        if plan.mapping.len() != parsed.header.len() {
            return Err(plan_error(refusal("import.plan_not_valid")));
        }
        let importable = self.importable();
        let mut columns: Vec<(usize, &Field)> = Vec::new();
        let mut id_column = None;
        for (at, target) in plan.mapping.iter().enumerate() {
            let Some(name) = target.as_deref().filter(|n| !n.is_empty()) else {
                continue;
            };
            if name == "id" {
                id_column = Some(at);
                continue;
            }
            let field = importable
                .iter()
                .copied()
                .find(|f| f.internal_name == name)
                .ok_or_else(|| plan_error(refusal("import.plan_not_valid")))?;
            if columns.iter().any(|(_, f)| f.id == field.id) {
                return Err(plan_error(refusal("import.field_twice")));
            }
            columns.push((at, field));
        }
        if columns.is_empty() {
            return Err(plan_error(refusal("import.nothing_mapped")));
        }
        let key = match (plan.mode, plan.key.as_deref().filter(|k| !k.is_empty())) {
            (Mode::Append, _) => None,
            (_, None) => return Err(plan_error(refusal("import.key_needed"))),
            (_, Some("id")) => Some((
                id_column.ok_or_else(|| plan_error(refusal("import.key_not_mapped")))?,
                None,
            )),
            (_, Some(name)) => {
                let field = self
                    .import_keys()
                    .into_iter()
                    .find(|f| f.internal_name == name)
                    .ok_or_else(|| plan_error(refusal("import.key_not_valid")))?;
                let column = columns
                    .iter()
                    .find(|(_, f)| f.id == field.id)
                    .map(|(at, _)| *at)
                    .ok_or_else(|| plan_error(refusal("import.key_not_mapped")))?;
                Some((column, Some(field)))
            }
        };
        Ok(Resolved { columns, key })
    }

    /// The text of a cell as a value of a field.
    async fn cell_value(
        &self,
        conn: &mut PgConnection,
        field: &Field,
        text: &str,
        names: &mut Names,
        style: Locale,
        zone: Tz,
    ) -> Result<Value, FieldError> {
        let refused = |code| FieldError::refused(field.internal_name.clone(), code);
        let text = text.trim();
        if text.is_empty() {
            return Ok(Value::Null);
        }
        let read = match field.ty {
            // ISO first: it is what an export writes and what programs write.
            FieldType::Date => match NaiveDate::parse_from_str(text, "%Y-%m-%d") {
                Ok(date) => Ok(Value::Date(date)),
                Err(_) => Value::from_text(field.ty, text, style, zone),
            },
            FieldType::Datetime => {
                let naive = ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M"]
                    .iter()
                    .find_map(|form| NaiveDateTime::parse_from_str(text, form).ok());
                match (DateTime::parse_from_rfc3339(text), naive) {
                    (Ok(t), _) => Ok(Value::Instant(t.to_utc())),
                    // Without an offset: a time where the importer is.
                    (_, Some(t)) => zone
                        .from_local_datetime(&t)
                        .earliest()
                        .map(|t| Value::Instant(t.to_utc()))
                        .ok_or(refusal("field.not_a_date_time")),
                    _ => Value::from_text(field.ty, text, style, zone),
                }
            }
            FieldType::Bool => match text.to_lowercase().as_str() {
                "true" | "yes" | "ja" | "1" | "x" => Ok(Value::Bool(true)),
                "false" | "no" | "nein" | "0" => Ok(Value::Bool(false)),
                _ => Err(refusal("field.not_yes_or_no")),
            },
            FieldType::LinkOne => {
                let known = (field.id, text.to_lowercase());
                let found = match names.links.get(&known) {
                    Some(found) => *found,
                    None => {
                        let found = match text.strip_prefix('#').and_then(|n| n.parse::<i64>().ok())
                        {
                            Some(id) => Some(id),
                            None => match self.linked_table(field) {
                                Some(target) => {
                                    let hits = target
                                        .choose(conn, text, true, 2, style, zone)
                                        .await
                                        .map_err(|_| refused(refusal("field.link_missing")))?;
                                    // One record of that label, or it names none.
                                    match hits.as_slice() {
                                        [(id, _)] => Some(*id),
                                        _ => None,
                                    }
                                }
                                None => None,
                            },
                        };
                        names.links.insert(known, found);
                        found
                    }
                };
                found.map(Value::Link).ok_or(refusal("field.link_missing"))
            }
            FieldType::Choice | FieldType::MultiChoice | FieldType::User => {
                let options = names
                    .options
                    .entry(field.id)
                    .or_insert_with(|| self.options(field, style.into()));
                Value::read(
                    field.ty,
                    text,
                    &Reading {
                        locale: style,
                        zone,
                        options,
                        people: &names.people,
                        links: &[],
                        files: &[],
                    },
                )
            }
            _ => Value::from_text(field.ty, text, style, zone),
        };
        read.map_err(refused)
    }

    /// The record a row is about, by its key: Ok(None) if there is none.
    async fn keyed(
        &self,
        conn: &mut PgConnection,
        key: Option<&Field>,
        text: &str,
        value: Option<&Value>,
    ) -> Result<Option<Record>, Error> {
        let no_key = || Error::new(ErrorKind::NotValid, "import.key_empty");
        match key {
            None => {
                let text = text.trim();
                if text.is_empty() {
                    return Err(no_key());
                }
                let id: i64 = text
                    .parse()
                    .map_err(|_| Error::new(ErrorKind::NotValid, "import.key_not_a_number"))?;
                self.find(conn, id).await
            }
            Some(field) => {
                let literal = match value {
                    Some(Value::Text(s)) => {
                        serde_json::json!({ "op": "lit", "type": "text", "value": s })
                    }
                    Some(Value::Number(n)) => {
                        serde_json::json!({ "op": "lit", "type": "number", "value": n })
                    }
                    _ => return Err(no_key()),
                };
                let request = PageRequest {
                    filter: Some(serde_json::json!({
                        "op": "eq",
                        "left": { "op": "field", "name": field.internal_name },
                        "right": literal,
                    })),
                    limit: 2,
                    ..PageRequest::default()
                };
                // Not the caller's search, if there is one: the whole table.
                let mut all = self.on(self.table);
                all.search = None;
                Ok(all.page(conn, &request).await?.records.into_iter().next())
            }
        }
    }

    /// The record whose key field has the value `text` reads as (canonical
    /// form), for a sync (plan 8.3b); Ok(None) if there is none or the text
    /// is no key.
    pub(crate) async fn by_key_text(
        &self,
        conn: &mut PgConnection,
        field: &'a Field,
        text: &str,
    ) -> Result<Option<Record>, Error> {
        let value = match self.key_value(conn, field, text).await {
            Ok(value) => value,
            Err(_) => return Ok(None),
        };
        match self.keyed(conn, Some(field), text, Some(&value)).await {
            Ok(found) => Ok(found),
            Err(e) if e.kind == ErrorKind::Internal => Err(e),
            Err(_) => Ok(None),
        }
    }

    /// The value of a key field that `text` (canonical form) reads as.
    pub(crate) async fn key_value(
        &self,
        conn: &mut PgConnection,
        field: &Field,
        text: &str,
    ) -> Result<Value, FieldError> {
        let mut names = Names {
            people: Vec::new(),
            options: HashMap::new(),
            links: HashMap::new(),
        };
        self.cell_value(conn, field, text, &mut names, Locale::En, chrono_tz::UTC)
            .await
    }

    /// Imports the rows of a file as the plan says.
    ///
    /// With `apply` false nothing stays: the report says what would
    /// happen. With `apply` true the records are written — unless rows are
    /// rejected and `skip_rejected` is false: then nothing is written, and
    /// the report says which rows stand in the way. Either all rows that
    /// can be imported are, or none; `conn` is the caller's transaction,
    /// which the caller commits.
    #[allow(clippy::too_many_arguments)]
    pub async fn import(
        &self,
        conn: &mut PgConnection,
        parsed: &Parsed,
        plan: &Plan,
        apply: bool,
        skip_rejected: bool,
        zone: Tz,
    ) -> Result<Report, Error> {
        if parsed.rows.len() > ROWS_MAX {
            return Err(
                Error::new(ErrorKind::TooLarge, "import.too_many_rows").param("rows", ROWS_MAX)
            );
        }
        sqlx::query("SAVEPOINT nx_import")
            .execute(&mut *conn)
            .await
            .map_err(internal)?;
        let mut report = Report::default();
        for (at, done) in self
            .import_each(conn, parsed, plan, zone)
            .await?
            .into_iter()
            .enumerate()
        {
            match done {
                Done::Created => report.created += 1,
                Done::Changed => report.changed += 1,
                Done::Unchanged => report.unchanged += 1,
                Done::Rejected(error) => report.rejected.push(Rejected { row: at + 2, error }),
            }
        }
        report.applied = apply && (report.rejected.is_empty() || skip_rejected);
        let end = if report.applied {
            "RELEASE SAVEPOINT nx_import"
        } else {
            "ROLLBACK TO SAVEPOINT nx_import"
        };
        sqlx::query(end)
            .execute(&mut *conn)
            .await
            .map_err(internal)?;
        Ok(report)
    }

    /// Imports the rows of `parsed` one by one and says what became of
    /// each, in their order. A row that is refused is left out and the
    /// others are written: what stays is decided by the caller, whose
    /// transaction `conn` is. A defect or an outage ends it with an error.
    pub async fn import_each(
        &self,
        conn: &mut PgConnection,
        parsed: &Parsed,
        plan: &Plan,
        zone: Tz,
    ) -> Result<Vec<Done>, Error> {
        let quiet;
        let me = if plan.automations {
            self
        } else if self.is_admin() {
            quiet = {
                let mut quiet = self.on(self.table);
                quiet.without_automations();
                quiet
            };
            &quiet
        } else {
            return Err(Error::new(
                ErrorKind::Forbidden,
                "import.without_automations_forbidden",
            ));
        };
        let resolved = me.resolve(parsed, plan)?;
        let needs = match plan.mode {
            Mode::Append => vec![Action::Create],
            Mode::Update => vec![Action::Edit],
            Mode::Upsert => vec![Action::Create, Action::Edit],
        };
        if needs.into_iter().any(|action| !me.may(action)) {
            return Err(Error::new(ErrorKind::Forbidden, "record.forbidden"));
        }
        let mut names = Names {
            people: if resolved
                .columns
                .iter()
                .any(|(_, f)| f.ty == FieldType::User)
            {
                me.people(conn).await?
            } else {
                Vec::new()
            },
            options: HashMap::new(),
            links: HashMap::new(),
        };
        let mut all = Vec::with_capacity(parsed.rows.len());
        for row in &parsed.rows {
            match me
                .import_row(conn, row, &resolved, plan, &mut names, zone)
                .await
            {
                Ok(done) => all.push(done),
                // What is wrong with a row is said about the row. A defect
                // or an outage ends the import.
                Err(error) if error.kind == ErrorKind::Internal => return Err(error),
                Err(error) => all.push(Done::Rejected(error)),
            }
        }
        Ok(all)
    }

    async fn import_row(
        &self,
        conn: &mut PgConnection,
        row: &[String],
        resolved: &Resolved<'a>,
        plan: &Plan,
        names: &mut Names,
        zone: Tz,
    ) -> Result<Done, Error> {
        let mut values: Vec<(String, Value)> = Vec::new();
        let mut problems = Vec::new();
        for (column, field) in &resolved.columns {
            match self
                .cell_value(conn, field, &row[*column], names, plan.style, zone)
                .await
            {
                Ok(value) => values.push((field.internal_name.clone(), value)),
                Err(problem) => problems.push(problem),
            }
        }
        if !problems.is_empty() {
            return Err(Error::not_valid(problems));
        }
        let existing = match resolved.key {
            None => None,
            Some((column, key)) => {
                let value = key.and_then(|field| {
                    values
                        .iter()
                        .find(|(name, _)| *name == field.internal_name)
                        .map(|(_, value)| value)
                });
                self.keyed(conn, key, &row[column], value).await?
            }
        };
        match (existing, plan.mode) {
            (Some(record), _) => {
                // Only what differs is written: a row that says what is there
                // makes no entry in the history.
                let changes: Vec<(String, Value)> = values
                    .into_iter()
                    .filter(|(name, value)| {
                        self.table
                            .field(name)
                            .is_some_and(|field| record.value(field.id) != value)
                    })
                    .collect();
                if changes.is_empty() {
                    return Ok(Done::Unchanged);
                }
                self.update(conn, record.id, record.rev, &changes).await?;
                Ok(Done::Changed)
            }
            (None, Mode::Update) => Err(Error::new(ErrorKind::NotValid, "import.no_such_record")),
            (None, _) => {
                let filled: Vec<(String, Value)> =
                    values.into_iter().filter(|(_, v)| !v.is_null()).collect();
                self.create(conn, &filled).await?;
                Ok(Done::Created)
            }
        }
    }
}

/// What became of a row.
#[derive(Debug, Clone)]
pub enum Done {
    Created,
    Changed,
    /// Its record has every value already.
    Unchanged,
    Rejected(Error),
}

/// Writes into the audit log that the caller imported into `table`
/// without its automations: at once (`job` None) or by a job.
pub async fn record_without_automations(
    conn: &mut PgConnection,
    workspace: i64,
    table: &str,
    job: Option<i64>,
    rows: usize,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO meta.audit_log (actor, organization_id, workspace_id, action, detail) \
         SELECT meta.ctx_user(), w.organization_id, w.id, 'records.imported_without_automations', $2 \
         FROM meta.workspace w WHERE w.id = $1",
    )
    .bind(workspace)
    .bind(serde_json::json!({ "table": table, "job": job, "rows": rows }))
    .execute(conn)
    .await
    .map_err(internal)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_is_read_with_the_sign_it_uses_and_rows_are_made_even() {
        let read = parse(
            "\u{feff}Name;Stock;Note\r\nBolt;12,50;\"a; \"\"b\"\"\"\r\n\r\nNut;7\r\n'=SUM(A1);;x\r\n".as_bytes(),
            "items.csv",
        )
        .unwrap();
        assert_eq!(read.header, ["Name", "Stock", "Note"]);
        assert_eq!(
            read.rows,
            [
                vec!["Bolt", "12,50", "a; \"b\""],
                vec!["Nut", "7", ""],
                vec!["=SUM(A1)", "", "x"],
            ]
        );
        let tabs = parse(b"a\tb\n1\t2\n", "x.txt").unwrap();
        assert_eq!((tabs.header.len(), tabs.rows[0][1].as_str()), (2, "2"));
        let commas = parse(b"a,b\n\"x, y\",2\n", "x.csv").unwrap();
        assert_eq!(commas.rows[0][0], "x, y");
    }

    #[test]
    fn json_is_an_array_of_objects() {
        let read = parse(
            br#"[{"id": 1, "name": "Bolt", "stock": 12.50, "ok": true}, {"name": "Nut", "note": null, "since": "2026-03-02"}]"#,
            "items.json",
        )
        .unwrap();
        assert_eq!(read.header, ["id", "name", "ok", "stock", "note", "since"]);
        assert_eq!(read.rows[0], ["1", "Bolt", "true", "12.5", "", ""]);
        assert_eq!(read.rows[1], ["", "Nut", "", "", "", "2026-03-02"]);
    }

    #[test]
    fn what_is_no_table_is_said() {
        for (bytes, name) in [
            (&b""[..], "empty.csv"),
            (&b"\n\n"[..], "blank.csv"),
            (&b"{\"a\": 1}"[..], "object.json"),
            (&b"[1, 2]"[..], "numbers.json"),
            (&b"PK\x03\x04 not a workbook"[..], "broken.xlsx"),
            (&[0xff, 0xfe, 0x00][..], "binary.csv"),
            (&[0x00, 0x01][..], "bytes.csv"),
        ] {
            let e = parse(bytes, name).unwrap_err();
            assert_eq!(e.code, "import.not_readable", "{name}");
        }
        let wide = format!("{}\n", vec!["c"; COLUMNS_MAX + 1].join(","));
        assert_eq!(
            parse(wide.as_bytes(), "wide.csv").unwrap_err().code,
            "import.too_large"
        );
    }

    #[test]
    fn a_workbook_written_by_the_export_is_read_back() {
        use crate::export::{Cell, Format, Sheet};
        let sheet = Sheet {
            columns: vec![
                ("name".into(), "Name".into()),
                ("stock".into(), "Stock".into()),
                ("since".into(), "Since".into()),
                ("ok".into(), "Ok".into()),
            ],
            rows: vec![(
                7,
                vec![
                    Cell::Text("Bolt".into()),
                    Cell::Number("12.5".into()),
                    Cell::Date(NaiveDate::from_ymd_opt(2026, 3, 2).unwrap()),
                    Cell::Bool(true),
                ],
            )],
        };
        let read = parse(&sheet.write(Format::Xlsx).unwrap(), "items.xlsx").unwrap();
        assert_eq!(read.header, ["id", "Name", "Stock", "Since", "Ok"]);
        assert_eq!(read.rows, [vec!["7", "Bolt", "12.5", "2026-03-02", "true"]]);
        let read = parse(&sheet.write(Format::Csv).unwrap(), "items.csv").unwrap();
        assert_eq!(read.rows, [vec!["7", "Bolt", "12.5", "2026-03-02", "true"]]);
    }
}
