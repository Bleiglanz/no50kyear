// SPDX-License-Identifier: MIT OR Apache-2.0

//! Read-only public links to a view (plan 5.7, PROGRESS Q128), as they are
//! read: by the link itself on its own transaction, and by the
//! administrators of the workspace. Links are made and ended by the DDL
//! engine (`no50kyear_ddl::engine::share`, `unshare`); nothing here writes.
//!
//! A link reads its records through [`Records::for_link`], i.e. the same
//! `page` as every view, under the policy of its own on its table.

use crate::{Records, internal};
use chrono::{DateTime, Utc};
use no50kyear_core::catalog::WorkspaceCatalog;
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::share::LinkDef;
use sqlx::{PgConnection, Row};
use uuid::Uuid;

/// A public link.
#[derive(Debug, Clone)]
pub struct Share {
    pub id: i64,
    pub workspace_id: i64,
    pub tbl_id: i64,
    pub view_id: i64,
    pub user_id: Uuid,
    pub label: String,
    pub def: LinkDef,
    pub files: bool,
    pub expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

const COLUMNS: &str =
    "id, workspace_id, tbl_id, view_id, user_id, label, def, files, expires_at, created_at";

fn of(row: &sqlx::postgres::PgRow) -> Option<Share> {
    Some(Share {
        id: row.get("id"),
        workspace_id: row.get("workspace_id"),
        tbl_id: row.get("tbl_id"),
        view_id: row.get("view_id"),
        user_id: row.get("user_id"),
        label: row.get("label"),
        def: serde_json::from_value(row.get("def")).ok()?,
        files: row.get("files"),
        expires_at: row.get("expires_at"),
        created_at: row.get("created_at"),
    })
}

/// The link of the session of `conn`, if it is a valid link session.
pub async fn current(conn: &mut PgConnection) -> Result<Option<Share>, Error> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM meta.public_link WHERE id = (SELECT meta.ctx_link())"
    )))
    .fetch_optional(conn)
    .await
    .map_err(internal)?;
    Ok(row.as_ref().and_then(of))
}

/// The links of a view, newest first. For administrators of the
/// workspace; nobody else sees any.
pub async fn of_view(
    conn: &mut PgConnection,
    workspace: i64,
    view: i64,
) -> Result<Vec<Share>, Error> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM meta.public_link WHERE workspace_id = $1 AND view_id = $2 ORDER BY id DESC"
    )))
    .bind(workspace)
    .bind(view)
    .fetch_all(conn)
    .await
    .map_err(internal)?;
    Ok(rows.iter().filter_map(of).collect())
}

/// One link of a workspace, for its administrators.
pub async fn find(conn: &mut PgConnection, workspace: i64, id: i64) -> Result<Share, Error> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM meta.public_link WHERE workspace_id = $1 AND id = $2"
    )))
    .bind(workspace)
    .bind(id)
    .fetch_optional(conn)
    .await
    .map_err(internal)?;
    row.as_ref()
        .and_then(of)
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "link.not_found"))
}

impl<'a> Records<'a> {
    /// Opens the table of the link of the session of `conn`, as that link:
    /// no role, so no field with a role list and no rule's policy; its rows
    /// are those its own policy lets through. `link.not_found` if the
    /// session is no link of this table.
    pub async fn for_link(
        conn: &mut PgConnection,
        catalog: &'a WorkspaceCatalog,
        share: &Share,
    ) -> Result<Records<'a>, Error> {
        let none = || Error::new(ErrorKind::NotFound, "link.not_found");
        let link: Option<i64> = sqlx::query_scalar("SELECT meta.ctx_link()")
            .fetch_one(&mut *conn)
            .await
            .map_err(internal)?;
        if link != Some(share.id) || catalog.workspace.id != share.workspace_id {
            return Err(none());
        }
        let table = catalog
            .table_by_id(share.tbl_id)
            .filter(|t| t.state == no50kyear_core::catalog::TableState::Active)
            .ok_or_else(none)?;
        Ok(Records {
            catalog,
            table,
            tokens: Vec::new(),
            search: None,
            search_cap: crate::SEARCH_IDS_MAX,
            link_table: Some(table.id),
            automate: false,
            syncing: false,
        })
    }
}

/// Whether a record the link shows holds this document in a file field the
/// link shows. On the link's own transaction: its policy decides about the
/// records. False for a link that shows no files.
pub async fn held(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    share: &Share,
    document: i64,
) -> Result<bool, Error> {
    if !share.files {
        return Ok(false);
    }
    let Some(table) = catalog.table_by_id(share.tbl_id) else {
        return Ok(false);
    };
    for field in share
        .def
        .fields(table, true)
        .into_iter()
        .filter(|f| f.ty.holds_documents())
    {
        let target = no50kyear_query::Target {
            schema: &catalog.workspace.schema_name,
            table,
            catalog: Some(catalog),
        };
        let (sql, bound) = no50kyear_query::select_holding(target, field, document);
        let found = sqlx::query_with(sqlx::AssertSqlSafe(sql), bound)
            .fetch_optional(&mut *conn)
            .await
            .map_err(internal)?;
        if found.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Most records a link gives as data.
pub const DATA_MAX: usize = 10_000;

/// A cell as a link gives it as data: numbers and truth values as such,
/// nothing as null, anything else as the text an export writes.
fn data_value(cell: crate::export::Cell) -> serde_json::Value {
    use crate::export::Cell;
    match cell {
        Cell::Empty => serde_json::Value::Null,
        Cell::Bool(b) => serde_json::Value::Bool(b),
        Cell::Number(n) => n
            .parse::<serde_json::Number>()
            .map_or(serde_json::Value::String(n), serde_json::Value::Number),
        other => serde_json::Value::String(other.text()),
    }
}

impl Records<'_> {
    /// The records of a link as data (release 1.2), read like its page —
    /// its filter, its order, through `page` on the link's own policy —
    /// with the values of `columns`, at most [`DATA_MAX`] records.
    pub async fn link_data(
        &self,
        conn: &mut PgConnection,
        share: &Share,
        columns: &[&no50kyear_core::catalog::Field],
    ) -> Result<Vec<Vec<serde_json::Value>>, Error> {
        let table = self.table();
        let name_of = |id: i64| {
            table
                .fields
                .iter()
                .find(|f| f.id == id)
                .map(|f| f.internal_name.clone())
        };
        let mut keys = share
            .def
            .sort
            .iter()
            .filter_map(|(id, desc)| name_of(*id).map(|n| (n, *desc)));
        let first = keys.next();
        let then: Vec<(String, bool)> = keys.collect();
        let mut rows = Vec::new();
        let mut after = None;
        loop {
            let request = crate::PageRequest {
                sort: first.as_ref().map(|(n, _)| n.clone()),
                descending: first.as_ref().is_some_and(|(_, d)| *d),
                then: then.clone(),
                filter: share.def.filter.clone(),
                after: after.take(),
                limit: 500,
            };
            let page = self.page(conn, &request).await?;
            let named = self
                .export_names(
                    conn,
                    &page.records,
                    columns,
                    no50kyear_core::i18n::Locale::En,
                    chrono_tz::UTC,
                )
                .await?;
            for record in &page.records {
                rows.push(
                    columns
                        .iter()
                        .map(|f| {
                            data_value(self.cell(
                                f,
                                record.value(f.id),
                                &[],
                                &named,
                                no50kyear_core::i18n::Locale::En,
                            ))
                        })
                        .collect(),
                );
                if rows.len() >= DATA_MAX {
                    return Ok(rows);
                }
            }
            match page.next {
                Some(next) => after = Some(next),
                None => return Ok(rows),
            }
        }
    }
}

/// The data of a link as CSV, as an export writes it: a byte order mark,
/// a head of labels, a cell that a spreadsheet would run disarmed.
/// The records of a link as a workbook (release 1.3): one sheet, the
/// head in bold, numbers and truth values typed, text never a formula.
pub fn data_xlsx(head: &[String], rows: &[Vec<serde_json::Value>]) -> Result<Vec<u8>, Error> {
    use rust_xlsxwriter::{Format as Look, Workbook};
    let failed = |e: rust_xlsxwriter::XlsxError| Error::internal(e);
    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    let bold = Look::new().set_bold();
    for (at, name) in head.iter().enumerate() {
        sheet
            .write_string_with_format(0, at as u16, name, &bold)
            .map_err(failed)?;
    }
    for (at, cells) in rows.iter().enumerate() {
        let row = at as u32 + 1;
        for (at, cell) in cells.iter().enumerate() {
            let column = at as u16;
            match cell {
                serde_json::Value::Null => continue,
                // A spreadsheet's numbers are binary; more digits than it holds stay text.
                serde_json::Value::Number(n) => {
                    let text = n.to_string();
                    match text.parse::<f64>() {
                        Ok(value) if text.trim_start_matches('-').len() <= 15 => {
                            sheet.write_number(row, column, value)
                        }
                        _ => sheet.write_string(row, column, &text),
                    }
                }
                serde_json::Value::Bool(b) => sheet.write_boolean(row, column, *b),
                // Written as text whatever it starts with: never a formula.
                serde_json::Value::String(s) => sheet.write_string(row, column, s),
                other => sheet.write_string(row, column, other.to_string()),
            }
            .map_err(failed)?;
        }
    }
    sheet.set_freeze_panes(1, 0).map_err(failed)?;
    workbook.save_to_buffer().map_err(failed)
}

/// The records of a link as CSV (release 1.2): a byte order mark, formulas
/// disarmed, as an export writes it.
pub fn data_csv(head: &[String], rows: &[Vec<serde_json::Value>]) -> Result<Vec<u8>, Error> {
    use crate::export::harmless;
    let mut out = Vec::from("\u{feff}".as_bytes());
    {
        let mut writer = csv::Writer::from_writer(&mut out);
        let head: Vec<String> = head.iter().map(|h| harmless(h)).collect();
        writer.write_record(&head).map_err(Error::internal)?;
        for row in rows {
            let cells: Vec<String> = row
                .iter()
                .map(|v| match v {
                    serde_json::Value::Null => String::new(),
                    serde_json::Value::String(s) => harmless(s),
                    other => other.to_string(),
                })
                .collect();
            writer.write_record(&cells).map_err(Error::internal)?;
        }
        writer.flush().map_err(Error::internal)?;
    }
    Ok(out)
}
