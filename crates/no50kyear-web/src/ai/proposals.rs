// SPDX-License-Identifier: MIT OR Apache-2.0

//! Tables and fields proposed by the language model (plan 5.9 b, PROGRESS
//! Q164): an administrator describes what the app should hold, the model
//! answers a proposal (`no50kyear_ddl::proposal`, data — never SQL), the
//! engine checks every item as it would the builder's own, and the page
//! shows it to pick from; what is picked is made in one batch. With the
//! workspace's “apply without review” on, a proposal the engine takes as a
//! whole is made at once.

use std::collections::BTreeSet;

use axum::extract::{Path, State};
use axum::response::Response;
use maud::{Markup, html};
use no50kyear_core::catalog::{App, FieldType, TableState, WorkspaceCatalog};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n;
use no50kyear_ddl::proposal::{self, Checked, FieldDef, Proposal};
use no50kyear_records::ai::{PROMPT_MAX, Purpose};
use no50kyear_script::ai::Message;

use crate::error::respond;
use crate::page;
use crate::session::{AppState, SessionTx};
use crate::table::type_label;
use crate::workspace::Inside;

/// The field types a proposal may use: those whose settings the builder
/// can fill in afterwards without data the model cannot know.
const TYPES: &[FieldType] = &[
    FieldType::Text,
    FieldType::Multiline,
    FieldType::RichText,
    FieldType::Number,
    FieldType::Bool,
    FieldType::Date,
    FieldType::Time,
    FieldType::Datetime,
    FieldType::Duration,
    FieldType::Appointment,
    FieldType::Choice,
    FieldType::MultiChoice,
    FieldType::Email,
    FieldType::Phone,
    FieldType::Url,
    FieldType::User,
    FieldType::LinkOne,
    FieldType::LinkMany,
    FieldType::File,
    FieldType::Files,
    FieldType::Location,
    FieldType::Color,
];

fn given<'p>(pairs: &'p [(String, String)], name: &str) -> &'p str {
    pairs
        .iter()
        .find(|(k, _)| k == name)
        .map_or("", |(_, v)| v.as_str())
}

fn address(ws: i64, app: &str) -> String {
    format!("/w/{ws}/a/{app}/ai/structure")
}

/// What the model is told: the format, the types, the tables there are
/// (names and types only — no records).
fn instructions(catalog: &WorkspaceCatalog, app: &App) -> String {
    let types: Vec<&str> = TYPES.iter().map(|t| t.as_str()).collect();
    let mut there = String::new();
    for table in catalog
        .tables()
        .iter()
        .filter(|t| t.state == TableState::Active)
    {
        let of_app = if table.app_id == app.id {
            " (this app)"
        } else {
            ""
        };
        there.push_str(&format!(
            "- {} (internal name {}){of_app}: ",
            table.name, table.internal_name
        ));
        let fields: Vec<String> = table
            .active_fields()
            .map(|f| format!("{} [{}]", f.name, f.ty.as_str()))
            .collect();
        there.push_str(&fields.join(", "));
        there.push('\n');
    }
    if there.is_empty() {
        there.push_str("(none)\n");
    }
    format!(
        "You design tables of a relational database for a low-code application. \
         Answer with one JSON object and nothing else, of this form:\n\
         {{\"tables\": [{{\"name\": \"Suppliers\", \"fields\": [{{\"name\": \"Name\", \"type\": \"text\", \"required\": true}}, \
         {{\"name\": \"Rating\", \"type\": \"choice\", \"options\": [\"A\", \"B\", \"C\"]}}]}}], \
         \"fields\": [{{\"table\": \"items\", \"name\": \"Supplier\", \"type\": \"link_one\", \"link\": {{\"table\": \"Suppliers\"}}}}]}}\n\
         \"tables\" are new tables with their fields; \"fields\" are new fields of tables that exist already \
         (\"table\" is their internal name). Field types: {}. A link_one field links each record to one record of \
         \"link.table\" (a new table by its name, or one that exists by its internal name); the other table gets the \
         list of records that link to it by itself, so do not add that side. link_many with \"many_to_many\": true \
         links many to many. Choice fields need \"options\". Every table gets an id, creation and change times by \
         itself: do not add them. Do not repeat fields or tables that exist. Use the language of the request for names.\n\
         The tables there are:\n{there}",
        types.join(", ")
    )
}

fn form(inside: &Inside, app: &str, prompt: &str) -> Markup {
    let l = inside.visitor.locale;
    let action = address(inside.ws(), app);
    html! {
        form.nx-form #nx-ai-structure hx-post=(action) hx-target="#nx-content" {
            input type="hidden" name="_csrf" value=(inside.principal.csrf());
            label.nx-field {
                span.nx-field-label { (i18n::t(l, "ai.structure_prompt")) }
                textarea name="prompt" rows="4" maxlength=(PROMPT_MAX) required {
                    (prompt)
                }
            }
            p.nx-note { (i18n::t(l, "ai.structure_hint")) }
            button type="submit" { (i18n::t(l, "ai.propose")) }
        }
    }
}

fn opened<'i>(inside: &'i Inside, app: &str) -> Result<&'i App, Box<Response>> {
    let app = inside.app(app)?;
    if !inside.admin() {
        return Err(Box::new(inside.forbidden()));
    }
    Ok(app)
}

/// `GET /w/{ws}/a/{app}/ai/structure`
pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app)): Path<(String, String)>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    let found = match opened(&inside, &app) {
        Ok(found) => found,
        Err(answer) => return *answer,
    };
    let l = inside.visitor.locale;
    let content = html! {
        h1 { (i18n::t(l, "ai.structure_title")) " · " (inside.label(found)) }
        (form(&inside, &app, ""))
    };
    inside.page(&i18n::t(l, "ai.structure_title"), Some(&app), content, None)
}

fn field_line(l: i18n::Locale, f: &FieldDef) -> Markup {
    html! {
        (f.name) " · "
        @match FieldType::parse(&f.ty) {
            Some(ty) => (type_label(l, ty)),
            None => (f.ty),
        }
        @if f.required { " · " (i18n::t(l, "field.required")) }
        @if !f.options.is_empty() { " (" (f.options.join("; ")) ")" }
        @if let Some(link) = &f.link { " → " (link.table) }
    }
}

fn item(l: i18n::Locale, inside: &Inside, checked: &[Checked], key: &str, line: Markup) -> Markup {
    let problem = checked
        .iter()
        .find(|c| c.key == key)
        .and_then(|c| c.problem.as_ref());
    html! {
        label.nx-check data-item=(key) data-ok=(problem.is_none()) {
            input type="checkbox" name="pick" value=(key) checked[problem.is_none()];
            " " (line)
        }
        @if let Some(e) = problem {
            p.nx-field-error { (crate::error::message(e, l, &inside.visitor.request_id)) }
        }
    }
}

fn preview(
    inside: &Inside,
    app: &str,
    prompt: &str,
    proposal: &Proposal,
    checked: &[Checked],
) -> Markup {
    let l = inside.visitor.locale;
    let action = format!("{}/apply", address(inside.ws(), app));
    html! {
        form.nx-form #nx-ai-proposal hx-post=(action) hx-target="#nx-content" {
            input type="hidden" name="_csrf" value=(inside.principal.csrf());
            input type="hidden" name="proposal" value=(proposal.to_json());
            input type="hidden" name="prompt" value=(prompt);
            h2 { (i18n::t(l, "ai.proposal")) }
            p.nx-note { (i18n::t(l, "ai.proposal_hint")) }
            @for (i, t) in proposal.tables.iter().enumerate() {
                fieldset.nx-ai-table {
                    legend { (item(l, inside, checked, &format!("t{i}"), html! { strong { (t.name) } " · " (i18n::t(l, "ai.new_table")) })) }
                    @for (j, f) in t.fields.iter().enumerate() {
                        (item(l, inside, checked, &format!("t{i}.{j}"), field_line(l, f)))
                    }
                }
            }
            @if !proposal.fields.is_empty() {
                fieldset.nx-ai-table {
                    legend { (i18n::t(l, "ai.new_fields")) }
                    @for (k, f) in proposal.fields.iter().enumerate() {
                        (item(l, inside, checked, &format!("f{k}"), html! { (f.table) ": " (field_line(l, &f.field)) }))
                    }
                }
            }
            button type="submit" { (i18n::t(l, "ai.apply")) }
        }
    }
}

fn existing(catalog: &WorkspaceCatalog) -> Vec<(String, String)> {
    catalog
        .tables()
        .iter()
        .filter(|t| t.state == TableState::Active)
        .map(|t| (t.internal_name.clone(), t.name.clone()))
        .collect()
}

/// `POST /w/{ws}/a/{app}/ai/structure` — asks for a proposal and shows it.
pub async fn propose(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app)): Path<(String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let (inside, tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let found = match opened(&inside, &app) {
        Ok(found) => found.clone(),
        Err(answer) => return *answer,
    };
    let l = inside.visitor.locale;
    let prompt: String = given(&pairs, "prompt")
        .trim()
        .chars()
        .take(PROMPT_MAX)
        .collect();
    if prompt.is_empty() {
        return respond(
            &Error::new(ErrorKind::BadRequest, "ai.prompt_needed"),
            &inside.visitor,
        );
    }
    let messages = [
        Message::system(instructions(&inside.plain, &found)),
        Message::user(prompt.clone()),
    ];
    let answer = match super::ask(
        &state,
        &inside,
        tx,
        Purpose::Structure,
        &prompt,
        &messages,
        true,
    )
    .await
    {
        Ok(answer) => answer,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let proposal = match Proposal::parse(&answer) {
        Ok(proposal) => proposal,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let existing = existing(&inside.plain);
    let checked = match proposal::check(
        &state.db,
        &inside.principal,
        inside.ws(),
        &app,
        &proposal,
        &existing,
    )
    .await
    {
        Ok(checked) => checked,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let auto = inside.membership.workspace.settings.ai.auto_apply;
    if auto && checked.iter().all(|c| c.problem.is_none()) {
        let all: BTreeSet<String> = proposal.keys().into_iter().collect();
        return match proposal::apply(
            &state.db,
            &inside.principal,
            inside.ws(),
            &app,
            &proposal,
            &all,
            &existing,
        )
        .await
        {
            Ok(_) => page::go(&inside.visitor, &format!("/w/{}/a/{app}", inside.ws())),
            Err(e) => respond(&e, &inside.visitor),
        };
    }
    let content = html! {
        h1 { (i18n::t(l, "ai.structure_title")) " · " (inside.label(&found)) }
        (form(&inside, &app, &prompt))
        (preview(&inside, &app, &prompt, &proposal, &checked))
    };
    inside.page(&i18n::t(l, "ai.structure_title"), Some(&app), content, None)
}

/// `POST /w/{ws}/a/{app}/ai/structure/apply` — makes what was picked.
pub async fn apply(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app)): Path<(String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let (inside, tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    drop(tx);
    if let Err(answer) = opened(&inside, &app) {
        return *answer;
    }
    let proposal = match Proposal::parse(given(&pairs, "proposal")) {
        Ok(proposal) => proposal,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let picked: BTreeSet<String> = pairs
        .iter()
        .filter(|(k, _)| k == "pick")
        .map(|(_, v)| v.clone())
        .collect();
    if picked.is_empty() {
        return respond(
            &Error::new(ErrorKind::BadRequest, "ai.nothing_picked"),
            &inside.visitor,
        );
    }
    let existing = existing(&inside.plain);
    match proposal::apply(
        &state.db,
        &inside.principal,
        inside.ws(),
        &app,
        &proposal,
        &picked,
        &existing,
    )
    .await
    {
        Ok(_) => page::go(&inside.visitor, &format!("/w/{}/a/{app}", inside.ws())),
        Err(e) => respond(&e, &inside.visitor),
    }
}
