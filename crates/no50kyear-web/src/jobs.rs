// SPDX-License-Identifier: MIT OR Apache-2.0

//! `/w/{ws}/jobs`: the background jobs of a workspace for its
//! administrators, and trying one again that gave up (ADR 7).

use crate::admin::id;
use crate::error::respond;
use crate::page;
use crate::session::{AppState, SessionTx};
use crate::table::zone;
use crate::workspace::Inside;
use axum::extract::{Path, State};
use axum::response::Response;
use maud::{Markup, html};
use no50kyear_core::format;
use no50kyear_core::i18n::{self, Locale};
use no50kyear_jobs::admin::{self, Listed};

fn state_label(l: Locale, state: &str) -> String {
    match state {
        "queued" => i18n::t(l, "job.state.queued"),
        "running" => i18n::t(l, "job.state.running"),
        "done" => i18n::t(l, "job.state.done"),
        "failed" => i18n::t(l, "job.state.failed"),
        "dead" => i18n::t(l, "job.state.dead"),
        other => other.to_string(),
    }
}

fn retryable(job: &Listed) -> bool {
    matches!(job.state.as_str(), "failed" | "dead")
}

fn retry_form(l: Locale, csrf: &str, ws: i64, job: &Listed) -> Markup {
    let address = format!("/w/{ws}/jobs/{}", job.id);
    html! {
        form.nx-inline method="post" action=(address) hx-post=(address) {
            input type="hidden" name=(crate::session::CSRF_FIELD) value=(csrf);
            button type="submit" { (i18n::t(l, "job.retry")) }
        }
    }
}

pub async fn list(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    if !inside.admin() {
        return inside.forbidden();
    }
    let jobs = match admin::list(&mut tx, inside.ws(), 200).await {
        Ok(jobs) => jobs,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let l = inside.visitor.locale;
    let zone = zone(&inside);
    let csrf = inside.principal.csrf();
    let content = html! {
        h1 { (i18n::t(l, "job.list")) }
        @if jobs.is_empty() {
            p.nx-empty { (i18n::t(l, "job.none")) }
        }
        @for job in &jobs {
            div.nx-row data-job=(job.id) data-state=(job.state) {
                a.nx-row-name href={ "/w/" (inside.ws()) "/jobs/" (job.id) } { (job.kind) }
                span.nx-tag { (state_label(l, &job.state)) }
                span.nx-note { (format::instant(l, job.created_at, zone)) }
                span.nx-note { (job.by_name.as_deref().unwrap_or("–")) }
                @if let Some(error) = job.last_error.as_deref().filter(|_| job.state != "done") {
                    span.nx-field-error { (error) }
                }
                @if retryable(job) { (retry_form(l, &csrf, inside.ws(), job)) }
            }
        }
    };
    inside.page(&i18n::t(l, "job.list"), None, content, None)
}

pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, job)): Path<(String, String)>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    if !inside.admin() {
        return inside.forbidden();
    }
    let found = async { admin::get(&mut tx, inside.ws(), id(&job)?).await }.await;
    let job = match found {
        Ok(job) => job,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let l = inside.visitor.locale;
    let zone = zone(&inside);
    let when = |at| format::instant(l, at, zone);
    let content = html! {
        h1 { (job.kind) " " span.nx-tag { (state_label(l, &job.state)) } }
        dl.nx-facts {
            dt { (i18n::t(l, "job.created")) }
            dd { (when(job.created_at)) " · " (job.by_name.as_deref().unwrap_or("–")) }
            dt { (i18n::t(l, "job.attempts")) }
            dd { (format::integer(l, job.attempts.into())) " / " (format::integer(l, job.max_attempts.into())) }
            dt { (i18n::t(l, "job.run_at")) }
            dd { (when(job.run_at)) }
            @if let Some(finished) = job.finished_at {
                dt { (i18n::t(l, "job.finished")) }
                dd { (when(finished)) }
            }
            @if let Some(error) = &job.last_error {
                dt { (i18n::t(l, "job.last_error")) }
                dd.nx-field-error { (error) }
            }
        }
        @if retryable(&job) { (retry_form(l, &inside.principal.csrf(), inside.ws(), &job)) }
        p { a href={ "/w/" (inside.ws()) "/jobs" } { (i18n::t(l, "job.list")) } }
    };
    inside.page(&job.kind, None, content, None)
}

/// Puts a job that failed or gave up back in line.
pub async fn retry(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, job)): Path<(String, String)>,
) -> Response {
    let SessionTx {
        principal,
        visitor,
        tx,
    } = session;
    drop(tx);
    let done = async {
        let (ws, job) = (id(&ws)?, id(&job)?);
        admin::retry(&state.db, &principal, ws, job).await?;
        Ok::<_, no50kyear_core::Error>(ws)
    }
    .await;
    match done {
        Ok(ws) => page::go(&visitor, &format!("/w/{ws}/jobs")),
        Err(e) => respond(&e, &visitor),
    }
}
