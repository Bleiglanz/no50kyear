// SPDX-License-Identifier: MIT OR Apache-2.0

//! HTML routes, fragments and embedded assets. No business logic lives here.

mod account;
mod admin;
mod ai;
pub mod assets;
mod backups;
mod branding;
mod bundles;
mod collab;
mod components;
pub mod connections;
pub mod cookie;
mod csp;
pub mod database;
mod documents;
mod error;
mod files;
mod history;
mod home;
pub mod import;
mod jobs;
mod keys;
pub mod live;
mod login;
mod members;
pub mod metrics;
mod model;
mod page;
mod pages;
mod scripts;
mod search;
pub mod session;
mod shares;
mod table;
mod templates;
mod trace;
pub mod view;
mod webhooks;
mod workspace;

pub use session::AppState;
/// The job of a scheduled automation (plan 6.4a), for the worker.
pub use table::automations::scheduled_job;
pub use table::sync::sync_job;
/// The job that delivers a call of an outbound webhook (plan 6.4b).
pub use webhooks::deliver_job;

use axum::Router;
use axum::routing::{delete, get, patch, post, put};

fn open_routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/assets/{hash}/{*path}", get(assets::serve))
}

/// The routes that need neither a session nor a database.
pub fn router_without_session() -> Router {
    trace::layer(open_routes())
}

/// All routes. Every request passes the session middleware and, with an
/// unsafe method, the CSRF check. Later packages merge theirs into this.
pub fn router(state: AppState) -> Router {
    let routes = open_routes()
        .route("/", get(home::show))
        .route("/login", get(login::show).post(login::submit))
        .route(
            "/login/code",
            get(login::show_code).post(login::submit_code),
        )
        .route("/login/sso", post(login::sso_start))
        .route("/login/sso/back", get(login::sso_back))
        .route("/logout", post(login::logout))
        .route("/account", get(account::show).patch(account::change))
        .route("/notifications", get(collab::page))
        .route("/notifications/count", get(collab::count))
        .route("/notifications/read", post(collab::all_read))
        .route("/notifications/{id}", post(collab::open))
        .route(
            "/account/second-factor",
            post(account::start_second_factor)
                .put(account::confirm_second_factor)
                .delete(account::cancel_second_factor),
        )
        .route(
            "/account/second-factor/off",
            post(account::remove_second_factor),
        )
        .route(
            "/account/second-factor/recovery-codes",
            post(account::renew_recovery_codes),
        )
        .route("/account/sessions", delete(account::end_other_sessions))
        .route("/account/sessions/{id}", delete(account::end_session))
        .route("/admin", get(admin::show))
        .route("/admin/mail", get(admin::mail).post(admin::send_test_mail))
        .route("/admin/organizations", post(admin::create_organization))
        .route(
            "/admin/organizations/{org}",
            delete(admin::delete_organization),
        )
        .route(
            "/o/{org}",
            get(admin::organization).patch(admin::rename_organization),
        )
        .route(
            "/o/{org}/branding",
            get(branding::show).post(branding::save),
        )
        .route("/o/{org}/logo", get(branding::logo))
        .route("/o/{org}/workspaces", post(admin::create_workspace))
        .route("/o/{org}/samples/{sample}", post(admin::install_sample))
        .route(
            "/o/{org}/workspaces/{ws}",
            delete(admin::delete_workspace).patch(admin::change_workspace_state),
        )
        .route("/o/{org}/workspaces/{ws}/join", post(admin::join_workspace))
        .route("/w/{ws}", get(workspace::show))
        .route("/w/{ws}/apps", post(workspace::create_app))
        .route("/w/{ws}/apps/import", post(bundles::import))
        .route("/w/{ws}/a/{app}/bundle", get(bundles::export))
        .route("/w/{ws}/a/{app}/template", post(templates::publish))
        .route("/w/{ws}/templates", get(templates::show))
        .route("/w/{ws}/templates/install", post(templates::install))
        .route("/w/{ws}/templates/{template}", delete(templates::remove))
        .route(
            "/w/{ws}/settings",
            get(workspace::settings).patch(workspace::change_settings),
        )
        .route("/w/{ws}/settings/mail", patch(workspace::change_mail))
        .route("/w/{ws}/settings/ai", get(ai::show).patch(ai::change))
        .route("/w/{ws}/settings/ai/test", post(ai::test))
        .route("/w/{ws}/search", get(search::show))
        .route("/w/{ws}/history", get(history::show))
        .route("/w/{ws}/documents", get(documents::show))
        .route("/w/{ws}/documents/folders", post(documents::create_folder))
        .route(
            "/w/{ws}/documents/folders/{folder}",
            post(documents::change_folder),
        )
        .route(
            "/w/{ws}/documents/folders/{folder}/delete",
            post(documents::delete_folder),
        )
        .route("/w/{ws}/documents/files", post(documents::file))
        .route("/w/{ws}/documents/files/{doc}", get(documents::file_page))
        .route("/w/{ws}/documents/files/{doc}/out", post(documents::unfile))
        .route(
            "/w/{ws}/documents/files/{doc}/shares",
            post(documents::share),
        )
        .route(
            "/w/{ws}/documents/files/{doc}/shares/end",
            post(documents::unshare),
        )
        .route(
            "/_nx/w/{ws}/files/{doc}/shares",
            post(documents::share_json).delete(documents::unshare_json),
        )
        .route("/f/{token}", get(documents::shared))
        .route("/w/{ws}/files", post(files::upload))
        .route("/w/{ws}/files/{doc}/{name}", get(files::download))
        .route(
            "/w/{ws}/settings/api-keys",
            get(keys::list).post(keys::create),
        )
        .route("/w/{ws}/settings/api-keys/{key}", delete(keys::revoke))
        .route(
            "/w/{ws}/settings/connections",
            get(connections::list).post(connections::create),
        )
        .route(
            "/w/{ws}/settings/connections/{connection}",
            get(connections::show)
                .post(connections::save)
                .delete(connections::delete),
        )
        .route(
            "/w/{ws}/settings/connections/{connection}/credentials",
            post(connections::credentials),
        )
        .route(
            "/w/{ws}/settings/connections/{connection}/test",
            post(connections::test),
        )
        .route(
            "/w/{ws}/settings/webhooks",
            get(webhooks::list).post(webhooks::create),
        )
        .route(
            "/w/{ws}/settings/webhooks/{hook}",
            get(webhooks::show).delete(webhooks::delete),
        )
        .route(
            "/w/{ws}/settings/webhooks/{hook}/secret",
            post(webhooks::renew),
        )
        .route(
            "/w/{ws}/settings/webhooks/{hook}/deliveries/{delivery}",
            post(webhooks::redeliver),
        )
        .route(
            "/w/{ws}/settings/backups",
            get(backups::show).post(backups::write),
        )
        .route("/w/{ws}/settings/backups/{backup}", get(backups::download))
        .route(
            "/w/{ws}/settings/backups/{backup}/restore",
            post(backups::restore),
        )
        .route(
            "/w/{ws}/settings/backups/{backup}/replace",
            post(backups::replace),
        )
        .route(
            "/w/{ws}/settings/database",
            get(database::show)
                .post(database::make)
                .delete(database::remove),
        )
        .route(
            "/w/{ws}/settings/members",
            get(members::list).post(members::invite),
        )
        .route(
            "/w/{ws}/settings/members/{user}",
            patch(members::change).delete(members::remove),
        )
        .route("/w/{ws}/settings/sso-groups", post(members::sso_group))
        .route(
            "/w/{ws}/settings/sso-groups/{group}",
            delete(members::remove_sso_group),
        )
        .route(
            "/w/{ws}/settings/automation-role",
            patch(members::automation_role),
        )
        .route(
            "/w/{ws}/settings/invitations/{invitation}",
            delete(members::revoke),
        )
        .route(
            "/invite/{token}",
            get(members::invitation).post(members::accept),
        )
        .route(
            "/o/{org}/roles",
            get(members::roles).post(members::create_role),
        )
        .route(
            "/o/{org}/roles/{role}",
            patch(members::change_role).delete(members::delete_role),
        )
        .route(
            "/w/{ws}/a/{app}",
            get(workspace::app)
                .patch(workspace::change_app)
                .delete(workspace::delete_app),
        )
        .route("/w/{ws}/a/{app}/settings", get(workspace::app_settings))
        .route(
            "/w/{ws}/a/{app}/ai/structure",
            get(ai::proposals::show).post(ai::proposals::propose),
        )
        .route(
            "/w/{ws}/a/{app}/ai/structure/apply",
            post(ai::proposals::apply),
        )
        .route(
            "/w/{ws}/a/{app}/scripts",
            get(scripts::list).post(scripts::create),
        )
        .route(
            "/w/{ws}/a/{app}/scripts/{script}",
            get(scripts::show)
                .put(scripts::save)
                .delete(scripts::delete),
        )
        .route(
            "/w/{ws}/a/{app}/scripts/{script}/ai",
            post(scripts::draft_with_ai),
        )
        .route(
            "/w/{ws}/a/{app}/scripts/{script}/publish",
            post(scripts::publish),
        )
        .route(
            "/w/{ws}/a/{app}/scripts/{script}/versions/{version}",
            get(scripts::version).post(scripts::back_to),
        )
        .route("/w/{ws}/bookmarks", post(collab::add_bookmark))
        .route("/w/{ws}/bookmarks/{id}", delete(collab::remove_bookmark))
        .route(
            "/w/{ws}/a/{app}/t/{table}/r/{record}/comments",
            get(collab::list).post(collab::add),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/r/{record}/comments/{comment}",
            delete(collab::remove),
        )
        .route("/w/{ws}/a/{app}/pages", post(pages::create))
        .route(
            "/w/{ws}/a/{app}/pages/{page}",
            get(pages::show).put(pages::save).delete(pages::delete),
        )
        .route("/w/{ws}/a/{app}/pages/{page}/edit", get(pages::edit))
        .route(
            "/w/{ws}/a/{app}/pages/{page}/settings",
            get(pages::settings),
        )
        .route("/w/{ws}/a/{app}/pages/{page}/components", post(pages::add))
        .route(
            "/w/{ws}/a/{app}/pages/{page}/c/{component}",
            get(pages::component)
                .put(pages::configure)
                .delete(pages::remove),
        )
        .route(
            "/w/{ws}/a/{app}/pages/{page}/c/{component}/settings",
            get(pages::component_settings),
        )
        .route(
            "/w/{ws}/a/{app}/pages/{page}/c/{component}/place",
            patch(pages::place),
        )
        .route(
            "/w/{ws}/a/{app}/pages/{page}/c/{component}/width",
            patch(pages::width),
        )
        .route("/_nx/w/{ws}/a/{app}/scripts/{file}", get(scripts::module))
        .route("/_nx/w/{ws}/a/{app}/nx.d.ts", get(scripts::declarations))
        .route(
            "/_nx/w/{ws}/a/{app}/components/{file}",
            get(components::parts),
        )
        .route(
            "/_nx/w/{ws}/a/{app}/components/{name}/frame",
            get(components::frame),
        )
        .route("/w/{ws}/a/{app}/tables", post(table::create))
        .route("/w/{ws}/a/{app}/tables/arrange", post(table::arrange))
        .route("/w/{ws}/a/{app}/model", get(model::show))
        .route("/w/{ws}/a/{app}/model/positions", put(model::place))
        .route("/w/{ws}/a/{app}/model/tables", post(model::create_table))
        .route("/w/{ws}/a/{app}/model/fields", post(model::create_field))
        .route(
            "/w/{ws}/a/{app}/model/relations",
            post(model::create_relation),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}",
            get(table::show).patch(table::change).delete(table::remove),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/fields",
            get(table::fields).post(table::add_field),
        )
        .route("/w/{ws}/a/{app}/t/{table}/switches", post(table::switches))
        .route(
            "/w/{ws}/a/{app}/t/{table}/fields/{field}",
            get(table::field_settings)
                .patch(table::change_field)
                .delete(table::remove_field),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/fields/{field}/formula",
            get(table::formula::show)
                .post(table::formula::rebuild)
                .put(table::formula::save),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/forms/{form}",
            get(table::forms::show).put(table::forms::save),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/prints",
            get(table::prints::list).post(table::prints::create),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/prints/{print}",
            get(table::prints::show)
                .put(table::prints::save)
                .delete(table::prints::delete),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/prints/{print}/preview",
            get(table::prints::preview).post(table::prints::preview_draft),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/rules",
            get(table::rules::show).put(table::rules::save),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/inbound",
            get(table::inbound::list).post(table::inbound::create),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/inbound/{hook}",
            get(table::inbound::show)
                .put(table::inbound::save)
                .delete(table::inbound::delete),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/inbound/{hook}/secret",
            post(table::inbound::renew),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/sync",
            get(table::sync::show)
                .post(table::sync::save)
                .delete(table::sync::delete),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/sync/run",
            post(table::sync::run_now),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/automations",
            get(table::automations::list).post(table::automations::create),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/automations/order",
            post(table::automations::order),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/automations/{automation}",
            get(table::automations::show)
                .put(table::automations::save)
                .delete(table::automations::delete),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/automations/{automation}/enabled",
            patch(table::automations::enable),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/automation-form",
            post(table::automations::rebuild),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/import",
            get(import::show).post(import::apply),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/import/run/{job}",
            get(import::run),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/bulk",
            get(view::bulk_form)
                .post(view::bulk_apply)
                .delete(view::bulk_delete),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/r/{record}/duplicate",
            post(view::duplicate),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/r/{record}/print/{print}",
            get(view::print::record_pdf).post(view::print::keep_pdf),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/print/{print}",
            post(view::print::start),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/print/run/{job}",
            get(view::print::run),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/export",
            get(view::export).post(view::export::start),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/export/run/{job}",
            get(view::export::run),
        )
        .route("/w/{ws}/a/{app}/t/{table}/views", post(view::create_view))
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}",
            get(view::show)
                .put(view::save_view)
                .delete(view::delete_view),
        )
        .route("/w/{ws}/a/{app}/t/{table}/v/{view}/rows", get(view::more))
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/columns",
            post(view::save_columns),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/computed/{at}",
            get(view::computed::show)
                .post(view::computed::rebuild)
                .put(view::computed::save)
                .delete(view::computed::remove),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/links",
            get(shares::list).post(shares::create),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/links/{link}",
            delete(shares::revoke),
        )
        .route(
            "/_nx/w/{ws}/a/{app}/t/{table}/v/{view}/links",
            post(shares::create_json),
        )
        .route("/p/{token}", get(shares::show))
        .route("/p/{token}/files/{doc}/{name}", get(shares::file))
        .route("/p/{token}/data/{file}", get(shares::data))
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/row/{record}",
            get(view::one_row),
        )
        .route("/w/{ws}/events", get(live::events))
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/board",
            get(view::board::show),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/move",
            patch(view::board::move_card),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/calendar",
            get(view::calendar::show),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/day",
            patch(view::calendar::move_entry),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/end",
            patch(view::calendar::move_end),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/gantt",
            get(view::gantt::show),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/gantt/move",
            patch(view::gantt::move_bar),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/gantt/end",
            patch(view::gantt::move_end),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/gantt/link",
            patch(view::gantt::link),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/geo",
            get(view::map::geo),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/footer",
            get(view::footer),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/filter",
            get(view::filter),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/filter/ai",
            post(view::filter_from_words),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/records",
            post(view::add)
                .patch(view::batch)
                .delete(view::delete_selected),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/v/{view}/r/{record}",
            get(view::show_record),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/r/{record}",
            get(view::record)
                .patch(view::save_record)
                .delete(view::remove),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/pick/{field}",
            get(view::link_options),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/r/{record}/history",
            get(view::history).post(view::restore),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/r/{record}/undelete",
            post(view::undelete),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/r/{record}/f/{field}",
            get(view::editor),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/r/{record}/list/{field}",
            get(view::linked_list),
        )
        .route(
            "/w/{ws}/a/{app}/t/{table}/r/{record}/card",
            get(view::card).patch(view::save_card),
        )
        .route("/w/{ws}/jobs", get(jobs::list))
        .route("/w/{ws}/jobs/{job}", get(jobs::show).post(jobs::retry))
        .route("/w/{ws}/jobs/{job}/cancel", post(jobs::cancel))
        .route("/w/{ws}/structure", get(table::log))
        .route("/w/{ws}/structure/followups", post(table::retry_followups))
        .route("/w/{ws}/structure/{migration}", get(table::log_entry))
        .fallback(not_found)
        .layer(axum::middleware::from_fn(session::csrf))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            session::load,
        ))
        .with_state(state.clone());
    // The REST API beside the pages: it has its own authentication (a key in
    // the request, no cookie), so it is outside the session and CSRF
    // middleware, and inside the request id and the log.
    let api = no50kyear_api::router(
        no50kyear_api::ApiState::new(state.db.clone(), state.auth.clone(), state.catalog.clone())
            .with_files(state.files.clone()),
    )
    .layer(axum::middleware::from_fn_with_state(
        state.clone(),
        api_client,
    ));
    // The records for page scripts (`/_nx/w/{ws}/…/t/…`): the handlers of the
    // API with the browser session as the caller, so inside the session and
    // CSRF middleware.
    let browser = no50kyear_api::browser_router(
        no50kyear_api::ApiState::new(state.db.clone(), state.auth.clone(), state.catalog.clone())
            .with_outbound(state.outbound.clone())
            .with_key(state.key.clone())
            .with_ai(state.ai.clone()),
    )
    .layer(axum::middleware::from_fn(session::browser_caller))
    .layer(axum::middleware::from_fn(session::csrf))
    .layer(axum::middleware::from_fn_with_state(
        state.clone(),
        session::load,
    ));
    // Counted for the metrics by the pattern of the route that answered.
    // Every answer gets the Content Security Policy, with its own nonce.
    trace::layer(
        routes
            .merge(api)
            .merge(browser)
            .route_layer(axum::middleware::from_fn(metrics::record))
            .layer(axum::middleware::from_fn_with_state(
                state.clone(),
                automation_log,
            ))
            .layer(axum::middleware::from_fn_with_state(state, csp::layer)),
    )
}

/// Tells the API who the client is, as the pages work it out (trusted
/// proxies): its limit of wrong keys is per client.
async fn api_client(
    login::Client(client): login::Client,
    mut request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    if let Some(address) = client {
        request
            .extensions_mut()
            .insert(no50kyear_api::ClientAddr(address));
    }
    next.run(request).await
}

/// Every request may write records, and so run automations: a run that is
/// refused or fails is logged on the app pool (`hooks::logging`).
async fn automation_log(
    axum::extract::State(state): axum::extract::State<AppState>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    no50kyear_records::hooks::logging(state.db.app.clone(), next.run(request)).await
}

/// Every address no route has. Answered like any other error, in the
/// visitor's language.
async fn not_found(visitor: session::Visitor) -> axum::response::Response {
    let e = no50kyear_core::Error::new(no50kyear_core::ErrorKind::NotFound, "page.not_found");
    error::respond(&e, &visitor)
}

/// Liveness only: the process answers.
async fn healthz() -> &'static str {
    "ok\n"
}
