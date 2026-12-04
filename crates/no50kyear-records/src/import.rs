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

/// Most cells a file may give, all rows together (PROGRESS Q159 c): what a
/// file costs in memory must not depend on how far apart its cells stand.
pub const CELLS_MAX: usize = 10_000_000;
/// Most text a file may give, all cells together: a workbook can repeat one
/// long shared string in every cell, so this is not bounded by its size.
pub const TEXT_MAX: usize = 256 * 1024 * 1024;
/// Most a workbook may hold unpacked, by what its directory says (reading
/// stops at those sizes): no zip bomb gets past it.
pub const XLSX_UNPACKED_MAX: u64 = 1024 * 1024 * 1024;
/// Files read at the same time in one process.
const PARSING_AT_ONCE: usize = 2;

/// [`parse`] on a thread for blocking work, at most [`PARSING_AT_ONCE`]
/// files at a time: reading a large workbook takes seconds of processor
/// time and must not hold up the threads that answer requests.
pub async fn read(bytes: Vec<u8>, file_name: String) -> Result<Parsed, Error> {
    static PARSING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(PARSING_AT_ONCE);
    let _turn = PARSING.acquire().await.map_err(Error::internal)?;
    tokio::task::spawn_blocking(move || parse(&bytes, &file_name))
        .await
        .map_err(Error::internal)?
}

/// Reads a file by what it is: an XLSX workbook (its first sheet), a JSON
/// array of objects, or else CSV with commas, semicolons or tabs. The
/// first row names the columns. Synchronous and slow for large files:
/// callers in a request or job use [`read`].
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

/// The rows of a file as they are read, within the limits: the first row,
/// then every row that is not blank, each cut to one cell more than a
/// header may have.
#[derive(Default)]
struct Table {
    rows: Vec<Vec<String>>,
    cells: usize,
    text: usize,
}

impl Table {
    fn push(&mut self, mut row: Vec<String>) -> Result<(), Error> {
        if !self.rows.is_empty() && row.iter().all(|cell| cell.trim().is_empty()) {
            return Ok(());
        }
        row.truncate(COLUMNS_MAX + 1);
        self.cells += row.len();
        self.text += row.iter().map(String::len).sum::<usize>();
        if self.rows.len() > ROWS_JOB_MAX || self.cells > CELLS_MAX || self.text > TEXT_MAX {
            return Err(too_large());
        }
        self.rows.push(row);
        Ok(())
    }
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
    let mut table = Table::default();
    let mut record = csv::StringRecord::new();
    while reader
        .read_record(&mut record)
        .map_err(|_| not_readable())?
    {
        table.push(
            record
                .iter()
                .take(COLUMNS_MAX + 1)
                // What an export disarmed (`'=…`) is the text it was.
                .map(|cell| match cell.strip_prefix('\'') {
                    Some(rest) if rest.starts_with(['=', '+', '-', '@']) => rest.to_string(),
                    _ => cell.to_string(),
                })
                .collect(),
        )?;
    }
    Ok(table.rows)
}

/// A JSON array of objects, read one object after the other: values stay
/// the text they were written as (a number keeps its digits), and reading
/// stops as soon as the file is beyond the limits.
fn json(bytes: &[u8]) -> Result<Vec<Vec<String>>, Error> {
    use serde::de::{Deserializer, SeqAccess, Visitor};
    use serde_json::value::RawValue;
    use std::collections::BTreeMap;

    type Object<'a> = BTreeMap<String, &'a RawValue>;
    struct Objects<'f>(&'f mut bool);
    impl<'de> Visitor<'de> for Objects<'_> {
        type Value = Vec<Object<'de>>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an array of objects")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut objects = Vec::new();
            let mut cells = 0usize;
            while let Some(object) = seq.next_element::<Object<'de>>()? {
                cells += object.len();
                if objects.len() == ROWS_JOB_MAX || cells > CELLS_MAX {
                    *self.0 = true;
                    return Err(serde::de::Error::custom("too large"));
                }
                objects.push(object);
            }
            Ok(objects)
        }
    }

    let mut large = false;
    let mut reader = serde_json::Deserializer::from_slice(bytes);
    let objects = reader.deserialize_seq(Objects(&mut large));
    if large {
        return Err(too_large());
    }
    let objects = objects.map_err(|_| not_readable())?;
    reader.end().map_err(|_| not_readable())?;
    let mut header: Vec<String> = Vec::new();
    for object in &objects {
        for key in object.keys() {
            if !header.contains(key) {
                if header.len() == COLUMNS_MAX {
                    return Err(too_large());
                }
                header.push(key.clone());
            }
        }
    }
    let mut table = Table::default();
    table.push(header.clone())?;
    for object in &objects {
        let mut row = Vec::with_capacity(header.len());
        for key in &header {
            row.push(match object.get(key).map(|raw| raw.get()) {
                None | Some("null") => String::new(),
                Some(raw) if raw.starts_with('"') => {
                    serde_json::from_str::<String>(raw).map_err(|_| not_readable())?
                }
                Some(raw) => raw.to_string(),
            });
        }
        table.push(row)?;
    }
    Ok(table.rows)
}

/// The first sheet of a workbook, cell by cell: only cells with something
/// in them are kept, so a sheet with two cells far apart is two cells (as a
/// rectangle it was a hundred million).
fn xlsx(bytes: &[u8]) -> Result<Vec<Vec<String>>, Error> {
    use calamine::{DataRef, DataType, Reader, Xlsx};
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| not_readable())?;
    let mut unpacked: u64 = 0;
    for i in 0..archive.len() {
        let entry = archive.by_index_raw(i).map_err(|_| not_readable())?;
        unpacked = unpacked.saturating_add(entry.size());
    }
    if unpacked > XLSX_UNPACKED_MAX {
        return Err(too_large());
    }
    let mut workbook: Xlsx<_> =
        calamine::open_workbook_from_rs(Cursor::new(bytes)).map_err(|_| not_readable())?;
    let first = workbook
        .sheet_names()
        .first()
        .cloned()
        .ok_or_else(not_readable)?;
    let mut reader = workbook
        .worksheet_cells_reader(&first)
        .map_err(|_| not_readable())?;
    let mut cells: Vec<(u32, u32, String)> = Vec::new();
    let mut text = 0usize;
    while let Some(cell) = reader.next_cell().map_err(|_| not_readable())? {
        let value = cell.get_value();
        let shown = match value {
            DataRef::Empty | DataRef::Error(_) => continue,
            DataRef::String(s) | DataRef::DateTimeIso(s) | DataRef::DurationIso(s) => s.clone(),
            DataRef::SharedString(s) => s.to_string(),
            DataRef::Bool(b) => b.to_string(),
            DataRef::Int(n) => n.to_string(),
            // A whole number is written without ".0".
            DataRef::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{f:.0}"),
            DataRef::Float(f) => f.to_string(),
            // Dates as ISO text; a date without a time as a date.
            DataRef::DateTime(_) => match value.as_datetime() {
                Some(t) if t.time() == chrono::NaiveTime::MIN => {
                    t.date().format("%Y-%m-%d").to_string()
                }
                Some(t) => t.format("%Y-%m-%dT%H:%M:%S").to_string(),
                None => continue,
            },
        };
        if shown.is_empty() {
            continue;
        }
        text += shown.len();
        if cells.len() == CELLS_MAX || text > TEXT_MAX {
            return Err(too_large());
        }
        let (row, column) = cell.get_position();
        cells.push((row, column, shown));
    }
    drop(reader);
    // The sheet starts at its first row and column with something in them.
    let (Some(left), Some(right)) = (
        cells.iter().map(|c| c.1).min(),
        cells.iter().map(|c| c.1).max(),
    ) else {
        return Err(not_readable());
    };
    let width = (right - left) as usize + 1;
    if width > COLUMNS_MAX {
        return Err(too_large());
    }
    cells.sort_unstable_by_key(|c| (c.0, c.1));
    let mut table = Table::default();
    let mut row: Option<(u32, Vec<String>)> = None;
    for (at, column, shown) in cells {
        if row.as_ref().is_some_and(|(r, _)| *r != at) {
            table.push(row.take().unwrap().1)?;
        }
        let (_, cells) = row.get_or_insert_with(|| (at, vec![String::new(); width]));
        cells[(column - left) as usize] = shown;
    }
    if let Some((_, cells)) = row {
        table.push(cells)?;
    }
    Ok(table.rows)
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
        assert_eq!(read.rows[0], ["1", "Bolt", "true", "12.50", "", ""]);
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

    /// A workbook of two cells far apart, a sheet of the same shared
    /// string in every cell, a bomb in the zip, a CSV of one endless row,
    /// a JSON array of too many objects: refused or read cell by cell,
    /// never a rectangle in memory (PROGRESS Q159 c).
    #[test]
    fn what_a_file_costs_does_not_grow_with_where_its_cells_stand() {
        fn workbook(sheet: &str, strings: &str) -> Vec<u8> {
            use std::io::Write;
            let mut out = Cursor::new(Vec::new());
            let mut zip = zip::ZipWriter::new(&mut out);
            let options = zip::write::SimpleFileOptions::default();
            for (name, body) in [
                ("[Content_Types].xml", r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/></Types>"#.to_string()),
                ("_rels/.rels", r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#.to_string()),
                ("xl/workbook.xml", r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="S" sheetId="1" r:id="rId1"/></sheets></workbook>"#.to_string()),
                ("xl/_rels/workbook.xml.rels", r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/></Relationships>"#.to_string()),
                ("xl/sharedStrings.xml", format!(r#"<?xml version="1.0"?><sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">{strings}</sst>"#)),
                ("xl/worksheets/sheet1.xml", format!(r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{sheet}</sheetData></worksheet>"#)),
            ] {
                zip.start_file(name, options).unwrap();
                zip.write_all(body.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
            out.into_inner()
        }
        let started = std::time::Instant::now();
        // Two cells as far apart as the limits allow: two cells.
        let far = workbook(
            r#"<row r="1"><c r="B1" t="inlineStr"><is><t>name</t></is></c></row><row r="500000"><c r="GR500000"><v>1</v></c></row>"#,
            "",
        );
        let read = parse(&far, "far.xlsx").unwrap();
        assert_eq!((read.header.len(), read.rows.len()), (199, 1));
        assert_eq!(read.rows[0][198], "1");
        let too_wide = workbook(
            r#"<row r="1"><c r="A1" t="inlineStr"><is><t>name</t></is></c></row><row r="2"><c r="GS2"><v>1</v></c></row>"#,
            "",
        );
        assert_eq!(
            parse(&too_wide, "wide.xlsx").unwrap_err().code,
            "import.too_large"
        );
        let near = workbook(
            r#"<row r="3"><c r="C3" t="inlineStr"><is><t>name</t></is></c><c r="E3" t="inlineStr"><is><t>stock</t></is></c></row><row r="400000"><c r="E400000"><v>1</v></c></row>"#,
            "",
        );
        let read = parse(&near, "near.xlsx").unwrap();
        assert_eq!(read.header, ["name", "", "stock"]);
        assert_eq!(read.rows, [vec!["", "", "1"]]);
        // One long shared string in every cell: the text is counted.
        let long = "x".repeat(32_000);
        let cells: String = (1..=9_000)
            .map(|r| format!(r#"<row r="{r}"><c r="A{r}" t="s"><v>0</v></c></row>"#))
            .collect();
        let repeated = workbook(&cells, &format!("<si><t>{long}</t></si>"));
        assert_eq!(
            parse(&repeated, "repeated.xlsx").unwrap_err().code,
            "import.too_large"
        );
        // More unpacked than a workbook may be.
        // (What the directory says is what counts — and reading stops there.)
        let mut bomb = workbook("", "<si><t>x</t></si>");
        let name = b"xl/sharedStrings.xml";
        let at = (0..bomb.len() - 46 - name.len())
            .find(|&i| bomb[i..].starts_with(b"PK\x01\x02") && bomb[i + 46..].starts_with(name))
            .unwrap();
        bomb[at + 24..at + 28].copy_from_slice(&(XLSX_UNPACKED_MAX as u32 + 1).to_le_bytes());
        assert_eq!(
            parse(&bomb, "bomb.xlsx").unwrap_err().code,
            "import.too_large"
        );
        // A CSV row of ten million cells is cut, not kept.
        let endless = format!("a,b\n{}\n", ",x".repeat(CELLS_MAX / 2));
        let read = parse(endless.as_bytes(), "endless.csv").unwrap();
        assert_eq!(read.rows, [vec!["", "x"]]);
        let many = format!("a\n{}", "x\n".repeat(ROWS_JOB_MAX + 1));
        assert_eq!(
            parse(many.as_bytes(), "many.csv").unwrap_err().code,
            "import.too_large"
        );
        // A JSON array stops at the limit, whatever follows.
        let objects = format!("[{}{{}}", "{},".repeat(ROWS_JOB_MAX + 1));
        assert_eq!(
            parse(objects.as_bytes(), "x.json").unwrap_err().code,
            "import.too_large"
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(60));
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
