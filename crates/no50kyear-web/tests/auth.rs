// SPDX-License-Identifier: MIT OR Apache-2.0

//! Login, logout, CSRF and the session extractor through the router,
//! against PostgreSQL.

use axum::http::header::{CACHE_CONTROL, LOCATION, RETRY_AFTER};
use axum::http::{Method, StatusCode};
use no50kyear_auth::Settings;
use no50kyear_core::config::SecureCookies;
use std::time::Duration;

mod common;

use common::*;

// ---------------------------------------------------------------- imprint

/// What the operator says about who runs the instance stands under the
/// login, as written and escaped; without it there is no footer.
#[tokio::test]
async fn the_login_says_who_runs_the_instance_if_the_operator_says_so() {
    let site = site_changed(|state| {
        state.imprint = Some("A demo.\nContact: Jane Doe <jane@example.com>".into());
    })
    .await;
    let mut browser = Browser::default();
    let page = browser.get(&site, "/login").await;
    assert!(
        page.body
            .contains("<footer class=\"nx-imprint\">A demo.<br>Contact: Jane Doe &lt;jane@example.com&gt;</footer>"),
        "{}",
        page.body
    );
    let plain = site_changed(|_| {}).await;
    let page = Browser::default().get(&plain, "/login").await;
    assert!(!page.body.contains("nx-imprint"), "{}", page.body);
}

// ---------------------------------------------------------------- content security policy

/// Every page has a policy with a nonce of its own, and every script of the
/// page carries it: nothing without it runs (plan 5.5).
#[tokio::test]
async fn a_page_allows_only_the_scripts_that_carry_its_nonce() {
    let site = site().await;
    let mut browser = Browser::default();
    let first = browser.get(&site, "/login").await;
    let policy = first.header("content-security-policy").to_string();
    let nonce = policy
        .split("'nonce-")
        .nth(1)
        .and_then(|rest| rest.split('\'').next())
        .expect("a nonce in the policy")
        .to_string();
    assert!(nonce.len() >= 32, "{policy}");
    assert!(policy.contains("'strict-dynamic'"), "{policy}");
    assert!(policy.contains("object-src 'none'"), "{policy}");
    assert!(!policy.contains("unsafe-eval"), "{policy}");
    let scripts = first.body.matches("<script").count();
    assert!(scripts > 5);
    assert_eq!(
        first
            .body
            .matches(&format!("<script nonce=\"{nonce}\""))
            .count(),
        scripts,
        "every script carries the nonce"
    );
    // htmx runs no script it swaps in and evaluates nothing.
    assert!(first.body.contains("&quot;allowScriptTags&quot;:false"));
    assert!(first.body.contains("&quot;allowEval&quot;:false"));
    let second = browser.get(&site, "/login").await;
    assert!(!second.header("content-security-policy").contains(&nonce));
    // Every answer, page or API, guesses no types and names no page to
    // other sites; HSTS only where the request came over https (Q159 g).
    assert_eq!(first.header("x-content-type-options"), "nosniff");
    assert_eq!(first.header("referrer-policy"), "same-origin");
    assert!(first.headers.get("strict-transport-security").is_none());
    let api = browser.get(&site, "/api/v1/workspace/1/records").await;
    assert_eq!(api.header("x-content-type-options"), "nosniff");
    let secure = site_storing(
        no50kyear_auth::Settings::default(),
        no50kyear_core::config::SecureCookies::Always,
        1 << 20,
    )
    .await;
    let page = Browser::default().get(&secure, "/login").await;
    assert_eq!(page.header("strict-transport-security"), "max-age=31536000");
}

// ---------------------------------------------------------------- login

#[tokio::test]
async fn the_login_page_is_a_form_with_a_token_bound_to_the_visitor() {
    let site = site().await;
    let mut browser = Browser::default();
    let page = browser.get(&site, "/login").await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.header(CACHE_CONTROL), "no-store");
    assert!(page.body.contains("<html lang=\"en\">"));
    assert!(page.body.contains("Sign in"));
    assert!(page.body.contains("type=\"password\""));
    let set = page.cookies_set();
    assert_eq!(set.len(), 1);
    assert!(set[0].starts_with("no50kyear_visitor="), "{set:?}");
    assert!(
        set[0].ends_with("; Path=/; HttpOnly; SameSite=Lax"),
        "{set:?}"
    );
    let token = page.csrf();
    assert_eq!(token.len(), 43);
    assert_ne!(
        token, browser.cookies["no50kyear_visitor"],
        "the cookie itself is not in the page"
    );

    // Asked again, the visitor keeps cookie and token.
    let again = browser.get(&site, "/login").await;
    assert!(again.cookies_set().is_empty());
    assert_eq!(again.csrf(), token);
    // Another visitor gets another one.
    assert_ne!(Browser::default().get(&site, "/login").await.csrf(), token);
}

#[tokio::test]
async fn a_login_sets_the_session_cookie_and_leads_to_the_start_page() {
    let site = site().await;
    let mut browser = Browser::default();
    let answer = browser.login(&site, "alice@example.org", PASSWORD).await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER);
    assert_eq!(answer.header(LOCATION), "/");
    let set = answer.cookies_set();
    let session = set
        .iter()
        .find(|c| c.starts_with("no50kyear_session="))
        .unwrap();
    assert!(
        session.ends_with("; Path=/; HttpOnly; SameSite=Lax; Max-Age=2592000"),
        "{session}"
    );
    assert!(
        set.iter()
            .any(|c| c.starts_with("no50kyear_visitor=;") && c.contains("Max-Age=0"))
    );
    assert!(!browser.cookies.contains_key("no50kyear_visitor"));

    let home = browser.get(&site, "/").await;
    assert_eq!(home.status, StatusCode::OK);
    assert_eq!(home.header(CACHE_CONTROL), "no-store");
    assert!(
        home.body.contains("<a href=\"/account\">Alice</a>"),
        "{}",
        home.body
    );
    // htmx sends the token of the session with every request.
    assert!(home.body.contains(&format!(
        "hx-headers=\"{{&quot;x-csrf-token&quot;:&quot;{}&quot;}}\"",
        home.csrf()
    )));
    assert!(!home.body.contains(&browser.cookies["no50kyear_session"]));
    assert_eq!(sessions(&site).await, 1);
}

#[tokio::test]
async fn a_wrong_password_shows_the_form_again_without_a_session() {
    let site = site().await;
    let mut browser = Browser::default();
    for (email, password) in [
        ("alice@example.org", "wrong password"),
        ("nobody@example.org", PASSWORD),
        // Dave's account is disabled.
        ("dave@example.org", PASSWORD),
    ] {
        let answer = browser.login(&site, email, password).await;
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{email}");
        assert!(
            answer
                .body
                .contains("E-mail address or password is not correct.")
        );
        assert!(
            answer.body.contains(&format!("value=\"{email}\"")),
            "the address is kept"
        );
        assert!(!answer.body.contains(password), "the password is not");
        assert!(answer.cookies_set().is_empty());
        // The form can be sent again as it is.
        assert_eq!(answer.csrf().len(), 43);
    }
    assert_eq!(sessions(&site).await, 0);
    assert_eq!(browser.get(&site, "/").await.status, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn logging_in_again_replaces_the_session() {
    let site = site().await;
    let mut browser = Browser::default();
    browser.login(&site, "alice@example.org", PASSWORD).await;
    let first = browser.cookies["no50kyear_session"].clone();

    // The login page sends a logged-in user on.
    let page = browser.get(&site, "/login?next=/account").await;
    assert_eq!(
        (page.status, page.header(LOCATION)),
        (StatusCode::SEE_OTHER, "/account")
    );

    // A second login from the same browser, as another user: with the token of the session it has.
    let home = browser.get(&site, "/").await;
    let form = format!(
        "_csrf={}&email=bob@example.org&password={PASSWORD}",
        home.csrf()
    );
    let answer = browser.post(&site, "/login", &form).await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER);
    let second = browser.cookies["no50kyear_session"].clone();
    assert_ne!(first, second);
    assert_eq!(sessions(&site).await, 1, "the session before is gone");
    assert!(
        browser
            .get(&site, "/")
            .await
            .body
            .contains("<a href=\"/account\">Bob</a>")
    );

    let mut old = Browser::default();
    old.cookies.insert("no50kyear_session".into(), first);
    let answer = old.get(&site, "/").await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER);
    assert!(
        answer
            .cookies_set()
            .iter()
            .any(|c| c.starts_with("no50kyear_session=;")),
        "a cookie that is no longer valid is removed"
    );
}

#[tokio::test]
async fn after_login_only_local_targets_are_followed() {
    let site = site().await;
    for (next, expected) in [
        ("%2Fw%2F1%2Fa%2F2%3Fsort%3D-name", "/w/1/a/2?sort=-name"),
        ("%2F%2Fevil.example", "/"),
        ("https%3A%2F%2Fevil.example%2F", "/"),
        ("%2F%5Cevil.example", "/"),
    ] {
        let mut browser = Browser::default();
        let page = browser.get(&site, &format!("/login?next={next}")).await;
        let form = format!(
            "_csrf={}&email=alice@example.org&password={PASSWORD}&next={next}",
            page.csrf()
        );
        let answer = browser.post(&site, "/login", &form).await;
        assert_eq!(answer.header(LOCATION), expected, "{next}");
    }
}

#[tokio::test]
async fn logout_ends_the_session_in_the_database() {
    let site = site().await;
    let mut browser = Browser::default();
    browser.login(&site, "alice@example.org", PASSWORD).await;
    let stolen = browser.clone();
    let home = browser.get(&site, "/").await;

    let answer = browser
        .post(&site, "/logout", &format!("_csrf={}", home.csrf()))
        .await;
    assert_eq!(
        (answer.status, answer.header(LOCATION)),
        (StatusCode::SEE_OTHER, "/login")
    );
    assert!(!browser.cookies.contains_key("no50kyear_session"));
    assert_eq!(sessions(&site).await, 0);
    // A copy of the cookie is worth nothing afterwards.
    let mut stolen = stolen;
    assert_eq!(stolen.get(&site, "/").await.status, StatusCode::SEE_OTHER);
}

// ---------------------------------------------------------------- CSRF

#[tokio::test]
async fn unsafe_requests_without_the_right_token_are_refused() {
    let site = site().await;
    let mut alice = Browser::default();
    alice.login(&site, "alice@example.org", PASSWORD).await;
    let token = alice.get(&site, "/").await.csrf();
    let mut bob = Browser::default();
    bob.login(&site, "bob@example.org", PASSWORD).await;
    let bobs = bob.get(&site, "/").await.csrf();
    assert_ne!(token, bobs);

    let attempts: Vec<(Option<String>, Option<String>)> = vec![
        (None, None),
        (Some(String::new()), None),
        (Some("_csrf=".into()), None),
        (Some("_csrf=wrong".into()), None),
        // Another user's token.
        (Some(format!("_csrf={bobs}")), None),
        (None, Some(bobs.clone())),
        // The session cookie itself is not the token.
        (
            Some(format!("_csrf={}", alice.cookies["no50kyear_session"])),
            None,
        ),
        // A wrong header is not rescued by a right field.
        (Some(format!("_csrf={token}")), Some("wrong".into())),
    ];
    for (form, header) in attempts {
        for method in [Method::POST, Method::PUT, Method::PATCH, Method::DELETE] {
            let mut browser = alice.clone();
            if let Some(header) = &header {
                browser = browser.with("x-csrf-token", header);
            }
            let answer = browser
                .send(&site, method.clone(), "/logout", form.as_deref())
                .await;
            assert_eq!(
                answer.status,
                StatusCode::FORBIDDEN,
                "{method} {form:?} {header:?}"
            );
            assert!(
                answer.body.contains("This page is out of date."),
                "{}",
                answer.body
            );
        }
    }
    assert_eq!(sessions(&site).await, 2, "nobody was logged out");

    // The token in the header (htmx) and in the form both work.
    let mut browser = alice.clone().with("x-csrf-token", &token);
    let answer = browser.send(&site, Method::POST, "/logout", None).await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER);
    assert_eq!(sessions(&site).await, 1);
}

#[tokio::test]
async fn the_check_comes_before_the_route() {
    let site = site().await;
    let mut browser = Browser::default();
    // No route answers POST here; the request is refused all the same, not "405".
    for path in ["/healthz", "/", "/nothing/here"] {
        let answer = browser.post(&site, path, "a=1").await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{path}");
    }
    // Safe methods need no token.
    assert_eq!(browser.get(&site, "/healthz").await.status, StatusCode::OK);
}

#[tokio::test]
async fn the_login_form_needs_the_token_of_its_visitor() {
    let site = site().await;
    let credentials = format!("email=alice@example.org&password={PASSWORD}");

    // No cookie at all (a form on another site would be in this position, too).
    let mut browser = Browser::default();
    let answer = browser.post(&site, "/login", &credentials).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);

    // Another visitor's token.
    let other = Browser::default().get(&site, "/login").await.csrf();
    let mut browser = Browser::default();
    browser.get(&site, "/login").await;
    let answer = browser
        .post(&site, "/login", &format!("_csrf={other}&{credentials}"))
        .await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert_eq!(sessions(&site).await, 0);
}

#[tokio::test]
async fn an_htmx_request_gets_fragments_and_redirect_headers() {
    let site = site().await;
    let mut browser = Browser::default().with("hx-request", "true");
    let answer = browser.get(&site, "/").await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.header("hx-redirect"), "/login");
    assert!(answer.body.is_empty());

    let answer = browser.post(&site, "/logout", "").await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert_eq!(answer.header("hx-retarget"), "#nx-messages");
    assert_eq!(answer.header("hx-reswap"), "beforeend");
    assert!(
        answer.body.starts_with("<p class=\"nx-message-error\""),
        "{}",
        answer.body
    );
    assert!(!answer.body.contains("<html"));
}

// ---------------------------------------------------------------- extractor

#[tokio::test]
async fn a_page_that_needs_a_session_sends_visitors_to_the_login() {
    let site = site().await;
    let mut browser = Browser::default();
    let answer = browser.get(&site, "/?tab=a%20b").await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER);
    assert_eq!(answer.header(LOCATION), "/login?next=/%3Ftab%3Da%2520b");
    assert_eq!(answer.header(CACHE_CONTROL), "no-store");

    for cookie in ["made-up", "tok-idle"] {
        let mut browser = Browser::default();
        browser
            .cookies
            .insert("no50kyear_session".into(), cookie.into());
        assert_eq!(
            browser.get(&site, "/").await.status,
            StatusCode::SEE_OTHER,
            "{cookie}"
        );
    }
}

#[tokio::test]
async fn the_transaction_of_a_request_sees_what_its_user_may_see() {
    let site = site().await;
    // Alice: workspaces 1 and 2. Bob: 1. Carol: 3, in another organization.
    for (who, sees, not) in [
        ("alice", vec!["Inventory", "Sandbox"], vec!["Other"]),
        ("bob", vec!["Inventory"], vec!["Sandbox", "Other"]),
        ("carol", vec!["Other"], vec!["Inventory", "Sandbox"]),
    ] {
        let mut browser = Browser::default();
        let answer = browser
            .login(&site, &format!("{who}@example.org"), PASSWORD)
            .await;
        assert_eq!(answer.status, StatusCode::SEE_OTHER, "{who}");
        let home = browser.get(&site, "/").await;
        for name in sees {
            assert!(
                home.body
                    .contains(&format!("<span class=\"nx-card-name\">{name}</span>")),
                "{who} sees {name}"
            );
        }
        for name in not {
            assert!(!home.body.contains(name), "{who} must not see {name}");
        }
    }
}

#[tokio::test]
async fn a_disabled_account_is_out_with_its_next_request() {
    let site = site().await;
    let mut browser = Browser::default();
    browser.login(&site, "bob@example.org", PASSWORD).await;
    assert_eq!(browser.get(&site, "/").await.status, StatusCode::OK);
    site.t
        .owner_sql("UPDATE meta.usr SET state = 'disabled' WHERE email = 'bob@example.org'")
        .await;
    assert_eq!(browser.get(&site, "/").await.status, StatusCode::SEE_OTHER);
}

// ---------------------------------------------------------------- language, cookies, limits

#[tokio::test]
async fn the_language_comes_from_the_profile_then_from_the_browser() {
    let site = site().await;
    let mut browser = Browser::default().with("accept-language", "de-DE,de;q=0.9,en;q=0.8");
    let page = browser.get(&site, "/login").await;
    assert!(page.body.contains("<html lang=\"de\">"));
    assert!(page.body.contains("Anmelden"));
    let answer = browser
        .login(&site, "alice@example.org", "wrong password")
        .await;
    assert!(
        answer
            .body
            .contains("E-Mail-Adresse oder Passwort stimmt nicht.")
    );

    // A browser that asks for neither language gets the instance default.
    let mut other = Browser::default().with("accept-language", "fr-FR, it;q=0.8");
    let page = other.get(&site, "/login").await;
    assert!(page.body.contains("<html lang=\"en\">") && page.body.contains("Sign in"));

    // Alice's profile says English (the default of the sample data), Bob's German.
    site.t
        .owner_sql("UPDATE meta.usr SET locale = 'de' WHERE email = 'bob@example.org'")
        .await;
    browser.login(&site, "alice@example.org", PASSWORD).await;
    assert!(
        browser
            .get(&site, "/")
            .await
            .body
            .contains("Your workspaces")
    );
    let mut bob = Browser::default().with("accept-language", "en");
    bob.login(&site, "bob@example.org", PASSWORD).await;
    assert!(
        bob.get(&site, "/")
            .await
            .body
            .contains("Ihre Arbeitsbereiche")
    );
}

#[tokio::test]
async fn cookies_are_secure_behind_https_or_when_configured() {
    let site = site().await;
    let mut browser = Browser::default().with("x-forwarded-proto", "https");
    let page = browser.get(&site, "/login").await;
    assert!(page.cookies_set()[0].ends_with("; Secure"));
    let answer = browser.login(&site, "alice@example.org", PASSWORD).await;
    assert!(answer.cookies_set().iter().all(|c| c.ends_with("; Secure")));

    let always = site_with(Settings::default(), SecureCookies::Always).await;
    let page = Browser::default().get(&always, "/login").await;
    assert!(page.cookies_set()[0].ends_with("; Secure"));

    let never = site_with(Settings::default(), SecureCookies::Never).await;
    let page = Browser::default()
        .with("x-forwarded-proto", "https")
        .get(&never, "/login")
        .await;
    assert!(!page.cookies_set()[0].contains("Secure"));
}

#[tokio::test]
async fn too_many_attempts_answer_429_with_retry_after() {
    let limits = Settings {
        account_burst: 2,
        account_refill: Duration::from_secs(120),
        client_burst: 1000,
        ..Settings::default()
    };
    let site = site_with(limits, SecureCookies::Auto).await;
    let mut browser = Browser::default();
    for _ in 0..2 {
        let answer = browser
            .login(&site, "alice@example.org", "wrong password")
            .await;
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    }
    let answer = browser.login(&site, "alice@example.org", PASSWORD).await;
    assert_eq!(answer.status, StatusCode::TOO_MANY_REQUESTS);
    let wait: u64 = answer.header(RETRY_AFTER).parse().unwrap();
    assert!((100..=121).contains(&wait), "{wait}");
    assert!(
        answer
            .body
            .contains(&format!("Please try again in {wait} seconds."))
    );
    assert_eq!(sessions(&site).await, 0);
}
