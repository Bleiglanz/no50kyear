// SPDX-License-Identifier: MIT OR Apache-2.0

//! Connections of a workspace to other systems (plan 8.1): their pages
//! under the settings of a workspace (`/w/{ws}/settings/connections`), for
//! its administrators — made with a base address; its authentication,
//! actions and who may call it from page scripts; the credentials, written
//! and never shown; a test of an action with an input; the latest calls —
//! and the job that makes a call an automation put in the queue
//! ([`call_job`]).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use crate::error::respond;
use crate::members::{role_choices, role_limit, sent_roles};
use crate::page::{self, Problems, field, form_start};
use crate::session::{AppState, SessionTx};
use crate::table::zone;
use crate::workspace::Inside;
use axum::extract::{Path, State};
use axum::response::Response;
use maud::{Markup, html};
use no50kyear_core::connection::{ActionDef, Auth, ConnectionDef, Method};
use no50kyear_core::error::Error;
use no50kyear_core::format;
use no50kyear_core::i18n::{self, Locale};
use no50kyear_core::seal::Key;
use no50kyear_jobs::{Context, Failure, Job, Outcome as JobOutcome};
use no50kyear_records::connections::{self, Call, Outcome, Summary};
use no50kyear_script::http::Outbound;
use serde_json::Value;

/// How many calls a connection's page shows.
const CALLS_SHOWN: i64 = 50;
/// Rows for new actions under the ones there are.
const NEW_ACTION_ROWS: usize = 2;

fn given<'p>(pairs: &'p [(String, String)], name: &str) -> &'p str {
    pairs
        .iter()
        .find(|(n, _)| n == name)
        .map_or("", |(_, v)| v.as_str())
}

fn base(inside: &Inside) -> String {
    format!("/w/{}/settings/connections", inside.ws())
}

fn status_label(l: Locale, status: &str) -> String {
    match status {
        "ok" => i18n::t(l, "connection.status_ok"),
        "failed" => i18n::t(l, "connection.status_failed"),
        _ => i18n::t(l, "connection.status_new"),
    }
}

fn allowed_note(state: &AppState, l: Locale, url: &str) -> Markup {
    let allowed = state.outbound.allows_address(url);
    html! {
        @if !allowed {
            span.nx-field-error { (i18n::t(l, "connection.not_allowed")) }
        }
    }
}

/// An error code as words, or the code itself. The log keeps the code
/// only, not what it named: a placeholder of its text is left as "…".
fn code_text(l: Locale, code: &str) -> String {
    let unnamed: Vec<(&str, String)> = ["name", "action", "connection", "url"]
        .into_iter()
        .map(|p| (p, "…".to_string()))
        .collect();
    i18n::message(l, &format!("error.{code}"), &unnamed).unwrap_or_else(|| code.to_string())
}

// ---------------------------------------------------------------- the list

fn list_content(
    state: &AppState,
    inside: &Inside,
    list: &[Summary],
    typed: &[(String, String)],
    problems: &Problems,
) -> Markup {
    let l = inside.visitor.locale;
    let address = base(inside);
    html! {
        h1 { (i18n::t(l, "connection.list")) }
        p.nx-note { (i18n::t(l, "connection.hint")) }
        @if state.key.is_none() {
            p.nx-message-error role="status" { (i18n::t(l, "connection.no_key_note")) }
        }
        @if list.is_empty() {
            p.nx-empty { (i18n::t(l, "connection.none")) }
        }
        @for s in list {
            div.nx-row data-connection=(s.connection.internal_name) {
                a.nx-row-name href={ (address) "/" (s.connection.internal_name) } { (s.connection.name) }
                code { (s.connection.def.base_url) }
                span.nx-tag data-status=(s.status) { (status_label(l, &s.status)) }
                (allowed_note(state, l, &s.connection.def.base_url))
            }
        }
        form.nx-form method="post" action=(address) hx-post=(address) hx-target="#nx-content" {
            h2 { (i18n::t(l, "connection.new")) }
            (form_start(&inside.principal.csrf(), problems))
            (field(&i18n::t(l, "form.name"), "name", "text", given(typed, "name"), true, problems))
            (field(&i18n::t(l, "connection.base_url"), "base_url", "url", given(typed, "base_url"), true, problems))
            button type="submit" { (i18n::t(l, "form.create")) }
        }
    }
}

async fn render_list(
    state: &AppState,
    inside: &Inside,
    tx: &mut sqlx::PgConnection,
    refused: Option<(&Error, &[(String, String)])>,
) -> Response {
    let l = inside.visitor.locale;
    let list = match connections::list(tx, inside.ws()).await {
        Ok(list) => list,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let (typed, problems): (&[(String, String)], Problems) = match refused {
        Some((error, typed)) => (typed, Problems::of(error, &inside.visitor)),
        None => (&[], Problems::none()),
    };
    let body = list_content(state, inside, &list, typed, &problems);
    match refused {
        Some((error, _)) => page::form_again(
            error,
            &inside.visitor,
            &inside.principal,
            &i18n::t(l, "connection.list"),
            body,
        ),
        None => inside.page(&i18n::t(l, "connection.list"), None, body, None),
    }
}

/// `GET /w/{ws}/settings/connections`
pub async fn list(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    render_list(&state, &inside, &mut tx, None).await
}

/// `POST /w/{ws}/settings/connections` — to the new connection's page.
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
    let made = connections::create(
        &mut tx,
        inside.ws(),
        given(&pairs, "name"),
        given(&pairs, "base_url"),
    )
    .await;
    match made {
        Ok(name) => match tx.commit().await {
            Ok(()) => page::go(&inside.visitor, &format!("{}/{name}", base(&inside))),
            Err(e) => respond(&Error::internal(e), &inside.visitor),
        },
        Err(e) if Problems::belongs_in_form(&e) => {
            render_list(&state, &inside, &mut tx, Some((&e, &pairs))).await
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

// ---------------------------------------------------------------- one connection

/// The settings form as saved or as typed.
struct Draft {
    name: String,
    base_url: String,
    auth: String,
    header: String,
    user: String,
    actions: Vec<(String, String, String)>,
    roles: Option<Vec<String>>,
}

impl Draft {
    fn of(s: &Summary) -> Draft {
        let c = &s.connection;
        let (header, user) = match &c.def.auth {
            Auth::Header { name } => (name.clone(), String::new()),
            Auth::Basic { user } => (String::new(), user.clone()),
            _ => (String::new(), String::new()),
        };
        Draft {
            name: c.name.clone(),
            base_url: c.def.base_url.clone(),
            auth: c.def.auth.kind().to_string(),
            header,
            user,
            actions: c
                .def
                .actions
                .iter()
                .map(|a| {
                    (
                        a.name.clone(),
                        a.method.as_str().to_string(),
                        a.path.clone(),
                    )
                })
                .collect(),
            roles: c.roles.clone(),
        }
    }

    fn typed(pairs: &[(String, String)]) -> Draft {
        let mut actions = Vec::new();
        for n in 0.. {
            let name = format!("a.{n}.name");
            if !pairs.iter().any(|(p, _)| *p == name) {
                break;
            }
            actions.push((
                given(pairs, &name).trim().to_string(),
                given(pairs, &format!("a.{n}.method")).to_string(),
                given(pairs, &format!("a.{n}.path")).trim().to_string(),
            ));
        }
        Draft {
            name: given(pairs, "name").to_string(),
            base_url: given(pairs, "base_url").trim().to_string(),
            auth: given(pairs, "auth").to_string(),
            header: given(pairs, "auth_header").trim().to_string(),
            user: given(pairs, "auth_user").trim().to_string(),
            actions,
            roles: sent_roles(pairs.iter().map(|(n, v)| (n.as_str(), v.as_str())), "roles"),
        }
    }

    /// The definition the form says; rows without a name are left out.
    fn def(&self) -> ConnectionDef {
        let auth = match self.auth.as_str() {
            "header" => Auth::Header {
                name: self.header.clone(),
            },
            "bearer" => Auth::Bearer,
            "basic" => Auth::Basic {
                user: self.user.clone(),
            },
            _ => Auth::None,
        };
        ConnectionDef {
            base_url: self.base_url.clone(),
            auth,
            actions: self
                .actions
                .iter()
                .filter(|(name, _, _)| !name.is_empty())
                .map(|(name, method, path)| ActionDef {
                    name: name.clone(),
                    method: Method::parse(method).unwrap_or(Method::Get),
                    path: path.clone(),
                })
                .collect(),
        }
    }
}

/// What a test call came to.
enum Tested {
    Answer { status: u16, body: Value },
    Refused(String),
}

struct Shown<'a> {
    summary: &'a Summary,
    draft: Draft,
    problems: Problems,
    roles: Vec<(String, String)>,
    calls: Vec<Call>,
    tested: Option<(String, String, Tested)>,
}

fn action_rows(l: Locale, draft: &Draft, problems: &Problems) -> Markup {
    let methods: Vec<&str> = Method::ALL.iter().map(|m| m.as_str()).collect();
    let rows = draft.actions.iter().cloned().chain(std::iter::repeat_n(
        (String::new(), "GET".to_string(), String::new()),
        NEW_ACTION_ROWS,
    ));
    html! {
        table.nx-table.nx-connection-actions {
            thead { tr {
                th { (i18n::t(l, "connection.action_name")) }
                th { (i18n::t(l, "connection.method")) }
                th { (i18n::t(l, "connection.path")) }
            } }
            tbody {
                @for (n, (name, method, path)) in rows.enumerate() {
                    @let name_field = format!("a.{n}.name");
                    @let path_field = format!("a.{n}.path");
                    tr {
                        td {
                            input type="text" name=(name_field) value=(name)
                                aria-label=(i18n::t(l, "connection.action_name"))
                                aria-invalid=[problems.field(&name_field).map(|_| "true")];
                            @if let Some(p) = problems.field(&name_field) { span.nx-field-error role="alert" { (p) } }
                        }
                        td {
                            select name={ "a." (n) ".method" } aria-label=(i18n::t(l, "connection.method")) {
                                @for m in &methods {
                                    option value=(m) selected[*m == method] { (m) }
                                }
                            }
                        }
                        td {
                            input type="text" name=(path_field) value=(path) placeholder="/items/{id}"
                                aria-label=(i18n::t(l, "connection.path"))
                                aria-invalid=[problems.field(&path_field).map(|_| "true")];
                            @if let Some(p) = problems.field(&path_field) { span.nx-field-error role="alert" { (p) } }
                        }
                    }
                }
            }
        }
    }
}

fn calls_table(l: Locale, zone: chrono_tz::Tz, calls: &[Call]) -> Markup {
    let source = |s: &str| match s {
        "automation" => i18n::t(l, "connection.source_automation"),
        "script" => i18n::t(l, "connection.source_script"),
        _ => i18n::t(l, "connection.source_test"),
    };
    let state = |s: &str| match s {
        "done" => i18n::t(l, "connection.call_done"),
        "failed" => i18n::t(l, "connection.call_failed"),
        _ => i18n::t(l, "connection.call_waiting"),
    };
    html! {
        @if calls.is_empty() {
            p.nx-empty { (i18n::t(l, "connection.no_calls")) }
        } @else {
            table.nx-table.nx-connection-calls {
                thead { tr {
                    th { (i18n::t(l, "automation.run_when")) }
                    th { (i18n::t(l, "connection.action_name")) }
                    th { (i18n::t(l, "connection.source")) }
                    th { (i18n::t(l, "automation.run_record")) }
                    th { (i18n::t(l, "automation.run_outcome")) }
                    th { (i18n::t(l, "connection.duration")) }
                } }
                tbody {
                    @for c in calls {
                        tr data-call=(c.id) data-state=(c.state) {
                            td { (format::instant(l, c.created_at, zone)) }
                            td { code { (c.action) } }
                            td { (source(&c.source)) }
                            td { @if let Some(record) = c.record { "#" (record) } }
                            td {
                                span.nx-tag { (state(&c.state)) }
                                @if let Some(status) = c.status { " " (status) }
                                @if let Some(error) = &c.error { " " (code_text(l, error)) }
                            }
                            td { @if let Some(ms) = c.duration_ms { (format::integer(l, i64::from(ms))) " ms" } }
                        }
                    }
                }
            }
        }
    }
}

fn show_content(state: &AppState, inside: &Inside, shown: &Shown) -> Markup {
    let l = inside.visitor.locale;
    let zone = zone(inside);
    let s = shown.summary;
    let c = &s.connection;
    let address = format!("{}/{}", base(inside), c.internal_name);
    let csrf = inside.principal.csrf();
    let d = &shown.draft;
    let problems = &shown.problems;
    let auths = [
        ("none", i18n::t(l, "connection.auth_none")),
        ("header", i18n::t(l, "connection.auth_header")),
        ("bearer", i18n::t(l, "connection.auth_bearer")),
        ("basic", i18n::t(l, "connection.auth_basic")),
    ];
    html! {
        h1 { (c.name) }
        p { a href=(base(inside)) { (i18n::t(l, "connection.list")) } }
        p {
            span.nx-tag data-status=(s.status) { (status_label(l, &s.status)) }
            @if let Some(when) = s.last_used_at {
                " " (i18n::t_with(l, "connection.last_used", &[("when", format::instant(l, when, zone))]))
            }
            @if let Some(error) = &s.last_error { " — " (code_text(l, error)) }
            " " (allowed_note(state, l, &c.def.base_url))
        }
        p.nx-note { (i18n::t_with(l, "connection.script_hint", &[("name", c.internal_name.clone())])) }

        form.nx-form #nx-connection-settings method="post" action=(address) hx-post=(address) hx-target="#nx-content" {
            h2 { (i18n::t(l, "connection.settings")) }
            (form_start(&csrf, problems))
            (field(&i18n::t(l, "form.name"), "name", "text", &d.name, true, problems))
            (field(&i18n::t(l, "connection.base_url"), "base_url", "url", &d.base_url, true, problems))
            fieldset.nx-view-part {
                legend { (i18n::t(l, "connection.auth")) }
                @for (value, label) in &auths {
                    label.nx-check {
                        input type="radio" name="auth" value=(value) checked[d.auth == *value];
                        span { (label) }
                    }
                }
                (field(&i18n::t(l, "connection.auth_header_name"), "auth_header", "text", &d.header, false, problems))
                (field(&i18n::t(l, "connection.auth_user"), "auth_user", "text", &d.user, false, problems))
            }
            fieldset.nx-view-part {
                legend { (i18n::t(l, "connection.actions")) }
                p.nx-note { (i18n::t(l, "connection.actions_hint")) }
                @if let Some(p) = problems.field("actions") { span.nx-field-error role="alert" { (p) } }
                (action_rows(l, d, problems))
            }
            (role_limit(&i18n::t(l, "connection.roles"), &i18n::t(l, "connection.roles_limit"), "roles", &shown.roles, d.roles.as_deref()))
            button type="submit" { (i18n::t(l, "form.save")) }
        }

        form.nx-form #nx-connection-credentials method="post" action={ (address) "/credentials" } hx-post={ (address) "/credentials" } hx-target="#nx-content" {
            h2 { (i18n::t(l, "connection.credentials")) }
            input type="hidden" name=(crate::session::CSRF_FIELD) value=(csrf);
            p.nx-note {
                @if s.has_credentials { (i18n::t(l, "connection.credentials_set")) }
                @else { (i18n::t(l, "connection.credentials_none")) }
            }
            @if let Some(p) = problems.field("secret") { span.nx-field-error role="alert" { (p) } }
            label.nx-field {
                span.nx-field-label { (i18n::t(l, "connection.secret")) }
                input type="password" name="secret" value="" autocomplete="off";
            }
            button type="submit" { (i18n::t(l, "connection.credentials_save")) }
            @if s.has_credentials {
                " "
                button.nx-danger type="submit" name="remove" value="1" { (i18n::t(l, "connection.credentials_remove")) }
            }
        }

        @if !c.def.actions.is_empty() {
            form.nx-form #nx-connection-test method="post" action={ (address) "/test" } hx-post={ (address) "/test" } hx-target="#nx-content" {
                h2 { (i18n::t(l, "connection.test")) }
                input type="hidden" name=(crate::session::CSRF_FIELD) value=(csrf);
                @let (tried, input) = shown.tested.as_ref().map_or(("", ""), |(a, i, _)| (a.as_str(), i.as_str()));
                label.nx-field {
                    span.nx-field-label { (i18n::t(l, "connection.action_name")) }
                    select name="action" {
                        @for a in &c.def.actions {
                            option value=(a.name) selected[a.name == tried] { (a.name) " — " (a.method.as_str()) " " (a.path) }
                        }
                    }
                }
                label.nx-field {
                    span.nx-field-label { (i18n::t(l, "connection.input")) }
                    textarea name="input" rows="4" placeholder="{\"id\": 1}" { (input) }
                }
                button type="submit" { (i18n::t(l, "connection.test_run")) }
                @if let Some((_, _, tested)) = &shown.tested {
                    div #nx-connection-answer {
                        @match tested {
                            Tested::Answer { status, body } => {
                                p { (i18n::t_with(l, "connection.answered", &[("status", status.to_string())])) }
                                pre { (serde_json::to_string_pretty(body).unwrap_or_default()) }
                            }
                            Tested::Refused(message) => p.nx-field-error role="alert" { (message) },
                        }
                    }
                }
            }
        }

        h2 { (i18n::t(l, "connection.calls")) }
        (calls_table(l, zone, &shown.calls))

        form.nx-inline hx-delete=(address) hx-confirm=(i18n::t(l, "connection.delete_confirm")) {
            button.nx-danger type="submit" { (i18n::t(l, "connection.delete")) }
        }
    }
}

async fn render_show(
    state: &AppState,
    inside: &Inside,
    tx: &mut sqlx::PgConnection,
    connection: &str,
    typed: Option<(&Error, &[(String, String)])>,
    tested: Option<(String, String, Tested)>,
) -> Response {
    let summary = match connections::summary(tx, inside.ws(), connection).await {
        Ok(found) => found,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let calls = match connections::calls(tx, &inside.plain, connection, CALLS_SHOWN).await {
        Ok(found) => found,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let roles = role_choices(state, inside).await;
    let (draft, problems) = match typed {
        Some((error, pairs)) if !pairs.iter().any(|(n, _)| n == "secret") => {
            (Draft::typed(pairs), Problems::of(error, &inside.visitor))
        }
        Some((error, _)) => (Draft::of(&summary), Problems::of(error, &inside.visitor)),
        None => (Draft::of(&summary), Problems::none()),
    };
    let shown = Shown {
        summary: &summary,
        draft,
        problems,
        roles,
        calls,
        tested,
    };
    let body = show_content(state, inside, &shown);
    match typed {
        Some((error, _)) => page::form_again(
            error,
            &inside.visitor,
            &inside.principal,
            &summary.connection.name,
            body,
        ),
        None => inside.page(&summary.connection.name, None, body, None),
    }
}

/// `GET /w/{ws}/settings/connections/{connection}`
pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, connection)): Path<(String, String)>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    render_show(&state, &inside, &mut tx, &connection, None, None).await
}

/// `POST /w/{ws}/settings/connections/{connection}` — name, definition,
/// roles.
pub async fn save(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, connection)): Path<(String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let draft = Draft::typed(&pairs);
    let saved = connections::update(
        &mut tx,
        &inside.plain,
        &connection,
        &draft.name,
        &draft.def(),
        draft.roles.as_deref(),
    )
    .await;
    match saved {
        Ok(()) => match tx.commit().await {
            Ok(()) => page::go(&inside.visitor, &format!("{}/{connection}", base(&inside))),
            Err(e) => respond(&Error::internal(e), &inside.visitor),
        },
        Err(e) if Problems::belongs_in_form(&e) => {
            // The rows of the definition are numbered as sent, also those
            // without a name: the problem of row n is at row n.
            render_show(
                &state,
                &inside,
                &mut tx,
                &connection,
                Some((&e, &pairs)),
                None,
            )
            .await
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// `POST /w/{ws}/settings/connections/{connection}/credentials` — set, or
/// with `remove`, taken away.
pub async fn credentials(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, connection)): Path<(String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let secret = (given(&pairs, "remove") != "1").then(|| given(&pairs, "secret"));
    if secret == Some("") {
        let e = Error::not_valid(vec![no50kyear_core::error::FieldError::new(
            "secret",
            "connection.secret_missing",
        )]);
        return render_show(
            &state,
            &inside,
            &mut tx,
            &connection,
            Some((&e, &pairs)),
            None,
        )
        .await;
    }
    let set = connections::set_credentials(
        &mut tx,
        &inside.plain,
        state.key.as_deref(),
        &connection,
        secret,
    )
    .await;
    match set {
        Ok(()) => match tx.commit().await {
            Ok(()) => page::go(&inside.visitor, &format!("{}/{connection}", base(&inside))),
            Err(e) => respond(&Error::internal(e), &inside.visitor),
        },
        Err(e) if Problems::belongs_in_form(&e) => {
            render_show(
                &state,
                &inside,
                &mut tx,
                &connection,
                Some((&e, &pairs)),
                None,
            )
            .await
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// `POST /w/{ws}/settings/connections/{connection}/test` — one call of an
/// action with the input typed; the page again with the answer.
pub async fn test(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, connection)): Path<(String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let l = inside.visitor.locale;
    let action = given(&pairs, "action").to_string();
    let typed = given(&pairs, "input").to_string();
    // The page is for administrators: the list of calls says so first.
    if let Err(e) = connections::calls(&mut tx, &inside.plain, &connection, 1).await {
        return respond(&e, &inside.visitor);
    }
    let prepared =
        match connections::prepare(&mut tx, &inside.plain, state.key.as_deref(), &connection).await
        {
            Ok(prepared) => prepared,
            Err(e) => return respond(&e, &inside.visitor),
        };
    // No transaction while the call runs.
    if let Err(e) = tx.rollback().await {
        return respond(&Error::internal(e), &inside.visitor);
    }
    let input: Result<Value, ()> = if typed.trim().is_empty() {
        Ok(Value::Null)
    } else {
        serde_json::from_str(&typed).map_err(|_| ())
    };
    let tested = match input {
        Err(()) => Tested::Refused(code_text(l, "connection.input_not_valid")),
        Ok(input) => {
            let answer = no50kyear_script::connector::invoke(
                &state.outbound,
                &prepared.def,
                prepared.secret.as_deref(),
                &action,
                &input,
            )
            .await;
            let outcome = match &answer {
                Ok(a) => Outcome {
                    status: Some(i32::from(a.status)),
                    error: None,
                    duration_ms: Some(a.duration_ms),
                },
                Err(e) => Outcome {
                    status: None,
                    error: Some(e.code.to_string()),
                    duration_ms: None,
                },
            };
            let logged = async {
                let mut tx = inside.principal.begin(&state.db).await?;
                connections::logged(&mut tx, &prepared, &action, "test", &outcome).await?;
                tx.commit().await.map_err(Error::internal)
            }
            .await;
            if let Err(e) = logged {
                return respond(&e, &inside.visitor);
            }
            match answer {
                Ok(a) => Tested::Answer {
                    status: a.status,
                    body: a.body,
                },
                Err(e) => Tested::Refused(crate::error::message(&e, l, &inside.visitor.request_id)),
            }
        }
    };
    let mut tx = match inside.principal.begin(&state.db).await {
        Ok(tx) => tx,
        Err(e) => return respond(&e, &inside.visitor),
    };
    render_show(
        &state,
        &inside,
        &mut tx,
        &connection,
        None,
        Some((action, typed, tested)),
    )
    .await
}

/// `DELETE /w/{ws}/settings/connections/{connection}`
pub async fn delete(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, connection)): Path<(String, String)>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let done = async {
        connections::delete(&mut tx, &inside.plain, &connection).await?;
        tx.commit().await.map_err(Error::internal)
    }
    .await;
    match done {
        Ok(()) => page::go(&inside.visitor, &base(&inside)),
        Err(e) => respond(&e, &inside.visitor),
    }
}

// ---------------------------------------------------------------- the job

/// The handler of [`connections::CALL_JOB`]: one call an automation put in
/// the queue, with the input made in the write. It works on the rows of the
/// call and its connection only and reads the credentials as the owner,
/// which the app role cannot. Tried again only when the other side did not
/// answer at all; an answer is final, and a non-2xx answer fails the call.
pub fn call_job(
    outbound: Arc<Outbound>,
    key: Option<Arc<Key>>,
) -> impl Fn(Job, Context) -> Pin<Box<dyn Future<Output = JobOutcome> + Send>> + Send + Sync + 'static
{
    move |job, ctx| {
        let outbound = outbound.clone();
        let key = key.clone();
        Box::pin(async move { call(&outbound, key.as_deref(), job, ctx).await })
    }
}

async fn call(outbound: &Outbound, key: Option<&Key>, job: Job, ctx: Context) -> JobOutcome {
    let Some(id) = job.payload["call"].as_i64() else {
        return Err(Failure::permanent("the payload names no call"));
    };
    let owner = ctx.db.owner();
    type Row = (
        i64,
        i64,
        String,
        Option<Value>,
        String,
        Value,
        Option<String>,
    );
    let found: Option<Row> = sqlx::query_as(
        "SELECT c.workspace_id, c.connection_id, c.action, c.input, c.state, k.definition, k.credentials \
         FROM meta.connection_call c JOIN meta.connection k ON k.id = c.connection_id WHERE c.id = $1",
    )
    .bind(id)
    .fetch_optional(owner)
    .await
    .map_err(Failure::retry)?;
    // Deleted with its connection, or made by an earlier run.
    let Some((workspace, connection, action, input, state, def, sealed)) = found else {
        return Ok(());
    };
    if state != "waiting" {
        return Ok(());
    }
    let def: ConnectionDef = serde_json::from_value(def)
        .map_err(|_| Failure::permanent("the definition of the connection does not read"))?;
    let secret = match (sealed, key) {
        (Some(sealed), Some(key)) => {
            key.open(&connections::purpose(workspace, connection), &sealed)
        }
        _ => None,
    };
    let answer = no50kyear_script::connector::invoke(
        outbound,
        &def,
        secret.as_deref(),
        &action,
        &input.unwrap_or(Value::Null),
    )
    .await;
    let last = job.attempt >= job.max_attempts;
    let (outcome, result): (Outcome, JobOutcome) = match &answer {
        Ok(a) => {
            let outcome = Outcome {
                status: Some(i32::from(a.status)),
                error: None,
                duration_ms: Some(a.duration_ms),
            };
            let result = if a.ok() {
                Ok(())
            } else {
                Err(Failure::permanent(format!(
                    "the other side answered {}",
                    a.status
                )))
            };
            (outcome, result)
        }
        // No answer at all: tried again while attempts are left.
        Err(e) if e.code == "script.http_failed" && !last => {
            return Err(Failure::retry(e.code));
        }
        Err(e) => (
            Outcome {
                status: None,
                error: Some(e.code.to_string()),
                duration_ms: None,
            },
            Err(Failure::permanent(e.code)),
        ),
    };
    let ok = outcome.ok();
    sqlx::query(
        "UPDATE meta.connection_call SET state = CASE WHEN $2 THEN 'done' ELSE 'failed' END, \
                status = $3, error = $4, duration_ms = $5, done_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(ok)
    .bind(outcome.status)
    .bind(&outcome.error)
    .bind(outcome.duration_ms)
    .execute(owner)
    .await
    .map_err(Failure::retry)?;
    sqlx::query(
        "UPDATE meta.connection SET status = CASE WHEN $2 THEN 'ok' ELSE 'failed' END, \
                last_error = CASE WHEN $2 THEN NULL ELSE left($3, 500) END, last_used_at = now() WHERE id = $1",
    )
    .bind(connection)
    .bind(ok)
    .bind(outcome.problem())
    .execute(owner)
    .await
    .map_err(Failure::retry)?;
    // The newest calls are kept, as `meta.connection_used` keeps them.
    sqlx::query(
        "DELETE FROM meta.connection_call WHERE connection_id = $1 AND id < \
         (SELECT min(id) FROM (SELECT id FROM meta.connection_call WHERE connection_id = $1 ORDER BY id DESC LIMIT 1000) newest)",
    )
    .bind(connection)
    .execute(owner)
    .await
    .map_err(Failure::retry)?;
    result
}
