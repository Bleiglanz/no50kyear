// SPDX-License-Identifier: MIT OR Apache-2.0

//! The AI module in the pages (plan 5.9, PROGRESS Q164): the workspace's
//! settings page (`/w/{ws}/settings/ai`: on or off, its hourly limit,
//! whether proposals are applied unreviewed, a test, the log) and
//! [`ask`], the one way every page asks the language model.

pub mod proposals;

use axum::extract::{Path, State};
use axum::response::Response;
use maud::{Markup, html};
use no50kyear_core::catalog::AiSettings;
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::format;
use no50kyear_core::i18n::{self, Locale};
use no50kyear_ddl::structure;
use no50kyear_records::ai::{self, Purpose};
use no50kyear_script::ai::Message;
use serde::Deserialize;

use crate::error::respond;
use crate::page::{self, Problems, form_start};
use crate::session::{AppState, SessionTx};
use crate::table::zone;
use crate::workspace::Inside;

/// Asks the language model for the visitor: checks that the workspace
/// may (in `tx`, which is ended then — no transaction is held while the
/// model thinks), asks, and writes the request into the log in a
/// transaction of its own. `shown` is what the log keeps of the prompt
/// (what the person typed, not the catalog that went with it).
pub(crate) async fn ask(
    state: &AppState,
    inside: &Inside,
    mut tx: sqlx::Transaction<'static, sqlx::Postgres>,
    purpose: Purpose,
    shown: &str,
    messages: &[Message],
    json: bool,
) -> Result<String, Error> {
    let provider = state.ai.as_deref();
    let ticket = ai::allowed(&mut tx, &inside.plain, provider, purpose).await?;
    tx.rollback().await.map_err(Error::internal)?;
    let Some(provider) = provider else {
        return Err(Error::new(ErrorKind::Forbidden, "ai.not_configured"));
    };
    let outcome = provider.chat(messages, json).await;
    let mut tx = inside.principal.begin(&state.db).await?;
    ai::logged(&mut tx, ticket, provider.model(), shown, &outcome).await?;
    tx.commit().await.map_err(Error::internal)?;
    match outcome {
        Ok(answer) => Ok(answer.text),
        Err(failed) => {
            tracing::warn!(workspace = ticket.workspace, reason = %failed.reason, "the language model failed");
            Err(Error::new(ErrorKind::Busy, "ai.failed"))
        }
    }
}

fn purpose_label(l: Locale, purpose: &str) -> String {
    match purpose {
        "test" => i18n::t(l, "ai.purpose_test"),
        "structure" => i18n::t(l, "ai.purpose_structure"),
        "filter" => i18n::t(l, "ai.purpose_filter"),
        "script" => i18n::t(l, "ai.purpose_script"),
        "nx" => i18n::t(l, "ai.purpose_nx"),
        other => other.to_string(),
    }
}

fn address(ws: i64) -> String {
    format!("/w/{ws}/settings/ai")
}

/// The form of the workspace's switch.
#[derive(Deserialize, Default)]
pub struct AiForm {
    #[serde(default)]
    pub on: Option<String>,
    #[serde(default)]
    pub per_hour: String,
    #[serde(default)]
    pub auto_apply: Option<String>,
}

/// What a test asked and got.
struct Tested {
    prompt: String,
    answer: Result<String, String>,
}

fn settings_form(
    l: Locale,
    csrf: &str,
    ws: i64,
    given: &AiSettings,
    problems: &Problems,
) -> Markup {
    html! {
        form.nx-form #nx-ai-settings hx-patch=(address(ws)) hx-target="this" hx-swap="outerHTML" {
            (form_start(csrf, problems))
            label.nx-check {
                input type="checkbox" name="on" value="1" checked[given.on];
                " " (i18n::t(l, "ai.on"))
            }
            @let problem = problems.field("per_hour");
            label.nx-field {
                span.nx-field-label { (i18n::t(l, "ai.per_hour")) }
                input type="number" name="per_hour" min="1" max="100000"
                    value=[given.per_hour.map(|n| n.to_string())]
                    aria-invalid=[problem.map(|_| "true")];
                @if let Some(problem) = problem { span.nx-field-error { (problem) } }
            }
            label.nx-check {
                input type="checkbox" name="auto_apply" value="1" checked[given.auto_apply];
                " " (i18n::t(l, "ai.auto_apply"))
            }
            p.nx-note { (i18n::t(l, "ai.auto_apply_hint")) }
            button type="submit" { (i18n::t(l, "form.save")) }
        }
    }
}

async fn render(
    state: &AppState,
    inside: &Inside,
    tx: &mut sqlx::Transaction<'static, sqlx::Postgres>,
    tested: Option<Tested>,
) -> Response {
    let l = inside.visitor.locale;
    let ws = inside.ws();
    let csrf = inside.principal.csrf();
    let entries = match ai::latest(tx, ws, 50).await {
        Ok(entries) => entries,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let tz = zone(inside);
    let settings = &inside.membership.workspace.settings.ai;
    let content = html! {
        h1 { (i18n::t(l, "ai.title")) }
        @match state.ai.as_deref() {
            Some(provider) => p.nx-note #nx-ai-model {
                (i18n::t_with(l, "ai.model_is", &[("model", provider.model().to_string()), ("limit", provider.per_hour.to_string())]))
            },
            None => p.nx-note #nx-ai-model { (i18n::t(l, "ai.not_configured_hint")) },
        }
        (settings_form(l, &csrf, ws, settings, &Problems::none()))
        @if state.ai.is_some() && settings.on {
            form.nx-form #nx-ai-test hx-post={ (address(ws)) "/test" } hx-target="#nx-content" {
                input type="hidden" name="_csrf" value=(csrf);
                h2 { (i18n::t(l, "ai.test")) }
                label.nx-field {
                    span.nx-field-label { (i18n::t(l, "ai.prompt")) }
                    textarea name="prompt" rows="3" maxlength="4000" {
                        (tested.as_ref().map(|t| t.prompt.as_str()).unwrap_or_default())
                    }
                }
                button type="submit" { (i18n::t(l, "ai.ask")) }
                @if let Some(tested) = &tested {
                    @match &tested.answer {
                        Ok(answer) => pre.nx-ai-answer #nx-ai-answer { (answer) },
                        Err(message) => p.nx-message-error role="alert" { (message) },
                    }
                }
            }
        }
        h2 { (i18n::t(l, "ai.log")) }
        @if entries.is_empty() {
            p.nx-note { (i18n::t(l, "ai.log_empty")) }
        } @else {
            table.nx-table #nx-ai-log {
                thead { tr {
                    th { (i18n::t(l, "ai.when")) }
                    th { (i18n::t(l, "ai.who")) }
                    th { (i18n::t(l, "ai.purpose")) }
                    th { (i18n::t(l, "ai.prompt")) }
                    th { (i18n::t(l, "ai.outcome")) }
                } }
                tbody {
                    @for e in &entries {
                        tr data-state=(e.state) {
                            td { (format::instant(l, e.at, tz)) }
                            td { (e.by.as_deref().unwrap_or("–")) }
                            td { (purpose_label(l, &e.purpose)) }
                            td { (e.prompt.chars().take(200).collect::<String>()) }
                            td {
                                @match (&e.answer, &e.error) {
                                    (Some(answer), _) => (answer.chars().take(200).collect::<String>()),
                                    (None, Some(error)) => span.nx-error { (error) },
                                    (None, None) => "–",
                                }
                                " · " (format::integer(l, i64::from(e.duration_ms))) " ms"
                                @if let (Some(i), Some(o)) = (e.tokens_in, e.tokens_out) {
                                    " · " (i) " / " (o) " tokens"
                                }
                            }
                        }
                    }
                }
            }
        }
    };
    inside.page(&i18n::t(l, "ai.title"), None, content, None)
}

/// `GET /w/{ws}/settings/ai`
pub async fn show(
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
    render(&state, &inside, &mut tx, None).await
}

/// `PATCH /w/{ws}/settings/ai`
pub async fn change(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
    axum::Form(given): axum::Form<AiForm>,
) -> Response {
    let SessionTx {
        principal,
        visitor,
        tx,
    } = session;
    drop(tx);
    let Ok(ws) = ws.parse::<i64>() else {
        return respond(
            &Error::new(ErrorKind::NotFound, "workspace.not_found"),
            &visitor,
        );
    };
    let per_hour = match given.per_hour.trim() {
        "" => Ok(None),
        text => text.parse::<u32>().map(Some).map_err(|_| ()),
    };
    let settings = AiSettings {
        on: given.on.is_some(),
        per_hour: per_hour.unwrap_or(Some(0)),
        auto_apply: given.auto_apply.is_some(),
    };
    match structure::set_ai(&state.db, &principal, ws, settings.clone()).await {
        Ok(()) => page::go(&visitor, &address(ws)),
        Err(e) if Problems::belongs_in_form(&e) => {
            let l = visitor.locale;
            let form = settings_form(
                l,
                &principal.csrf(),
                ws,
                &settings,
                &Problems::of(&e, &visitor),
            );
            page::form_again(&e, &visitor, &principal, &i18n::t(l, "ai.title"), form)
        }
        Err(e) => respond(&e, &visitor),
    }
}

/// `POST /w/{ws}/settings/ai/test` — a prompt as it is, the answer as text.
pub async fn test(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let (inside, tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    if !inside.admin() {
        return inside.forbidden();
    }
    let l = inside.visitor.locale;
    let prompt: String = pairs
        .iter()
        .find(|(k, _)| k == "prompt")
        .map(|(_, v)| v.trim().chars().take(ai::PROMPT_MAX).collect())
        .unwrap_or_default();
    if prompt.is_empty() {
        return respond(
            &Error::new(ErrorKind::BadRequest, "ai.prompt_needed"),
            &inside.visitor,
        );
    }
    let asked = ask(
        &state,
        &inside,
        tx,
        Purpose::Test,
        &prompt,
        &[Message::user(prompt.clone())],
        false,
    )
    .await;
    // A refusal (no model, switched off, the hour used up) is an error
    // answer; a model that gave nothing usable is shown in the form.
    let answer = match asked {
        Ok(text) => Ok(text),
        Err(e) if e.kind == ErrorKind::Busy => {
            Err(crate::error::message(&e, l, &inside.visitor.request_id))
        }
        Err(e) => return respond(&e, &inside.visitor),
    };
    let mut tx = match inside.principal.begin(&state.db).await {
        Ok(tx) => tx,
        Err(e) => return respond(&e, &inside.visitor),
    };
    render(&state, &inside, &mut tx, Some(Tested { prompt, answer })).await
}
