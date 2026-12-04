// SPDX-License-Identifier: MIT OR Apache-2.0

//! Who belongs to a workspace (`/w/{ws}/settings/members`), the custom
//! roles of an organization (`/o/{org}/roles`), and the page an invitation
//! link leads to (`/invite/{token}`).
//!
//! The service is `no50kyear-auth::members`; it decides who may do what.
//! These pages show its lists and send its forms.

use crate::admin::id;
use crate::cookie;
use crate::error::{message, respond};
use crate::login::Client;
use crate::page::{self, Page, Problems, field, form_start, select};
use crate::session::{AppState, CSRF_FIELD, Current, SessionTx, Visitor};
use crate::workspace::Inside;
use axum::extract::{Path, State};
use axum::http::header::SET_COOKIE;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use maud::{Markup, html};
use no50kyear_auth::{Accept, Invitation, Mailed, Member, Role, SsoGroup, token};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::format;
use no50kyear_core::i18n::{self, Locale};
use uuid::Uuid;

/// The base roles a member can have, for a select.
fn base_roles(l: Locale) -> Vec<(String, String)> {
    vec![
        ("admin".to_string(), i18n::t(l, "member.role.admin")),
        ("editor".to_string(), i18n::t(l, "member.role.editor")),
        ("viewer".to_string(), i18n::t(l, "member.role.viewer")),
        ("none".to_string(), i18n::t(l, "member.role.none")),
    ]
}

/// The roles a rule, a field or an app can name in a workspace, as (token,
/// label): editors, viewers, and the custom roles of its organization.
/// Administrators are not listed: they always may.
pub(crate) async fn role_choices(state: &AppState, inside: &Inside) -> Vec<(String, String)> {
    let l = inside.visitor.locale;
    let mut all = vec![
        ("editor".to_string(), i18n::t(l, "member.role.editor")),
        ("viewer".to_string(), i18n::t(l, "member.role.viewer")),
    ];
    if let Ok(roles) = state.auth.roles(&inside.principal, inside.ws()).await {
        all.extend(roles.into_iter().map(|r| (format!("r{}", r.id), r.name)));
    }
    all
}

/// "Only these roles": a box that says whether there is a limit at all, and
/// one box for each role. The controls are `<prefix>_limit` and
/// `<prefix>.<token>`.
pub(crate) fn role_limit(
    legend: &str,
    limit_label: &str,
    prefix: &str,
    choices: &[(String, String)],
    chosen: Option<&[String]>,
) -> Markup {
    html! {
        fieldset.nx-view-part data-roles=(prefix) {
            legend { (legend) }
            label.nx-check {
                input type="checkbox" name={ (prefix) "_limit" } value="1" checked[chosen.is_some()];
                span { (limit_label) }
            }
            @for (token, label) in choices {
                label.nx-check {
                    input type="checkbox" name={ (prefix) "." (token) } value="1"
                      checked[chosen.is_some_and(|c| c.contains(token))];
                    span { (label) }
                }
            }
        }
    }
}

/// Reads [`role_limit`] from the controls of a form: None without a limit.
pub(crate) fn sent_roles<'p>(
    pairs: impl Iterator<Item = (&'p str, &'p str)> + Clone,
    prefix: &str,
) -> Option<Vec<String>> {
    let limit = format!("{prefix}_limit");
    let start = format!("{prefix}.");
    pairs.clone().find(|(name, _)| *name == limit)?;
    Some(
        pairs
            .filter_map(|(name, _)| name.strip_prefix(&start).map(String::from))
            .collect(),
    )
}

/// The controls of a form by name; a name that comes several times (the
/// boxes of the custom roles) gives every value.
fn sent<'s>(pairs: &'s [(String, String)], name: &str) -> Vec<&'s str> {
    pairs
        .iter()
        .filter(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
        .collect()
}

fn one<'s>(pairs: &'s [(String, String)], name: &str) -> &'s str {
    sent(pairs, name).first().copied().unwrap_or("")
}

fn role_ids(pairs: &[(String, String)]) -> Result<Vec<i64>, Error> {
    sent(pairs, "role")
        .into_iter()
        .map(|r| {
            r.parse::<i64>()
                .map_err(|_| Error::new(ErrorKind::BadRequest, "request.not_valid"))
        })
        .collect()
}

/// The boxes of the custom roles, those of `held` ticked.
fn role_boxes(roles: &[Role], held: &[i64]) -> Markup {
    html! {
        @for role in roles {
            label.nx-check {
                input type="checkbox" name="role" value=(role.id) checked[held.contains(&role.id)];
                span { (role.name) }
            }
        }
    }
}

/// An invitation that was just made.
struct Made {
    link: String,
    email: String,
    mailed: Mailed,
}

/// What the members page shows.
struct Shown<'a> {
    members: &'a [Member],
    roles: &'a [Role],
    invitations: &'a [Invitation],
    /// The invitation that was just made: its link is shown this once,
    /// unless it went out by mail.
    made: Option<&'a Made>,
    problems: &'a Problems,
    /// The invitation form as it was sent, when it was refused.
    typed: &'a [(String, String)],
    /// The role the automations of the workspace act with, if given
    /// (step6-goal.md Q5).
    automation: Option<&'a (String, Vec<i64>)>,
    /// The groups of single sign-on that give memberships, if the
    /// instance reads groups (plan 8.4).
    sso_groups: Option<&'a [SsoGroup]>,
}

fn content(inside: &Inside, shown: &Shown) -> Markup {
    let l = inside.visitor.locale;
    let ws = inside.ws();
    let csrf = inside.principal.csrf();
    let base = format!("/w/{ws}/settings/members");
    let zone = crate::table::zone(inside);
    let typed_roles = role_ids(shown.typed).unwrap_or_default();
    html! {
        h1 { (i18n::t(l, "member.list")) }
        @if let Some(made) = shown.made {
            div.nx-message-ok role="status" #nx-invitation-link {
                @match made.mailed {
                    Mailed::Sent => p { (i18n::t_with(l, "member.invitation_mailed", &[("email", made.email.clone())])) },
                    Mailed::NoServer => {
                        p { (i18n::t(l, "member.invitation_made")) }
                        p { code { (made.link) } }
                    }
                    Mailed::Failed => {
                        p { (i18n::t(l, "member.invitation_mail_failed")) }
                        p { code { (made.link) } }
                    }
                }
            }
        }
        @for member in shown.members {
            @let address = format!("{base}/{}", member.user_id);
            div.nx-row data-member=(member.user_id) data-disabled[member.disabled] {
                span.nx-row-name { (member.display_name) }
                @if let Some(email) = &member.email { code { (email) } }
                @if member.disabled { span.nx-tag { (i18n::t(l, "member.disabled")) } }
                @if member.by_group { span.nx-tag title=(i18n::t(l, "member.by_group_hint")) { (i18n::t(l, "member.by_group")) } }
                form.nx-inline hx-patch=(address) {
                    select name="base_role" aria-label=(i18n::t(l, "member.base_role")) {
                        @for (value, label) in base_roles(l) {
                            option value=(value) selected[value == member.base_role] { (label) }
                        }
                    }
                    (role_boxes(shown.roles, &member.roles))
                    button type="submit" { (i18n::t(l, "form.save")) }
                }
                form.nx-inline.nx-inline-next hx-delete=(address) hx-confirm=(i18n::t(l, "member.remove_confirm")) {
                    button.nx-danger type="submit" { (i18n::t(l, "member.remove")) }
                }
            }
        }
        // As whom automations act that run "as automation".
        section.nx-automation-role {
            h2 { (i18n::t(l, "member.automation_title")) }
            p.nx-note {
                @if shown.automation.is_some() {
                    (i18n::t(l, "member.automation_hint"))
                } @else {
                    (i18n::t(l, "member.automation_unset"))
                }
            }
            @let (held_base, held) = shown.automation.map_or(("none", &[][..]), |(b, r)| (b.as_str(), r.as_slice()));
            form.nx-inline hx-patch={ "/w/" (ws) "/settings/automation-role" } {
                select name="base_role" aria-label=(i18n::t(l, "member.base_role")) {
                    @for (value, label) in base_roles(l) {
                        option value=(value) selected[value == held_base] { (label) }
                    }
                }
                (role_boxes(shown.roles, held))
                button type="submit" { (i18n::t(l, "form.save")) }
            }
        }
        @if let Some(groups) = shown.sso_groups {
            section.nx-sso-groups {
                h2 { (i18n::t(l, "member.sso_title")) }
                p.nx-note { (i18n::t(l, "member.sso_hint")) }
                @for group in groups {
                    div.nx-row data-sso-group=(group.id) {
                        span.nx-row-name { (group.group) }
                        span.nx-note {
                            (base_roles(l).iter().find(|(v, _)| *v == group.base_role).map_or("", |(_, label)| label.as_str()))
                        }
                        @for role in shown.roles.iter().filter(|r| group.roles.contains(&r.id)) {
                            span.nx-tag { (role.name) }
                        }
                        form.nx-inline hx-delete={ "/w/" (ws) "/settings/sso-groups/" (group.id) } {
                            button.nx-danger type="submit" { (i18n::t(l, "member.sso_remove")) }
                        }
                    }
                }
                form.nx-inline hx-post={ "/w/" (ws) "/settings/sso-groups" } {
                    input type="text" name="group" required maxlength="200" aria-label=(i18n::t(l, "member.sso_group")) placeholder=(i18n::t(l, "member.sso_group"));
                    select name="base_role" aria-label=(i18n::t(l, "member.base_role")) {
                        @for (value, label) in base_roles(l) {
                            option value=(value) selected[value == "viewer"] { (label) }
                        }
                    }
                    (role_boxes(shown.roles, &[]))
                    button type="submit" { (i18n::t(l, "member.sso_add")) }
                }
            }
        }
        form.nx-form method="post" action=(base) hx-post=(base) hx-target="#nx-content" {
            h2 { (i18n::t(l, "member.invite")) }
            (form_start(&csrf, shown.problems))
            (field(&i18n::t(l, "login.email"), "email", "email", one(shown.typed, "email"), true, shown.problems))
            @let chosen = match one(shown.typed, "base_role") { "" => "editor", other => other };
            (select(&i18n::t(l, "member.base_role"), "base_role", &base_roles(l)[..3], chosen, shown.problems))
            (role_boxes(shown.roles, &typed_roles))
            @if let Some(problem) = shown.problems.field("roles") {
                span.nx-field-error role="alert" { (problem) }
            }
            p.nx-note { (i18n::t(l, "member.invite_hint")) }
            button type="submit" { (i18n::t(l, "member.invite_submit")) }
        }
        @if !shown.invitations.is_empty() {
            h2 { (i18n::t(l, "member.invitations")) }
        }
        @for invitation in shown.invitations {
            div.nx-row data-invitation=(invitation.id) {
                span.nx-row-name { (invitation.email) }
                span.nx-note {
                    (base_roles(l).iter().find(|(v, _)| *v == invitation.base_role).map_or("", |(_, label)| label.as_str()))
                }
                @if invitation.expired {
                    span.nx-tag { (i18n::t(l, "member.invitation_expired")) }
                } @else {
                    span.nx-note {
                        (i18n::t_with(l, "member.invitation_until", &[("when", format::instant(l, invitation.expires_at, zone))]))
                    }
                }
                form.nx-inline hx-delete={ "/w/" (ws) "/settings/invitations/" (invitation.id) } {
                    button.nx-danger type="submit" { (i18n::t(l, "member.invitation_revoke")) }
                }
            }
        }
    }
}

/// Reads the lists and renders the page; `made` and the refused form are
/// what the invitation form left behind.
async fn render(
    state: &AppState,
    inside: &Inside,
    made: Option<&Made>,
    refused: Option<(&Error, &[(String, String)])>,
) -> Response {
    let ws = inside.ws();
    let who = &inside.principal;
    let lists = async {
        Ok::<_, Error>((
            state.auth.members(who, ws).await?,
            state.auth.roles(who, ws).await?,
            state.auth.invitations(who, ws).await?,
            state.auth.automation_role(who, ws).await?,
        ))
    }
    .await;
    let groups = match state.auth.oidc() {
        Some(provider) if provider.reads_groups() => match state.auth.sso_groups(who, ws).await {
            Ok(groups) => Some(groups),
            Err(e) => return respond(&e, &inside.visitor),
        },
        _ => None,
    };
    let (members, roles, invitations, automation) = match lists {
        Ok(lists) => lists,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let problems = match refused {
        Some((e, _)) => Problems::of(e, &inside.visitor),
        None => Problems::none(),
    };
    let body = content(
        inside,
        &Shown {
            members: &members,
            roles: &roles,
            invitations: &invitations,
            made,
            problems: &problems,
            typed: refused.map_or(&[], |(_, typed)| typed),
            automation: automation.as_ref(),
            sso_groups: groups.as_deref(),
        },
    );
    let l = inside.visitor.locale;
    match refused {
        Some((e, _)) => page::form_again(
            e,
            &inside.visitor,
            &inside.principal,
            &i18n::t(l, "member.list"),
            body,
        ),
        None => inside.page(&i18n::t(l, "member.list"), None, body, None),
    }
}

pub async fn list(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    render(&state, &inside, None, None).await
}

/// Invites an address. The answer is the page again with the link, which
/// nothing stores and which is shown this once.
pub async fn invite(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    let made = async {
        state
            .auth
            .invite_by_mail(
                &inside.principal,
                inside.ws(),
                one(&pairs, "email"),
                one(&pairs, "base_role"),
                &role_ids(&pairs)?,
            )
            .await
    }
    .await;
    match made {
        Ok((secret, mailed)) => {
            let made = Made {
                link: format!("/invite/{secret}"),
                email: one(&pairs, "email").trim().to_string(),
                mailed,
            };
            render(&state, &inside, Some(&made), None).await
        }
        Err(e) if Problems::belongs_in_form(&e) => {
            render(&state, &inside, None, Some((&e, &pairs))).await
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// Gives the automations of the workspace their role.
pub async fn automation_role(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    let done = async {
        state
            .auth
            .set_automation_role(
                &inside.principal,
                inside.ws(),
                one(&pairs, "base_role"),
                &role_ids(&pairs)?,
            )
            .await
    }
    .await;
    match done {
        Ok(()) => page::go(
            &inside.visitor,
            &format!("/w/{}/settings/members", inside.ws()),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// Says what a group of single sign-on gives in the workspace (plan 8.4).
pub async fn sso_group(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    let done = async {
        state
            .auth
            .set_sso_group(
                &inside.principal,
                inside.ws(),
                one(&pairs, "group"),
                one(&pairs, "base_role"),
                &role_ids(&pairs)?,
            )
            .await
    }
    .await;
    match done {
        Ok(()) => page::go(
            &inside.visitor,
            &format!("/w/{}/settings/members", inside.ws()),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}

pub async fn remove_sso_group(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, group)): Path<(String, String)>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    let done = async {
        let id = group
            .parse::<i64>()
            .map_err(|_| Error::new(ErrorKind::NotFound, "member.group_not_found"))?;
        state
            .auth
            .delete_sso_group(&inside.principal, inside.ws(), id)
            .await
    }
    .await;
    match done {
        Ok(()) => page::go(
            &inside.visitor,
            &format!("/w/{}/settings/members", inside.ws()),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}

fn user_id(text: &str) -> Result<Uuid, Error> {
    text.parse()
        .map_err(|_| Error::new(ErrorKind::NotFound, "member.not_found"))
}

pub async fn change(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, user)): Path<(String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    let done = async {
        state
            .auth
            .set_member(
                &inside.principal,
                inside.ws(),
                user_id(&user)?,
                one(&pairs, "base_role"),
                &role_ids(&pairs)?,
            )
            .await
    }
    .await;
    match done {
        Ok(()) => page::go(
            &inside.visitor,
            &format!("/w/{}/settings/members", inside.ws()),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}

pub async fn remove(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, user)): Path<(String, String)>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    let done = async {
        state
            .auth
            .remove_member(&inside.principal, inside.ws(), user_id(&user)?)
            .await
    }
    .await;
    match done {
        Ok(()) => page::go(
            &inside.visitor,
            &format!("/w/{}/settings/members", inside.ws()),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}

pub async fn revoke(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, invitation)): Path<(String, String)>,
) -> Response {
    let inside = match Inside::open(&state, session, &ws).await {
        Ok(inside) => inside,
        Err(answer) => return *answer,
    };
    let done = async {
        state
            .auth
            .revoke_invitation(&inside.principal, inside.ws(), id(&invitation)?)
            .await
    }
    .await;
    match done {
        Ok(()) => page::go(
            &inside.visitor,
            &format!("/w/{}/settings/members", inside.ws()),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}

// ---------------------------------------------------------------- roles of an organization

fn roles_page(
    visitor: &Visitor,
    csrf: &str,
    org: i64,
    roles: &[Role],
    problems: &Problems,
    typed: &str,
) -> Page {
    let l = visitor.locale;
    let base = format!("/o/{org}/roles");
    let content = html! {
        p { a href={ "/o/" (org) } { (i18n::t(l, "role.back")) } }
        h1 { (i18n::t(l, "role.list")) }
        p.nx-note { (i18n::t(l, "role.hint")) }
        @if roles.is_empty() {
            p.nx-empty { (i18n::t(l, "role.none")) }
        }
        @for role in roles {
            @let address = format!("{base}/{}", role.id);
            div.nx-row data-role=(role.id) {
                form.nx-inline hx-patch=(address) {
                    input type="text" name="name" value=(role.name) required aria-label=(i18n::t(l, "form.name"));
                    button type="submit" { (i18n::t(l, "form.save")) }
                }
                code { "r" (role.id) }
                form.nx-inline.nx-inline-next hx-delete=(address) hx-confirm=(i18n::t(l, "role.delete_confirm")) {
                    button.nx-danger type="submit" { (i18n::t(l, "role.delete")) }
                }
            }
        }
        form.nx-form method="post" action=(base) hx-post=(base) hx-target="this" hx-swap="outerHTML" {
            h2 { (i18n::t(l, "role.new")) }
            (form_start(csrf, problems))
            (field(&i18n::t(l, "form.name"), "name", "text", typed, true, problems))
            button type="submit" { (i18n::t(l, "form.create")) }
        }
    };
    Page {
        title: i18n::t(l, "role.list"),
        workspace: None,
        content,
        panel: None,
    }
}

pub async fn roles(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    Path(org): Path<String>,
) -> Response {
    let found = async {
        let org = id(&org)?;
        Ok::<_, Error>((org, state.auth.organization_roles(&principal, org).await?))
    }
    .await;
    match found {
        Ok((org, roles)) => page::render(
            StatusCode::OK,
            &visitor,
            &principal,
            roles_page(
                &visitor,
                &principal.csrf(),
                org,
                &roles,
                &Problems::none(),
                "",
            ),
        ),
        Err(e) => respond(&e, &visitor),
    }
}

#[derive(serde::Deserialize, Default)]
pub struct RoleForm {
    #[serde(default)]
    name: String,
}

pub async fn create_role(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    Path(org): Path<String>,
    axum::Form(given): axum::Form<RoleForm>,
) -> Response {
    let made = async {
        let org = id(&org)?;
        state.auth.create_role(&principal, org, &given.name).await?;
        Ok::<_, Error>(org)
    }
    .await;
    match made {
        Ok(org) => page::go(&visitor, &format!("/o/{org}/roles")),
        Err(e) => respond(&e, &visitor),
    }
}

pub async fn change_role(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    Path((org, role)): Path<(String, String)>,
    axum::Form(given): axum::Form<RoleForm>,
) -> Response {
    let done = async {
        let org = id(&org)?;
        state
            .auth
            .rename_role(&principal, org, id(&role)?, &given.name)
            .await?;
        Ok::<_, Error>(org)
    }
    .await;
    match done {
        Ok(org) => page::go(&visitor, &format!("/o/{org}/roles")),
        Err(e) => respond(&e, &visitor),
    }
}

pub async fn delete_role(
    State(state): State<AppState>,
    Current(principal, visitor): Current,
    Path((org, role)): Path<(String, String)>,
) -> Response {
    let done = async {
        let org = id(&org)?;
        state.auth.delete_role(&principal, org, id(&role)?).await?;
        Ok::<_, Error>(org)
    }
    .await;
    match done {
        Ok(org) => page::go(&visitor, &format!("/o/{org}/roles")),
        Err(e) => respond(&e, &visitor),
    }
}

// ---------------------------------------------------------------- accepting an invitation

fn add_cookie(response: &mut Response, value: &str) {
    if let Ok(value) = HeaderValue::from_str(value) {
        response.headers_mut().append(SET_COOKIE, value);
    }
}

fn no_store(mut response: Response) -> Response {
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    response
}

/// The page of an invitation: who is invited where, and what to do about it.
fn invitation_page(
    visitor: &Visitor,
    secret: &str,
    invited: &no50kyear_auth::Invited,
    name: &str,
    error: Option<&Error>,
) -> Response {
    let l = visitor.locale;
    // A visitor without a session gets a cookie the token of the form is made from.
    let (visitor_secret, fresh) = match (&visitor.principal, &visitor.visitor_token) {
        (Some(_), _) => (None, false),
        (None, Some(known)) => (Some(known.clone()), false),
        (None, None) => (Some(token::new_token()), true),
    };
    let csrf = match (&visitor.principal, &visitor_secret) {
        (Some(principal), _) => principal.csrf(),
        (None, Some(secret)) => token::csrf(secret),
        (None, None) => String::new(),
    };
    let action = format!("/invite/{secret}");
    let body = html! {
        main.nx-auth {
            h1 { (i18n::t(l, "invitation.title")) }
            p { (i18n::t_with(l, "invitation.to", &[("workspace", invited.workspace.clone()), ("email", invited.email.clone())])) }
            @if let Some(error) = error {
                p.nx-message-error role="alert" { (message(error, l, &visitor.request_id)) }
                // What is wrong with which entry, in the words every form uses.
                @let problems = Problems::of(error, visitor);
                @for name in ["display_name", "password"] {
                    @if let Some(problem) = problems.field(name) {
                        p.nx-message-error { (problem) }
                    }
                }
            }
            @match (&visitor.principal, invited.has_account) {
                (Some(principal), _) if principal.email.to_lowercase() == invited.email.to_lowercase() => {
                    form method="post" action=(action) {
                        input type="hidden" name=(CSRF_FIELD) value=(csrf);
                        button type="submit" { (i18n::t(l, "invitation.join")) }
                    }
                }
                (Some(_), _) => {
                    p.nx-message-error { (i18n::t(l, "error.invitation.other_account")) }
                }
                (None, true) => {
                    p { (i18n::t(l, "invitation.log_in_first")) }
                    p { a href={ "/login?next=" (page::encode(&action)) } { (i18n::t(l, "login.submit")) } }
                }
                (None, false) => {
                    p { (i18n::t(l, "invitation.make_account")) }
                    form method="post" action=(action) {
                        input type="hidden" name=(CSRF_FIELD) value=(csrf);
                        label {
                            (i18n::t(l, "invitation.your_name"))
                            input type="text" name="display_name" value=(name) required autocomplete="name";
                        }
                        label {
                            (i18n::t(l, "login.password"))
                            input type="password" name="password" required autocomplete="new-password";
                        }
                        button type="submit" { (i18n::t(l, "invitation.join")) }
                    }
                }
            }
        }
    };
    let status = error.map_or(StatusCode::OK, |e| {
        StatusCode::from_u16(e.status()).unwrap_or(StatusCode::UNPROCESSABLE_ENTITY)
    });
    let mut response = (
        status,
        page::bare(l, &i18n::t(l, "invitation.title"), None, body),
    )
        .into_response();
    if let (true, Some(secret)) = (fresh, &visitor_secret) {
        add_cookie(
            &mut response,
            &cookie::set(cookie::VISITOR, secret, None, visitor.secure),
        );
    }
    no_store(response)
}

pub async fn invitation(
    State(state): State<AppState>,
    visitor: Visitor,
    Client(client): Client,
    Path(secret): Path<String>,
) -> Response {
    match state.auth.invited(&secret, client).await {
        Ok(invited) => invitation_page(&visitor, &secret, &invited, "", None),
        Err(e) => respond(&e, &visitor),
    }
}

#[derive(serde::Deserialize, Default)]
pub struct Joining {
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    password: String,
}

pub async fn accept(
    State(state): State<AppState>,
    visitor: Visitor,
    Client(client): Client,
    Path(secret): Path<String>,
    axum::Form(given): axum::Form<Joining>,
) -> Response {
    let how = match &visitor.principal {
        Some(principal) => Accept::As(principal),
        None => Accept::New {
            display_name: given.display_name.clone(),
            password: given.password.clone(),
            locale: visitor.locale.code().to_string(),
            time_zone: "UTC".to_string(),
        },
    };
    match state.auth.accept(&secret, how, client).await {
        Ok((workspace, login)) => {
            let mut response = Redirect::to(&format!("/w/{workspace}")).into_response();
            if let Some(login) = login {
                let lifetime = state.auth.settings().absolute.as_secs();
                add_cookie(
                    &mut response,
                    &cookie::set(
                        cookie::SESSION,
                        &login.token,
                        Some(lifetime),
                        visitor.secure,
                    ),
                );
                add_cookie(
                    &mut response,
                    &cookie::clear(cookie::VISITOR, visitor.secure),
                );
            }
            no_store(response)
        }
        // The form again with what was wrong, the name kept, the password never.
        Err(e) if e.kind == ErrorKind::NotValid => {
            match state.auth.invited(&secret, client).await {
                Ok(invited) => {
                    invitation_page(&visitor, &secret, &invited, &given.display_name, Some(&e))
                }
                Err(e) => respond(&e, &visitor),
            }
        }
        Err(e) => respond(&e, &visitor),
    }
}
