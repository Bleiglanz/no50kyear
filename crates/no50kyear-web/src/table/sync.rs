// SPDX-License-Identifier: MIT OR Apache-2.0

//! The sync of a table (plan 8.3): `…/t/{table}/sync`, for administrators
//! — where its records come from (a connection's action that reads a
//! list), the key, where each field is in a remote record, which way the
//! records go, the actions that send and who wins a conflict, the
//! schedule; "sync now"; how it went and its latest runs — and the job
//! that makes a run ([`sync_job`]).

use super::*;
use no50kyear_core::seal::Key;
use no50kyear_core::sync::{Deletions, Direction, Mapped, Schedule, SyncDef, Wins};
use no50kyear_jobs::{Context, Failure, Job, Outcome as JobOutcome};
use no50kyear_records::Records;
use no50kyear_records::connections::{self, Outcome};
use no50kyear_records::sync::{self, PAGES_MAX, PAGES_PER_JOB, Run, Sent, Status};
use no50kyear_script::http::Outbound;
use serde_json::{Map, Value};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

const RUNS_SHOWN: i64 = 30;

fn given<'p>(pairs: &'p [(String, String)], name: &str) -> &'p str {
    pairs
        .iter()
        .find(|(n, _)| n == name)
        .map_or("", |(_, v)| v.as_str())
}

/// The definition the form says. An input that is not a JSON object is
/// kept as a value the check refuses.
fn def_of(pairs: &[(String, String)]) -> SyncDef {
    let (connection, action) = given(pairs, "source")
        .split_once('/')
        .map_or((String::new(), String::new()), |(c, a)| {
            (c.to_string(), a.to_string())
        });
    let key = given(pairs, "key").to_string();
    let input: Map<String, Value> = match given(pairs, "input").trim() {
        "" => Map::new(),
        text => match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(o)) => o,
            _ => Map::from_iter([("".to_string(), Value::Array(Vec::new()))]),
        },
    };
    let cron = given(pairs, "cron").trim();
    let zone = given(pairs, "time_zone").trim();
    SyncDef {
        connection,
        action,
        input,
        since: Some(given(pairs, "since").trim().to_string()).filter(|s| !s.is_empty()),
        key: Mapped {
            field: key.clone(),
            path: given(pairs, "key_path").trim().to_string(),
        },
        map: pairs
            .iter()
            .filter_map(|(n, v)| Some((n.strip_prefix("map.")?, v.trim())))
            .filter(|(f, v)| !v.is_empty() && *f != key)
            .map(|(f, v)| Mapped {
                field: f.to_string(),
                path: v.to_string(),
            })
            .collect(),
        direction: Direction::parse(given(pairs, "direction")).unwrap_or_default(),
        create: Some(given(pairs, "create").trim().to_string()).filter(|s| !s.is_empty()),
        update: Some(given(pairs, "update").trim().to_string()).filter(|s| !s.is_empty()),
        wins: Wins::parse(given(pairs, "wins")).unwrap_or_default(),
        updated: Some(given(pairs, "updated").trim().to_string()).filter(|s| !s.is_empty()),
        deletions: Deletions::parse(given(pairs, "deletions")).unwrap_or_default(),
        delete: Some(given(pairs, "delete").trim().to_string()).filter(|s| !s.is_empty()),
        schedule: (!cron.is_empty()).then(|| Schedule {
            cron: cron.to_string(),
            time_zone: if zone.is_empty() {
                "UTC".into()
            } else {
                zone.to_string()
            },
        }),
    }
}

/// The settings as saved, or an empty start.
fn saved(records: &Records) -> (SyncDef, bool) {
    match records.sync() {
        Some(s) => (s.def.clone(), s.enabled),
        None => (
            SyncDef {
                connection: String::new(),
                action: String::new(),
                input: Map::new(),
                since: None,
                key: Mapped {
                    field: String::new(),
                    path: String::new(),
                },
                map: Vec::new(),
                direction: Direction::Import,
                create: None,
                update: None,
                wins: Wins::Remote,
                updated: None,
                deletions: Deletions::Keep,
                delete: None,
                schedule: None,
            },
            true,
        ),
    }
}

fn error_text(l: Locale, code: &str) -> String {
    let unnamed: Vec<(&str, String)> = [
        "name",
        "action",
        "connection",
        "url",
        "status",
        "path",
        "field",
        "table",
    ]
    .into_iter()
    .map(|p| (p, "…".to_string()))
    .collect();
    i18n::message(l, &format!("error.{code}"), &unnamed).unwrap_or_else(|| code.to_string())
}

fn runs_table(l: Locale, zone: chrono_tz::Tz, runs: &[Run]) -> Markup {
    let state = |s: &str| match s {
        "done" => i18n::t(l, "sync.run_done"),
        "failed" => i18n::t(l, "sync.run_failed"),
        _ => i18n::t(l, "sync.run_running"),
    };
    let trigger = |t: &str| match t {
        "schedule" => i18n::t(l, "sync.trigger_schedule"),
        _ => i18n::t(l, "sync.trigger_manual"),
    };
    let n = |v: i32| format::integer(l, i64::from(v));
    html! {
        @if runs.is_empty() {
            p.nx-empty { (i18n::t(l, "sync.no_runs")) }
        } @else {
            table.nx-table.nx-sync-runs {
                thead { tr {
                    th { (i18n::t(l, "automation.run_when")) }
                    th { (i18n::t(l, "sync.trigger")) }
                    th { (i18n::t(l, "automation.run_outcome")) }
                    th { (i18n::t(l, "sync.pages")) }
                    th { (i18n::t(l, "sync.read")) }
                    th { (i18n::t(l, "sync.created")) }
                    th { (i18n::t(l, "sync.changed")) }
                    th { (i18n::t(l, "sync.unchanged")) }
                    th { (i18n::t(l, "sync.rejected")) }
                    th { (i18n::t(l, "sync.sent")) }
                    th { (i18n::t(l, "sync.conflicts")) }
                    th { (i18n::t(l, "sync.deleted")) }
                } }
                tbody {
                    @for r in runs {
                        tr data-run=(r.id) data-state=(r.state) {
                            td { (format::instant(l, r.started_at, zone)) }
                            td { (trigger(&r.trigger)) }
                            td {
                                span.nx-tag { (state(&r.state)) }
                                @if let Some(error) = &r.error { " " (error_text(l, error)) }
                            }
                            td { (n(r.pages)) }
                            td { (n(r.read)) }
                            td { (n(r.created)) }
                            td { (n(r.changed)) }
                            td { (n(r.unchanged)) }
                            td {
                                (n(r.rejected))
                                @if !r.problems.is_empty() {
                                    details {
                                        summary { (i18n::t(l, "sync.problems")) }
                                        ul {
                                            @for p in &r.problems {
                                                li {
                                                    code { (p.key) } ": "
                                                    @if let Some(field) = &p.field { (field) " — " }
                                                    (error_text(l, &p.code))
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            td { (n(r.sent)) }
                            td { (n(r.conflicts)) }
                            td { (n(r.deleted)) }
                        }
                    }
                }
            }
        }
    }
}

struct Shown {
    def: SyncDef,
    enabled: bool,
    exists: bool,
    status: Option<Status>,
    runs: Vec<Run>,
    input_text: String,
}

fn content(place: &Place, records: &Records, shown: &Shown, problems: &Problems) -> Markup {
    let inside = place.inside;
    let l = inside.visitor.locale;
    let zone = zone(inside);
    let here = format!("{}/sync", place.base());
    let d = &shown.def;
    let source = format!("{}/{}", d.connection, d.action);
    let lists: Vec<(String, String)> = inside
        .plain
        .connections()
        .iter()
        .flat_map(|c| {
            c.def
                .actions
                .iter()
                .filter(|a| a.records.is_some())
                .map(move |a| {
                    (
                        format!("{}/{}", c.internal_name, a.name),
                        format!("{} — {}", c.name, a.name),
                    )
                })
        })
        .collect();
    // Actions that send a body, by connection: those of the list's
    // connection are the ones a save takes.
    let writes: Vec<(&str, Vec<&str>)> = inside
        .plain
        .connections()
        .iter()
        .map(|c| {
            (
                c.name.as_str(),
                c.def
                    .actions
                    .iter()
                    .filter(|a| a.method.has_body())
                    .map(|a| a.name.as_str())
                    .collect::<Vec<_>>(),
            )
        })
        .filter(|(_, actions)| !actions.is_empty())
        .collect();
    let deletes: Vec<(&str, Vec<&str>)> = inside
        .plain
        .connections()
        .iter()
        .map(|c| {
            (
                c.name.as_str(),
                c.def
                    .actions
                    .iter()
                    .filter(|a| a.method != no50kyear_core::connection::Method::Get)
                    .map(|a| a.name.as_str())
                    .collect::<Vec<_>>(),
            )
        })
        .filter(|(_, actions)| !actions.is_empty())
        .collect();
    let offered = |name: &str| {
        writes
            .iter()
            .chain(&deletes)
            .any(|(_, a)| a.contains(&name))
    };
    let me = records.as_sync();
    let keys = me.import_keys();
    let fields = me.importable();
    let path_of = |field: &str| {
        d.map
            .iter()
            .find(|m| m.field == field)
            .map_or("", |m| m.path.as_str())
    };
    let err = |name: &str| {
        html! { @if let Some(p) = problems.field(name) { span.nx-field-error role="alert" { (p) } } }
    };
    html! {
        h1 { (i18n::t_with(l, "sync.title", &[("table", place.table.name.clone())])) }
        p { a href=(place.base()) { (place.table.name) } }
        p.nx-note { (i18n::t(l, "sync.hint")) }
        @if let Some(status) = &shown.status {
            p #nx-sync-status {
                @match status.last_status.as_deref() {
                    Some("ok") => span.nx-tag data-status="ok" { (i18n::t(l, "sync.status_ok")) },
                    Some(_) => span.nx-tag data-status="failed" { (i18n::t(l, "sync.status_failed")) },
                    None => span.nx-tag data-status="new" { (i18n::t(l, "sync.status_new")) },
                }
                @if let Some(at) = status.last_run_at {
                    " " (i18n::t_with(l, "sync.last_run", &[("when", format::instant(l, at, zone))]))
                }
                @if let Some(error) = &status.last_error { " — " (error_text(l, error)) }
            }
            form.nx-inline method="post" action={ (here) "/run" } hx-post={ (here) "/run" } hx-target="#nx-content" {
                input type="hidden" name=(crate::session::CSRF_FIELD) value=(inside.principal.csrf());
                button type="submit" { (i18n::t(l, "sync.run_now")) }
            }
        }
        @if lists.is_empty() {
            p.nx-empty { (i18n::t(l, "sync.no_lists")) }
        }
        form.nx-form #nx-sync-settings method="post" action=(here) hx-post=(here) hx-target="#nx-content" {
            h2 { (i18n::t(l, "sync.settings")) }
            (form_start(&inside.principal.csrf(), problems))
            label.nx-field {
                span.nx-field-label { (i18n::t(l, "sync.source")) }
                select name="source" aria-invalid=[(problems.field("connection").is_some() || problems.field("action").is_some()).then_some("true")] {
                    option value="" {}
                    @for (value, label) in &lists {
                        option value=(value) selected[*value == source] { (label) }
                    }
                }
                (err("connection")) (err("action"))
            }
            label.nx-field {
                span.nx-field-label { (i18n::t(l, "sync.input")) }
                textarea name="input" rows="2" placeholder="{\"status\": \"active\"}" { (shown.input_text) }
                (err("input"))
            }
            (field(&i18n::t(l, "sync.since"), "since", "text", d.since.as_deref().unwrap_or(""), false, problems))
            label.nx-field {
                span.nx-field-label { (i18n::t(l, "sync.key")) }
                select name="key" aria-invalid=[problems.field("key").is_some().then_some("true")] {
                    option value="" {}
                    @for f in &keys {
                        option value=(f.internal_name) selected[f.internal_name == d.key.field] { (f.name) }
                    }
                }
                (err("key"))
            }
            (field(&i18n::t(l, "sync.key_path"), "key_path", "text", &d.key.path, false, problems))
            fieldset.nx-view-part {
                legend { (i18n::t(l, "sync.map")) }
                p.nx-note { (i18n::t(l, "sync.map_hint")) }
                @if let Some(p) = problems.field("map") { p.nx-field-error role="alert" { (p) } }
                @for f in &fields {
                    @let name = format!("map.{}", f.internal_name);
                    label.nx-field {
                        span.nx-field-label { (f.name) }
                        input type="text" name=(name) placeholder={ "/" (f.internal_name) }
                            value=(path_of(&f.internal_name)) maxlength="500"
                            aria-invalid=[problems.field(&name).map(|_| "true")];
                        (err(&name))
                    }
                }
            }
            fieldset.nx-view-part #nx-sync-direction {
                legend { (i18n::t(l, "sync.direction")) }
                label.nx-field {
                    span.nx-field-label { (i18n::t(l, "sync.direction")) }
                    select name="direction" {
                        @for (value, text) in [
                            (Direction::Import, i18n::t(l, "sync.direction_import")),
                            (Direction::Export, i18n::t(l, "sync.direction_export")),
                            (Direction::Both, i18n::t(l, "sync.direction_both")),
                        ] {
                            option value=(value.as_str()) selected[d.direction == value] { (text) }
                        }
                    }
                }
                @for (name, label, chosen) in [
                    ("create", i18n::t(l, "sync.create"), d.create.as_deref().unwrap_or("")),
                    ("update", i18n::t(l, "sync.update"), d.update.as_deref().unwrap_or("")),
                    ("delete", i18n::t(l, "sync.delete_action"), d.delete.as_deref().unwrap_or("")),
                ] {
                    label.nx-field {
                        span.nx-field-label { (label) }
                        select name=(name) aria-invalid=[problems.field(name).is_some().then_some("true")] {
                            option value="" { (i18n::t(l, "sync.no_action")) }
                            @for (connection, actions) in (if name == "delete" { &deletes } else { &writes }) {
                                optgroup label=(connection) {
                                    @for a in actions {
                                        option value=(a) selected[*a == chosen] { (a) }
                                    }
                                }
                            }
                            // A saved action the connection no longer has.
                            @if !chosen.is_empty() && !offered(chosen) {
                                option value=(chosen) selected { (chosen) }
                            }
                        }
                        (err(name))
                    }
                }
                label.nx-field {
                    span.nx-field-label { (i18n::t(l, "sync.wins")) }
                    select name="wins" {
                        @for (value, text) in [
                            (Wins::Remote, i18n::t(l, "sync.wins_remote")),
                            (Wins::Table, i18n::t(l, "sync.wins_table")),
                            (Wins::Newest, i18n::t(l, "sync.wins_newest")),
                        ] {
                            option value=(value.as_str()) selected[d.wins == value] { (text) }
                        }
                    }
                }
                (field(&i18n::t(l, "sync.updated"), "updated", "text", d.updated.as_deref().unwrap_or(""), false, problems))
                label.nx-field {
                    span.nx-field-label { (i18n::t(l, "sync.deletions")) }
                    select name="deletions" aria-invalid=[problems.field("deletions").is_some().then_some("true")] {
                        @for (value, text) in [
                            (Deletions::Keep, i18n::t(l, "sync.deletions_keep")),
                            (Deletions::Here, i18n::t(l, "sync.deletions_here")),
                            (Deletions::Both, i18n::t(l, "sync.deletions_both")),
                        ] {
                            option value=(value.as_str()) selected[d.deletions == value] { (text) }
                        }
                    }
                    (err("deletions"))
                }
            }
            fieldset.nx-view-part {
                legend { (i18n::t(l, "sync.schedule")) }
                p.nx-note { (i18n::t(l, "sync.schedule_hint")) }
                (field(&i18n::t(l, "sync.cron"), "cron", "text", d.schedule.as_ref().map_or("", |s| s.cron.as_str()), false, problems))
                (field(&i18n::t(l, "sync.time_zone"), "time_zone", "text", d.schedule.as_ref().map_or("UTC", |s| s.time_zone.as_str()), false, problems))
                (err("schedule"))
            }
            label.nx-check {
                input type="checkbox" name="enabled" value="1" checked[shown.enabled];
                span { (i18n::t(l, "sync.enabled")) }
            }
            button type="submit" { (i18n::t(l, "form.save")) }
        }
        @if shown.exists {
            h2 { (i18n::t(l, "sync.runs")) }
            (runs_table(l, zone, &shown.runs))
            form.nx-inline hx-delete=(here) hx-confirm=(i18n::t(l, "sync.delete_confirm")) {
                button.nx-danger type="submit" { (i18n::t(l, "sync.delete")) }
            }
        }
    }
}

async fn show_page(
    state: &AppState,
    place: &Place<'_>,
    typed: Option<(&[(String, String)], &Error)>,
) -> Response {
    let inside = place.inside;
    let l = inside.visitor.locale;
    let read = async {
        let mut tx = inside.principal.begin(&state.db).await?;
        let records = Records::open(&mut tx, &inside.plain, &place.table.internal_name).await?;
        if !records.may_import_without_automations() {
            // Administrators only.
            return Err(Error::new(ErrorKind::Forbidden, "sync.forbidden"));
        }
        let (status, runs) = if records.sync().is_some() {
            (
                Some(records.sync_status(&mut tx).await?),
                records.sync_runs(&mut tx, RUNS_SHOWN).await?,
            )
        } else {
            (None, Vec::new())
        };
        Ok::<_, Error>((records, status, runs))
    }
    .await;
    let (records, status, runs) = match read {
        Ok(read) => read,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let exists = records.sync().is_some();
    let (def, enabled, input_text) = match typed {
        Some((pairs, _)) => (
            def_of(pairs),
            !given(pairs, "enabled").is_empty(),
            given(pairs, "input").to_string(),
        ),
        None => {
            let (def, enabled) = saved(&records);
            let text = if def.input.is_empty() {
                String::new()
            } else {
                Value::Object(def.input.clone()).to_string()
            };
            (def, enabled, text)
        }
    };
    let shown = Shown {
        def,
        enabled,
        exists,
        status,
        runs,
        input_text,
    };
    let problems = typed.map_or_else(Problems::none, |(_, e)| Problems::of(e, &inside.visitor));
    let body = content(place, &records, &shown, &problems);
    let title = i18n::t_with(l, "sync.title", &[("table", place.table.name.clone())]);
    match typed {
        Some((_, e)) => page::form_again(e, &inside.visitor, &inside.principal, &title, body),
        None => inside.page(&title, None, body, None),
    }
}

/// `GET …/sync`
pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): Path<(String, String, String)>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    show_page(&state, &place, None).await
}

/// `POST …/sync` — made or changed.
pub async fn save(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): Path<(String, String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    let saved = async {
        let mut tx = inside.principal.begin(&state.db).await?;
        let records = Records::open(&mut tx, &inside.plain, &place.table.internal_name).await?;
        records
            .save_sync(
                &mut tx,
                &def_of(&pairs),
                !given(&pairs, "enabled").is_empty(),
            )
            .await?;
        tx.commit().await.map_err(Error::internal)
    }
    .await;
    match saved {
        Ok(()) => page::go(&inside.visitor, &format!("{}/sync", place.base())),
        Err(e) if Problems::belongs_in_form(&e) => {
            show_page(&state, &place, Some((&pairs, &e))).await
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// `POST …/sync/run` — a run now.
pub async fn run_now(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): Path<(String, String, String)>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    let started = async {
        let mut tx = inside.principal.begin(&state.db).await?;
        let records = Records::open(&mut tx, &inside.plain, &place.table.internal_name).await?;
        records.start_sync(&mut tx, "manual").await?;
        tx.commit().await.map_err(Error::internal)
    }
    .await;
    match started {
        Ok(()) => page::go(&inside.visitor, &format!("{}/sync", place.base())),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// `DELETE …/sync`
pub async fn delete(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): Path<(String, String, String)>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    let gone = async {
        let mut tx = inside.principal.begin(&state.db).await?;
        let records = Records::open(&mut tx, &inside.plain, &place.table.internal_name).await?;
        records.delete_sync(&mut tx).await?;
        tx.commit().await.map_err(Error::internal)
    }
    .await;
    match gone {
        Ok(()) => page::go(&inside.visitor, &format!("{}/sync", place.base())),
        Err(e) => respond(&e, &inside.visitor),
    }
}

// ---------------------------------------------------------------- the job

/// The handler of [`sync::RUN_JOB`]: a run started by the schedule (payload
/// `sync`) is started and handed to its own job; a run (payload `run`)
/// reads up to [`PAGES_PER_JOB`] pages, each imported and kept in a
/// transaction of its own as the job's user, and hands on to the next job
/// if the list goes on. No transaction is held while a page is read. A
/// page that is not answered at all is tried again while attempts are
/// left, from where the run stands; anything else ends the run, failed.
pub fn sync_job(
    outbound: Arc<Outbound>,
    key: Option<Arc<Key>>,
    cache: Arc<no50kyear_catalog::CatalogCache>,
) -> impl Fn(Job, Context) -> Pin<Box<dyn Future<Output = JobOutcome> + Send>> + Send + Sync + 'static
{
    move |job, ctx| {
        let (outbound, key, cache) = (outbound.clone(), key.clone(), cache.clone());
        Box::pin(async move {
            let pool = ctx.db.app.clone();
            no50kyear_records::hooks::logging(
                pool,
                run(&outbound, key.as_deref(), &cache, job, ctx),
            )
            .await
        })
    }
}

fn failure(e: Error) -> Failure {
    match e.kind {
        ErrorKind::Internal => Failure::retry(e.code),
        _ => Failure::permanent(e.code),
    }
}

/// Ends run `run` of sync `sync`, failed with `code`, on a transaction of
/// its own.
async fn failed(ctx: &Context, run: i64, sync_id: i64, code: &str) -> JobOutcome {
    let mut tx = ctx.begin().await?;
    sync::run_ended(&mut tx, run, sync_id, Some(code))
        .await
        .map_err(failure)?;
    tx.commit().await.map_err(Failure::retry)
}

async fn run(
    outbound: &Outbound,
    key: Option<&Key>,
    cache: &no50kyear_catalog::CatalogCache,
    job: Job,
    ctx: Context,
) -> JobOutcome {
    let Some(workspace) = job.workspace_id else {
        return Err(Failure::permanent("the job names no workspace"));
    };
    // The schedule's job starts a run, which its own job makes.
    if let Some(id) = job.payload["sync"].as_i64() {
        let mut tx = ctx.begin().await?;
        let catalog = cache.get(&mut tx, workspace).await.map_err(failure)?;
        let Some(found) = catalog.syncs().iter().find(|s| s.id == id && s.enabled) else {
            return Ok(());
        };
        let Some(table) = catalog.table_by_id(found.tbl_id) else {
            return Ok(());
        };
        let records = Records::open(&mut tx, &catalog, &table.internal_name)
            .await
            .map_err(failure)?;
        return match records.start_sync(&mut tx, "schedule").await {
            Ok(_) => tx.commit().await.map_err(Failure::retry),
            // The one before is still at it.
            Err(e) if e.code == "sync.running" => Ok(()),
            Err(e) => Err(failure(e)),
        };
    }
    let Some(run_id) = job.payload["run"].as_i64() else {
        return Err(Failure::permanent("the payload names no run"));
    };
    for _ in 0..PAGES_PER_JOB {
        // What the run stands at, and what it needs for the next page.
        let mut tx = ctx.begin().await?;
        let catalog = cache.get(&mut tx, workspace).await.map_err(failure)?;
        let Some(at) = sync::running(&mut tx, run_id).await.map_err(failure)? else {
            return Ok(());
        };
        if at.state != "running" {
            return Ok(());
        }
        let Some(found) = catalog.syncs().iter().find(|s| s.id == at.sync_id) else {
            drop(tx);
            return failed(
                &ctx,
                run_id,
                at.sync_id,
                Error::new(ErrorKind::NotFound, "sync.not_found").code,
            )
            .await;
        };
        if at.pages >= PAGES_MAX {
            drop(tx);
            return failed(
                &ctx,
                run_id,
                found.id,
                Error::new(ErrorKind::TooLarge, "sync.too_many_pages").code,
            )
            .await;
        }
        let def = found.def.clone();
        if at.phase == "push" {
            drop(tx);
            match push_step(outbound, key, cache, &job, &ctx, workspace, &at, found).await? {
                Step::More => continue,
                Step::Ended => return Ok(()),
            }
        }
        let prepared = connections::prepare(&mut tx, &catalog, key, &def.connection).await;
        let status = sync::status_of(&mut tx, found.id).await.map_err(failure)?;
        tx.rollback().await.map_err(Failure::retry)?;
        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err(e) => return failed(&ctx, run_id, found.id, e.code).await,
        };
        let mut input = def.input.clone();
        // Only a run that reads the whole list sees what is gone there.
        let whole = def.since.is_none() || status.last_ok_from.is_none();
        if let (Some(param), Some(from)) = (&def.since, status.last_ok_from) {
            input.insert(param.clone(), Value::String(from.to_rfc3339()));
        }
        // The page, without a transaction.
        let (trace, page) = no50kyear_script::connector::read_page(
            outbound,
            &prepared.def,
            prepared.secret.as_deref(),
            &def.action,
            &Value::Object(input),
            at.cursor.as_ref(),
        )
        .await;
        let outcome = Outcome::of(&trace, page.as_ref().err());
        let logged = async {
            let mut tx = ctx.begin().await?;
            connections::logged(&mut tx, &prepared, &def.action, "sync", &outcome)
                .await
                .map_err(failure)?;
            tx.commit().await.map_err(Failure::retry)
        }
        .await;
        if let Err(e) = logged {
            tracing::warn!(error = ?e, "a page of a sync was not logged");
        }
        let page = match page {
            Ok(page) => page,
            Err(e) if e.code == "script.http_failed" && job.attempt < job.max_attempts => {
                return Err(Failure::retry(e.code));
            }
            Err(e) => return failed(&ctx, run_id, found.id, e.code).await,
        };
        // The page, imported and kept with where the next one starts.
        let mut tx = ctx.begin().await?;
        let catalog = cache.get(&mut tx, workspace).await.map_err(failure)?;
        let Some(table) = catalog.table_by_id(found.tbl_id) else {
            drop(tx);
            return failed(
                &ctx,
                run_id,
                found.id,
                Error::new(ErrorKind::NotFound, "table.not_found").code,
            )
            .await;
        };
        let imported = async {
            let records = Records::open(&mut tx, &catalog, &table.internal_name).await?;
            let mut done = records.sync_page(&mut tx, &def, &page.records).await?;
            if page.next.is_none() && whole {
                let read = at.read + i32::try_from(page.records.len()).unwrap_or(i32::MAX);
                let vanished = records
                    .sync_vanished(&mut tx, &def, at.started_at, read)
                    .await?;
                done.deleted += vanished.deleted;
                done.problems.extend(vanished.problems);
            }
            sync::page_done(
                &mut tx,
                run_id,
                page.records.len(),
                &done,
                page.next.as_ref(),
            )
            .await?;
            if page.next.is_none() {
                if def.direction.pushes() {
                    // Now what changed here goes there.
                    sync::to_push(&mut tx, run_id).await?;
                } else {
                    sync::run_ended(&mut tx, run_id, found.id, None).await?;
                }
            }
            Ok::<_, Error>(())
        }
        .await;
        match imported {
            Ok(()) => tx.commit().await.map_err(Failure::retry)?,
            Err(e) if e.kind == ErrorKind::Internal => return Err(Failure::retry(e.code)),
            Err(e) => {
                drop(tx);
                return failed(&ctx, run_id, found.id, e.code).await;
            }
        }
        if page.next.is_none() && !def.direction.pushes() {
            return Ok(());
        }
    }
    // The list goes on: the next job takes it from here.
    let mut tx = ctx.begin().await?;
    sync::go_on(&mut tx, workspace, run_id)
        .await
        .map_err(failure)?;
    tx.commit().await.map_err(Failure::retry)
}

/// What a step of a run came to.
enum Step {
    /// The run goes on.
    More,
    /// The run ended (done or failed).
    Ended,
}

/// One sending step of run `at`: the next batch of records that changed
/// here, sent one by one with no transaction held, then what came of it
/// kept with where the next batch starts. A record the other system does
/// not take is a problem of the run; a call that is not answered ends the
/// step after keeping what was sent, and the job is tried again.
#[allow(clippy::too_many_arguments)]
async fn push_step(
    outbound: &Outbound,
    key: Option<&Key>,
    cache: &no50kyear_catalog::CatalogCache,
    job: &Job,
    ctx: &Context,
    workspace: i64,
    at: &sync::Running,
    found: &no50kyear_core::catalog::Sync,
) -> Result<Step, Failure> {
    let def = found.def.clone();
    let after = at
        .cursor
        .as_ref()
        .and_then(|c| c["after"].as_str())
        .map(str::to_string);
    // The batch and the connection, then no transaction.
    let mut tx = ctx.begin().await?;
    let catalog = cache.get(&mut tx, workspace).await.map_err(failure)?;
    let Some(table) = catalog.table_by_id(found.tbl_id) else {
        drop(tx);
        failed(
            ctx,
            at.id,
            found.id,
            Error::new(ErrorKind::NotFound, "table.not_found").code,
        )
        .await?;
        return Ok(Step::Ended);
    };
    let first = after.is_none();
    let batch = async {
        let records = Records::open(&mut tx, &catalog, &table.internal_name).await?;
        // The records deleted here go first, with the first batch.
        let gone = if first {
            records.sync_deleted_here(&mut tx, &def).await?
        } else {
            Vec::new()
        };
        let batch = records.sync_outgoing(&mut tx, &def, after).await?;
        Ok::<_, Error>((gone, batch))
    }
    .await;
    let prepared = connections::prepare(&mut tx, &catalog, key, &def.connection).await;
    tx.rollback().await.map_err(Failure::retry)?;
    let ((gone, batch), prepared) = match (batch, prepared) {
        (Ok(batch), Ok(prepared)) => (batch, prepared),
        (Err(e), _) | (_, Err(e)) if e.kind == ErrorKind::Internal => {
            return Err(Failure::retry(e.code));
        }
        (Err(e), _) | (_, Err(e)) => {
            failed(ctx, at.id, found.id, e.code).await?;
            return Ok(Step::Ended);
        }
    };
    // Each record, without a transaction.
    let mut sent: Vec<(sync::Outgoing, Sent)> = Vec::new();
    let mut calls: Vec<(String, Outcome)> = Vec::new();
    let mut outage = None;
    let mut removed: Vec<(sync::Outgoing, Sent)> = Vec::new();
    for out in &gone {
        let action = def.delete.clone().unwrap_or_default();
        let (trace, answer) = no50kyear_script::connector::invoke(
            outbound,
            &prepared.def,
            prepared.secret.as_deref(),
            &action,
            &out.body,
        )
        .await;
        calls.push((action, Outcome::of(&trace, answer.as_ref().err())));
        let what = match answer {
            // Gone there already is as good as deleted.
            Ok(answer) if (200..300).contains(&answer.status) || answer.status == 404 => {
                Sent::Taken(answer.body)
            }
            Ok(_) => Sent::Refused(
                Error::new(ErrorKind::Conflict, "sync.send_refused")
                    .code
                    .into(),
            ),
            Err(e) if e.code == "script.http_failed" => {
                outage = Some(e.code);
                break;
            }
            Err(e) => Sent::Refused(e.code.to_string()),
        };
        removed.push((out.clone(), what));
    }
    for out in batch.records.iter().take_while(|_| outage.is_none()) {
        let action = match out.key {
            Some(_) => def.update.clone().unwrap_or_default(),
            None => def.create.clone().unwrap_or_default(),
        };
        let (trace, answer) = no50kyear_script::connector::invoke(
            outbound,
            &prepared.def,
            prepared.secret.as_deref(),
            &action,
            &out.body,
        )
        .await;
        calls.push((action, Outcome::of(&trace, answer.as_ref().err())));
        let what = match answer {
            Ok(answer) if (200..300).contains(&answer.status) => Sent::Taken(answer.body),
            Ok(_) => Sent::Refused(
                Error::new(ErrorKind::Conflict, "sync.send_refused")
                    .code
                    .into(),
            ),
            Err(e) if e.code == "script.http_failed" => {
                outage = Some(e.code);
                break;
            }
            Err(e) => Sent::Refused(e.code.to_string()),
        };
        sent.push((out.clone(), what));
    }
    // What came of it, and where the next batch starts.
    let mut tx = ctx.begin().await?;
    for (action, outcome) in &calls {
        if let Err(e) = connections::logged(&mut tx, &prepared, action, "sync", outcome).await {
            tracing::warn!(error = ?e, "a call of a sync was not logged");
        }
    }
    let catalog = cache.get(&mut tx, workspace).await.map_err(failure)?;
    let kept = async {
        let table = catalog
            .table_by_id(found.tbl_id)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "table.not_found"))?;
        let records = Records::open(&mut tx, &catalog, &table.internal_name).await?;
        let mut done = records.sync_sent(&mut tx, &def, &sent).await?;
        let deleted = records.sync_removed(&mut tx, &removed).await?;
        done.deleted += deleted.deleted;
        done.problems.extend(deleted.problems);
        if outage.is_some() {
            // The batch is read again: what was sent now agrees.
            sync::page_done(&mut tx, at.id, 0, &done, at.cursor.as_ref()).await?;
            return Ok::<_, Error>(false);
        }
        let next = batch
            .next
            .as_ref()
            .map(|n| serde_json::json!({ "after": n }));
        sync::page_done(&mut tx, at.id, 0, &done, next.as_ref()).await?;
        if next.is_none() {
            sync::run_ended(&mut tx, at.id, found.id, None).await?;
        }
        Ok(next.is_some())
    }
    .await;
    match kept {
        Ok(more) => {
            tx.commit().await.map_err(Failure::retry)?;
            match outage {
                Some(code) if job.attempt < job.max_attempts => Err(Failure::retry(code)),
                Some(code) => {
                    failed(ctx, at.id, found.id, code).await?;
                    Ok(Step::Ended)
                }
                None if more => Ok(Step::More),
                None => Ok(Step::Ended),
            }
        }
        Err(e) if e.kind == ErrorKind::Internal => Err(Failure::retry(e.code)),
        Err(e) => {
            drop(tx);
            failed(ctx, at.id, found.id, e.code).await?;
            Ok(Step::Ended)
        }
    }
}
