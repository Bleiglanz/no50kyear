// SPDX-License-Identifier: MIT OR Apache-2.0

//! Outbound webhooks (plan 6.4b) through the router and the job that
//! delivers, against PostgreSQL and a receiver on this machine: the secret
//! shown once and never readable by the app role, a signed call made in the
//! write of an automation, a delivery again, an address the operator does
//! not allow, and who may do what.

mod common;

use std::sync::{Arc, Mutex};

use axum::http::{HeaderMap, StatusCode};
use common::*;
use no50kyear_catalog::testing::scalar_text;
use no50kyear_jobs::{Options, Registry, Worker};
use no50kyear_records::webhooks::{DELIVER_JOB, signature};

/// What the receiver got: (headers as name=value, body).
type Calls = Arc<Mutex<Vec<(Vec<(String, String)>, String)>>>;

async fn receiver() -> (u16, Calls) {
    let calls: Calls = Arc::new(Mutex::new(Vec::new()));
    let kept = calls.clone();
    let app = axum::Router::new().route(
        "/ok/hook",
        axum::routing::post(move |headers: HeaderMap, body: String| {
            let kept = kept.clone();
            async move {
                let headers = headers
                    .iter()
                    .map(|(n, v)| (n.as_str().to_string(), v.to_str().unwrap_or("").to_string()))
                    .collect();
                kept.lock().unwrap().push((headers, body));
                "thanks"
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (port, calls)
}

fn header<'h>(headers: &'h [(String, String)], name: &str) -> &'h str {
    headers
        .iter()
        .find(|(n, _)| n == name)
        .map_or("", |(_, v)| v.as_str())
}

/// Runs the delivering job until `until` counts something.
async fn deliver(site: &Site, allow: &str, until: &str) {
    let outbound = Arc::new(no50kyear_script::http::Outbound::new(&[allow.to_string()]).unwrap());
    let worker = Worker::new(
        site.t.db.clone(),
        Registry::new().register(DELIVER_JOB, no50kyear_web::deliver_job(outbound)),
        Options {
            poll: std::time::Duration::from_millis(20),
            ..Options::default()
        },
    );
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(worker.run(stopped));
    for _ in 0..500 {
        if site.t.count(until).await > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    stop.send(true).unwrap();
    running.await.unwrap().unwrap();
}

fn secret_of(body: &str) -> String {
    let at = body
        .find("id=\"nx-webhook-secret\"")
        .expect("the secret is shown");
    let rest = &body[at..];
    let from = rest.find("<code>").unwrap() + 6;
    rest[from..from + rest[from..].find('<').unwrap()].to_string()
}

#[tokio::test]
async fn an_automation_calls_a_signed_webhook_once_its_write_is_saved() {
    let (port, calls) = receiver().await;
    let allow = format!("http://127.0.0.1:{port}/ok");
    let site = site_with_outbound(std::slice::from_ref(&allow)).await;
    with_administrators(&site).await;
    let mut olga = Browser::of(&site, "olga").await;
    let mut olga = olga.htmx(&site, None).await;
    olga.post(&site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(&site, "/w/4/apps", "name=Lab").await;
    olga.post(&site, "/w/4/a/lab/tables", "name=Items").await;
    for field in ["name=Name&type=text", "name=Stock&type=number"] {
        let made = olga.post(&site, "/w/4/a/lab/t/items/fields", field).await;
        assert!(made.status.is_success(), "{}", made.body);
    }
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    site.t
        .owner_sql("INSERT INTO meta.membership SELECT 4, id, 'viewer' FROM meta.usr WHERE email = 'bob@example.org'")
        .await;

    // Made: the secret once, then never again; the app role cannot read it.
    let made = olga
        .post(
            &site,
            "/w/4/settings/webhooks",
            &format!("name=Shipping&url=http%3A%2F%2F127.0.0.1%3A{port}%2Fok%2Fhook"),
        )
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let secret = secret_of(&made.body);
    assert!(secret.len() >= 32, "{secret}");
    let later = olga.get(&site, "/w/4/settings/webhooks/shipping").await;
    assert!(!later.body.contains(&secret));
    let read = sqlx::query_scalar::<_, String>("SELECT secret FROM meta.webhook")
        .fetch_one(&site.t.db.app)
        .await;
    assert!(read.is_err(), "the app role reads no secret");
    let far = olga
        .post(
            &site,
            "/w/4/settings/webhooks",
            "name=Far&url=https%3A%2F%2Felsewhere.example.org%2Fin",
        )
        .await;
    assert!(
        far.body
            .contains("not among those the installation may call"),
        "{}",
        far.body
    );
    let wrong = olga
        .post(
            &site,
            "/w/4/settings/webhooks",
            "name=Wrong&url=ftp%3A%2F%2Fx",
        )
        .await;
    assert_eq!(wrong.status, StatusCode::UNPROCESSABLE_ENTITY);

    // An automation calls them when an item is made.
    for (name, hook) in [("Ship", "shipping"), ("Far away", "far")] {
        let saved = olga
            .post(
                &site,
                "/w/4/a/lab/t/items/automations",
                &format!("name={name}&ev.create=1&a.0.do=call_webhook&a.0.webhook={hook}"),
            )
            .await;
        assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    }
    let unknown = olga
        .post(
            &site,
            "/w/4/a/lab/t/items/automations",
            "name=Nowhere&ev.create=1&a.0.do=call_webhook&a.0.webhook=nowhere",
        )
        .await;
    assert_eq!(unknown.status, StatusCode::UNPROCESSABLE_ENTITY);
    let made = olga
        .post(
            &site,
            "/w/4/a/lab/t/items/records?view=all",
            "_form=1&f.name=Bolt&f.stock=3",
        )
        .await;
    assert!(made.status.is_success(), "{}", made.body);
    assert_eq!(
        calls.lock().unwrap().len(),
        0,
        "nothing is called in the write"
    );

    deliver(
        &site,
        &allow,
        "SELECT (count(*) = 2)::int::bigint FROM meta.webhook_delivery WHERE state <> 'waiting'",
    )
    .await;
    let got = calls.lock().unwrap().clone();
    assert_eq!(got.len(), 1);
    let (headers, body) = &got[0];
    let timestamp: i64 = header(headers, "x-no50kyear-timestamp").parse().unwrap();
    assert_eq!(
        header(headers, "x-no50kyear-signature"),
        format!("sha256={}", signature(&secret, timestamp, body))
    );
    assert_eq!(header(headers, "x-no50kyear-event"), "create");
    assert_eq!(header(headers, "content-type"), "application/json");
    let json: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(json["record"]["fields"]["name"], "Bolt");
    assert_eq!(json["table"], "items");
    assert_eq!(json["automation"], "ship");
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(w.internal_name || ' ' || d.state || ' ' || coalesce(d.last_status::text, d.last_error), ', ' ORDER BY w.internal_name) \
             FROM meta.webhook_delivery d JOIN meta.webhook w ON w.id = d.webhook_id"
        )
        .await,
        "far failed script.http_not_allowed, shipping delivered 200"
    );
    let page = olga.get(&site, "/w/4/settings/webhooks/shipping").await;
    assert!(
        page.body.contains("data-state=\"delivered\""),
        "{}",
        page.body
    );

    // Called again: the same delivery, a new signature.
    let delivery = site
        .t
        .count("SELECT d.id FROM meta.webhook_delivery d JOIN meta.webhook w ON w.id = d.webhook_id WHERE w.internal_name = 'shipping'")
        .await;
    let again = olga
        .post(
            &site,
            &format!("/w/4/settings/webhooks/shipping/deliveries/{delivery}"),
            "",
        )
        .await;
    assert_eq!(again.status, StatusCode::NO_CONTENT, "{}", again.body);
    deliver(
        &site,
        &allow,
        "SELECT count(*) FROM meta.webhook_delivery WHERE attempts = 2 AND state = 'delivered'",
    )
    .await;
    let got = calls.lock().unwrap().clone();
    assert_eq!(got.len(), 2);
    assert_eq!(
        header(&got[1].0, "x-no50kyear-delivery"),
        header(&got[0].0, "x-no50kyear-delivery")
    );

    // A new secret is shown once and signs from then on.
    let renewed = olga
        .post(&site, "/w/4/settings/webhooks/shipping/secret", "")
        .await;
    assert_ne!(secret_of(&renewed.body), secret);

    // A webhook an automation calls stays.
    let kept = olga.delete(&site, "/w/4/settings/webhooks/shipping").await;
    assert_eq!(kept.status, StatusCode::CONFLICT, "{}", kept.body);
    assert!(
        kept.body.contains("“Ship” calls this webhook"),
        "{}",
        kept.body
    );

    // Not for a viewer.
    let mut bob = Browser::of(&site, "bob").await;
    assert_eq!(
        bob.get(&site, "/w/4/settings/webhooks").await.status,
        StatusCode::FORBIDDEN
    );
    let mut bob = bob.htmx(&site, None).await;
    assert_eq!(
        bob.post(
            &site,
            "/w/4/settings/webhooks",
            "name=X&url=https%3A%2F%2Fx.example.org"
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
}
