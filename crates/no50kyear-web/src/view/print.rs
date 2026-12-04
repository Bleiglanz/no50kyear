// SPDX-License-Identifier: MIT OR Apache-2.0

//! Printing (plan 3.7): a record through a print layout as PDF
//! (`…/t/{table}/r/{record}/print/{print}`), the same PDF kept in a file
//! field of the record (POST there), and every record a view shows as one
//! PDF, made by a job (`records.print`, `…/v/{view}/print/{print}`).
//!
//! What is printed is read as the visitor by `no50kyear-records` (fields,
//! lists, their order and conditions), the pictures through
//! `Files::find` as for a download; `no50kyear-pdf` makes the document in
//! a blocking thread. The layout itself is the record service's choice of
//! those the visitor may print with.

use super::{Grid, ViewQuery, bad_request};
use crate::error::respond;
use crate::page::{self, go};
use crate::session::{AppState, SessionTx};
use crate::table::place;
use crate::workspace::Inside;
use axum::extract::{Path, Query, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono_tz::Tz;
use futures_util::StreamExt;
use maud::html;
use no50kyear_core::catalog::{FieldType, WorkspaceCatalog};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n::{self, Locale};
use no50kyear_core::print::PrintDef;
use no50kyear_core::value::Value;
use no50kyear_files::{Files, Found};
use no50kyear_pdf::Printed;
use no50kyear_records::prints::Picture;
use no50kyear_records::{PageRequest, Records};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use sqlx::{PgConnection, Row};
use std::sync::Arc;

/// The kind of the job that prints every record of a view.
pub const PRINT_JOB: &str = "records.print";
/// Most records one job prints into one document.
pub const PRINT_JOB_MAX: usize = 2_000;
/// The largest picture or attached PDF that is read into a document.
const READ_MAX: i64 = 20 * 1024 * 1024;

/// "Page {page} of {pages}" in a language, its two numbers left open.
fn page_template(l: Locale) -> String {
    i18n::t_with(
        l,
        "print.page",
        &[("page", "{page}".into()), ("pages", "{pages}".into())],
    )
}

/// The content of a document the caller may have, if it is not too large.
async fn content(
    files: &Files,
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    workspace: i64,
    id: i64,
) -> Result<Option<(String, Vec<u8>)>, Error> {
    let document = match files.find(conn, workspace, id).await {
        Ok(Found::Granted(document)) => document,
        Ok(Found::IfHeld(pending)) => {
            let held = no50kyear_records::files::held(conn, catalog, pending.id()).await?;
            match pending.grant(held) {
                Ok(document) => document,
                Err(_) => return Ok(None),
            }
        }
        Err(e) if e.kind == ErrorKind::NotFound || e.kind == ErrorKind::Forbidden => {
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    if document.size_bytes > READ_MAX {
        return Ok(None);
    }
    let mut stream = files.read(&document).await?;
    let mut bytes = Vec::with_capacity(document.size_bytes.clamp(0, 1 << 26) as usize);
    while let Some(chunk) = stream.next().await {
        bytes.extend_from_slice(&chunk.map_err(Error::internal)?);
    }
    Ok(Some((document.content_type, bytes)))
}

/// A record through a layout, as a PDF: read as the caller, pictures
/// fetched as for a download, the PDFs the record holds appended if asked.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn printed(
    files: &Files,
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    records: &Records<'_>,
    def: &PrintDef,
    id: i64,
    locale: Locale,
    zone: Tz,
    attach: bool,
) -> Result<(Printed, String), Error> {
    let today = chrono::Utc::now().with_timezone(&zone).date_naive();
    let workspace = catalog.workspace.id;
    let (mut data, pictures) = records
        .print_data(conn, def, id, locale, zone, today, &page_template(locale))
        .await?;
    for Picture { field, document } in pictures {
        if let Some((_, bytes)) = content(files, conn, catalog, workspace, document).await? {
            data.images.insert(field, bytes);
        }
    }
    // The PDFs in the record's file fields the caller reads, in field order.
    let mut attached = Vec::new();
    if attach {
        let record = records.get(conn, id).await?;
        for field in records
            .readable()
            .into_iter()
            .filter(|f| f.ty.holds_documents())
        {
            let ids: Vec<i64> = match record.value(field.id) {
                Value::File(id) => vec![*id],
                Value::Files(ids) => ids.clone(),
                _ => Vec::new(),
            };
            for doc in ids {
                if let Some((kind, bytes)) = content(files, conn, catalog, workspace, doc).await?
                    && kind == "application/pdf"
                {
                    attached.push(bytes);
                }
            }
        }
    }
    let title = data.title.clone();
    let def = def.clone();
    let made = tokio::task::spawn_blocking(move || {
        let mut printed = no50kyear_pdf::render(&def, &data)?;
        if !attached.is_empty() {
            let mut parts = vec![printed.pdf];
            // An attachment that is no readable PDF is left out, not fatal.
            parts.extend(
                attached
                    .into_iter()
                    .filter(|a| no50kyear_pdf::pages(a).is_some()),
            );
            printed.pdf = no50kyear_pdf::join(&parts)?;
            printed.pages = no50kyear_pdf::pages(&printed.pdf).unwrap_or(printed.pages);
        }
        Ok::<_, Error>(printed)
    })
    .await
    .map_err(Error::internal)??;
    Ok((made, title))
}

/// A file name of a document: the layout and the record, without signs
/// that file systems refuse.
fn file_name(layout: &str, title: &str) -> String {
    let clean: String = format!("{layout} {title}")
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(150)
        .collect();
    format!("{}.pdf", clean.trim())
}

/// The answer that is a PDF made here: shown in the browser. Unlike an
/// uploaded file it has no sandbox policy — browsers refuse to show a PDF
/// under one — and needs none: Typst writes no scripts or forms, and every
/// text in it was printed as text.
pub(crate) fn pdf_answer(pdf: Vec<u8>, name: &str) -> Response {
    let mut headers = HeaderMap::new();
    let mut set = |key, value: &str| {
        if let Ok(value) = HeaderValue::from_str(value) {
            headers.insert(key, value);
        }
    };
    set(CONTENT_TYPE, "application/pdf");
    set(CACHE_CONTROL, "private, no-store");
    set(X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(
        CONTENT_DISPOSITION,
        &format!(
            "inline; filename*=UTF-8''{}",
            page::encode(name).replace('/', "%2F")
        ),
    );
    (StatusCode::OK, headers, pdf).into_response()
}

type PrintPath = Path<(String, String, String, String, String)>;

#[derive(Deserialize, Default)]
pub struct Printing {
    /// Set: the PDFs the record holds come after the document.
    #[serde(default)]
    attach: String,
}

fn record_id(text: &str) -> Result<i64, Error> {
    text.parse()
        .map_err(|_| Error::new(ErrorKind::NotFound, "record.not_found"))
}

/// The PDF of a record through a layout (GET `…/r/{record}/print/{print}`).
pub async fn record_pdf(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, record, print)): PrintPath,
    Query(printing): Query<Printing>,
) -> Response {
    grid!(state, session, ws, app, table, "all" => inside, tx, grid);
    let made = async {
        let id = record_id(&record)?;
        let layout = grid.records.usable_print(&print)?;
        let def = layout.definition().ok_or_else(bad_request)?;
        let (printed, title) = printed(
            &state.files,
            &mut tx,
            &inside.catalog,
            &grid.records,
            &def,
            id,
            inside.visitor.locale,
            super::zone(&inside),
            !printing.attach.is_empty(),
        )
        .await?;
        Ok::<_, Error>((printed, file_name(&layout.name, &title)))
    }
    .await;
    drop(tx);
    match made {
        Ok((printed, name)) => pdf_answer(printed.pdf, &name),
        Err(e) => respond(&e, &inside.visitor),
    }
}

#[derive(Deserialize, Default)]
pub struct Keep {
    /// Internal name of the file field the PDF goes into.
    #[serde(default)]
    field: String,
    #[serde(default)]
    attach: String,
}

/// Prints a record and keeps the PDF in one of its file fields (POST
/// `…/r/{record}/print/{print}`): a field for one file gets it instead of
/// what it held, a field for several gets it added at the end. A change of
/// the record like any other: the visitor must be allowed to make it.
pub async fn keep_pdf(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, record, print)): PrintPath,
    axum::Form(keep): axum::Form<Keep>,
) -> Response {
    grid!(state, session, ws, app, table, "all" => inside, tx, grid);
    let done = async {
        let id = record_id(&record)?;
        let layout = grid.records.usable_print(&print)?;
        let def = layout.definition().ok_or_else(bad_request)?;
        let field = grid
            .records
            .readable()
            .into_iter()
            .find(|f| {
                f.internal_name == keep.field && matches!(f.ty, FieldType::File | FieldType::Files)
            })
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "field.not_found"))?;
        let (printed, title) = printed(
            &state.files,
            &mut tx,
            &inside.catalog,
            &grid.records,
            &def,
            id,
            inside.visitor.locale,
            super::zone(&inside),
            !keep.attach.is_empty(),
        )
        .await?;
        let name = file_name(&layout.name, &title);
        let body = futures_util::stream::iter([Ok::<_, std::io::Error>(axum::body::Bytes::from(
            printed.pdf,
        ))]);
        let document = state
            .files
            .upload(&mut tx, inside.ws(), &name, body)
            .await?;
        let current = grid.records.get(&mut tx, id).await?;
        let value = match (field.ty, current.value(field.id)) {
            (FieldType::Files, Value::Files(ids)) => {
                Value::Files(ids.iter().copied().chain([document.id]).collect())
            }
            (FieldType::Files, _) => Value::Files(vec![document.id]),
            _ => Value::File(document.id),
        };
        grid.records
            .update(
                &mut tx,
                id,
                current.rev,
                &[(field.internal_name.clone(), value)],
            )
            .await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(())
    }
    .await;
    match done {
        Ok(()) => go(&inside.visitor, &format!("{}/r/{record}", grid.address())),
        Err(e) => respond(&e, &inside.visitor),
    }
}

// ---------------------------------------------------------------- a whole view

/// Starts the job that prints every record a view shows (POST
/// `…/v/{view}/print/{print}`): order, filter and search of the view as
/// it is shown travel in the job.
pub async fn start(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view, print)): PrintPath,
    Query(query): Query<ViewQuery>,
    axum::Form(printing): axum::Form<Printing>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    let started = async {
        grid.records.usable_print(&print)?;
        let request = query.request(&grid.def)?;
        let job = no50kyear_jobs::NewJob::new(
            Some(inside.ws()),
            PRINT_JOB,
            json!({
                "table": table,
                "view": view,
                "print": print,
                "attach": !printing.attach.is_empty(),
                "locale": grid.l().code(),
                "zone": inside.principal.time_zone,
                "q": query.q.as_deref().unwrap_or(""),
                "sort": request.sort,
                "descending": request.descending,
                "then": request.then,
                "filter": request.filter,
            }),
        );
        let id = no50kyear_jobs::enqueue(&mut tx, &job)
            .await
            .map_err(Error::internal)?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(id)
    }
    .await;
    match started {
        Ok(id) => go(
            &inside.visitor,
            &format!("{}/print/run/{id}", grid.address()),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// The handler of [`PRINT_JOB`].
pub fn job(
    files: Arc<Files>,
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
        Box::pin(async move { run_job(&files, &catalog, job, ctx).await })
    }
}

/// The handler of [`no50kyear_records::hooks::AFTER_COMMIT_JOB`] (plan
/// 6.5b): what an automation's action does once its write is saved — a
/// PDF of the record kept in one of its file fields, or mails with the PDF
/// put in the queue — as the user of the job, in one transaction, which
/// keeps its result: a job that has one is done.
pub fn automation_job(
    files: Arc<Files>,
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
        Box::pin(async move {
            let pool = ctx.db.app.clone();
            no50kyear_records::hooks::logging(pool, after_commit(&files, &catalog, job, ctx)).await
        })
    }
}

/// The largest PDF a mail carries.
const MAILED_PDF_MAX: usize = 10 * 1024 * 1024;

async fn after_commit(
    files: &Files,
    catalog: &no50kyear_catalog::CatalogCache,
    job: no50kyear_jobs::Job,
    ctx: no50kyear_jobs::Context,
) -> no50kyear_jobs::Outcome {
    use no50kyear_core::automation::Action;
    use no50kyear_jobs::Failure;
    let Some(workspace) = job.workspace_id else {
        return Err(Failure::permanent("an automation belongs to a workspace"));
    };
    let p = &job.payload;
    let (Some(table), Some(record), Some(automation), Some(name)) = (
        p["table"].as_str(),
        p["record"].as_i64(),
        p["automation"].as_i64(),
        p["name"].as_str(),
    ) else {
        return Err(Failure::permanent(
            "the payload is not one of an automation",
        ));
    };
    let action: Action = serde_json::from_value(p["action"].clone()).map_err(Failure::permanent)?;
    let (print, keep_in) = match &action {
        Action::AttachPdf { print, field } => (print.clone(), Some(field.clone())),
        Action::SendMail {
            attach: Some(print),
            ..
        } => (print.clone(), None),
        _ => {
            return Err(Failure::permanent(
                "not an action that runs after its write",
            ));
        }
    };
    let mut tx = ctx.begin().await?;
    let done: Option<Json> = sqlx::query_scalar("SELECT result FROM meta.job WHERE id = $1")
        .bind(job.id)
        .fetch_one(&mut *tx)
        .await
        .map_err(Failure::retry)?;
    if done.is_some() {
        return Ok(());
    }
    // The workspace's own language: the PDF goes to whoever the action names.
    let (main, zone): (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT (SELECT settings ->> 'main_locale' FROM meta.workspace WHERE id = $1), meta.ctx_time_zone()",
    )
    .bind(workspace)
    .fetch_one(&mut *tx)
    .await
    .map_err(Failure::retry)?;
    let locale = main
        .as_deref()
        .and_then(Locale::from_code)
        .unwrap_or(Locale::En);
    let zone: Tz = zone.and_then(|z| z.parse().ok()).unwrap_or(Tz::UTC);
    let catalog = catalog
        .get_in(&mut tx, workspace, locale.into())
        .await
        .map_err(failure)?
        .shown;
    let records = Records::open(&mut tx, &catalog, table)
        .await
        .map_err(failure)?;
    // Deleted meanwhile, or no longer readable: nothing to print.
    let current = match records.get(&mut tx, record).await {
        Ok(current) => current,
        Err(e) if e.kind == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(failure(e)),
    };
    let layout = records.usable_print(&print).map_err(failure)?;
    let def = layout
        .definition()
        .ok_or_else(|| Failure::permanent("print.not_found"))?;
    let (printed, title) = printed(
        files, &mut tx, &catalog, &records, &def, record, locale, zone, false,
    )
    .await
    .map_err(failure)?;
    let file = file_name(&layout.name, &title);
    match (&action, keep_in) {
        (_, Some(field)) => {
            let target = records
                .readable()
                .into_iter()
                .find(|f| f.internal_name == field)
                .ok_or_else(|| Failure::permanent("field.not_found"))?;
            let body = futures_util::stream::iter([Ok::<_, std::io::Error>(
                axum::body::Bytes::from(printed.pdf),
            )]);
            let document = files
                .upload(&mut tx, workspace, &file, body)
                .await
                .map_err(failure)?;
            let value = match (target.ty, current.value(target.id)) {
                (FieldType::Files, Value::Files(ids)) => {
                    Value::Files(ids.iter().copied().chain([document.id]).collect())
                }
                (FieldType::Files, _) => Value::Files(vec![document.id]),
                _ => Value::File(document.id),
            };
            records
                .update_for_automation(
                    &mut tx,
                    record,
                    current.rev,
                    &[(target.internal_name.clone(), value)],
                    (automation, name),
                )
                .await
                .map_err(|e| match e.kind {
                    // Changed meanwhile: another attempt reads it again.
                    ErrorKind::Conflict => Failure::retry(e.code),
                    _ => failure(e),
                })?;
        }
        (Action::SendMail { to, mail, .. }, None) => {
            if printed.pdf.len() > MAILED_PDF_MAX {
                return Err(Failure::permanent(
                    "the PDF is too large to be mailed (10 MB)",
                ));
            }
            for mut outgoing in records
                .automation_mails(&mut tx, to, mail, record)
                .await
                .map_err(failure)?
            {
                outgoing.attachments = vec![no50kyear_auth::Attachment {
                    name: file.clone(),
                    content_type: "application/pdf".into(),
                    bytes: printed.pdf.clone(),
                }];
                no50kyear_jobs::mail::enqueue(&mut tx, workspace, &outgoing)
                    .await
                    .map_err(Failure::retry)?;
            }
        }
        _ => {}
    }
    sqlx::query("UPDATE meta.job SET result = $2 WHERE id = $1")
        .bind(job.id)
        .bind(json!({ "record": record }))
        .execute(&mut *tx)
        .await
        .map_err(Failure::retry)?;
    tx.commit().await.map_err(Failure::retry)
}

fn failure(error: Error) -> no50kyear_jobs::Failure {
    if error.kind == ErrorKind::Internal {
        no50kyear_jobs::Failure::retry(error.code)
    } else {
        no50kyear_jobs::Failure::permanent(error.code)
    }
}

/// Prints the records as the user of the job, one document each, joins
/// them, keeps the file as a document of that user and names it in the
/// job's result — in one transaction. A job that has its result is done.
async fn run_job(
    files: &Files,
    catalog: &no50kyear_catalog::CatalogCache,
    job: no50kyear_jobs::Job,
    ctx: no50kyear_jobs::Context,
) -> no50kyear_jobs::Outcome {
    use no50kyear_jobs::Failure;
    let payload = &job.payload;
    let (Some(workspace), Some(table), Some(print)) = (
        job.workspace_id,
        payload["table"].as_str(),
        payload["print"].as_str(),
    ) else {
        return Err(Failure::permanent(
            "a print job needs a workspace, a table and a layout",
        ));
    };
    let locale = Locale::from_code(payload["locale"].as_str().unwrap_or("")).unwrap_or(Locale::En);
    let zone: Tz = payload["zone"]
        .as_str()
        .and_then(|z| z.parse().ok())
        .unwrap_or(Tz::UTC);
    let mut request = PageRequest {
        sort: payload["sort"].as_str().map(String::from),
        descending: payload["descending"].as_bool().unwrap_or(false),
        then: payload["then"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|key| Some((key[0].as_str()?.to_string(), key[1].as_bool()?)))
            .collect(),
        filter: Some(payload["filter"].clone()).filter(|f| !f.is_null()),
        after: None,
        limit: 500,
    };

    let mut tx = ctx.begin().await?;
    let done: Option<Json> = sqlx::query_scalar("SELECT result FROM meta.job WHERE id = $1")
        .bind(job.id)
        .fetch_one(&mut *tx)
        .await
        .map_err(Failure::retry)?;
    if done.is_some() {
        return Ok(());
    }
    let catalog = catalog
        .get_in(&mut tx, workspace, locale.into())
        .await
        .map_err(failure)?
        .shown;
    let mut records = Records::open(&mut tx, &catalog, table)
        .await
        .map_err(failure)?;
    records.search(payload["q"].as_str().unwrap_or(""));
    let layout = records.usable_print(print).map_err(failure)?;
    let def = layout
        .definition()
        .ok_or_else(|| Failure::permanent("print.not_found"))?;
    let attach = payload["attach"].as_bool().unwrap_or(false);
    let mut ids = Vec::new();
    loop {
        let page = records.page(&mut tx, &request).await.map_err(failure)?;
        ids.extend(page.records.iter().map(|r| r.id));
        if ids.len() > PRINT_JOB_MAX {
            return Err(failure(
                Error::new(ErrorKind::TooLarge, "print.too_many_records")
                    .param("max", PRINT_JOB_MAX),
            ));
        }
        match page.next {
            Some(next) => request.after = Some(next),
            None => break,
        }
    }
    let mut parts = Vec::with_capacity(ids.len());
    for id in &ids {
        let (printed, _) = printed(
            files, &mut tx, &catalog, &records, &def, *id, locale, zone, attach,
        )
        .await
        .map_err(failure)?;
        parts.push(printed.pdf);
    }
    let pdf = if parts.is_empty() {
        None
    } else {
        Some(
            tokio::task::spawn_blocking(move || no50kyear_pdf::join(&parts))
                .await
                .map_err(Failure::retry)?
                .map_err(failure)?,
        )
    };
    let mut result = json!({ "records": ids.len() });
    if let Some(pdf) = pdf {
        let name = file_name(&layout.name, &records.table().name);
        let body =
            futures_util::stream::iter([Ok::<_, std::io::Error>(axum::body::Bytes::from(pdf))]);
        let document = files
            .upload(&mut tx, workspace, &name, body)
            .await
            .map_err(failure)?;
        result["document"] = json!(document.id);
        result["name"] = json!(name);
    }
    sqlx::query("UPDATE meta.job SET result = $2 WHERE id = $1")
        .bind(job.id)
        .bind(result)
        .execute(&mut *tx)
        .await
        .map_err(Failure::retry)?;
    tx.commit().await.map_err(Failure::retry)
}

/// The page of a print job: waiting, then the file. For whoever started it.
pub async fn run(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view, job)): PrintPath,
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
            "SELECT state, last_error, result FROM meta.job WHERE id = $1 AND workspace_id = $2 AND kind = $3 \
             AND created_by = meta.ctx_user() AND payload ->> 'table' = $4 AND payload ->> 'view' = $5",
        )
        .bind(id)
        .bind(inside.ws())
        .bind(PRINT_JOB)
        .bind(&table)
        .bind(&view)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Error::internal)?
        .ok_or_else(missing)?;
        Ok::<_, Error>((
            found.get::<String, _>("state"),
            found.get::<Option<String>, _>("last_error"),
            found.get::<Option<Json>, _>("result"),
        ))
    }
    .await;
    let (job_state, last_error, result) = match read {
        Ok(read) => read,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let base = format!("{}/v/{view}", place.base());
    let address = format!("{base}/print/run/{job}");
    let going = matches!(job_state.as_str(), "queued" | "running");
    let failed = matches!(job_state.as_str(), "failed" | "dead");
    let title = i18n::t_with(l, "print.run_title", &[("table", place.table.name.clone())]);
    let shown = |n: i64| no50kyear_core::format::integer(l, n);
    let content = html! {
        h1 { (title) }
        section #nx-print-run data-state=(job_state)
          hx-get=[going.then_some(&address)] hx-trigger=[going.then_some("every 2s")]
          hx-target=[going.then_some("#nx-content")] {
            @if going {
                p { (i18n::t(l, "print.run_going")) }
            } @else if failed {
                p.nx-message-error role="alert" {
                    (i18n::t(l, "print.run_failed"))
                    @if let Some(text) = last_error.as_deref().and_then(|code| {
                        i18n::message(l, &format!("error.{code}"), &[("max", shown(PRINT_JOB_MAX as i64))])
                    }) { " " (text) }
                }
            } @else if let Some(result) = &result {
                p { (i18n::t_with(l, "print.run_done", &[("n", shown(result["records"].as_i64().unwrap_or(0)))])) }
                @if let (Some(document), Some(name)) = (result["document"].as_i64(), result["name"].as_str()) {
                    p { a.nx-print-file href=(crate::files::address(inside.ws(), document, name)) { (name) } }
                    p.nx-note { (i18n::t(l, "export.kept")) }
                }
            }
        }
        p { a href=(base) { (i18n::t(l, "import.back")) } }
    };
    inside.page(&title, Some(&app), content, None)
}

/// The links of a record to its documents, and the form that keeps one in
/// a file field: part of the record form.
pub(super) fn links(grid: &Grid, record: i64) -> maud::Markup {
    let l = grid.l();
    let prints = grid.records.prints();
    if prints.is_empty() {
        return html! {};
    }
    let base = format!("{}/r/{record}/print", grid.place.base());
    let fields: Vec<_> = grid
        .records
        .readable()
        .into_iter()
        // A PDF is kept in a file field; a signature is a picture drawn in the form.
        .filter(|f| matches!(f.ty, FieldType::File | FieldType::Files) && grid.records.may_write(f))
        .collect();
    let editable = grid.records.may(no50kyear_core::catalog::Action::Edit);
    html! {
        section.nx-prints {
            h3 { (i18n::t(l, "print.documents")) }
            ul {
                @for p in &prints {
                    li {
                        a.nx-print-link href={ (base) "/" (p.internal_name) } target="_blank" rel="noopener" { (p.name) }
                        @if editable && !fields.is_empty() {
                            " "
                            form.nx-inline hx-post={ (base) "/" (p.internal_name) } {
                                select name="field" aria-label=(i18n::t(l, "print.keep_in")) {
                                    @for f in &fields { option value=(f.internal_name) { (f.name) } }
                                }
                                button type="submit" { (i18n::t(l, "print.keep")) }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The documents the visitor may make of every record of a view, as forms
/// that start the job: part of the head of a view.
pub(super) fn view_forms(grid: &Grid, state: &str) -> maud::Markup {
    let l = grid.l();
    let prints = grid.records.prints();
    if prints.is_empty() {
        return html! {};
    }
    html! {
        details.nx-print-all {
            summary { (i18n::t(l, "print.all")) }
            @for p in &prints {
                form.nx-inline method="post" action={ (grid.address()) "/print/" (p.internal_name) (state) } {
                    (page::form_start(&grid.inside().principal.csrf(), &page::Problems::none()))
                    label.nx-check {
                        input type="checkbox" name="attach" value="1";
                        span { (i18n::t(l, "print.attach")) }
                    }
                    button type="submit" { (p.name) }
                }
            }
        }
    }
}
