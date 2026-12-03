// SPDX-License-Identifier: MIT OR Apache-2.0

//! Outbound webhooks (plan 6.4b): their pages under the settings of a
//! workspace (`/w/{ws}/settings/webhooks`), for its administrators — made
//! with a secret shown once, the latest deliveries of each with what the
//! other side answered, sending one again, a new secret, deletion — and
//! the job that delivers a call ([`deliver_job`]).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use crate::error::respond;
use crate::page::{self, Problems, field, form_start};
use crate::session::{AppState, SessionTx};
use crate::table::zone;
use crate::workspace::Inside;
use axum::extract::{Path, State};
use axum::response::Response;
use maud::{Markup, html};
use no50kyear_core::catalog::Webhook;
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::format;
use no50kyear_core::i18n::{self, Locale};
use no50kyear_jobs::{Context, Failure, Job, Outcome};
use no50kyear_records::webhooks::{self, Delivery};
use no50kyear_script::http::{Outbound, Request};
use serde_json::Value;

/// How many deliveries a webhook's page shows.
const DELIVERIES_SHOWN: i64 = 50;

fn given<'p>(pairs: &'p [(String, String)], name: &str) -> &'p str {
    pairs
        .iter()
        .find(|(n, _)| n == name)
        .map_or("", |(_, v)| v.as_str())
}

fn base(inside: &Inside) -> String {
    format!("/w/{}/settings/webhooks", inside.ws())
}

/// The secret, shown this once, and how a call is signed.
fn secret_shown(l: Locale, secret: &str) -> Markup {
    html! {
        div.nx-message-ok role="status" #nx-webhook-secret {
            p { (i18n::t(l, "webhook.secret_made")) }
            p { code { (secret) } }
        }
    }
}

fn allowed_note(state: &AppState, l: Locale, url: &str) -> Markup {
    let allowed = state.outbound.allows_address(url);
    html! {
        @if !allowed {
            span.nx-field-error { (i18n::t(l, "webhook.not_allowed")) }
        }
    }
}

fn list_content(
    state: &AppState,
    inside: &Inside,
    hooks: &[Webhook],
    secret: Option<&str>,
    typed: &[(String, String)],
    problems: &Problems,
) -> Markup {
    let l = inside.visitor.locale;
    let address = base(inside);
    html! {
        h1 { (i18n::t(l, "webhook.list")) }
        p.nx-note { (i18n::t(l, "webhook.hint")) }
        @if let Some(secret) = secret { (secret_shown(l, secret)) }
        @if hooks.is_empty() {
            p.nx-empty { (i18n::t(l, "webhook.none")) }
        }
        @for hook in hooks {
            div.nx-row data-webhook=(hook.internal_name) {
                a.nx-row-name href={ (address) "/" (hook.internal_name) } { (hook.name) }
                code { (hook.url) }
                (allowed_note(state, l, &hook.url))
            }
        }
        form.nx-form method="post" action=(address) hx-post=(address) hx-target="#nx-content" {
            h2 { (i18n::t(l, "webhook.new")) }
            (form_start(&inside.principal.csrf(), problems))
            (field(&i18n::t(l, "form.name"), "name", "text", given(typed, "name"), true, problems))
            (field(&i18n::t(l, "webhook.url"), "url", "url", given(typed, "url"), true, problems))
            button type="submit" { (i18n::t(l, "form.create")) }
        }
    }
}

fn state_label(l: Locale, state: &str) -> String {
    match state {
        "delivered" => i18n::t(l, "webhook.delivered"),
        "failed" => i18n::t(l, "webhook.failed"),
        _ => i18n::t(l, "webhook.waiting"),
    }
}

/// What the last attempt of a delivery came to, in words.
fn last_answer(l: Locale, d: &Delivery) -> String {
    match (&d.last_error, d.last_status) {
        (Some(code), _) => {
            i18n::message(l, &format!("error.{code}"), &[]).unwrap_or_else(|| code.clone())
        }
        (None, Some(status)) => {
            i18n::t_with(l, "webhook.answered", &[("status", status.to_string())])
        }
        (None, None) => String::new(),
    }
}

fn hook_content(
    state: &AppState,
    inside: &Inside,
    hook: &Webhook,
    deliveries: &[Delivery],
    secret: Option<&str>,
) -> Markup {
    let l = inside.visitor.locale;
    let zone = zone(inside);
    let address = format!("{}/{}", base(inside), hook.internal_name);
    let csrf = inside.principal.csrf();
    html! {
        h1 { (hook.name) }
        p { a href=(base(inside)) { (i18n::t(l, "webhook.list")) } }
        p { code { (hook.url) } " " (allowed_note(state, l, &hook.url)) }
        @if let Some(secret) = secret { (secret_shown(l, secret)) }
        p.nx-note { (i18n::t(l, "webhook.signed")) }
        form.nx-inline method="post" action={ (address) "/secret" } hx-post={ (address) "/secret" } hx-target="#nx-content"
            hx-confirm=(i18n::t(l, "webhook.renew_confirm")) {
            input type="hidden" name=(crate::session::CSRF_FIELD) value=(csrf);
            button type="submit" { (i18n::t(l, "webhook.renew")) }
        }
        form.nx-inline.nx-inline-next hx-delete=(address) hx-confirm=(i18n::t(l, "webhook.delete_confirm")) {
            button.nx-danger type="submit" { (i18n::t(l, "webhook.delete")) }
        }
        h2 { (i18n::t(l, "webhook.deliveries")) }
        @if deliveries.is_empty() {
            p.nx-empty { (i18n::t(l, "webhook.no_deliveries")) }
        } @else {
            table.nx-table.nx-webhook-deliveries {
                thead { tr {
                    th { (i18n::t(l, "automation.run_when")) }
                    th { (i18n::t(l, "webhook.event")) }
                    th { (i18n::t(l, "automation.run_record")) }
                    th { (i18n::t(l, "automation.run_outcome")) }
                    th { (i18n::t(l, "job.attempts")) }
                    th {}
                } }
                tbody {
                    @for d in deliveries {
                        tr data-delivery=(d.id) data-state=(d.state) {
                            td { (format::instant(l, d.created_at, zone)) }
                            td { (d.event) }
                            td { @if let Some(record) = d.record { "#" (record) } }
                            td { span.nx-tag { (state_label(l, &d.state)) } " " (last_answer(l, d)) }
                            td { (format::integer(l, i64::from(d.attempts))) }
                            td {
                                @if d.state != "waiting" {
                                    form.nx-inline method="post" action={ (address) "/deliveries/" (d.id) } hx-post={ (address) "/deliveries/" (d.id) } {
                                        input type="hidden" name=(crate::session::CSRF_FIELD) value=(csrf);
                                        button type="submit" { (i18n::t(l, "webhook.redeliver")) }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

async fn render_list(
    state: &AppState,
    inside: &Inside,
    tx: &mut sqlx::PgConnection,
    secret: Option<&str>,
    refused: Option<(&Error, &[(String, String)])>,
) -> Response {
    let l = inside.visitor.locale;
    let hooks = match webhooks::list(tx, inside.ws()).await {
        Ok(hooks) => hooks,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let (typed, problems): (&[(String, String)], Problems) = match refused {
        Some((error, typed)) => (typed, Problems::of(error, &inside.visitor)),
        None => (&[], Problems::none()),
    };
    let body = list_content(state, inside, &hooks, secret, typed, &problems);
    match refused {
        Some((error, _)) => page::form_again(
            error,
            &inside.visitor,
            &inside.principal,
            &i18n::t(l, "webhook.list"),
            body,
        ),
        None => inside.page(&i18n::t(l, "webhook.list"), None, body, None),
    }
}

/// `GET /w/{ws}/settings/webhooks`
pub async fn list(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    render_list(&state, &inside, &mut tx, None, None).await
}

/// `POST /w/{ws}/settings/webhooks` — the page again, with the secret.
pub async fn create(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let made = webhooks::create(
        &mut tx,
        inside.ws(),
        given(&pairs, "name"),
        given(&pairs, "url"),
    )
    .await;
    match made {
        Ok((_, secret)) => {
            if let Err(e) = tx.commit().await {
                return respond(&Error::internal(e), &inside.visitor);
            }
            let mut tx = match inside.principal.begin(&state.db).await {
                Ok(tx) => tx,
                Err(e) => return respond(&e, &inside.visitor),
            };
            render_list(&state, &inside, &mut tx, Some(&secret), None).await
        }
        Err(e) if Problems::belongs_in_form(&e) => {
            render_list(&state, &inside, &mut tx, None, Some((&e, &pairs))).await
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

async fn render_hook(
    state: &AppState,
    inside: &Inside,
    tx: &mut sqlx::PgConnection,
    hook: &str,
    secret: Option<&str>,
) -> Response {
    let Some(found) = inside.plain.webhook(hook) else {
        return respond(
            &Error::new(ErrorKind::NotFound, "webhook.not_found"),
            &inside.visitor,
        );
    };
    let deliveries = match webhooks::deliveries(tx, &inside.plain, hook, DELIVERIES_SHOWN).await {
        Ok(found) => found,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let body = hook_content(state, inside, found, &deliveries, secret);
    inside.page(&found.name, None, body, None)
}

/// `GET /w/{ws}/settings/webhooks/{hook}`
pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, hook)): Path<(String, String)>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    render_hook(&state, &inside, &mut tx, &hook, None).await
}

/// `POST /w/{ws}/settings/webhooks/{hook}/secret` — a new secret, shown once.
pub async fn renew(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, hook)): Path<(String, String)>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let secret = match webhooks::renew_secret(&mut tx, &inside.plain, &hook).await {
        Ok(secret) => secret,
        Err(e) => return respond(&e, &inside.visitor),
    };
    if let Err(e) = tx.commit().await {
        return respond(&Error::internal(e), &inside.visitor);
    }
    let mut tx = match inside.principal.begin(&state.db).await {
        Ok(tx) => tx,
        Err(e) => return respond(&e, &inside.visitor),
    };
    render_hook(&state, &inside, &mut tx, &hook, Some(&secret)).await
}

/// `DELETE /w/{ws}/settings/webhooks/{hook}`
pub async fn delete(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, hook)): Path<(String, String)>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let done = async {
        webhooks::delete(&mut tx, &inside.plain, &hook).await?;
        tx.commit().await.map_err(Error::internal)
    }
    .await;
    match done {
        Ok(()) => page::go(&inside.visitor, &base(&inside)),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// `POST /w/{ws}/settings/webhooks/{hook}/deliveries/{delivery}` — sent again.
pub async fn redeliver(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, hook, delivery)): Path<(String, String, String)>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let done = async {
        let delivery = delivery
            .parse()
            .map_err(|_| Error::new(ErrorKind::NotFound, "webhook.delivery_not_found"))?;
        webhooks::redeliver(&mut tx, &inside.plain, &hook, delivery).await?;
        tx.commit().await.map_err(Error::internal)
    }
    .await;
    match done {
        Ok(()) => page::go(&inside.visitor, &format!("{}/{hook}", base(&inside))),
        Err(e) => respond(&e, &inside.visitor),
    }
}

// ---------------------------------------------------------------- the job

/// The handler of [`webhooks::DELIVER_JOB`]: one call, signed, through the
/// client of `http.allow`. It works on the rows of the delivery and its
/// webhook only — the body was made in the write — and reads the secret as
/// the owner, which the app role cannot. A 2xx answer delivers; any other
/// answer or no answer is tried again with the queue's pauses; an address
/// the list does not allow fails at once.
pub fn deliver_job(
    outbound: Arc<Outbound>,
) -> impl Fn(Job, Context) -> Pin<Box<dyn Future<Output = Outcome> + Send>> + Send + Sync + 'static
{
    move |job, ctx| {
        let outbound = outbound.clone();
        Box::pin(async move { deliver(&outbound, job, ctx).await })
    }
}

async fn deliver(outbound: &Outbound, job: Job, ctx: Context) -> Outcome {
    let Some(id) = job.payload["delivery"].as_i64() else {
        return Err(Failure::permanent("the payload names no delivery"));
    };
    let owner = ctx.db.owner();
    let found: Option<(Value, String, String, String, String)> = sqlx::query_as(
        "SELECT d.payload, d.state, d.event, w.url, w.secret FROM meta.webhook_delivery d \
         JOIN meta.webhook w ON w.id = d.webhook_id WHERE d.id = $1",
    )
    .bind(id)
    .fetch_optional(owner)
    .await
    .map_err(Failure::retry)?;
    // Deleted with its webhook, or delivered by an earlier run.
    let Some((payload, state, event, url, secret)) = found else {
        return Ok(());
    };
    if state == "delivered" {
        return Ok(());
    }
    let body = payload.to_string();
    let timestamp = chrono::Utc::now().timestamp();
    let signature = webhooks::signature(&secret, timestamp, &body);
    let answer = outbound
        .send(Request {
            method: "POST".into(),
            url,
            headers: vec![
                ("content-type".into(), "application/json".into()),
                (
                    "x-no50kyear-signature".into(),
                    format!("sha256={signature}"),
                ),
                ("x-no50kyear-timestamp".into(), timestamp.to_string()),
                ("x-no50kyear-delivery".into(), id.to_string()),
                ("x-no50kyear-event".into(), event),
            ],
            body: Some(body),
            timeout: None,
        })
        .await;
    let last = job.attempt >= job.max_attempts;
    let (status, error, outcome): (Option<i32>, Option<&str>, Outcome) = match &answer {
        Ok(a) if (200..300).contains(&a.status) => (Some(i32::from(a.status)), None, Ok(())),
        Ok(a) => (
            Some(i32::from(a.status)),
            None,
            Err(Failure::retry(format!(
                "the receiver answered {}",
                a.status
            ))),
        ),
        Err(e) if e.kind == ErrorKind::Forbidden => {
            (None, Some(e.code), Err(Failure::permanent(e.code)))
        }
        Err(e) => (None, Some(e.code), Err(Failure::retry(e.code))),
    };
    let failed = matches!(&outcome, Err(Failure::Permanent(_))) || (outcome.is_err() && last);
    sqlx::query(
        "UPDATE meta.webhook_delivery SET attempts = attempts + 1, last_status = $2, last_error = $3, \
                state = CASE WHEN $4 THEN 'delivered' WHEN $5 THEN 'failed' ELSE state END, \
                delivered_at = CASE WHEN $4 THEN now() ELSE delivered_at END \
         WHERE id = $1",
    )
    .bind(id)
    .bind(status)
    .bind(error)
    .bind(outcome.is_ok())
    .bind(failed)
    .execute(owner)
    .await
    .map_err(Failure::retry)?;
    outcome
}
