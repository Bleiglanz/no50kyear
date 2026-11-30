// SPDX-License-Identifier: MIT OR Apache-2.0

//! Files of a workspace (ADR 7): `POST /w/{ws}/files` takes one file as
//! the body of the request, `GET /w/{ws}/files/{doc}/{name}` gives one
//! back. Who may do either is decided by `no50kyear-files` on the request
//! transaction.
//!
//! A download is never part of a page of this instance: it goes out with
//! its own content security policy, without sniffing, and anything that
//! is not a picture or a PDF is offered for saving.

use crate::error::respond;
use crate::page;
use crate::session::{AppState, SessionTx, Visitor};
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
    ETAG, IF_NONE_MATCH, LOCATION, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use maud::html;
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_files::Found;

#[derive(serde::Deserialize)]
pub struct Upload {
    /// The name of the file as the person's machine has it.
    #[serde(default)]
    name: String,
}

fn workspace_id(text: &str) -> Result<i64, Error> {
    text.parse()
        .map_err(|_| Error::new(ErrorKind::NotFound, "file.not_found"))
}

/// The address a file is downloaded from.
pub(crate) fn address(workspace: i64, document: i64, name: &str) -> String {
    format!("/w/{workspace}/files/{document}/{}", page::encode(name))
}

/// Takes one file: the body is the file, `?name=` its name. Answers 201
/// with the address of the file and a link to it.
pub async fn upload(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
    Query(query): Query<Upload>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let SessionTx {
        visitor, mut tx, ..
    } = session;
    let stored = async {
        let workspace = workspace_id(&ws)?;
        // What announces itself as too large is not read at all.
        let announced = headers
            .get(CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok());
        if announced.is_some_and(|length| length > state.files.max_bytes()) {
            return Err(Error::new(ErrorKind::TooLarge, "file.too_large")
                .param("max", state.files.max_bytes() / (1024 * 1024)));
        }
        let document = state
            .files
            .upload(&mut tx, workspace, &query.name, body.into_data_stream())
            .await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok(document)
    }
    .await;
    match stored {
        Ok(document) => {
            let to = address(document.workspace_id, document.id, &document.file_name);
            let link = html! {
                a.nx-file href=(to) data-doc=(document.id) data-type=(document.content_type) {
                    (document.file_name)
                }
            };
            let mut response = (StatusCode::CREATED, link).into_response();
            if let Ok(value) = HeaderValue::from_str(&to) {
                response.headers_mut().insert(LOCATION, value);
            }
            response
        }
        Err(e) => respond(&e, &visitor),
    }
}

#[derive(serde::Deserialize)]
pub struct Wanted {
    /// Set: the small picture of the file instead of the file.
    #[serde(default)]
    thumb: String,
}

impl Wanted {
    pub(crate) fn small(&self) -> bool {
        !self.thumb.is_empty()
    }
}

/// A document the caller may have, and whether they may have it whatever
/// holds it (they uploaded it, or administer the workspace); for everyone
/// else `file.not_found`, whether it exists or not.
pub(crate) async fn reachable(
    state: &AppState,
    tx: &mut sqlx::PgConnection,
    workspace: i64,
    id: i64,
) -> Result<(no50kyear_files::Document, bool), Error> {
    match state.files.find(tx, workspace, id).await? {
        Found::Granted(document) => Ok((document, true)),
        // A member who neither uploaded it nor administers the workspace:
        // the file is theirs to read if a record they can read holds it, or
        // a folder of the documents area they see.
        Found::IfHeld(pending) => {
            let catalog = state.catalog.get(tx, workspace).await?;
            let held = no50kyear_records::files::held(tx, &catalog, pending.id()).await?;
            pending.grant(held).map(|d| (d, false))
        }
    }
}

/// Gives a file to someone who may have it. The name in the address is
/// for people and browsers; the number decides. With `?thumb=1` the
/// answer is the small picture of the file, for the same people.
pub async fn download(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, doc, _name)): Path<(String, String, String)>,
    Query(wanted): Query<Wanted>,
    headers: HeaderMap,
) -> Response {
    let SessionTx {
        visitor, mut tx, ..
    } = session;
    let found = async {
        let workspace = workspace_id(&ws)?;
        let id = workspace_id(&doc)?;
        reachable(&state, &mut tx, workspace, id)
            .await
            .map(|(d, _)| d)
    }
    .await;
    // Nothing more is asked of the database; the content can take long.
    drop(tx);
    let document = match found {
        Ok(document) => document,
        Err(e) => return respond(&e, &visitor),
    };
    deliver(
        &state,
        &visitor,
        document,
        !wanted.thumb.is_empty(),
        &headers,
    )
    .await
}

/// The answer that gives a file someone may have: sandboxed, not sniffed,
/// shown in place only if it is a picture or a PDF, asked for again every
/// time. `small`: its small picture instead.
pub(crate) async fn deliver(
    state: &AppState,
    visitor: &Visitor,
    document: no50kyear_files::Document,
    small: bool,
    headers: &HeaderMap,
) -> Response {
    let tag = format!(
        "\"{}{}\"",
        document
            .sha256
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
        if small { "-t" } else { "" }
    );
    let mut answer = HeaderMap::new();
    let mut set = |name, value: &str| {
        if let Ok(value) = HeaderValue::from_str(value) {
            answer.insert(name, value);
        }
    };
    set(ETAG, &tag);
    // Whoever may read it today may not tomorrow: ask every time.
    set(CACHE_CONTROL, "private, no-cache");
    set(X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(CONTENT_SECURITY_POLICY, "sandbox; default-src 'none'");
    if headers
        .get(IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|known| known == tag)
    {
        return (StatusCode::NOT_MODIFIED, answer).into_response();
    }
    if small {
        return match state.files.thumbnail(&document).await {
            Ok((kind, picture)) => {
                set(CONTENT_TYPE, kind);
                set(CONTENT_DISPOSITION, "inline");
                (StatusCode::OK, answer, picture).into_response()
            }
            Err(e) => respond(&e, visitor),
        };
    }
    let content = match state.files.read(&document).await {
        Ok(content) => content,
        Err(e) => return respond(&e, visitor),
    };
    set(CONTENT_TYPE, &document.content_type);
    set(CONTENT_LENGTH, &document.size_bytes.to_string());
    let how = if document.shown_inline() {
        "inline"
    } else {
        "attachment"
    };
    set(
        CONTENT_DISPOSITION,
        &format!(
            "{how}; filename*=UTF-8''{}",
            page::encode(&document.file_name).replace('/', "%2F")
        ),
    );
    (StatusCode::OK, answer, Body::from_stream(content)).into_response()
}
