// SPDX-License-Identifier: MIT OR Apache-2.0

//! Scripts and pages of an app through the API (release 1.3, PROGRESS
//! Q167 (3)).
//!
//! - `GET …/modules/{app}/scripts`: the scripts of the app with a published
//!   version — name, label, kind, version.
//! - `GET …/modules/{app}/scripts/{script}`: one of them with the source of
//!   its published version (the module alone: the app's global functions
//!   are the script `globals`, read like any other), never a draft.
//! - `POST …/modules/{app}/scripts/{script}/run`: a server script run with
//!   the JSON body as its input, as the key, in the key's transaction —
//!   through `no50kyear_records::scripts::run`, like an automation's or an
//!   inbound webhook's, so its `nx` may do what the key may. What it returns
//!   is the answer; what it throws undoes its writes.
//! - `GET …/modules/{app}/pages` and `…/pages/{page}`: the pages the key may
//!   open, and one with its components' settings.

use axum::extract::Path;
use axum::response::{IntoResponse, Response};
use no50kyear_core::error::{Error, ErrorKind};
use serde_json::{Value as Json, json};

use crate::{ApiError, Caller};

type Answer = Result<Response, ApiError>;

/// The largest input of a script run, in bytes of JSON.
const INPUT_MAX: usize = 256 * 1024;

fn no_script(name: &str) -> Error {
    Error::new(ErrorKind::NotFound, "script.not_found").param("script", name)
}

/// `GET …/modules/{app}/scripts`.
pub async fn list(caller: Caller, Path((_, app)): Path<(String, String)>) -> Answer {
    let listed = (|| {
        let app = caller.app(&app)?;
        let scripts: Vec<Json> = caller
            .catalog
            .scripts(app.id)
            .filter(|s| s.published > 0)
            .map(|s| {
                json!({
                    "name": s.internal_name,
                    "label": s.name,
                    "kind": s.kind,
                    "version": s.published,
                })
            })
            .collect();
        Ok::<_, Error>(json!({ "scripts": scripts }))
    })();
    listed
        .map(|body| axum::Json(body).into_response())
        .map_err(|e| caller.fail(e))
}

/// `GET …/modules/{app}/scripts/{script}`.
pub async fn one(
    mut caller: Caller,
    Path((_, app, script)): Path<(String, String, String)>,
) -> Answer {
    let catalog = caller.catalog.clone();
    let done = async {
        let app = caller.app(&app)?.clone();
        let found = catalog
            .script(app.id, &script)
            .filter(|s| s.published > 0)
            .ok_or_else(|| no_script(&script))?;
        // The published version as the key reads it (row-level security),
        // through the scripts' service like the pages.
        let module = no50kyear_script::find(&mut caller.tx, app.id, &script)
            .await
            .map_err(|_| no_script(&script))?;
        let source = no50kyear_script::version(&mut caller.tx, &module, Some(found.published))
            .await
            .map_err(|_| no_script(&script))?
            .source;
        Ok::<_, Error>(json!({
            "name": found.internal_name,
            "label": found.name,
            "kind": found.kind,
            "version": found.published,
            "source": source,
        }))
    }
    .await;
    done.map(|body| axum::Json(body).into_response())
        .map_err(|e| caller.fail(e))
}

/// `POST …/modules/{app}/scripts/{script}/run`.
pub async fn run(
    mut caller: Caller,
    Path((_, app, script)): Path<(String, String, String)>,
    body: axum::body::Bytes,
) -> Answer {
    let catalog = caller.catalog.clone();
    let done = async {
        let app = caller.app(&app)?.clone();
        if body.len() > INPUT_MAX {
            return Err(Error::new(ErrorKind::BadRequest, "request.not_valid"));
        }
        let input: Json = if body.iter().all(u8::is_ascii_whitespace) {
            Json::Null
        } else {
            serde_json::from_slice(&body)
                .map_err(|_| Error::new(ErrorKind::BadRequest, "request.not_valid"))?
        };
        let found = catalog
            .script(app.id, &script)
            .filter(|s| s.kind == "server" && s.published > 0)
            .ok_or_else(|| no_script(&script))?;
        let mut host = no50kyear_records::scripts::ScriptHost {
            conn: &mut caller.tx,
            catalog: &catalog,
            chain: None,
            locale: caller.locale,
            app: app.id,
        };
        let result = no50kyear_records::scripts::run(
            &mut host,
            app.id,
            &found.internal_name,
            &found.name,
            input,
        )
        .await?;
        Ok::<_, Error>(json!({ "result": result }))
    }
    .await;
    match done {
        Ok(body) => {
            caller.tx.commit().await.map_err(|e| {
                ApiError(Error::internal(e), caller.locale, caller.request_id.clone())
            })?;
            Ok(axum::Json(body).into_response())
        }
        Err(e) => Err(caller.fail(e)),
    }
}

/// `GET …/modules/{app}/pages`.
pub async fn pages(caller: Caller, Path((_, app)): Path<(String, String)>) -> Answer {
    let listed = (|| {
        let app = caller.app(&app)?;
        let pages: Vec<Json> = caller
            .catalog
            .pages(app.id)
            .filter(|p| p.visible_to(&caller.tokens))
            .map(|p| json!({ "name": p.internal_name, "label": p.name, "hidden": p.hidden }))
            .collect();
        Ok::<_, Error>(json!({ "pages": pages }))
    })();
    listed
        .map(|body| axum::Json(body).into_response())
        .map_err(|e| caller.fail(e))
}

/// `GET …/modules/{app}/pages/{page}`: its components, parents first, with
/// their settings as stored (internal names of what they show).
pub async fn page(
    mut caller: Caller,
    Path((_, app, page)): Path<(String, String, String)>,
) -> Answer {
    let catalog = caller.catalog.clone();
    let done = async {
        let app = caller.app(&app)?.clone();
        let found = catalog
            .page(app.id, &page)
            .filter(|p| p.visible_to(&caller.tokens))
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "page.not_found"))?;
        let components = no50kyear_records::pages::components(&mut caller.tx, found.id).await?;
        let components: Vec<Json> = components
            .iter()
            .map(|c| {
                json!({
                    "id": c.id,
                    "parent": c.parent,
                    "slot": c.slot,
                    "position": c.position,
                    "width": c.width,
                    "kind": c.kind.as_str(),
                    "settings": c.def,
                })
            })
            .collect();
        Ok::<_, Error>(json!({
            "name": found.internal_name,
            "label": found.name,
            "components": components,
        }))
    }
    .await;
    done.map(|body| axum::Json(body).into_response())
        .map_err(|e| caller.fail(e))
}
