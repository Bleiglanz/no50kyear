// SPDX-License-Identifier: MIT OR Apache-2.0

//! Account security through the pages (plan 5.8): the second step of
//! signing in set up, used and turned off; one's own sessions listed and
//! ended; and the metrics.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use no50kyear_auth::second_factor::code_at;
use std::time::{SystemTime, UNIX_EPOCH};

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// The text of the first element with this class.
fn inner(body: &str, class: &str) -> String {
    let start = body.find(&format!("class=\"{class}\"")).expect(class);
    let from = body[start..].find('>').unwrap() + start + 1;
    let to = body[from..].find('<').unwrap() + from;
    body[from..to].to_string()
}

/// The recovery codes of a page that shows them.
fn recovery_codes(body: &str) -> Vec<String> {
    let start = body.find("nx-recovery-codes").expect("recovery codes");
    body[start..]
        .split("<li><code>")
        .skip(1)
        .take(10)
        .map(|part| part.split('<').next().unwrap().to_string())
        .collect()
}

/// Signs Alice in with password and code, in a new browser.
async fn sign_in_with_code(site: &Site, code: &str) -> (Browser, Answer) {
    let mut browser = Browser::default();
    let answer = browser.login(site, "alice@example.org", PASSWORD).await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER, "{}", answer.body);
    assert_eq!(answer.header("location"), "/login/code?next=/");
    assert!(browser.cookies.contains_key("no50kyear_challenge"));
    assert!(!browser.cookies.contains_key("no50kyear_session"));
    let page = browser.get(site, "/login/code").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("autocomplete=\"one-time-code\""));
    let answer = browser
        .post(
            site,
            "/login/code",
            &format!("_csrf={}&next=%2Faccount&code={code}", page.csrf()),
        )
        .await;
    (browser, answer)
}

#[tokio::test]
async fn the_second_step_is_set_up_used_and_turned_off_through_the_pages() {
    let site = site().await;
    let mut plain = Browser::of(&site, "alice").await;
    let mut alice = plain.htmx(&site, Some("nx-content")).await;
    let mut elsewhere = Browser::of(&site, "alice").await;

    // Off: the page offers to set it up.
    let page = plain.get(&site, "/account").await;
    assert!(
        page.body.contains("hx-post=\"/account/second-factor\""),
        "{}",
        page.body
    );

    // Set up: a QR code and the key to type.
    let started = alice.post(&site, "/account/second-factor", "").await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.body);
    assert!(started.body.contains("src=\"data:image/png;base64,"));
    let secret = inner(&started.body, "nx-secret");
    assert_eq!(secret.len(), 32, "{secret}");
    // A wrong code: the message, and still not on.
    let wrong = alice
        .send(
            &site,
            Method::PUT,
            "/account/second-factor",
            Some("code=000000"),
        )
        .await;
    assert_eq!(wrong.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        wrong.body.contains("This code is not correct"),
        "{}",
        wrong.body
    );
    // The right one: on, with ten recovery codes shown once.
    let code = code_at(&secret, now()).unwrap();
    let on = alice
        .send(
            &site,
            Method::PUT,
            "/account/second-factor",
            Some(&format!("code={code}")),
        )
        .await;
    assert_eq!(on.status, StatusCode::OK, "{}", on.body);
    let codes = recovery_codes(&on.body);
    assert_eq!(codes.len(), 10, "{}", on.body);
    assert!(!plain.get(&site, "/account").await.body.contains(&codes[0]));
    // The other browser was signed out.
    assert_eq!(
        elsewhere.get(&site, "/account").await.status,
        StatusCode::SEE_OTHER
    );

    // Signing in: password, then the page for the code. The code that
    // turned it on is used; the next one opens the session.
    let (_, refused) = sign_in_with_code(&site, &code).await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        refused.body.contains("This code is not correct"),
        "{}",
        refused.body
    );
    let next = code_at(&secret, now() + 30).unwrap();
    let (mut signed_in, done) = sign_in_with_code(&site, &next).await;
    assert_eq!(done.status, StatusCode::SEE_OTHER, "{}", done.body);
    assert_eq!(done.header("location"), "/account");
    assert!(!signed_in.cookies.contains_key("no50kyear_challenge"));
    let account = signed_in.get(&site, "/account").await;
    assert_eq!(account.status, StatusCode::OK);
    assert!(
        account.body.contains("Unused recovery codes: 10"),
        "{}",
        account.body
    );
    // With a recovery code, once.
    let (_, with_code) = sign_in_with_code(&site, &codes[0]).await;
    assert_eq!(with_code.status, StatusCode::SEE_OTHER);
    let (_, again) = sign_in_with_code(&site, &codes[0]).await;
    assert_eq!(again.status, StatusCode::UNPROCESSABLE_ENTITY);
    // Without the challenge cookie the page of the code leads to the password.
    let mut stranger = Browser::default();
    let page = stranger.get(&site, "/login/code").await;
    assert_eq!(page.status, StatusCode::SEE_OTHER);
    assert!(page.header("location").starts_with("/login"));

    // Off, with the password.
    let mut alice = signed_in.htmx(&site, Some("nx-content")).await;
    let refused = alice
        .post(
            &site,
            "/account/second-factor/off",
            "current_password=wrong",
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    let off = alice
        .post(
            &site,
            "/account/second-factor/off",
            "current_password=correct%20horse%20battery",
        )
        .await;
    assert_eq!(off.status, StatusCode::NO_CONTENT, "{}", off.body);
    assert_eq!(off.header("hx-redirect"), "/account?done=second_factor_off");
    let mut plain_again = Browser::default();
    let answer = plain_again
        .login(&site, "alice@example.org", PASSWORD)
        .await;
    assert_eq!(answer.header("location"), "/");
}

#[tokio::test]
async fn sessions_are_listed_with_their_browser_and_ended_one_by_one_or_all_others() {
    let site = site().await;
    let mut phone = Browser::default().with(
        "user-agent",
        "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1",
    );
    phone.login(&site, "alice@example.org", PASSWORD).await;
    let mut laptop = Browser::default().with(
        "user-agent",
        "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0",
    );
    laptop.login(&site, "alice@example.org", PASSWORD).await;
    let mut third = Browser::of(&site, "alice").await;
    let mut bob = Browser::of(&site, "bob").await;

    let page = laptop.get(&site, "/account").await;
    assert!(
        page.body.contains("Safari · iPhone") && page.body.contains("Firefox · Linux"),
        "{}",
        page.body
    );
    assert!(page.body.contains("This browser"));
    // Bob sees his own only.
    let his = bob.get(&site, "/account").await;
    assert!(!his.body.contains("Safari · iPhone"));

    // The phone's session, by its id on the laptop's page.
    let marker = "data-session=\"";
    let ids: Vec<String> = page
        .body
        .split(marker)
        .skip(1)
        .map(|p| p.split('"').next().unwrap().to_string())
        .collect();
    assert_eq!(ids.len(), 3);
    let phone_row = page
        .body
        .split(marker)
        .skip(1)
        .find(|p| p.contains("iPhone"))
        .unwrap();
    let phone_id = phone_row.split('"').next().unwrap();
    // Bob cannot end it.
    let mut as_bob = bob.htmx(&site, None).await;
    let refused = as_bob
        .delete(&site, &format!("/account/sessions/{phone_id}"))
        .await;
    assert_eq!(refused.status, StatusCode::NOT_FOUND);
    assert_eq!(phone.get(&site, "/account").await.status, StatusCode::OK);
    // Alice on her laptop can.
    let mut as_laptop = laptop.htmx(&site, None).await;
    let ended = as_laptop
        .delete(&site, &format!("/account/sessions/{phone_id}"))
        .await;
    assert_eq!(ended.status, StatusCode::NO_CONTENT, "{}", ended.body);
    assert_eq!(
        phone.get(&site, "/account").await.status,
        StatusCode::SEE_OTHER
    );

    // Everywhere else: the third browser goes, the laptop and Bob stay.
    let others = as_laptop.delete(&site, "/account/sessions").await;
    assert_eq!(others.header("hx-redirect"), "/account?done=sessions");
    assert_eq!(
        third.get(&site, "/account").await.status,
        StatusCode::SEE_OTHER
    );
    assert_eq!(laptop.get(&site, "/account").await.status, StatusCode::OK);
    assert_eq!(bob.get(&site, "/account").await.status, StatusCode::OK);

    // Ending this browser's own session signs it out.
    let page = laptop.get(&site, "/account").await;
    let own = page
        .body
        .split(marker)
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_string();
    let mut as_laptop = laptop.htmx(&site, None).await;
    let out = as_laptop
        .delete(&site, &format!("/account/sessions/{own}"))
        .await;
    assert_eq!(out.header("hx-redirect"), "/login");
    assert_eq!(
        laptop.get(&site, "/account").await.status,
        StatusCode::SEE_OTHER
    );
}

#[tokio::test]
async fn metrics_count_requests_by_route_pattern_and_say_how_the_pools_and_the_queue_are() {
    let site = site().await;
    let mut alice = Browser::of(&site, "alice").await;
    for _ in 0..3 {
        let answer = alice.get(&site, "/w/1").await;
        assert_eq!(answer.status, StatusCode::OK);
    }
    alice.get(&site, "/w/999999").await;
    let text = no50kyear_web::metrics::render(&site.t.db).await;
    // By the pattern of the route, never by the address.
    assert!(
        text.contains("no50kyear_http_request_duration_seconds_count{route=\"/w/{ws}\",method=\"GET\",status=\"2xx\"}"),
        "{text}"
    );
    assert!(text.contains("status=\"4xx\""), "{text}");
    // (Only the labels: a duration sum can well contain "999999".)
    assert!(
        !text.contains("route=\"/w/1\"") && !text.contains("route=\"/w/999999\""),
        "{text}"
    );
    assert!(text.contains("le=\"+Inf\""));
    for line in [
        "# TYPE no50kyear_http_request_duration_seconds histogram",
        "no50kyear_db_pool_connections{pool=\"app\",state=\"used\"}",
        "no50kyear_db_pool_connections{pool=\"auth\",state=\"idle\"}",
        "no50kyear_sse_connections ",
        "no50kyear_up 1",
        "no50kyear_build_info{version=\"",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }

    // Served on its own router, as text for Prometheus.
    use tower::ServiceExt;
    let response = no50kyear_web::metrics::router(site.t.db.clone())
        .oneshot(
            axum::http::Request::builder()
                .uri("/metrics")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/plain; version=0.0.4")
    );
    // And not on the address of the pages.
    assert_eq!(
        alice.get(&site, "/metrics").await.status,
        StatusCode::NOT_FOUND
    );
}
