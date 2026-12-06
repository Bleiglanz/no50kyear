// SPDX-License-Identifier: MIT OR Apache-2.0

//! Synced tables (plan 8.3, PROGRESS Q155): the sync of a table, its runs,
//! and the import of one page of remote records.
//!
//! * A sync is a row of `meta.sync` per table (migration 39), made and
//!   changed by administrators; its definition ([`SyncDef`]) names the
//!   connection's action that reads a list, the key and the place of each
//!   field in a remote record. While it brings data in, the fields it fills
//!   are read only for everyone but itself (`Records::may_write`).
//! * A run reads the list a page at a time and imports each page in a
//!   transaction of its own, as the administrator who asked for it (or
//!   saved the sync last, for a scheduled run): no transaction is held
//!   while a page is read (the job in `no50kyear-web::sync`). After each
//!   page the run keeps where the next one starts, so a run that stopped
//!   goes on from there. A page goes the way of a file import
//!   ([`Records::import_each`]): the same checks, the same automations.
//! * A sync that sends (plan 8.3b, PROGRESS Q156) knows each record it has
//!   met (`meta.sync_record`): the revision the record had when both sides
//!   last agreed and the values the other system gave last. Reading, a
//!   remote record that changed is taken unless the record changed here as
//!   well — then the sync's [`Wins`] decides. Sending, a run goes through
//!   the table in batches ([`Records::sync_outgoing`]) and sends each record
//!   whose revision is not the agreed one, with no transaction held, then
//!   keeps what came of it ([`Records::sync_sent`]). Deletions are not
//!   carried either way.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use no50kyear_core::catalog::Sync;
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use no50kyear_core::i18n::Locale;
use no50kyear_core::sync::{Deletions, Direction, SyncDef, Wins, instant_of, text_at};
use serde_json::{Value, json};
use sqlx::PgConnection;

use crate::export::Cell;
use crate::import::{Done, Mode, Parsed, Plan};
use crate::{PageRequest, Records, internal};

/// The job of a run: payload `run` (id), or `sync` (id) for a run the
/// schedule starts.
pub const RUN_JOB: &str = "sync.run";
/// Pages a job reads before it hands the run on to the next job.
pub const PAGES_PER_JOB: i32 = 20;
/// The most pages a run reads.
pub const PAGES_MAX: i32 = 10_000;
/// Problems a run keeps.
const PROBLEMS_KEPT: usize = 50;
/// Runs kept per sync.
const RUNS_KEPT: i64 = 200;
/// Records a sending step looks at.
pub const PUSH_BATCH: u32 = 50;
/// A run that has not moved for this long counts as stopped.
const STALE_MINUTES: i32 = 60;

/// A run as its page shows it.
#[derive(Debug, Clone)]
pub struct Run {
    pub id: i64,
    /// `schedule` or `manual`.
    pub trigger: String,
    /// `running`, `done` or `failed`.
    pub state: String,
    pub pages: i32,
    pub read: i32,
    pub created: i32,
    pub changed: i32,
    pub unchanged: i32,
    pub rejected: i32,
    /// Records sent to the other system, and conflicts met.
    pub sent: i32,
    pub conflicts: i32,
    /// Records deleted here or there because they were gone on the other
    /// side (release 1.2).
    pub deleted: i32,
    pub problems: Vec<Problem>,
    /// The error code that ended it.
    pub error: Option<String>,
    pub started_at: DateTime<Utc>,
    pub done_at: Option<DateTime<Utc>>,
}

/// A remote record that was not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// Its key, as the other system gave it.
    pub key: String,
    /// The field the problem is about, if it is one.
    pub field: Option<String>,
    pub code: String,
}

/// How the sync went last.
#[derive(Debug, Clone, Default)]
pub struct Status {
    pub last_status: Option<String>,
    pub last_error: Option<String>,
    pub last_run_at: Option<DateTime<Utc>>,
    pub last_ok_from: Option<DateTime<Utc>>,
}

/// What a page came to.
#[derive(Debug, Clone, Default)]
pub struct PageDone {
    pub created: i32,
    pub changed: i32,
    pub unchanged: i32,
    pub sent: i32,
    pub conflicts: i32,
    pub deleted: i32,
    pub problems: Vec<Problem>,
}

/// A record to send: made remotely if it has no key yet, else changed.
#[derive(Debug, Clone)]
pub struct Outgoing {
    pub record: i64,
    /// Its revision when it was read.
    pub rev: i64,
    /// Its key; None: not in the other system yet.
    pub key: Option<String>,
    /// The remote record its values make.
    pub body: Value,
}

/// The records of a batch that changed here, and where the next batch
/// starts (None after the last).
#[derive(Debug, Clone)]
pub struct OutgoingBatch {
    pub records: Vec<Outgoing>,
    pub next: Option<String>,
}

/// What became of sending a record.
#[derive(Debug, Clone)]
pub enum Sent {
    /// The other system took it; its answer (the made record, for a new
    /// one).
    Taken(Value),
    /// It refused or failed with this error code.
    Refused(String),
}

/// What a sync knows of a record it has met.
#[derive(Debug, Clone)]
struct Known {
    record: i64,
    rev: Option<i64>,
    remote: Option<Vec<String>>,
}

/// A run being made, as its job reads it.
#[derive(Debug, Clone)]
pub struct Running {
    pub id: i64,
    pub sync_id: i64,
    pub state: String,
    pub cursor: Option<Value>,
    pub pages: i32,
    /// Remote records read so far.
    pub read: i32,
    /// `pull` or `push`.
    pub phase: String,
    pub started_at: DateTime<Utc>,
}

fn bad(problem: FieldError) -> Error {
    Error::not_valid(vec![problem])
}

fn not_found() -> Error {
    Error::new(ErrorKind::NotFound, "sync.not_found")
}

impl<'a> Records<'a> {
    /// The same caller as the sync of the table: it writes the fields the
    /// sync fills.
    pub fn as_sync(&self) -> Records<'a> {
        let mut me = self.on(self.table);
        me.syncing = true;
        me
    }

    /// The sync of the table, if it has one.
    pub fn sync(&self) -> Option<&'a Sync> {
        self.catalog.sync(self.table.id)
    }

    fn sync_admin(&self) -> Result<(), Error> {
        if self.is_admin() {
            Ok(())
        } else {
            Err(Error::new(ErrorKind::Forbidden, "sync.forbidden"))
        }
    }

    /// Makes or changes the sync of the table. For administrators.
    pub async fn save_sync(
        &self,
        conn: &mut PgConnection,
        def: &SyncDef,
        enabled: bool,
    ) -> Result<(), Error> {
        self.sync_admin()?;
        def.check().map_err(bad)?;
        let connection = self
            .catalog
            .connection(&def.connection)
            .ok_or_else(|| bad(FieldError::new("connection", "sync.connection_unknown")))?;
        if connection
            .def
            .action(&def.action)
            .is_none_or(|a| a.records.is_none())
        {
            return Err(bad(FieldError::new("action", "sync.action_not_a_list")));
        }
        if def.direction.pushes() {
            for (name, action) in [("create", &def.create), ("update", &def.update)] {
                let found = action.as_deref().and_then(|a| connection.def.action(a));
                let Some(found) = found.filter(|a| a.method.has_body()) else {
                    return Err(bad(FieldError::new(name, "sync.action_not_a_write")));
                };
                if !def.placeholders_ok(&found.path) {
                    return Err(bad(FieldError::new(name, "sync.placeholder_not_sent")));
                }
            }
        }
        if def.deletions == Deletions::Both {
            let found = def.delete.as_deref().and_then(|a| connection.def.action(a));
            if !found.is_some_and(|a| def.key_placeholders_ok(&a.path)) {
                return Err(bad(FieldError::new("delete", "sync.delete_not_valid")));
            }
        }
        if let Some(schedule) = &def.schedule
            && no50kyear_jobs::schedule::next_run(&schedule.cron, &schedule.time_zone, Utc::now())
                .is_err()
        {
            return Err(bad(FieldError::new("schedule", "sync.schedule_not_valid")));
        }
        // What the sync may fill: as the sync sees the table.
        let me = self.as_sync();
        if !me
            .import_keys()
            .iter()
            .any(|f| f.internal_name == def.key.field)
            || !me
                .importable()
                .iter()
                .any(|f| f.internal_name == def.key.field)
        {
            return Err(bad(FieldError::new("key", "sync.key_not_valid")));
        }
        let importable = me.importable();
        for m in &def.map {
            if !importable.iter().any(|f| f.internal_name == m.field) {
                return Err(bad(FieldError::new(
                    format!("map.{}", m.field),
                    "sync.field_unknown",
                )));
            }
        }
        sqlx::query(
            "INSERT INTO meta.sync (workspace_id, tbl_id, connection_id, def, enabled, created_by, updated_by) \
             VALUES ($1, $2, $3, $4, $5, (SELECT meta.ctx_user()), (SELECT meta.ctx_user())) \
             ON CONFLICT (tbl_id) DO UPDATE SET connection_id = EXCLUDED.connection_id, def = EXCLUDED.def, \
               enabled = EXCLUDED.enabled, updated_by = EXCLUDED.updated_by",
        )
        .bind(self.catalog.workspace.id)
        .bind(self.table.id)
        .bind(connection.id)
        .bind(serde_json::to_value(def).map_err(Error::internal)?)
        .bind(enabled)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
        announce(conn, self.catalog.workspace.id).await
    }

    /// Ends the sync of the table with its runs; its fields are then
    /// written like any others. For administrators.
    pub async fn delete_sync(&self, conn: &mut PgConnection) -> Result<(), Error> {
        self.sync_admin()?;
        let found = self.sync().ok_or_else(not_found)?;
        sqlx::query("DELETE FROM meta.sync WHERE id = $1")
            .bind(found.id)
            .execute(&mut *conn)
            .await
            .map_err(internal)?;
        announce(conn, self.catalog.workspace.id).await
    }

    /// How the sync went last. For administrators.
    pub async fn sync_status(&self, conn: &mut PgConnection) -> Result<Status, Error> {
        self.sync_admin()?;
        let found = self.sync().ok_or_else(not_found)?;
        status_of(conn, found.id).await
    }

    /// The latest runs of the sync, at most `limit`. For administrators.
    pub async fn sync_runs(&self, conn: &mut PgConnection, limit: i64) -> Result<Vec<Run>, Error> {
        self.sync_admin()?;
        let found = self.sync().ok_or_else(not_found)?;
        type Row = (
            i64,
            String,
            String,
            i32,
            i32,
            i32,
            i32,
            i32,
            i32,
            i32,
            i32,
            i32,
            Value,
            Option<String>,
            DateTime<Utc>,
            Option<DateTime<Utc>>,
        );
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, trigger, state, pages, read, created, changed, unchanged, rejected, sent, conflicts, deleted, problems, error, started_at, done_at \
             FROM meta.sync_run WHERE sync_id = $1 ORDER BY id DESC LIMIT $2",
        )
        .bind(found.id)
        .bind(limit.clamp(1, 200))
        .fetch_all(&mut *conn)
        .await
        .map_err(internal)?;
        Ok(rows
            .into_iter()
            .map(
                |(
                    id,
                    trigger,
                    state,
                    pages,
                    read,
                    created,
                    changed,
                    unchanged,
                    rejected,
                    sent,
                    conflicts,
                    deleted,
                    problems,
                    error,
                    started_at,
                    done_at,
                )| Run {
                    id,
                    trigger,
                    state,
                    pages,
                    read,
                    created,
                    changed,
                    unchanged,
                    rejected,
                    sent,
                    conflicts,
                    deleted,
                    problems: problems_of(&problems),
                    error,
                    started_at,
                    done_at,
                },
            )
            .collect())
    }

    /// Starts a run of the sync in the caller's transaction and puts its
    /// job in the queue: `manual` from its page, `schedule` from the job the
    /// schedule made. One run at a time (`sync.running`); a run that has not
    /// moved for an hour counts as stopped. For administrators; gives the
    /// run's id.
    pub async fn start_sync(&self, conn: &mut PgConnection, trigger: &str) -> Result<i64, Error> {
        self.sync_admin()?;
        let found = self.sync().ok_or_else(not_found)?;
        let workspace = self.catalog.workspace.id;
        sqlx::query(
            "UPDATE meta.sync_run SET state = 'failed', error = $3, done_at = now() \
             WHERE sync_id = $1 AND state = 'running' \
               AND coalesce(done_at, started_at) < now() - make_interval(mins => $2)",
        )
        .bind(found.id)
        .bind(STALE_MINUTES)
        .bind(Error::new(ErrorKind::Conflict, "sync.stopped").code)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
        let running: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM meta.sync_run WHERE sync_id = $1 AND state = 'running')",
        )
        .bind(found.id)
        .fetch_one(&mut *conn)
        .await
        .map_err(internal)?;
        if running {
            return Err(Error::new(ErrorKind::Conflict, "sync.running"));
        }
        let run: i64 = sqlx::query_scalar(
            "INSERT INTO meta.sync_run (workspace_id, sync_id, trigger, phase, created_by) \
             VALUES ($1, $2, $3, $4, (SELECT meta.ctx_user())) RETURNING id",
        )
        .bind(workspace)
        .bind(found.id)
        .bind(if trigger == "schedule" {
            "schedule"
        } else {
            "manual"
        })
        .bind(if found.def.direction.pulls() {
            "pull"
        } else {
            "push"
        })
        .fetch_one(&mut *conn)
        .await
        .map_err(internal)?;
        // The oldest runs go.
        sqlx::query(
            "DELETE FROM meta.sync_run WHERE sync_id = $1 AND id < \
             (SELECT min(id) FROM (SELECT id FROM meta.sync_run WHERE sync_id = $1 ORDER BY id DESC LIMIT $2) newest)",
        )
        .bind(found.id)
        .bind(RUNS_KEPT)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
        no50kyear_jobs::enqueue(
            conn,
            &no50kyear_jobs::NewJob::new(Some(workspace), RUN_JOB, json!({ "run": run })),
        )
        .await
        .map_err(internal)?;
        Ok(run)
    }

    /// Imports one page of remote records as the sync: each finds its
    /// record by the key, which it changes, or is a new record. A record
    /// that is refused is said about and left out; the others stay. A
    /// defect or an outage ends it with an error.
    pub async fn sync_page(
        &self,
        conn: &mut PgConnection,
        def: &SyncDef,
        remote: &[Value],
    ) -> Result<PageDone, Error> {
        if def.direction == Direction::Both {
            return self.sync_page_both(conn, def, remote).await;
        }
        let me = self.as_sync();
        let header: Vec<String> = def.fields().map(str::to_string).collect();
        let paths: Vec<&str> = std::iter::once(def.key.path.as_str())
            .chain(def.map.iter().map(|m| m.path.as_str()))
            .collect();
        let parsed = Parsed {
            header: header.clone(),
            rows: remote
                .iter()
                .map(|r| paths.iter().map(|p| text_at(r, p)).collect())
                .collect(),
        };
        let plan = Plan {
            mapping: header.iter().cloned().map(Some).collect(),
            mode: Mode::Upsert,
            key: Some(def.key.field.clone()),
            // Canonical values: a point in numbers, ISO dates.
            style: Locale::En,
            automations: true,
        };
        let mut done = PageDone::default();
        let each = me
            .import_each(conn, &parsed, &plan, chrono_tz::Tz::UTC)
            .await?;
        for (row, outcome) in parsed.rows.iter().zip(each) {
            match outcome {
                Done::Created => done.created += 1,
                Done::Changed => done.changed += 1,
                Done::Unchanged => done.unchanged += 1,
                Done::Rejected(error) => {
                    let first = error.fields.first();
                    done.problems.push(Problem {
                        key: row.first().cloned().unwrap_or_default(),
                        field: first.map(|f| f.field.clone()),
                        code: first.map_or(error.code, |f| f.code).to_string(),
                    });
                }
            }
        }
        if !def.deletions.is_keep() {
            // Which records the sync brought, and that they are still listed.
            let sync = self.sync().ok_or_else(not_found)?;
            let key_field = self
                .table
                .field(&def.key.field)
                .ok_or_else(|| bad(FieldError::new("key", "sync.key_not_valid")))?;
            let keys: Vec<String> = parsed
                .rows
                .iter()
                .map(|r| r[0].trim().to_string())
                .collect();
            let known = known_by_key(conn, sync.id, &keys).await?;
            for (row, key) in parsed.rows.iter().zip(&keys) {
                if key.is_empty() || known.contains_key(key) {
                    continue;
                }
                if let Some(local) = me.by_key_text(conn, key_field, key).await? {
                    keep(conn, sync, local.id, key, Some(local.rev), row).await?;
                }
            }
            listed(conn, sync.id, &keys).await?;
        }
        Ok(done)
    }

    /// After a run that read the whole list: the records the sync knows
    /// whose key the other system no longer listed are deleted here, as
    /// the sync (`Deletions::Here` and `Both`). Nothing goes when the list
    /// was empty — an empty answer is more likely a fault than a wish. A
    /// record that may not be deleted is a problem of the run.
    pub async fn sync_vanished(
        &self,
        conn: &mut PgConnection,
        def: &SyncDef,
        started: DateTime<Utc>,
        read: i32,
    ) -> Result<PageDone, Error> {
        let mut done = PageDone::default();
        if def.deletions.is_keep() || read == 0 {
            return Ok(done);
        }
        let me = self.as_sync();
        let sync = self.sync().ok_or_else(not_found)?;
        let gone: Vec<(i64, String)> = sqlx::query_as(
            "SELECT record_id, key FROM meta.sync_record WHERE sync_id = $1 AND seen_at < $2 ORDER BY record_id",
        )
        .bind(sync.id)
        .bind(started)
        .fetch_all(&mut *conn)
        .await
        .map_err(internal)?;
        for (record, key) in gone {
            if let Some(local) = me.find(conn, record).await? {
                match me.delete(conn, local.id, Some(local.rev)).await {
                    Ok(()) => done.deleted += 1,
                    Err(e) if e.kind == ErrorKind::Internal => return Err(e),
                    Err(e) => {
                        done.problems.push(Problem {
                            key,
                            field: None,
                            code: e.code.to_string(),
                        });
                        continue;
                    }
                }
            }
            forget(conn, sync.id, record).await?;
        }
        Ok(done)
    }

    /// The records the sync knows that were deleted here, with the key
    /// each had there, at most a batch: what `Deletions::Both` deletes
    /// there. A record is deleted if its history ends with its deletion
    /// and it is not found (a record brought back is a new one).
    pub async fn sync_deleted_here(
        &self,
        conn: &mut PgConnection,
        def: &SyncDef,
    ) -> Result<Vec<Outgoing>, Error> {
        if def.deletions != Deletions::Both || !def.direction.pushes() {
            return Ok(Vec::new());
        }
        let me = self.as_sync();
        let sync = self.sync().ok_or_else(not_found)?;
        // The schema name is `ws_<n>` from the catalog, which checked it.
        let sql = format!(
            "SELECT s.record_id, s.key FROM meta.sync_record s \
             WHERE s.sync_id = $1 AND EXISTS (SELECT 1 FROM {}.history h \
               WHERE h.tbl = $2 AND h.rec_id = s.record_id AND h.op = 'delete') \
             ORDER BY s.record_id LIMIT $3",
            self.history_schema()
        );
        let rows: Vec<(i64, String)> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
            .bind(sync.id)
            .bind(self.table.id)
            .bind(i64::from(PUSH_BATCH))
            .fetch_all(&mut *conn)
            .await
            .map_err(internal)?;
        let mut gone = Vec::new();
        for (record, key) in rows {
            if me.find(conn, record).await?.is_none() {
                gone.push(Outgoing {
                    record,
                    rev: 0,
                    body: def.key_only(&key),
                    key: Some(key),
                });
            }
        }
        Ok(gone)
    }

    /// Keeps what came of deleting records there: one the other system
    /// deleted (or no longer had) is forgotten, a refused one is a
    /// problem and is tried again by the next run.
    pub async fn sync_removed(
        &self,
        conn: &mut PgConnection,
        removed: &[(Outgoing, Sent)],
    ) -> Result<PageDone, Error> {
        let sync = self.sync().ok_or_else(not_found)?;
        let mut done = PageDone::default();
        for (out, what) in removed {
            match what {
                Sent::Taken(_) => {
                    forget(conn, sync.id, out.record).await?;
                    done.deleted += 1;
                }
                Sent::Refused(code) => done.problems.push(Problem {
                    key: out.key.clone().unwrap_or_default(),
                    field: None,
                    code: code.clone(),
                }),
            }
        }
        Ok(done)
    }

    /// [`Self::sync_page`] of a sync both ways: a remote record is taken
    /// if it is new here, or if it changed there and not here; if both
    /// changed since they last agreed, the sync's [`Wins`] decides. What
    /// the other system said is kept for each record either way.
    async fn sync_page_both(
        &self,
        conn: &mut PgConnection,
        def: &SyncDef,
        remote: &[Value],
    ) -> Result<PageDone, Error> {
        let me = self.as_sync();
        let sync = self.sync().ok_or_else(not_found)?;
        let key_field = self
            .table
            .field(&def.key.field)
            .ok_or_else(|| bad(FieldError::new("key", "sync.key_not_valid")))?;
        let texts: Vec<Vec<String>> = remote.iter().map(|r| def.texts(r)).collect();
        let keys: Vec<String> = texts.iter().map(|t| t[0].trim().to_string()).collect();
        let known = known_by_key(conn, sync.id, &keys).await?;
        let mut done = PageDone::default();
        // The rows to take, and what is kept of the others.
        let mut taken: Vec<usize> = Vec::new();
        for (n, record) in remote.iter().enumerate() {
            let key = &keys[n];
            if key.is_empty() {
                // The import says what is wrong with it.
                taken.push(n);
                continue;
            }
            let was = known.get(key);
            let local = match was {
                Some(k) => me.find(conn, k.record).await?,
                None => None,
            };
            if was.is_some() && local.is_none() && def.deletions == Deletions::Both {
                // Deleted here: the push deletes it there, it does not
                // come back.
                continue;
            }
            let local = match local {
                Some(local) => Some(local),
                None => me.by_key_text(conn, key_field, key).await?,
            };
            let Some(local) = local else {
                taken.push(n);
                continue;
            };
            let remote_changed = was.and_then(|k| k.remote.as_ref()) != Some(&texts[n]);
            let local_changed =
                was.is_none_or(|k| k.record != local.id || k.rev != Some(local.rev));
            let take = if !remote_changed {
                false
            } else if !local_changed {
                true
            } else {
                done.conflicts += 1;
                match def.wins {
                    Wins::Remote => true,
                    Wins::Table => false,
                    Wins::Newest => def
                        .updated
                        .as_deref()
                        .and_then(|p| instant_of(&text_at(record, p)))
                        .is_some_and(|there| there > local.updated_at),
                }
            };
            if take {
                taken.push(n);
            } else {
                done.unchanged += 1;
                if remote_changed {
                    // Seen, not taken: the record stays changed here and is
                    // sent.
                    let rev = if local_changed {
                        was.filter(|k| k.record == local.id).and_then(|k| k.rev)
                    } else {
                        Some(local.rev)
                    };
                    keep(conn, sync, local.id, key, rev, &texts[n]).await?;
                }
            }
        }
        if !def.deletions.is_keep() {
            listed(conn, sync.id, &keys).await?;
        }
        if taken.is_empty() {
            return Ok(done);
        }
        let header: Vec<String> = def.fields().map(str::to_string).collect();
        let parsed = Parsed {
            header: header.clone(),
            rows: taken.iter().map(|n| texts[*n].clone()).collect(),
        };
        let plan = Plan {
            mapping: header.iter().cloned().map(Some).collect(),
            mode: Mode::Upsert,
            key: Some(def.key.field.clone()),
            style: Locale::En,
            automations: true,
        };
        let each = me
            .import_each(conn, &parsed, &plan, chrono_tz::Tz::UTC)
            .await?;
        for (n, outcome) in taken.iter().zip(each) {
            match outcome {
                Done::Rejected(error) => {
                    let first = error.fields.first();
                    done.problems.push(Problem {
                        key: keys[*n].clone(),
                        field: first.map(|f| f.field.clone()),
                        code: first.map_or(error.code, |f| f.code).to_string(),
                    });
                    continue;
                }
                Done::Created => done.created += 1,
                Done::Changed => done.changed += 1,
                Done::Unchanged => done.unchanged += 1,
            }
            // Both sides agree now.
            if let Some(local) = me.by_key_text(conn, key_field, &keys[*n]).await? {
                keep(conn, sync, local.id, &keys[*n], Some(local.rev), &texts[*n]).await?;
            }
        }
        Ok(done)
    }

    /// The records of the batch after `after` that changed here since both
    /// sides last agreed (or were never sent), with the remote record each
    /// makes: for a sync that sends.
    pub async fn sync_outgoing(
        &self,
        conn: &mut PgConnection,
        def: &SyncDef,
        after: Option<String>,
    ) -> Result<OutgoingBatch, Error> {
        let me = self.as_sync();
        let sync = self.sync().ok_or_else(not_found)?;
        let fields: Vec<_> = def
            .fields()
            .filter_map(|name| self.table.field(name))
            .collect();
        if fields.len() != def.fields().count() {
            return Err(Error::new(ErrorKind::NotValid, "sync.field_unknown"));
        }
        let page = me
            .page(
                conn,
                &PageRequest {
                    after,
                    limit: PUSH_BATCH,
                    ..PageRequest::default()
                },
            )
            .await?;
        let ids: Vec<i64> = page.records.iter().map(|r| r.id).collect();
        let agreed: Vec<(i64, String, Option<i64>)> = sqlx::query_as(
            "SELECT record_id, key, rev FROM meta.sync_record WHERE sync_id = $1 AND record_id = ANY($2)",
        )
        .bind(sync.id)
        .bind(&ids)
        .fetch_all(&mut *conn)
        .await
        .map_err(internal)?;
        let changed: Vec<_> = page
            .records
            .iter()
            .filter(|r| {
                agreed
                    .iter()
                    .find(|(id, _, _)| *id == r.id)
                    .is_none_or(|(_, _, rev)| *rev != Some(r.rev))
            })
            .cloned()
            .collect();
        let people = if fields
            .iter()
            .any(|f| f.ty == no50kyear_core::catalog::FieldType::User)
        {
            me.people(conn).await?
        } else {
            Vec::new()
        };
        let named = me
            .export_names(conn, &changed, &fields, Locale::En, chrono_tz::UTC)
            .await?;
        let records = changed
            .iter()
            .map(|record| {
                let values: Vec<Value> = fields
                    .iter()
                    .map(|f| {
                        sent_value(&me.cell(f, record.value(f.id), &people, &named, Locale::En))
                    })
                    .collect();
                let key = match &values[0] {
                    Value::Null => None,
                    Value::String(s) if s.is_empty() => None,
                    Value::String(s) => Some(s.clone()),
                    other => Some(other.to_string()),
                };
                // A record the other system makes gets its key there.
                let mut body = def.remote(&values);
                if key.is_none()
                    && let Some(name) = def.key.path.strip_prefix('/').filter(|n| !n.contains('/'))
                    && let Value::Object(object) = &mut body
                {
                    object.remove(&name.replace("~1", "/").replace("~0", "~"));
                }
                Outgoing {
                    record: record.id,
                    rev: record.rev,
                    key,
                    body,
                }
            })
            .collect();
        Ok(OutgoingBatch {
            records,
            next: page.next,
        })
    }

    /// Keeps what came of sending a batch: a record the other system took
    /// agrees now — a new one gets the key of the answer, written as the
    /// sync —, a refused one is a problem. Gives what the batch came to.
    pub async fn sync_sent(
        &self,
        conn: &mut PgConnection,
        def: &SyncDef,
        sent: &[(Outgoing, Sent)],
    ) -> Result<PageDone, Error> {
        let me = self.as_sync();
        let sync = self.sync().ok_or_else(not_found)?;
        let key_field = self
            .table
            .field(&def.key.field)
            .ok_or_else(|| bad(FieldError::new("key", "sync.key_not_valid")))?;
        let mut done = PageDone::default();
        for (out, what) in sent {
            let named = || {
                out.key
                    .clone()
                    .unwrap_or_else(|| format!("#{}", out.record))
            };
            let answer = match what {
                Sent::Taken(answer) => answer,
                Sent::Refused(code) => {
                    done.problems.push(Problem {
                        key: named(),
                        field: None,
                        code: code.clone(),
                    });
                    continue;
                }
            };
            let mut texts = def.texts(&out.body);
            let (key, rev) = match &out.key {
                Some(key) => (key.clone(), Some(out.rev)),
                None => {
                    // The other system names the record it made.
                    let key = text_at(answer, &def.key.path).trim().to_string();
                    if key.is_empty() {
                        done.problems.push(Problem {
                            key: named(),
                            field: Some(def.key.field.clone()),
                            code: Error::new(ErrorKind::NotValid, "sync.no_key_in_answer")
                                .code
                                .into(),
                        });
                        continue;
                    }
                    let value = match me.key_value(conn, key_field, &key).await {
                        Ok(value) => value,
                        Err(problem) => {
                            done.problems.push(Problem {
                                key,
                                field: Some(problem.field.clone()),
                                code: problem.code.to_string(),
                            });
                            continue;
                        }
                    };
                    let Some(now) = me.find(conn, out.record).await? else {
                        continue;
                    };
                    let written = me
                        .update(conn, now.id, now.rev, &[(def.key.field.clone(), value)])
                        .await;
                    let written = match written {
                        Ok(written) => written,
                        Err(e) if e.kind == ErrorKind::Internal => return Err(e),
                        Err(e) => {
                            let first = e.fields.first();
                            done.problems.push(Problem {
                                key,
                                field: first.map(|f| f.field.clone()),
                                code: first.map_or(e.code, |f| f.code).to_string(),
                            });
                            continue;
                        }
                    };
                    texts[0] = key.clone();
                    // Changed here meanwhile: it is sent again.
                    let rev = (now.rev == out.rev).then_some(written.rev);
                    (key, rev)
                }
            };
            keep(conn, sync, out.record, &key, rev, &texts).await?;
            done.sent += 1;
        }
        Ok(done)
    }
}

/// A value as it is sent: a number as a JSON number, a truth value as one,
/// nothing as null, anything else as its text.
fn sent_value(cell: &Cell) -> Value {
    match cell {
        Cell::Empty => Value::Null,
        Cell::Bool(b) => Value::Bool(*b),
        Cell::Number(n) => n
            .parse::<serde_json::Number>()
            .map_or_else(|_| Value::String(n.clone()), Value::Number),
        other => Value::String(other.text()),
    }
}

/// What sync `sync` knows of the records of these keys.
async fn known_by_key(
    conn: &mut PgConnection,
    sync: i64,
    keys: &[String],
) -> Result<HashMap<String, Known>, Error> {
    let rows: Vec<(String, i64, Option<i64>, Option<Value>)> = sqlx::query_as(
        "SELECT key, record_id, rev, remote FROM meta.sync_record WHERE sync_id = $1 AND key = ANY($2)",
    )
    .bind(sync)
    .bind(keys)
    .fetch_all(&mut *conn)
    .await
    .map_err(internal)?;
    Ok(rows
        .into_iter()
        .map(|(key, record, rev, remote)| {
            let remote = remote.and_then(|r| serde_json::from_value(r).ok());
            (
                key,
                Known {
                    record,
                    rev,
                    remote,
                },
            )
        })
        .collect())
}

/// Keeps what sync `sync` knows of a record: its key, the revision both
/// sides agree on (None: changed here), what the other system has.
async fn keep(
    conn: &mut PgConnection,
    sync: &Sync,
    record: i64,
    key: &str,
    rev: Option<i64>,
    remote: &[String],
) -> Result<(), Error> {
    // A key moves to the record that has it now.
    sqlx::query("DELETE FROM meta.sync_record WHERE sync_id = $1 AND key = $2 AND record_id <> $3")
        .bind(sync.id)
        .bind(key)
        .bind(record)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    sqlx::query(
        "INSERT INTO meta.sync_record (workspace_id, sync_id, record_id, key, rev, remote) \
         VALUES ((SELECT workspace_id FROM meta.sync WHERE id = $1), $1, $2, $3, $4, $5) \
         ON CONFLICT (sync_id, record_id) DO UPDATE SET key = EXCLUDED.key, rev = EXCLUDED.rev, \
           remote = EXCLUDED.remote, seen_at = now()",
    )
    .bind(sync.id)
    .bind(record)
    .bind(key)
    .bind(rev)
    .bind(json!(remote))
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    Ok(())
}

/// The keys the other system listed in this run: still there.
async fn listed(conn: &mut PgConnection, sync: i64, keys: &[String]) -> Result<(), Error> {
    sqlx::query("UPDATE meta.sync_record SET seen_at = now() WHERE sync_id = $1 AND key = ANY($2)")
        .bind(sync)
        .bind(keys)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    Ok(())
}

/// A record the sync no longer knows.
async fn forget(conn: &mut PgConnection, sync: i64, record: i64) -> Result<(), Error> {
    sqlx::query("DELETE FROM meta.sync_record WHERE sync_id = $1 AND record_id = $2")
        .bind(sync)
        .bind(record)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    Ok(())
}

async fn announce(conn: &mut PgConnection, workspace: i64) -> Result<(), Error> {
    sqlx::query("SELECT meta.announce_definitions($1)")
        .bind(workspace)
        .execute(conn)
        .await
        .map_err(internal)?;
    Ok(())
}

fn problems_of(value: &Value) -> Vec<Problem> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            Some(Problem {
                key: p["key"].as_str()?.to_string(),
                field: p["field"].as_str().map(str::to_string),
                code: p["code"].as_str()?.to_string(),
            })
        })
        .collect()
}

/// How sync `id` went last.
pub async fn status_of(conn: &mut PgConnection, id: i64) -> Result<Status, Error> {
    type Row = (
        Option<String>,
        Option<String>,
        Option<DateTime<Utc>>,
        Option<DateTime<Utc>>,
    );
    let row: Option<Row> = sqlx::query_as(
        "SELECT last_status, last_error, last_run_at, last_ok_from FROM meta.sync WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(internal)?;
    let (last_status, last_error, last_run_at, last_ok_from) = row.ok_or_else(not_found)?;
    Ok(Status {
        last_status,
        last_error,
        last_run_at,
        last_ok_from,
    })
}

/// Run `id` as its job reads it; None if it is gone.
pub async fn running(conn: &mut PgConnection, id: i64) -> Result<Option<Running>, Error> {
    type Row = (
        i64,
        i64,
        String,
        Option<Value>,
        i32,
        i32,
        String,
        DateTime<Utc>,
    );
    let row: Option<Row> = sqlx::query_as(
        "SELECT id, sync_id, state, cursor, pages, read, phase, started_at FROM meta.sync_run WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(internal)?;
    Ok(row.map(
        |(id, sync_id, state, cursor, pages, read, phase, started_at)| Running {
            id,
            sync_id,
            state,
            cursor,
            pages,
            read,
            phase,
            started_at,
        },
    ))
}

/// Keeps what a page came to, and where the next one starts, in the
/// transaction that imported it.
pub async fn page_done(
    conn: &mut PgConnection,
    run: i64,
    read: usize,
    done: &PageDone,
    next: Option<&Value>,
) -> Result<(), Error> {
    let problems: Vec<Value> = done
        .problems
        .iter()
        .map(|p| json!({"key": p.key, "field": p.field, "code": p.code}))
        .collect();
    sqlx::query(
        "UPDATE meta.sync_run SET pages = pages + 1, read = read + $2, created = created + $3, \
           changed = changed + $4, unchanged = unchanged + $5, rejected = rejected + $6, \
           sent = sent + $10, conflicts = conflicts + $11, deleted = deleted + $12, \
           problems = CASE WHEN jsonb_array_length(problems) >= $8 THEN problems \
                           ELSE (SELECT coalesce(jsonb_agg(p), '[]') FROM (SELECT p FROM jsonb_array_elements(problems || $7) p LIMIT $8) kept) END, \
           cursor = $9, done_at = now() \
         WHERE id = $1",
    )
    .bind(run)
    .bind(i32::try_from(read).unwrap_or(i32::MAX))
    .bind(done.created)
    .bind(done.changed)
    .bind(done.unchanged)
    .bind(i32::try_from(done.problems.len()).unwrap_or(i32::MAX))
    .bind(Value::Array(problems))
    .bind(PROBLEMS_KEPT as i32)
    .bind(next)
    .bind(done.sent)
    .bind(done.conflicts)
    .bind(done.deleted)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    Ok(())
}

/// Turns run `run` from reading the other system to sending what changed
/// here, from the first record.
pub async fn to_push(conn: &mut PgConnection, run: i64) -> Result<(), Error> {
    sqlx::query("UPDATE meta.sync_run SET phase = 'push', cursor = NULL WHERE id = $1")
        .bind(run)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    Ok(())
}

/// Ends run `id` of sync `sync`: done, or failed with an error code; the
/// sync says how it went.
pub async fn run_ended(
    conn: &mut PgConnection,
    run: i64,
    sync: i64,
    error: Option<&str>,
) -> Result<(), Error> {
    let ok = error.is_none();
    sqlx::query(
        "UPDATE meta.sync_run SET state = CASE WHEN $2 THEN 'done' ELSE 'failed' END, error = $3, done_at = now() \
         WHERE id = $1 AND state = 'running'",
    )
    .bind(run)
    .bind(ok)
    .bind(error)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    sqlx::query(
        "UPDATE meta.sync SET last_status = CASE WHEN $2 THEN 'ok' ELSE 'failed' END, last_error = $3, last_run_at = now(), \
           last_ok_from = CASE WHEN $2 THEN (SELECT started_at FROM meta.sync_run WHERE id = $4) ELSE last_ok_from END \
         WHERE id = $1",
    )
    .bind(sync)
    .bind(ok)
    .bind(error)
    .bind(run)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    Ok(())
}

/// Hands a run on to the next job, after the pages of this one.
pub async fn go_on(conn: &mut PgConnection, workspace: i64, run: i64) -> Result<(), Error> {
    no50kyear_jobs::enqueue(
        conn,
        &no50kyear_jobs::NewJob::new(Some(workspace), RUN_JOB, json!({ "run": run }))
            .key(format!("sync-run-{run}-{}", Utc::now().timestamp_micros())),
    )
    .await
    .map_err(internal)?;
    Ok(())
}
