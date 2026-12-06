// SPDX-License-Identifier: MIT OR Apache-2.0

//! The automations of a write (plan 6.2a, step6-goal.md Q4–Q6): when
//! `Records` makes, changes or deletes a record, the automations of its
//! table that are on, whose trigger and condition fit, run their actions in
//! the same transaction, inside the savepoint of the write — an action that
//! fails, or a refusal, takes the write back with it, and the caller's
//! transaction goes on as before.
//!
//! * The condition is compiled to SQL like a filter, on every field of the
//!   table, and asked of the record as it is after the write (before it,
//!   for a deletion).
//! * The values are decided in Rust ([`Eval::value_of`]) on that record;
//!   `old:<name>` is the value before the change.
//! * An action writes through `Records` again, as the writer (under their
//!   rules) or, for an automation that runs as automation, as the
//!   workspace's automation principal (migration 23): its token is set in
//!   the transaction for the actions and the writer's set back afterwards.
//! * What an action writes runs the automations of that record again
//!   ([`Chain`]): up to `automations.depth` deep, and no automation for the
//!   record it is already running for. At most `automations.actions`
//!   writes for one write from outside and all it sets going.
//! * Sending a mail renders it here, from the record as it is, and puts
//!   it in the queue in the write: it goes only if the write is saved. A
//!   mail with a PDF and keeping a PDF in a field need the print engine:
//!   they are a job of their own ([`AFTER_COMMIT_JOB`]) put in the queue
//!   the same way, which does them as the same user once the write is saved.
//! * Each automation that runs is logged (`meta.automation_run`, plan
//!   6.1c): a run that was done in the write, so that it stays only if
//!   the write stays; a refused or failed one — whose write is taken back —
//!   afterwards, on a connection of the pool set by [`logging`], in the
//!   writer's session, once for the automation where it went wrong.

use crate::{Records, internal};
use no50kyear_core::automation::{
    Action as Step, Assign, AutomationDef, Event, Mode, OLD, Trigger, expression,
};
use no50kyear_core::catalog::{
    Automation, Field, FieldState, FieldType, RunAs, Table, TableState, WorkspaceCatalog,
};
use no50kyear_core::config::Automations;
use no50kyear_core::decimal;
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::expr::{self, Eval, Ty};
use no50kyear_core::value::Value;
use no50kyear_query::{Scope, Session};
use sqlx::PgConnection;
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;
use std::time::Instant;
use uuid::Uuid;

static LIMITS: OnceLock<Automations> = OnceLock::new();

/// The job that does what an action does after the write is saved (a mail
/// with a PDF, a PDF kept in a field): payload `table`, `record`,
/// `automation` (id), `name` and the `action` itself, as it was then.
pub const AFTER_COMMIT_JOB: &str = "automations.after_commit";

/// The job of a scheduled automation (plan 6.4a), put in the queue by the
/// schedule that migration 26 keeps for it: payload `automation` (id).
pub const SCHEDULED_JOB: &str = "automations.scheduled";

tokio::task_local! {
    /// Where refused and failed runs are logged: the app pool of the
    /// process that writes.
    static LOG: sqlx::PgPool;
}

/// Runs `work` with `pool` as the place refused and failed runs of
/// automations are logged. The web layer wraps every request in it, a job
/// that writes records its work; without it they reach the server log only.
pub async fn logging<F: Future>(pool: sqlx::PgPool, work: F) -> F::Output {
    LOG.scope(pool, work).await
}

/// The limits of the operator configuration (`[automations]`); set once at
/// start. Without it, the defaults.
pub fn configure(limits: Automations) {
    let _ = LIMITS.set(limits);
}

fn limits() -> Automations {
    LIMITS.get().copied().unwrap_or_default()
}

/// What one write from outside has set going.
#[derive(Debug, Default)]
pub struct Chain {
    /// The automations running, outermost first: (automation, record, name).
    running: Vec<(i64, i64, String)>,
    /// The writes automations made so far.
    writes: u32,
    /// The writer's user and session, read before the first automation
    /// runs: a failed run is logged with them after the write is gone.
    writer: Option<(Option<Uuid>, Option<String>)>,
    /// Whether the failure of this write is logged already: only the
    /// automation where it went wrong is.
    failure_logged: bool,
}

impl Chain {
    /// One write more by an automation; refused past the limit.
    pub(crate) fn spend(&mut self) -> Result<(), Error> {
        self.writes += 1;
        let most = limits().actions;
        if self.writes > most {
            return Err(
                Error::new(ErrorKind::NotValid, "automation.too_many_actions")
                    .param("actions", most)
                    .param("chain", self.names(None)),
            );
        }
        Ok(())
    }

    async fn writer(&mut self, conn: &mut PgConnection) -> Result<(), Error> {
        if self.writer.is_none() {
            let read: (Option<Uuid>, Option<String>) = sqlx::query_as(
                "SELECT meta.ctx_user(), current_setting('no50kyear.session', true)",
            )
            .fetch_one(&mut *conn)
            .await
            .map_err(internal)?;
            self.writer = Some(read);
        }
        Ok(())
    }

    /// An automation that counts as running for `record` from the start.
    pub(crate) fn running_for(&mut self, automation: i64, record: i64, name: &str) {
        self.running.push((automation, record, name.to_string()));
    }

    fn names(&self, next: Option<&str>) -> String {
        self.running
            .iter()
            .map(|(_, _, name)| name.as_str())
            .chain(next)
            .collect::<Vec<_>>()
            .join(" → ")
    }
}

/// A record as an automation sees it: every field with a column, whatever
/// the writer may read of it.
pub(crate) struct Row<'a> {
    pub rev: i64,
    pub values: Vec<(&'a Field, Value)>,
}

impl Row<'_> {
    fn value(&self, field: i64) -> &Value {
        self.values
            .iter()
            .find(|(f, _)| f.id == field)
            .map(|(_, v)| v)
            .unwrap_or(&Value::Null)
    }
}

type Boxed<'s, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 's>>;

fn columns(table: &Table) -> Vec<&Field> {
    table
        .fields
        .iter()
        .filter(|f| f.state == FieldState::Active && f.physical_column.is_some())
        .collect()
}

/// An automation that cannot run as it is: its definition does not fit
/// the table any more.
fn not_runnable(automation: &str) -> Error {
    Error::new(ErrorKind::NotValid, "automation.not_runnable").param("automation", automation)
}

/// The refusal of an automation, with its message in every language: the
/// reader's is chosen when it is shown (`i18n::message`).
fn refused(catalog: &WorkspaceCatalog, message: &str, other: &BTreeMap<String, String>) -> Error {
    let main = catalog.workspace.settings.main_locale.as_str();
    let text = |code: &str| {
        if code == main {
            message.to_string()
        } else {
            other
                .get(code)
                .cloned()
                .unwrap_or_else(|| message.to_string())
        }
    };
    Error::new(ErrorKind::NotValid, "automation.refused")
        .param("message.en", text("en"))
        .param("message.de", text("de"))
}

/// An error of what an automation wrote, as the writer sees it: a refusal
/// by the rules or the checks of the record it wrote names the automation.
fn attributed(error: Error, automation: &str) -> Error {
    let not_writable = error.fields.iter().any(|f| f.code == "field.not_writable");
    match error.kind {
        // An automation's own error (a refusal, a limit) further down the
        // chain stays as it is.
        _ if error.code.starts_with("automation.") => error,
        ErrorKind::Forbidden | ErrorKind::NotFound => {
            Error::new(ErrorKind::Forbidden, "automation.not_allowed")
                .param("automation", automation)
        }
        ErrorKind::NotValid if not_writable => {
            Error::new(ErrorKind::Forbidden, "automation.not_allowed")
                .param("automation", automation)
        }
        ErrorKind::NotValid => Error::new(ErrorKind::NotValid, "automation.write_not_valid")
            .param("automation", automation),
        _ => error,
    }
}

impl<'a> Records<'a> {
    /// The record with every field that has a column, as the caller sees
    /// the row (its rules decide whether it is there at all).
    pub(crate) async fn row(
        &self,
        conn: &mut PgConnection,
        id: i64,
    ) -> Result<Option<Row<'a>>, Error> {
        let fields = columns(self.table);
        let (sql, values) = no50kyear_query::select_one(self.target(), &fields, id);
        let Some(row) = sqlx::query_with(sqlx::AssertSqlSafe(sql), values)
            .fetch_optional(&mut *conn)
            .await
            .map_err(internal)?
        else {
            return Ok(None);
        };
        let stored = no50kyear_query::read(&row, &fields).map_err(internal)?;
        Ok(Some(Row {
            rev: stored.rev,
            values: fields.into_iter().zip(stored.values).collect(),
        }))
    }

    /// Whether the table has automations that are on for this event: if
    /// not, a write needs no row of its own read for them.
    pub(crate) fn automated(&self, event: Event) -> bool {
        self.automate
            && self
                .catalog
                .automations(self.table.id)
                .any(|a| a.enabled && a.definition().is_none_or(|d| d.events().contains(&event)))
    }

    /// Runs the automations of this table for a write of record `id`:
    /// `before` the record as it was (none when it is made), the record as
    /// it is now is read again for each automation.
    pub(crate) fn automate<'s>(
        &'s self,
        conn: &'s mut PgConnection,
        event: Event,
        id: i64,
        before: Option<&'s Row<'a>>,
        chain: &'s mut Chain,
    ) -> Boxed<'s, ()> {
        Box::pin(async move {
            if !self.automate {
                return Ok(());
            }
            let list: Vec<&'a Automation> = self
                .catalog
                .automations(self.table.id)
                .filter(|a| a.enabled)
                .collect();
            for automation in list {
                let Some(def) = automation.definition() else {
                    return Err(not_runnable(&automation.name));
                };
                let Trigger::Record { events, fields } = &def.trigger else {
                    continue;
                };
                if !events.contains(&event) {
                    continue;
                }
                // No automation runs again for the record it is running for.
                if chain
                    .running
                    .iter()
                    .any(|(a, r, _)| *a == automation.id && *r == id)
                {
                    continue;
                }
                let now = match event {
                    Event::Delete => None,
                    _ => match self.row(conn, id).await? {
                        Some(row) => Some(row),
                        // Gone meanwhile (an automation before deleted it).
                        None => return Ok(()),
                    },
                };
                if event == Event::Update {
                    let (Some(before), Some(now)) = (before, &now) else {
                        continue;
                    };
                    let changed = |f: &Field| before.value(f.id) != now.value(f.id);
                    let watched = if fields.is_empty() {
                        now.values.iter().any(|(f, _)| changed(f))
                    } else {
                        now.values
                            .iter()
                            .any(|(f, _)| fields.contains(&f.internal_name) && changed(f))
                    };
                    if !watched {
                        continue;
                    }
                }
                if !self.holds(conn, automation, &def, id).await? {
                    continue;
                }
                self.run_logged(
                    conn,
                    automation,
                    &def,
                    id,
                    event.as_str(),
                    before,
                    now.as_ref(),
                    chain,
                )
                .await?;
            }
            Ok(())
        })
    }

    /// One automation on one record, within the depth, logged.
    #[allow(clippy::too_many_arguments)]
    async fn run_logged(
        &self,
        conn: &mut PgConnection,
        automation: &Automation,
        def: &AutomationDef,
        id: i64,
        event: &'static str,
        before: Option<&Row<'a>>,
        now: Option<&Row<'a>>,
        chain: &mut Chain,
    ) -> Result<(), Error> {
        if chain.running.len() >= limits().depth as usize {
            return Err(Error::new(ErrorKind::NotValid, "automation.too_deep")
                .param("chain", chain.names(Some(&automation.name))));
        }
        chain.writer(conn).await?;
        chain
            .running
            .push((automation.id, id, automation.name.clone()));
        let started = Instant::now();
        let done = self
            .run(conn, automation, def, id, event, before, now, chain)
            .await;
        chain.running.pop();
        let ran = Ran {
            workspace: self.catalog.workspace.id,
            automation: automation.id,
            version: automation.version,
            record: id,
            event,
            ms: i32::try_from(started.elapsed().as_millis()).unwrap_or(i32::MAX),
        };
        match &done {
            Ok(()) => ran.done(conn).await?,
            Err(error) if !chain.failure_logged => {
                chain.failure_logged = true;
                ran.went_wrong(error, chain.writer.clone().unwrap_or_default());
            }
            Err(_) => {}
        }
        done
    }

    /// Runs a scheduled automation (plan 6.4a) on the records of its table
    /// where its condition holds, as the automation principal of the
    /// workspace; `self` is the table opened for the user of the job. All
    /// it does counts against one budget of writes (`automations.actions`),
    /// and it looks at no more records than that. Returns how many records
    /// it ran for.
    pub async fn run_scheduled(
        &self,
        conn: &mut PgConnection,
        automation: &Automation,
    ) -> Result<usize, Error> {
        let name = automation.name.as_str();
        let def = automation
            .definition()
            .filter(|d| matches!(d.trigger, Trigger::Schedule { .. }))
            .ok_or_else(|| not_runnable(name))?;
        let mut chain = Chain::default();
        // The job's user: a failure is logged in its session.
        chain.writer(conn).await?;
        let writer = chain.writer.as_ref().and_then(|(_, token)| token.clone());
        let token: Option<String> = sqlx::query_scalar("SELECT meta.automation_session($1)")
            .bind(automation.id)
            .fetch_one(&mut *conn)
            .await
            .map_err(internal)?;
        let Some(token) = token else {
            return Err(Error::new(ErrorKind::NotValid, "automation.no_principal")
                .param("automation", name));
        };
        set_session(conn, &token).await?;
        let actor = Records::open(conn, self.catalog, &self.table.internal_name)
            .await
            .map_err(|e| attributed(e, name))?;
        // Acting as the principal already, its actions need no other identity.
        let itself = Automation {
            run_as: RunAs::Writer,
            ..automation.clone()
        };
        let (sql, bound) = {
            let compiled = actor.compiled_condition(&itself, &def)?;
            no50kyear_query::select_ids_matching(
                actor.target(),
                compiled.as_ref(),
                u64::from(limits().actions),
            )
        };
        let ids: Vec<i64> = sqlx::query_scalar_with(sqlx::AssertSqlSafe(sql), bound)
            .fetch_all(&mut *conn)
            .await
            .map_err(internal)?;
        let mut count = 0;
        for id in ids {
            // An action before may have deleted it.
            let Some(now) = actor.row(conn, id).await? else {
                continue;
            };
            actor
                .run_logged(
                    conn,
                    &itself,
                    &def,
                    id,
                    "schedule",
                    None,
                    Some(&now),
                    &mut chain,
                )
                .await?;
            count += 1;
        }
        sqlx::query("SELECT meta.automation_session_end()")
            .execute(&mut *conn)
            .await
            .map_err(internal)?;
        set_session(conn, writer.as_deref().unwrap_or_default()).await?;
        Ok(count)
    }

    /// The condition of an automation as SQL, on every field of the table.
    fn compiled_condition(
        &self,
        automation: &Automation,
        def: &AutomationDef,
    ) -> Result<Option<no50kyear_query::Compiled>, Error> {
        let Some(condition) = &def.condition else {
            return Ok(None);
        };
        let parsed = expression(condition, false).map_err(|_| not_runnable(&automation.name))?;
        // The scope is not `Send`; it is gone when this returns.
        let fields = |table: &'a Table| -> Vec<&'a Field> { columns(table) };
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
        .map(Some)
        .map_err(|_| not_runnable(&automation.name))
    }

    /// Whether the condition of an automation holds for record `id`.
    async fn holds(
        &self,
        conn: &mut PgConnection,
        automation: &Automation,
        def: &AutomationDef,
        id: i64,
    ) -> Result<bool, Error> {
        // The administrator's condition: every field of the table.
        let (sql, bound) = {
            let Some(compiled) = self.compiled_condition(automation, def)? else {
                return Ok(true);
            };
            no50kyear_query::select_ids_where(self.target(), Some(&compiled), &[id])
        };
        let found: Vec<i64> = sqlx::query_scalar_with(sqlx::AssertSqlSafe(sql), bound)
            .fetch_all(&mut *conn)
            .await
            .map_err(internal)?;
        Ok(!found.is_empty())
    }

    /// The actions of one automation, as whom it acts.
    #[allow(clippy::too_many_arguments)]
    async fn run(
        &self,
        conn: &mut PgConnection,
        automation: &Automation,
        def: &AutomationDef,
        id: i64,
        event: &'static str,
        before: Option<&Row<'a>>,
        now: Option<&Row<'a>>,
        chain: &mut Chain,
    ) -> Result<(), Error> {
        // The values are of the record that triggered it, read as the writer.
        let (user, today, instant, tz): (Option<String>, Option<String>, String, Option<String>) =
            sqlx::query_as(
                "SELECT meta.ctx_user()::text, meta.ctx_today()::text, \
                        to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'), meta.ctx_time_zone()",
            )
            .fetch_one(&mut *conn)
            .await
            .map_err(internal)?;
        let ctx = expr::Ctx {
            user: user.unwrap_or_default(),
            roles: self.tokens.clone(),
            today: today.unwrap_or_else(|| instant[..10].to_string()),
            now: instant,
            tz: tz.unwrap_or_else(|| "UTC".into()),
        };
        let (types, record) = self.seen(now.or(before), before);
        let eval = Eval {
            types: &types,
            ctx: &ctx,
        };
        let seen = Seen {
            eval: &eval,
            record: &record,
            table: &self.table.internal_name,
            event,
        };
        match automation.run_as {
            RunAs::Writer => {
                self.steps(conn, automation, def, id, now.or(before), &seen, chain)
                    .await
            }
            RunAs::Automation => {
                // The writer's token, set back afterwards. A secret: it
                // stays in this variable and goes back where it came from.
                let writer: Option<String> =
                    sqlx::query_scalar("SELECT current_setting('no50kyear.session', true)")
                        .fetch_one(&mut *conn)
                        .await
                        .map_err(internal)?;
                let token: Option<String> =
                    sqlx::query_scalar("SELECT meta.automation_session($1)")
                        .bind(automation.id)
                        .fetch_one(&mut *conn)
                        .await
                        .map_err(internal)?;
                let Some(token) = token else {
                    return Err(Error::new(ErrorKind::NotValid, "automation.no_principal")
                        .param("automation", &automation.name));
                };
                set_session(conn, &token).await?;
                let done = match Records::open(conn, self.catalog, &self.table.internal_name).await
                {
                    Ok(actor) => {
                        let row = match now {
                            Some(_) => actor.row(conn, id).await?,
                            None => None,
                        };
                        actor
                            .steps(
                                conn,
                                automation,
                                def,
                                id,
                                row.as_ref().or(before),
                                &seen,
                                chain,
                            )
                            .await
                    }
                    Err(e) => Err(attributed(e, &automation.name)),
                };
                // On an error the savepoint of the write takes both back.
                if done.is_ok() {
                    sqlx::query("SELECT meta.automation_session_end()")
                        .execute(&mut *conn)
                        .await
                        .map_err(internal)?;
                    set_session(conn, writer.as_deref().unwrap_or_default()).await?;
                }
                done
            }
        }
    }

    /// The types and values the evaluator is given: every field of the
    /// table as it is, and as it was under `old:<name>`.
    fn seen(&self, now: Option<&Row<'a>>, before: Option<&Row<'a>>) -> (expr::Types, expr::Record) {
        let mut own = std::collections::HashMap::new();
        let mut record = expr::Record::default();
        for field in columns(self.table) {
            let Some(ty) = Ty::of(field.ty) else { continue };
            let t = expr::FieldType { ty, target: None };
            own.insert(format!("{OLD}{}", field.internal_name), t.clone());
            own.insert(field.internal_name.clone(), t);
            let of = |row: Option<&Row>| {
                row.map_or(serde_json::Value::Null, |r| r.value(field.id).to_json())
            };
            record.fields.insert(field.internal_name.clone(), of(now));
            record
                .fields
                .insert(format!("{OLD}{}", field.internal_name), of(before));
        }
        (
            std::collections::HashMap::from([(self.table.internal_name.clone(), own)]),
            record,
        )
    }

    /// The actions, in their order, by this caller.
    #[allow(clippy::too_many_arguments)]
    async fn steps(
        &self,
        conn: &mut PgConnection,
        automation: &Automation,
        def: &AutomationDef,
        id: i64,
        row: Option<&Row<'a>>,
        seen: &Seen<'_>,
        chain: &mut Chain,
    ) -> Result<(), Error> {
        let name = automation.name.as_str();
        let mut delete_itself = false;
        for step in &def.actions {
            match step {
                Step::Refuse { message, other } => {
                    return Err(refused(self.catalog, message, other));
                }
                Step::SetField { set } => {
                    let Some(current) = self.row(conn, id).await? else {
                        continue;
                    };
                    let values = seen.values(set, self.table, Some(&current), name)?;
                    chain.spend()?;
                    self.update_in(conn, id, current.rev, &values, chain)
                        .await
                        .map_err(|e| attributed(e, name))?;
                }
                Step::CreateRecord { table, link, set } => {
                    let target = self
                        .catalog
                        .table(table)
                        .filter(|t| t.state == TableState::Active)
                        .ok_or_else(|| not_runnable(name))?;
                    let theirs = self.on(target);
                    let mut input = seen.values(set, target, None, name)?;
                    if let Some(link) = link {
                        input.push((link.clone(), Value::Link(id)));
                    }
                    chain.spend()?;
                    theirs
                        .create_in(conn, &input, chain)
                        .await
                        .map_err(|e| attributed(e, name))?;
                }
                Step::UpdateLinked { link, set } => {
                    let (theirs, ids) = self.linked_ids(conn, link, id, row, name).await?;
                    for other in ids {
                        let Some(current) = theirs.row(conn, other).await? else {
                            continue;
                        };
                        let values = seen.values(set, theirs.table, Some(&current), name)?;
                        chain.spend()?;
                        theirs
                            .update_in(conn, other, current.rev, &values, chain)
                            .await
                            .map_err(|e| attributed(e, name))?;
                    }
                }
                Step::SendMail {
                    to,
                    mail,
                    attach: None,
                } => {
                    chain.spend()?;
                    for outgoing in self.automation_mails(conn, to, mail, id).await? {
                        no50kyear_jobs::mail::enqueue(conn, self.catalog.workspace.id, &outgoing)
                            .await
                            .map_err(internal)?;
                    }
                }
                Step::SendMail {
                    attach: Some(_), ..
                }
                | Step::AttachPdf { .. } => {
                    chain.spend()?;
                    let payload = serde_json::json!({
                        "table": self.table.internal_name,
                        "record": id,
                        "automation": automation.id,
                        "name": automation.name,
                        "action": serde_json::to_value(step).map_err(Error::internal)?,
                    });
                    no50kyear_jobs::enqueue(
                        conn,
                        &no50kyear_jobs::NewJob::new(
                            Some(self.catalog.workspace.id),
                            AFTER_COMMIT_JOB,
                            payload,
                        )
                        .attempts(5),
                    )
                    .await
                    .map_err(internal)?;
                }
                Step::CallWebhook { webhook } => {
                    chain.spend()?;
                    // The body names the automation by its internal name, which stays.
                    self.call_webhook(
                        conn,
                        webhook,
                        &automation.internal_name,
                        automation.id,
                        seen.event,
                        id,
                    )
                    .await?;
                }
                Step::CallConnection { connection, action } => {
                    chain.spend()?;
                    self.call_connection(
                        conn,
                        connection,
                        action,
                        &automation.internal_name,
                        automation.id,
                        seen.event,
                        id,
                    )
                    .await?;
                }
                Step::RunScript { script } => {
                    chain.spend()?;
                    let record = self.get(conn, id).await?;
                    let input = serde_json::json!({
                        "event": seen.event,
                        "table": self.table.internal_name,
                        "automation": automation.internal_name,
                        "record": crate::webhooks::shown(self, &record),
                    });
                    let locale = no50kyear_core::i18n::Locale::from_code(
                        &self.catalog.workspace.settings.main_locale,
                    )
                    .unwrap_or(no50kyear_core::i18n::Locale::En);
                    let mut host = crate::scripts::ScriptHost {
                        conn: &mut *conn,
                        catalog: self.catalog,
                        chain: Some(&mut *chain),
                        locale,
                        app: self.table.app_id,
                    };
                    crate::scripts::run(&mut host, self.table.app_id, script, name, input).await?;
                }
                Step::DeleteRecord { link: None } => delete_itself = true,
                Step::DeleteRecord { link: Some(link) } => {
                    let (theirs, ids) = self.linked_ids(conn, link, id, row, name).await?;
                    for other in ids {
                        chain.spend()?;
                        theirs
                            .delete_in(conn, other, None, chain)
                            .await
                            .map_err(|e| attributed(e, name))?;
                    }
                }
            }
        }
        // The record itself goes last: the actions before it may follow its links.
        if delete_itself {
            chain.spend()?;
            self.delete_in(conn, id, None, chain)
                .await
                .map_err(|e| attributed(e, name))?;
        }
        Ok(())
    }

    /// The records a link field of this table leads to from record `id`,
    /// those the caller sees, with their table opened for the caller.
    async fn linked_ids(
        &self,
        conn: &mut PgConnection,
        link: &str,
        id: i64,
        row: Option<&Row<'a>>,
        automation: &str,
    ) -> Result<(Records<'a>, Vec<i64>), Error> {
        let field = self
            .table
            .field(link)
            .filter(|f| f.ty.is_link())
            .ok_or_else(|| not_runnable(automation))?;
        let target = field
            .link
            .as_ref()
            .and_then(|l| self.catalog.table_by_id(l.target_tbl_id))
            .ok_or_else(|| not_runnable(automation))?;
        let theirs = self.on(target);
        let ids = if field.ty == FieldType::LinkOne {
            match row.map(|r| r.value(field.id)) {
                Some(Value::Link(other)) => vec![*other],
                _ => Vec::new(),
            }
        } else if let Some((junction, side)) = self.junction(field) {
            let (sql, bound) = no50kyear_query::junction_select(
                &self.catalog.workspace.schema_name,
                junction,
                side,
                id,
            );
            sqlx::query_scalar_with(sqlx::AssertSqlSafe(sql), bound)
                .fetch_all(&mut *conn)
                .await
                .map_err(internal)?
        } else {
            let Some(holder) = self
                .catalog
                .other_side(field)
                .filter(|f| f.state == FieldState::Active && f.physical_column.is_some())
            else {
                return Ok((theirs, Vec::new()));
            };
            let (sql, bound) = no50kyear_query::select_linking(theirs.target(), holder, id);
            sqlx::query_scalar_with(sqlx::AssertSqlSafe(sql), bound)
                .fetch_all(&mut *conn)
                .await
                .map_err(internal)?
        };
        Ok((theirs, ids))
    }
}

/// One run of an automation, for the log.
struct Ran {
    workspace: i64,
    automation: i64,
    version: i32,
    record: i64,
    /// `create`, `update`, `delete` or `schedule`.
    event: &'static str,
    ms: i32,
}

impl Ran {
    /// A run that was done, in the write it belongs to.
    async fn done(&self, conn: &mut PgConnection) -> Result<(), Error> {
        sqlx::query(
            "INSERT INTO meta.automation_run \
               (workspace_id, automation_id, version, record_id, event, outcome, duration_ms, ran_by) \
             VALUES ($1, $2, $3, $4, $5, 'done', $6, meta.ctx_user())",
        )
        .bind(self.workspace)
        .bind(self.automation)
        .bind(self.version)
        .bind(self.record)
        .bind(self.event)
        .bind(self.ms)
        .execute(conn)
        .await
        .map_err(internal)?;
        Ok(())
    }

    /// A run that was refused or failed: its write is taken back, so it is
    /// logged on a connection of its own, in the writer's session, without
    /// the write waiting for it.
    fn went_wrong(self, error: &Error, (user, token): (Option<Uuid>, Option<String>)) {
        let outcome = if error.code == "automation.refused" {
            "refused"
        } else {
            "failed"
        };
        tracing::info!(
            workspace = self.workspace,
            automation = self.automation,
            record = self.record,
            outcome,
            code = error.code,
            "automation did not complete"
        );
        let (Ok(pool), Some(token)) = (LOG.try_with(Clone::clone), token) else {
            return;
        };
        let code = error.code;
        let params = serde_json::Value::Object(
            error
                .params
                .iter()
                .map(|(name, value)| (name.to_string(), serde_json::Value::String(value.clone())))
                .collect(),
        );
        tokio::spawn(async move {
            let written = async {
                let mut tx = pool.begin().await?;
                sqlx::query("SELECT set_config('no50kyear.session', $1, true)")
                    .bind(&token)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query(
                    "INSERT INTO meta.automation_run \
                       (workspace_id, automation_id, version, record_id, event, outcome, code, params, duration_ms, ran_by) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
                )
                .bind(self.workspace)
                .bind(self.automation)
                .bind(self.version)
                .bind(self.record)
                .bind(self.event)
                .bind(outcome)
                .bind(code)
                .bind(params)
                .bind(self.ms)
                .bind(user)
                .execute(&mut *tx)
                .await?;
                tx.commit().await
            }
            .await;
            if let Err(e) = written {
                tracing::warn!(error = %e, automation = self.automation, "a run of an automation could not be logged");
            }
        });
    }
}

async fn set_session(conn: &mut PgConnection, token: &str) -> Result<(), Error> {
    sqlx::query("SELECT set_config('no50kyear.session', $1, true)")
        .bind(token)
        .execute(conn)
        .await
        .map_err(internal)?;
    Ok(())
}

/// The record that triggered an automation, as the evaluator sees it.
struct Seen<'e> {
    eval: &'e Eval<'e>,
    record: &'e expr::Record,
    table: &'e str,
    /// What set it going: `create`, `update`, `delete` or `schedule`.
    event: &'static str,
}

impl Seen<'_> {
    /// What an action sets, as (internal name, value) for `Records`:
    /// `current` is the record written to, whose number a value is added
    /// to or taken from.
    fn values(
        &self,
        set: &[Assign],
        target: &Table,
        current: Option<&Row>,
        automation: &str,
    ) -> Result<Vec<(String, Value)>, Error> {
        let wrong = |field: &str| {
            Error::new(ErrorKind::NotValid, "automation.value_not_computed")
                .param("automation", automation)
                .param("field", field)
        };
        let mut out = Vec::with_capacity(set.len());
        for assign in set {
            let field = target
                .field(&assign.field)
                .ok_or_else(|| not_runnable(automation))?;
            let parsed = expression(&assign.value, true).map_err(|_| not_runnable(automation))?;
            let (_, json) = self
                .eval
                .value_of(&parsed, self.record, self.table)
                .map_err(|_| wrong(&assign.field))?;
            let mut value = Value::from_json(field.ty, &json).map_err(|_| wrong(&assign.field))?;
            if assign.mode != Mode::Set {
                let number = |v: &Value| match v {
                    Value::Number(n) => Some(n.clone()),
                    Value::Null => Some("0".into()),
                    _ => None,
                };
                let by = number(&value).ok_or_else(|| wrong(&assign.field))?;
                let from = current
                    .map(|r| r.value(field.id))
                    .and_then(number)
                    .unwrap_or_else(|| "0".into());
                let result = match assign.mode {
                    Mode::Add => decimal::add(&from, &by),
                    _ => decimal::sub(&from, &by),
                }
                .ok_or_else(|| wrong(&assign.field))?;
                value = Value::from_json(field.ty, &serde_json::Value::String(result))
                    .map_err(|_| wrong(&assign.field))?;
            }
            out.push((field.internal_name.clone(), value));
        }
        Ok(out)
    }
}
