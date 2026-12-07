// SPDX-License-Identifier: MIT OR Apache-2.0

//! Export of records as CSV, JSON or XLSX.
//!
//! What is exported is what the caller reads: the records come from
//! [`Records::page`], page by page, so the rules of the table, the filter,
//! the order and the search of the view all hold, and only fields the
//! caller may read are asked for.
//!
//! The values are written so that they can be read back, by a program or
//! by the import: dates and times in ISO form, numbers with a point,
//! options by their labels, users by their e-mail addresses, linked
//! records by their labels, files by their names. Nothing depends on the
//! language of whoever exports. An XLSX file has numbers, dates and yes /
//! no as what they are, so that a spreadsheet calculates with them.

use crate::{PageRequest, Record, Records, files::FileShown};
use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use chrono_tz::Tz;
use no50kyear_core::catalog::{Field, FieldType};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n::Locale;
use no50kyear_core::value::{CHOICE_SEPARATOR, Person, Value};
use sqlx::PgConnection;

/// Most records one export holds. A view with more is narrowed first.
pub const EXPORT_DIRECT_MAX: usize = 20_000;
/// Most records a job writes into one file. The file is made in memory.
pub const EXPORT_JOB_MAX: usize = 500_000;
/// Records read at a time.
const BATCH: u32 = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Csv,
    Json,
    Xlsx,
}

impl Format {
    pub fn parse(name: &str) -> Option<Format> {
        match name {
            "csv" => Some(Format::Csv),
            "json" => Some(Format::Json),
            "xlsx" => Some(Format::Xlsx),
            _ => None,
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Json => "json",
            Format::Xlsx => "xlsx",
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            Format::Csv => "text/csv; charset=utf-8",
            Format::Json => "application/json",
            Format::Xlsx => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        }
    }
}

/// One value of an export, as far as the formats tell values apart.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    Empty,
    Text(String),
    /// An exact decimal as a canonical string.
    Number(String),
    Bool(bool),
    Date(NaiveDate),
    Time(NaiveTime),
    Instant(DateTime<Utc>),
}

impl Cell {
    /// The cell as text that reads back: ISO forms, a point in numbers.
    pub(crate) fn text(&self) -> String {
        match self {
            Cell::Empty => String::new(),
            Cell::Text(s) | Cell::Number(s) => s.clone(),
            Cell::Bool(b) => b.to_string(),
            Cell::Date(d) => d.format("%Y-%m-%d").to_string(),
            Cell::Time(t) => t.format("%H:%M:%S").to_string(),
            Cell::Instant(t) => t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        }
    }
}

/// The records of an export: the columns and, row by row, their cells.
/// The first column is the id of the record.
#[derive(Debug, Clone, PartialEq)]
pub struct Sheet {
    /// (internal name, name) of each column behind the id.
    pub columns: Vec<(String, String)>,
    pub rows: Vec<(i64, Vec<Cell>)>,
}

fn too_large(max: usize) -> Error {
    Error::new(ErrorKind::TooLarge, "export.too_large").param("max", max)
}

impl<'a> Records<'a> {
    /// Reads everything a request selects — the request of a view, with
    /// its filter and order — as a sheet of the given fields, which must
    /// be fields the caller may read. `export.too_large` (413) if there
    /// are more than `max` records: [`EXPORT_DIRECT_MAX`] for a file
    /// written while a request waits, [`EXPORT_JOB_MAX`] for a job.
    pub async fn sheet(
        &self,
        conn: &mut PgConnection,
        request: &PageRequest,
        fields: &[&'a Field],
        locale: Locale,
        zone: Tz,
        max: usize,
    ) -> Result<Sheet, Error> {
        let readable = self.readable();
        let fields: Vec<&Field> = fields
            .iter()
            .copied()
            .filter(|f| readable.iter().any(|r| r.id == f.id))
            .collect();
        let people = if fields.iter().any(|f| f.ty == FieldType::User) {
            self.people(conn).await?
        } else {
            Vec::new()
        };
        let mut rows = Vec::new();
        let mut request = PageRequest {
            limit: BATCH,
            after: None,
            ..request.clone()
        };
        loop {
            let page = self.page(conn, &request).await?;
            if rows.len() + page.records.len() > max {
                return Err(too_large(max));
            }
            let named = self
                .export_names(conn, &page.records, &fields, locale, zone)
                .await?;
            for record in &page.records {
                let cells = fields
                    .iter()
                    .map(|field| self.cell(field, record.value(field.id), &people, &named, locale))
                    .collect();
                rows.push((record.id, cells));
            }
            match page.next {
                Some(next) => request.after = Some(next),
                None => break,
            }
        }
        Ok(Sheet {
            columns: fields
                .iter()
                .map(|f| (f.internal_name.clone(), f.name.clone()))
                .collect(),
            rows,
        })
    }

    /// The names behind the ids of a batch of records: linked records by
    /// field, and documents.
    pub(crate) async fn export_names(
        &self,
        conn: &mut PgConnection,
        records: &[Record],
        fields: &[&Field],
        locale: Locale,
        zone: Tz,
    ) -> Result<Named, Error> {
        let mut named = Named::default();
        let mut documents = Vec::new();
        for field in fields {
            let values = records.iter().map(|r| r.value(field.id));
            match field.ty {
                FieldType::LinkOne => {
                    let mut ids: Vec<i64> = values
                        .filter_map(|v| match v {
                            Value::Link(id) => Some(*id),
                            _ => None,
                        })
                        .collect();
                    ids.sort_unstable();
                    ids.dedup();
                    if let Some(target) = self.linked_table(field) {
                        let labels = target.names(conn, &ids, locale, zone).await?;
                        named.links.push((field.id, labels));
                    }
                }
                FieldType::DynamicChoice | FieldType::DynamicMultiChoice => {
                    let mut ids: Vec<i64> = values
                        .flat_map(|v| match v {
                            Value::Link(id) => vec![*id],
                            Value::Records(ids) => ids.clone(),
                            _ => Vec::new(),
                        })
                        .collect();
                    ids.sort_unstable();
                    ids.dedup();
                    if let Some(target) = self.source_table(field) {
                        let labels = target.names(conn, &ids, locale, zone).await?;
                        named.links.push((field.id, labels));
                    }
                }
                FieldType::File | FieldType::Files | FieldType::Signature => {
                    for value in values {
                        match value {
                            Value::File(id) => documents.push(*id),
                            Value::Files(ids) => documents.extend(ids),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        documents.sort_unstable();
        documents.dedup();
        named.files = self.files(conn, &documents).await?;
        Ok(named)
    }

    pub(crate) fn cell(
        &self,
        field: &Field,
        value: &Value,
        people: &[Person],
        named: &Named,
        locale: Locale,
    ) -> Cell {
        let file = |id: &i64| {
            named
                .files
                .iter()
                .find(|f| f.id == *id)
                .map_or_else(|| format!("#{id}"), |f| f.name.clone())
        };
        let option = |id: &i32| {
            self.options(field, locale.into())
                .iter()
                .find(|o| o.id == *id)
                .map_or_else(|| format!("#{id}"), |o| o.label.clone())
        };
        let separator = format!("{CHOICE_SEPARATOR} ");
        match value {
            Value::Null => Cell::Empty,
            Value::Text(s) => Cell::Text(s.clone()),
            Value::Number(s) => Cell::Number(s.clone()),
            Value::Bool(b) => Cell::Bool(*b),
            Value::Date(d) => Cell::Date(*d),
            Value::Time(t) => Cell::Time(*t),
            Value::Instant(t) => Cell::Instant(*t),
            // Two instants in UTC with `/` between them, which an import reads back.
            Value::Span(start, end) => Cell::Text(format!(
                "{}/{}",
                start.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true),
                end.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true)
            )),
            // `1:30`, which an import reads back.
            Value::Duration(seconds) => Cell::Text(no50kyear_core::format::duration(*seconds)),
            Value::Choice(id) => Cell::Text(option(id)),
            Value::Choices(ids) => {
                Cell::Text(ids.iter().map(option).collect::<Vec<_>>().join(&separator))
            }
            // By the address, which finds the user again; a former member by id.
            Value::User(id) => Cell::Text(
                people
                    .iter()
                    .find(|p| p.id == *id && !p.email.is_empty())
                    .map_or_else(|| id.to_string(), |p| p.email.clone()),
            ),
            Value::Link(id) => Cell::Text(
                named
                    .links
                    .iter()
                    .find(|(f, _)| *f == field.id)
                    .and_then(|(_, labels)| {
                        labels
                            .iter()
                            .find(|(known, label)| known == id && !label.is_empty())
                    })
                    .map_or_else(|| format!("#{id}"), |(_, label)| label.clone()),
            ),
            Value::Records(ids) => Cell::Text(
                ids.iter()
                    .map(|id| {
                        self.cell(field, &Value::Link(*id), people, named, locale)
                            .text()
                    })
                    .collect::<Vec<_>>()
                    .join(&separator),
            ),
            Value::File(id) => Cell::Text(file(id)),
            Value::Files(ids) => {
                Cell::Text(ids.iter().map(file).collect::<Vec<_>>().join(&separator))
            }
            // `address (lat, lon)`, which an import reads back; the same in every language.
            Value::Location(_) => Cell::Text(value.to_text(locale, chrono_tz::UTC)),
        }
    }
}

#[derive(Default)]
pub(crate) struct Named {
    /// (field id, (record id, label)) of the linked records.
    links: Vec<(i64, Vec<(i64, String)>)>,
    files: Vec<FileShown>,
}

impl Sheet {
    /// The sheet in a format, as the bytes of the file.
    pub fn write(&self, format: Format) -> Result<Vec<u8>, Error> {
        match format {
            Format::Csv => self.csv(),
            Format::Json => Ok(self.json()),
            Format::Xlsx => self.xlsx(),
        }
    }

    /// CSV as RFC 4180 has it: commas, quotes where needed, UTF-8 with a
    /// byte order mark so that spreadsheets read the letters right. A cell
    /// that a spreadsheet would take for a formula gets an apostrophe in
    /// front: the file is opened by people who did not write it.
    fn csv(&self) -> Result<Vec<u8>, Error> {
        let failed = |e: csv::Error| Error::internal(e);
        let mut out = Vec::from("\u{feff}".as_bytes());
        {
            let mut writer = csv::Writer::from_writer(&mut out);
            let mut head = vec!["id".to_string()];
            head.extend(self.columns.iter().map(|(_, name)| harmless(name)));
            writer.write_record(&head).map_err(failed)?;
            for (id, cells) in &self.rows {
                let mut row = vec![id.to_string()];
                row.extend(cells.iter().map(|cell| match cell {
                    Cell::Text(text) => harmless(text),
                    other => other.text(),
                }));
                writer.write_record(&row).map_err(failed)?;
            }
            writer.flush().map_err(Error::internal)?;
        }
        Ok(out)
    }

    /// An array of objects, one for each record, keyed by the internal
    /// names of the fields. Numbers are JSON numbers with every digit they
    /// have; an empty value is `null`.
    fn json(&self) -> Vec<u8> {
        let quoted = |text: &str| serde_json::Value::String(text.to_string()).to_string();
        let mut out = String::from("[");
        for (at, (id, cells)) in self.rows.iter().enumerate() {
            out.push_str(if at == 0 { "\n  {" } else { ",\n  {" });
            out.push_str(&format!("\"id\": {id}"));
            for ((name, _), cell) in self.columns.iter().zip(cells) {
                out.push_str(&format!(", {}: ", quoted(name)));
                match cell {
                    Cell::Empty => out.push_str("null"),
                    // Canonical: digits, a point, a sign — a JSON number as it stands.
                    Cell::Number(n) => out.push_str(n),
                    Cell::Bool(b) => out.push_str(&b.to_string()),
                    other => out.push_str(&quoted(&other.text())),
                }
            }
            out.push('}');
        }
        out.push_str(if self.rows.is_empty() { "]\n" } else { "\n]\n" });
        out.into_bytes()
    }

    fn xlsx(&self) -> Result<Vec<u8>, Error> {
        use rust_xlsxwriter::{Format as Look, Workbook};
        let failed = |e: rust_xlsxwriter::XlsxError| Error::internal(e);
        let mut workbook = Workbook::new();
        let sheet = workbook.add_worksheet();
        let bold = Look::new().set_bold();
        let date = Look::new().set_num_format("yyyy-mm-dd");
        let time = Look::new().set_num_format("hh:mm:ss");
        let instant = Look::new().set_num_format("yyyy-mm-dd hh:mm:ss");
        sheet
            .write_string_with_format(0, 0, "id", &bold)
            .map_err(failed)?;
        for (at, (_, name)) in self.columns.iter().enumerate() {
            sheet
                .write_string_with_format(0, at as u16 + 1, name, &bold)
                .map_err(failed)?;
        }
        for (at, (id, cells)) in self.rows.iter().enumerate() {
            let row = at as u32 + 1;
            sheet.write_number(row, 0, *id as f64).map_err(failed)?;
            for (at, cell) in cells.iter().enumerate() {
                let column = at as u16 + 1;
                match cell {
                    Cell::Empty => continue,
                    // Written as text whatever it starts with: never a formula.
                    Cell::Text(text) => sheet.write_string(row, column, cell_text(text)),
                    // A spreadsheet's numbers are binary; more digits than it
                    // holds stay text.
                    Cell::Number(n) => match n.parse::<f64>() {
                        Ok(value) if n.trim_start_matches('-').len() <= 15 => {
                            sheet.write_number(row, column, value)
                        }
                        _ => sheet.write_string(row, column, n),
                    },
                    Cell::Bool(b) => sheet.write_boolean(row, column, *b),
                    Cell::Date(d) => sheet.write_datetime_with_format(row, column, d, &date),
                    Cell::Time(t) => sheet.write_datetime_with_format(row, column, t, &time),
                    // A spreadsheet has no time zones: the moment in UTC.
                    Cell::Instant(t) => {
                        sheet.write_datetime_with_format(row, column, t.naive_utc(), &instant)
                    }
                }
                .map_err(failed)?;
            }
        }
        sheet.set_freeze_panes(1, 0).map_err(failed)?;
        workbook.save_to_buffer().map_err(failed)
    }
}

/// The most characters a cell of a workbook holds.
pub const XLSX_CELL_MAX: usize = 32_767;

/// A text as a cell of a workbook holds it: cut at `XLSX_CELL_MAX`
/// characters, which the format allows at most (a longer one would fail
/// the whole workbook).
pub fn cell_text(text: &str) -> &str {
    match text.char_indices().nth(XLSX_CELL_MAX) {
        Some((at, _)) => &text[..at],
        None => text,
    }
}

/// A text that a spreadsheet does not run: what starts like a formula
/// gets an apostrophe in front.
pub fn harmless(text: &str) -> String {
    if text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{text}")
    } else {
        text.to_string()
    }
}

/// Writes that the caller exported records, into the audit log.
pub async fn record_export(
    conn: &mut PgConnection,
    workspace: i64,
    table: &str,
    format: Format,
    records: usize,
) -> Result<(), Error> {
    crate::audit(
        conn,
        workspace,
        "records.exported",
        serde_json::json!({ "table": table, "format": format.extension(), "records": records }),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet() -> Sheet {
        Sheet {
            columns: vec![
                ("name".into(), "Name".into()),
                ("stock".into(), "Stock, \"now\"".into()),
                ("since".into(), "Since".into()),
                ("active".into(), "Active".into()),
            ],
            rows: vec![
                (
                    1,
                    vec![
                        Cell::Text("Bolt, \"M8\"\nlong".into()),
                        Cell::Number("12.50".into()),
                        Cell::Date(NaiveDate::from_ymd_opt(2026, 3, 2).unwrap()),
                        Cell::Bool(true),
                    ],
                ),
                (
                    2,
                    vec![
                        Cell::Text("=HYPERLINK(\"http://x\")".into()),
                        Cell::Number("-0.000000000000000001".into()),
                        Cell::Empty,
                        Cell::Bool(false),
                    ],
                ),
            ],
        }
    }

    #[test]
    fn csv_quotes_what_needs_it_and_disarms_formulas() {
        let out = String::from_utf8(sheet().write(Format::Csv).unwrap()).unwrap();
        assert_eq!(
            out,
            "\u{feff}id,Name,\"Stock, \"\"now\"\"\",Since,Active\n\
             1,\"Bolt, \"\"M8\"\"\nlong\",12.50,2026-03-02,true\n\
             2,\"'=HYPERLINK(\"\"http://x\"\")\",-0.000000000000000001,,false\n"
        );
    }

    #[test]
    fn json_keeps_every_digit_and_reads_back() {
        let out = sheet().write(Format::Json).unwrap();
        let text = String::from_utf8(out.clone()).unwrap();
        assert!(text.contains("\"stock\": -0.000000000000000001"), "{text}");
        let read: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(read[0]["id"], 1);
        assert_eq!(read[0]["name"], "Bolt, \"M8\"\nlong");
        assert_eq!(read[0]["since"], "2026-03-02");
        assert_eq!(read[0]["active"], true);
        assert_eq!(read[1]["since"], serde_json::Value::Null);
        // A formula is text here: nothing runs JSON.
        assert_eq!(read[1]["name"], "=HYPERLINK(\"http://x\")");
        let empty = Sheet {
            columns: Vec::new(),
            rows: Vec::new(),
        };
        assert_eq!(empty.write(Format::Json).unwrap(), b"[]\n");
    }

    #[test]
    fn xlsx_is_a_workbook() {
        let out = sheet().write(Format::Xlsx).unwrap();
        // A zip archive with the parts of a workbook.
        assert!(out.starts_with(b"PK"));
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("xl/worksheets/sheet1.xml"));
    }

    #[test]
    fn a_text_longer_than_a_cell_holds_is_cut_and_the_workbook_made() {
        let long = "ä".repeat(XLSX_CELL_MAX + 10);
        assert_eq!(cell_text(&long).chars().count(), XLSX_CELL_MAX);
        assert_eq!(cell_text("short"), "short");
        let made =
            crate::shares::data_xlsx(&["Text".into()], &[vec![serde_json::Value::String(long)]]);
        assert!(made.is_ok());
    }
}
