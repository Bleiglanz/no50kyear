// SPDX-License-Identifier: MIT OR Apache-2.0

//! The branding of an organization (plan 7.8): colours and a logo set by
//! an administrator of the organization, shown on the pages of its
//! workspaces, the logo served to whoever belongs to it and to nobody else;
//! what is no colour or no picture is refused.
//!
//! Olga administers organization 1 and makes workspace 4 in it; Alice is
//! an editor there; Carol belongs to no workspace of it.

mod common;

use axum::http::StatusCode;
use base64::Engine;
use common::*;

/// A PNG of one white pixel.
const PNG: [u8; 69] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x08, 0xd7, 0x63, 0xf8, 0xff, 0xff, 0x3f,
    0x00, 0x05, 0xfe, 0x02, 0xfe, 0xdc, 0xcc, 0x59, 0xe7, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e,
    0x44, 0xae, 0x42, 0x60, 0x82,
];

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[tokio::test]
async fn an_organization_is_branded_and_its_workspaces_show_it() {
    let site = site().await;
    with_administrators(&site).await;
    let mut olga = Browser::of(&site, "olga").await.htmx(&site, None).await;
    olga.post(&site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    site.t
        .owner_sql(
            "INSERT INTO meta.membership SELECT 4, id, 'editor' FROM meta.usr WHERE email = 'alice@example.org'",
        )
        .await;

    // The organization's page leads to it; nothing set yet.
    let mut plain = Browser::of(&site, "olga").await;
    assert!(
        plain
            .get(&site, "/o/1")
            .await
            .body
            .contains("href=\"/o/1/branding\"")
    );
    let page = plain.get(&site, "/o/1/branding").await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains("id=\"nx-branding\""));

    // Colours and a logo.
    let logo = base64::engine::general_purpose::STANDARD.encode(PNG);
    let saved = olga
        .post(
            &site,
            "/o/1/branding",
            &format!(
                "nav=%231E3A5F&nav_on=1&background=%23f5f0e1&background_on=1&logo_data={}",
                encode(&logo)
            ),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);

    // Alice sees them on the pages of the workspace, with readable text.
    let mut alice = Browser::of(&site, "alice").await;
    let home = alice.get(&site, "/w/4").await;
    assert!(
        home.body
            .contains("--nx-brand-nav:#1e3a5f;--nx-brand-nav-text:#ffffff;")
            && home
                .body
                .contains("--nx-brand-side:#f5f0e1;--nx-brand-side-text:#111111;"),
        "{}",
        home.body
    );
    let src = home
        .body
        .split("class=\"nx-brand-logo\" src=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_else(|| panic!("{}", home.body))
        .to_string();
    assert!(src.starts_with("/o/1/logo?v="), "{src}");
    let picture = alice.get(&site, &src).await;
    assert_eq!(picture.status, StatusCode::OK);
    assert_eq!(picture.header("content-type"), "image/png");
    assert_eq!(picture.header("x-content-type-options"), "nosniff");
    assert_eq!(picture.bytes, PNG.to_vec());

    // Not for someone outside the organization's workspaces, and only its
    // administrators change it.
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(
        carol.get(&site, "/o/1/logo").await.status,
        StatusCode::NOT_FOUND
    );
    let mut alice_htmx = alice.htmx(&site, None).await;
    assert_eq!(
        alice_htmx
            .post(&site, "/o/1/branding", "nav=%23000000&nav_on=1")
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // No colour, no picture: the form again with its message.
    let bad = olga.post(&site, "/o/1/branding", "nav=red&nav_on=1").await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", bad.body);
    assert!(bad.body.contains("six hexadecimal digits"), "{}", bad.body);
    let svg = base64::engine::general_purpose::STANDARD.encode("<svg onload=\"alert(1)\"/>");
    let bad = olga
        .post(
            &site,
            "/o/1/branding",
            &format!("logo_data={}", encode(&svg)),
        )
        .await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(bad.body.contains("PNG, JPEG or WebP"), "{}", bad.body);

    // Taken away again: the program's look, and no logo.
    let plain_again = olga.post(&site, "/o/1/branding", "logo_remove=1").await;
    assert_eq!(plain_again.status, StatusCode::NO_CONTENT);
    let home = alice.get(&site, "/w/4").await;
    assert!(!home.body.contains("--nx-brand") && !home.body.contains("nx-brand-logo"));
    assert_eq!(
        alice.get(&site, "/o/1/logo").await.status,
        StatusCode::NOT_FOUND
    );
}
