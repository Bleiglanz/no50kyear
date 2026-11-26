// SPDX-License-Identifier: MIT OR Apache-2.0

//! The order of the cards of a board (plan 3.2), kept per view (PROGRESS
//! Q20). Every table has the column `pos`: an object that holds, under the
//! internal name of a view, where the record stands on that view's board.
//! A record without an entry stands by its id, so nothing has to be
//! numbered before the first move. A move puts the record between its new
//! neighbours — half way between their places.
//!
//! Moving a card is a change of the record for the rules (who may not
//! edit it may not move it), but not for its history or its revision.

use crate::{Action, Record, Records, forbidden, internal};
use no50kyear_core::{Error, ErrorKind};
use sqlx::{Acquire, PgConnection, Row};

impl Records<'_> {
    /// Up to `limit` records the filter leaves, in the order of the board
    /// of the view with this internal name.
    pub async fn placed(
        &self,
        conn: &mut PgConnection,
        view: &str,
        filter: Option<&serde_json::Value>,
        limit: u64,
    ) -> Result<Vec<Record>, Error> {
        let fields = self.readable();
        let filter = match filter {
            Some(expr) => Some(self.condition(expr)?),
            None => None,
        };
        let filter = self.within_rule(filter)?;
        let (sql, values) =
            no50kyear_query::select_placed(self.target(), view, &fields, filter.as_ref(), limit);
        let rows = sqlx::query_with(sqlx::AssertSqlSafe(sql), values)
            .fetch_all(conn)
            .await
            .map_err(internal)?;
        let mut records = Vec::with_capacity(rows.len());
        for row in &rows {
            records.push(Self::record(
                &fields,
                no50kyear_query::read(row, &fields).map_err(internal)?,
            ));
        }
        Ok(records)
    }

    /// Puts a record among the records `column` leaves (the cards of one
    /// column of a board): behind the record `after`, or in front of all
    /// of them. An `after` that is not in the column (someone moved it
    /// meanwhile) counts as "in front".
    pub async fn place(
        &self,
        conn: &mut PgConnection,
        view: &str,
        id: i64,
        column: Option<&serde_json::Value>,
        after: Option<i64>,
    ) -> Result<(), Error> {
        if !self.may(Action::Edit) {
            return Err(forbidden());
        }
        let filter = match column {
            Some(expr) => Some(self.condition(expr)?),
            None => None,
        };
        let filter = self.within_rule(filter)?;
        let filter = filter.as_ref();
        let target = self.target();
        let mut one = async |built: no50kyear_query::Built| -> Result<Option<f64>, Error> {
            let (sql, values) = built;
            let row = sqlx::query_with(sqlx::AssertSqlSafe(sql), values)
                .fetch_optional(&mut *conn)
                .await
                .map_err(internal)?;
            Ok(row.map(|r| r.get::<f64, _>("place")))
        };
        let before = match after.filter(|a| *a != id) {
            Some(a) => one(no50kyear_query::select_place(target, view, filter, a))
                .await?
                .map(|place| (place, a)),
            None => None,
        };
        let next = one(no50kyear_query::select_place_next(
            target, view, filter, id, before,
        ))
        .await?;
        let place = match (before, next) {
            (Some((b, _)), Some(n)) => b + (n - b) / 2.0,
            (Some((b, _)), None) => b + 1.0,
            (None, Some(n)) => n - 1.0,
            // Alone in its column: where it stands does not matter.
            (None, None) => return Ok(()),
        };
        let (sql, values) = no50kyear_query::set_place(target, view, id, place);
        let mut point = conn.begin().await.map_err(internal)?;
        let done: Option<i64> = sqlx::query_scalar_with(sqlx::AssertSqlSafe(sql), values)
            .fetch_optional(&mut *point)
            .await
            .map_err(|e| self.refused(e))?;
        point.commit().await.map_err(internal)?;
        match done {
            Some(_) => Ok(()),
            // The rules of the table do not let the caller change this record.
            None => Err(Error::new(ErrorKind::Forbidden, "record.forbidden")),
        }
    }
    /// A view of this table got another internal name: the places of its
    /// board go with it. For the caller's records; an administrator sees all.
    pub(crate) async fn rename_places(
        &self,
        conn: &mut PgConnection,
        from: &str,
        to: &str,
    ) -> Result<(), Error> {
        let (sql, values) = no50kyear_query::rename_places(self.target(), from, to);
        sqlx::query_with(sqlx::AssertSqlSafe(sql), values)
            .execute(conn)
            .await
            .map_err(internal)?;
        Ok(())
    }
}
