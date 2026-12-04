// SPDX-License-Identifier: MIT OR Apache-2.0

//! Links between records: what a linked record is called, finding records
//! to link to, the records that link to one, and the joins of a relation of
//! many to many.
//!
//! Everything here reads and writes the other table as the caller: its
//! rules and its row-level security decide what is seen. A linked record
//! the caller may not see has no label and is shown by its number.

use crate::{Records, forbidden, internal};
use chrono_tz::Tz;
use no50kyear_core::catalog::{
    Action, Field, FieldState, FieldType, RelationKind, RelationSide, Table,
};
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use no50kyear_core::i18n::Locale;
use no50kyear_core::value::{Reading, Value};
use no50kyear_query::{Filter, Part, Side, Sort, Test};
use sqlx::{Acquire, PgConnection, Row};

/// Most linked records a list shows, and most a picker offers, at a time.
pub const LINKS_MAX: u64 = 200;

fn no_link() -> Error {
    Error::new(ErrorKind::NotFound, "field.not_found")
}

impl<'a> Records<'a> {
    /// The same caller on another table of the workspace.
    pub(crate) fn on(&self, table: &'a Table) -> Records<'a> {
        Records {
            catalog: self.catalog,
            table,
            tokens: self.tokens.clone(),
            search: None,
            search_cap: crate::SEARCH_IDS_MAX,
            link_table: self.link_table,
            automate: self.automate,
            syncing: self.syncing && table.id == self.table.id,
        }
    }

    /// The table a link field of this table leads to, opened for the
    /// caller; None if the field is no link or the caller may not read it.
    pub fn linked_table(&self, field: &Field) -> Option<Records<'a>> {
        let link = field.link.as_ref()?;
        let table = self.catalog.table_by_id(link.target_tbl_id)?;
        let target = self.on(table);
        target.may(Action::Read).then_some(target)
    }

    /// The lists of links of this table the caller sees: fields without a
    /// column, whose records live in another table or in a junction.
    pub fn link_lists(&self) -> Vec<&'a Field> {
        self.table
            .fields
            .iter()
            .filter(|f| f.state == FieldState::Active && f.ty == FieldType::LinkMany)
            .filter(|f| {
                self.is_admin()
                    || f.readable_roles
                        .as_ref()
                        .is_none_or(|roles| self.has_one_of(roles))
            })
            .filter(|f| self.linked_table(f).is_some())
            .collect()
    }

    /// What a link field is ordered by: the label of the records it leads
    /// to, as the caller reads it. None for a field that is no link, or
    /// one into a table the caller may not read.
    pub(crate) fn link_order(&self, field: &Field) -> Option<no50kyear_query::Linked<'a>> {
        if field.ty != FieldType::LinkOne {
            return None;
        }
        let target = self.linked_table(field)?;
        let table: &'a Table = target.table;
        Some(no50kyear_query::Linked {
            table: &table.physical_name,
            label: target.display(),
        })
    }

    /// The field that stands for a record of this table, if the caller may read it.
    fn display(&self) -> Option<&'a Field> {
        let display = self.table.display_field()?;
        self.readable()
            .into_iter()
            .find(|f| f.id == display.id && f.physical_column.is_some())
    }

    /// (id, label) of records of this table, for the caller: the value of
    /// the display field as text. A record without one has an empty label.
    async fn named(
        &self,
        conn: &mut PgConnection,
        rows: Vec<no50kyear_query::StoredRow>,
        locale: Locale,
        zone: Tz,
    ) -> Result<Vec<(i64, String)>, Error> {
        let Some(display) = self.display() else {
            return Ok(rows.into_iter().map(|r| (r.id, String::new())).collect());
        };
        let options = if display.ty.has_options() {
            self.options(display, locale.into())
        } else {
            Vec::new()
        };
        let people = if display.ty == FieldType::User {
            self.people(conn).await?
        } else {
            Vec::new()
        };
        let with = Reading {
            locale,
            zone,
            options: &options,
            people: &people,
            links: &[],
            files: &[],
        };
        Ok(rows
            .into_iter()
            .map(|r| {
                let label = r.values.first().map_or(String::new(), |v| v.show(&with));
                (r.id, label)
            })
            .collect())
    }

    fn display_columns(&self) -> Vec<&'a Field> {
        self.display().into_iter().collect()
    }

    /// What the records with these ids are called, for those the caller sees.
    pub async fn names(
        &self,
        conn: &mut PgConnection,
        ids: &[i64],
        locale: Locale,
        zone: Tz,
    ) -> Result<Vec<(i64, String)>, Error> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let fields = self.display_columns();
        let (sql, bound) = no50kyear_query::select_many(self.target(), &fields, ids);
        let rows = sqlx::query_with(sqlx::AssertSqlSafe(sql), bound)
            .fetch_all(&mut *conn)
            .await
            .map_err(internal)?;
        let mut stored = Vec::with_capacity(rows.len());
        for row in &rows {
            stored.push(no50kyear_query::read(row, &fields).map_err(internal)?);
        }
        self.named(conn, stored, locale, zone).await
    }

    /// Records of this table to choose from: those whose label contains
    /// `text` (all, if it is empty or the label is not text), up to `limit`.
    /// With `exact`, those whose label is `text`, whatever the capitals.
    pub async fn choose(
        &self,
        conn: &mut PgConnection,
        text: &str,
        exact: bool,
        limit: u64,
        locale: Locale,
        zone: Tz,
    ) -> Result<Vec<(i64, String)>, Error> {
        let fields = self.display_columns();
        let text = text.trim();
        let by_text = fields
            .first()
            .copied()
            .filter(|f| f.ty.is_text() && !text.is_empty());
        // Without a label that is text there is nothing to compare what was typed with.
        if by_text.is_none() && (exact || (!text.is_empty() && fields.is_empty())) {
            return Ok(Vec::new());
        }
        let filter = by_text.map(|field| Filter {
            field,
            test: if exact { Test::Eq } else { Test::Contains },
            value: Value::Text(text.to_string()),
            ci: true,
        });
        let sort = Sort {
            field: None,
            descending: false,
            linked: None,
        };
        let filter = match &filter {
            Some(filter) => Some(self.compiled_filter(filter)?),
            None => None,
        };
        let (sql, bound) = no50kyear_query::select_page(
            self.target(),
            &fields,
            filter.as_ref(),
            sort,
            Part::WithValue,
            None,
            limit.clamp(1, LINKS_MAX),
        );
        let rows = sqlx::query_with(sqlx::AssertSqlSafe(sql), bound)
            .fetch_all(&mut *conn)
            .await
            .map_err(internal)?;
        let mut stored = Vec::with_capacity(rows.len());
        for row in &rows {
            stored.push(no50kyear_query::read(row, &fields).map_err(internal)?);
        }
        self.named(conn, stored, locale, zone).await
    }

    /// The junction of a list of links that is one side of a relation of
    /// many to many: its name and the side this field is.
    pub(crate) fn junction(&self, field: &Field) -> Option<(&'a str, Side)> {
        let link = field.link.as_ref()?;
        let relation = self.catalog.relation(link.relation_id)?;
        let name = relation.junction_name.as_deref()?;
        (relation.kind == RelationKind::ManyToMany).then_some((
            name,
            match link.side {
                RelationSide::A => Side::A,
                RelationSide::B => Side::B,
            },
        ))
    }

    /// Whether a link field leads from this table to itself and says which
    /// records a record follows: a link to one record, or a list of many
    /// to many (whose side b is its own list). A list that is the other
    /// side of a link to one says which records follow it instead.
    pub fn links_to_itself(&self, field: &Field) -> bool {
        let to_self = field
            .link
            .as_ref()
            .is_some_and(|l| l.target_tbl_id == self.table.id);
        to_self
            && field.tbl_id == self.table.id
            && match field.ty {
                FieldType::LinkOne => field.physical_column.is_some(),
                FieldType::LinkMany => self.is_set(field),
                _ => false,
            }
    }

    /// The joins of a list of many to many for several records of this
    /// table: (record, joined record) pairs, as the caller sees the
    /// junction. Empty for a field that is no such list.
    pub async fn joins(
        &self,
        conn: &mut PgConnection,
        field: &Field,
        ids: &[i64],
    ) -> Result<Vec<(i64, i64)>, Error> {
        let Some((junction, side)) = self.junction(field) else {
            return Ok(Vec::new());
        };
        if ids.is_empty() || !self.link_lists().iter().any(|f| f.id == field.id) {
            return Ok(Vec::new());
        }
        let (sql, bound) = no50kyear_query::junction_pairs(
            &self.catalog.workspace.schema_name,
            junction,
            side,
            ids,
        );
        Ok(sqlx::query_with(sqlx::AssertSqlSafe(sql), bound)
            .fetch_all(&mut *conn)
            .await
            .map_err(internal)?
            .iter()
            .map(|r| (r.get::<i64, _>(0), r.get::<i64, _>(1)))
            .collect())
    }

    /// Whether a list of links is edited as a set (many to many) rather
    /// than through the link fields of the records in it.
    pub fn is_set(&self, field: &Field) -> bool {
        self.junction(field).is_some()
    }

    /// The records a record is linked with through a list of links: the
    /// ones that point at it, or the ones joined with it. Up to `limit`,
    /// with their labels, for those the caller sees.
    pub async fn linked(
        &self,
        conn: &mut PgConnection,
        field: &Field,
        id: i64,
        limit: u64,
        locale: Locale,
        zone: Tz,
    ) -> Result<Vec<(i64, String)>, Error> {
        if field.ty != FieldType::LinkMany || field.tbl_id != self.table.id {
            return Err(no_link());
        }
        let Some(target) = self.linked_table(field) else {
            return Ok(Vec::new());
        };
        let limit = limit.clamp(1, LINKS_MAX);
        if let Some((junction, side)) = self.junction(field) {
            let (sql, bound) = no50kyear_query::junction_select(
                &self.catalog.workspace.schema_name,
                junction,
                side,
                id,
            );
            let ids: Vec<i64> = sqlx::query_with(sqlx::AssertSqlSafe(sql), bound)
                .fetch_all(&mut *conn)
                .await
                .map_err(internal)?
                .iter()
                .map(|r| r.get::<i64, _>(0))
                .take(limit as usize)
                .collect();
            let mut names = target.names(conn, &ids, locale, zone).await?;
            names.sort_by_key(|(id, _)| ids.iter().position(|i| i == id));
            return Ok(names);
        }
        // The other side holds the link: its records that point here.
        let Some(holder) = self
            .catalog
            .other_side(field)
            .filter(|f| f.state == FieldState::Active && f.physical_column.is_some())
        else {
            return Ok(Vec::new());
        };
        if !target.readable().iter().any(|f| f.id == holder.id) {
            return Ok(Vec::new());
        }
        let fields = target.display_columns();
        let filter = Filter {
            field: holder,
            test: Test::Eq,
            value: Value::Link(id),
            ci: false,
        };
        let sort = Sort {
            field: None,
            descending: false,
            linked: None,
        };
        let filter = target.compiled_filter(&filter)?;
        let (sql, bound) = no50kyear_query::select_page(
            target.target(),
            &fields,
            Some(&filter),
            sort,
            Part::WithValue,
            None,
            limit,
        );
        let rows = sqlx::query_with(sqlx::AssertSqlSafe(sql), bound)
            .fetch_all(&mut *conn)
            .await
            .map_err(internal)?;
        let mut stored = Vec::with_capacity(rows.len());
        for row in &rows {
            stored.push(no50kyear_query::read(row, &fields).map_err(internal)?);
        }
        target.named(conn, stored, locale, zone).await
    }

    /// Makes the records joined with a record through a relation of many
    /// to many exactly `wanted`. For whoever may edit this table and sees
    /// the record and every record to be joined; `field.link_missing`
    /// otherwise. Joins are not written to the history.
    pub async fn set_linked(
        &self,
        conn: &mut PgConnection,
        field: &Field,
        id: i64,
        wanted: &[i64],
    ) -> Result<(), Error> {
        if !self.may(Action::Edit) || !self.may_write(field) {
            return Err(forbidden());
        }
        let (Some((junction, side)), Some(target)) =
            (self.junction(field), self.linked_table(field))
        else {
            return Err(no_link());
        };
        if field.tbl_id != self.table.id {
            return Err(no_link());
        }
        // The record itself must be one the caller sees.
        self.get(conn, id).await?;
        let schema = &self.catalog.workspace.schema_name;
        let (sql, bound) = no50kyear_query::junction_select(schema, junction, side, id);
        let current: Vec<i64> = sqlx::query_with(sqlx::AssertSqlSafe(sql), bound)
            .fetch_all(&mut *conn)
            .await
            .map_err(internal)?
            .iter()
            .map(|r| r.get::<i64, _>(0))
            .collect();
        let mut add: Vec<i64> = wanted
            .iter()
            .copied()
            .filter(|w| !current.contains(w))
            .collect();
        add.sort_unstable();
        add.dedup();
        let remove: Vec<i64> = current
            .iter()
            .copied()
            .filter(|c| !wanted.contains(c))
            .collect();
        if !add.is_empty() {
            let (sql, bound) = no50kyear_query::select_many(target.target(), &[], &add);
            let seen = sqlx::query_with(sqlx::AssertSqlSafe(sql), bound)
                .fetch_all(&mut *conn)
                .await
                .map_err(internal)?
                .len();
            if seen != add.len() {
                return Err(Error::not_valid(vec![FieldError::new(
                    field.internal_name.clone(),
                    "field.link_missing",
                )]));
            }
        }
        let mut point = conn.begin().await.map_err(internal)?;
        if !add.is_empty() {
            let (sql, bound) = no50kyear_query::junction_insert(schema, junction, side, id, &add);
            sqlx::query_with(sqlx::AssertSqlSafe(sql), bound)
                .execute(&mut *point)
                .await
                .map_err(|e| self.refused(e))?;
        }
        if !remove.is_empty() {
            let (sql, bound) =
                no50kyear_query::junction_delete(schema, junction, side, id, &remove);
            sqlx::query_with(sqlx::AssertSqlSafe(sql), bound)
                .execute(&mut *point)
                .await
                .map_err(|e| self.refused(e))?;
        }
        point.commit().await.map_err(internal)?;
        Ok(())
    }
}
