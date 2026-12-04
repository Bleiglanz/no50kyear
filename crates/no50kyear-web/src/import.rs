// SPDX-License-Identifier: MIT OR Apache-2.0

//! The import of records into a table (`…/t/{table}/import`, ADR 7), in
//! steps that are each an address: choose a file (it is uploaded like any
//! file and named by the number of its document), say which column goes
//! into which field and how rows are treated, look at what would happen,
//! and then let it happen (POST). Nothing is kept between the steps but
//! the uploaded file; the plan travels in the address.
//!
//! What a row may do is decided by `no50kyear-records`: an import is the
//! visitor creating and changing records, many at once.
//!
//! A file with more rows than one request writes ([`ROWS_MAX`]) is
//! imported by a job (`records.import`), as the visitor: its rows wait in
//! `meta.import_row` and are written a piece at a time, each piece its own
//! transaction. The rows that are refused are left out and listed; the
//! page of the run (`…/import/run/{job}`) says how far it is.

use crate::error::{message, respond};
use crate::page::{Problems, form_start};
use crate::session::{AppState, SessionTx};
use crate::table::{place, zone};
use crate::workspace::Inside;
use axum::extract::{Path, Query, State};
use axum::response::Response;
use futures_util::StreamExt;
use maud::{Markup, html};
use no50kyear_core::catalog::Action;
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n::{self, Locale};
use no50kyear_files::Found;
use no50kyear_records::Records;
use no50kyear_records::import::{Done, Mode, Parsed, Plan, ROWS_MAX, Report, read};
use serde_json::{Value, json};
use sqlx::Row;
use std::sync::Arc;

/// The largest file an import reads.
const FILE_MAX: i64 = 100 * 1024 * 1024;
/// Rejected rows a report lists.
const LISTED: usize = 50;
/// Rejected rows the page of a run lists.
const RUN_LISTED: i64 = 200;
/// The kind of the job that imports a large file.
pub const IMPORT_JOB: &str = "records.import";
/// Rows a job writes in one transaction.
const PIECE: i64 = 500;
/// Rows of a large file the check before the run looks at.
const CHECKED: usize = 1_000;

fn given<'p>(pairs: &'p [(String, String)], name: &str) -> &'p str {
    pairs
        .iter()
        .find(|(n, _)| n == name)
        .map_or("", |(_, v)| v.as_str())
}

/// Reads the uploaded file of an import: a document of this workspace
/// that the visitor uploaded.
async fn read_file(
    state: &AppState,
    tx: &mut sqlx::PgConnection,
    workspace: i64,
    document: &str,
) -> Result<Parsed, Error> {
    let missing = || Error::new(ErrorKind::NotFound, "file.not_found");
    let id: i64 = document.parse().map_err(|_| missing())?;
    let document = match state.files.find(tx, workspace, id).await? {
        Found::Granted(document) => document,
        Found::IfHeld(_) => return Err(missing()),
    };
    if document.size_bytes > FILE_MAX {
        return Err(Error::new(ErrorKind::TooLarge, "import.file_too_large")
            .param("max", FILE_MAX / (1024 * 1024)));
    }
    let mut content = state.files.read(&document).await?;
    let mut bytes = Vec::with_capacity(document.size_bytes.clamp(0, 1 << 26) as usize);
    while let Some(chunk) = content.next().await {
        bytes.extend_from_slice(&chunk.map_err(Error::internal)?);
    }
    read(bytes, document.file_name.clone()).await
}

/// The plan as the form of the mapping sends it. A column without a
/// choice yet goes to the field of its name, if there is one.
fn plan_of(records: &Records, parsed: &Parsed, pairs: &[(String, String)], l: Locale) -> Plan {
    let importable = records.importable();
    let chosen = pairs.iter().any(|(name, _)| name.starts_with("map."));
    let mapping = parsed
        .header
        .iter()
        .enumerate()
        .map(|(at, head)| {
            if chosen {
                return Some(given(pairs, &format!("map.{at}")).to_string())
                    .filter(|name| !name.is_empty());
            }
            let head = head.to_lowercase();
            if head == "id" {
                return Some("id".to_string());
            }
            importable
                .iter()
                .find(|f| f.name.to_lowercase() == head || f.internal_name == head)
                .map(|f| f.internal_name.clone())
        })
        .collect();
    Plan {
        mapping,
        mode: Mode::parse(given(pairs, "mode")).unwrap_or(Mode::Append),
        key: Some(given(pairs, "key").to_string()).filter(|k| !k.is_empty()),
        style: Locale::from_code(given(pairs, "style")).unwrap_or(l),
        automations: given(pairs, "without_automations").is_empty(),
    }
}

fn report_markup(l: Locale, report: &Report, inside: &Inside, records: &Records) -> Markup {
    let count = |n: usize| no50kyear_core::format::integer(l, n as i64);
    html! {
        section.nx-import-report data-applied[report.applied] {
            h2 {
                @if report.applied { (i18n::t(l, "import.done")) } @else { (i18n::t(l, "import.would")) }
            }
            ul {
                li data-count="created" { (i18n::t_with(l, "import.created", &[("n", count(report.created))])) }
                li data-count="changed" { (i18n::t_with(l, "import.changed", &[("n", count(report.changed))])) }
                li data-count="unchanged" { (i18n::t_with(l, "import.unchanged", &[("n", count(report.unchanged))])) }
                li data-count="rejected" { (i18n::t_with(l, "import.rejected", &[("n", count(report.rejected.len()))])) }
            }
            @if !report.rejected.is_empty() {
                ol.nx-import-rejected {
                    @for rejected in report.rejected.iter().take(LISTED) {
                        @let problems = Problems::of(&rejected.error, &inside.visitor);
                        li data-row=(rejected.row) {
                            (i18n::t_with(l, "import.row", &[("row", count(rejected.row))])) " "
                            @if rejected.error.fields.is_empty() {
                                (message(&rejected.error, l, &inside.visitor.request_id))
                            }
                            @for field in &records.table().fields {
                                @if let Some(problem) = problems.field(&field.internal_name) {
                                    span data-f=(field.internal_name) { (field.name) ": " (problem) " " }
                                }
                            }
                        }
                    }
                }
                @if report.rejected.len() > LISTED {
                    p.nx-note { (i18n::t_with(l, "import.more_rejected", &[("n", count(report.rejected.len() - LISTED))])) }
                }
            }
        }
    }
}

/// The page of every step. `report`: what a run said.
#[allow(clippy::too_many_arguments)]
fn content(
    inside: &Inside,
    base: &str,
    table_name: &str,
    records: &Records,
    file: Option<(&str, &Parsed, &Plan)>,
    report: Option<&Report>,
    problem: Option<&Error>,
) -> Markup {
    let l = inside.visitor.locale;
    let address = format!("{base}/import");
    html! {
        h1 { (i18n::t_with(l, "import.title", &[("table", table_name.to_string())])) }
        @if let Some(problem) = problem {
            p.nx-message-error role="alert" {
                (message(problem, l, &inside.visitor.request_id))
                @if let Some(text) = Problems::of(problem, &inside.visitor).field("plan") { " " (text) }
            }
        }
        @if let Some(report) = report { (report_markup(l, report, inside, records)) }
        @match file {
            // First a file: uploaded at once, then named by its number.
            None => {
                form.nx-form method="get" action=(address) {
                    p.nx-note { (i18n::t(l, "import.hint")) }
                    div.nx-field.nx-file-control data-upload={ "/w/" (inside.ws()) "/files" }
                      data-msg-failed=(i18n::t(l, "file.upload_failed")) {
                        span.nx-field-label { (i18n::t(l, "import.file")) }
                        input type="hidden" name="doc" value="";
                        span.nx-file-shown {}
                        input type="file" accept=".csv,.txt,.xlsx,.json" aria-label=(i18n::t(l, "import.file"));
                        span.nx-file-message.nx-field-error role="alert" {}
                    }
                    button type="submit" { (i18n::t(l, "import.next")) }
                }
            }
            Some((document, parsed, plan)) => {
                @let applied = report.is_some_and(|r| r.applied);
                @if !applied {
                    // The plan: where each column goes and what happens to a row.
                    form.nx-form #nx-import-plan method="get" action=(address) {
                        input type="hidden" name="doc" value=(document);
                        p.nx-note { (i18n::t_with(l, "import.rows", &[("n", no50kyear_core::format::integer(l, parsed.rows.len() as i64))])) }
                        @if parsed.rows.len() > ROWS_MAX {
                            p.nx-note #nx-import-large {
                                (i18n::t_with(l, "import.large", &[("n", no50kyear_core::format::integer(l, CHECKED as i64))]))
                            }
                        }
                        table.nx-import-map {
                            thead { tr {
                                th { (i18n::t(l, "import.column")) }
                                th { (i18n::t(l, "import.sample")) }
                                th { (i18n::t(l, "import.field")) }
                            } }
                            tbody {
                                @for (at, head) in parsed.header.iter().enumerate() {
                                    @let target = plan.mapping.get(at).and_then(|m| m.as_deref()).unwrap_or("");
                                    tr {
                                        td { (head) }
                                        td.nx-note { (parsed.rows.first().map_or("", |row| row[at].as_str())) }
                                        td {
                                            select name={ "map." (at) } aria-label=(head) {
                                                option value="" selected[target.is_empty()] { (i18n::t(l, "import.leave_out")) }
                                                option value="id" selected[target == "id"] { (i18n::t(l, "import.record_number")) }
                                                @for field in records.importable() {
                                                    option value=(field.internal_name) selected[target == field.internal_name] { (field.name) }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        label.nx-field {
                            span.nx-field-label { (i18n::t(l, "import.mode_label")) }
                            select name="mode" {
                                @for (mode, label) in [
                                    (Mode::Append, i18n::t(l, "import.mode.append")),
                                    (Mode::Update, i18n::t(l, "import.mode.update")),
                                    (Mode::Upsert, i18n::t(l, "import.mode.upsert")),
                                ] {
                                    option value=(mode.as_str()) selected[plan.mode == mode] { (label) }
                                }
                            }
                        }
                        label.nx-field {
                            span.nx-field-label { (i18n::t(l, "import.key")) }
                            select name="key" {
                                option value="" selected[plan.key.is_none()] { "" }
                                option value="id" selected[plan.key.as_deref() == Some("id")] { (i18n::t(l, "import.record_number")) }
                                @for field in records.import_keys() {
                                    option value=(field.internal_name) selected[plan.key.as_deref() == Some(field.internal_name.as_str())] { (field.name) }
                                }
                            }
                        }
                        label.nx-field {
                            span.nx-field-label { (i18n::t(l, "import.style")) }
                            select name="style" {
                                option value="en" selected[plan.style == Locale::En] { "1,234.50 · 12/31/2026" }
                                option value="de" selected[plan.style == Locale::De] { "1.234,50 · 31.12.2026" }
                            }
                        }
                        @if records.may_import_without_automations() {
                            label.nx-check {
                                input type="checkbox" name="without_automations" value="1" checked[!plan.automations];
                                span { (i18n::t(l, "import.without_automations")) }
                            }
                        }
                        button type="submit" name="run" value="dry" { (i18n::t(l, "import.check")) }
                    }
                }
                // After a look at what would happen: the same plan, for real.
                @if let Some(report) = report.filter(|r| !r.applied) {
                    @let large = parsed.rows.len() > ROWS_MAX;
                    @if report.created + report.changed > 0 || large {
                        form.nx-form #nx-import-apply method="post" action=(address) {
                            (form_start(&inside.principal.csrf(), &Problems::none()))
                            input type="hidden" name="doc" value=(document);
                            @for (at, target) in plan.mapping.iter().enumerate() {
                                input type="hidden" name={ "map." (at) } value=(target.as_deref().unwrap_or(""));
                            }
                            input type="hidden" name="mode" value=(plan.mode.as_str());
                            input type="hidden" name="key" value=(plan.key.as_deref().unwrap_or(""));
                            input type="hidden" name="style" value=(plan.style.code());
                            @if !plan.automations {
                                input type="hidden" name="without_automations" value="1";
                                p.nx-note { (i18n::t(l, "import.without_automations_note")) }
                            }
                            @if !report.rejected.is_empty() || large {
                                label.nx-check {
                                    input type="checkbox" name="skip" value="1" required;
                                    span { (i18n::t(l, "import.skip_rejected")) }
                                }
                            }
                            button type="submit" {
                                @if large { (i18n::t(l, "import.start")) } @else { (i18n::t(l, "import.apply")) }
                            }
                        }
                    }
                }
                p { a href=(address) { (i18n::t(l, "import.other_file")) } }
            }
        }
        p { a href={ (base) "/v/all" } { (i18n::t(l, "import.back")) } }
    }
}

/// One step of the import; `apply` for the POST that writes.
async fn step(
    state: AppState,
    session: SessionTx,
    path: (String, String, String),
    pairs: Vec<(String, String)>,
    apply: bool,
) -> Response {
    let (ws, app, table) = path;
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let place = match place(&inside, &app, &table, false) {
        Ok(place) => place,
        Err(answer) => return *answer,
    };
    let l = inside.visitor.locale;
    let records = match Records::open(&mut tx, &inside.catalog, &table).await {
        // An import creates or changes: whoever may do neither has no import.
        Ok(records) if records.may(Action::Create) || records.may(Action::Edit) => records,
        Ok(_) => {
            return respond(
                &Error::new(ErrorKind::Forbidden, "record.forbidden"),
                &inside.visitor,
            );
        }
        Err(e) => return respond(&e, &inside.visitor),
    };
    let base = place.base();
    let title = i18n::t_with(l, "import.title", &[("table", place.table.name.clone())]);
    let document = given(&pairs, "doc");
    let render = |file, report: Option<&Report>, problem: Option<&Error>| {
        inside.page(
            &title,
            Some(&app),
            content(
                &inside,
                &base,
                &place.table.name,
                &records,
                file,
                report,
                problem,
            ),
            None,
        )
    };
    if document.is_empty() {
        return render(None, None, None);
    }
    let parsed = match read_file(&state, &mut tx, inside.ws(), document).await {
        Ok(parsed) => parsed,
        // Back to the first step, with what was wrong with the file.
        Err(e) if e.kind != ErrorKind::Internal => return render(None, None, Some(&e)),
        Err(e) => return respond(&e, &inside.visitor),
    };
    let plan = plan_of(&records, &parsed, &pairs, l);
    let run = apply || given(&pairs, "run") == "dry";
    if !run {
        return render(Some((document, &parsed, &plan)), None, None);
    }
    let skip = !given(&pairs, "skip").is_empty();
    let large = parsed.rows.len() > ROWS_MAX;
    if large && apply {
        // Too many rows for one request: a job writes them, as the visitor.
        let started = async {
            if !skip {
                return Err(Error::new(ErrorKind::BadRequest, "request.not_valid"));
            }
            let job = no50kyear_jobs::NewJob::new(
                Some(inside.ws()),
                IMPORT_JOB,
                json!({
                    "table": table,
                    "document": document.parse::<i64>().unwrap_or(0),
                    "mapping": plan.mapping,
                    "mode": plan.mode.as_str(),
                    "key": plan.key,
                    "style": plan.style.code(),
                    "zone": inside.principal.time_zone,
                    "automations": plan.automations,
                }),
            )
            .attempts(20);
            let id = no50kyear_jobs::enqueue(&mut tx, &job)
                .await
                .map_err(Error::internal)?;
            if !plan.automations {
                if !records.may_import_without_automations() {
                    return Err(Error::new(
                        ErrorKind::Forbidden,
                        "import.without_automations_forbidden",
                    ));
                }
                no50kyear_records::import::record_without_automations(
                    &mut tx,
                    inside.ws(),
                    &table,
                    Some(id),
                    parsed.rows.len(),
                )
                .await?;
            }
            tx.commit().await.map_err(Error::internal)?;
            Ok::<_, Error>(id)
        }
        .await;
        return match started {
            Ok(id) => crate::page::go(&inside.visitor, &format!("{base}/import/run/{id}")),
            Err(e) => respond(&e, &inside.visitor),
        };
    }
    // Of a large file the check looks at the first rows only.
    let checked;
    let to_check = if large {
        checked = Parsed {
            header: parsed.header.clone(),
            rows: parsed.rows[..CHECKED].to_vec(),
        };
        &checked
    } else {
        &parsed
    };
    let done = async {
        let report = records
            .import(&mut tx, to_check, &plan, apply, skip, zone(&inside))
            .await?;
        if report.applied {
            if !plan.automations {
                no50kyear_records::import::record_without_automations(
                    &mut tx,
                    inside.ws(),
                    &table,
                    None,
                    report.created + report.changed,
                )
                .await?;
            }
            tx.commit().await.map_err(Error::internal)?;
        }
        Ok::<_, Error>(report)
    }
    .await;
    match done {
        Ok(report) => render(Some((document, &parsed, &plan)), Some(&report), None),
        Err(e) if e.kind == ErrorKind::NotValid || e.kind == ErrorKind::Forbidden => {
            render(Some((document, &parsed, &plan)), None, Some(&e))
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path(path): Path<(String, String, String)>,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    step(state, session, path, pairs, false).await
}

pub async fn apply(
    State(state): State<AppState>,
    session: SessionTx,
    Path(path): Path<(String, String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    step(state, session, path, pairs, true).await
}

// ------------------------------------------------------------ the job

/// Why a row was refused, to be kept: the keys and parameters of its
/// messages, so that text is made in the language of whoever reads it.
fn problem_kept(error: &Error) -> Value {
    let params = |params: &no50kyear_core::error::Params| -> Value {
        Value::Object(
            params
                .iter()
                .map(|(name, value)| (name.to_string(), Value::String(value.clone())))
                .collect(),
        )
    };
    json!({
        "key": error.message_key(),
        "params": params(&error.params),
        "fields": error.fields.iter().map(|f| json!({
            "field": f.field,
            "key": f.message_key(),
            "params": params(&f.params),
        })).collect::<Vec<_>>(),
    })
}

/// The text of a kept problem: what is wrong with each field, by the name
/// of the field, or what is wrong with the row.
fn problem_text(problem: &Value, l: Locale, table: &no50kyear_core::catalog::Table) -> String {
    let text = |of: &Value| -> Option<String> {
        let params: Vec<(String, String)> = of["params"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, value)| (name.clone(), value.as_str().unwrap_or("").to_string()))
            .collect();
        let params: Vec<(&str, String)> = params
            .iter()
            .map(|(name, value)| (name.as_str(), value.clone()))
            .collect();
        i18n::message(l, of["key"].as_str()?, &params)
    };
    let fields: Vec<String> = problem["fields"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let name = f["field"].as_str()?;
            let shown = table.field(name).map_or(name, |field| field.name.as_str());
            Some(format!("{shown}: {}", text(f)?))
        })
        .collect();
    if fields.is_empty() {
        text(problem).unwrap_or_else(|| i18n::t(l, "import.run_row_refused"))
    } else {
        fields.join(" ")
    }
}

/// The handler of [`IMPORT_JOB`].
pub fn job(
    files: Arc<no50kyear_files::Files>,
    catalog: Arc<no50kyear_catalog::CatalogCache>,
) -> impl Fn(
    no50kyear_jobs::Job,
    no50kyear_jobs::Context,
) -> std::pin::Pin<Box<dyn Future<Output = no50kyear_jobs::Outcome> + Send>>
+ Send
+ Sync
+ 'static {
    move |job, ctx| {
        let (files, catalog) = (files.clone(), catalog.clone());
        // Automations run for the rows; one that is refused or fails is
        // logged on the app pool.
        Box::pin(async move {
            let pool = ctx.db.app.clone();
            no50kyear_records::hooks::logging(pool, run_job(&files, &catalog, job, ctx)).await
        })
    }
}

/// An error of a service as the failure of a job: an outage is worth
/// another attempt, everything else would fail the same way again.
fn failure(error: Error) -> no50kyear_jobs::Failure {
    if error.kind == ErrorKind::Internal {
        no50kyear_jobs::Failure::retry(error.code)
    } else {
        no50kyear_jobs::Failure::permanent(error.code)
    }
}

/// Imports the file of a job: first its rows are put into
/// `meta.import_row` (once), then they are written piece by piece, each
/// piece in a transaction of its own as the user of the job. A row is
/// marked with what became of it in the transaction that wrote it, so an
/// attempt that ends early — the time limit, a stopped worker — loses
/// nothing and repeats nothing: the next one goes on with the rows that
/// are still new.
async fn run_job(
    files: &no50kyear_files::Files,
    catalog: &no50kyear_catalog::CatalogCache,
    job: no50kyear_jobs::Job,
    ctx: no50kyear_jobs::Context,
) -> no50kyear_jobs::Outcome {
    use no50kyear_jobs::Failure;
    let payload = &job.payload;
    let (Some(workspace), Some(table), Some(document)) = (
        job.workspace_id,
        payload["table"].as_str(),
        payload["document"].as_i64(),
    ) else {
        return Err(Failure::permanent(
            "an import job needs a workspace, a table and a document",
        ));
    };
    let plan = Plan {
        mapping: payload["mapping"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| m.as_str().map(String::from))
            .collect(),
        mode: Mode::parse(payload["mode"].as_str().unwrap_or("")).unwrap_or(Mode::Append),
        key: payload["key"].as_str().map(String::from),
        style: Locale::from_code(payload["style"].as_str().unwrap_or("")).unwrap_or(Locale::En),
        automations: payload["automations"].as_bool().unwrap_or(true),
    };
    let zone: chrono_tz::Tz = payload["zone"]
        .as_str()
        .and_then(|z| z.parse().ok())
        .unwrap_or(chrono_tz::Tz::UTC);

    // The rows of the file, once.
    let mut tx = ctx.begin().await?;
    let staged: i64 = sqlx::query_scalar("SELECT count(*) FROM meta.import_row WHERE job_id = $1")
        .bind(job.id)
        .fetch_one(&mut *tx)
        .await
        .map_err(Failure::retry)?;
    if staged == 0 {
        let found = match files.find(&mut tx, workspace, document).await {
            Ok(Found::Granted(found)) => found,
            Ok(Found::IfHeld(_)) => return Err(Failure::permanent("file.not_found")),
            Err(e) => return Err(failure(e)),
        };
        let mut content = files.read(&found).await.map_err(failure)?;
        let mut bytes = Vec::with_capacity(found.size_bytes.clamp(0, 1 << 26) as usize);
        while let Some(chunk) = content.next().await {
            bytes.extend_from_slice(&chunk.map_err(Failure::retry)?);
        }
        let parsed = read(bytes, found.file_name.clone())
            .await
            .map_err(failure)?;
        let all = std::iter::once((1, "header", &parsed.header)).chain(
            parsed
                .rows
                .iter()
                .enumerate()
                .map(|(at, row)| (at as i32 + 2, "new", row)),
        );
        let all: Vec<(i32, &str, &Vec<String>)> = all.collect();
        for piece in all.chunks(5_000) {
            let numbers: Vec<i32> = piece.iter().map(|(n, _, _)| *n).collect();
            let states: Vec<&str> = piece.iter().map(|(_, s, _)| *s).collect();
            let cells: Vec<Value> = piece.iter().map(|(_, _, c)| json!(c)).collect();
            sqlx::query(
                "INSERT INTO meta.import_row (job_id, row_no, state, cells) \
                 SELECT $1, x.n, x.s, ARRAY(SELECT jsonb_array_elements_text(x.c)) \
                 FROM unnest($2::integer[], $3::text[], $4::jsonb[]) AS x(n, s, c)",
            )
            .bind(job.id)
            .bind(&numbers)
            .bind(&states)
            .bind(&cells)
            .execute(&mut *tx)
            .await
            .map_err(Failure::retry)?;
        }
    }
    let header: Vec<String> =
        sqlx::query_scalar("SELECT cells FROM meta.import_row WHERE job_id = $1 AND row_no = 1")
            .bind(job.id)
            .fetch_one(&mut *tx)
            .await
            .map_err(Failure::retry)?;
    tx.commit().await.map_err(Failure::retry)?;

    loop {
        let mut tx = ctx.begin().await?;
        let rows: Vec<(i32, Vec<String>)> = sqlx::query_as(
            "SELECT row_no, cells FROM meta.import_row WHERE job_id = $1 AND state = 'new' \
             ORDER BY row_no LIMIT $2",
        )
        .bind(job.id)
        .bind(PIECE)
        .fetch_all(&mut *tx)
        .await
        .map_err(Failure::retry)?;
        if rows.is_empty() {
            return Ok(());
        }
        let (numbers, rows): (Vec<i32>, Vec<Vec<String>>) = rows.into_iter().unzip();
        let catalog = catalog.get(&mut tx, workspace).await.map_err(failure)?;
        let records = Records::open(&mut tx, &catalog, table)
            .await
            .map_err(failure)?;
        let piece = Parsed {
            header: header.clone(),
            rows,
        };
        let done = records
            .import_each(&mut tx, &piece, &plan, zone)
            .await
            .map_err(failure)?;
        let states: Vec<&str> = done
            .iter()
            .map(|d| match d {
                Done::Created => "created",
                Done::Changed => "changed",
                Done::Unchanged => "unchanged",
                Done::Rejected(_) => "rejected",
            })
            .collect();
        let problems: Vec<Option<Value>> = done
            .iter()
            .map(|d| match d {
                Done::Rejected(error) => Some(problem_kept(error)),
                _ => None,
            })
            .collect();
        sqlx::query(
            "UPDATE meta.import_row r SET state = x.s, problem = x.p \
             FROM unnest($2::integer[], $3::text[], $4::jsonb[]) AS x(n, s, p) \
             WHERE r.job_id = $1 AND r.row_no = x.n",
        )
        .bind(job.id)
        .bind(&numbers)
        .bind(&states)
        .bind(&problems)
        .execute(&mut *tx)
        .await
        .map_err(Failure::retry)?;
        tx.commit().await.map_err(Failure::retry)?;
    }
}

/// The page of an import that a job does: how far it is, what it did, and
/// the rows it refused. For whoever started it. While the job is not
/// through, the page asks again every two seconds.
pub async fn run(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, job)): Path<(String, String, String, String)>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let place = match place(&inside, &app, &table, false) {
        Ok(place) => place,
        Err(answer) => return *answer,
    };
    let l = inside.visitor.locale;
    let read = async {
        let missing = || Error::new(ErrorKind::NotFound, "page.not_found");
        let id: i64 = job.parse().map_err(|_| missing())?;
        let found = sqlx::query(
            "SELECT state, last_error FROM meta.job WHERE id = $1 AND workspace_id = $2 AND kind = $3 \
             AND created_by = meta.ctx_user() AND payload ->> 'table' = $4",
        )
        .bind(id)
        .bind(inside.ws())
        .bind(IMPORT_JOB)
        .bind(&table)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Error::internal)?
        .ok_or_else(missing)?;
        let counts: Vec<(String, i64)> = sqlx::query_as(
            "SELECT state, count(*) FROM meta.import_row WHERE job_id = $1 AND state <> 'header' GROUP BY state",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await
        .map_err(Error::internal)?;
        let rejected: Vec<(i32, Option<Value>)> = sqlx::query_as(
            "SELECT row_no, problem FROM meta.import_row WHERE job_id = $1 AND state = 'rejected' \
             ORDER BY row_no LIMIT $2",
        )
        .bind(id)
        .bind(RUN_LISTED)
        .fetch_all(&mut *tx)
        .await
        .map_err(Error::internal)?;
        Ok::<_, Error>((
            found.get::<String, _>("state"),
            found.get::<Option<String>, _>("last_error"),
            counts,
            rejected,
        ))
    }
    .await;
    let (job_state, last_error, counts, rejected) = match read {
        Ok(read) => read,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let count = |state: &str| {
        counts
            .iter()
            .find(|(s, _)| s == state)
            .map_or(0, |(_, n)| *n)
    };
    let shown = |n: i64| no50kyear_core::format::integer(l, n);
    let total: i64 = counts.iter().map(|(_, n)| *n).sum();
    let base = place.base();
    let address = format!("{base}/import/run/{job}");
    let going = matches!(job_state.as_str(), "queued" | "running");
    let failed = matches!(job_state.as_str(), "failed" | "dead");
    let title = i18n::t_with(l, "import.title", &[("table", place.table.name.clone())]);
    let content = html! {
        h1 { (title) }
        section.nx-import-report #nx-import-run data-state=(job_state)
          hx-get=[going.then_some(&address)] hx-trigger=[going.then_some("every 2s")]
          hx-target=[going.then_some("#nx-content")] {
            h2 {
                @if going { (i18n::t(l, "import.run_going")) }
                @else if failed { (i18n::t(l, "import.run_failed")) }
                @else { (i18n::t(l, "import.done")) }
            }
            @if failed {
                // The code of what stopped it, in words if there are words for it.
                @if let Some(text) = last_error.as_deref().and_then(|code| i18n::message(l, &format!("error.{code}"), &[])) {
                    p.nx-message-error role="alert" { (text) }
                }
            }
            p data-count="progress" {
                (i18n::t_with(l, "import.run_progress", &[
                    ("done", shown(total - count("new"))),
                    ("total", shown(total)),
                ]))
            }
            ul {
                li data-count="created" { (i18n::t_with(l, "import.created", &[("n", shown(count("created")))])) }
                li data-count="changed" { (i18n::t_with(l, "import.changed", &[("n", shown(count("changed")))])) }
                li data-count="unchanged" { (i18n::t_with(l, "import.unchanged", &[("n", shown(count("unchanged")))])) }
                li data-count="rejected" { (i18n::t_with(l, "import.rejected", &[("n", shown(count("rejected")))])) }
            }
            @if !rejected.is_empty() {
                ol.nx-import-rejected {
                    @for (row, problem) in &rejected {
                        li data-row=(row) {
                            (i18n::t_with(l, "import.row", &[("row", shown(i64::from(*row)))])) " "
                            (problem_text(problem.as_ref().unwrap_or(&Value::Null), l, place.table))
                        }
                    }
                }
                @if count("rejected") > rejected.len() as i64 {
                    p.nx-note { (i18n::t_with(l, "import.more_rejected", &[("n", shown(count("rejected") - rejected.len() as i64))])) }
                }
            }
        }
        p { a href={ (base) "/v/all" } { (i18n::t(l, "import.back")) } }
    };
    inside.page(&title, Some(&app), content, None)
}
