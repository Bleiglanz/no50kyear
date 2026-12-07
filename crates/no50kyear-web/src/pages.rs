// SPDX-License-Identifier: MIT OR Apache-2.0

//! Pages of an app (plan 5.4).
//!
//! For whoever may open the app and the page:
//! `/w/{ws}/a/{app}/pages/{page}` is the page, a 12-column grid of
//! components; texts, buttons, containers, tabs and accordions are part of
//! it, and every component that reads records — a view, a metric, an input
//! that offers values — is a fragment of its own,
//! `…/pages/{page}/c/{component}`, fetched when the page is shown and
//! again when its table changes (the live stream of the page names every
//! table its components read). The page's parameters are its query string;
//! each fragment is asked with it, so an input that sets a parameter
//! filters the components that name it. The tab that is open is in the
//! address too (`_tab<component>=<n>`).
//!
//! For administrators: `…/pages/{page}/edit` is the canvas — the same grid
//! with a palette, a handle to drag each component to another place (also
//! into a container, a tab or a section) and one to make it wider or
//! narrower. Every move is saved at once (`PATCH …/c/{c}/place`,
//! `…/c/{c}/width`), and the answer is the canvas as it is then: the island
//! (`assets/js/pages.js`) holds nothing. The settings of a component and of
//! the page are forms in the panel.

use crate::error::{message, respond};
use crate::members::{role_choices, role_limit, sent_roles};
use crate::page::{self, Problems, field, form_start, select, textarea};
use crate::session::{AppState, SessionTx};
use crate::workspace::Inside;
use axum::extract::{Path, Query, State};
use axum::http::header::CACHE_CONTROL;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use maud::{Markup, html};
use no50kyear_core::catalog::{
    Aggregate, App, FieldState, FieldType, Measure, Page, TableState, is_internal_name,
};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::i18n::{self, Locale};
use no50kyear_core::page::{COLUMNS, ComponentDef, FILTERS_MAX, Kind, ParamFilter, TextStyle};
use no50kyear_records::pages::{self, Component, PARAM_TESTS, PageInput, Place};
use serde::Deserialize;
use sqlx::{Postgres, Transaction};

/// Most parameters a page takes from its address, and their longest value.
const PARAMS_MAX: usize = 20;
const VALUE_MAX: usize = 200;

type Tx = Transaction<'static, Postgres>;

pub(crate) fn kind_label(l: Locale, kind: Kind) -> String {
    match kind {
        Kind::Text => i18n::t(l, "component.kind_text"),
        Kind::Button => i18n::t(l, "component.kind_button"),
        Kind::View => i18n::t(l, "component.kind_view"),
        Kind::Metric => i18n::t(l, "component.kind_metric"),
        Kind::Input => i18n::t(l, "component.kind_input"),
        Kind::Container => i18n::t(l, "component.kind_container"),
        Kind::Tabs => i18n::t(l, "component.kind_tabs"),
        Kind::Accordion => i18n::t(l, "component.kind_accordion"),
        Kind::Custom => i18n::t(l, "component.kind_custom"),
    }
}

fn style_label(l: Locale, style: TextStyle) -> String {
    match style {
        TextStyle::Text => i18n::t(l, "component.style_text"),
        TextStyle::Heading => i18n::t(l, "component.style_heading"),
        TextStyle::Note => i18n::t(l, "component.style_note"),
    }
}

use crate::view::{aggregate_label, test_name_label as test_label};

/// The parameters of a page and which tabs are open, from its query string.
#[derive(Debug, Clone, Default)]
pub(crate) struct Params {
    /// (name, value), only internal names and values that say something.
    values: Vec<(String, String)>,
    /// (tab set, index of the open tab).
    tabs: Vec<(i64, usize)>,
}

impl Params {
    fn read(pairs: Vec<(String, String)>) -> Params {
        let mut params = Params::default();
        for (name, value) in pairs {
            if let Some(id) = name.strip_prefix("_tab").and_then(|n| n.parse().ok()) {
                if let Ok(at) = value.parse() {
                    params.tabs.retain(|(t, _)| *t != id);
                    params.tabs.push((id, at));
                }
                continue;
            }
            let value = value.trim().to_string();
            if is_internal_name(&name)
                && !value.is_empty()
                && value.chars().count() <= VALUE_MAX
                && params.values.len() < PARAMS_MAX
                && params.values.iter().all(|(n, _)| *n != name)
            {
                params.values.push((name, value));
            }
        }
        params
    }

    pub(crate) fn get(&self, name: &str) -> Option<&str> {
        self.values
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    fn tab(&self, id: i64) -> usize {
        self.tabs
            .iter()
            .find(|(t, _)| *t == id)
            .map_or(0, |(_, at)| *at)
    }

    /// The query string, `?…` or empty, with one tab set to another tab.
    fn query(&self, tab: Option<(i64, usize)>) -> String {
        let mut parts: Vec<String> = self
            .values
            .iter()
            .map(|(n, v)| format!("{n}={}", page::encode(v)))
            .collect();
        for (id, at) in &self.tabs {
            if tab.is_none_or(|(t, _)| t != *id) {
                parts.push(format!("_tab{id}={at}"));
            }
        }
        if let Some((id, at)) = tab {
            parts.push(format!("_tab{id}={at}"));
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!("?{}", parts.join("&"))
        }
    }

    /// Hidden controls that carry every parameter but `except`, for a form
    /// that sets that one.
    fn hidden_but(&self, except: &str) -> Markup {
        html! {
            @for (name, value) in self.values.iter().filter(|(n, _)| n != except) {
                input type="hidden" name=(name) value=(value);
            }
            @for (id, at) in &self.tabs {
                input type="hidden" name={ "_tab" (id) } value=(at);
            }
        }
    }
}

/// What a request on a page starts from.
struct Opened {
    inside: Inside,
    app: App,
    page: Page,
}

impl Opened {
    fn base(&self) -> String {
        format!(
            "/w/{}/a/{}/pages/{}",
            self.inside.ws(),
            self.app.internal_name,
            self.page.internal_name
        )
    }
}

/// Opens the workspace, the app and the page, as the visitor may: a page
/// that is not theirs answers 404 like one that does not exist.
async fn opened(
    state: &AppState,
    session: SessionTx,
    ws: &str,
    app: &str,
    page: &str,
    admins_only: bool,
) -> Result<(Opened, Tx), Box<Response>> {
    let (inside, tx) = Inside::open_with_tx(state, session, ws).await?;
    let app = inside.app(app)?.clone();
    let found = inside
        .catalog
        .page(app.id, page)
        .filter(|p| p.visible_to(&inside.membership.role_tokens))
        .cloned();
    let Some(page) = found else {
        let e = Error::new(ErrorKind::NotFound, "page.not_found");
        return Err(Box::new(respond(&e, &inside.visitor)));
    };
    if admins_only && !inside.admin() {
        return Err(Box::new(inside.forbidden()));
    }
    Ok((Opened { inside, app, page }, tx))
}

macro_rules! opened {
    ($state:expr, $session:expr, $ws:expr, $app:expr, $page:expr, $admins:expr) => {
        match opened(&$state, $session, &$ws, &$app, &$page, $admins).await {
            Ok(opened) => opened,
            Err(answer) => return *answer,
        }
    };
}

fn fragment(body: Markup) -> Response {
    let mut response = (StatusCode::OK, body).into_response();
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The pages of an app the visitor may open, for its start page; hidden
/// ones for administrators only, and for them the form for a new one.
pub(crate) fn pages_of(inside: &Inside, app: &App) -> Markup {
    let l = inside.visitor.locale;
    let ws = inside.ws();
    let shown: Vec<&Page> = inside
        .catalog
        .pages(app.id)
        .filter(|p| p.visible_to(&inside.membership.role_tokens) && (!p.hidden || inside.admin()))
        .collect();
    if shown.is_empty() && !inside.admin() {
        return html! {};
    }
    let new = format!("/w/{ws}/a/{}/pages", app.internal_name);
    html! {
        h2 { (i18n::t(l, "page.list")) }
        @for p in &shown {
            a.nx-card href={ "/w/" (ws) "/a/" (app.internal_name) "/pages/" (p.internal_name) } data-page=(p.internal_name) {
                span.nx-card-name { (p.name) }
                @if p.hidden { span.nx-note { " (" (i18n::t(l, "page.hidden")) ")" } }
            }
        }
        @if inside.admin() {
            form.nx-form.nx-inline method="post" action=(new) hx-post=(new) hx-target="this" hx-swap="outerHTML" {
                (form_start(&inside.principal.csrf(), &Problems::none()))
                (field(&i18n::t(l, "page.new_name"), "name", "text", "", true, &Problems::none()))
                button type="submit" { (i18n::t(l, "page.new")) }
            }
        }
    }
}

// ---------------------------------------------------------------- showing

/// What rendering a page needs to know.
struct Ctx<'a> {
    opened: &'a Opened,
    all: &'a [Component],
    params: &'a Params,
    edit: bool,
}

impl Ctx<'_> {
    fn l(&self) -> Locale {
        self.opened.inside.visitor.locale
    }

    /// Where the page is, as shown or on the canvas.
    fn here(&self) -> String {
        if self.edit {
            format!("{}/edit", self.opened.base())
        } else {
            self.opened.base()
        }
    }
}

fn grid(ctx: &Ctx, parent: Option<i64>, slot: i32) -> Markup {
    let children = ctx
        .all
        .iter()
        .filter(|c| c.parent == parent && c.slot == slot);
    html! {
        div.nx-page-grid data-parent=[parent] data-slot=(slot) {
            @for c in children { (cell(ctx, c)) }
        }
    }
}

fn cell(ctx: &Ctx, c: &Component) -> Markup {
    let l = ctx.l();
    let base = ctx.opened.base();
    let width = c.width.clamp(1, COLUMNS);
    html! {
        div class={ "nx-cell nx-w-" (width) } data-id=(c.id) data-kind=(c.kind.as_str()) data-width=(width) {
            @if ctx.edit {
                div.nx-cell-tools {
                    span.nx-drag title=(i18n::t(l, "component.drag")) aria-hidden="true" { "⠿" }
                    span.nx-cell-kind { (kind_label(l, c.kind)) }
                    a href={ (base) "/c/" (c.id) "/settings" } hx-get={ (base) "/c/" (c.id) "/settings" }
                      hx-target="#nx-panel" { (i18n::t(l, "component.settings")) }
                    form.nx-inline hx-delete={ (base) "/c/" (c.id) } hx-target="#nx-canvas" hx-swap="outerHTML"
                      hx-confirm=(i18n::t(l, "component.remove_confirm")) {
                        button.nx-link type="submit" { (i18n::t(l, "component.remove")) }
                    }
                }
            }
            @if !c.def.title.is_empty() && c.kind != Kind::Container {
                h3.nx-cell-title { (c.def.title) }
            }
            (body(ctx, c))
            @if ctx.edit {
                span.nx-resize title=(i18n::t(l, "component.resize")) aria-hidden="true" {}
            }
        }
    }
}

fn body(ctx: &Ctx, c: &Component) -> Markup {
    let l = ctx.l();
    let opened = ctx.opened;
    let unset = || html! { p.nx-note { (i18n::t(l, "component.not_set_up")) } };
    match c.kind {
        Kind::Text => {
            if c.def.text.is_empty() {
                return if ctx.edit {
                    unset()
                } else {
                    html! {}
                };
            }
            let lines: Vec<&str> = c.def.text.lines().collect();
            let inner = html! {
                @for (at, line) in lines.iter().enumerate() {
                    @if at > 0 { br; }
                    (line)
                }
            };
            match c.def.style {
                TextStyle::Heading => html! { h2.nx-page-heading { (inner) } },
                TextStyle::Note => html! { p.nx-note { (inner) } },
                TextStyle::Text => html! { p.nx-page-text { (inner) } },
            }
        }
        Kind::Button if c.def.script.is_empty() => unset(),
        Kind::Button => crate::scripts::button(
            &opened.inside,
            &opened.app,
            "",
            &c.def.label,
            &c.def.script,
            None,
            None,
        ),
        Kind::Custom if c.def.script.is_empty() => unset(),
        Kind::Custom => crate::components::custom(
            &opened.inside,
            &opened.app,
            &c.def.script,
            &c.def.props,
            None,
            None,
        ),
        Kind::View | Kind::Metric | Kind::Input => {
            let reads = !c.def.table.is_empty();
            if !reads && c.kind != Kind::Input {
                return unset();
            }
            if !reads {
                // A typed input reads nothing: it is part of the page.
                return input(ctx.params, &ctx.here(), c, &[]);
            }
            let url = format!("{}/c/{}{}", opened.base(), c.id, ctx.params.query(None));
            html! {
                div.nx-component hx-get=(url) hx-trigger="load, nx:stale" hx-target="this"
                  data-tables=(c.def.table) data-here=(ctx.here()) {
                    p.nx-note { (i18n::t(l, "component.loading")) }
                }
            }
        }
        Kind::Container => html! {
            @if !c.def.title.is_empty() { h3.nx-cell-title { (c.def.title) } }
            (grid(ctx, Some(c.id), 0))
        },
        Kind::Tabs => {
            let open = ctx
                .params
                .tab(c.id)
                .min(c.def.sections.len().saturating_sub(1));
            let here = ctx.here();
            html! {
                div.nx-tabs role="tablist" {
                    @for (at, name) in c.def.sections.iter().enumerate() {
                        @let to = format!("{here}{}", ctx.params.query(Some((c.id, at))));
                        a.nx-tab role="tab" href=(to) hx-get=(to) hx-target="#nx-content" hx-push-url="true"
                          aria-selected=(if at == open { "true" } else { "false" }) {
                            @if name.is_empty() { (at + 1) } @else { (name) }
                        }
                    }
                }
                div.nx-tab-panel role="tabpanel" { (grid(ctx, Some(c.id), open as i32)) }
            }
        }
        Kind::Accordion => html! {
            @for (at, name) in c.def.sections.iter().enumerate() {
                details.nx-section open[ctx.edit || at == 0] {
                    summary { @if name.is_empty() { (at + 1) } @else { (name) } }
                    (grid(ctx, Some(c.id), at as i32))
                }
            }
        },
    }
}

/// An input: a form that sends the page to itself with the parameter set,
/// either typed or chosen among `choices` (value, label).
fn input(params: &Params, here: &str, c: &Component, choices: &[(String, String)]) -> Markup {
    let current = params.get(&c.def.param).unwrap_or("");
    let label = if c.def.label.is_empty() {
        c.def.param.clone()
    } else {
        c.def.label.clone()
    };
    html! {
        form.nx-page-input method="get" action=(here) hx-get=(here) hx-target="#nx-content"
          hx-push-url="true" hx-trigger="change, submit" {
            (params.hidden_but(&c.def.param))
            label.nx-field {
                span.nx-field-label { (label) }
                @if choices.is_empty() && c.def.field.is_empty() {
                    input type="search" name=(c.def.param) value=(current);
                } @else {
                    select name=(c.def.param) {
                        option value="" { "—" }
                        @for (value, text) in choices {
                            option value=(value) selected[value == current] { (text) }
                        }
                    }
                }
            }
        }
    }
}

/// The tables the components of a page read, for its live stream.
fn tables_read(all: &[Component]) -> Vec<String> {
    let mut tables: Vec<String> = all
        .iter()
        .filter(|c| c.kind.reads() || (c.kind == Kind::Input && !c.def.table.is_empty()))
        .map(|c| c.def.table.clone())
        .filter(|t| !t.is_empty())
        .collect();
    tables.sort();
    tables.dedup();
    tables
}

fn shown(opened: &Opened, all: &[Component], params: &Params, edit: bool) -> Markup {
    let ctx = Ctx {
        opened,
        all,
        params,
        edit,
    };
    let inside = &opened.inside;
    let tables = tables_read(all);
    let live = (!tables.is_empty()).then(|| {
        format!(
            "/w/{}/events?app={}&tables={}&last={}",
            inside.ws(),
            opened.app.internal_name,
            tables.join(","),
            inside.live_at
        )
    });
    html! {
        div #nx-page data-live=[live] {
            (grid(&ctx, None, 0))
        }
    }
}

/// `GET /w/{ws}/a/{app}/pages/{page}` — the page.
pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, page)): Path<(String, String, String)>,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    let (opened, mut tx) = opened!(state, session, ws, app, page, false);
    let all = match pages::components(&mut tx, opened.page.id).await {
        Ok(all) => all,
        Err(e) => return respond(&e, &opened.inside.visitor),
    };
    let params = Params::read(query);
    let l = opened.inside.visitor.locale;
    let content = html! {
        div.nx-page-head {
            h1 { (opened.page.name) }
            @if opened.inside.admin() {
                a href={ (opened.base()) "/edit" (params.query(None)) } { (i18n::t(l, "page.edit")) }
            }
        }
        (shown(&opened, &all, &params, false))
    };
    opened.inside.page(
        &opened.page.name,
        Some(&opened.app.internal_name),
        content,
        None,
    )
}

/// `GET …/pages/{page}/c/{component}` — a component that reads records,
/// with the page's parameters.
pub async fn component(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, page, id)): Path<(String, String, String, String)>,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    let (opened, mut tx) = opened!(state, session, ws, app, page, false);
    let Ok(id) = id.parse::<i64>() else {
        return respond(&crate::view::bad_request(), &opened.inside.visitor);
    };
    let c = match pages::component(&mut tx, opened.page.id, id).await {
        Ok(c) => c,
        Err(e) => return respond(&e, &opened.inside.visitor),
    };
    let params = Params::read(query);
    let read = read_component(&opened, &mut tx, &c, &params).await;
    let inside = &opened.inside;
    match read {
        Ok(body) => fragment(body),
        // Gone, renamed or not for this visitor: the component says so, the page stays.
        Err(e) if e.kind != ErrorKind::Internal => fragment(html! {
            p.nx-note.nx-component-problem { (message(&e, inside.visitor.locale, &inside.visitor.request_id)) }
        }),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// The filters of a component with the values the page has for them.
fn filters_now(def: &ComponentDef, params: &Params) -> Vec<(String, String, String)> {
    def.filters
        .iter()
        .filter_map(|f| {
            params
                .get(&f.param)
                .map(|v| (f.field.clone(), f.test.clone(), v.to_string()))
        })
        .collect()
}

async fn read_component(
    opened: &Opened,
    tx: &mut Tx,
    c: &Component,
    params: &Params,
) -> Result<Markup, Error> {
    let Opened { inside, app, page } = opened;
    let here = format!(
        "/w/{}/a/{}/pages/{}",
        inside.ws(),
        app.internal_name,
        page.internal_name
    );
    let on = crate::view::OnPage {
        app: &app.internal_name,
        table: &c.def.table,
        view: &c.def.view,
        filters: filters_now(&c.def, params),
        rows: c.def.rows.unwrap_or(no50kyear_core::page::ROWS_DEFAULT),
        at: params.get("at").map(str::to_string),
        span: params.get("span").map(str::to_string),
    };
    match c.kind {
        Kind::View => crate::view::on_page(inside, tx, &on).await,
        Kind::Metric => {
            let (value, what) =
                crate::view::metric_on_page(inside, tx, &on, c.def.measure.as_ref()).await?;
            Ok(html! {
                div.nx-metric {
                    span.nx-metric-value { (value) }
                    @if c.def.title.is_empty() { span.nx-metric-label { (what) } }
                }
            })
        }
        Kind::Input => {
            let choices = crate::view::offered_on_page(inside, tx, &on, &c.def.field).await?;
            Ok(input(params, &here, c, &choices))
        }
        _ => Err(Error::new(ErrorKind::NotFound, "component.not_found")),
    }
}

// ---------------------------------------------------------------- the canvas

fn canvas(opened: &Opened, all: &[Component], params: &Params) -> Markup {
    let l = opened.inside.visitor.locale;
    let base = opened.base();
    html! {
        div #nx-canvas data-place={ (base) "/c/{id}/place" } data-width={ (base) "/c/{id}/width" }
          data-columns=(COLUMNS) {
            div.nx-palette role="toolbar" aria-label=(i18n::t(l, "component.palette")) {
                @for kind in Kind::ALL {
                    form.nx-inline hx-post={ (base) "/components" } hx-target="#nx-canvas" hx-swap="outerHTML" {
                        input type="hidden" name="kind" value=(kind.as_str());
                        button type="submit" data-kind=(kind.as_str()) { "+ " (kind_label(l, kind)) }
                    }
                }
            }
            @if all.is_empty() {
                p.nx-note { (i18n::t(l, "page.empty")) }
            }
            (shown(opened, all, params, true))
        }
    }
}

/// `GET …/pages/{page}/edit` — the canvas, for administrators.
pub async fn edit(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, page)): Path<(String, String, String)>,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    let (opened, mut tx) = opened!(state, session, ws, app, page, true);
    editing(&opened, &mut tx, &Params::read(query), None).await
}

/// The canvas as a page, with a panel beside it.
async fn editing(opened: &Opened, tx: &mut Tx, params: &Params, panel: Option<Markup>) -> Response {
    let all = match pages::components(tx, opened.page.id).await {
        Ok(all) => all,
        Err(e) => return respond(&e, &opened.inside.visitor),
    };
    let l = opened.inside.visitor.locale;
    let base = opened.base();
    let content = html! {
        div.nx-page-head {
            h1 { (i18n::t_with(l, "page.edit_title", &[("page", opened.page.name.clone())])) }
            a href={ (base) "/settings" } hx-get={ (base) "/settings" } hx-target="#nx-panel" { (i18n::t(l, "page.settings")) }
            " · "
            a href={ (base) (params.query(None)) } { (i18n::t(l, "page.done")) }
        }
        p.nx-note { (i18n::t(l, "page.edit_hint")) }
        (canvas(opened, &all, params))
    };
    opened.inside.page(
        &opened.page.name,
        Some(&opened.app.internal_name),
        content,
        panel,
    )
}

/// After a change on the canvas: the canvas as it is now (read before the
/// commit, on the same transaction), or the message.
async fn canvas_after(opened: Opened, mut tx: Tx, done: Result<(), Error>) -> Response {
    let read = async {
        done?;
        let all = pages::components(&mut tx, opened.page.id).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(all)
    }
    .await;
    match read {
        Ok(all) => fragment(canvas(&opened, &all, &Params::default())),
        Err(e) => respond(&e, &opened.inside.visitor),
    }
}

#[derive(Deserialize)]
pub struct NewComponent {
    kind: String,
}

/// `POST …/pages/{page}/components` — a new component at the end of the page.
pub async fn add(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, page)): Path<(String, String, String)>,
    axum::Form(given): axum::Form<NewComponent>,
) -> Response {
    let (opened, mut tx) = opened!(state, session, ws, app, page, true);
    let done = async {
        let kind = Kind::parse(&given.kind).ok_or_else(crate::view::bad_request)?;
        let place = Place {
            parent: None,
            slot: 0,
            index: usize::MAX,
        };
        pages::add_component(
            &mut tx,
            &opened.inside.catalog,
            opened.page.id,
            kind,
            &place,
        )
        .await
        .map(|_| ())
    }
    .await;
    canvas_after(opened, tx, done).await
}

#[derive(Deserialize)]
pub struct Placed {
    #[serde(default)]
    parent: String,
    #[serde(default)]
    slot: i32,
    #[serde(default)]
    index: usize,
}

fn component_id(text: &str) -> Result<i64, Error> {
    text.parse().map_err(|_| crate::view::bad_request())
}

/// `PATCH …/c/{component}/place` — the component dropped somewhere.
pub async fn place(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, page, id)): Path<(String, String, String, String)>,
    axum::Form(given): axum::Form<Placed>,
) -> Response {
    let (opened, mut tx) = opened!(state, session, ws, app, page, true);
    let done = async {
        let id = component_id(&id)?;
        let parent = match given.parent.trim() {
            "" => None,
            p => Some(component_id(p)?),
        };
        let place = Place {
            parent,
            slot: given.slot,
            index: given.index,
        };
        pages::place_component(&mut tx, &opened.inside.catalog, opened.page.id, id, &place).await
    }
    .await;
    canvas_after(opened, tx, done).await
}

#[derive(Deserialize)]
pub struct Width {
    width: i32,
}

/// `PATCH …/c/{component}/width` — the component made wider or narrower.
pub async fn width(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, page, id)): Path<(String, String, String, String)>,
    axum::Form(given): axum::Form<Width>,
) -> Response {
    let (opened, mut tx) = opened!(state, session, ws, app, page, true);
    let done = async {
        let id = component_id(&id)?;
        pages::resize_component(
            &mut tx,
            &opened.inside.catalog,
            opened.page.id,
            id,
            given.width,
        )
        .await
    }
    .await;
    canvas_after(opened, tx, done).await
}

/// `DELETE …/c/{component}` — the component and what it holds removed.
pub async fn remove(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, page, id)): Path<(String, String, String, String)>,
) -> Response {
    let (opened, mut tx) = opened!(state, session, ws, app, page, true);
    let done = async {
        let id = component_id(&id)?;
        pages::remove_component(&mut tx, &opened.inside.catalog, opened.page.id, id).await
    }
    .await;
    canvas_after(opened, tx, done).await
}

// ---------------------------------------------------------------- settings

#[derive(Deserialize, Default)]
pub struct NewPage {
    #[serde(default)]
    name: String,
}

/// `POST /w/{ws}/a/{app}/pages` — a new page, then its canvas.
pub async fn create(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app)): Path<(String, String)>,
    axum::Form(given): axum::Form<NewPage>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let app = match inside.app(&app) {
        Ok(app) => app.clone(),
        Err(answer) => return *answer,
    };
    let input = PageInput {
        name: given.name.clone(),
        ..PageInput::default()
    };
    let made = async {
        let name = pages::create_page(&mut tx, &inside.catalog, app.id, &input).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(name)
    }
    .await;
    let visitor = &inside.visitor;
    match made {
        Ok(name) => page::go(
            visitor,
            &format!(
                "/w/{}/a/{}/pages/{name}/edit",
                inside.ws(),
                app.internal_name
            ),
        ),
        Err(e) if Problems::belongs_in_form(&e) => {
            let l = visitor.locale;
            let new = format!("/w/{}/a/{}/pages", inside.ws(), app.internal_name);
            let problems = Problems::of(&e, visitor);
            let form = html! {
                form.nx-form.nx-inline method="post" action=(new) hx-post=(new) hx-target="this" hx-swap="outerHTML" {
                    (form_start(&inside.principal.csrf(), &problems))
                    (field(&i18n::t(l, "page.new_name"), "name", "text", &given.name, true, &problems))
                    button type="submit" { (i18n::t(l, "page.new")) }
                }
            };
            page::form_again(
                &e,
                visitor,
                &inside.principal,
                &i18n::t(l, "page.new"),
                form,
            )
        }
        Err(e) => respond(&e, visitor),
    }
}

/// What the settings form of a page holds.
struct PageForm {
    name: String,
    internal_name: String,
    hidden: bool,
    roles: Option<Vec<String>>,
    rev: i64,
}

fn page_panel(
    opened: &Opened,
    given: &PageForm,
    roles: &[(String, String)],
    problems: &Problems,
) -> Markup {
    let l = opened.inside.visitor.locale;
    let base = opened.base();
    html! {
        h2 { (i18n::t(l, "page.settings")) }
        form.nx-form hx-put=(base) hx-target="this" hx-swap="outerHTML" {
            (form_start(&opened.inside.principal.csrf(), problems))
            input type="hidden" name="rev" value=(given.rev);
            (field(&i18n::t(l, "form.name"), "name", "text", &given.name, true, problems))
            (field(&i18n::t(l, "form.internal_name"), "internal_name", "text", &given.internal_name, false, problems))
            label.nx-check {
                input type="checkbox" name="hidden" value="1" checked[given.hidden];
                span { (i18n::t(l, "page.hidden_from_navigation")) }
            }
            (role_limit(&i18n::t(l, "page.roles"), &i18n::t(l, "page.roles_limit"), "roles", roles, given.roles.as_deref()))
            @if let Some(problem) = problems.field("roles") {
                span.nx-field-error role="alert" { (problem) }
            }
            button type="submit" { (i18n::t(l, "form.save")) }
        }
        form.nx-form hx-delete=(base) hx-confirm=(i18n::t(l, "page.delete_confirm")) {
            button.nx-danger type="submit" { (i18n::t(l, "page.delete")) }
        }
    }
}

/// `GET …/pages/{page}/settings` — the settings of a page, in the panel.
pub async fn settings(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, page)): Path<(String, String, String)>,
) -> Response {
    let (opened, mut tx) = opened!(state, session, ws, app, page, true);
    let roles = role_choices(&state, &opened.inside).await;
    let given = PageForm {
        name: opened.page.name.clone(),
        internal_name: opened.page.internal_name.clone(),
        hidden: opened.page.hidden,
        roles: opened.page.roles.clone(),
        rev: opened.page.rev,
    };
    let panel = page_panel(&opened, &given, &roles, &Problems::none());
    editing(&opened, &mut tx, &Params::default(), Some(panel)).await
}

fn pair<'p>(pairs: &'p [(String, String)], name: &str) -> &'p str {
    pairs
        .iter()
        .find(|(n, _)| n == name)
        .map_or("", |(_, v)| v.as_str())
}

/// `PUT …/pages/{page}` — saves the settings of a page.
pub async fn save(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, page)): Path<(String, String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let (opened, mut tx) = opened!(state, session, ws, app, page, true);
    let given = PageForm {
        name: pair(&pairs, "name").to_string(),
        internal_name: pair(&pairs, "internal_name").to_string(),
        hidden: !pair(&pairs, "hidden").is_empty(),
        roles: sent_roles(pairs.iter().map(|(n, v)| (n.as_str(), v.as_str())), "roles"),
        rev: pair(&pairs, "rev").parse().unwrap_or(0),
    };
    let input = PageInput {
        name: given.name.clone(),
        internal_name: given.internal_name.clone(),
        hidden: given.hidden,
        roles: given.roles.clone(),
    };
    let saved = async {
        let name = pages::update_page(
            &mut tx,
            &opened.inside.catalog,
            opened.page.id,
            given.rev,
            &input,
        )
        .await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(name)
    }
    .await;
    let visitor = &opened.inside.visitor;
    match saved {
        Ok(name) => page::go(
            visitor,
            &format!(
                "/w/{}/a/{}/pages/{name}/edit",
                opened.inside.ws(),
                opened.app.internal_name
            ),
        ),
        Err(e) if Problems::belongs_in_form(&e) => {
            let roles = role_choices(&state, &opened.inside).await;
            let panel = page_panel(&opened, &given, &roles, &Problems::of(&e, visitor));
            let l = visitor.locale;
            page::form_again(
                &e,
                visitor,
                &opened.inside.principal,
                &i18n::t(l, "page.settings"),
                panel,
            )
        }
        Err(e) => respond(&e, visitor),
    }
}

/// `DELETE …/pages/{page}` — removes the page, then the app.
pub async fn delete(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, page)): Path<(String, String, String)>,
) -> Response {
    let (opened, mut tx) = opened!(state, session, ws, app, page, true);
    let done = async {
        pages::delete_page(&mut tx, &opened.inside.catalog, opened.page.id).await?;
        tx.commit().await.map_err(Error::internal)
    }
    .await;
    match done {
        Ok(()) => page::go(
            &opened.inside.visitor,
            &format!("/w/{}/a/{}", opened.inside.ws(), opened.app.internal_name),
        ),
        Err(e) => respond(&e, &opened.inside.visitor),
    }
}

/// The settings form of a component, for its kind.
fn component_panel(
    opened: &Opened,
    c: &Component,
    given: &ComponentDef,
    width: i32,
    problems: &Problems,
) -> Markup {
    let inside = &opened.inside;
    let l = inside.visitor.locale;
    let catalog = &inside.plain;
    let base = opened.base();
    let tables: Vec<_> = catalog
        .tables()
        .iter()
        .filter(|t| t.app_id == opened.app.id && t.state == TableState::Active)
        .collect();
    let chosen_table = tables.iter().find(|t| t.internal_name == given.table);
    let fields: Vec<(String, String)> = chosen_table
        .map(|t| {
            t.active_fields()
                .filter(|f| f.physical_column.is_some() && f.state == FieldState::Active)
                .map(|f| (f.internal_name.clone(), f.name.clone()))
                .collect()
        })
        .unwrap_or_default();
    let mut sources: Vec<(String, String)> = vec![(String::new(), String::new())];
    for t in &tables {
        if c.kind == Kind::Metric {
            sources.push((
                format!("{}/", t.internal_name),
                format!("{} · {}", t.name, i18n::t(l, "component.every_record")),
            ));
        }
        for v in catalog.views(t.id) {
            sources.push((
                format!("{}/{}", t.internal_name, v.internal_name),
                format!("{} · {}", t.name, v.name),
            ));
        }
    }
    let source = if given.table.is_empty() {
        String::new()
    } else {
        format!("{}/{}", given.table, given.view)
    };
    let mut measures = vec![(String::new(), i18n::t(l, "chart.count"))];
    for f in chosen_table
        .into_iter()
        .flat_map(|t| t.active_fields())
        .filter(|f| f.ty == FieldType::Number)
    {
        for a in [
            Aggregate::Sum,
            Aggregate::Avg,
            Aggregate::Min,
            Aggregate::Max,
        ] {
            measures.push((
                format!("{}:{}", a.as_str(), f.internal_name),
                format!("{} · {}", aggregate_label(l, a), f.name),
            ));
        }
    }
    let measure = given
        .measure
        .as_ref()
        .map(|m| format!("{}:{}", m.aggregate.as_str(), m.field))
        .unwrap_or_default();
    let mut offers = vec![(String::new(), i18n::t(l, "component.typed"))];
    for t in &tables {
        for f in t.active_fields().filter(|f| {
            matches!(
                f.ty,
                FieldType::Choice
                    | FieldType::MultiChoice
                    | FieldType::LinkOne
                    | FieldType::User
                    | FieldType::Bool
            )
        }) {
            offers.push((
                format!("{}/{}", t.internal_name, f.internal_name),
                format!("{} · {}", t.name, f.name),
            ));
        }
    }
    let offer = if given.field.is_empty() {
        String::new()
    } else {
        format!("{}/{}", given.table, given.field)
    };
    let width_choices: Vec<(String, String)> = (1..=COLUMNS)
        .map(|w| (w.to_string(), format!("{w} / {COLUMNS}")))
        .collect();
    html! {
        h2 { (kind_label(l, c.kind)) }
        form.nx-form hx-put={ (base) "/c/" (c.id) } hx-target="this" hx-swap="outerHTML" {
            (form_start(&inside.principal.csrf(), problems))
            input type="hidden" name="rev" value=(c.rev);
            (field(&i18n::t(l, "component.title"), "title", "text", &given.title, false, problems))
            (select(&i18n::t(l, "component.width"), "width", &width_choices, &width.to_string(), problems))
            @match c.kind {
                Kind::Text => {
                    (textarea(&i18n::t(l, "component.text"), "text", &given.text, false, problems))
                    (select(&i18n::t(l, "component.style"), "style",
                        &TextStyle::ALL.iter().map(|s| (s.as_str().to_string(), style_label(l, *s))).collect::<Vec<_>>(),
                        given.style.as_str(), problems))
                }
                Kind::Button => {
                    (field(&i18n::t(l, "component.label"), "label", "text", &given.label, true, problems))
                    (select(&i18n::t(l, "component.script"), "script",
                        &std::iter::once((String::new(), String::new())).chain(
                            catalog.scripts(opened.app.id).filter(|s| s.kind == "button")
                                .map(|s| (s.internal_name.clone(), s.name.clone()))).collect::<Vec<_>>(),
                        &given.script, problems))
                }
                Kind::View | Kind::Metric => {
                    (select(&i18n::t(l, "component.source"), "source", &sources, &source, problems))
                    @if let Some(problem) = problems.field("table").or(problems.field("view")) {
                        span.nx-field-error role="alert" { (problem) }
                    }
                    @if c.kind == Kind::View {
                        (field(&i18n::t(l, "component.rows"), "rows", "number",
                            &given.rows.unwrap_or(no50kyear_core::page::ROWS_DEFAULT).to_string(), false, problems))
                    } @else {
                        (select(&i18n::t(l, "component.measure"), "measure", &measures, &measure, problems))
                    }
                    @if chosen_table.is_some() {
                        fieldset.nx-view-part {
                            legend { (i18n::t(l, "component.filters")) }
                            p.nx-note { (i18n::t(l, "component.filters_hint")) }
                            @let tests: Vec<(String, String)> = PARAM_TESTS.iter().map(|t| (t.to_string(), test_label(l, t))).collect();
                            @let with_none: Vec<(String, String)> = std::iter::once((String::new(), String::new())).chain(fields.iter().cloned()).collect();
                            @for at in 0..FILTERS_MAX {
                                @let f = given.filters.get(at);
                                div.nx-filter-row {
                                    (select(&i18n::t(l, "component.filter_field"), &format!("filter_field_{at}"), &with_none, f.map_or("", |f| f.field.as_str()), problems))
                                    (select(&i18n::t(l, "component.filter_test"), &format!("filter_test_{at}"), &tests, f.map_or("eq", |f| f.test.as_str()), problems))
                                    (field(&i18n::t(l, "component.filter_param"), &format!("filter_param_{at}"), "text", f.map_or("", |f| f.param.as_str()), false, problems))
                                }
                            }
                            @if let Some(problem) = problems.field("filters") {
                                span.nx-field-error role="alert" { (problem) }
                            }
                        }
                    } @else {
                        p.nx-note { (i18n::t(l, "component.filters_later")) }
                    }
                    @if let Some(problem) = problems.field("measure") {
                        span.nx-field-error role="alert" { (problem) }
                    }
                }
                Kind::Input => {
                    (field(&i18n::t(l, "component.label"), "label", "text", &given.label, false, problems))
                    (field(&i18n::t(l, "component.param"), "param", "text", &given.param, true, problems))
                    (select(&i18n::t(l, "component.offer"), "offer", &offers, &offer, problems))
                    @if let Some(problem) = problems.field("field").or(problems.field("table")) {
                        span.nx-field-error role="alert" { (problem) }
                    }
                }
                Kind::Tabs | Kind::Accordion => {
                    (textarea(&i18n::t(l, "component.sections"), "sections", &given.sections.join("\n"), true, problems))
                    p.nx-note { (i18n::t(l, "component.sections_hint")) }
                }
                Kind::Custom => {
                    (select(&i18n::t(l, "component.custom"), "script",
                        &std::iter::once((String::new(), String::new())).chain(
                            catalog.scripts(opened.app.id).filter(|s| s.kind == "component")
                                .map(|s| (s.internal_name.clone(), s.name.clone()))).collect::<Vec<_>>(),
                        &given.script, problems))
                    @let names = prop_names(catalog.script(opened.app.id, &given.script), &given.props);
                    @if names.is_empty() {
                        p.nx-note { (i18n::t(l, "component.props_none")) }
                    } @else {
                        fieldset.nx-view-part {
                            legend { (i18n::t(l, "component.props")) }
                            @for name in &names {
                                (field(name, &format!("prop.{name}"), "text",
                                    given.props.get(name).map_or("", String::as_str), false, problems))
                            }
                        }
                    }
                    @if let Some(problem) = problems.field("props") {
                        span.nx-field-error role="alert" { (problem) }
                    }
                    p.nx-note { (i18n::t(l, "component.props_hint")) }
                }
                Kind::Container => {}
            }
            button type="submit" { (i18n::t(l, "form.save")) }
        }
    }
}

/// The props a custom component's settings show: those its published
/// version declares, then any others a value is kept for.
fn prop_names(
    found: Option<&no50kyear_core::catalog::Script>,
    given: &std::collections::BTreeMap<String, String>,
) -> Vec<String> {
    let mut names: Vec<String> = found.map(|s| s.props.clone()).unwrap_or_default();
    for k in given.keys() {
        if !names.contains(k) {
            names.push(k.clone());
        }
    }
    names
}

/// The settings as the form sent them.
fn sent_def(kind: Kind, pairs: &[(String, String)]) -> ComponentDef {
    let get = |name: &str| pair(pairs, name).to_string();
    let mut def = ComponentDef {
        title: get("title"),
        text: get("text").replace("\r\n", "\n"),
        style: TextStyle::parse(pair(pairs, "style")).unwrap_or_default(),
        label: get("label"),
        script: get("script"),
        param: get("param"),
        ..ComponentDef::default()
    };
    match kind {
        Kind::View | Kind::Metric => {
            let (table, view) = pair(pairs, "source").split_once('/').unwrap_or(("", ""));
            def.table = table.to_string();
            def.view = view.to_string();
            def.rows = pair(pairs, "rows").trim().parse().ok().or(Some(0));
            if kind == Kind::Metric {
                def.rows = None;
            }
            def.measure = pair(pairs, "measure").split_once(':').and_then(|(a, f)| {
                Some(Measure {
                    field: f.to_string(),
                    aggregate: Aggregate::parse(a)?,
                })
            });
            for at in 0..FILTERS_MAX {
                let field = get(&format!("filter_field_{at}"));
                if field.trim().is_empty() {
                    continue;
                }
                def.filters.push(ParamFilter {
                    field,
                    test: get(&format!("filter_test_{at}")),
                    param: get(&format!("filter_param_{at}")),
                });
            }
        }
        Kind::Input => {
            if let Some((table, field)) = pair(pairs, "offer").split_once('/') {
                def.table = table.to_string();
                def.field = field.to_string();
            }
        }
        Kind::Custom => {
            def.props = pairs
                .iter()
                .filter_map(|(k, v)| Some((k.strip_prefix("prop.")?.to_string(), v.clone())))
                .collect();
        }
        Kind::Tabs | Kind::Accordion => {
            def.sections = pair(pairs, "sections")
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect();
        }
        _ => {}
    }
    def
}

/// `GET …/c/{component}/settings` — the settings of a component, in the panel.
pub async fn component_settings(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, page, id)): Path<(String, String, String, String)>,
) -> Response {
    let (opened, mut tx) = opened!(state, session, ws, app, page, true);
    let found = async {
        let id = component_id(&id)?;
        pages::component(&mut tx, opened.page.id, id).await
    }
    .await;
    let c = match found {
        Ok(c) => c,
        Err(e) => return respond(&e, &opened.inside.visitor),
    };
    let panel = component_panel(&opened, &c, &c.def, c.width, &Problems::none());
    editing(&opened, &mut tx, &Params::default(), Some(panel)).await
}

/// `PUT …/c/{component}` — saves the settings of a component, then the canvas.
pub async fn configure(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, page, id)): Path<(String, String, String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let (opened, mut tx) = opened!(state, session, ws, app, page, true);
    let found = async {
        let id = component_id(&id)?;
        pages::component(&mut tx, opened.page.id, id).await
    }
    .await;
    let c = match found {
        Ok(c) => c,
        Err(e) => return respond(&e, &opened.inside.visitor),
    };
    let def = sent_def(c.kind, &pairs);
    let rev: i64 = pair(&pairs, "rev").parse().unwrap_or(0);
    let width: i32 = pair(&pairs, "width").parse().unwrap_or(c.width);
    let catalog = &opened.inside.catalog;
    let saved = async {
        pages::configure_component(
            &mut tx,
            catalog,
            opened.app.id,
            opened.page.id,
            c.id,
            rev,
            &def,
        )
        .await?;
        if width != c.width {
            pages::resize_component(&mut tx, catalog, opened.page.id, c.id, width).await?;
        }
        tx.commit().await.map_err(Error::internal)
    }
    .await;
    let visitor = &opened.inside.visitor;
    match saved {
        Ok(()) => page::go(visitor, &format!("{}/edit", opened.base())),
        Err(e) if Problems::belongs_in_form(&e) => {
            let panel = component_panel(&opened, &c, &def, width, &Problems::of(&e, visitor));
            let l = visitor.locale;
            page::form_again(
                &e,
                visitor,
                &opened.inside.principal,
                &kind_label(l, c.kind),
                panel,
            )
        }
        Err(e) => respond(&e, visitor),
    }
}
