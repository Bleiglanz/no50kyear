// SPDX-License-Identifier: MIT OR Apache-2.0

//! The browser scripts of an app (plan 5.5).
//!
//! For administrators, in builder mode: `/w/{ws}/a/{app}/scripts` lists
//! them and makes a new one, `…/scripts/{script}` is the editor (GET; PUT
//! saves the draft, DELETE removes the script), `…/publish` saves and
//! publishes, `…/versions/{n}` shows a published version (GET) and makes it
//! the draft again (POST). The editor is a text area the code editor island
//! (`assets/js/editor.js`) turns into CodeMirror with TypeScript checking;
//! it holds nothing — what is saved is what the text area holds.
//!
//! For whoever uses the app: `/_nx/w/{ws}/a/{app}/scripts/{script}.js` is
//! the published version of a script as an ES module (an administrator
//! gets the draft with `?draft=1`), `/_nx/w/{ws}/a/{app}/nx.d.ts` the
//! types of the `nx` API with the app's tables as the visitor may use
//! them. Both are behind the app's access like its pages.

use crate::error::respond;
use crate::page::{self, Problems, field, form_start, select};
use crate::session::{AppState, SessionTx};
use crate::workspace::Inside;
use axum::extract::{Path, Query, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use maud::{Markup, html};
use no50kyear_core::catalog::{App, TableState};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::format;
use no50kyear_core::i18n::{self, Locale};
use no50kyear_records::Records;
use no50kyear_script::{self as script, Draft, Kind, Module, Parts, Version};
use serde::Deserialize;

fn kind_label(l: Locale, kind: Kind) -> String {
    match kind {
        Kind::Button => i18n::t(l, "script.kind_button"),
        Kind::Globals => i18n::t(l, "script.kind_globals"),
        Kind::OnOpen => i18n::t(l, "script.kind_on_open"),
        Kind::Server => i18n::t(l, "script.kind_server"),
        Kind::Component => i18n::t(l, "script.kind_component"),
    }
}

fn base(inside: &Inside, app: &App) -> String {
    format!("/w/{}/a/{}/scripts", inside.ws(), app.internal_name)
}

/// The address a published script is loaded from; `?v=` makes it new for
/// every version, so it can be kept by the browser.
pub(crate) fn module_url(ws: i64, app: &str, script: &str, version: i32) -> String {
    format!("/_nx/w/{ws}/a/{app}/scripts/{script}.js?v={version}")
}

/// A button that runs a button script of the app: pressed, `nx.js` loads
/// the published version and calls it with the table, the record and the
/// view. A script that is gone or not published gives a button that says
/// so and does nothing.
pub(crate) fn button(
    inside: &Inside,
    app: &App,
    table: &str,
    label: &str,
    script: &str,
    record: Option<i64>,
    view: Option<&str>,
) -> Markup {
    let found = inside
        .catalog
        .script(app.id, script)
        .filter(|s| s.kind == "button" && s.published > 0);
    match found {
        Some(s) => html! {
            button.nx-script-button type="button"
              data-nx-script=(module_url(inside.ws(), &app.internal_name, &s.internal_name, s.published))
              data-nx-table=(table) data-nx-record=[record] data-nx-view=[view] { (label) }
        },
        None => html! {
            button.nx-script-button type="button" disabled
              title=(i18n::t(inside.visitor.locale, "script.missing")) { (label) }
        },
    }
}

/// Opens the workspace and the app, for administrators only.
async fn opened(
    state: &AppState,
    session: SessionTx,
    ws: &str,
    app: &str,
) -> Result<(Inside, sqlx::Transaction<'static, sqlx::Postgres>, App), Box<Response>> {
    let (inside, tx) = Inside::open_with_tx(state, session, ws).await?;
    let app = inside.app(app)?.clone();
    if !inside.admin() {
        return Err(Box::new(inside.forbidden()));
    }
    Ok((inside, tx, app))
}

fn state_line(l: Locale, module: &Module, draft: Option<&Draft>) -> String {
    match (module.published, draft.is_some_and(|d| d.unpublished)) {
        (0, _) => i18n::t(l, "script.not_published"),
        (n, true) => i18n::t_with(l, "script.draft_differs", &[("version", n.to_string())]),
        (n, false) => i18n::t_with(l, "script.runs", &[("version", n.to_string())]),
    }
}

/// The list of an app's scripts, and the form that makes one.
pub async fn list(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app)): Path<(String, String)>,
) -> Response {
    let (inside, mut tx, app) = match opened(&state, session, &ws, &app).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let modules = match script::list(&mut tx, app.id).await {
        Ok(modules) => modules,
        Err(e) => return respond(&e, &inside.visitor),
    };
    drop(tx);
    let l = inside.visitor.locale;
    let title = i18n::t_with(l, "script.list_title", &[("app", inside.label(&app))]);
    let content = html! {
        h1 { (title) }
        p.nx-note { (i18n::t(l, "script.hint")) }
        @if modules.is_empty() {
            p.nx-note { (i18n::t(l, "script.none")) }
        } @else {
            table.nx-scripts {
                thead { tr {
                    th { (i18n::t(l, "form.name")) }
                    th { (i18n::t(l, "script.kind")) }
                    th { (i18n::t(l, "script.state")) }
                } }
                tbody {
                    @for m in &modules {
                        tr {
                            td { a href={ (base(&inside, &app)) "/" (m.internal_name) } { (m.name) } }
                            td { (kind_label(l, m.kind)) }
                            td { (state_line(l, m, None)) }
                        }
                    }
                }
            }
        }
        (new_form(&inside, &app, &NewScript::default(), &Problems::none()))
    };
    inside.page(&title, Some(&app.internal_name), content, None)
}

#[derive(Deserialize, Default, Clone)]
pub struct NewScript {
    #[serde(default)]
    name: String,
    #[serde(default)]
    kind: String,
}

fn new_form(inside: &Inside, app: &App, given: &NewScript, problems: &Problems) -> Markup {
    let l = inside.visitor.locale;
    let kinds: Vec<(String, String)> = Kind::ALL
        .iter()
        .map(|k| (k.as_str().to_string(), kind_label(l, *k)))
        .collect();
    html! {
        form.nx-form #nx-new-script method="post" action=(base(inside, app)) hx-post=(base(inside, app)) hx-target="this" hx-swap="outerHTML" {
            (form_start(&inside.principal.csrf(), problems))
            (field(&i18n::t(l, "form.name"), "name", "text", &given.name, true, problems))
            (select(&i18n::t(l, "script.kind"), "kind", &kinds, &given.kind, problems))
            button type="submit" { (i18n::t(l, "script.new")) }
        }
    }
}

/// Makes a script with the starting source of its kind and leads to it.
pub async fn create(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app)): Path<(String, String)>,
    axum::Form(given): axum::Form<NewScript>,
) -> Response {
    let (inside, mut tx, app) = match opened(&state, session, &ws, &app).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let made = async {
        let kind = Kind::parse(&given.kind).ok_or_else(crate::view::bad_request)?;
        let module = script::create(&mut tx, inside.ws(), app.id, kind, &given.name).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(module)
    }
    .await;
    match made {
        Ok(module) => page::go(
            &inside.visitor,
            &format!("{}/{}", base(&inside, &app), module.internal_name),
        ),
        Err(e) if Problems::belongs_in_form(&e) => page::form_again(
            &e,
            &inside.visitor,
            &inside.principal,
            &i18n::t(inside.visitor.locale, "script.new"),
            new_form(&inside, &app, &given, &Problems::of(&e, &inside.visitor)),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// What the editor's form holds.
#[derive(Deserialize, Default, Clone)]
pub struct Edited {
    #[serde(default)]
    name: String,
    #[serde(default)]
    internal_name: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    rev: i64,
    /// A component's other parts; the props one per line.
    #[serde(default)]
    template: String,
    #[serde(default)]
    style: String,
    #[serde(default)]
    props: String,
    #[serde(default)]
    sandboxed: Option<String>,
}

impl Edited {
    fn parts(&self) -> Parts {
        Parts {
            template: self.template.clone(),
            style: self.style.clone(),
            props: self.props.lines().map(|p| p.trim().to_string()).collect(),
            sandboxed: self.sandboxed.is_some(),
        }
    }
}

/// A plain text area for code: a component's template and CSS.
fn code_area(
    l: Locale,
    label: &str,
    name: &str,
    text: &str,
    rows: u32,
    problems: &Problems,
) -> Markup {
    let problem = problems.field(name);
    html! {
        label.nx-field.nx-code {
            span.nx-field-label { (label) }
            textarea.nx-code-plain name=(name) rows=(rows) spellcheck="false" autocapitalize="off"
              aria-invalid=[problem.map(|_| "true")] { (text) }
            @if let Some(problem) = problem {
                span.nx-field-error role="alert" { (problem) }
            }
        }
        @if name == "props" {
            p.nx-note { (i18n::t(l, "script.props_hint")) }
        }
    }
}

fn editor(
    inside: &Inside,
    app: &App,
    module: &Module,
    edited: &Edited,
    state: &str,
    versions: &[Version],
    problems: &Problems,
) -> Markup {
    let l = inside.visitor.locale;
    let ws = inside.ws();
    let address = format!("{}/{}", base(inside, app), module.internal_name);
    let nx = format!("/_nx/w/{ws}/a/{}", app.internal_name);
    // The module of global functions, as the others see it while they are
    // written: its draft.
    let globals =
        (module.kind != Kind::Globals).then(|| format!("{nx}/scripts/globals.js?draft=1"));
    let zone = crate::table::zone(inside);
    html! {
        form.nx-form.nx-script-editor #nx-script method="post" action=(address) hx-target="this" hx-swap="outerHTML" {
            (form_start(&inside.principal.csrf(), problems))
            input type="hidden" name="rev" value=(edited.rev);
            p.nx-note #nx-script-state { (kind_label(l, module.kind)) " · " (state) }
            div.nx-row {
                (field(&i18n::t(l, "form.name"), "name", "text", &edited.name, true, problems))
                @if matches!(module.kind, Kind::Button | Kind::Component) {
                    (field(&i18n::t(l, "form.internal_name"), "internal_name", "text", &edited.internal_name, true, problems))
                }
            }
            @let problem = problems.field("source");
            label.nx-field.nx-code {
                span.nx-field-label { (i18n::t(l, "script.source")) }
                textarea name="source" rows="24" spellcheck="false" autocapitalize="off"
                  aria-invalid=[problem.map(|_| "true")]
                  data-nx-editor=""
                  data-codemirror=(crate::assets::url("vendor/codemirror.js"))
                  data-worker=(crate::assets::url("js/ts-worker.js"))
                  data-typescript=(crate::assets::url("vendor/typescript.js"))
                  data-lib=(crate::assets::url("vendor/typescript-lib.txt"))
                  data-types={ (nx) "/nx.d.ts" @if module.kind == Kind::Server { "?kind=server" } }
                  data-globals=[globals]
                  data-problems=(i18n::t_with(l, "script.problems", &[("count", "{count}".to_string())]))
                  data-no-problems=(i18n::t(l, "script.no_problems")) { (edited.source) }
                @if let Some(problem) = problem {
                    span.nx-field-error role="alert" { (problem) }
                }
            }
            p.nx-editor-status #nx-editor-status aria-live="polite" {}
            @if module.kind == Kind::Component {
                (code_area(l, &i18n::t(l, "script.template"), "template", &edited.template, 10, problems))
                (code_area(l, &i18n::t(l, "script.style"), "style", &edited.style, 8, problems))
                (code_area(l, &i18n::t(l, "script.props"), "props", &edited.props, 4, problems))
                label.nx-check {
                    input type="checkbox" name="sandboxed" value="1" checked[edited.sandboxed.is_some()];
                    span { (i18n::t(l, "script.sandboxed")) }
                }
                p.nx-note { (i18n::t(l, "script.sandboxed_hint")) }
            }
            div.nx-row {
                button type="button" hx-put=(address) { (i18n::t(l, "form.save")) }
                button type="button" hx-post={ (address) "/publish" } { (i18n::t(l, "script.publish")) }
                button.nx-danger type="button" hx-delete=(address) hx-confirm=(i18n::t(l, "script.delete_confirm")) {
                    (i18n::t(l, "script.delete"))
                }
            }
            @if !versions.is_empty() {
                details.nx-script-versions {
                    summary { (i18n::t(l, "script.versions")) }
                    ul {
                        @for v in versions {
                            li {
                                a href={ (address) "/versions/" (v.version) } {
                                    (i18n::t_with(l, "script.version", &[("version", v.version.to_string())]))
                                }
                                " · " (format::instant(l, v.published_at, zone))
                                @if !v.published_by.is_empty() { " · " (v.published_by) }
                            }
                        }
                    }
                }
            }
        }
    }
}

async fn editor_page(
    inside: &Inside,
    tx: &mut sqlx::PgConnection,
    app: &App,
    module: &Module,
    edited: Option<Edited>,
    problems: &Problems,
) -> Result<Markup, Error> {
    let draft = script::draft(tx, inside.ws(), module).await?;
    let versions = script::versions(tx, module).await?;
    let state = state_line(inside.visitor.locale, module, Some(&draft));
    let edited = edited.unwrap_or_else(|| Edited {
        name: module.name.clone(),
        internal_name: module.internal_name.clone(),
        source: draft.source.clone(),
        rev: draft.rev,
        template: draft.parts.template.clone(),
        style: draft.parts.style.clone(),
        props: draft.parts.props.join("\n"),
        sandboxed: draft.parts.sandboxed.then(|| "1".to_string()),
    });
    Ok(editor(
        inside, app, module, &edited, &state, &versions, problems,
    ))
}

fn title(inside: &Inside, app: &App, module: &Module) -> String {
    i18n::t_with(
        inside.visitor.locale,
        "script.title",
        &[("app", inside.label(app)), ("script", module.name.clone())],
    )
}

/// The editor of a script.
pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, name)): Path<(String, String, String)>,
) -> Response {
    let (inside, mut tx, app) = match opened(&state, session, &ws, &app).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let shown = async {
        let module = script::find(&mut tx, app.id, &name).await?;
        let markup = editor_page(&inside, &mut tx, &app, &module, None, &Problems::none()).await?;
        Ok::<_, Error>((module, markup))
    }
    .await;
    match shown {
        Ok((module, markup)) => {
            let l = inside.visitor.locale;
            let content = html! {
                p { a href=(base(&inside, &app)) { (i18n::t(l, "script.all")) } }
                h1 { (title(&inside, &app, &module)) }
                (markup)
                @if inside.membership.workspace.settings.ai.on {
                    (ai_form(&inside, &app, &module))
                }
            };
            inside.page(
                &title(&inside, &app, &module),
                Some(&app.internal_name),
                content,
                None,
            )
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// Saves the draft (PUT), or saves it and publishes it (POST `…/publish`).
async fn store(
    state: AppState,
    session: SessionTx,
    (ws, app, name): (String, String, String),
    edited: Edited,
    publish: bool,
) -> Response {
    let (inside, mut tx, app) = match opened(&state, session, &ws, &app).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let workspace = inside.ws();
    let module = match script::find(&mut tx, app.id, &name).await {
        Ok(module) => module,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let done = async {
        let saved = script::save(
            &mut tx,
            workspace,
            &module,
            edited.rev,
            &edited.name,
            &edited.internal_name,
            &edited.source,
            &edited.parts(),
        )
        .await?;
        if publish {
            script::publish(&mut tx, workspace, &saved).await?;
        }
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(saved)
    }
    .await;
    match done {
        Ok(saved) => page::go(
            &inside.visitor,
            &format!("{}/{}", base(&inside, &app), saved.internal_name),
        ),
        Err(e) if Problems::belongs_in_form(&e) => {
            // The form again with what was typed; the list of versions
            // comes back with the next page.
            let problems = Problems::of(&e, &inside.visitor);
            let form = editor(
                &inside,
                &app,
                &module,
                &edited,
                &state_line(inside.visitor.locale, &module, None),
                &[],
                &problems,
            );
            page::form_again(
                &e,
                &inside.visitor,
                &inside.principal,
                &title(&inside, &app, &module),
                form,
            )
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

pub async fn save(
    State(state): State<AppState>,
    session: SessionTx,
    Path(path): Path<(String, String, String)>,
    axum::Form(edited): axum::Form<Edited>,
) -> Response {
    store(state, session, path, edited, false).await
}

pub async fn publish(
    State(state): State<AppState>,
    session: SessionTx,
    Path(path): Path<(String, String, String)>,
    axum::Form(edited): axum::Form<Edited>,
) -> Response {
    store(state, session, path, edited, true).await
}

/// Deletes a script and leads to the list.
pub async fn delete(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, name)): Path<(String, String, String)>,
) -> Response {
    let (inside, mut tx, app) = match opened(&state, session, &ws, &app).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let done = async {
        let module = script::find(&mut tx, app.id, &name).await?;
        script::delete(&mut tx, inside.ws(), &module).await?;
        tx.commit().await.map_err(Error::internal)
    }
    .await;
    match done {
        Ok(()) => page::go(&inside.visitor, &base(&inside, &app)),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// A published version, to read, with the button that makes it the draft.
pub async fn version(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, name, number)): Path<(String, String, String, i32)>,
) -> Response {
    let (inside, mut tx, app) = match opened(&state, session, &ws, &app).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let found = async {
        let module = script::find(&mut tx, app.id, &name).await?;
        let version = script::version(&mut tx, &module, Some(number)).await?;
        Ok::<_, Error>((module, version))
    }
    .await;
    let (module, version) = match found {
        Ok(found) => found,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let l = inside.visitor.locale;
    let address = format!("{}/{}", base(&inside, &app), module.internal_name);
    let heading = i18n::t_with(
        l,
        "script.version_title",
        &[
            ("script", module.name.clone()),
            ("version", version.version.to_string()),
        ],
    );
    let content = html! {
        p { a href=(address) { (i18n::t(l, "script.back_to_editor")) } }
        h1 { (heading) }
        p.nx-note {
            (format::instant(l, version.published_at, crate::table::zone(&inside)))
            @if !version.published_by.is_empty() { " · " (version.published_by) }
        }
        pre.nx-script-source { code { (version.source) } }
        @if module.kind == Kind::Component {
            h2 { (i18n::t(l, "script.template")) }
            pre.nx-script-source { code { (version.parts.template) } }
            h2 { (i18n::t(l, "script.style")) }
            pre.nx-script-source { code { (version.parts.style) } }
            p { (i18n::t(l, "script.props")) ": " (version.parts.props.join(", ")) }
            @if version.parts.sandboxed { p { (i18n::t(l, "script.sandboxed")) } }
        }
        form method="post" action={ (address) "/versions/" (version.version) } {
            (form_start(&inside.principal.csrf(), &Problems::none()))
            button type="submit" { (i18n::t(l, "script.back_to")) }
        }
    };
    inside.page(&heading, Some(&app.internal_name), content, None)
}

/// Makes a published version the draft again and leads to the editor.
pub async fn back_to(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, name, number)): Path<(String, String, String, i32)>,
) -> Response {
    let (inside, mut tx, app) = match opened(&state, session, &ws, &app).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let done = async {
        let module = script::find(&mut tx, app.id, &name).await?;
        script::back_to(&mut tx, inside.ws(), &module, number).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(module)
    }
    .await;
    match done {
        Ok(module) => page::go(
            &inside.visitor,
            &format!("{}/{}", base(&inside, &app), module.internal_name),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}

// ---------------------------------------------------------------- for the browser

#[derive(Deserialize, Default)]
pub struct Wanted {
    #[serde(default)]
    draft: Option<String>,
    /// The version in the address; any other than the one that runs is
    /// not kept by the browser.
    #[serde(default)]
    v: Option<i32>,
}

fn javascript(source: String, etag: &str, cache: &'static str) -> Response {
    let mut response = (StatusCode::OK, source).into_response();
    let headers = response.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/javascript; charset=utf-8"),
    );
    headers.insert(CACHE_CONTROL, HeaderValue::from_static(cache));
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    if let Ok(value) = HeaderValue::from_str(etag) {
        headers.insert(ETAG, value);
    }
    response
}

/// A script as an ES module: the version that runs, or for an
/// administrator who asks for it the draft.
pub async fn module(
    State(state): State<AppState>,
    session: SessionTx,
    headers: HeaderMap,
    Path((ws, app, file)): Path<(String, String, String)>,
    Query(wanted): Query<Wanted>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let app = match inside.app(&app) {
        Ok(app) => app.clone(),
        Err(answer) => return *answer,
    };
    let Some(name) = file.strip_suffix(".js") else {
        return respond(
            &Error::new(ErrorKind::NotFound, "script.not_found").param("script", &file),
            &inside.visitor,
        );
    };
    let found = async {
        let module = script::find(&mut tx, app.id, name).await?;
        if wanted.draft.is_some() {
            let draft = script::draft(&mut tx, inside.ws(), &module).await?;
            return Ok::<_, Error>((draft.source, format!("\"d{}\"", draft.rev), "no-store"));
        }
        let version = script::version(&mut tx, &module, None).await?;
        // A sandboxed component runs in its frame only, never in the page.
        if version.parts.sandboxed {
            return Err(Error::new(ErrorKind::NotFound, "script.not_found").param("script", name));
        }
        // Under the address of the version that runs, it is kept for good;
        // under any other (`./globals.js` imported), asked again every time.
        let cache = if wanted.v == Some(version.version) {
            "private, max-age=31536000, immutable"
        } else {
            "private, no-cache"
        };
        Ok((version.source, format!("\"v{}\"", version.version), cache))
    }
    .await;
    match found {
        Ok((source, etag, cache)) => {
            let unchanged = headers
                .get(IF_NONE_MATCH)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v == etag);
            if unchanged && cache != "no-store" {
                return (StatusCode::NOT_MODIFIED, [(ETAG, etag)]).into_response();
            }
            javascript(source, &etag, cache)
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// The `nx.d.ts` of an app as the visitor may use it.
pub async fn declarations(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app)): Path<(String, String)>,
    axum::extract::Query(asked): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Response {
    let server = asked.get("kind").is_some_and(|k| k == "server");
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let app = match inside.app(&app) {
        Ok(app) => app.clone(),
        Err(answer) => return *answer,
    };
    let text = match app_declarations(&inside, &mut tx, &app, server).await {
        Ok(text) => text,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let mut response = (StatusCode::OK, text).into_response();
    let headers = response.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    response
}

/// `nx.d.ts` of an app for the visitor: the tables they read, the fields
/// they read and write (`server`: for a server script).
pub(crate) async fn app_declarations(
    inside: &Inside,
    tx: &mut sqlx::PgConnection,
    app: &App,
    server: bool,
) -> Result<String, Error> {
    // Internal names, as scripts use them; the names as loaded for the comments.
    let catalog = inside.plain.clone();
    let tables: Vec<_> = catalog
        .tables()
        .iter()
        .filter(|t| t.app_id == app.id && t.state == TableState::Active)
        .collect();
    let mut types = Vec::new();
    for table in tables {
        let records = match Records::open(&mut *tx, &catalog, &table.internal_name).await {
            Ok(records) => records,
            Err(e) => return Err(e),
        };
        if !records.may(no50kyear_core::catalog::Action::Read) {
            continue;
        }
        // Written is what the visitor may write into a record they may
        // make or change.
        let writes = records.may(no50kyear_core::catalog::Action::Create)
            || records.may(no50kyear_core::catalog::Action::Edit);
        let fields = records
            .readable()
            .into_iter()
            .map(|f| (f, writes && records.may_write(f)))
            .collect();
        types.push(script::TableTypes { table, fields });
    }
    Ok(script::declarations_for(&catalog, &types, server))
}

fn kind_for_model(kind: Kind) -> &'static str {
    match kind {
        Kind::Globals => {
            "the module of shared functions of the app: other scripts import what it exports from './globals.js'"
        }
        Kind::OnOpen => "a script that runs in the browser when a page of the app is opened",
        Kind::Button => "a script that runs in the browser when a button that names it is pressed",
        Kind::Server => {
            "a script that runs on the server (an automation, a schedule or an inbound webhook), \
             with the nx of nx.ServerApi"
        }
        Kind::Component => "the module of a custom component of a page or a form",
    }
}

/// `POST …/scripts/{script}/ai` — the draft written anew by the language
/// model from a request, with `nx.d.ts` of the app as what it may call
/// (plan 5.9 d). The answer is saved as the draft — with the revision the
/// editor had, so nothing saved meanwhile is lost — and never published:
/// the administrator reads it in the editor, which checks it, and
/// publishes it or not.
pub async fn draft_with_ai(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, name)): Path<(String, String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let (inside, mut tx, app) = match opened(&state, session, &ws, &app).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let given = |name: &str| {
        pairs
            .iter()
            .find(|(n, _)| n == name)
            .map_or("", |(_, v)| v.as_str())
    };
    let prompt: String = given("prompt")
        .trim()
        .chars()
        .take(no50kyear_records::ai::PROMPT_MAX)
        .collect();
    if prompt.is_empty() {
        return respond(
            &Error::new(
                no50kyear_core::error::ErrorKind::BadRequest,
                "ai.prompt_needed",
            ),
            &inside.visitor,
        );
    }
    let rev: i64 = given("rev").parse().unwrap_or(-1);
    let prepared = async {
        let module = script::find(&mut tx, app.id, &name).await?;
        let draft = script::draft(&mut tx, inside.ws(), &module).await?;
        // A draft saved since the editor was opened is not asked about.
        if draft.rev != rev {
            return Err(
                Error::new(no50kyear_core::error::ErrorKind::Conflict, "script.stale")
                    .param("rev", draft.rev),
            );
        }
        let types = app_declarations(&inside, &mut tx, &app, module.kind == Kind::Server).await?;
        Ok::<_, Error>((module, draft, types))
    }
    .await;
    let (module, draft, types) = match prepared {
        Ok(prepared) => prepared,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let messages = [
        no50kyear_script::ai::Message::system(format!(
            "You write JavaScript (ES modules, async/await) for a low-code application. The script is {}. \
             It reaches the application only through the global object nx, declared here:\n\
             ```ts\n{types}\n```\n\
             Use only what is declared there; there is no other API, no DOM access outside what nx gives, \
             no network but nx.http. Answer with the whole new script in one ```js code block, \
             and nothing after it.",
            kind_for_model(module.kind)
        )),
        no50kyear_script::ai::Message::user(format!(
            "The script so far:\n```js\n{}\n```\n\n{prompt}",
            draft.source
        )),
    ];
    let said = match crate::ai::ask(
        &state,
        &inside,
        tx,
        no50kyear_records::ai::Purpose::Script,
        &prompt,
        &messages,
        false,
    )
    .await
    {
        Ok(said) => said,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let source = no50kyear_script::ai::code_block(&said);
    let saved = async {
        let mut tx = inside.principal.begin(&state.db).await?;
        script::save(
            &mut tx,
            inside.ws(),
            &module,
            rev,
            &module.name,
            "",
            &source,
            &draft.parts,
        )
        .await?;
        tx.commit().await.map_err(Error::internal)
    }
    .await;
    match saved {
        Ok(()) => page::go(
            &inside.visitor,
            &format!("{}/{}", base(&inside, &app), module.internal_name),
        ),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// The form of [`draft_with_ai`] under the editor.
fn ai_form(inside: &Inside, app: &App, module: &Module) -> Markup {
    let l = inside.visitor.locale;
    let address = format!("{}/{}/ai", base(inside, app), module.internal_name);
    html! {
        form.nx-form #nx-ai-script hx-post=(address) hx-include="#nx-script [name=rev]" hx-target="#nx-content" {
            input type="hidden" name="_csrf" value=(inside.principal.csrf());
            h2 { (i18n::t(l, "ai.script_title")) }
            label.nx-field {
                span.nx-field-label { (i18n::t(l, "ai.script_prompt")) }
                textarea name="prompt" rows="3" maxlength="4000" required {}
            }
            p.nx-note { (i18n::t(l, "ai.script_hint")) }
            button type="submit" { (i18n::t(l, "ai.script_ask")) }
        }
    }
}
