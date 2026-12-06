// SPDX-License-Identifier: MIT OR Apache-2.0

//! Files through the API (release 1.2, PROGRESS Q166 (5)): an upload as
//! the key, which may then put the file into a record (the uploader may
//! attach it, `Records::may_attach`), and a download by number for a key
//! that may have it — the same `Files::find` and `files::held` as a page.

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
    LOCATION, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_files::{Document, Found};
use serde::Deserialize;
use serde_json::json;

use crate::{ApiError, ApiState, Caller};

type Answer = Result<Response, ApiError>;

#[derive(Deserialize, Default)]
pub struct Upload {
    /// The file's name, as it is shown.
    #[serde(default)]
    name: String,
}

fn about(document: &Document) -> serde_json::Value {
    json!({
        "id": document.id,
        "name": document.file_name,
        "type": document.content_type,
        "size": document.size_bytes,
        "created_at": document.created_at,
    })
}

fn no_store() -> Error {
    Error::new(ErrorKind::Conflict, "file.no_store")
}

/// `POST /api/v1/workspace/{ws}/files?name=…` with the content as the
/// body: 201 with the file's number, name, type and size.
pub async fn upload(
    State(state): State<ApiState>,
    mut caller: Caller,
    Query(given): Query<Upload>,
    headers: HeaderMap,
    body: Body,
) -> Answer {
    let workspace = caller.catalog.workspace.id;
    let (locale, request_id) = (caller.locale, caller.request_id.clone());
    let done = async {
        let files = state.files.clone().ok_or_else(no_store)?;
        let announced = headers
            .get(CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok());
        if announced.is_some_and(|length| length > files.max_bytes()) {
            return Err(Error::new(ErrorKind::TooLarge, "file.too_large")
                .param("max", files.max_bytes() / (1024 * 1024)));
        }
        let document = files
            .upload(
                &mut caller.tx,
                workspace,
                &given.name,
                body.into_data_stream(),
            )
            .await?;
        caller.tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(document)
    }
    .await;
    match done {
        Ok(document) => {
            let mut answer = (StatusCode::CREATED, axum::Json(about(&document))).into_response();
            if let Ok(to) = HeaderValue::from_str(&format!(
                "/api/v1/workspace/{workspace}/files/{}",
                document.id
            )) {
                answer.headers_mut().insert(LOCATION, to);
            }
            Ok(answer)
        }
        Err(e) => Err(ApiError(e, locale, request_id)),
    }
}

/// `GET /api/v1/workspace/{ws}/files/{file}`: the content, as an
/// attachment that is never sniffed; `file.not_found` for a key that may
/// not have it, whether it exists or not.
pub async fn download(
    State(state): State<ApiState>,
    mut caller: Caller,
    Path((_, file)): Path<(String, String)>,
) -> Answer {
    let workspace = caller.catalog.workspace.id;
    let catalog = caller.catalog.clone();
    let found = async {
        let files = state.files.clone().ok_or_else(no_store)?;
        let id: i64 = file
            .parse()
            .map_err(|_| Error::new(ErrorKind::NotFound, "file.not_found"))?;
        let document = match files.find(&mut caller.tx, workspace, id).await? {
            Found::Granted(document) => document,
            Found::IfHeld(pending) => {
                let held =
                    no50kyear_records::files::held(&mut caller.tx, &catalog, pending.id()).await?;
                pending.grant(held)?
            }
        };
        Ok::<_, Error>((files, document))
    }
    .await;
    let (files, document) = found.map_err(|e| caller.fail(e))?;
    let content = files.read(&document).await.map_err(|e| caller.fail(e))?;
    let mut headers = HeaderMap::new();
    let mut set = |name, value: &str| {
        if let Ok(value) = HeaderValue::from_str(value) {
            headers.insert(name, value);
        }
    };
    set(CONTENT_TYPE, &document.content_type);
    set(CONTENT_LENGTH, &document.size_bytes.to_string());
    set(CACHE_CONTROL, "private, no-cache");
    set(X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(CONTENT_SECURITY_POLICY, "sandbox; default-src 'none'");
    let name: String = document
        .file_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    set(
        CONTENT_DISPOSITION,
        &format!("attachment; filename=\"{name}\""),
    );
    Ok((StatusCode::OK, headers, Body::from_stream(content)).into_response())
}
