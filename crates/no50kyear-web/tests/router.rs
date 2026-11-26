// SPDX-License-Identifier: MIT OR Apache-2.0

//! The session-less routes through the real router.

use axum::body::Body;
use axum::http::{Request, Response, StatusCode};
use tower::ServiceExt;

async fn get(path: &str, headers: &[(&str, &str)]) -> Response<Body> {
    let mut request = Request::builder().uri(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    no50kyear_web::router_without_session()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

async fn text(response: Response<Body>) -> String {
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 22)
        .await
        .unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

fn header<'a>(response: &'a Response<Body>, name: &str) -> &'a str {
    response
        .headers()
        .get(name)
        .map(|v| v.to_str().unwrap())
        .unwrap_or("")
}

#[tokio::test]
async fn healthz_answers_without_a_session() {
    let response = get("/healthz", &[]).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(text(response).await, "ok\n");
}

#[tokio::test]
async fn an_asset_is_served_under_its_hash_and_cached_for_good() {
    let url = no50kyear_web::assets::url("vendor/htmx.min.js");
    let (_, rest) = url
        .strip_prefix("/assets/")
        .unwrap()
        .split_once('/')
        .unwrap();
    assert_eq!(rest, "vendor/htmx.min.js");
    let response = get(&url, &[]).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header(&response, "cache-control"),
        "public, max-age=31536000, immutable"
    );
    assert_eq!(
        header(&response, "content-type"),
        "text/javascript; charset=utf-8"
    );
    assert_eq!(header(&response, "x-content-type-options"), "nosniff");
    let body = text(response).await;
    assert!(body.starts_with("var htmx="), "{}", &body[..40]);
}

#[tokio::test]
async fn the_stylesheet_has_its_type() {
    let response = get(&no50kyear_web::assets::url("css/base.css"), &[]).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(header(&response, "content-type"), "text/css; charset=utf-8");
}

#[tokio::test]
async fn the_hash_is_sixteen_hex_digits_and_differs_per_file() {
    let hash = |path: &str| {
        no50kyear_web::assets::url(path)
            .split('/')
            .nth(2)
            .unwrap()
            .to_string()
    };
    let (a, b) = (hash("vendor/htmx.min.js"), hash("css/base.css"));
    assert!(
        a.len() == 16 && a.chars().all(|c| c.is_ascii_hexdigit()),
        "{a}"
    );
    assert_ne!(a, b);
}

#[tokio::test]
async fn a_wrong_hash_is_not_found() {
    assert_eq!(
        get("/assets/0000000000000000/vendor/htmx.min.js", &[])
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn files_that_are_not_meant_for_the_browser_are_not_embedded() {
    let paths = no50kyear_web::assets::paths();
    assert!(
        paths.contains(&"vendor/htmx.min.js".to_string()),
        "{paths:?}"
    );
    for path in &paths {
        assert!(
            !path.ends_with(".md") && !path.ends_with("LICENSE") && !path.starts_with("i18n/"),
            "{path}"
        );
    }
    for path in [
        "vendor/THIRD-PARTY.md",
        "vendor/htmx.LICENSE",
        "../Cargo.toml",
        "..%2f..%2fCargo.toml",
    ] {
        let response = get(&format!("/assets/0000000000000000/{path}"), &[]).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn every_response_carries_a_request_id() {
    let response = get("/healthz", &[]).await;
    let id = header(&response, "x-request-id").to_string();
    assert_eq!(id.len(), 36, "{id}");
    let other = get("/nothing-here", &[]).await;
    assert_eq!(other.status(), StatusCode::NOT_FOUND);
    assert_ne!(header(&other, "x-request-id"), id);
}

#[tokio::test]
async fn a_plain_id_from_a_proxy_is_kept_and_a_strange_one_replaced() {
    let kept = get("/healthz", &[("x-request-id", "proxy-12345678")]).await;
    assert_eq!(header(&kept, "x-request-id"), "proxy-12345678");
    for strange in ["short", "with space 12345", "<script>alert(1)</script>"] {
        let response = get("/healthz", &[("x-request-id", strange)]).await;
        let id = header(&response, "x-request-id");
        assert_eq!(id.len(), 36, "{strange} -> {id}");
    }
}
