// SPDX-License-Identifier: MIT OR Apache-2.0

//! Print layouts of a table (plan 3.7): made, changed and deleted by the
//! administrators of the workspace, like views and form layouts, and the
//! data step of printing — a record and its lists read **as the caller**,
//! through `get` and `page`, and written as text in the caller's language.
//! A layout names fields; what of them is printed is what the caller may
//! read. Making the PDF of that data is `no50kyear-pdf`'s.

use crate::{PageRequest, Record, Records, forbidden, internal};
use chrono::NaiveDate;
use chrono_tz::Tz;
use no50kyear_core::catalog::{
    Action, Aggregate, Field, FieldState, FieldType, PrintLayout, VIEW_SORT_MAX,
    internal_name_from, is_internal_name, is_role_token,
};
use no50kyear_core::document::encode;
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use no50kyear_core::i18n::Locale;
use no50kyear_core::print::{
    BLOCKS_MAX, COLUMNS_MAX, Data, LIST_COLUMNS_MAX, LIST_ROWS_MAX, List, PrintBlock, PrintDef,
    Shown, TEXT_MAX, placeholders,
};
use no50kyear_core::value::{Person, Reading, Value};
use serde_json::json;
use sqlx::{PgConnection, Row};
use std::collections::HashMap;

/// Most print layouts a table can have.
pub const PRINTS_MAX: i64 = 50;
/// Records of a list read at a time.
const BATCH: u32 = 500;

/// What a print layout is made or changed with.
#[derive(Debug, Clone, Default)]
pub struct PrintInput {
    pub name: String,
    /// Empty: made from the name (for a new layout) or left as it is.
    pub internal_name: String,
    /// Who may print with it: none, whoever reads the table; an empty
    /// list, administrators only.
    pub roles: Option<Vec<String>>,
    pub def: PrintDef,
}

/// A picture the layout shows: the field, and the document of the record
/// that is printed in it. Its content is read by whoever holds the store.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub field: String,
    pub document: i64,
}

fn no_print() -> Error {
    Error::new(ErrorKind::NotFound, "print.not_found")
}

fn bad(problem: FieldError) -> Error {
    Error::not_valid(vec![problem])
}

/// Whether a picture of this content type can be printed.
pub fn printable_picture(content_type: &str) -> bool {
    matches!(
        content_type,
        "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/svg+xml"
    )
}

/// A role list of a definition (a print layout, a page): tokens of the
/// base roles or of custom roles of the workspace's organization, sorted.
pub(crate) async fn checked_roles(
    conn: &mut PgConnection,
    workspace: i64,
    roles: Option<&[String]>,
) -> Result<Option<Vec<String>>, Error> {
    let Some(roles) = roles else { return Ok(None) };
    let not_valid = || bad(FieldError::new("roles", "rule.role_not_valid"));
    if roles.iter().any(|r| !is_role_token(r)) {
        return Err(not_valid());
    }
    let mut roles = roles.to_vec();
    roles.sort();
    roles.dedup();
    let custom: Vec<i64> = roles
        .iter()
        .filter_map(|r| r.strip_prefix('r')?.parse().ok())
        .collect();
    let known: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM meta.role r JOIN meta.workspace w ON w.organization_id = r.organization_id \
         WHERE w.id = $1 AND r.id = ANY ($2)",
    )
    .bind(workspace)
    .bind(&custom)
    .fetch_one(&mut *conn)
    .await
    .map_err(internal)?;
    if known != custom.len() as i64 {
        return Err(not_valid());
    }
    Ok(Some(roles))
}

impl<'a> Records<'a> {
    fn active(&self, name: &str) -> Option<&'a Field> {
        self.table
            .fields
            .iter()
            .find(|f| f.internal_name == name && f.state == FieldState::Active)
    }

    /// Whether a layout holds together for this table: its sizes, and that
    /// every field it names is there and fits the block that names it.
    pub fn check_print(&self, def: &PrintDef) -> Result<(), Error> {
        let size = || bad(FieldError::new("layout", "print.size_not_valid"));
        let p = &def.page;
        if p.margin.iter().any(|m| *m > 100)
            || p.header > 100
            || p.footer > 100
            || !(6..=24).contains(&p.size)
            || def.blocks().count() > BLOCKS_MAX
        {
            return Err(size());
        }
        let unknown =
            |name: &str| bad(FieldError::new("layout", "print.field_unknown").param("field", name));
        let unfit = |name: &str| {
            bad(FieldError::new("layout", "print.field_not_for_block").param("field", name))
        };
        let text_ok = |t: &str| {
            t.chars().count() <= TEXT_MAX && !t.chars().any(|c| c.is_control() && c != '\n')
        };
        for part in no50kyear_core::print::Part::ALL {
            for block in def.part(part) {
                if let PrintBlock::Columns { columns } = block {
                    if columns.is_empty() || columns.len() > COLUMNS_MAX {
                        return Err(size());
                    }
                    for inner in columns.iter().flatten() {
                        if matches!(
                            inner,
                            PrintBlock::Columns { .. }
                                | PrintBlock::List { .. }
                                | PrintBlock::PageBreak
                        ) {
                            return Err(bad(FieldError::new("layout", "print.block_not_here")));
                        }
                    }
                }
                // A list breaks over pages; a header or footer does not.
                if part != no50kyear_core::print::Part::Body
                    && matches!(block, PrintBlock::List { .. } | PrintBlock::PageBreak)
                {
                    return Err(bad(FieldError::new("layout", "print.block_not_here")));
                }
            }
        }
        // Placed blocks: of a kind that has one size, inside their part.
        if !no50kyear_core::print::GRIDS.contains(&p.grid) {
            return Err(size());
        }
        for placed in &def.placed {
            if !placed.block.placeable() {
                return Err(bad(FieldError::new("layout", "print.block_not_placeable")));
            }
            let (width, height) = p.area(placed.part);
            if placed.width < 5
                || placed.height.is_some_and(|h| h < 3)
                || placed.x + placed.width > width
                || placed.bottom() > height
            {
                return Err(bad(FieldError::new("layout", "print.place_not_valid")));
            }
        }
        for block in def.blocks() {
            match block {
                PrintBlock::Text {
                    text, other, size, ..
                } => {
                    if text.trim().is_empty()
                        || !text_ok(text)
                        || other
                            .iter()
                            .any(|(lang, t)| Locale::from_code(lang).is_none() || !text_ok(t))
                        || size.is_some_and(|s| !(6..=48).contains(&s))
                    {
                        return Err(bad(FieldError::new("layout", "print.text_not_valid")));
                    }
                    for t in std::iter::once(text).chain(other.values()) {
                        for name in placeholders(t) {
                            let field = self.active(&name).ok_or_else(|| unknown(&name))?;
                            if field.physical_column.is_none() {
                                return Err(unfit(&name));
                            }
                        }
                    }
                }
                PrintBlock::Fields { fields, columns } => {
                    if fields.is_empty() || !(1..=4).contains(columns) || fields.len() > 100 {
                        return Err(size());
                    }
                    for name in fields {
                        let field = self.active(name).ok_or_else(|| unknown(name))?;
                        if field.physical_column.is_none() {
                            return Err(unfit(name));
                        }
                    }
                }
                PrintBlock::Image { field, width, .. } => {
                    let f = self.active(field).ok_or_else(|| unknown(field))?;
                    if !f.ty.holds_documents() {
                        return Err(unfit(field));
                    }
                    if !(5..=300).contains(width) {
                        return Err(size());
                    }
                }
                PrintBlock::List {
                    field,
                    columns,
                    filter,
                    sort,
                } => self.check_list(field, columns, filter.as_ref(), sort)?,
                PrintBlock::Spacer { height } => {
                    if *height > 200 {
                        return Err(size());
                    }
                }
                PrintBlock::Columns { .. }
                | PrintBlock::PageBreak
                | PrintBlock::PageNumber { .. } => {}
            }
        }
        Ok(())
    }

    fn check_list(
        &self,
        name: &str,
        columns: &[no50kyear_core::print::PrintColumn],
        filter: Option<&serde_json::Value>,
        sort: &[no50kyear_core::catalog::ViewSort],
    ) -> Result<(), Error> {
        let field = self.active(name).ok_or_else(|| {
            bad(FieldError::new("layout", "print.field_unknown").param("field", name))
        })?;
        let not_valid =
            || bad(FieldError::new("layout", "print.list_not_valid").param("field", name));
        if field.ty != FieldType::LinkMany {
            return Err(bad(
                FieldError::new("layout", "print.field_not_for_block").param("field", name)
            ));
        }
        let link = field.link.as_ref().ok_or_else(not_valid)?;
        let table = self
            .catalog
            .table_by_id(link.target_tbl_id)
            .ok_or_else(not_valid)?;
        let target = self.on(table);
        if columns.is_empty() || columns.len() > LIST_COLUMNS_MAX || sort.len() > VIEW_SORT_MAX {
            return Err(not_valid());
        }
        for column in columns {
            let f = target.active(&column.field).ok_or_else(not_valid)?;
            if f.physical_column.is_none()
                || !(1..=12).contains(&column.width)
                || column.total.is_some_and(|a| !a.fits(f.ty))
            {
                return Err(not_valid());
            }
        }
        // A list of a relation of many to many is printed in its order: its
        // records are found by id, which a condition cannot name.
        if self.is_set(field) && (filter.is_some() || !sort.is_empty()) {
            return Err(bad(FieldError::new(
                "layout",
                "print.list_order_not_for_set",
            )
            .param("field", name)));
        }
        if let Some(filter) = filter
            && target.condition(filter).is_err()
        {
            return Err(not_valid());
        }
        for key in sort {
            let f = target.active(&key.field).ok_or_else(not_valid)?;
            if !crate::sortable(f.ty) {
                return Err(not_valid());
            }
        }
        Ok(())
    }

    /// A role list for a layout: tokens of the base roles or of custom
    /// roles of the workspace's organization.
    async fn checked_print_roles(
        &self,
        conn: &mut PgConnection,
        roles: Option<&[String]>,
    ) -> Result<Option<Vec<String>>, Error> {
        checked_roles(conn, self.catalog.workspace.id, roles).await
    }

    async fn print_name_taken(&self, conn: &mut PgConnection, name: &str) -> Result<bool, Error> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM meta.print_layout WHERE tbl_id = $1 AND internal_name = $2)",
        )
        .bind(self.table.id)
        .bind(name)
        .fetch_one(conn)
        .await
        .map_err(internal)
    }

    async fn print_internal_name(
        &self,
        conn: &mut PgConnection,
        given: &str,
        name: &str,
        current: Option<&str>,
    ) -> Result<String, Error> {
        let given = given.trim();
        if given.is_empty() {
            if let Some(current) = current {
                return Ok(current.to_string());
            }
            let base = internal_name_from(name, "print");
            let mut candidate = base.clone();
            let mut n = 2;
            while self.print_name_taken(conn, &candidate).await? {
                let suffix = format!("_{n}");
                candidate = format!("{}{suffix}", &base[..base.len().min(63 - suffix.len())]);
                n += 1;
            }
            return Ok(candidate);
        }
        if Some(given) == current {
            return Ok(given.to_string());
        }
        if !is_internal_name(given) {
            return Err(bad(FieldError::new(
                "internal_name",
                "structure.internal_name_not_valid",
            )));
        }
        if self.print_name_taken(conn, given).await? {
            return Err(bad(FieldError::new(
                "internal_name",
                "structure.internal_name_taken",
            )));
        }
        Ok(given.to_string())
    }

    fn checked_print_name(name: &str) -> Result<String, Error> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 200 || name.chars().any(char::is_control) {
            return Err(bad(FieldError::new("name", "structure.name_not_valid")));
        }
        Ok(name.to_string())
    }

    /// A new print layout of this table. Returns its internal name. For
    /// administrators of the workspace.
    pub async fn create_print(
        &self,
        conn: &mut PgConnection,
        input: &PrintInput,
    ) -> Result<String, Error> {
        if !self.is_admin() {
            return Err(forbidden());
        }
        let name = Self::checked_print_name(&input.name)?;
        self.check_print(&input.def)?;
        let roles = self
            .checked_print_roles(conn, input.roles.as_deref())
            .await?;
        let existing: i64 =
            sqlx::query_scalar("SELECT count(*) FROM meta.print_layout WHERE tbl_id = $1")
                .bind(self.table.id)
                .fetch_one(&mut *conn)
                .await
                .map_err(internal)?;
        if existing >= PRINTS_MAX {
            return Err(Error::new(ErrorKind::Conflict, "print.too_many"));
        }
        let internal_name = self
            .print_internal_name(conn, &input.internal_name, &name, None)
            .await?;
        sqlx::query(
            "INSERT INTO meta.print_layout (workspace_id, tbl_id, name, internal_name, position, roles, def, updated_by) \
             VALUES ($1, $2, $3, $4, (SELECT coalesce(max(position), 0) + 1 FROM meta.print_layout WHERE tbl_id = $2), \
                     $5::meta.role_token[], $6, (SELECT meta.ctx_user()))",
        )
        .bind(self.catalog.workspace.id)
        .bind(self.table.id)
        .bind(&name)
        .bind(&internal_name)
        .bind(roles)
        .bind(encode(&input.def))
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
        self.announce_prints(conn).await?;
        Ok(internal_name)
    }

    /// Changes a print layout that still has the revision `rev`. Returns
    /// its internal name afterwards.
    pub async fn update_print(
        &self,
        conn: &mut PgConnection,
        print: &str,
        rev: i64,
        input: &PrintInput,
    ) -> Result<String, Error> {
        if !self.is_admin() {
            return Err(forbidden());
        }
        let current = self
            .catalog
            .print(self.table.id, print)
            .ok_or_else(no_print)?;
        let name = Self::checked_print_name(&input.name)?;
        self.check_print(&input.def)?;
        let roles = self
            .checked_print_roles(conn, input.roles.as_deref())
            .await?;
        let internal_name = self
            .print_internal_name(
                conn,
                &input.internal_name,
                &name,
                Some(&current.internal_name),
            )
            .await?;
        let done = sqlx::query(
            "UPDATE meta.print_layout SET name = $3, internal_name = $4, roles = $5::meta.role_token[], def = $6, \
                    rev = rev + 1, updated_by = (SELECT meta.ctx_user()), updated_at = now() \
             WHERE id = $1 AND rev = $2",
        )
        .bind(current.id)
        .bind(rev)
        .bind(&name)
        .bind(&internal_name)
        .bind(roles)
        .bind(encode(&input.def))
        .execute(&mut *conn)
        .await
        .map_err(internal)?
        .rows_affected();
        if done == 0 {
            return Err(
                Error::new(ErrorKind::Conflict, "record.conflict").param("rev", current.rev)
            );
        }
        self.announce_prints(conn).await?;
        Ok(internal_name)
    }

    pub async fn delete_print(&self, conn: &mut PgConnection, print: &str) -> Result<(), Error> {
        if !self.is_admin() {
            return Err(forbidden());
        }
        let current = self
            .catalog
            .print(self.table.id, print)
            .ok_or_else(no_print)?;
        sqlx::query("DELETE FROM meta.print_layout WHERE id = $1")
            .bind(current.id)
            .execute(&mut *conn)
            .await
            .map_err(internal)?;
        self.announce_prints(conn).await
    }

    async fn announce_prints(&self, conn: &mut PgConnection) -> Result<(), Error> {
        sqlx::query("SELECT meta.announce_definitions($1)")
            .bind(self.catalog.workspace.id)
            .execute(conn)
            .await
            .map_err(internal)?;
        Ok(())
    }

    /// The layouts of this table the caller may print with.
    pub fn prints(&self) -> Vec<&'a PrintLayout> {
        if !self.may(Action::Read) {
            return Vec::new();
        }
        self.catalog
            .prints(self.table.id)
            .filter(|p| self.is_admin() || p.usable_by(&self.tokens))
            .collect()
    }

    /// A layout of this table the caller may print with; `print.not_found` otherwise.
    pub fn usable_print(&self, print: &str) -> Result<&'a PrintLayout, Error> {
        self.prints()
            .into_iter()
            .find(|p| p.internal_name == print)
            .ok_or_else(no_print)
    }

    // ------------------------------------------------------------ the data step

    /// What a layout prints of one record, as the caller reads it, and the
    /// pictures to be fetched for it. `page` is "page {page} of {pages}" in
    /// the caller's language.
    #[allow(clippy::too_many_arguments)]
    pub async fn print_data(
        &self,
        conn: &mut PgConnection,
        def: &PrintDef,
        id: i64,
        locale: Locale,
        zone: Tz,
        today: NaiveDate,
        page: &str,
    ) -> Result<(Data, Vec<Picture>), Error> {
        let record = self.get(conn, id).await?;
        let wanted = def.fields();
        // The fields with a column the caller reads and the layout names.
        let scalar: Vec<&'a Field> = self
            .readable()
            .into_iter()
            .filter(|f| wanted.contains(&f.internal_name))
            .collect();
        let texts = self
            .texts(conn, std::slice::from_ref(&record), &scalar, locale, zone)
            .await?;
        let row = texts.into_iter().next().unwrap_or_default();
        let fields: HashMap<String, Shown> = scalar
            .iter()
            .map(|f| {
                (
                    f.internal_name.clone(),
                    Shown {
                        label: f.name.clone(),
                        text: row.get(&f.internal_name).cloned().unwrap_or_default(),
                    },
                )
            })
            .collect();

        // Pictures: the first one of the field that can be printed.
        let mut pictures = Vec::new();
        for block in def.blocks() {
            let PrintBlock::Image { field, .. } = block else {
                continue;
            };
            let Some(f) = scalar.iter().find(|f| &f.internal_name == field) else {
                continue;
            };
            if pictures.iter().any(|p: &Picture| &p.field == field) {
                continue;
            }
            let ids: Vec<i64> = match record.value(f.id) {
                Value::File(id) => vec![*id],
                Value::Files(ids) => ids.clone(),
                _ => Vec::new(),
            };
            let shown = self.files(conn, &ids).await?;
            if let Some(first) = ids.iter().find(|id| {
                shown
                    .iter()
                    .any(|s| s.id == **id && printable_picture(&s.content_type))
            }) {
                pictures.push(Picture {
                    field: field.clone(),
                    document: *first,
                });
            }
        }

        let mut lists = HashMap::new();
        for block in def.blocks() {
            let PrintBlock::List {
                field,
                columns,
                filter,
                sort,
            } = block
            else {
                continue;
            };
            // Lists have no column: they are among the caller's lists of links.
            let Some(f) = self
                .link_lists()
                .into_iter()
                .find(|f| &f.internal_name == field)
            else {
                continue;
            };
            if let Some(list) = self
                .print_list(conn, f, id, columns, filter.as_ref(), sort, locale, zone)
                .await?
            {
                lists.insert(field.clone(), list);
            }
        }

        let title = scalar
            .iter()
            .find(|f| Some(f.id) == self.table.display_field().map(|d| d.id))
            .and_then(|f| row.get(&f.internal_name).cloned())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| format!("{} {id}", self.table.name));
        Ok((
            Data {
                locale,
                title,
                page: no50kyear_core::print::page_words(page),
                fields,
                lists,
                images: HashMap::new(),
                today,
            },
            pictures,
        ))
    }

    /// The records of a list of `id`, as the caller reads them, with the
    /// layout's order and condition; None if the caller may not read the
    /// other table.
    #[allow(clippy::too_many_arguments)]
    async fn print_list(
        &self,
        conn: &mut PgConnection,
        field: &'a Field,
        id: i64,
        columns: &[no50kyear_core::print::PrintColumn],
        filter: Option<&serde_json::Value>,
        sort: &[no50kyear_core::catalog::ViewSort],
        locale: Locale,
        zone: Tz,
    ) -> Result<Option<List>, Error> {
        let Some(target) = self.linked_table(field) else {
            return Ok(None);
        };
        let readable = target.readable();
        let shown: Vec<&'a Field> = columns
            .iter()
            .filter_map(|c| {
                readable
                    .iter()
                    .copied()
                    .find(|f| f.internal_name == c.field && f.physical_column.is_some())
            })
            .collect();
        let mut records: Vec<Record> = Vec::new();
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
                .take(LIST_ROWS_MAX as usize)
                .collect();
            for linked in ids {
                match target.get(conn, linked).await {
                    Ok(record) => records.push(record),
                    Err(e) if e.kind == ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
            }
        } else {
            let Some(holder) = self
                .catalog
                .other_side(field)
                .filter(|f| f.state == FieldState::Active && f.physical_column.is_some())
            else {
                return Ok(None);
            };
            if !readable.iter().any(|f| f.id == holder.id) {
                return Ok(None);
            }
            // A condition on a field the caller may not read would tell
            // them about it: such a list is not printed for them. Keys of
            // the order they may not read are left out, for the same reason.
            if let Some(filter) = filter
                && target.condition(filter).is_err()
            {
                return Ok(None);
            }
            let sort: Vec<&no50kyear_core::catalog::ViewSort> = sort
                .iter()
                .filter(|k| readable.iter().any(|f| f.internal_name == k.field))
                .collect();
            let mine = json!({"op": "eq",
                "left": {"op": "field", "name": holder.internal_name},
                "right": {"op": "lit", "type": "link", "value": id}});
            let condition = match filter {
                Some(filter) => json!({"op": "and", "args": [mine, filter]}),
                None => mine,
            };
            let mut request = PageRequest {
                sort: sort.first().map(|k| k.field.clone()),
                descending: sort.first().is_some_and(|k| k.desc),
                then: sort
                    .iter()
                    .skip(1)
                    .map(|k| (k.field.clone(), k.desc))
                    .collect(),
                filter: Some(condition),
                after: None,
                limit: BATCH,
            };
            loop {
                let page = target.page(conn, &request).await?;
                records.extend(page.records);
                if records.len() >= LIST_ROWS_MAX as usize {
                    records.truncate(LIST_ROWS_MAX as usize);
                    break;
                }
                match page.next {
                    Some(next) => request.after = Some(next),
                    None => break,
                }
            }
        }
        let rows = target.texts(conn, &records, &shown, locale, zone).await?;
        let people = if shown.iter().any(|f| f.ty == FieldType::User) {
            target.people(conn).await?
        } else {
            Vec::new()
        };
        let mut totals = HashMap::new();
        for column in columns {
            let (Some(aggregate), Some(f)) = (
                column.total,
                shown.iter().find(|f| f.internal_name == column.field),
            ) else {
                continue;
            };
            let values: Vec<&Value> = records.iter().map(|r| r.value(f.id)).collect();
            let total = total(aggregate, &values);
            let options = target.options(f, locale.into());
            let with = Reading {
                locale,
                zone,
                options: &options,
                people: &people,
                links: &[],
                files: &[],
            };
            totals.insert(f.internal_name.clone(), total.show(&with));
        }
        Ok(Some(List {
            labels: shown
                .iter()
                .map(|f| (f.internal_name.clone(), f.name.clone()))
                .collect(),
            rows,
            totals,
        }))
    }

    /// The values of records as their reader writes them, by internal name.
    pub(crate) async fn texts(
        &self,
        conn: &mut PgConnection,
        records: &[Record],
        fields: &[&'a Field],
        locale: Locale,
        zone: Tz,
    ) -> Result<Vec<HashMap<String, String>>, Error> {
        let people: Vec<Person> = if fields.iter().any(|f| f.ty == FieldType::User) {
            self.people(conn).await?
        } else {
            Vec::new()
        };
        let mut links: HashMap<i64, Vec<(i64, String)>> = HashMap::new();
        let mut documents: Vec<i64> = Vec::new();
        for field in fields {
            match field.ty {
                FieldType::LinkOne => {
                    let mut ids: Vec<i64> = records
                        .iter()
                        .filter_map(|r| match r.value(field.id) {
                            Value::Link(id) => Some(*id),
                            _ => None,
                        })
                        .collect();
                    ids.sort_unstable();
                    ids.dedup();
                    if let Some(target) = self.linked_table(field) {
                        links.insert(field.id, target.names(conn, &ids, locale, zone).await?);
                    }
                }
                FieldType::File | FieldType::Files | FieldType::Signature => {
                    for r in records {
                        match r.value(field.id) {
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
        let files: Vec<(i64, String)> = self
            .files(conn, &documents)
            .await?
            .into_iter()
            .map(|f| (f.id, f.name))
            .collect();
        let options: HashMap<i64, Vec<no50kyear_core::value::OptionName>> = fields
            .iter()
            .filter(|f| f.ty.has_options())
            .map(|f| (f.id, self.options(f, locale.into())))
            .collect();
        let empty = Vec::new();
        Ok(records
            .iter()
            .map(|record| {
                fields
                    .iter()
                    .map(|f| {
                        let value = record.value(f.id);
                        let text = match (f.ty, value) {
                            (FieldType::RichText, Value::Text(html)) => {
                                no50kyear_core::rich::plain(html)
                            }
                            _ => value.show(&Reading {
                                locale,
                                zone,
                                options: options.get(&f.id).unwrap_or(&empty),
                                people: &people,
                                links: links.get(&f.id).map_or(&[][..], Vec::as_slice),
                                files: &files,
                            }),
                        };
                        (f.internal_name.clone(), text)
                    })
                    .collect()
            })
            .collect())
    }
}

/// What the row below a list says about a column.
fn total(aggregate: Aggregate, values: &[&Value]) -> Value {
    let filled: Vec<&Value> = values
        .iter()
        .copied()
        .filter(|v| !matches!(v, Value::Null))
        .collect();
    match aggregate {
        Aggregate::Count => Value::Number(filled.len().to_string()),
        Aggregate::Sum | Aggregate::Avg => {
            let numbers: Vec<&str> = filled
                .iter()
                .filter_map(|v| match v {
                    Value::Number(n) => Some(n.as_str()),
                    _ => None,
                })
                .collect();
            if numbers.is_empty() {
                return Value::Null;
            }
            let (sum, scale) = decimal_sum(&numbers);
            if aggregate == Aggregate::Sum {
                Value::Number(decimal_text(sum, scale))
            } else {
                // Two more places than the values have, rounded half away from zero.
                let scale_out = scale + 2;
                let scaled = sum * 100;
                let n = numbers.len() as i128;
                let q = (scaled * 2 + scaled.signum() * n) / (2 * n);
                Value::Number(decimal_text(q, scale_out))
            }
        }
        Aggregate::Min | Aggregate::Max => {
            let mut best: Option<&Value> = None;
            for v in filled {
                let better = match best {
                    None => true,
                    Some(b) => {
                        let order = compare(v, b);
                        if aggregate == Aggregate::Min {
                            order == std::cmp::Ordering::Less
                        } else {
                            order == std::cmp::Ordering::Greater
                        }
                    }
                };
                if better {
                    best = Some(v);
                }
            }
            best.cloned().unwrap_or(Value::Null)
        }
    }
}

fn compare(a: &Value, b: &Value) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            let (_, scale) = decimal_sum(&[x, y]);
            decimal_scaled(x, scale).0.cmp(&decimal_scaled(y, scale).0)
        }
        (Value::Text(x), Value::Text(y)) => x.cmp(y),
        (Value::Date(x), Value::Date(y)) => x.cmp(y),
        (Value::Time(x), Value::Time(y)) => x.cmp(y),
        (Value::Instant(x), Value::Instant(y)) => x.cmp(y),
        _ => Ordering::Equal,
    }
}

/// A canonical decimal string as an integer at `scale` places.
fn decimal_scaled(s: &str, scale: u32) -> (i128, u32) {
    let (negative, digits) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let mut n: i128 = whole.parse().unwrap_or(0);
    for at in 0..scale as usize {
        let digit = fraction
            .as_bytes()
            .get(at)
            .map_or(0, |b| i128::from(b - b'0'));
        n = n * 10 + digit;
    }
    (if negative { -n } else { n }, scale)
}

/// The exact sum of canonical decimal strings, and its scale.
fn decimal_sum(values: &[&str]) -> (i128, u32) {
    let scale = values
        .iter()
        .map(|s| s.split_once('.').map_or(0, |(_, f)| f.len() as u32))
        .max()
        .unwrap_or(0);
    let sum = values.iter().map(|s| decimal_scaled(s, scale).0).sum();
    (sum, scale)
}

fn decimal_text(n: i128, scale: u32) -> String {
    let sign = if n < 0 { "-" } else { "" };
    let digits = n.unsigned_abs().to_string();
    if scale == 0 {
        return format!("{sign}{digits}");
    }
    let scale = scale as usize;
    let padded = format!("{digits:0>width$}", width = scale + 1);
    let (whole, fraction) = padded.split_at(padded.len() - scale);
    format!("{sign}{whole}.{fraction}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totals_are_exact() {
        let n = |s: &str| Value::Number(s.into());
        let values = [n("1.10"), n("2.2"), n("-0.05"), Value::Null];
        let refs: Vec<&Value> = values.iter().collect();
        assert_eq!(total(Aggregate::Sum, &refs), n("3.25"));
        assert_eq!(total(Aggregate::Count, &refs), n("3"));
        assert_eq!(total(Aggregate::Avg, &refs), n("1.0833"));
        assert_eq!(total(Aggregate::Min, &refs), n("-0.05"));
        assert_eq!(total(Aggregate::Max, &refs), n("2.2"));
        assert_eq!(total(Aggregate::Sum, &[]), Value::Null);
        assert_eq!(decimal_text(-5, 2), "-0.05");
        assert_eq!(decimal_text(12345, 0), "12345");
    }
}
