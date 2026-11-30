// SPDX-License-Identifier: MIT OR Apache-2.0

//! The inbound webhooks of a table (plan 6.4c): `…/t/{table}/inbound`, for
//! administrators — the list, a new one with its secret shown once, and
//! each with its address, what it does (for each field the place in the
//! JSON it is taken from), a new secret, deletion and its latest calls.
//! The calls themselves are `no50kyear-api::inbound`.

use super::*;
use no50kyear_records::Records;
use no50kyear_records::inbound::{Call, Inbound, InboundDef};
use std::collections::BTreeMap;

const CALLS_SHOWN: i64 = 50;

fn given<'p>(pairs: &'p [(String, String)], name: &str) -> &'p str {
    pairs
        .iter()
        .find(|(n, _)| n == name)
        .map_or("", |(_, v)| v.as_str())
}

/// The definition as the form has it.
fn def_of(pairs: &[(String, String)]) -> InboundDef {
    let map: BTreeMap<String, String> = pairs
        .iter()
        .filter_map(|(n, v)| Some((n.strip_prefix("map.")?.to_string(), v.trim().to_string())))
        .filter(|(_, v)| !v.is_empty())
        .collect();
    let mode = match given(pairs, "mode") {
        "upsert" => "upsert",
        "script" => "script",
        _ => "create",
    };
    InboundDef {
        mode: mode.to_string(),
        key: (mode == "upsert")
            .then(|| given(pairs, "key").to_string())
            .filter(|k| !k.is_empty()),
        script: (mode == "script")
            .then(|| given(pairs, "script").to_string())
            .filter(|k| !k.is_empty()),
        map: if mode == "script" {
            BTreeMap::new()
        } else {
            map
        },
    }
}

fn address(place: &Place, hook: &str) -> String {
    let app = place
        .inside
        .catalog
        .apps()
        .iter()
        .find(|a| a.id == place.table.app_id)
        .map_or("", |a| a.internal_name.as_str());
    format!("/hooks/{}/{app}/{hook}", place.inside.ws())
}

/// The form of what a hook does: name (when new), mode and key, and the
/// place in the JSON of each field.
fn form(
    place: &Place,
    records: &Records,
    def: &InboundDef,
    enabled: Option<bool>,
    name: &str,
    problems: &Problems,
) -> Markup {
    let l = place.inside.visitor.locale;
    let new = enabled.is_none();
    let target = if new {
        format!("{}/inbound", place.base())
    } else {
        String::new()
    };
    html! {
        (form_start(&place.inside.principal.csrf(), problems))
        @if new {
            (field(&i18n::t(l, "form.name"), "name", "text", name, true, problems))
        }
        label.nx-field {
            span.nx-field-label { (i18n::t(l, "inbound.mode")) }
            select name="mode" {
                option value="create" selected[def.mode != "upsert"] { (i18n::t(l, "inbound.mode_create")) }
                option value="upsert" selected[def.mode == "upsert"] { (i18n::t(l, "inbound.mode_upsert")) }
                option value="script" selected[def.mode == "script"] { (i18n::t(l, "inbound.mode_script")) }
            }
        }
        label.nx-field {
            span.nx-field-label { (i18n::t(l, "automation.script")) }
            select name="script" aria-invalid=[problems.field("script").is_some().then_some("true")] {
                option value="" {}
                @for s in place.inside.catalog.scripts(place.table.app_id).filter(|s| s.kind == "server" && s.published > 0) {
                    option value=(s.internal_name) selected[def.script.as_deref() == Some(s.internal_name.as_str())] { (s.name) }
                }
            }
            @if let Some(problem) = problems.field("script") { span.nx-field-error role="alert" { (problem) } }
        }
        label.nx-field {
            span.nx-field-label { (i18n::t(l, "inbound.key")) }
            select name="key" aria-invalid=[problems.field("key").is_some().then_some("true")] {
                option value="" {}
                @for f in records.import_keys() {
                    option value=(f.internal_name) selected[def.key.as_deref() == Some(f.internal_name.as_str())] { (f.name) }
                }
            }
            @if let Some(problem) = problems.field("key") { span.nx-field-error role="alert" { (problem) } }
        }
        fieldset.nx-view-part {
            legend { (i18n::t(l, "inbound.map")) }
            p.nx-note { (i18n::t(l, "inbound.map_hint")) }
            @if let Some(problem) = problems.field("map") { p.nx-field-error role="alert" { (problem) } }
            @for f in records.importable() {
                label.nx-field {
                    span.nx-field-label { (f.name) }
                    input type="text" name={ "map." (f.internal_name) } placeholder={ "/" (f.internal_name) }
                        value=(def.map.get(&f.internal_name).map_or("", String::as_str)) maxlength="500";
                }
            }
        }
        @if let Some(on) = enabled {
            label.nx-check {
                input type="checkbox" name="enabled" value="1" checked[on];
                span { (i18n::t(l, "inbound.enabled")) }
            }
        }
        @if new {
            button type="submit" hx-post=(target) hx-target="#nx-content" { (i18n::t(l, "form.create")) }
        } @else {
            button type="submit" { (i18n::t(l, "form.save")) }
        }
    }
}

fn list_content(
    place: &Place,
    records: &Records,
    hooks: &[Inbound],
    typed: &[(String, String)],
    problems: &Problems,
) -> Markup {
    let l = place.inside.visitor.locale;
    let base = format!("{}/inbound", place.base());
    html! {
        h1 { (i18n::t_with(l, "inbound.title", &[("table", place.table.name.clone())])) }
        p.nx-note { (i18n::t(l, "inbound.hint")) }
        @if hooks.is_empty() {
            p.nx-empty { (i18n::t(l, "inbound.none")) }
        }
        @for hook in hooks {
            div.nx-row data-inbound=(hook.internal_name) {
                a.nx-row-name href={ (base) "/" (hook.internal_name) } { (hook.name) }
                code { (address(place, &hook.internal_name)) }
                @if !hook.enabled { span.nx-tag { (i18n::t(l, "automation.off")) } }
            }
        }
        form.nx-form method="post" action=(base) {
            h2 { (i18n::t(l, "inbound.new")) }
            (form(place, records, &def_of(typed), None, given(typed, "name"), problems))
        }
    }
}

fn outcome_text(l: Locale, call: &Call) -> String {
    let label = match call.outcome.as_str() {
        "created" => i18n::t(l, "inbound.created"),
        "changed" => i18n::t(l, "inbound.changed"),
        "unchanged" => i18n::t(l, "inbound.unchanged"),
        "ran" => i18n::t(l, "inbound.ran"),
        _ => i18n::t(l, "inbound.refused"),
    };
    match &call.code {
        Some(code) => {
            let params: Vec<(&str, String)> = call
                .params
                .iter()
                .map(|(k, v)| (k.as_str(), v.clone()))
                .collect();
            let why =
                i18n::message(l, &format!("error.{code}"), &params).unwrap_or_else(|| code.clone());
            let field = call
                .params
                .iter()
                .find(|(k, _)| k == "field")
                .map(|(_, f)| format!("{f}: "))
                .unwrap_or_default();
            format!("{label} — {field}{why}")
        }
        None => label,
    }
}

fn hook_content(
    place: &Place,
    records: &Records,
    hook: &Inbound,
    calls: &[Call],
    secret: Option<&str>,
    problems: &Problems,
) -> Markup {
    let l = place.inside.visitor.locale;
    let zone = zone(place.inside);
    let here = format!("{}/inbound/{}", place.base(), hook.internal_name);
    html! {
        h1 { (hook.name) }
        p { a href={ (place.base()) "/inbound" } { (i18n::t_with(l, "inbound.title", &[("table", place.table.name.clone())])) } }
        p { (i18n::t(l, "inbound.address")) " " code #nx-inbound-address { (address(place, &hook.internal_name)) } }
        @if let Some(secret) = secret {
            div.nx-message-ok role="status" #nx-inbound-secret {
                p { (i18n::t(l, "inbound.secret_made")) }
                p { code { (secret) } }
            }
        }
        p.nx-note { (i18n::t(l, "inbound.how")) }
        form.nx-form hx-put=(here) hx-target="#nx-content" {
            (form(place, records, &hook.def, Some(hook.enabled), &hook.name, problems))
        }
        form.nx-inline method="post" action={ (here) "/secret" } hx-post={ (here) "/secret" } hx-target="#nx-content"
            hx-confirm=(i18n::t(l, "inbound.renew_confirm")) {
            input type="hidden" name=(crate::session::CSRF_FIELD) value=(place.inside.principal.csrf());
            button type="submit" { (i18n::t(l, "webhook.renew")) }
        }
        form.nx-inline.nx-inline-next hx-delete=(here) hx-confirm=(i18n::t(l, "inbound.delete_confirm")) {
            button.nx-danger type="submit" { (i18n::t(l, "inbound.delete")) }
        }
        h2 { (i18n::t(l, "inbound.calls")) }
        @if calls.is_empty() {
            p.nx-empty { (i18n::t(l, "inbound.no_calls")) }
        }
        ol.nx-inbound-calls {
            @for call in calls {
                li data-outcome=(call.outcome) { (format::instant(l, call.received_at, zone)) " · " (outcome_text(l, call)) }
            }
        }
    }
}

async fn open<'c>(
    state: &AppState,
    place: &Place<'c>,
) -> Result<(sqlx::Transaction<'static, sqlx::Postgres>, Records<'c>), no50kyear_core::Error> {
    let mut tx = place.inside.principal.begin(&state.db).await?;
    let records = Records::open(&mut tx, &place.inside.plain, &place.table.internal_name).await?;
    Ok((tx, records))
}

/// `GET …/inbound`
pub async fn list(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): Path<(String, String, String)>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    show_list(&state, &place, &[], None).await
}

async fn show_list(
    state: &AppState,
    place: &Place<'_>,
    typed: &[(String, String)],
    refused: Option<&no50kyear_core::Error>,
) -> Response {
    let inside = place.inside;
    let l = inside.visitor.locale;
    let read = async {
        let (mut tx, records) = open(state, place).await?;
        let hooks = records.inbound_hooks(&mut tx).await?;
        Ok::<_, no50kyear_core::Error>((records, hooks))
    }
    .await;
    let (records, hooks) = match read {
        Ok(read) => read,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let problems = refused.map_or_else(Problems::none, |e| Problems::of(e, &inside.visitor));
    let body = list_content(place, &records, &hooks, typed, &problems);
    let title = i18n::t_with(l, "inbound.title", &[("table", place.table.name.clone())]);
    match refused {
        Some(e) => page::form_again(e, &inside.visitor, &inside.principal, &title, body),
        None => inside.page(&title, None, body, None),
    }
}

async fn show_hook(
    state: &AppState,
    place: &Place<'_>,
    hook: &str,
    secret: Option<&str>,
    refused: Option<&no50kyear_core::Error>,
) -> Response {
    let inside = place.inside;
    let read = async {
        let (mut tx, records) = open(state, place).await?;
        let found = records.inbound_hook(&mut tx, hook).await?;
        let calls = records.inbound_calls(&mut tx, hook, CALLS_SHOWN).await?;
        Ok::<_, no50kyear_core::Error>((records, found, calls))
    }
    .await;
    let (records, found, calls) = match read {
        Ok(read) => read,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let problems = refused.map_or_else(Problems::none, |e| Problems::of(e, &inside.visitor));
    let body = hook_content(place, &records, &found, &calls, secret, &problems);
    match refused {
        Some(e) => page::form_again(e, &inside.visitor, &inside.principal, &found.name, body),
        None => inside.page(&found.name, None, body, None),
    }
}

/// `POST …/inbound` — made; its page with the secret, shown once.
pub async fn create(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): Path<(String, String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    let made = async {
        let (mut tx, records) = open(&state, &place).await?;
        let made = records
            .create_inbound(&mut tx, given(&pairs, "name"), &def_of(&pairs))
            .await?;
        tx.commit().await.map_err(no50kyear_core::Error::internal)?;
        Ok::<_, no50kyear_core::Error>(made)
    }
    .await;
    match made {
        Ok((hook, secret)) => show_hook(&state, &place, &hook, Some(&secret), None).await,
        Err(e) if Problems::belongs_in_form(&e) => {
            show_list(&state, &place, &pairs, Some(&e)).await
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// `GET …/inbound/{hook}`
pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, hook)): Path<(String, String, String, String)>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    show_hook(&state, &place, &hook, None, None).await
}

/// `PUT …/inbound/{hook}` — what it does, and whether it is on.
pub async fn save(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, hook)): Path<(String, String, String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    let saved = async {
        let (mut tx, records) = open(&state, &place).await?;
        records
            .update_inbound(
                &mut tx,
                &hook,
                &def_of(&pairs),
                !given(&pairs, "enabled").is_empty(),
            )
            .await?;
        tx.commit().await.map_err(no50kyear_core::Error::internal)
    }
    .await;
    match saved {
        Ok(()) => page::go(&inside.visitor, &format!("{}/inbound/{hook}", place.base())),
        Err(e) if Problems::belongs_in_form(&e) => {
            show_hook(&state, &place, &hook, None, Some(&e)).await
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// `POST …/inbound/{hook}/secret` — a new secret, shown once.
pub async fn renew(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, hook)): Path<(String, String, String, String)>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    let renewed = async {
        let (mut tx, records) = open(&state, &place).await?;
        let secret = records.renew_inbound(&mut tx, &hook).await?;
        tx.commit().await.map_err(no50kyear_core::Error::internal)?;
        Ok::<_, no50kyear_core::Error>(secret)
    }
    .await;
    match renewed {
        Ok(secret) => show_hook(&state, &place, &hook, Some(&secret), None).await,
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// `DELETE …/inbound/{hook}`
pub async fn delete(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, hook)): Path<(String, String, String, String)>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    let gone = async {
        let (mut tx, records) = open(&state, &place).await?;
        records.delete_inbound(&mut tx, &hook).await?;
        tx.commit().await.map_err(no50kyear_core::Error::internal)
    }
    .await;
    match gone {
        Ok(()) => page::go(&inside.visitor, &format!("{}/inbound", place.base())),
        Err(e) => respond(&e, &inside.visitor),
    }
}
