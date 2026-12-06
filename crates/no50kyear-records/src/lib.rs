// SPDX-License-Identifier: MIT OR Apache-2.0

//! The record service: create, read, page, update with revision, delete.
//!
//! Every call runs on the caller's request transaction (role `no50kyear_app`),
//! so row-level security is the first judge of what is seen and changed
//! (ADR 2). The service checks the same rights again from the catalog, to
//! answer with a reason before the database answers with none, and it
//! validates values. Statements come from `no50kyear-query`.
//!
//! Each write runs in a savepoint: a refused write leaves the request
//! transaction usable, so a batch can report record by record.

pub mod ai;
pub mod automations;
pub mod board;
pub mod bookmarks;
pub mod bulk;
pub mod choices;
pub mod comments;
pub mod connections;
pub mod documents;
pub mod export;
pub mod files;
pub mod forms;
pub mod history;
pub mod hooks;
pub mod import;
pub mod inbound;
pub mod links;
pub mod mails;
pub mod notifications;
pub mod pages;
pub mod prints;
pub mod scripts;
pub mod shares;
pub mod sync;
pub mod views;
pub mod webhooks;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use hooks::Chain;
use no50kyear_core::automation::Event;
use no50kyear_core::catalog::Aggregate;
use no50kyear_core::catalog::{
    Action, Field, FieldState, FieldType, Labelled, Table, WorkspaceCatalog,
};
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use no50kyear_core::expr::Expr;
use no50kyear_core::value::refusal;
use no50kyear_core::value::{OptionName, Person, Value};
use no50kyear_query::{
    After, AfterKeys, Compiled, Filter, GroupRow, Key, Part, Scope, Session, Sort, StoredRow,
    Target,
};
use serde_json::json;
use sqlx::postgres::PgDatabaseError;
use sqlx::{Acquire, PgConnection};
use uuid::Uuid;

/// Most records one page can have.
pub const PAGE_MAX: u32 = 500;
/// Above this many rows a table is sorted only by a field that has an index (Q37).
pub const SORT_WITHOUT_INDEX_MAX: i64 = 100_000;

/// One record: the system columns and the values of the fields the caller
/// may read, by field id.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub id: i64,
    pub rev: i64,
    pub created_at: DateTime<Utc>,
    pub created_by: Uuid,
    pub updated_at: DateTime<Utc>,
    pub updated_by: Option<Uuid>,
    /// (field id, value), in the order of the table's fields.
    pub values: Vec<(i64, Value)>,
}

impl Record {
    /// The value of a field; `Null` also for a field the caller may not read.
    pub fn value(&self, field_id: i64) -> &Value {
        self.values
            .iter()
            .find(|(id, _)| *id == field_id)
            .map_or(&Value::Null, |(_, value)| value)
    }
}

#[derive(Debug, Clone, Default)]
pub struct PageRequest {
    /// Internal name of the field to order by; None: by id.
    pub sort: Option<String>,
    pub descending: bool,
    /// Further keys of the order, for records that are the same in the
    /// keys before: (internal name of the field, descending).
    pub then: Vec<(String, bool)>,
    /// The condition the records have to meet: an expression of the AST v1 (ADR 3).
    pub filter: Option<serde_json::Value>,
    /// `Page::next` of the page before.
    pub after: Option<String>,
    /// 0: the default of 50.
    pub limit: u32,
}

#[derive(Debug, Clone)]
pub struct Page {
    pub records: Vec<Record>,
    /// Where the next page starts; None after the last record.
    pub next: Option<String>,
}

/// The records of one table for one caller.
pub struct Records<'a> {
    catalog: &'a WorkspaceCatalog,
    table: &'a Table,
    /// The caller's role tokens in the workspace.
    tokens: Vec<String>,
    /// What the caller searches for: every list of records is of those
    /// that have these words.
    search: Option<String>,
    /// Most ids a search reads by its indexes ([`SEARCH_IDS_MAX`]).
    search_cap: usize,
    /// For a public link (plan 5.7): the id of its table, the one table
    /// it reads; nothing else may it do. None for everyone else.
    link_table: Option<i64>,
    /// Whether the automations of a table run on its writes (plan 6.2a):
    /// always, but for an import an administrator runs without them.
    automate: bool,
    /// Whether this is the sync of the table writing (plan 8.3): only it
    /// writes the fields a sync fills.
    syncing: bool,
}

/// A security event of the caller in a workspace, into the audit log
/// (FINAL-project §9; PROGRESS Q159 e). Names and kinds only, never a secret.
pub(crate) async fn audit(
    conn: &mut PgConnection,
    workspace: i64,
    action: &str,
    detail: serde_json::Value,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO meta.audit_log (actor, organization_id, workspace_id, action, detail) \
         SELECT meta.ctx_user(), w.organization_id, w.id, $2, $3 FROM meta.workspace w WHERE w.id = $1",
    )
    .bind(workspace)
    .bind(action)
    .bind(detail)
    .execute(conn)
    .await
    .map_err(internal)?;
    Ok(())
}

/// A call of a tool of the MCP server (plan 5.9 f) in the security event
/// log: the tool, the table, the record, whether it was done — no values.
pub async fn audit_mcp(
    conn: &mut PgConnection,
    workspace: i64,
    detail: serde_json::Value,
) -> Result<(), Error> {
    audit(conn, workspace, "mcp.call", detail).await
}

fn internal(e: sqlx::Error) -> Error {
    Error::internal(e)
}

fn forbidden() -> Error {
    Error::new(ErrorKind::Forbidden, "record.forbidden")
}

fn not_found(id: i64) -> Error {
    Error::new(ErrorKind::NotFound, "record.not_found").param("record", id)
}

fn conflict(current: i64) -> Error {
    Error::new(ErrorKind::Conflict, "record.conflict").param("rev", current)
}

/// Whether a view can be ordered by a field of this type. A choice is
/// ordered by the place of its option, a user by name, a link by the
/// label of the linked record ([`by_label`]); several options, lists and
/// files have no order.
pub fn sortable(ty: FieldType) -> bool {
    !matches!(
        ty,
        FieldType::MultiChoice
            | FieldType::LinkMany
            | FieldType::File
            | FieldType::Files
            // Its HTML would be ordered by its tags.
            | FieldType::RichText
            // A place has no order.
            | FieldType::Location
            // Numbers of records of another table: no order of their own.
            | FieldType::DynamicChoice
            | FieldType::DynamicMultiChoice
    )
}

/// Whether a field of this type is ordered by what stands behind its
/// value, which is looked up for every record: no index of the column
/// helps such an order.
pub fn by_label(ty: FieldType) -> bool {
    matches!(ty, FieldType::Choice | FieldType::User | FieldType::LinkOne)
}

/// Whether a view can group its records by a field of this type: by what
/// has one value that can be compared.
pub fn groupable(ty: FieldType) -> bool {
    no50kyear_query::expr::usable(ty)
        && !matches!(
            ty,
            FieldType::MultiChoice | FieldType::Multiline | FieldType::Location
        )
}

/// Most groups a view shows.
pub const GROUPS_MAX: u64 = 500;

fn bad_cursor() -> Error {
    Error::new(ErrorKind::BadRequest, "request.not_valid")
}

/// The people who are members of a workspace, by name. For its members.
pub async fn people_of(conn: &mut PgConnection, workspace: i64) -> Result<Vec<Person>, Error> {
    let rows: Vec<(Uuid, String, Option<String>)> = sqlx::query_as(
        "SELECT user_id, display_name, email FROM meta.workspace_members($1) WHERE kind = 'person' \
         ORDER BY lower(display_name), user_id",
    )
    .bind(workspace)
    .fetch_all(conn)
    .await
    .map_err(internal)?;
    Ok(rows
        .into_iter()
        .map(|(id, name, email)| Person {
            id,
            name,
            email: email.unwrap_or_default(),
        })
        .collect())
}

impl<'a> Records<'a> {
    /// Opens a table for the session of `conn`. `table.not_found` if the
    /// workspace has no such active table or the session is not a member
    /// of it; `record.forbidden` if its role may not read the table.
    pub async fn open(
        conn: &mut PgConnection,
        catalog: &'a WorkspaceCatalog,
        table: &str,
    ) -> Result<Records<'a>, Error> {
        let no_table = || Error::new(ErrorKind::NotFound, "table.not_found").param("table", table);
        let tokens: Option<Vec<String>> = sqlx::query_scalar("SELECT meta.ctx_roles($1)")
            .bind(catalog.workspace.id)
            .fetch_one(conn)
            .await
            .map_err(internal)?;
        let (Some(tokens), Some(table)) = (tokens, catalog.table(table)) else {
            return Err(no_table());
        };
        let records = Records {
            catalog,
            table,
            tokens,
            search: None,
            search_cap: crate::SEARCH_IDS_MAX,
            link_table: None,
            automate: true,
            syncing: false,
        };
        if !records.may(Action::Read) {
            return Err(forbidden());
        }
        Ok(records)
    }

    pub fn table(&self) -> &'a Table {
        self.table
    }

    /// The writes through this value run no automations: for an import
    /// an administrator asked to run without them (step6-goal.md Q7),
    /// which the caller logs.
    pub fn without_automations(&mut self) {
        self.automate = false;
    }

    /// Whether the caller may import into this table without its
    /// automations: administrators only.
    pub fn may_import_without_automations(&self) -> bool {
        self.is_admin()
    }

    pub(crate) fn is_admin(&self) -> bool {
        self.tokens.iter().any(|t| t == "admin")
    }

    pub(crate) fn has_one_of(&self, roles: &[String]) -> bool {
        self.tokens.iter().any(|t| roles.contains(t))
    }

    /// Whether the caller's roles allow an action on this table at all
    /// (ADR 2 §2: administrators always; without a rule nobody else).
    /// Conditions on rows are the business of the policies.
    pub fn may(&self, action: Action) -> bool {
        if let Some(table) = self.link_table {
            return action == Action::Read && table == self.table.id;
        }
        self.is_admin()
            || self
                .catalog
                .rule(self.table.id, action)
                .is_some_and(|rule| self.has_one_of(&rule.roles))
    }

    /// The fields with a column that the caller may read, in display order.
    pub fn readable(&self) -> Vec<&'a Field> {
        self.table
            .fields
            .iter()
            .filter(|f| f.state == FieldState::Active && f.physical_column.is_some())
            .filter(|f| {
                self.is_admin()
                    || f.readable_roles
                        .as_ref()
                        .is_none_or(|roles| self.has_one_of(roles))
            })
            .collect()
    }

    /// Whether the caller's roles allow writing this field (the table's
    /// rule for the action comes on top).
    pub fn may_write(&self, field: &Field) -> bool {
        // A calculated field is written by the database alone, a rollup by
        // nobody (plan 5.3).
        if field.settings.formula.is_some() || field.settings.rollup.is_some() {
            return false;
        }
        // What a sync brings in is the other system's, and so is the key of
        // a sync that sends (plan 8.3).
        if !self.syncing
            && self
                .catalog
                .sync(self.table.id)
                .is_some_and(|s| s.def.holds(&field.internal_name))
        {
            return false;
        }
        self.is_admin()
            || field
                .writable_roles
                .as_ref()
                .is_none_or(|roles| self.has_one_of(roles))
    }

    /// The members of the workspace a user field can name: people, by name.
    pub async fn people(&self, conn: &mut PgConnection) -> Result<Vec<Person>, Error> {
        people_of(conn, self.catalog.workspace.id).await
    }

    /// The options of a choice field as a reader of this language names
    /// them, in their order, the archived ones included.
    pub fn options(
        &self,
        field: &Field,
        locale: no50kyear_core::catalog::Locale,
    ) -> Vec<OptionName> {
        Records::option_names(self.catalog, field, locale)
    }

    /// The options of a choice field as named in a language, for whoever
    /// has the catalog (the options are no secret of a record).
    pub fn option_names(
        catalog: &WorkspaceCatalog,
        field: &Field,
        locale: no50kyear_core::catalog::Locale,
    ) -> Vec<OptionName> {
        catalog
            .choice_options(field.id)
            .iter()
            .map(|o| OptionName {
                id: o.id,
                label: catalog
                    .label(Labelled::ChoiceOption, i64::from(o.id), locale, &o.label)
                    .to_string(),
                name: o.label.clone(),
                archived: o.archived,
            })
            .collect()
    }

    /// Whether the values that are about to be written name what the field
    /// offers: an option of the field that is not archived, a member of
    /// the workspace. `current` is the record as it is; what it holds
    /// already may stay, archived or not.
    async fn offered(
        &self,
        conn: &mut PgConnection,
        values: &[(&'a Field, Value)],
        current: Option<&Record>,
    ) -> Result<(), Error> {
        let mut problems = Vec::new();
        let mut people: Option<Vec<Person>> = None;
        for (field, value) in values {
            let held: Vec<i32> = match current.map(|r| r.value(field.id)) {
                Some(Value::Choice(id)) => vec![*id],
                Some(Value::Choices(ids)) => ids.clone(),
                _ => Vec::new(),
            };
            let chosen: &[i32] = match value {
                Value::Choice(id) => std::slice::from_ref(id),
                Value::Choices(ids) => ids,
                // A choice from a table: what it holds already may stay; the
                // rest must be on offer for the record as it will be.
                Value::Link(_) | Value::Records(_) if field.ty.is_dynamic_choice() => {
                    let held: &[i64] = match current.map(|r| r.value(field.id)) {
                        Some(Value::Link(id)) => std::slice::from_ref(id),
                        Some(Value::Records(ids)) => ids,
                        _ => &[],
                    };
                    let wanted: Vec<i64> = match value {
                        Value::Link(id) => vec![*id],
                        Value::Records(ids) => ids.clone(),
                        _ => Vec::new(),
                    }
                    .into_iter()
                    .filter(|id| !held.contains(id))
                    .collect();
                    if wanted.is_empty() {
                        continue;
                    }
                    let here = |name: &str| -> Value {
                        values
                            .iter()
                            .find(|(f, _)| f.internal_name == name)
                            .map(|(_, v)| v.clone())
                            .or_else(|| {
                                let f = self.table.field(name)?;
                                current.map(|r| r.value(f.id).clone())
                            })
                            .unwrap_or(Value::Null)
                    };
                    let found = self.on_offer(conn, field, &here, &wanted).await?;
                    if wanted.iter().any(|id| !found.contains(id)) {
                        problems.push(FieldError::new(
                            field.internal_name.clone(),
                            "field.not_on_offer",
                        ));
                    }
                    continue;
                }
                Value::Link(id) => {
                    // One the caller sees: the rules of the other table decide.
                    let seen = match self.linked_table(field) {
                        Some(target) => {
                            let (sql, bound) =
                                no50kyear_query::select_many(target.target(), &[], &[*id]);
                            sqlx::query_with(sqlx::AssertSqlSafe(sql), bound)
                                .fetch_optional(&mut *conn)
                                .await
                                .map_err(internal)?
                                .is_some()
                        }
                        None => false,
                    };
                    if !seen {
                        problems.push(FieldError::new(
                            field.internal_name.clone(),
                            "field.link_missing",
                        ));
                    }
                    continue;
                }
                Value::File(id) => {
                    // What the record holds already may stay.
                    let kept = matches!(
                        current.map(|r| r.value(field.id)),
                        Some(Value::File(now)) if now == id
                    );
                    if !kept
                        && !self
                            .may_attach(conn, *id, field.ty == FieldType::Signature)
                            .await?
                    {
                        problems.push(FieldError::new(
                            field.internal_name.clone(),
                            "field.file_missing",
                        ));
                    }
                    continue;
                }
                Value::Files(ids) => {
                    // What the record holds already may stay.
                    let kept: &[i64] = match current.map(|r| r.value(field.id)) {
                        Some(Value::Files(now)) => now,
                        _ => &[],
                    };
                    for id in ids.iter().filter(|id| !kept.contains(id)) {
                        if !self.may_attach(conn, *id, false).await? {
                            problems.push(FieldError::new(
                                field.internal_name.clone(),
                                "field.file_missing",
                            ));
                            break;
                        }
                    }
                    continue;
                }
                Value::User(id) => {
                    if people.is_none() {
                        people = Some(self.people(conn).await?);
                    }
                    if people.iter().flatten().all(|p| p.id != *id) {
                        problems.push(FieldError::new(
                            field.internal_name.clone(),
                            "field.not_a_member",
                        ));
                    }
                    continue;
                }
                _ => continue,
            };
            let options = self.catalog.choice_options(field.id);
            for id in chosen.iter().filter(|id| !held.contains(id)) {
                match options.iter().find(|o| o.id == *id) {
                    None => problems.push(FieldError::new(
                        field.internal_name.clone(),
                        "field.not_an_option",
                    )),
                    Some(option) if option.archived => problems.push(FieldError::new(
                        field.internal_name.clone(),
                        "field.option_archived",
                    )),
                    Some(_) => {}
                }
            }
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(Error::not_valid(problems))
        }
    }

    pub(crate) fn target(&self) -> Target<'a> {
        Target {
            schema: &self.catalog.workspace.schema_name,
            table: self.table,
            catalog: Some(self.catalog),
        }
    }

    fn record(fields: &[&Field], row: StoredRow) -> Record {
        Record {
            id: row.id,
            rev: row.rev,
            created_at: row.created_at,
            created_by: row.created_by,
            updated_at: row.updated_at,
            updated_by: row.updated_by,
            values: fields.iter().map(|f| f.id).zip(row.values).collect(),
        }
    }

    pub(crate) async fn find(
        &self,
        conn: &mut PgConnection,
        id: i64,
    ) -> Result<Option<Record>, Error> {
        let fields = self.readable();
        let (sql, values) = no50kyear_query::select_one(self.target(), &fields, id);
        let row = sqlx::query_with(sqlx::AssertSqlSafe(sql), values)
            .fetch_optional(conn)
            .await
            .map_err(internal)?;
        match row {
            Some(row) => Ok(Some(Self::record(
                &fields,
                no50kyear_query::read(&row, &fields).map_err(internal)?,
            ))),
            None => Ok(None),
        }
    }

    /// One record. `record.not_found` if there is none with this id that
    /// the caller may see.
    pub async fn get(&self, conn: &mut PgConnection, id: i64) -> Result<Record, Error> {
        self.find(conn, id).await?.ok_or_else(|| not_found(id))
    }

    // ------------------------------------------------------------ paging

    fn cursor(&self, sort: Sort, part: Part, record: &Record) -> String {
        let value = match (sort.field, part) {
            (Some(field), Part::WithValue) => record.value(field.id).to_json(),
            _ => serde_json::Value::Null,
        };
        let cursor = json!({
            "s": sort.field.map(|f| f.id),
            "d": sort.descending,
            "p": if part == Part::WithValue { "v" } else { "n" },
            "v": value,
            "i": record.id,
        });
        URL_SAFE_NO_PAD.encode(cursor.to_string())
    }

    /// Reads a cursor made by [`Records::cursor`] for the same order.
    fn after(&self, sort: Sort, cursor: &str) -> Result<(Part, After), Error> {
        let read = || -> Option<(Part, After)> {
            let bytes = URL_SAFE_NO_PAD.decode(cursor).ok()?;
            let cursor: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
            if cursor["s"].as_i64() != sort.field.map(|f| f.id)
                || cursor["d"].as_bool()? != sort.descending
            {
                return None;
            }
            let id = cursor["i"].as_i64()?;
            match (cursor["p"].as_str()?, sort.field) {
                ("v", Some(field)) => {
                    let value = Value::from_json(field.ty, &cursor["v"]).ok()?;
                    (!value.is_null()).then_some((Part::WithValue, After { value, id }))
                }
                ("v", None) => Some((
                    Part::WithValue,
                    After {
                        value: Value::Null,
                        id,
                    },
                )),
                ("n", Some(_)) => Some((
                    Part::WithoutValue,
                    After {
                        value: Value::Null,
                        id,
                    },
                )),
                _ => None,
            }
        };
        read().ok_or_else(bad_cursor)
    }

    /// A condition on the records of this table, as the caller may state
    /// it: an expression of the AST v1 over the fields they may read, here
    /// and in the tables it reaches through a link (ADR 3). `view.filter_…`
    /// (400) for what is no such expression.
    pub fn condition(&self, expr: &serde_json::Value) -> Result<Compiled, Error> {
        let not_valid = || Error::refused(ErrorKind::BadRequest, refusal("view.filter_not_valid"));
        let parsed: Expr = serde_json::from_value(expr.clone()).map_err(|_| not_valid())?;
        self.compiled(&parsed)
    }

    /// The condition of an expression that is known to be one.
    pub(crate) fn compiled(&self, expr: &Expr) -> Result<Compiled, Error> {
        // A table the caller may not read has no fields for them.
        let fields = |table: &'a Table| -> Vec<&'a Field> {
            let other = self.on(table);
            if other.may(Action::Read) {
                other.readable()
            } else {
                Vec::new()
            }
        };
        let scope = Scope {
            schema: &self.catalog.workspace.schema_name,
            catalog: self.catalog,
            fields: &fields,
        };
        no50kyear_query::compile(
            expr,
            self.table,
            &scope,
            &Session::of(self.catalog.workspace.id),
        )
        .map_err(|mistake| {
            let code = if mistake.0.starts_with("unknown field") {
                refusal("view.filter_field_unknown")
            } else {
                refusal("view.filter_not_valid")
            };
            Error::refused(ErrorKind::BadRequest, code)
        })
    }

    /// The read condition of the table's rule, for a caller who is no
    /// administrator: the policy enforces it; said again in the statement
    /// it lets the planner use indexes (ADR 2 §4). A rule is not the
    /// caller's request: it may name fields the caller cannot read.
    fn read_condition(&self) -> Result<Option<Compiled>, Error> {
        if self.is_admin() {
            return Ok(None);
        }
        let Some(stored) = self
            .catalog
            .rule(self.table.id, Action::Read)
            .and_then(|rule| rule.condition.as_ref())
        else {
            return Ok(None);
        };
        let internal = || {
            Error::internal(std::io::Error::other(
                "the read rule of the table is not valid",
            ))
        };
        let expr: Expr = serde_json::from_value(stored.expr.clone()).map_err(|_| internal())?;
        let fields = |table: &'a Table| -> Vec<&'a Field> {
            table
                .fields
                .iter()
                .filter(|f| f.state == FieldState::Active && f.physical_column.is_some())
                .collect()
        };
        let scope = Scope {
            schema: &self.catalog.workspace.schema_name,
            catalog: self.catalog,
            fields: &fields,
        };
        no50kyear_query::compile(
            &expr,
            self.table,
            &scope,
            &Session::of(self.catalog.workspace.id),
        )
        .map(Some)
        .map_err(|_| internal())
    }

    /// From now on the pages, groups and totals of this table are of the
    /// records that have these words in a searchable field (see
    /// `no50kyear_query::search_condition`). An empty text ends the search.
    pub fn search(&mut self, text: &str) {
        self.search = Some(text.trim().to_string()).filter(|t| !t.is_empty());
    }

    /// The condition of the search, if there is one. Whoever may not read
    /// every searchable field finds by those they may read, and not by the
    /// index: the words of a hidden field would otherwise be guessable.
    fn searched(&self) -> Option<Compiled> {
        let text = self.search.as_deref()?;
        let readable = self.readable();
        let searchable = |f: &&Field| f.state == FieldState::Active && f.searchable;
        let all = self.table.fields.iter().filter(searchable).count();
        let mine: Vec<&Field> = readable.iter().copied().filter(|f| searchable(f)).collect();
        if mine.len() == all {
            no50kyear_query::search_condition(self.table, text, None)
        } else {
            no50kyear_query::search_condition(self.table, text, Some(&mine))
        }
    }

    /// The ids of the records the search finds, read by the indexes of the
    /// search (`meta.search_ids`, PROGRESS Q158 d). None without a search,
    /// for a caller who may not read every searchable field (the indexes
    /// hold them all), and for a search that finds more than the cap: its
    /// matches are common, so the table read in its order has them soon.
    async fn found_by_index(&self, conn: &mut PgConnection) -> Result<Option<Vec<i64>>, Error> {
        let Some(text) = self.search.as_deref() else {
            return Ok(None);
        };
        let readable = self.readable();
        let searchable = |f: &&Field| f.state == FieldState::Active && f.searchable;
        let all = self.table.fields.iter().filter(searchable).count();
        let mine = readable.iter().filter(|f| searchable(f)).count();
        let Some(terms) = no50kyear_query::search_terms(text) else {
            return Ok(None);
        };
        if mine != all {
            return Ok(None);
        }
        let cap = i32::try_from(self.search_cap).unwrap_or(i32::MAX - 1);
        let found: Vec<i64> = sqlx::query_scalar("SELECT meta.search_ids($1, $2, $3, $4)")
            .bind(self.table.id)
            .bind(&terms.text)
            .bind(&terms.inside)
            .bind(cap + 1)
            .fetch_one(conn)
            .await
            .map_err(internal)?;
        Ok((found.len() <= self.search_cap).then_some(found))
    }

    /// Most records [`Self::found_by_index`] reads in tests; the default
    /// is [`SEARCH_IDS_MAX`]. With 0 every search is read the plain way.
    #[doc(hidden)]
    pub fn search_cap(&mut self, cap: usize) {
        self.search_cap = cap;
    }

    /// A filter of the caller together with the read condition of the
    /// table and with what the caller searches for.
    pub(crate) fn within_rule(&self, filter: Option<Compiled>) -> Result<Option<Compiled>, Error> {
        let both = |a: Option<Compiled>, b: Option<Compiled>| match (a, b) {
            (Some(a), Some(b)) => Some(a.and(&b)),
            (a, b) => a.or(b),
        };
        Ok(both(both(self.read_condition()?, filter), self.searched()))
    }

    /// The same, with the search as the records it found by its indexes.
    fn within_rule_among(
        &self,
        filter: Option<Compiled>,
        ids: &[i64],
    ) -> Result<Option<Compiled>, Error> {
        let among = no50kyear_query::among(self.table, ids);
        Ok(Some(match (self.read_condition()?, filter) {
            (Some(a), Some(b)) => a.and(&b).and(&among),
            (Some(a), None) | (None, Some(a)) => a.and(&among),
            (None, None) => among,
        }))
    }

    /// The condition of one test of one field.
    pub(crate) fn compiled_filter(&self, filter: &Filter) -> Result<Compiled, Error> {
        let expr: Expr = serde_json::from_value(filter.to_ast()).map_err(Error::internal)?;
        self.compiled(&expr)
    }

    /// Reads a filter that is one test of one field the caller may read, for
    /// the form that shows it; None for any other expression.
    pub fn simple_filter(&self, expr: &serde_json::Value) -> Option<Filter<'a>> {
        Filter::from_ast(expr, &self.readable()).ok()
    }

    /// Reads a filter of a request: one test of one field the caller may read.
    /// `view.filter_…` (400) for anything else.
    pub fn filter(&self, expr: &serde_json::Value) -> Result<Filter<'a>, Error> {
        Filter::from_ast(expr, &self.readable())
            .map_err(|code| Error::refused(ErrorKind::BadRequest, code))
    }

    /// A table with many rows is sorted only by a field with an index;
    /// without one every page would read and sort all of it (Q37).
    async fn check_sort(&self, conn: &mut PgConnection, field: &Field) -> Result<(), Error> {
        if !sortable(field.ty) {
            return Err(
                Error::refused(ErrorKind::BadRequest, refusal("view.sort_not_for_type"))
                    .param("field", &field.name),
            );
        }
        let column = field.physical_column.as_deref().unwrap_or_default();
        let schema = &self.catalog.workspace.schema_name;
        let (rows, indexed): (Option<i64>, bool) = sqlx::query_as(
            "SELECT (SELECT c.reltuples::bigint FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                     WHERE n.nspname = $1 AND c.relname = $2), \
                    EXISTS (SELECT FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid \
                            JOIN pg_namespace n ON n.oid = c.relnamespace \
                            WHERE n.nspname = $1 AND c.relname = ANY ($3) AND i.indisvalid)",
        )
        .bind(schema)
        .bind(&self.table.physical_name)
        .bind(vec![format!("{column}_ix"), format!("{column}_uq")])
        .fetch_one(conn)
        .await
        .map_err(internal)?;
        // An order by a label is worked out for every record, index or not.
        if (indexed && !by_label(field.ty)) || rows.unwrap_or(0) <= SORT_WITHOUT_INDEX_MAX {
            Ok(())
        } else {
            Err(
                Error::refused(ErrorKind::BadRequest, refusal("view.sort_needs_index"))
                    .param("field", &field.name),
            )
        }
    }

    /// One part of an ordered, filtered table, from `after` on. `what` is
    /// (fields, filter, order), the same for both parts of a page.
    async fn part(
        &self,
        conn: &mut PgConnection,
        what: (&[&Field], Option<&Compiled>, Sort<'_>),
        part: Part,
        after: Option<&After>,
        limit: usize,
    ) -> Result<Vec<Record>, Error> {
        let (fields, filter, sort) = what;
        let (sql, values) = no50kyear_query::select_page(
            self.target(),
            fields,
            filter,
            sort,
            part,
            after,
            limit as u64,
        );
        let rows = sqlx::query_with(sqlx::AssertSqlSafe(sql), values)
            .fetch_all(conn)
            .await
            .map_err(internal)?;
        rows.iter()
            .map(|row| {
                Ok(Self::record(
                    fields,
                    no50kyear_query::read(row, fields).map_err(internal)?,
                ))
            })
            .collect()
    }

    /// A page of records by keyset: no offset, no total count (ADR 4 §6).
    /// Records without a value in the sort field come last in both
    /// directions. `request.not_valid` for a sort field the caller cannot
    /// read or a cursor that does not belong to this order.
    pub async fn page(
        &self,
        conn: &mut PgConnection,
        request: &PageRequest,
    ) -> Result<Page, Error> {
        let fields = self.readable();
        let field = match &request.sort {
            None => None,
            Some(name) => Some(
                *fields
                    .iter()
                    .find(|f| &f.internal_name == name)
                    .ok_or_else(bad_cursor)?,
            ),
        };
        // A rollup has no column to order by (plan 5.3).
        if field.is_some_and(|f| f.settings.rollup.is_some()) {
            return Err(Error::refused(
                ErrorKind::BadRequest,
                refusal("view.sort_not_for_rollup"),
            ));
        }
        let sort = Sort {
            field,
            descending: request.descending,
            linked: field.and_then(|f| self.link_order(f)),
        };
        let filter = match &request.filter {
            Some(expr) => Some(self.condition(expr)?),
            None => None,
        };
        let filter = match self.found_by_index(conn).await? {
            Some(ids) => self.within_rule_among(filter, &ids)?,
            None => self.within_rule(filter)?,
        };
        let filter = filter.as_ref();
        if let (Some(field), None) = (field, &request.after) {
            self.check_sort(conn, field).await?;
        }
        let limit = match request.limit {
            0 => 50,
            n => n.min(PAGE_MAX),
        } as usize;
        if let (Some(first), false) = (field, request.then.is_empty()) {
            return self
                .page_by_keys(conn, request, first, &fields, filter, limit)
                .await;
        }
        let (start, after) = match &request.after {
            Some(cursor) => {
                let (part, after) = self.after(sort, cursor)?;
                (part, Some(after))
            }
            None => (Part::WithValue, None),
        };

        // One more than asked for tells whether there is a next page.
        let mut rows: Vec<(Part, Record)> = Vec::new();
        if start == Part::WithValue {
            let found = self
                .part(
                    conn,
                    (&fields, filter, sort),
                    Part::WithValue,
                    after.as_ref(),
                    limit + 1,
                )
                .await?;
            rows.extend(found.into_iter().map(|r| (Part::WithValue, r)));
        }
        if rows.len() <= limit && sort.field.is_some() {
            // The rows with a value are used up; those without follow, by id.
            let after = if start == Part::WithoutValue {
                after.as_ref()
            } else {
                None
            };
            let wanted = limit + 1 - rows.len();
            let found = self
                .part(
                    conn,
                    (&fields, filter, sort),
                    Part::WithoutValue,
                    after,
                    wanted,
                )
                .await?;
            rows.extend(found.into_iter().map(|r| (Part::WithoutValue, r)));
        }
        // The cursor names the part its row came from; the page after the
        // last row with a value finds that part empty and goes on.
        let next = if rows.len() > limit {
            rows.truncate(limit);
            rows.last()
                .map(|(part, last)| self.cursor(sort, *part, last))
        } else {
            None
        };
        let records = rows.into_iter().map(|(_, record)| record).collect();
        Ok(Page { records, next })
    }

    /// Where a page `offset` records into the list begins (release 1.3):
    /// the cursor of the record before it, found by paging through the
    /// records before it the way `page` does — so the order, the filter and
    /// the rules are those of the page. `Ok(None)`: the list ends before.
    pub async fn skip(
        &self,
        conn: &mut PgConnection,
        request: &PageRequest,
        offset: u32,
    ) -> Result<Option<Option<String>>, Error> {
        let mut left = offset;
        let mut after = request.after.clone();
        while left > 0 {
            let step = PageRequest {
                after: after.clone(),
                limit: left.min(PAGE_MAX),
                ..request.clone()
            };
            let page = self.page(conn, &step).await?;
            left -= (page.records.len() as u32).min(left);
            if left > 0 && page.next.is_none() {
                return Ok(None);
            }
            if page.records.is_empty() {
                return Ok(None);
            }
            after = page.next;
            if after.is_none() {
                // The records before were the last: nothing is left after them.
                return Ok(None);
            }
        }
        Ok(Some(after))
    }

    // ------------------------------------------------------------ writing

    /// A page in an order of several keys. One statement; the cursor holds
    /// the values of the last record in every key.
    async fn page_by_keys(
        &self,
        conn: &mut PgConnection,
        request: &PageRequest,
        first: &'a Field,
        fields: &[&'a Field],
        filter: Option<&Compiled>,
        limit: usize,
    ) -> Result<Page, Error> {
        let mut keys = vec![Key {
            field: first,
            descending: request.descending,
            linked: self.link_order(first),
        }];
        for (name, descending) in &request.then {
            let field = *fields
                .iter()
                .find(|f| &f.internal_name == name)
                .ok_or_else(bad_cursor)?;
            if !sortable(field.ty) {
                return Err(Error::refused(
                    ErrorKind::BadRequest,
                    refusal("view.sort_not_for_type"),
                )
                .param("field", &field.name));
            }
            // A field twice says nothing new.
            if keys.iter().all(|k| k.field.id != field.id) {
                keys.push(Key {
                    field,
                    descending: *descending,
                    linked: self.link_order(field),
                });
            }
        }
        let shape = json!({
            "k": keys.iter().map(|k| k.field.id).collect::<Vec<_>>(),
            "d": keys.iter().map(|k| k.descending).collect::<Vec<_>>(),
        });
        let after = match &request.after {
            None => None,
            Some(cursor) => {
                let read = || -> Option<AfterKeys> {
                    let bytes = URL_SAFE_NO_PAD.decode(cursor).ok()?;
                    let cursor: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
                    if cursor["k"] != shape["k"] || cursor["d"] != shape["d"] {
                        return None;
                    }
                    let given = cursor["v"].as_array()?;
                    if given.len() != keys.len() {
                        return None;
                    }
                    let mut values = Vec::new();
                    for (key, value) in keys.iter().zip(given) {
                        values.push(Value::from_json(key.field.ty, value).ok()?);
                    }
                    Some(AfterKeys {
                        values,
                        id: cursor["i"].as_i64()?,
                    })
                };
                Some(read().ok_or_else(bad_cursor)?)
            }
        };
        let (sql, values) = no50kyear_query::select_sorted(
            self.target(),
            fields,
            filter,
            &keys,
            after.as_ref(),
            limit as u64 + 1,
        );
        let rows = sqlx::query_with(sqlx::AssertSqlSafe(sql), values)
            .fetch_all(conn)
            .await
            .map_err(internal)?;
        let mut records = Vec::with_capacity(rows.len());
        for row in &rows {
            records.push(Self::record(
                fields,
                no50kyear_query::read(row, fields).map_err(internal)?,
            ));
        }
        let next = if records.len() > limit {
            records.truncate(limit);
            records.last().map(|last| {
                let mut cursor = shape.clone();
                cursor["v"] = keys
                    .iter()
                    .map(|k| last.value(k.field.id).to_json())
                    .collect();
                cursor["i"] = json!(last.id);
                URL_SAFE_NO_PAD.encode(cursor.to_string())
            })
        } else {
            None
        };
        Ok(Page { records, next })
    }

    /// The groups of the records a filter leaves, by the values of up to
    /// two fields, each with its number of records and the aggregates asked
    /// for; the first row is the totals of all of them. Without groups: the
    /// totals alone. Up to [`GROUPS_MAX`] groups, in the order of their
    /// values, the records without one last.
    pub async fn groups(
        &self,
        conn: &mut PgConnection,
        filter: Option<&serde_json::Value>,
        by: &[String],
        aggregates: &[(String, Aggregate)],
    ) -> Result<Vec<GroupRow>, Error> {
        let fields = self.readable();
        let find = |name: &String| {
            fields
                .iter()
                .copied()
                .find(|f| &f.internal_name == name)
                .ok_or_else(|| {
                    Error::refused(ErrorKind::BadRequest, refusal("view.filter_field_unknown"))
                })
        };
        let mut groups = Vec::new();
        for name in by {
            let field = find(name)?;
            if !groupable(field.ty) || field.settings.rollup.is_some() {
                return Err(Error::refused(
                    ErrorKind::BadRequest,
                    refusal("view.group_not_for_type"),
                )
                .param("field", &field.name));
            }
            if groups.iter().all(|g: &&Field| g.id != field.id) {
                groups.push(field);
            }
        }
        let mut wanted = Vec::new();
        for (name, aggregate) in aggregates {
            let field = find(name)?;
            if !aggregate.fits(field.ty) {
                return Err(Error::refused(
                    ErrorKind::BadRequest,
                    refusal("view.aggregate_not_for_type"),
                )
                .param("field", &field.name));
            }
            wanted.push((field, *aggregate));
        }
        let filter = match filter {
            Some(expr) => Some(self.condition(expr)?),
            None => None,
        };
        let filter = self.within_rule(filter)?;
        let (sql, values) = no50kyear_query::select_groups(
            self.target(),
            &groups,
            &wanted,
            filter.as_ref(),
            GROUPS_MAX,
        );
        let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
        for value in values {
            query = query.bind(value);
        }
        let rows = query.fetch_all(conn).await.map_err(internal)?;
        rows.iter()
            .map(|row| no50kyear_query::read_group(row, &groups, &wanted).map_err(internal))
            .collect()
    }

    /// Which of these records each rule of conditional formatting holds
    /// for, as the caller reads them (plan 5.3): for each rule, the ids.
    /// A rule that is not a valid condition holds for none.
    pub async fn highlighted(
        &self,
        conn: &mut PgConnection,
        rules: &[no50kyear_core::catalog::Highlight],
        ids: &[i64],
    ) -> Result<Vec<Vec<i64>>, Error> {
        let mut all = Vec::with_capacity(rules.len());
        for rule in rules {
            let Ok(condition) = self.condition(&rule.when) else {
                all.push(Vec::new());
                continue;
            };
            if ids.is_empty() {
                all.push(Vec::new());
                continue;
            }
            let (sql, bound) =
                no50kyear_query::select_ids_where(self.target(), Some(&condition), ids);
            let found: Vec<i64> = sqlx::query_scalar_with(sqlx::AssertSqlSafe(sql), bound)
                .fetch_all(&mut *conn)
                .await
                .map_err(internal)?;
            all.push(found);
        }
        Ok(all)
    }

    /// Checks named values against the table: the field exists, may be
    /// written by the caller, and the value fits its type.
    fn checked(&self, input: &[(String, Value)]) -> Result<Vec<(&'a Field, Value)>, Error> {
        let mut found: Vec<(&Field, Value)> = Vec::new();
        let mut problems = Vec::new();
        for (name, value) in input {
            let Some(field) = self
                .table
                .field(name)
                .filter(|f| f.physical_column.is_some())
            else {
                problems.push(FieldError::new(name.clone(), "field.not_found"));
                continue;
            };
            if !self.may_write(field) {
                problems.push(FieldError::new(name.clone(), "field.not_writable"));
            } else if let Err(code) = value.check(field.ty) {
                problems.push(FieldError::refused(name.clone(), code));
            } else if field.required && value.is_null() {
                problems.push(FieldError::new(name.clone(), "field.required"));
            } else if found.iter().all(|(f, _)| f.id != field.id) {
                found.push((field, value.clone()));
            }
        }
        if problems.is_empty() {
            Ok(found)
        } else {
            Err(Error::not_valid(problems))
        }
    }

    /// What the database said about a write, as an error of the service.
    fn refused(&self, e: sqlx::Error) -> Error {
        let Some(db) = e.as_database_error() else {
            return internal(e);
        };
        let field_of = |object: &str| {
            let column = object
                .strip_suffix("_uq")
                .or_else(|| object.strip_suffix("_nn"))
                .or_else(|| object.strip_suffix("_fk"))
                .or_else(|| object.strip_suffix("_ex"))
                .unwrap_or(object);
            self.table
                .fields
                .iter()
                .find(|f| f.physical_column.as_deref() == Some(column))
                .map(|f| f.internal_name.clone())
        };
        let pg = db.try_downcast_ref::<PgDatabaseError>();
        let field = match db.code().as_deref() {
            // unique_violation
            Some("23505") => db
                .constraint()
                .and_then(field_of)
                .map(|name| FieldError::new(name, "field.not_unique")),
            // exclusion_violation: an appointment that overlaps another (plan 5.1).
            Some("23P01") => db
                .constraint()
                .and_then(field_of)
                .map(|name| FieldError::new(name, "field.overlaps")),
            // not_null_violation, check_violation (the check of a field being made required)
            Some("23502") | Some("23514") => pg
                .and_then(|p| p.column())
                .or(db.constraint())
                .and_then(field_of)
                .map(|name| FieldError::new(name, "field.required")),
            // foreign_key_violation: a link of this table to a record that is not
            // there, or a record of another table that still links to this one.
            // (PostgreSQL 18 reports a key that restricts as restrict_violation.)
            Some("23503") | Some("23001") => match db.constraint().and_then(field_of) {
                Some(name) => Some(FieldError::new(name, "field.link_missing")),
                None => return Error::new(ErrorKind::Conflict, "record.in_use"),
            },
            // insufficient_privilege: a policy or a column grant said no. A
            // policy that refuses the row as it would be afterwards says so
            // (plan amendment 4): the change itself may have been allowed.
            Some("42501") if db.message().contains("new row violates row-level security") => {
                return Error::new(ErrorKind::Forbidden, "record.not_allowed_afterwards");
            }
            Some("42501") => return forbidden(),
            _ => None,
        };
        match field {
            Some(problem) => Error::not_valid(vec![problem]),
            None => internal(e),
        }
    }

    /// Creates a record from (field internal name, value). Fields not named
    /// get their default. Validation failures name the fields.
    pub async fn create(
        &self,
        conn: &mut PgConnection,
        input: &[(String, Value)],
    ) -> Result<Record, Error> {
        self.create_in(conn, input, &mut Chain::default()).await
    }

    /// [`Self::create`] as part of what one write has set going.
    pub(crate) async fn create_in(
        &self,
        conn: &mut PgConnection,
        input: &[(String, Value)],
        chain: &mut Chain,
    ) -> Result<Record, Error> {
        if !self.may(Action::Create) {
            return Err(forbidden());
        }
        let values = self.checked(input)?;
        // A required field that is not named and has no default would be empty.
        let missing: Vec<FieldError> = self
            .table
            .active_fields()
            .filter(|f| f.required && f.default_value.is_none() && f.physical_column.is_some())
            .filter(|f| values.iter().all(|(given, _)| given.id != f.id))
            .map(|f| FieldError::new(f.internal_name.clone(), "field.required"))
            .collect();
        if !missing.is_empty() {
            return Err(Error::not_valid(missing));
        }
        self.offered(conn, &values, None).await?;
        let (sql, bound) = no50kyear_query::insert(self.target(), &values);
        let mut point = conn.begin().await.map_err(internal)?;
        let id: i64 = sqlx::query_scalar_with(sqlx::AssertSqlSafe(sql), bound)
            .fetch_one(&mut *point)
            .await
            .map_err(|e| self.refused(e))?;
        if !self.automated(Event::Create) {
            point.commit().await.map_err(internal)?;
            return self.get(conn, id).await;
        }
        let made = self.get(&mut point, id).await?;
        self.automate(&mut point, Event::Create, id, None, chain)
            .await?;
        point.commit().await.map_err(internal)?;
        // An automation may have deleted it again: then as it was made.
        Ok(self.find(conn, id).await?.unwrap_or(made))
    }

    /// Why a write that named an id and a revision touched no row.
    async fn why_not(&self, conn: &mut PgConnection, id: i64, rev: Option<i64>) -> Error {
        match self.find(conn, id).await {
            Err(e) => e,
            Ok(None) => not_found(id),
            Ok(Some(current)) if rev.is_some_and(|rev| rev != current.rev) => conflict(current.rev),
            // Visible, same revision, and still not changed: a rule forbids it.
            Ok(Some(_)) => forbidden(),
        }
    }

    /// Changes fields of a record that still has the revision `rev`.
    /// `record.conflict` if someone changed it meanwhile (the caller shows
    /// the current state); fields whose value stays the same do not count
    /// as a change, and a call that changes nothing changes no revision.
    pub async fn update(
        &self,
        conn: &mut PgConnection,
        id: i64,
        rev: i64,
        changes: &[(String, Value)],
    ) -> Result<Record, Error> {
        self.update_in(conn, id, rev, changes, &mut Chain::default())
            .await
    }

    /// [`Self::update`] by the job of an automation after its write (a PDF
    /// kept in a field, plan 6.5b): that automation counts as running for
    /// the record, so the change does not set it going again.
    pub async fn update_for_automation(
        &self,
        conn: &mut PgConnection,
        id: i64,
        rev: i64,
        changes: &[(String, Value)],
        automation: (i64, &str),
    ) -> Result<Record, Error> {
        let mut chain = Chain::default();
        chain.running_for(automation.0, id, automation.1);
        self.update_in(conn, id, rev, changes, &mut chain).await
    }

    /// [`Self::update`] as part of what one write has set going.
    pub(crate) async fn update_in(
        &self,
        conn: &mut PgConnection,
        id: i64,
        rev: i64,
        changes: &[(String, Value)],
        chain: &mut Chain,
    ) -> Result<Record, Error> {
        if !self.may(Action::Edit) {
            return Err(forbidden());
        }
        let values = self.checked(changes)?;
        let current = self.get(conn, id).await?;
        if current.rev != rev {
            return Err(conflict(current.rev));
        }
        let changed: Vec<(&Field, Value)> = values
            .into_iter()
            .filter(|(field, value)| current.value(field.id) != value)
            .collect();
        if changed.is_empty() {
            return Ok(current);
        }
        self.offered(conn, &changed, Some(&current)).await?;
        // The record as it was, for the automations that look at it.
        let before = match self.automated(Event::Update) {
            true => self.row(conn, id).await?,
            false => None,
        };
        let (sql, bound) = no50kyear_query::update(self.target(), id, rev, &changed);
        let mut point = conn.begin().await.map_err(internal)?;
        let done: Option<i64> = sqlx::query_scalar_with(sqlx::AssertSqlSafe(sql), bound)
            .fetch_optional(&mut *point)
            .await
            .map_err(|e| self.refused(e))?;
        let Some(before) = before.filter(|_| done.is_some()) else {
            point.commit().await.map_err(internal)?;
            return match done {
                Some(_) => self.get(conn, id).await,
                None => Err(self.why_not(conn, id, Some(rev)).await),
            };
        };
        let written = self.get(&mut point, id).await?;
        self.automate(&mut point, Event::Update, id, Some(&before), chain)
            .await?;
        point.commit().await.map_err(internal)?;
        Ok(self.find(conn, id).await?.unwrap_or(written))
    }

    /// Deletes a record; with `rev`, only if it still has that revision.
    ///
    /// Records that link to it through a relation that says "delete the
    /// linking records too" are deleted first, one by one, as the caller:
    /// the rules of their table are asked and their history names the
    /// caller. If the caller cannot delete every one of them — one they
    /// do not see is enough — nothing is deleted
    /// (`record.cascade_forbidden`).
    pub async fn delete(
        &self,
        conn: &mut PgConnection,
        id: i64,
        rev: Option<i64>,
    ) -> Result<(), Error> {
        self.delete_in(conn, id, rev, &mut Chain::default()).await
    }

    /// [`Self::delete`] as part of what one write has set going.
    pub(crate) async fn delete_in(
        &self,
        conn: &mut PgConnection,
        id: i64,
        rev: Option<i64>,
        chain: &mut Chain,
    ) -> Result<(), Error> {
        self.delete_with(conn, id, rev, &mut Vec::new(), chain)
            .await
    }

    /// The link fields of other tables (and this one) whose records go
    /// when a record of this table goes.
    fn cascading(&self) -> Vec<(&'a Table, &'a Field)> {
        self.catalog
            .tables()
            .iter()
            .filter(|t| t.state == no50kyear_core::catalog::TableState::Active)
            .flat_map(|t| t.fields.iter().map(move |f| (t, f)))
            .filter(|(_, f)| {
                f.state == FieldState::Active
                    && f.ty == FieldType::LinkOne
                    && f.physical_column.is_some()
                    && f.link.as_ref().is_some_and(|link| {
                        link.target_tbl_id == self.table.id
                            && self.catalog.relation(link.relation_id).is_some_and(|r| {
                                r.on_delete == no50kyear_core::catalog::OnDelete::Cascade
                            })
                    })
            })
            .collect()
    }

    /// `going`: the records whose deletion is under way further up, as
    /// (table, record) — records that link to each other in a circle must
    /// not be gone into twice.
    fn delete_with<'s>(
        &'s self,
        conn: &'s mut PgConnection,
        id: i64,
        rev: Option<i64>,
        going: &'s mut Vec<(i64, i64)>,
        chain: &'s mut Chain,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 's>> {
        Box::pin(async move {
            if !self.may(Action::Delete) {
                return Err(forbidden());
            }
            let cascade_forbidden = || Error::new(ErrorKind::Forbidden, "record.cascade_forbidden");
            let mut point = conn.begin().await.map_err(internal)?;
            // The automations of a deletion run first, on the whole record.
            if self.automated(Event::Delete) {
                let Some(before) = self.row(&mut point, id).await? else {
                    drop(point);
                    return Err(self.why_not(conn, id, rev).await);
                };
                if rev.is_some_and(|rev| rev != before.rev) {
                    drop(point);
                    return Err(conflict(before.rev));
                }
                self.automate(&mut point, Event::Delete, id, Some(&before), chain)
                    .await?;
                // One of them deleted it already.
                if self.row(&mut point, id).await?.is_none() {
                    point.commit().await.map_err(internal)?;
                    return Ok(());
                }
            }
            let cascading = self.cascading();
            let mut cascaded = false;
            if !cascading.is_empty() {
                // Only a record that is there, in the revision asked for, takes others along.
                match self.find(&mut point, id).await? {
                    Some(record) if rev.is_none_or(|rev| rev == record.rev) => {}
                    _ => {
                        drop(point);
                        return Err(self.why_not(conn, id, rev).await);
                    }
                }
                going.push((self.table.id, id));
                for (table, field) in cascading {
                    let Some(link) = &field.link else { continue };
                    // All that link to it, whatever the caller may see …
                    let all: i64 = sqlx::query_scalar("SELECT meta.linking_count($1, $2)")
                        .bind(link.relation_id)
                        .bind(id)
                        .fetch_one(&mut *point)
                        .await
                        .map_err(internal)?;
                    if all == 0 {
                        continue;
                    }
                    // … and those the caller sees.
                    let linking = self.on(table);
                    let (sql, bound) = no50kyear_query::select_linking(linking.target(), field, id);
                    let seen: Vec<i64> = sqlx::query_scalar_with(sqlx::AssertSqlSafe(sql), bound)
                        .fetch_all(&mut *point)
                        .await
                        .map_err(internal)?;
                    if seen.len() as i64 != all || !linking.may(Action::Delete) {
                        return Err(cascade_forbidden());
                    }
                    for child in seen {
                        if going.contains(&(table.id, child)) {
                            continue;
                        }
                        linking
                            .delete_with(&mut point, child, None, going, chain)
                            .await
                            .map_err(|e| match e.kind {
                                ErrorKind::Forbidden | ErrorKind::NotFound => cascade_forbidden(),
                                _ => e,
                            })?;
                        cascaded = true;
                    }
                }
                going.pop();
            }
            let (sql, bound) = no50kyear_query::delete(self.target(), id, rev);
            let done: Option<i64> = sqlx::query_scalar_with(sqlx::AssertSqlSafe(sql), bound)
                .fetch_optional(&mut *point)
                .await
                .map_err(|e| self.refused(e))?;
            // In a circle of links the database has taken the record
            // already, with the last one that linked to it.
            if done.is_none() && !cascaded {
                drop(point);
                return Err(self.why_not(conn, id, rev).await);
            }
            point.commit().await.map_err(internal)?;
            Ok(())
        })
    }
}

/// Most records a search reads by its indexes before it is read the
/// plain way (PROGRESS Q158 d): enough for every search that is rare in
/// a large table, few enough to read in milliseconds.
pub const SEARCH_IDS_MAX: usize = 1_000;
