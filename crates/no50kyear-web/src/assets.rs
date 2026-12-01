// SPDX-License-Identifier: MIT OR Apache-2.0

//! Everything the browser loads is embedded in the binary and served under a
//! URL that contains the hash of the file (ADR 7): `/assets/{hash}/{path}`.
//! Such a URL never changes its content, so it may be cached for good.

use axum::extract::Path;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

#[derive(rust_embed::RustEmbed)]
#[folder = "../../assets"]
#[include = "css/*"]
#[include = "js/*"]
#[include = "vendor/*.js"]
#[include = "vendor/*.css"]
#[include = "vendor/*.txt"]
struct Files;

/// First 16 hex digits of the file's SHA-256.
fn hash_of(file: &rust_embed::EmbeddedFile) -> String {
    file.metadata.sha256_hash()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The URL templates put into pages, for example `url("vendor/htmx.min.js")`.
///
/// Panics for a file that is not embedded: that is a defect in a template,
/// found by the first test that renders it.
pub fn url(path: &str) -> String {
    let file = Files::get(path).unwrap_or_else(|| panic!("asset {path} is not embedded"));
    format!("/assets/{}/{path}", hash_of(&file))
}

/// Paths of all embedded files.
/// What comes with the binary and is used, not served: the sample bundles.
#[derive(rust_embed::RustEmbed)]
#[folder = "../../assets"]
#[include = "samples/*.zip"]
#[include = "templates/*.zip"]
struct Samples;

/// The content of a sample bundle (`samples/<name>.zip`) or of a starter
/// template (`templates/<name>.zip`, plan 7.5).
pub fn content(path: &str) -> Option<Vec<u8>> {
    Samples::get(path).map(|file| file.data.into_owned())
}

pub fn paths() -> Vec<String> {
    Files::iter().map(|p| p.to_string()).collect()
}

pub(crate) async fn serve(Path((hash, path)): Path<(String, String)>) -> Response {
    let Some(file) = Files::get(&path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // An old page asking for an old version must not get the new file under the old name.
    if hash != hash_of(&file) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mut mime = mime_guess::from_path(&path)
        .first_or_octet_stream()
        .to_string();
    if mime.starts_with("text/") || mime == "application/javascript" {
        mime.push_str("; charset=utf-8");
    }
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_str(&mime)
                    .unwrap_or(HeaderValue::from_static("application/octet-stream")),
            ),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=31536000, immutable"),
            ),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
        ],
        file.data.into_owned(),
    )
        .into_response()
}
