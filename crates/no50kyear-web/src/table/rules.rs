// SPDX-License-Identifier: MIT OR Apache-2.0

//! The permission rules of a table (`…/t/{table}/rules`, ADR 7): for each of
//! read, create, edit and delete the roles that may, and a condition on the
//! record; for edit also a condition the record must meet afterwards.
//!
//! The conditions are made in the filter builder, which leads back here
//! with the condition in the address. So, as with views: what the page
//! shows is what is saved, with what the address says instead, and "save"
//! stores what is shown. Saving is a structure change (`Change::SetRules`):
//! the engine checks the rules and makes the policies from them.

use super::*;
use crate::view::builder::RULE_SLOTS;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use no50kyear_core::catalog::Action;
use no50kyear_ddl::engine::RuleInput;

const ACTIONS: [Action; 4] = [Action::Read, Action::Create, Action::Edit, Action::Delete];

fn sent<'p>(pairs: &'p [(String, String)], name: &str) -> Option<&'p str> {
    pairs
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

fn decode(encoded: &str) -> Result<Option<Value>, Error> {
    if encoded.trim().is_empty() {
        return Ok(None);
    }
    let bad = || Error::new(ErrorKind::BadRequest, "request.not_valid");
    let bytes = URL_SAFE_NO_PAD.decode(encoded.trim()).map_err(|_| bad())?;
    serde_json::from_slice(&bytes).map(Some).map_err(|_| bad())
}

fn encode(condition: Option<&Value>) -> String {
    condition.map_or(String::new(), |c| URL_SAFE_NO_PAD.encode(c.to_string()))
}

/// The action a slot belongs to, and whether it is the condition for afterwards.
fn slot_of(slot: &str) -> (Action, bool) {
    match slot {
        "create" => (Action::Create, false),
        "edit" => (Action::Edit, false),
        "after" => (Action::Edit, true),
        "delete" => (Action::Delete, false),
        _ => (Action::Read, false),
    }
}

/// The condition of a slot as it is saved.
fn saved(place: &Place, slot: &str) -> Option<Value> {
    let (action, after) = slot_of(slot);
    let rule = place.inside.catalog.rule(place.table.id, action)?;
    let stored = if after {
        rule.after_condition.as_ref()
    } else {
        rule.condition.as_ref()
    };
    stored.map(|s| s.expr.clone())
}

/// The condition of a slot as the page shows it: what the address says, else what is saved.
fn shown(place: &Place, query: &[(String, String)], slot: &str) -> Result<Option<Value>, Error> {
    match sent(query, slot) {
        Some(encoded) => decode(encoded),
        None => Ok(saved(place, slot)),
    }
}

fn action_label(l: Locale, action: Action) -> String {
    match action {
        Action::Read => i18n::t(l, "rule.action.read"),
        Action::Create => i18n::t(l, "rule.action.create"),
        Action::Edit => i18n::t(l, "rule.action.edit"),
        Action::Delete => i18n::t(l, "rule.action.delete"),
    }
}

/// What the page needs besides the catalog.
struct Extra {
    roles: Vec<(String, String)>,
    /// The policies as the database has them: (name, read / before, check / after).
    policies: Vec<(String, Option<String>, Option<String>)>,
    /// The read rule makes PostgreSQL read the whole table.
    scans: bool,
}

/// The rules as a form. `ticked` gives the roles of an action that are
/// ticked: the saved ones, or those of a form that was refused.
fn content(
    place: &Place,
    query: &[(String, String)],
    extra: &Extra,
    ticked: &dyn Fn(Action) -> Vec<String>,
    problems: &Problems,
) -> Markup {
    let inside = place.inside;
    let l = inside.visitor.locale;
    let base = place.base();
    let address = format!("{base}/rules");
    // The builder is a page of a view; the table always has one.
    let view = inside
        .catalog
        .views(place.table.id)
        .next()
        .map_or("all", |v| v.internal_name.as_str());
    // The conditions the address holds unsaved, to carry through the builder.
    let carried = |without: &str| -> String {
        RULE_SLOTS
            .iter()
            .filter(|slot| **slot != without)
            .filter_map(|slot| sent(query, slot).map(|v| format!("{slot}={v}")))
            .collect::<Vec<_>>()
            .join("&")
    };
    let condition = |slot: &'static str, label: String| -> Markup {
        let current = shown(place, query, slot).ok().flatten();
        let builder = format!(
            "{base}/v/{view}/filter?to=rules&as={slot}&carry={}&filter={}",
            page::encode(&carried(slot)),
            encode(current.as_ref())
        );
        html! {
            div.nx-rule-condition data-slot=(slot) data-set[current.is_some()] {
                span.nx-field-label { (label) }
                input type="hidden" name={ "cond." (slot) } value=(encode(current.as_ref()));
                span.nx-note {
                    @if current.is_some() { (i18n::t(l, "rule.condition_set")) } @else { (i18n::t(l, "rule.condition_none")) }
                }
                " " a href=(builder) hx-get=(builder) hx-target="#nx-panel" { (i18n::t(l, "rule.condition_edit")) }
                @if current.is_some() {
                    label.nx-check {
                        input type="checkbox" name={ "drop." (slot) } value="1";
                        span { (i18n::t(l, "rule.condition_drop")) }
                    }
                }
            }
        }
    };
    html! {
        h1 { (i18n::t_with(l, "rule.title", &[("table", place.table.name.clone())])) }
        p { a href={ (base) "/fields" } { (i18n::t(l, "field.list")) } }
        p.nx-note { (i18n::t(l, "rule.hint")) }
        @if extra.scans {
            p.nx-message-error #nx-rule-scan { (i18n::t(l, "rule.scans")) }
        }
        form.nx-form method="post" action=(address) hx-put=(address) hx-target="#nx-content" {
            (form_start(&inside.principal.csrf(), problems))
            @if let Some(problem) = problems.field("roles") {
                span.nx-field-error role="alert" { (problem) }
            }
            @for action in ACTIONS {
                @let name = action.as_str();
                @let chosen = ticked(action);
                fieldset.nx-view-part data-action=(name) {
                    legend { (action_label(l, action)) }
                    @if let Some(problem) = problems.field(name) {
                        span.nx-field-error role="alert" { (problem) }
                    }
                    @for (token, label) in &extra.roles {
                        label.nx-check {
                            input type="checkbox" name={ "roles." (name) "." (token) } value="1" checked[chosen.contains(token)];
                            span { (label) }
                        }
                    }
                    @match action {
                        Action::Read => (condition("read", i18n::t(l, "rule.condition"))),
                        Action::Create => (condition("create", i18n::t(l, "rule.condition"))),
                        Action::Edit => {
                            (condition("edit", i18n::t(l, "rule.condition_before")))
                            (condition("after", i18n::t(l, "rule.condition_after")))
                        }
                        Action::Delete => (condition("delete", i18n::t(l, "rule.condition"))),
                    }
                }
            }
            button type="submit" { (i18n::t(l, "form.save")) }
        }
        details.nx-policies {
            summary { (i18n::t(l, "rule.policies")) }
            ul.nx-statements {
                @for (name, before, after) in &extra.policies {
                    li {
                        code { (name) }
                        @if let Some(before) = before { " " code data-policy="using" { (before) } }
                        @if let Some(after) = after { " " code data-policy="check" { (after) } }
                    }
                }
            }
        }
    }
}

async fn extra(state: &AppState, place: &Place<'_>) -> Result<Extra, Error> {
    let inside = place.inside;
    let roles = crate::members::role_choices(state, inside).await;
    let mut tx = inside.principal.begin(&state.db).await?;
    // What the database holds; the catalog of policies is not secret.
    let rows: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT policyname::text, qual, with_check FROM pg_policies \
         WHERE schemaname = $1 AND tablename = $2 ORDER BY policyname",
    )
    .bind(&inside.catalog.workspace.schema_name)
    .bind(&place.table.physical_name)
    .fetch_all(&mut *tx)
    .await
    .map_err(Error::internal)?;
    let scans = engine::read_rule_scans(
        &state.db,
        &inside.principal,
        inside.ws(),
        &place.table.internal_name,
    )
    .await
    .unwrap_or(false);
    Ok(Extra {
        roles,
        policies: rows,
        scans,
    })
}

/// The rules of a table, for the administrators of the workspace.
pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): Path<(String, String, String)>,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    let l = inside.visitor.locale;
    let extra = match extra(&state, &place).await {
        Ok(extra) => extra,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let saved_roles = |action: Action| {
        inside
            .catalog
            .rule(place.table.id, action)
            .map_or(Vec::new(), |r| r.roles.clone())
    };
    inside.page(
        &i18n::t_with(l, "rule.title", &[("table", place.table.name.clone())]),
        Some(&app),
        content(&place, &query, &extra, &saved_roles, &Problems::none()),
        None,
    )
}

/// Saves the rules as the form shows them (PUT `…/rules`).
pub async fn save(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): Path<(String, String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    let l = inside.visitor.locale;
    let roles_of = |action: Action| -> Vec<String> {
        let prefix = format!("roles.{}.", action.as_str());
        pairs
            .iter()
            .filter_map(|(name, _)| name.strip_prefix(&prefix).map(String::from))
            .collect()
    };
    let built = || -> Result<Vec<RuleInput>, Error> {
        let condition = |slot: &str| -> Result<Option<Value>, Error> {
            if sent(&pairs, &format!("drop.{slot}")).is_some() {
                return Ok(None);
            }
            decode(sent(&pairs, &format!("cond.{slot}")).unwrap_or(""))
        };
        let mut rules = Vec::new();
        for action in ACTIONS {
            let roles = roles_of(action);
            let (first, after) = match action {
                Action::Edit => (condition("edit")?, condition("after")?),
                other => (condition(other.as_str())?, None),
            };
            // Nobody named and no condition: no rule, which is "administrators only".
            if roles.is_empty() && first.is_none() && after.is_none() {
                continue;
            }
            rules.push(RuleInput {
                action,
                roles,
                condition: first,
                after_condition: after,
            });
        }
        Ok(rules)
    };
    let done = match built() {
        Ok(rules) => {
            let change = Change::SetRules {
                table: table.clone(),
                rules,
            };
            engine::apply(&state.db, &inside.principal, inside.ws(), &change, true)
                .await
                .map(|_| ())
        }
        Err(e) => Err(e),
    };
    match done {
        Ok(()) => page::go(&inside.visitor, &format!("{}/rules", place.base())),
        Err(e) if Problems::belongs_in_form(&e) => {
            let extra = match extra(&state, &place).await {
                Ok(extra) => extra,
                Err(e) => return respond(&e, &inside.visitor),
            };
            // The form as it was sent: its conditions are in its hidden controls.
            let as_query: Vec<(String, String)> = RULE_SLOTS
                .iter()
                .filter(|slot| sent(&pairs, &format!("drop.{slot}")).is_none())
                .filter_map(|slot| {
                    sent(&pairs, &format!("cond.{slot}")).map(|v| (slot.to_string(), v.to_string()))
                })
                .collect();
            let body = content(
                &place,
                &as_query,
                &extra,
                &roles_of,
                &Problems::of(&e, &inside.visitor),
            );
            page::form_again(
                &e,
                &inside.visitor,
                &inside.principal,
                &i18n::t_with(l, "rule.title", &[("table", place.table.name.clone())]),
                body,
            )
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}
