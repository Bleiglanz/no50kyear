// SPDX-License-Identifier: MIT OR Apache-2.0

//! The history of a record: who changed which field when, from what to
//! what, and putting an earlier value back.
//!
//! The rows are written by the trigger `meta.record_history` of every user
//! table into the history table of the workspace. They are read through
//! the request transaction: a policy per table shows the history of the
//! records the caller can read (and, to administrators, of deleted ones).

use crate::{Record, Records};
use chrono::{DateTime, Utc};
use no50kyear_core::catalog::{Action, Field, FieldType, WorkspaceCatalog};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::value::Value;
use sqlx::{PgConnection, Row};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Created,
    Changed,
    Deleted,
}

/// One field in one entry of the history.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldChange {
    pub field_id: i64,
    /// `Null` for a record that was just created.
    pub old: Value,
    /// `Null` for a record that was deleted.
    pub new: Value,
}

/// One entry: one statement that created, changed or deleted the record.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Identifies the entry within the workspace; grows with time.
    pub seq: i64,
    pub at: DateTime<Utc>,
    pub by: Option<Uuid>,
    /// Display name of `by`, if that user is still a member.
    pub by_name: Option<String>,
    pub op: Op,
    /// The fields the caller may read, in the order of the table.
    pub fields: Vec<FieldChange>,
}

fn internal(e: sqlx::Error) -> Error {
    Error::internal(e)
}

/// The seconds of an interval as PostgreSQL writes it in its default
/// style: `01:30:00`, `-00:10:00`, `1000:00:00` (a duration has no days).
fn interval_seconds(text: &str) -> Option<i64> {
    let (negative, rest) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let mut parts = rest.split(':');
    let h: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let s: f64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let all = h * 3600 + m * 60 + s.round() as i64;
    Some(if negative { -all } else { all })
}

/// An appointment as PostgreSQL writes a range of instants:
/// `["2026-07-15 14:00:00+02","2026-07-15 15:30:00+02")`.
fn range_of(text: &str) -> Option<Value> {
    let inner = text.strip_prefix('[')?.strip_suffix(')')?;
    let (start, end) = inner.split_once(',')?;
    let instant = |t: &str| {
        DateTime::parse_from_str(t.trim().trim_matches('"'), "%Y-%m-%d %H:%M:%S%.f%#z")
            .ok()
            .map(|t| t.to_utc())
    };
    no50kyear_core::value::span(instant(start)?, instant(end)?).ok()
}

/// A value as the trigger wrote it (text, instants in UTC) as a value of
/// the field's type. What cannot be read (a field whose type changed
/// since) is shown as text.
fn stored(ty: FieldType, text: Option<&str>) -> Value {
    let Some(text) = text else {
        return Value::Null;
    };
    let read = match ty {
        FieldType::Number => Some(Value::Number(text.to_string())),
        FieldType::Bool => match text {
            "true" => Some(Value::Bool(true)),
            "false" => Some(Value::Bool(false)),
            _ => None,
        },
        FieldType::Date => text.parse().ok().map(Value::Date),
        FieldType::Time => text.parse().ok().map(Value::Time),
        FieldType::Datetime => DateTime::parse_from_rfc3339(text)
            .ok()
            .map(|t| Value::Instant(t.to_utc())),
        FieldType::Choice => text.parse().ok().map(Value::Choice),
        // An array as the trigger writes it, `[3, 12]`, or as PostgreSQL does, `{3,12}`.
        FieldType::MultiChoice => text
            .strip_prefix(['[', '{'])
            .and_then(|t| t.strip_suffix([']', '}']))
            .and_then(|inner| {
                inner
                    .split(',')
                    .map(|id| id.trim().parse::<i32>().ok())
                    .collect::<Option<Vec<i32>>>()
            })
            .and_then(|ids| no50kyear_core::value::choices(ids).ok())
            .filter(|v| !v.is_null()),
        FieldType::User => text.parse().ok().map(Value::User),
        FieldType::LinkOne | FieldType::DynamicChoice => text.parse().ok().map(Value::Link),
        FieldType::DynamicMultiChoice => files_of_array(text).and_then(|v| match v {
            Value::Files(ids) => no50kyear_core::value::records(ids).ok(),
            _ => None,
        }),
        FieldType::File | FieldType::Signature => text.parse().ok().map(Value::File),
        FieldType::Files => files_of_array(text),
        FieldType::Duration => interval_seconds(text).map(Value::Duration),
        FieldType::Appointment => range_of(text),
        // The trigger writes the row value as JSON.
        FieldType::Location => serde_json::from_str(text)
            .ok()
            .and_then(|json| Value::from_json(ty, &json).ok())
            .filter(|v| !v.is_null()),
        _ => None,
    };
    read.filter(|v| v.check(ty).is_ok())
        .unwrap_or_else(|| Value::Text(text.to_string()))
}

impl<'a> Records<'a> {
    pub(crate) fn history_schema(&self) -> &'a str {
        &self.catalog.workspace.schema_name
    }

    /// The entries about one record, newest first. `record.not_found` if
    /// the caller sees neither the record nor, as an administrator, the
    /// history of a deleted one.
    pub async fn history(
        &self,
        conn: &mut PgConnection,
        id: i64,
        limit: i64,
    ) -> Result<Vec<Entry>, Error> {
        // The schema name is `ws_<n>` from the catalog, which checked it.
        let sql = format!(
            "SELECT h.seq, h.at, h.\"by\", h.op, h.diff, \
                    (SELECT m.display_name FROM meta.workspace_members($1) m WHERE m.user_id = h.\"by\") AS by_name \
             FROM {}.history h WHERE h.tbl = $2 AND h.rec_id = $3 ORDER BY h.seq DESC LIMIT $4",
            self.history_schema()
        );
        let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(self.catalog.workspace.id)
            .bind(self.table.id)
            .bind(id)
            .bind(limit.clamp(1, 500))
            .fetch_all(conn)
            .await
            .map_err(internal)?;
        if rows.is_empty() {
            return Err(Error::new(ErrorKind::NotFound, "record.not_found").param("record", id));
        }
        let readable = self.readable_including_trashed();
        Ok(rows.iter().map(|row| self.entry(row, &readable)).collect())
    }

    /// One row of the history table as an entry, with the fields of
    /// `readable` only.
    fn entry(&self, row: &sqlx::postgres::PgRow, readable: &[&'a Field]) -> Entry {
        let op = match row.get::<String, _>("op").as_str() {
            "insert" => Op::Created,
            "delete" => Op::Deleted,
            _ => Op::Changed,
        };
        let diff: serde_json::Value = row.get("diff");
        let text = |v: &serde_json::Value| v.as_str().map(String::from);
        let mut fields = Vec::new();
        for field in readable {
            let column = field.physical_column.as_deref().unwrap_or_default();
            // A trashed field's column was renamed; the history has the name it had.
            let column = column.strip_prefix("_trash_").unwrap_or(column);
            let Some(entry) = diff.get(column) else {
                continue;
            };
            let (old, new) = match (op, entry) {
                (Op::Changed, serde_json::Value::Array(pair)) if pair.len() == 2 => {
                    (text(&pair[0]), text(&pair[1]))
                }
                (Op::Created, value) => (None, text(value)),
                (Op::Deleted, value) => (text(value), None),
                _ => continue,
            };
            fields.push(FieldChange {
                field_id: field.id,
                old: stored(field.ty, old.as_deref()),
                new: stored(field.ty, new.as_deref()),
            });
        }
        Entry {
            seq: row.get("seq"),
            at: row.get("at"),
            by: row.get("by"),
            by_name: row.get("by_name"),
            op,
            fields,
        }
    }

    /// The fields whose history the caller may read: the readable ones,
    /// and those in the trash, whose old values are still history.
    fn readable_including_trashed(&self) -> Vec<&'a Field> {
        let readable = self.readable();
        self.table
            .fields
            .iter()
            .filter(|f| f.physical_column.is_some())
            .filter(|f| {
                readable.iter().any(|r| r.id == f.id)
                    || (f.state == no50kyear_core::catalog::FieldState::Trash
                        && (self.is_admin()
                            || f.readable_roles
                                .as_ref()
                                .is_none_or(|roles| self.has_one_of(roles))))
            })
            .collect()
    }

    /// Puts back the value a field had before the entry `seq` changed it.
    /// This is an ordinary update: it needs the current revision and the
    /// right to edit, is validated like one, and makes a new entry.
    /// `history.nothing_to_restore` if that entry did not change the field.
    pub async fn restore(
        &self,
        conn: &mut PgConnection,
        id: i64,
        rev: i64,
        seq: i64,
        field: &str,
    ) -> Result<Record, Error> {
        if !self.may(Action::Edit) {
            return Err(Error::new(ErrorKind::Forbidden, "record.forbidden"));
        }
        let nothing = || Error::new(ErrorKind::NotFound, "history.nothing_to_restore");
        let target = self.table.field(field).ok_or_else(nothing)?;
        let entries = self.history(conn, id, 500).await?;
        let old = entries
            .iter()
            .find(|e| e.seq == seq && e.op == Op::Changed)
            .and_then(|e| e.fields.iter().find(|f| f.field_id == target.id))
            .map(|f| f.old.clone())
            .ok_or_else(nothing)?;
        self.update(conn, id, rev, &[(field.to_string(), old)])
            .await
    }

    /// Brings a deleted record back as a new record (release 1.2): the
    /// values its deletion entry kept, of the fields the caller may write
    /// that are still there with their type, through [`Self::create`] — so
    /// the rules, the checks and the automations decide as for any new
    /// record, and its history begins anew. A link to a record the caller
    /// does not find is left out; lists of links were never in the entry.
    /// `record.not_found` unless the caller sees the history of the
    /// deleted record (administrators: the history policy), and
    /// `history.not_deleted` if the record is there or its last entry is no
    /// deletion. Each call makes a record.
    pub async fn restore_deleted(&self, conn: &mut PgConnection, id: i64) -> Result<Record, Error> {
        if !self.may(Action::Create) {
            return Err(Error::new(ErrorKind::Forbidden, "record.forbidden"));
        }
        let entries = self.history(conn, id, 1).await?;
        let deleted = entries
            .first()
            .filter(|e| e.op == Op::Deleted)
            .ok_or_else(|| Error::new(ErrorKind::Conflict, "history.not_deleted"))?;
        if self.find(conn, id).await?.is_some() {
            return Err(Error::new(ErrorKind::Conflict, "history.not_deleted"));
        }
        let mut values = Vec::new();
        for change in &deleted.fields {
            let Some(field) = self.table.fields.iter().find(|f| {
                f.id == change.field_id && f.state == no50kyear_core::catalog::FieldState::Active
            }) else {
                continue;
            };
            if change.old.is_null() || !self.may_write(field) || change.old.check(field.ty).is_err()
            {
                continue;
            }
            if let (FieldType::LinkOne, Value::Link(target)) = (field.ty, &change.old) {
                let there = match field
                    .link
                    .as_ref()
                    .and_then(|l| self.catalog.table_by_id(l.target_tbl_id))
                {
                    Some(table) => Records::open(conn, self.catalog, &table.internal_name)
                        .await?
                        .find(conn, *target)
                        .await?
                        .is_some(),
                    None => false,
                };
                if !there {
                    continue;
                }
            }
            values.push((field.internal_name.clone(), change.old.clone()));
        }
        self.create(conn, &values).await
    }
}

/// The documents of a field for several files, from an array as the
/// trigger writes it, `[3, 12]`, or as PostgreSQL does, `{3,12}`.
fn files_of_array(text: &str) -> Option<Value> {
    let inner = text
        .strip_prefix(['[', '{'])
        .and_then(|t| t.strip_suffix([']', '}']))?;
    let ids = inner
        .split(',')
        .map(|id| id.trim().parse::<i64>().ok())
        .collect::<Option<Vec<i64>>>()?;
    no50kyear_core::value::files(ids)
        .ok()
        .filter(|v| !v.is_null())
}

/// What the history of a workspace is narrowed to.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scope {
    /// Internal name of one table.
    pub table: Option<String>,
    /// Changes made by this user.
    pub by: Option<Uuid>,
    /// Changes from this moment on, and before that one.
    pub from: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    /// `Changes::next` of the page before.
    pub after: Option<String>,
}

/// An entry of the history of a workspace: what happened to which record.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub table_id: i64,
    pub record: i64,
    /// What the record is called now, if the caller sees it; a record that
    /// is gone, or has no label, is its number.
    pub label: Option<String>,
    pub entry: Entry,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Changes {
    pub changes: Vec<Change>,
    /// Where the next page starts; None after the last entry.
    pub next: Option<String>,
}

/// The history of a workspace, newest first: the entries about the
/// records the caller may read (and, for an administrator, about deleted
/// ones) in the tables and apps that are open to them, each with the
/// fields they may read. An entry of which nothing is left is left out.
///
/// The rows are read as the caller: the policy each table put on the
/// history decides. `locale` and `zone` are for the labels of the records.
pub async fn workspace_history(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    scope: &Scope,
    limit: i64,
    locale: no50kyear_core::i18n::Locale,
    zone: chrono_tz::Tz,
) -> Result<Changes, Error> {
    let bad = || Error::new(ErrorKind::BadRequest, "request.not_valid");
    let tokens: Option<Vec<String>> = sqlx::query_scalar("SELECT meta.ctx_roles($1)")
        .bind(catalog.workspace.id)
        .fetch_one(&mut *conn)
        .await
        .map_err(internal)?;
    let Some(tokens) = tokens else {
        return Err(Error::new(ErrorKind::NotFound, "workspace.not_found")
            .param("workspace", catalog.workspace.id));
    };
    // The tables whose history is the caller's to read. Tables in the trash
    // keep their history, for those who could read them.
    let open: Vec<Records> = catalog
        .tables()
        .iter()
        .filter(|t| {
            catalog
                .apps()
                .iter()
                .find(|a| a.id == t.app_id)
                .is_some_and(|a| a.visible_to(&tokens))
        })
        .map(|table| Records {
            catalog,
            table,
            tokens: tokens.clone(),
            search: None,
            search_cap: crate::SEARCH_IDS_MAX,
            link_table: None,
            automate: true,
            syncing: false,
        })
        .filter(|records| records.may(no50kyear_core::catalog::Action::Read))
        .filter(|records| {
            scope
                .table
                .as_deref()
                .is_none_or(|name| records.table.internal_name == name)
        })
        .collect();
    if scope.table.is_some() && open.is_empty() {
        return Err(Error::new(ErrorKind::NotFound, "table.not_found")
            .param("table", scope.table.clone().unwrap_or_default()));
    }
    // The cursor: the moment and the number of the last entry of the page before.
    let after = match scope.after.as_deref().filter(|a| !a.is_empty()) {
        None => None,
        Some(cursor) => {
            let (at, seq) = cursor.split_once('_').ok_or_else(bad)?;
            let at = DateTime::parse_from_rfc3339(at)
                .map_err(|_| bad())?
                .to_utc();
            Some((at, seq.parse::<i64>().map_err(|_| bad())?))
        }
    };
    let limit = limit.clamp(1, 200);
    let ids: Vec<i64> = open.iter().map(|r| r.table.id).collect();
    // The schema name is `ws_<n>` from the catalog, which checked it.
    let sql = format!(
        "SELECT h.seq, h.at, h.\"by\", h.op, h.diff, h.tbl, h.rec_id, \
                (SELECT m.display_name FROM meta.workspace_members($1) m WHERE m.user_id = h.\"by\") AS by_name \
         FROM {}.history h \
         WHERE h.tbl = ANY ($2) AND ($3::uuid IS NULL OR h.\"by\" = $3) \
           AND ($4::timestamptz IS NULL OR h.at >= $4) AND ($5::timestamptz IS NULL OR h.at < $5) \
           AND ($6::timestamptz IS NULL OR (h.at, h.seq) < ($6, $7)) \
         ORDER BY h.at DESC, h.seq DESC LIMIT $8",
        catalog.workspace.schema_name
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(catalog.workspace.id)
        .bind(&ids)
        .bind(scope.by)
        .bind(scope.from)
        .bind(scope.until)
        .bind(after.map(|(at, _)| at))
        .bind(after.map_or(0, |(_, seq)| seq))
        .bind(limit + 1)
        .fetch_all(&mut *conn)
        .await
        .map_err(internal)?;
    let more = rows.len() as i64 > limit;
    let mut changes = Vec::new();
    let mut last = None;
    for row in rows.iter().take(limit as usize) {
        let table_id: i64 = row.get("tbl");
        let Some(records) = open.iter().find(|r| r.table.id == table_id) else {
            continue;
        };
        let entry = records.entry(row, &records.readable_including_trashed());
        last = Some((entry.at, entry.seq));
        // A change of fields the caller does not read tells them nothing.
        if entry.fields.is_empty() && entry.op == Op::Changed {
            continue;
        }
        changes.push(Change {
            table_id,
            record: row.get("rec_id"),
            label: None,
            entry,
        });
    }
    // What the records are called now.
    for records in &open {
        let mut wanted: Vec<i64> = changes
            .iter()
            .filter(|c| c.table_id == records.table.id)
            .map(|c| c.record)
            .collect();
        wanted.sort_unstable();
        wanted.dedup();
        if wanted.is_empty() || records.table.state != no50kyear_core::catalog::TableState::Active {
            continue;
        }
        let names = records.names(conn, &wanted, locale, zone).await?;
        for change in changes
            .iter_mut()
            .filter(|c| c.table_id == records.table.id)
        {
            change.label = names
                .iter()
                .find(|(id, label)| *id == change.record && !label.is_empty())
                .map(|(_, label)| label.clone());
        }
    }
    Ok(Changes {
        changes,
        next: last.filter(|_| more).map(|(at, seq)| {
            format!(
                "{}_{seq}",
                at.to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
            )
        }),
    })
}
