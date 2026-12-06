// SPDX-License-Identifier: MIT OR Apache-2.0

//! Views and printing through the API (release 1.2, PROGRESS Q166 (5)):
//! the saved views of a table, the records a view shows — its filter, its
//! order and its columns, through `Records::page` as the key, so the rules
//! decide as for the list of records — and a record through a print layout
//! as a PDF, the same document a page prints.

use axum::extract::{Path, Query, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_records::PageRequest;
use serde::Deserialize;
use serde_json::json;

use crate::records::{open, record_id, shown};
use crate::{ApiError, ApiState, Caller};

type Answer = Result<Response, ApiError>;

/// Most records of one page of a view.
const LIMIT_MAX: u32 = 500;

/// `GET …/tables/{table}/views`: name, label, kind and whether it is the
/// table's default, in their order.
pub async fn list(
    mut caller: Caller,
    Path((_, app, table)): Path<(String, String, String)>,
) -> Answer {
    let catalog = caller.catalog.clone();
    let done = async {
        let records = open(&mut caller, &catalog, &app, &table).await?;
        let views: Vec<_> = catalog
            .views(records.table().id)
            .map(|v| {
                json!({
                    "name": v.internal_name,
                    "label": v.name,
                    "kind": v.kind.as_str(),
                    "default": v.is_default,
                })
            })
            .collect();
        Ok::<_, Error>(json!({ "views": views }))
    }
    .await;
    done.map(|body| axum::Json(body).into_response())
        .map_err(|e| caller.fail(e))
}

#[derive(Deserialize, Default)]
pub struct Paged {
    #[serde(default)]
    limit: Option<u32>,
    /// `next` of the page before.
    #[serde(default)]
    after: Option<String>,
}

/// `GET …/tables/{table}/views/{view}/records`: the records the view
/// shows, in its order, with its columns (those the key may read).
pub async fn records(
    mut caller: Caller,
    Path((_, app, table, view)): Path<(String, String, String, String)>,
    Query(paged): Query<Paged>,
) -> Answer {
    let catalog = caller.catalog.clone();
    let done = async {
        let records = open(&mut caller, &catalog, &app, &table).await?;
        let found = catalog.view(records.table().id, &view).ok_or_else(|| {
            Error::new(ErrorKind::NotFound, "view.not_found").param("view", &view)
        })?;
        let def = found.definition();
        let mut keys = def.sort.iter().map(|k| (k.field.clone(), k.desc));
        let first = keys.next();
        let request = PageRequest {
            descending: first.as_ref().is_some_and(|(_, d)| *d),
            sort: first.map(|(name, _)| name),
            then: keys.collect(),
            filter: def.filter.clone(),
            after: paged.after.clone().filter(|a| !a.is_empty()),
            limit: paged.limit.unwrap_or(50).clamp(1, LIMIT_MAX),
        };
        let page = records.page(&mut caller.tx, &request).await?;
        let columns: Vec<String> = def.columns.iter().map(|c| c.field.clone()).collect();
        let only = (!columns.is_empty()).then_some(columns.as_slice());
        Ok::<_, Error>(json!({
            "view": found.internal_name,
            "records": page.records.iter().map(|r| shown(&records, r, only)).collect::<Vec<_>>(),
            "next": page.next,
        }))
    }
    .await;
    done.map(|body| axum::Json(body).into_response())
        .map_err(|e| caller.fail(e))
}

#[derive(Deserialize, Default)]
pub struct Printing {
    /// True: the PDFs the record holds come after the document.
    #[serde(default)]
    attach: bool,
}

/// `GET …/records/{record}/print/{layout}`: the record through one of the
/// layouts the key may print with, as a PDF.
pub async fn print(
    State(state): State<ApiState>,
    mut caller: Caller,
    Path((_, app, table, record, layout)): Path<(String, String, String, String, String)>,
    Query(printing): Query<Printing>,
) -> Answer {
    let catalog = caller.catalog.clone();
    let (locale, zone) = (caller.locale, caller.zone());
    let made = async {
        let files = state
            .files
            .clone()
            .ok_or_else(|| Error::new(ErrorKind::Conflict, "file.no_store"))?;
        let records = open(&mut caller, &catalog, &app, &table).await?;
        let id = record_id(&record)?;
        let usable = records.usable_print(&layout)?;
        let def = usable
            .definition()
            .ok_or_else(|| Error::new(ErrorKind::BadRequest, "request.not_valid"))?;
        let (printed, _) = crate::print::printed(
            &files,
            &mut caller.tx,
            &catalog,
            &records,
            &def,
            id,
            locale,
            zone,
            printing.attach,
        )
        .await?;
        Ok::<_, Error>((printed.pdf, format!("{}-{id}.pdf", usable.internal_name)))
    }
    .await;
    let (pdf, name) = made.map_err(|e| caller.fail(e))?;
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
        &format!("attachment; filename=\"{name}\""),
    );
    Ok((StatusCode::OK, headers, pdf).into_response())
}

/// The most records a view prints through the API at once (release 1.3);
/// the pages hand more to a job.
const REPORT_MAX: usize = 200;

/// `GET …/views/{view}/print/{layout}` (release 1.3): the records the view
/// shows, in its order, each through the layout, as one PDF — a report.
/// More than `REPORT_MAX` records is refused; a view's filter narrows it.
pub async fn report(
    State(state): State<ApiState>,
    mut caller: Caller,
    Path((_, app, table, view, layout)): Path<(String, String, String, String, String)>,
    Query(printing): Query<Printing>,
) -> Answer {
    let catalog = caller.catalog.clone();
    let (locale, zone) = (caller.locale, caller.zone());
    let made = async {
        let files = state
            .files
            .clone()
            .ok_or_else(|| Error::new(ErrorKind::Conflict, "file.no_store"))?;
        let records = open(&mut caller, &catalog, &app, &table).await?;
        let found = catalog.view(records.table().id, &view).ok_or_else(|| {
            Error::new(ErrorKind::NotFound, "view.not_found").param("view", &view)
        })?;
        let usable = records.usable_print(&layout)?;
        let def = usable
            .definition()
            .ok_or_else(|| Error::new(ErrorKind::BadRequest, "request.not_valid"))?;
        let view_def = found.definition();
        let mut keys = view_def.sort.iter().map(|k| (k.field.clone(), k.desc));
        let first = keys.next();
        let request = PageRequest {
            descending: first.as_ref().is_some_and(|(_, d)| *d),
            sort: first.map(|(name, _)| name),
            then: keys.collect(),
            filter: view_def.filter.clone(),
            after: None,
            limit: REPORT_MAX as u32 + 1,
        };
        let page = records.page(&mut caller.tx, &request).await?;
        if page.records.len() > REPORT_MAX {
            return Err(
                Error::new(ErrorKind::NotValid, "print.too_many_records").param("max", REPORT_MAX)
            );
        }
        let mut parts = Vec::with_capacity(page.records.len());
        for record in &page.records {
            let (printed, _) = crate::print::printed(
                &files,
                &mut caller.tx,
                &catalog,
                &records,
                &def,
                record.id,
                locale,
                zone,
                printing.attach,
            )
            .await?;
            parts.push(printed.pdf);
        }
        if parts.is_empty() {
            return Err(Error::new(ErrorKind::NotFound, "print.no_records"));
        }
        let pdf = tokio::task::spawn_blocking(move || no50kyear_pdf::join(&parts))
            .await
            .map_err(Error::internal)?
            .map_err(Error::internal)?;
        Ok::<_, Error>((
            pdf,
            format!("{}-{}.pdf", found.internal_name, usable.internal_name),
        ))
    }
    .await;
    let (pdf, name) = made.map_err(|e| caller.fail(e))?;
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
        &format!("attachment; filename=\"{name}\""),
    );
    Ok((StatusCode::OK, headers, pdf).into_response())
}
