// SPDX-License-Identifier: MIT OR Apache-2.0

//! Inbound webhooks (plan 6.4c) through the router: made on the pages of a
//! table, called at `/hooks/{ws}/{app}/{name}` with the secret as a bearer
//! token or a signature, acting as the automation of the workspace; what
//! a call without its secret, with an old signature, a wrong body or a
//! value that does not fit gets; and the log of calls.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use no50kyear_catalog::testing::scalar_text;
use no50kyear_records::webhooks::signature;

const HOOK: &str = "/hooks/4/lab/orders";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Items").await;
    for field in [
        "name=Name&type=text",
        "name=Code&type=text",
        "name=Stock&type=number",
    ] {
        let made = olga.post(site, "/w/4/a/lab/t/items/fields", field).await;
        assert!(made.status.is_success(), "{}", made.body);
    }
    let unique = olga
        .patch(
            site,
            "/w/4/a/lab/t/items/fields/code",
            "name=Code&internal_name=code&type=text&unique=1",
        )
        .await;
    assert!(unique.status.is_success(), "{}", unique.body);
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    site.t
        .owner_sql("INSERT INTO meta.membership SELECT 4, id, 'viewer' FROM meta.usr WHERE email = 'bob@example.org'")
        .await;
    olga
}

async fn call(site: &Site, headers: &[(&'static str, String)], body: &str) -> Answer {
    let mut caller = Browser::default();
    for (name, value) in headers {
        caller = caller.with(name, value);
    }
    caller.json(site, Method::POST, HOOK, body).await
}

fn signed(secret: &str, at: i64, body: &str) -> Vec<(&'static str, String)> {
    vec![
        ("x-no50kyear-timestamp", at.to_string()),
        (
            "x-no50kyear-signature",
            format!("sha256={}", signature(secret, at, body)),
        ),
    ]
}

#[tokio::test]
async fn another_system_makes_and_changes_records_through_an_inbound_webhook() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let made = olga
        .post(
            &site,
            "/w/4/a/lab/t/items/inbound",
            "name=Orders&mode=upsert&key=code&map.name=%2Fitem%2Fname&map.code=%2Fitem%2Fcode&map.stock=%2Fqty",
        )
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    assert!(made.body.contains(HOOK), "{}", made.body);
    let at = made
        .body
        .find("id=\"nx-inbound-secret\"")
        .expect("the secret is shown");
    let rest = &made.body[at..];
    let from = rest.find("<code>").unwrap() + 6;
    let secret = rest[from..from + rest[from..].find('<').unwrap()].to_string();
    let bearer = vec![("authorization", format!("Bearer {secret}"))];
    let body = r#"{"item": {"name": "Bolt", "code": "B-1"}, "qty": 5}"#;

    // Without a role for the automation, a call cannot act.
    let early = call(&site, &bearer, body).await;
    assert_eq!(
        early.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        early.body
    );
    assert!(
        early.body.contains("inbound.no_principal"),
        "{}",
        early.body
    );
    let role = olga
        .patch(&site, "/w/4/settings/automation-role", "base_role=editor")
        .await;
    assert!(role.status.is_success(), "{}", role.body);

    // Without its secret, with another, or to no hook: the same answer.
    let none = call(&site, &[], body).await;
    let wrong = call(&site, &[("authorization", "Bearer nope".into())], body).await;
    let mut elsewhere = Browser::default().with("authorization", &format!("Bearer {secret}"));
    let nowhere = elsewhere
        .json(&site, Method::POST, "/hooks/4/lab/nothing", body)
        .await;
    for answer in [&none, &wrong, &nowhere] {
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{}", answer.body);
        assert!(answer.body.contains("inbound.not_found"));
    }

    // Made, as the automation; then changed by its key, signed.
    let first = call(&site, &bearer, body).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    assert!(first.body.contains("\"created\""), "{}", first.body);
    let now = chrono::Utc::now().timestamp();
    let more = r#"{"item": {"name": "Bolt M8", "code": "B-1"}, "qty": 7}"#;
    let second = call(&site, &signed(&secret, now, more), more).await;
    assert!(second.body.contains("\"changed\""), "{}", second.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT i.name || ' ' || i.code || ' ' || i.stock || ' ' || u.display_name \
             FROM ws_4_v.items i JOIN meta.usr u ON u.id = i.updated_by"
        )
        .await,
        "Bolt M8 B-1 7 Automation"
    );
    // A signature of long ago is no signature.
    let old = call(&site, &signed(&secret, now - 3600, more), more).await;
    assert_eq!(old.status, StatusCode::NOT_FOUND);
    // No session of the call outlives it.
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.session s JOIN meta.usr u ON u.id = s.user_id WHERE u.kind = 'system'")
            .await,
        0
    );

    // A value that does not fit: refused, said why, and logged.
    let bad = call(
        &site,
        &bearer,
        r#"{"item": {"name": "Nut", "code": "N-1"}, "qty": "many"}"#,
    )
    .await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", bad.body);
    assert!(bad.body.contains("\"field\":\"stock\""), "{}", bad.body);
    let not_json = call(&site, &bearer, "this is no json").await;
    assert_eq!(
        not_json.status,
        StatusCode::BAD_REQUEST,
        "{}",
        not_json.body
    );
    let big = format!(r#"{{"qty": 1, "x": "{}"}}"#, "x".repeat(1024 * 1024));
    let too_big = call(&site, &bearer, &big).await;
    assert_eq!(too_big.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(site.t.count("SELECT count(*) FROM ws_4_v.items").await, 1);
    let page = olga.get(&site, "/w/4/a/lab/t/items/inbound/orders").await;
    for outcome in ["created", "changed", "refused"] {
        assert!(
            page.body.contains(&format!("data-outcome=\"{outcome}\"")),
            "{outcome}: {}",
            page.body
        );
    }
    assert!(page.body.contains("stock: "), "{}", page.body);
    assert!(!page.body.contains(&secret), "the secret is shown once");

    // Switched off, it is not there.
    let off = olga
        .put(
            &site,
            "/w/4/a/lab/t/items/inbound/orders",
            "mode=upsert&key=code&map.name=%2Fitem%2Fname&map.code=%2Fitem%2Fcode&map.stock=%2Fqty",
        )
        .await;
    assert!(off.status.is_success(), "{}", off.body);
    assert_eq!(
        call(&site, &bearer, body).await.status,
        StatusCode::NOT_FOUND
    );

    // The secret is not the app role's to read; the pages not a viewer's.
    let read = sqlx::query_scalar::<_, String>("SELECT secret FROM meta.inbound_hook")
        .fetch_one(&site.t.db.app)
        .await;
    assert!(read.is_err());
    let mut bob = Browser::of(&site, "bob").await;
    assert_eq!(
        bob.get(&site, "/w/4/a/lab/t/items/inbound").await.status,
        StatusCode::FORBIDDEN
    );
}
