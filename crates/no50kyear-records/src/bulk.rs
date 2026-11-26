// SPDX-License-Identifier: MIT OR Apache-2.0

//! Many records at once: one change for everything a view shows, the
//! deletion of chosen records, and the copy of a record.
//!
//! Each of them is the caller doing what the form does, record by record
//! — through `update`, `delete` and `create`, with their checks and the
//! rules of the table — and each is all or nothing: the first record that
//! cannot be done takes the others back.

use crate::{PageRequest, Record, Records, internal};
use chrono_tz::Tz;
use no50kyear_core::catalog::{Action, Field, FieldState, FieldType};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n::Locale;
use no50kyear_core::value::Value;
use sqlx::PgConnection;

/// Most records one such operation touches.
pub const BULK_MAX: usize = 10_000;
/// Most linked records a copy takes along, of one list.
pub const CHILDREN_MAX: u64 = 500;
/// Records read at a time.
const BATCH: u32 = 500;

fn too_many() -> Error {
    Error::new(ErrorKind::TooLarge, "bulk.too_many").param("max", BULK_MAX)
}

/// Runs `work` so that it happened completely or not at all.
macro_rules! all_or_nothing {
    ($conn:expr, $work:expr) => {{
        sqlx::query("SAVEPOINT nx_bulk")
            .execute(&mut *$conn)
            .await
            .map_err(internal)?;
        let done = $work;
        let end = if done.is_ok() {
            "RELEASE SAVEPOINT nx_bulk"
        } else {
            "ROLLBACK TO SAVEPOINT nx_bulk"
        };
        sqlx::query(end)
            .execute(&mut *$conn)
            .await
            .map_err(internal)?;
        done
    }};
}

impl<'a> Records<'a> {
    /// Everything a request selects, read in full: at most [`BULK_MAX`].
    async fn everything(
        &self,
        conn: &mut PgConnection,
        request: &PageRequest,
    ) -> Result<Vec<Record>, Error> {
        let mut request = PageRequest {
            limit: BATCH,
            after: None,
            ..request.clone()
        };
        let mut all = Vec::new();
        loop {
            let page = self.page(conn, &request).await?;
            if all.len() + page.records.len() > BULK_MAX {
                return Err(too_many());
            }
            all.extend(page.records);
            match page.next {
                Some(next) => request.after = Some(next),
                None => return Ok(all),
            }
        }
    }

    /// How many records a request selects; `bulk.too_many` beyond the limit.
    pub async fn count_all(
        &self,
        conn: &mut PgConnection,
        request: &PageRequest,
    ) -> Result<usize, Error> {
        Ok(self.everything(conn, request).await?.len())
    }

    /// Makes the same change to every record a request selects — the
    /// request of a view, with its filter and search. Records that have
    /// the values already are left alone. Returns how many were changed.
    pub async fn update_all(
        &self,
        conn: &mut PgConnection,
        request: &PageRequest,
        changes: &[(String, Value)],
    ) -> Result<usize, Error> {
        let records = self.everything(conn, request).await?;
        all_or_nothing!(conn, {
            let mut changed = 0;
            let mut failed = None;
            for record in &records {
                let differs = changes.iter().any(|(name, value)| {
                    self.table
                        .field(name)
                        .is_none_or(|field| record.value(field.id) != value)
                });
                if !differs {
                    continue;
                }
                match self.update(conn, record.id, record.rev, changes).await {
                    Ok(_) => changed += 1,
                    Err(e) => {
                        failed = Some(e.param("record", record.id));
                        break;
                    }
                }
            }
            match failed {
                Some(e) => Err(e),
                None => Ok(changed),
            }
        })
    }

    /// Deletes these records, whatever their revision: all of them or none.
    pub async fn delete_many(&self, conn: &mut PgConnection, ids: &[i64]) -> Result<usize, Error> {
        if ids.len() > BULK_MAX {
            return Err(too_many());
        }
        all_or_nothing!(conn, {
            let mut failed = None;
            for id in ids {
                if let Err(e) = self.delete(conn, *id, None).await {
                    failed = Some(e.param("record", *id));
                    break;
                }
            }
            match failed {
                Some(e) => Err(e),
                None => Ok(ids.len()),
            }
        })
    }

    /// Deletes every record a request selects — the request of a view,
    /// with its filter and search — if they are as many as the caller
    /// was shown and confirmed (`expected`); `bulk.count_changed`
    /// otherwise. All of them or none.
    pub async fn delete_all(
        &self,
        conn: &mut PgConnection,
        request: &PageRequest,
        expected: usize,
    ) -> Result<usize, Error> {
        let ids: Vec<i64> = self
            .everything(conn, request)
            .await?
            .iter()
            .map(|record| record.id)
            .collect();
        if ids.len() != expected {
            return Err(Error::new(ErrorKind::Conflict, "bulk.count_changed").param("n", ids.len()));
        }
        self.delete_many(conn, &ids).await
    }

    /// What a copy of a record takes over: the values of the fields the
    /// caller may write. Not the unique ones — a copy cannot have them —
    /// and not files, which belong to whoever uploaded them.
    fn copied(&self, record: &Record, instead: Option<(&Field, i64)>) -> Vec<(String, Value)> {
        self.table
            .fields
            .iter()
            .filter(|f| f.state == FieldState::Active && f.physical_column.is_some())
            .filter(|f| !f.unique_values && !matches!(f.ty, FieldType::File | FieldType::Files))
            .filter(|f| self.may_write(f))
            .filter_map(|f| {
                let value = match instead {
                    Some((link, to)) if link.id == f.id => Value::Link(to),
                    _ => record.value(f.id).clone(),
                };
                (!value.is_null()).then(|| (f.internal_name.clone(), value))
            })
            .collect()
    }

    /// Makes a copy of a record. With `with_lists` the copy also gets what
    /// the lists of the record hold: the records joined with it are joined
    /// with the copy, and the records that link to it are copied and link
    /// to the copy (one level; at most [`CHILDREN_MAX`] of a list).
    pub async fn duplicate(
        &self,
        conn: &mut PgConnection,
        id: i64,
        with_lists: bool,
        locale: Locale,
        zone: Tz,
    ) -> Result<Record, Error> {
        if !self.may(Action::Create) {
            return Err(Error::new(ErrorKind::Forbidden, "record.forbidden"));
        }
        let original = self.get(conn, id).await?;
        all_or_nothing!(conn, {
            async {
                let copy = self.create(conn, &self.copied(&original, None)).await?;
                if !with_lists {
                    return Ok(copy);
                }
                for list in self.link_lists() {
                    let held = self
                        .linked(conn, list, id, CHILDREN_MAX, locale, zone)
                        .await?;
                    let ids: Vec<i64> = held.iter().map(|(id, _)| *id).collect();
                    if ids.is_empty() {
                        continue;
                    }
                    if self.is_set(list) {
                        if self.may_write(list) {
                            self.set_linked(conn, list, copy.id, &ids).await?;
                        }
                        continue;
                    }
                    // The other table's link to this one: the field of the same relation.
                    let (Some(children), Some(relation)) = (
                        self.linked_table(list),
                        list.link.as_ref().map(|l| l.relation_id),
                    ) else {
                        continue;
                    };
                    let Some(link) = children.table.fields.iter().find(|f| {
                        f.ty == FieldType::LinkOne
                            && f.state == FieldState::Active
                            && f.link.as_ref().is_some_and(|l| l.relation_id == relation)
                    }) else {
                        continue;
                    };
                    if !children.may(Action::Create) || !children.may_write(link) {
                        continue;
                    }
                    for child in ids {
                        let child = children.get(conn, child).await?;
                        children
                            .create(conn, &children.copied(&child, Some((link, copy.id))))
                            .await?;
                    }
                }
                Ok::<_, Error>(copy)
            }
            .await
        })
    }
}
