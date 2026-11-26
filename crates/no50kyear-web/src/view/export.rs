// SPDX-License-Identifier: MIT OR Apache-2.0

//! The export of a view that has more records than one request writes
//! into a file: a job (`records.export`) reads them as the visitor,
//! writes the file into the store as a document of the visitor — kept
//! like every uploaded file nothing holds, for a day — and says so in its
//! result. The page of the run (`…/v/{view}/export/run/{job}`) waits for
//! it and then offers the file.
//!
//! What is exported is decided when the job is started, by the page that
//! shows the view: order, filter, search and columns travel in the job.
//! Who may read what is decided when the job runs, by `no50kyear-records`.

use super::{Exported, Grid, ViewPath, ViewQuery, bad_request};
use crate::error::respond;
use crate::page::{Problems, form_start, go};
use crate::session::{AppState, SessionTx};
use crate::table::place;
use crate::workspace::Inside;
use axum::extract::{Path, Query, State};
use axum::response::Response;
use maud::{Markup, html};
use no50kyear_core::catalog::Field;
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n::{self, Locale};
use no50kyear_records::export::{EXPORT_DIRECT_MAX, EXPORT_JOB_MAX, Format, record_export};
use no50kyear_records::{PageRequest, Records};
use serde_json::{Value, json};
use sqlx::Row;
use std::sync::Arc;

/// The kind of the job that writes a large export.
pub const EXPORT_JOB: &str = "records.export";

/// The page that is shown instead of the file when the view has too many
/// records for a file at once: it offers to have the file made.
pub(super) fn offer(inside: &Inside, grid: &Grid, query: Option<&str>, format: Format) -> Markup {
    let l = inside.visitor.locale;
    let shown = |n: usize| no50kyear_core::format::integer(l, n as i64);
    let action = format!(
        "{}/export?{}",
        grid.address(),
        query.unwrap_or(&format!("format={}", format.extension()))
    );
    html! {
        h1 { (i18n::t_with(l, "export.title", &[("table", grid.place.table.name.clone())])) }
        form.nx-form #nx-export-start method="post" action=(action) {
            (form_start(&inside.principal.csrf(), &Problems::none()))
            p { (i18n::t_with(l, "export.large", &[
                ("direct", shown(EXPORT_DIRECT_MAX)),
                ("max", shown(EXPORT_JOB_MAX)),
            ])) }
            button type="submit" { (i18n::t_with(l, "export.make", &[("format", format.extension().to_uppercase())])) }
        }
        p { a href=(grid.address()) { (i18n::t(l, "import.back")) } }
    }
}

/// Starts the job that writes the file of a view (POST of the page above).
pub async fn start(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
    Query(query): Query<ViewQuery>,
    Query(wanted): Query<Exported>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    let started = async {
        let format = Format::parse(&wanted.format).ok_or_else(bad_request)?;
        let request = query.request(&grid.def)?;
        let job = no50kyear_jobs::NewJob::new(
            Some(inside.ws()),
            EXPORT_JOB,
            json!({
                "table": table,
                "view": view,
                "format": format.extension(),
                "locale": grid.l().code(),
                "zone": inside.principal.time_zone,
                "q": query.q.as_deref().unwrap_or(""),
                "sort": request.sort,
                "descending": request.descending,
                "then": request.then,
                "filter": request.filter,
                "columns": grid.columns.iter().map(|f| f.internal_name.as_str()).collect::<Vec<_>>(),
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
            &format!("{}/export/run/{id}", grid.address()),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// The handler of [`EXPORT_JOB`].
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
        Box::pin(async move { run_job(&files, &catalog, job, ctx).await })
    }
}

fn failure(error: Error) -> no50kyear_jobs::Failure {
    if error.kind == ErrorKind::Internal {
        no50kyear_jobs::Failure::retry(error.code)
    } else {
        no50kyear_jobs::Failure::permanent(error.code)
    }
}

/// Reads the records as the user of the job, writes the file as a
/// document of that user and names it in the result of the job — all in
/// one transaction. A job that has its result is done: run again, it
/// does nothing.
async fn run_job(
    files: &no50kyear_files::Files,
    catalog: &no50kyear_catalog::CatalogCache,
    job: no50kyear_jobs::Job,
    ctx: no50kyear_jobs::Context,
) -> no50kyear_jobs::Outcome {
    use no50kyear_jobs::Failure;
    let payload = &job.payload;
    let (Some(workspace), Some(table), Some(format)) = (
        job.workspace_id,
        payload["table"].as_str(),
        payload["format"].as_str().and_then(Format::parse),
    ) else {
        return Err(Failure::permanent(
            "an export job needs a workspace, a table and a format",
        ));
    };
    let locale = Locale::from_code(payload["locale"].as_str().unwrap_or("")).unwrap_or(Locale::En);
    let zone: chrono_tz::Tz = payload["zone"]
        .as_str()
        .and_then(|z| z.parse().ok())
        .unwrap_or(chrono_tz::Tz::UTC);
    let request = PageRequest {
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
        limit: 0,
    };

    let mut tx = ctx.begin().await?;
    let done: Option<Value> = sqlx::query_scalar("SELECT result FROM meta.job WHERE id = $1")
        .bind(job.id)
        .fetch_one(&mut *tx)
        .await
        .map_err(Failure::retry)?;
    if done.is_some() {
        return Ok(());
    }
    // Names of fields in the language of whoever asked for the file.
    let catalog = catalog
        .get_in(&mut tx, workspace, locale.into())
        .await
        .map_err(failure)?
        .shown;
    let mut records = Records::open(&mut tx, &catalog, table)
        .await
        .map_err(failure)?;
    records.search(payload["q"].as_str().unwrap_or(""));
    let fields: Vec<&Field> = payload["columns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|name| records.table().field(name.as_str()?))
        .collect();
    let sheet = records
        .sheet(&mut tx, &request, &fields, locale, zone, EXPORT_JOB_MAX)
        .await
        .map_err(failure)?;
    let bytes = sheet.write(format).map_err(failure)?;
    let name = format!(
        "{table}-{}.{}",
        payload["view"].as_str().unwrap_or("all"),
        format.extension()
    );
    let body =
        futures_util::stream::iter([Ok::<_, std::io::Error>(axum::body::Bytes::from(bytes))]);
    let document = files
        .upload(&mut tx, workspace, &name, body)
        .await
        .map_err(failure)?;
    record_export(&mut tx, workspace, table, format, sheet.rows.len())
        .await
        .map_err(failure)?;
    sqlx::query("UPDATE meta.job SET result = $2 WHERE id = $1")
        .bind(job.id)
        .bind(json!({ "document": document.id, "name": name, "records": sheet.rows.len() }))
        .execute(&mut *tx)
        .await
        .map_err(Failure::retry)?;
    tx.commit().await.map_err(Failure::retry)
}

/// The page of an export that a job writes: waiting, then the file. For
/// whoever started it.
pub async fn run(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view, job)): Path<(String, String, String, String, String)>,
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
        .bind(EXPORT_JOB)
        .bind(&table)
        .bind(&view)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Error::internal)?
        .ok_or_else(missing)?;
        Ok::<_, Error>((
            found.get::<String, _>("state"),
            found.get::<Option<String>, _>("last_error"),
            found.get::<Option<Value>, _>("result"),
        ))
    }
    .await;
    let (job_state, last_error, result) = match read {
        Ok(read) => read,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let base = format!("{}/v/{view}", place.base());
    let address = format!("{base}/export/run/{job}");
    let going = matches!(job_state.as_str(), "queued" | "running");
    let failed = matches!(job_state.as_str(), "failed" | "dead");
    let title = i18n::t_with(l, "export.title", &[("table", place.table.name.clone())]);
    let shown = |n: i64| no50kyear_core::format::integer(l, n);
    let content = html! {
        h1 { (title) }
        section #nx-export-run data-state=(job_state)
          hx-get=[going.then_some(&address)] hx-trigger=[going.then_some("every 2s")]
          hx-target=[going.then_some("#nx-content")] {
            @if going {
                p { (i18n::t(l, "export.run_going")) }
            } @else if failed {
                p.nx-message-error role="alert" {
                    (i18n::t(l, "export.run_failed"))
                    @if let Some(text) = last_error.as_deref().and_then(|code| {
                        i18n::message(l, &format!("error.{code}"), &[("max", shown(EXPORT_JOB_MAX as i64))])
                    }) { " " (text) }
                }
            } @else if let Some(result) = &result {
                @let name = result["name"].as_str().unwrap_or("export");
                p { (i18n::t_with(l, "export.run_done", &[("n", shown(result["records"].as_i64().unwrap_or(0)))])) }
                p {
                    a.nx-export-file href={ "/w/" (inside.ws()) "/files/" (result["document"].as_i64().unwrap_or(0)) "/" (name) } { (name) }
                }
                p.nx-note { (i18n::t(l, "export.kept")) }
            }
        }
        p { a href=(base) { (i18n::t(l, "import.back")) } }
    };
    inside.page(&title, Some(&app), content, None)
}
