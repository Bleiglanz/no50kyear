// SPDX-License-Identifier: MIT OR Apache-2.0

//! Choices from a table (plan 5.1): a field whose value is a record of
//! another table (or several), chosen among those its source offers — the
//! records of that table as one of its views filters them, and of those the
//! ones that match the record the choice is made for (PROGRESS Q122).
//!
//! What is on offer is read as the caller, under the policies of the source
//! table: a record the caller cannot see is never offered, and a value is
//! written only if it is on offer then (or held already). The field has no
//! foreign key; a record that is deleted later stays as its number.

use crate::links::LINKS_MAX;
use crate::{PageRequest, Records, internal};
use chrono_tz::Tz;
use no50kyear_core::catalog::{Action, Field, TableState};
use no50kyear_core::error::Error;
use no50kyear_core::expr::Ty;
use no50kyear_core::i18n::Locale;
use no50kyear_core::value::Value;
use serde_json::{Value as Json, json};
use sqlx::PgConnection;

/// What a field of this table holds, by internal name: for the record a
/// choice is made for, as it will be.
pub type Here<'h> = &'h (dyn Fn(&str) -> Value + Sync);

impl<'a> Records<'a> {
    /// The table a choice from a table takes its records from, opened for
    /// the caller; None if there is none or the caller may not read it.
    pub fn source_table(&self, field: &Field) -> Option<Records<'a>> {
        if !field.ty.is_dynamic_choice() {
            return None;
        }
        let source = field.settings.source.as_ref()?;
        let table = self.catalog.table(&source.table)?;
        if table.state != TableState::Active {
            return None;
        }
        let target = self.on(table);
        target.may(Action::Read).then_some(target)
    }

    /// The condition the records on offer meet, as an expression on the
    /// source table: the view's filter and the match. None: nothing is on
    /// offer (a view or a field that is not there any more).
    fn source_condition(
        &self,
        field: &Field,
        target: &Records<'a>,
        here: Here,
    ) -> Option<Option<Json>> {
        let source = field.settings.source.as_ref()?;
        let mut parts: Vec<Json> = Vec::new();
        if let Some(view) = &source.view {
            let view = self.catalog.view(target.table.id, view)?;
            parts.extend(view.definition().filter);
        }
        if let Some(matching) = &source.matching {
            let there = target
                .readable()
                .into_iter()
                .find(|f| f.internal_name == matching.there)?;
            self.table.field(&matching.here)?;
            let ty = Ty::of(there.ty)?;
            let value = here(&matching.here);
            let field = json!({"op": "field", "name": there.internal_name});
            parts.push(if value.is_null() {
                json!({"op": "is_empty", "arg": field})
            } else {
                json!({"op": "eq", "left": field, "right": {"op": "lit", "type": ty, "value": value.to_json()}})
            });
        }
        Some(match parts.len() {
            0 => None,
            1 => parts.pop(),
            _ => Some(json!({"op": "and", "args": parts})),
        })
    }

    /// The records a choice from a table offers for a record, with their
    /// labels, in the order of the labels: up to `LINKS_MAX`.
    pub async fn offered_records(
        &self,
        conn: &mut PgConnection,
        field: &Field,
        here: Here<'_>,
        locale: Locale,
        zone: Tz,
    ) -> Result<Vec<(i64, String)>, Error> {
        let Some(target) = self.source_table(field) else {
            return Ok(Vec::new());
        };
        let Some(filter) = self.source_condition(field, &target, here) else {
            return Ok(Vec::new());
        };
        let page = target
            .page(
                conn,
                &PageRequest {
                    sort: None,
                    descending: false,
                    then: Vec::new(),
                    filter,
                    after: None,
                    limit: LINKS_MAX as u32,
                },
            )
            .await?;
        let ids: Vec<i64> = page.records.iter().map(|r| r.id).collect();
        let mut named = target.names(conn, &ids, locale, zone).await?;
        named.sort_by(|a, b| {
            a.1.to_lowercase()
                .cmp(&b.1.to_lowercase())
                .then(a.0.cmp(&b.0))
        });
        Ok(named)
    }

    /// Which of these records are on offer for a record: what the write
    /// of a choice from a table is checked against.
    pub(crate) async fn on_offer(
        &self,
        conn: &mut PgConnection,
        field: &Field,
        here: Here<'_>,
        ids: &[i64],
    ) -> Result<Vec<i64>, Error> {
        let Some(target) = self.source_table(field) else {
            return Ok(Vec::new());
        };
        let Some(filter) = self.source_condition(field, &target, here) else {
            return Ok(Vec::new());
        };
        let condition = match &filter {
            Some(expr) => Some(target.condition(expr)?),
            None => None,
        };
        let condition = target.within_rule(condition)?;
        let (sql, bound) =
            no50kyear_query::select_ids_where(target.target(), condition.as_ref(), ids);
        sqlx::query_scalar_with(sqlx::AssertSqlSafe(sql), bound)
            .fetch_all(conn)
            .await
            .map_err(internal)
    }
}
