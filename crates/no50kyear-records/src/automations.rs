// SPDX-License-Identifier: MIT OR Apache-2.0

//! The automations of a table as definitions (plan 6.1a): made, changed,
//! switched on and off, ordered and deleted by the administrators of the
//! workspace, each save a version of its own (`step6-goal.md` Q8). What
//! they do when a record is written is 6.2.
//!
//! An automation is checked against the catalog when it is saved: what it
//! names must be there and fit, its condition must compile like a filter,
//! the values it writes must have the type of the field they go to.

use crate::{Records, forbidden, internal};
use chrono::{DateTime, Utc};
use no50kyear_core::automation::{
    ACTIONS_MAX, ASSIGNS_MAX, AUTOMATIONS_MAX, Action, Assign, AutomationDef, Event, MESSAGE_MAX,
    Mode, OLD, RECIPIENTS_MAX, Recipient, Trigger, expression, reads_old,
};
use no50kyear_core::catalog::{
    Automation, Field, FieldState, FieldType, RunAs, Table, internal_name_from, is_internal_name,
};
use no50kyear_core::document::{decode, encode};
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use no50kyear_core::expr::{self, Eval, Ty};
use no50kyear_core::i18n::Locale;
use no50kyear_query::{Scope, Session};
use serde_json::Value;
use sqlx::PgConnection;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// What an automation is made or changed with.
#[derive(Debug, Clone)]
pub struct AutomationInput {
    pub name: String,
    /// Empty: made from the name (for a new automation) or left as it is.
    pub internal_name: String,
    pub run_as: RunAs,
    pub def: AutomationDef,
}

/// One run of an automation, from its execution log (plan 6.1c).
#[derive(Debug, Clone, PartialEq)]
pub struct AutomationRun {
    pub version: i32,
    pub record: Option<i64>,
    /// `create`, `update` or `delete`.
    pub event: String,
    /// `done`, `refused` or `failed`.
    pub outcome: String,
    /// Why it was refused or failed: the error code and its parameters.
    pub code: Option<String>,
    pub params: Vec<(String, String)>,
    pub duration_ms: i32,
    /// Who wrote (or "Automation"); None if they are no longer a member.
    pub ran_by: Option<String>,
    pub ran_at: DateTime<Utc>,
}

/// A saved version of an automation.
#[derive(Debug, Clone, PartialEq)]
pub struct AutomationVersion {
    pub version: i32,
    pub name: String,
    pub run_as: RunAs,
    /// None for a definition this release cannot read.
    pub def: Option<AutomationDef>,
    pub saved_by: Option<Uuid>,
    pub saved_at: DateTime<Utc>,
}

/// A row of `meta.automation_version` as it is read.
type VersionRow = (i32, String, String, Value, Option<Uuid>, DateTime<Utc>);

fn no_automation() -> Error {
    Error::new(ErrorKind::NotFound, "automation.not_found")
}

fn bad(problem: FieldError) -> Error {
    Error::not_valid(vec![problem])
}

/// Whether a field can stand in an expression of an automation and be set
/// by one: in use, with a column, written by people (not calculated) and
/// of a type the expressions know.
fn settable(field: &Field) -> bool {
    field.state == FieldState::Active
        && field.physical_column.is_some()
        && field.settings.formula.is_none()
        && field.settings.rollup.is_none()
        && Ty::of(field.ty).is_some()
}

impl<'a> Records<'a> {
    /// The automations of this table, in their order. For administrators;
    /// nobody else sees them.
    pub fn automations(&self) -> Vec<&'a Automation> {
        if !self.is_admin() {
            return Vec::new();
        }
        self.catalog.automations(self.table.id).collect()
    }

    fn own_automation(&self, name: &str) -> Result<&'a Automation, Error> {
        if !self.is_admin() {
            return Err(forbidden());
        }
        self.catalog
            .automation(self.table.id, name)
            .ok_or_else(no_automation)
    }

    fn active_in(table: &'a Table, name: &str) -> Option<&'a Field> {
        table
            .fields
            .iter()
            .find(|f| f.internal_name == name && f.state == FieldState::Active)
    }

    /// The types the evaluator knows of this table's record: every field
    /// that can stand in an expression, and each again as it was before
    /// the change (`old:<name>`).
    fn automation_types(&self) -> expr::Types {
        let mut own = HashMap::new();
        for field in self.table.fields.iter().filter(|f| settable(f)) {
            let Some(ty) = Ty::of(field.ty) else { continue };
            let t = expr::FieldType { ty, target: None };
            own.insert(format!("{OLD}{}", field.internal_name), t.clone());
            own.insert(field.internal_name.clone(), t);
        }
        HashMap::from([(self.table.internal_name.clone(), own)])
    }

    /// Whether an automation holds together for this table: its trigger,
    /// its condition, and that every action names what is there and writes
    /// values of the right type.
    pub fn check_automation(&self, def: &AutomationDef) -> Result<(), Error> {
        let unknown = |name: &str| {
            bad(FieldError::new("definition", "automation.field_unknown").param("field", name))
        };
        let events: &[Event] = match &def.trigger {
            Trigger::Record { events, fields } => {
                let distinct: HashSet<&Event> = events.iter().collect();
                if events.is_empty() || distinct.len() != events.len() {
                    return Err(bad(FieldError::new(
                        "definition",
                        "automation.trigger_not_valid",
                    )));
                }
                // "When one of these changes" is a question about a change only.
                if !fields.is_empty() && !events.contains(&Event::Update) {
                    return Err(bad(FieldError::new(
                        "definition",
                        "automation.trigger_not_valid",
                    )));
                }
                for name in fields {
                    let field = Self::active_in(self.table, name).ok_or_else(|| unknown(name))?;
                    if field.physical_column.is_none() {
                        return Err(unknown(name));
                    }
                }
                events
            }
            Trigger::Schedule { cron, time_zone } => {
                if no50kyear_jobs::schedule::next_run(cron, time_zone, Utc::now()).is_err() {
                    return Err(bad(FieldError::new(
                        "definition",
                        "automation.schedule_not_valid",
                    )));
                }
                // No change to refuse, nothing before a change.
                let refuses = def
                    .actions
                    .iter()
                    .any(|a| matches!(a, Action::Refuse { .. }));
                let reads_before = def
                    .actions
                    .iter()
                    .flat_map(|a| a.assigns())
                    .any(|a| reads_old(&a.value));
                if refuses || reads_before {
                    return Err(bad(FieldError::new(
                        "definition",
                        "automation.actions_not_valid",
                    )));
                }
                &[]
            }
        };

        if let Some(condition) = &def.condition {
            // The value before the change is for what an action writes.
            if reads_old(condition) {
                return Err(bad(FieldError::new(
                    "definition",
                    "automation.condition_not_valid",
                )));
            }
            let parsed = expression(condition, false).map_err(|_| {
                bad(FieldError::new(
                    "definition",
                    "automation.condition_not_valid",
                ))
            })?;
            // An automation is the administrator's, not the caller's
            // request: it may name every field of the table.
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
                &parsed,
                self.table,
                &scope,
                &Session::of(self.catalog.workspace.id),
            )
            .map_err(|_| {
                bad(FieldError::new(
                    "definition",
                    "automation.condition_not_valid",
                ))
            })?;
        }

        if def.actions.is_empty() || def.actions.len() > ACTIONS_MAX {
            return Err(bad(FieldError::new(
                "definition",
                "automation.actions_not_valid",
            )));
        }
        let types = self.automation_types();
        let ctx = expr::Ctx {
            user: Uuid::nil().to_string(),
            roles: Vec::new(),
            today: "2026-01-01".into(),
            now: "2026-01-01T00:00:00Z".into(),
            tz: "UTC".into(),
        };
        let eval = Eval {
            types: &types,
            ctx: &ctx,
        };
        let empty = expr::Record::default();
        // A value fits a field if it has the field's type; adding and
        // taking away are for numbers.
        let fits = |target: &'a Table, assign: &Assign| -> Result<(), Error> {
            let wrong = || {
                bad(FieldError::new("definition", "automation.value_not_valid")
                    .param("field", &assign.field))
            };
            let field =
                Self::active_in(target, &assign.field).ok_or_else(|| unknown(&assign.field))?;
            if !settable(field) {
                return Err(wrong());
            }
            let ty = Ty::of(field.ty).ok_or_else(wrong)?;
            let parsed = expression(&assign.value, true).map_err(|_| wrong())?;
            let (got, _) = eval
                .value_of(&parsed, &empty, &self.table.internal_name)
                .map_err(|_| wrong())?;
            if got != ty || (assign.mode != Mode::Set && ty != Ty::Number) {
                return Err(wrong());
            }
            Ok(())
        };
        let assigns = |target: &'a Table, set: &[Assign], may_be_empty: bool| {
            if (set.is_empty() && !may_be_empty) || set.len() > ASSIGNS_MAX {
                return Err(bad(FieldError::new(
                    "definition",
                    "automation.actions_not_valid",
                )));
            }
            let mut seen = HashSet::new();
            for assign in set {
                if !seen.insert(assign.field.as_str()) {
                    return Err(bad(FieldError::new(
                        "definition",
                        "automation.actions_not_valid",
                    )));
                }
                fits(target, assign)?;
            }
            Ok(())
        };
        // A link field of this table, and the table it leads to.
        let link_of = |name: &str| -> Result<&'a Table, Error> {
            let field = Self::active_in(self.table, name).ok_or_else(|| unknown(name))?;
            field
                .link
                .as_ref()
                .filter(|_| field.ty.is_link())
                .and_then(|l| self.catalog.table_by_id(l.target_tbl_id))
                .ok_or_else(|| unknown(name))
        };
        for action in &def.actions {
            match action {
                Action::SetField { set } => {
                    // A record that is deleted has nothing to set.
                    if events.contains(&Event::Delete) {
                        return Err(bad(FieldError::new(
                            "definition",
                            "automation.actions_not_valid",
                        )));
                    }
                    assigns(self.table, set, false)?;
                }
                Action::CreateRecord { table, link, set } => {
                    let target = self
                        .catalog
                        .table(table)
                        .filter(|t| t.state == no50kyear_core::catalog::TableState::Active)
                        .ok_or_else(|| {
                            bad(FieldError::new("definition", "automation.table_unknown")
                                .param("table", table))
                        })?;
                    if let Some(link) = link {
                        let field = Self::active_in(target, link).ok_or_else(|| unknown(link))?;
                        let leads_here = field.ty == FieldType::LinkOne
                            && field
                                .link
                                .as_ref()
                                .is_some_and(|l| l.target_tbl_id == self.table.id);
                        // A deleted record cannot be linked to.
                        if !leads_here || events.contains(&Event::Delete) {
                            return Err(bad(FieldError::new(
                                "definition",
                                "automation.actions_not_valid",
                            )));
                        }
                        if set.iter().any(|a| a.field == *link) {
                            return Err(bad(FieldError::new(
                                "definition",
                                "automation.actions_not_valid",
                            )));
                        }
                    }
                    assigns(target, set, true)?;
                }
                Action::UpdateLinked { link, set } => {
                    let target = link_of(link)?;
                    assigns(target, set, false)?;
                }
                Action::DeleteRecord { link } => match link {
                    Some(link) => {
                        link_of(link)?;
                    }
                    None if events.contains(&Event::Delete) => {
                        return Err(bad(FieldError::new(
                            "definition",
                            "automation.actions_not_valid",
                        )));
                    }
                    None => {}
                },
                Action::SendMail { to, mail, attach } => {
                    let wrong = || bad(FieldError::new("definition", "automation.mail_not_valid"));
                    if to.is_empty() || to.len() > RECIPIENTS_MAX {
                        return Err(wrong());
                    }
                    for recipient in to {
                        match recipient {
                            Recipient::Field { field } | Recipient::User { field } => {
                                let wanted = match recipient {
                                    Recipient::Field { .. } => FieldType::Email,
                                    _ => FieldType::User,
                                };
                                let found = Self::active_in(self.table, field)
                                    .ok_or_else(|| unknown(field))?;
                                if found.ty != wanted {
                                    return Err(wrong());
                                }
                            }
                            Recipient::Role { role } => {
                                let known = matches!(role.as_str(), "admin" | "editor" | "viewer")
                                    || role.strip_prefix('r').is_some_and(|n| {
                                        !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
                                    });
                                if !known {
                                    return Err(wrong());
                                }
                            }
                            Recipient::Address { address } => {
                                if !no50kyear_core::value::is_email(address.trim()) {
                                    return Err(wrong());
                                }
                            }
                        }
                    }
                    if let Some(problem) = mail.problems().into_iter().next() {
                        return Err(bad(problem));
                    }
                    if mail
                        .other
                        .keys()
                        .any(|lang| Locale::from_code(lang).is_none())
                    {
                        return Err(wrong());
                    }
                    for name in mail.placeholders() {
                        Self::active_in(self.table, &name).ok_or_else(|| unknown(&name))?;
                    }
                    if let Some(print) = attach {
                        // A deleted record has nothing to print.
                        if events.contains(&Event::Delete) {
                            return Err(wrong());
                        }
                        self.usable_print(print).map_err(|_| {
                            bad(FieldError::new("definition", "automation.print_unknown")
                                .param("print", print))
                        })?;
                    }
                }
                Action::AttachPdf { print, field } => {
                    let found = Self::active_in(self.table, field).ok_or_else(|| unknown(field))?;
                    if events.contains(&Event::Delete)
                        || !matches!(found.ty, FieldType::File | FieldType::Files)
                    {
                        return Err(bad(FieldError::new(
                            "definition",
                            "automation.actions_not_valid",
                        )));
                    }
                    self.usable_print(print).map_err(|_| {
                        bad(FieldError::new("definition", "automation.print_unknown")
                            .param("print", print))
                    })?;
                }
                Action::RunScript { script } => {
                    let known = self.catalog.scripts(self.table.app_id).any(|s| {
                        s.kind == "server" && s.internal_name == *script && s.published > 0
                    });
                    if !known {
                        return Err(bad(FieldError::new(
                            "definition",
                            "automation.script_unknown",
                        )
                        .param("script", script)));
                    }
                }
                Action::CallConnection { connection, action } => {
                    let known = self
                        .catalog
                        .connection(connection)
                        .is_some_and(|c| c.def.action(action).is_some());
                    if !known {
                        return Err(bad(FieldError::new(
                            "definition",
                            "automation.connection_unknown",
                        )
                        .param("connection", connection)
                        .param("action", action)));
                    }
                }
                Action::CallWebhook { webhook } => {
                    if self.catalog.webhook(webhook).is_none() {
                        return Err(bad(FieldError::new(
                            "definition",
                            "automation.webhook_unknown",
                        )
                        .param("webhook", webhook)));
                    }
                }
                Action::Refuse { message, other } => {
                    let fine = |t: &str| {
                        !t.trim().is_empty()
                            && t.chars().count() <= MESSAGE_MAX
                            && !t.chars().any(|c| c.is_control() && c != '\n')
                    };
                    if !fine(message)
                        || other
                            .iter()
                            .any(|(lang, t)| Locale::from_code(lang).is_none() || !fine(t))
                    {
                        return Err(bad(FieldError::new(
                            "definition",
                            "automation.message_not_valid",
                        )));
                    }
                }
            }
        }
        Ok(())
    }

    /// A scheduled automation has no writer to act as.
    fn check_run_as(input: &AutomationInput) -> Result<(), Error> {
        if matches!(input.def.trigger, Trigger::Schedule { .. })
            && input.run_as != RunAs::Automation
        {
            return Err(bad(FieldError::new(
                "run_as",
                "automation.schedule_runs_as_automation",
            )));
        }
        Ok(())
    }

    fn checked_automation_name(name: &str) -> Result<String, Error> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 200 || name.chars().any(char::is_control) {
            return Err(bad(FieldError::new("name", "structure.name_not_valid")));
        }
        Ok(name.to_string())
    }

    async fn automation_name_taken(
        &self,
        conn: &mut PgConnection,
        name: &str,
    ) -> Result<bool, Error> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM meta.automation WHERE tbl_id = $1 AND internal_name = $2)",
        )
        .bind(self.table.id)
        .bind(name)
        .fetch_one(conn)
        .await
        .map_err(internal)
    }

    async fn automation_internal_name(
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
            let base = internal_name_from(name, "automation");
            let mut candidate = base.clone();
            let mut n = 2;
            while self.automation_name_taken(conn, &candidate).await? {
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
        if self.automation_name_taken(conn, given).await? {
            return Err(bad(FieldError::new(
                "internal_name",
                "structure.internal_name_taken",
            )));
        }
        Ok(given.to_string())
    }

    async fn announce_automations(&self, conn: &mut PgConnection) -> Result<(), Error> {
        sqlx::query("SELECT meta.announce_definitions($1)")
            .bind(self.catalog.workspace.id)
            .execute(conn)
            .await
            .map_err(internal)?;
        Ok(())
    }

    async fn keep_version(
        &self,
        conn: &mut PgConnection,
        automation: i64,
        version: i32,
        name: &str,
        input: &AutomationInput,
    ) -> Result<(), Error> {
        sqlx::query(
            "INSERT INTO meta.automation_version (automation_id, workspace_id, version, name, run_as, def, saved_by) \
             VALUES ($1, $2, $3, $4, $5, $6, (SELECT meta.ctx_user()))",
        )
        .bind(automation)
        .bind(self.catalog.workspace.id)
        .bind(version)
        .bind(name)
        .bind(input.run_as.as_str())
        .bind(encode(&input.def))
        .execute(conn)
        .await
        .map_err(internal)?;
        Ok(())
    }

    /// A new automation of this table, switched on, as version 1. Returns
    /// its internal name. For administrators of the workspace.
    pub async fn create_automation(
        &self,
        conn: &mut PgConnection,
        input: &AutomationInput,
    ) -> Result<String, Error> {
        if !self.is_admin() {
            return Err(forbidden());
        }
        let name = Self::checked_automation_name(&input.name)?;
        self.check_automation(&input.def)?;
        Self::check_run_as(input)?;
        let existing: i64 =
            sqlx::query_scalar("SELECT count(*) FROM meta.automation WHERE tbl_id = $1")
                .bind(self.table.id)
                .fetch_one(&mut *conn)
                .await
                .map_err(internal)?;
        if existing >= AUTOMATIONS_MAX {
            return Err(Error::new(ErrorKind::Conflict, "automation.too_many"));
        }
        let internal_name = self
            .automation_internal_name(conn, &input.internal_name, &name, None)
            .await?;
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO meta.automation (workspace_id, tbl_id, name, internal_name, position, run_as, def, updated_by, kind) \
             VALUES ($1, $2, $3, $4, (SELECT coalesce(max(position), 0) + 1 FROM meta.automation WHERE tbl_id = $2), \
                     $5, $6, (SELECT meta.ctx_user()), $7) \
             RETURNING id",
        )
        .bind(self.catalog.workspace.id)
        .bind(self.table.id)
        .bind(&name)
        .bind(&internal_name)
        .bind(input.run_as.as_str())
        .bind(encode(&input.def))
        .bind(input.def.trigger.kind())
        .fetch_one(&mut *conn)
        .await
        .map_err(internal)?;
        self.keep_version(conn, id, 1, &name, input).await?;
        self.announce_automations(conn).await?;
        Ok(internal_name)
    }

    /// Saves an automation that still has the revision `rev` as its next
    /// version. Returns its internal name afterwards.
    pub async fn update_automation(
        &self,
        conn: &mut PgConnection,
        automation: &str,
        rev: i64,
        input: &AutomationInput,
    ) -> Result<String, Error> {
        let current = self.own_automation(automation)?;
        let name = Self::checked_automation_name(&input.name)?;
        self.check_automation(&input.def)?;
        Self::check_run_as(input)?;
        let internal_name = self
            .automation_internal_name(
                conn,
                &input.internal_name,
                &name,
                Some(&current.internal_name),
            )
            .await?;
        let version: Option<i32> = sqlx::query_scalar(
            "UPDATE meta.automation SET name = $3, internal_name = $4, run_as = $5, def = $6, kind = $7, \
                    version = version + 1, rev = rev + 1, updated_by = (SELECT meta.ctx_user()), updated_at = now() \
             WHERE id = $1 AND rev = $2 RETURNING version",
        )
        .bind(current.id)
        .bind(rev)
        .bind(&name)
        .bind(&internal_name)
        .bind(input.run_as.as_str())
        .bind(encode(&input.def))
        .bind(input.def.trigger.kind())
        .fetch_optional(&mut *conn)
        .await
        .map_err(internal)?;
        let Some(version) = version else {
            return Err(
                Error::new(ErrorKind::Conflict, "record.conflict").param("rev", current.rev)
            );
        };
        self.keep_version(conn, current.id, version, &name, input)
            .await?;
        self.announce_automations(conn).await?;
        Ok(internal_name)
    }

    /// Switches an automation that still has the revision `rev` on or off.
    /// Its definition and version stay as they are.
    pub async fn enable_automation(
        &self,
        conn: &mut PgConnection,
        automation: &str,
        rev: i64,
        enabled: bool,
    ) -> Result<(), Error> {
        let current = self.own_automation(automation)?;
        let done = sqlx::query(
            "UPDATE meta.automation SET enabled = $3, rev = rev + 1, updated_by = (SELECT meta.ctx_user()), \
                    updated_at = now() \
             WHERE id = $1 AND rev = $2",
        )
        .bind(current.id)
        .bind(rev)
        .bind(enabled)
        .execute(&mut *conn)
        .await
        .map_err(internal)?
        .rows_affected();
        if done == 0 {
            return Err(
                Error::new(ErrorKind::Conflict, "record.conflict").param("rev", current.rev)
            );
        }
        self.announce_automations(conn).await
    }

    /// Puts the automations of this table in this order: the ones named,
    /// then the others as they were. They run in that order.
    pub async fn order_automations(
        &self,
        conn: &mut PgConnection,
        names: &[String],
    ) -> Result<(), Error> {
        if !self.is_admin() {
            return Err(forbidden());
        }
        let mut order: Vec<&Automation> = Vec::new();
        for name in names {
            let found = self
                .catalog
                .automation(self.table.id, name)
                .ok_or_else(no_automation)?;
            if !order.iter().any(|a| a.id == found.id) {
                order.push(found);
            }
        }
        for rest in self.catalog.automations(self.table.id) {
            if !order.iter().any(|a| a.id == rest.id) {
                order.push(rest);
            }
        }
        for (i, a) in order.iter().enumerate() {
            sqlx::query("UPDATE meta.automation SET position = $2 WHERE id = $1")
                .bind(a.id)
                .bind(i as i32 + 1)
                .execute(&mut *conn)
                .await
                .map_err(internal)?;
        }
        self.announce_automations(conn).await
    }

    /// Deletes an automation with its versions.
    pub async fn delete_automation(
        &self,
        conn: &mut PgConnection,
        automation: &str,
    ) -> Result<(), Error> {
        let current = self.own_automation(automation)?;
        sqlx::query("DELETE FROM meta.automation WHERE id = $1")
            .bind(current.id)
            .execute(&mut *conn)
            .await
            .map_err(internal)?;
        self.announce_automations(conn).await
    }

    /// The latest runs of an automation, at most `limit`, the latest
    /// first. Administrators only.
    pub async fn automation_runs(
        &self,
        conn: &mut PgConnection,
        automation: &str,
        limit: i64,
    ) -> Result<Vec<AutomationRun>, Error> {
        let current = self.own_automation(automation)?;
        type RunRow = (
            i32,
            Option<i64>,
            String,
            String,
            Option<String>,
            Option<Value>,
            i32,
            Option<String>,
            DateTime<Utc>,
        );
        let rows: Vec<RunRow> = sqlx::query_as(
            "SELECT r.version, r.record_id, r.event, r.outcome, r.code, r.params, r.duration_ms, \
                    m.display_name, r.ran_at \
             FROM meta.automation_run r \
             LEFT JOIN meta.workspace_members($2) m ON m.user_id = r.ran_by \
             WHERE r.automation_id = $1 ORDER BY r.ran_at DESC, r.id DESC LIMIT $3",
        )
        .bind(current.id)
        .bind(self.catalog.workspace.id)
        .bind(limit.clamp(1, 1000))
        .fetch_all(&mut *conn)
        .await
        .map_err(internal)?;
        Ok(rows
            .into_iter()
            .map(
                |(version, record, event, outcome, code, params, duration_ms, ran_by, ran_at)| {
                    AutomationRun {
                        version,
                        record,
                        event,
                        outcome,
                        code,
                        params: params
                            .as_ref()
                            .and_then(Value::as_object)
                            .into_iter()
                            .flatten()
                            .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string()))
                            .collect(),
                        duration_ms,
                        ran_by,
                        ran_at,
                    }
                },
            )
            .collect())
    }

    /// The saved versions of an automation, the latest first.
    pub async fn automation_versions(
        &self,
        conn: &mut PgConnection,
        automation: &str,
    ) -> Result<Vec<AutomationVersion>, Error> {
        let current = self.own_automation(automation)?;
        let rows: Vec<VersionRow> = sqlx::query_as(
            "SELECT version, name, run_as, def, saved_by, saved_at FROM meta.automation_version \
             WHERE automation_id = $1 ORDER BY version DESC",
        )
        .bind(current.id)
        .fetch_all(&mut *conn)
        .await
        .map_err(internal)?;
        Ok(rows
            .into_iter()
            .map(
                |(version, name, run_as, def, saved_by, saved_at)| AutomationVersion {
                    version,
                    name,
                    run_as: RunAs::parse(&run_as).unwrap_or(RunAs::Writer),
                    def: decode(&def).ok(),
                    saved_by,
                    saved_at,
                },
            )
            .collect())
    }
}
