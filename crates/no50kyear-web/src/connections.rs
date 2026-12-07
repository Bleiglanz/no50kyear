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
use no50kyear_core::connection::{ActionDef, Auth, ConnectionDef, Method, Paging};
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
    let unnamed: Vec<(&str, String)> = ["name", "action", "connection", "url", "status", "path"]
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

/// An action as saved or as typed: what reads a list is `reads` (empty:
/// one answer; otherwise the kind of paging) with its records path and
/// the parameters of its pages.
#[derive(Clone, Default)]
struct ActionRow {
    name: String,
    method: String,
    path: String,
    reads: String,
    records: String,
    param: String,
    size_param: String,
    size: String,
    next: String,
}

impl ActionRow {
    fn of(a: &ActionDef) -> ActionRow {
        let mut row = ActionRow {
            name: a.name.clone(),
            method: a.method.as_str().to_string(),
            path: a.path.clone(),
            reads: if a.records.is_some() {
                a.paging.kind().to_string()
            } else {
                String::new()
            },
            records: a.records.clone().unwrap_or_default(),
            ..ActionRow::default()
        };
        match &a.paging {
            Paging::None | Paging::Link => {}
            Paging::Page {
                param,
                size_param,
                size,
            } => {
                row.param = param.clone();
                row.size_param = size_param.clone().unwrap_or_default();
                row.size = size.map(|s| s.to_string()).unwrap_or_default();
            }
            Paging::Offset {
                param,
                limit_param,
                limit,
            } => {
                row.param = param.clone();
                row.size_param = limit_param.clone();
                row.size = limit.to_string();
            }
            Paging::Cursor { param, next } => {
                row.param = param.clone();
                row.next = next.clone();
            }
        }
        row
    }

    fn def(&self) -> ActionDef {
        let or = |text: &str, default: &str| {
            if text.is_empty() {
                default.to_string()
            } else {
                text.to_string()
            }
        };
        // A size that is no number is kept as 0, which the check refuses.
        let size = |text: &str| text.parse::<u32>().unwrap_or(0);
        let paging = match self.reads.as_str() {
            "page" => Paging::Page {
                param: or(&self.param, "page"),
                size_param: (!self.size_param.is_empty()).then(|| self.size_param.clone()),
                size: (!self.size.is_empty()).then(|| size(&self.size)),
            },
            "offset" => Paging::Offset {
                param: or(&self.param, "offset"),
                limit_param: or(&self.size_param, "limit"),
                limit: if self.size.is_empty() {
                    100
                } else {
                    size(&self.size)
                },
            },
            "cursor" => Paging::Cursor {
                param: or(&self.param, "cursor"),
                next: self.next.clone(),
            },
            "link" => Paging::Link,
            _ => Paging::None,
        };
        ActionDef {
            name: self.name.clone(),
            method: Method::parse(&self.method).unwrap_or(Method::Get),
            path: self.path.clone(),
            records: (!self.reads.is_empty()).then(|| self.records.clone()),
            paging,
        }
    }
}

/// The settings form as saved or as typed.
struct Draft {
    name: String,
    base_url: String,
    auth: String,
    header: String,
    user: String,
    token_url: String,
    client_id: String,
    scope: String,
    timeout: String,
    actions: Vec<ActionRow>,
    roles: Option<Vec<String>>,
}

impl Draft {
    fn of(s: &Summary) -> Draft {
        let c = &s.connection;
        let mut draft = Draft {
            name: c.name.clone(),
            base_url: c.def.base_url.clone(),
            auth: c.def.auth.kind().to_string(),
            header: String::new(),
            user: String::new(),
            token_url: String::new(),
            client_id: String::new(),
            scope: String::new(),
            timeout: c.def.timeout_s.map(|t| t.to_string()).unwrap_or_default(),
            actions: c.def.actions.iter().map(ActionRow::of).collect(),
            roles: c.roles.clone(),
        };
        match &c.def.auth {
            Auth::Header { name } => draft.header = name.clone(),
            Auth::Basic { user } => draft.user = user.clone(),
            Auth::OAuth2 {
                token_url,
                client_id,
                scope,
            } => {
                draft.token_url = token_url.clone();
                draft.client_id = client_id.clone();
                draft.scope = scope.clone();
            }
            Auth::None | Auth::Bearer => {}
        }
        draft
    }

    fn typed(pairs: &[(String, String)]) -> Draft {
        let mut actions = Vec::new();
        for n in 0.. {
            let name = format!("a.{n}.name");
            if !pairs.iter().any(|(p, _)| *p == name) {
                break;
            }
            let part = |p: &str| given(pairs, &format!("a.{n}.{p}")).trim().to_string();
            actions.push(ActionRow {
                name: part("name"),
                method: part("method"),
                path: part("path"),
                reads: part("reads"),
                records: part("records"),
                param: part("param"),
                size_param: part("size_param"),
                size: part("size"),
                next: part("next"),
            });
        }
        Draft {
            name: given(pairs, "name").to_string(),
            base_url: given(pairs, "base_url").trim().to_string(),
            auth: given(pairs, "auth").to_string(),
            header: given(pairs, "auth_header").trim().to_string(),
            user: given(pairs, "auth_user").trim().to_string(),
            token_url: given(pairs, "auth_token_url").trim().to_string(),
            client_id: given(pairs, "auth_client_id").trim().to_string(),
            scope: given(pairs, "auth_scope").trim().to_string(),
            timeout: given(pairs, "timeout").trim().to_string(),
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
            "oauth2" => Auth::OAuth2 {
                token_url: self.token_url.clone(),
                client_id: self.client_id.clone(),
                scope: self.scope.clone(),
            },
            _ => Auth::None,
        };
        // A time that is no number is kept as 0, which the check refuses.
        let timeout_s = (!self.timeout.is_empty()).then(|| self.timeout.parse().unwrap_or(0));
        ConnectionDef {
            base_url: self.base_url.clone(),
            auth,
            actions: self
                .actions
                .iter()
                .filter(|a| !a.name.is_empty())
                .map(ActionRow::def)
                .collect(),
            timeout_s,
        }
    }
}

/// What a test call came to.
enum Tested {
    Answer {
        status: u16,
        body: Value,
    },
    Page {
        status: u16,
        records: Vec<Value>,
        next: Option<Value>,
    },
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
    let reads = [
        ("", i18n::t(l, "connection.reads_single")),
        ("none", i18n::t(l, "connection.reads_none")),
        ("page", i18n::t(l, "connection.reads_page")),
        ("offset", i18n::t(l, "connection.reads_offset")),
        ("cursor", i18n::t(l, "connection.reads_cursor")),
        ("link", i18n::t(l, "connection.reads_link")),
    ];
    let rows = draft.actions.iter().cloned().chain(std::iter::repeat_n(
        ActionRow {
            method: "GET".into(),
            ..ActionRow::default()
        },
        NEW_ACTION_ROWS,
    ));
    let error = |name: &str| {
        html! {
            @if let Some(p) = problems.field(name) { span.nx-field-error role="alert" { (p) } }
        }
    };
    let text = |name: String, value: &str, label: String| {
        html! {
            label.nx-field {
                span.nx-field-label { (label) }
                input type="text" name=(name) value=(value)
                    aria-invalid=[problems.field(&name).map(|_| "true")];
                (error(&name))
            }
        }
    };
    html! {
        table.nx-table.nx-connection-actions {
            thead { tr {
                th { (i18n::t(l, "connection.action_name")) }
                th { (i18n::t(l, "connection.method")) }
                th { (i18n::t(l, "connection.path")) }
            } }
            @for (n, a) in rows.enumerate() {
                @let name_field = format!("a.{n}.name");
                @let method_field = format!("a.{n}.method");
                @let path_field = format!("a.{n}.path");
                @let paging_field = format!("a.{n}.paging");
                tbody data-action=(n) {
                    tr {
                        td {
                            input type="text" name=(name_field) value=(a.name)
                                aria-label=(i18n::t(l, "connection.action_name"))
                                aria-invalid=[problems.field(&name_field).map(|_| "true")];
                            (error(&name_field))
                        }
                        td {
                            select name=(method_field) aria-label=(i18n::t(l, "connection.method")) {
                                @for m in &methods {
                                    option value=(m) selected[*m == a.method] { (m) }
                                }
                            }
                            (error(&method_field))
                        }
                        td {
                            input type="text" name=(path_field) value=(a.path) placeholder="/items/{id}"
                                aria-label=(i18n::t(l, "connection.path"))
                                aria-invalid=[problems.field(&path_field).map(|_| "true")];
                            (error(&path_field))
                        }
                    }
                    tr.nx-connection-list {
                        td colspan="3" {
                            details open[!a.reads.is_empty() || problems.field(&paging_field).is_some() || problems.field(&format!("a.{n}.records")).is_some()] {
                                summary { (i18n::t(l, "connection.reads")) ": " (reads.iter().find(|(v, _)| *v == a.reads).map_or("", |(_, t)| t.as_str())) }
                                label.nx-field {
                                    span.nx-field-label { (i18n::t(l, "connection.reads")) }
                                    select name={ "a." (n) ".reads" } {
                                        @for (value, label) in &reads {
                                            option value=(value) selected[*value == a.reads] { (label) }
                                        }
                                    }
                                }
                                (text(format!("a.{n}.records"), &a.records, i18n::t(l, "connection.records_path")))
                                (text(format!("a.{n}.param"), &a.param, i18n::t(l, "connection.page_param")))
                                (text(format!("a.{n}.size_param"), &a.size_param, i18n::t(l, "connection.size_param")))
                                (text(format!("a.{n}.size"), &a.size, i18n::t(l, "connection.page_size")))
                                (text(format!("a.{n}.next"), &a.next, i18n::t(l, "connection.next_path")))
                                (error(&paging_field))
                            }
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
                    th { (i18n::t(l, "connection.request")) }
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
                            td {
                                @if let Some(request) = &c.request { code { (request) } }
                                @if let Some(answer) = c.answer.as_deref().filter(|a| !a.is_empty()) {
                                    details {
                                        summary { (i18n::t(l, "connection.answer")) }
                                        pre { (answer) }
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
        ("oauth2", i18n::t(l, "connection.auth_oauth2")),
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
                p.nx-note { (i18n::t(l, "connection.oauth2_hint")) }
                (field(&i18n::t(l, "connection.auth_token_url"), "auth_token_url", "url", &d.token_url, false, problems))
                @if !d.token_url.is_empty() { (allowed_note(state, l, &d.token_url)) }
                (field(&i18n::t(l, "connection.auth_client_id"), "auth_client_id", "text", &d.client_id, false, problems))
                (field(&i18n::t(l, "connection.auth_scope"), "auth_scope", "text", &d.scope, false, problems))
            }
            (field(&i18n::t(l, "connection.timeout"), "timeout", "number", &d.timeout, false, problems))
            fieldset.nx-view-part {
                legend { (i18n::t(l, "connection.actions")) }
                p.nx-note { (i18n::t(l, "connection.actions_hint")) }
                p.nx-note { (i18n::t(l, "connection.list_hint")) }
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
                            Tested::Page { status, records, next } => {
                                p { (i18n::t_with(l, "connection.read_count", &[
                                    ("count", format::integer(l, records.len() as i64)),
                                    ("status", status.to_string()),
                                ])) }
                                pre { (serde_json::to_string_pretty(records).unwrap_or_default()) }
                                @match next {
                                    Some(next) => button type="submit" name="cursor" value=(next.to_string()) { (i18n::t(l, "connection.next_page")) },
                                    None => p.nx-note { (i18n::t(l, "connection.last_page")) },
                                }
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
    // A list is read a page at a time, from the cursor the last page gave.
    let reads = prepared
        .def
        .action(&action)
        .is_some_and(|a| a.records.is_some());
    let cursor: Option<Value> = match given(&pairs, "cursor") {
        "" => None,
        text => Some(serde_json::from_str(text).unwrap_or(Value::Null)),
    };
    let tested = match input {
        Err(()) => Tested::Refused(code_text(l, "connection.input_not_valid")),
        Ok(input) => {
            let (trace, answer) = if reads {
                let (trace, page) = no50kyear_script::connector::read_page(
                    &state.outbound,
                    &prepared.def,
                    prepared.secret.as_deref(),
                    &action,
                    &input,
                    cursor.as_ref(),
                )
                .await;
                (
                    trace,
                    page.map(|p| Tested::Page {
                        status: p.status,
                        records: p.records,
                        next: p.next,
                    }),
                )
            } else {
                let (trace, answer) = no50kyear_script::connector::invoke(
                    &state.outbound,
                    &prepared.def,
                    prepared.secret.as_deref(),
                    &action,
                    &input,
                )
                .await;
                (
                    trace,
                    answer.map(|a| Tested::Answer {
                        status: a.status,
                        body: a.body,
                    }),
                )
            };
            let outcome = Outcome::of(&trace, answer.as_ref().err());
            let logged = async {
                let mut tx = inside.principal.begin(&state.db).await?;
                connections::logged(&mut tx, &prepared, &action, "test", &outcome).await?;
                tx.commit().await.map_err(Error::internal)
            }
            .await;
            if let Err(e) = logged {
                return respond(&e, &inside.visitor);
            }
            answer.unwrap_or_else(|e| {
                Tested::Refused(crate::error::message(&e, l, &inside.visitor.request_id))
            })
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
    let (trace, answer) = no50kyear_script::connector::invoke(
        outbound,
        &def,
        secret.as_deref(),
        &action,
        &input.unwrap_or(Value::Null),
    )
    .await;
    let last = job.attempt >= job.max_attempts;
    let outcome = Outcome::of(&trace, answer.as_ref().err());
    let result: JobOutcome = match &answer {
        Ok(a) if a.ok() => Ok(()),
        Ok(a) => Err(Failure::permanent(format!(
            "the other side answered {}",
            a.status
        ))),
        // No answer at all: tried again while attempts are left.
        Err(e) if e.code == "script.http_failed" && !last => {
            return Err(Failure::retry(e.code));
        }
        Err(e) => Err(Failure::permanent(e.code)),
    };
    // A server script's call hands its answer on (release 1.2), as whoever
    // queued it; once, however often this runs.
    if let Some(then) = job.payload.get("then").filter(|t| t.is_object()) {
        let mut handed = match &answer {
            Ok(a) => {
                let size = a.body.to_string().len();
                let fits = size <= no50kyear_records::scripts::ANSWER_MAX;
                serde_json::json!({
                    "ok": a.ok(),
                    "status": a.status,
                    "body": if fits { a.body.clone() } else { Value::Null },
                    "truncated": !fits,
                })
            }
            Err(e) => {
                serde_json::json!({ "ok": false, "status": null, "body": null, "error": e.code })
            }
        };
        handed["call"] = serde_json::json!(id);
        handed["connection"] = job.payload["connection"].clone();
        handed["action"] = serde_json::json!(action);
        let mut tx = ctx.begin().await?;
        no50kyear_jobs::enqueue(
            &mut tx,
            &no50kyear_jobs::NewJob::new(
                Some(workspace),
                no50kyear_records::scripts::ANSWER_JOB,
                serde_json::json!({ "app": then["app"], "script": then["script"], "answer": handed }),
            )
            .key(format!("answer-{id}")),
        )
        .await
        .map_err(Failure::retry)?;
        tx.commit().await.map_err(Failure::retry)?;
    }
    let ok = outcome.ok();
    sqlx::query(
        "UPDATE meta.connection_call SET state = CASE WHEN $2 THEN 'done' ELSE 'failed' END, \
                status = $3, error = $4, duration_ms = $5, request = $6, answer = $7, done_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(ok)
    .bind(outcome.status)
    .bind(&outcome.error)
    .bind(outcome.duration_ms)
    .bind(&outcome.request)
    .bind(&outcome.answer)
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

/// The handler of [`no50kyear_records::scripts::ANSWER_JOB`]: the server
/// script a queued call named runs with what the connection answered, as
/// whoever queued it, in a transaction of its own; a refusal is logged like
/// any other run's.
pub fn answer_job(
    cache: Arc<no50kyear_catalog::CatalogCache>,
) -> impl Fn(Job, Context) -> Pin<Box<dyn Future<Output = JobOutcome> + Send>> + Send + Sync + 'static
{
    move |job, ctx| {
        let cache = cache.clone();
        Box::pin(async move {
            let pool = ctx.db.app.clone();
            no50kyear_records::hooks::logging(pool, answered(&cache, job, ctx)).await
        })
    }
}

async fn answered(cache: &no50kyear_catalog::CatalogCache, job: Job, ctx: Context) -> JobOutcome {
    let Some(workspace) = job.workspace_id else {
        return Err(Failure::permanent("the job names no workspace"));
    };
    let (Some(app), Some(script)) = (job.payload["app"].as_i64(), job.payload["script"].as_str())
    else {
        return Err(Failure::permanent("the payload names no script"));
    };
    let mut tx = ctx.begin().await?;
    let catalog = cache
        .get(&mut tx, workspace)
        .await
        .map_err(|e| Failure::retry(e.code))?;
    let ran = no50kyear_records::scripts::answer(
        &mut tx,
        &catalog,
        app,
        script,
        job.payload["answer"].clone(),
    )
    .await;
    match ran {
        Ok(_) => tx.commit().await.map_err(Failure::retry),
        Err(e) if e.kind == no50kyear_core::error::ErrorKind::Internal => {
            Err(Failure::retry(e.code))
        }
        Err(e) => {
            let message = e
                .params
                .iter()
                .find(|(n, _)| *n == "message")
                .map(|(_, m)| m.to_string());
            Err(Failure::permanent(match message {
                Some(m) => format!("{}: {m}", e.code),
                None => e.code.to_string(),
            }))
        }
    }
}

/// The handler of [`no50kyear_records::scripts::HTTP_JOB`] (release 1.3):
/// the request a server script put in the queue, made with no transaction
/// held through the outbound client (`http.allow`); its answer goes to the
/// script `then`, in a job of its own, as whoever queued it. Tried once: a
/// request is not made twice.
pub fn http_job(
    outbound: Arc<Outbound>,
) -> impl Fn(Job, Context) -> Pin<Box<dyn Future<Output = JobOutcome> + Send>> + Send + Sync + 'static
{
    move |job, ctx| {
        let outbound = outbound.clone();
        Box::pin(async move { requested(&outbound, job, ctx).await })
    }
}

async fn requested(outbound: &Outbound, job: Job, ctx: Context) -> JobOutcome {
    let Some(request) = no50kyear_script::http::Request::from_json(&job.payload["request"]) else {
        return Err(Failure::permanent("the payload holds no request"));
    };
    let url = request.url.clone();
    let mut handed = match outbound.send(request).await {
        Ok(answer) => {
            let headers: serde_json::Map<String, Value> = answer
                .headers
                .into_iter()
                .map(|(name, value)| (name, Value::String(value)))
                .collect();
            let ok = (200..300).contains(&answer.status);
            if answer.body.len() > no50kyear_records::scripts::ANSWER_MAX {
                serde_json::json!({ "ok": ok, "status": answer.status, "headers": headers, "body": null, "truncated": true })
            } else {
                serde_json::json!({ "ok": ok, "status": answer.status, "headers": headers, "body": answer.body })
            }
        }
        Err(e) => {
            serde_json::json!({ "ok": false, "status": null, "headers": {}, "body": null, "error": e.code })
        }
    };
    handed["url"] = Value::String(url);
    let then = &job.payload["then"];
    if then.is_null() {
        return Ok(());
    }
    let answer = no50kyear_jobs::NewJob::new(
        job.workspace_id,
        no50kyear_records::scripts::ANSWER_JOB,
        serde_json::json!({ "app": then["app"], "script": then["script"], "answer": handed }),
    )
    .key(format!("http-{}", job.id));
    // The request is made and this job is not tried again: the hand-over
    // is tried here a few times, and if it never succeeds the job fails
    // with a reason that the jobs page shows, instead of a retry that
    // would never come.
    let mut last = String::new();
    for attempt in 0..3u64 {
        if attempt > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(500 * attempt)).await;
        }
        let handed_over = async {
            let mut tx = ctx.begin().await.map_err(|f| format!("{f:?}"))?;
            no50kyear_jobs::enqueue(&mut tx, &answer)
                .await
                .map_err(|e| e.to_string())?;
            tx.commit().await.map_err(|e| e.to_string())
        }
        .await;
        match handed_over {
            Ok(()) => return Ok(()),
            Err(e) => last = e,
        }
    }
    Err(Failure::permanent(format!(
        "the request was made, but its answer could not be handed to the script `then`: {last}"
    )))
}
