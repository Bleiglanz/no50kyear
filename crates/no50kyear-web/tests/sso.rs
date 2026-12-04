// SPDX-License-Identifier: MIT OR Apache-2.0

//! Single sign-on (plan 8.4) through the router, against PostgreSQL and a
//! provider this test plays: its discovery document, its keys and its token
//! endpoint on a port of this machine. The browser's visit to the provider
//! is left out: the test reads where it would be sent and comes back with a
//! code the provider knows.

mod common;

use axum::http::StatusCode;
use axum::http::header::LOCATION;
use common::*;
use no50kyear_auth::{Auth, Provider, Settings};
use no50kyear_catalog::testing::scalar_text;
use no50kyear_core::config::{Oidc, PasswordLogin};
use openidconnect::core::{
    CoreGenderClaim, CoreJsonWebKeySet, CoreJweContentEncryptionAlgorithm, CoreJwsSigningAlgorithm,
    CoreRsaPrivateSigningKey,
};
use openidconnect::{
    AdditionalClaims, Audience, EndUserEmail, IdToken, IdTokenClaims, IssuerUrl, JsonWebKeyId,
    Nonce, PkceCodeChallenge, PkceCodeVerifier, PrivateSigningKey, StandardClaims,
    SubjectIdentifier,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// A key made for this test; it protects nothing.
const KEY: &str = "-----BEGIN RSA PRIVATE KEY-----
MIIEowIBAAKCAQEAy77CgpLrohQg5htALqrKD47uElhIwiQUcWf2gaSna8Hb7EVr
9u/wBJaOxx3jDqRK/GWbqxC41QIk8RqH948tdcfXCNdl52Z35sMM6P2k6B+D8FB2
DcHsyrmojj+OnUFoGafe4g/5e4V6iM2VG7MGbGRZOv+UfTJkx24rF19tUqNdOGBA
NP7B7az1wMnaVI/jlxAAH3QUUFnFbykMifDiSxdUwleT8bIa+nYXBn0bDe27XE9g
kzrn5ClMONUfucezFZFyHRoE/5jUjBC0kZMXD+B3PdZq5RZDOi3N0CGcvqg62APl
GwrjN8m4CgxO+wp/SQVfBIR3eUQVBI3CUmnNnQIDAQABAoIBABvNcR9+Svc4BfFA
gLadiasr1uLb9zm+0KdVB3dTb6EtuAP6ySvOPBN0NBGJy4Ug+DaO6voh8wbmHwJj
m3A1sn9jAL3tHrO/8NalgSp+CjW+rzNo12MzNkvHn++hTqW42iq+FJUGlwW7BiiK
3TEFcffyjZaWb73R1Zy9NNYgqHthHxKGxYf3SF38BBspiTsAZLI1zzAS/6hbjNjt
UeuHdKaUJEli3u4nAf0v3pPhZLFIHMR/pVP+kGTqPfsjD+dI0Iv4zOKcf/Z/YgpK
h8vjAXNU6bXZ3FsTY6AQWQj2aborto5C3c3Nl9baAfBd1MPcKPTTtlli6+FgjEwx
xVMw80ECgYEA8qxVGV6Wt8O/e95LIWkdcsC4Qju2v926ev4gyF3zwiubM1ZDvxMc
FU9q0HUmIE6CJXfthG8GHudM/ptX3lTDRu2pAATeuPMnEEX8x7q8zHR+mHTfChfl
qJOcjOSW1QIuaEXYNSnTkbLEfClEoTNu1Dq5iQQhKVRq7j4V2rnkGc0CgYEA1u8m
fNY2G1w2TCK9zV8pvXN7zH34P9O2/K4sDYeUlEGy1pRSHLDYB2/27fMY9bC2U28t
ON7ZXzsEd9PKg+HcuTGhfI9VEoohUB6sJ4KRjSbzdaZBbVAS9NZfhyFRKl0juWGN
U+uCGV8ufVWbtLdLJjRDcY0MC93mwgx006xhcxECgYBVseOPRObGV/q7nEE9uCft
CP9IbFvZn0wl+K3M89iLfeidlV3xEKd/Iv9eQ7BGAlNVNeeLN8WajiWTV3oNCjO3
TV+7oPyhpUPrLDvasCfRr2WxIrxMjSnNgOrsmiBlchK/QcLa6z1KGy3lhpE0t7vw
eBhiuTGYrbXhEc2X4sMZFQKBgQCb/KZ3FVPhWXQCn3gWc4kseIKRb57aW8HC8nkA
PLSlQGUVfEF3lxTBmQ2htbsYnG5GcTplur4RchiVCn1AZ4w0T4O+jZuVP/BbYFda
uVT/FxS7/rQfLG0Figt8W763Oy9xHA5gqFwcI8rupVHCvv/oMyf7Yf0rI5mUnUuw
T7vNsQKBgDKRiIpy1NNySHxrhVrnzqmE/4M2wAMeLAlLhUUb7DolT4yE9wWT7neX
aWFGNucEntscJvonjrxvldhgibVHb7ZLNkkpSa7KBit3EyXbK2J3eb+B95P/oc0+
C4NJQtmpvtVuSvcST3pO7Q7frDxnlVBEuKvJp9Hg//+HjfO/aR60
-----END RSA PRIVATE KEY-----";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Groups {
    groups: Vec<String>,
}

impl AdditionalClaims for Groups {}

/// Who the provider says logs in.
#[derive(Clone)]
struct Person {
    subject: &'static str,
    email: &'static str,
    verified: bool,
    groups: Vec<&'static str>,
}

/// A code the provider handed out: for whom, with which nonce and challenge.
struct Given {
    person: Person,
    nonce: String,
    challenge: String,
}

#[derive(Clone, Default)]
struct Idp {
    issuer: String,
    codes: Arc<Mutex<HashMap<String, Given>>>,
}

async fn provider() -> Idp {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let issuer = format!("http://{}", listener.local_addr().unwrap());
    let idp = Idp {
        issuer: issuer.clone(),
        ..Idp::default()
    };
    let key =
        || CoreRsaPrivateSigningKey::from_pem(KEY, Some(JsonWebKeyId::new("k1".into()))).unwrap();
    let discovery = serde_json::json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/authorize"),
        "token_endpoint": format!("{issuer}/token"),
        "jwks_uri": format!("{issuer}/keys"),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["RS256"],
    });
    let keys =
        serde_json::to_value(CoreJsonWebKeySet::new(vec![key().as_verification_key()])).unwrap();
    let state = idp.clone();
    let app = axum::Router::new()
        .route(
            "/.well-known/openid-configuration",
            axum::routing::get(move || async move { axum::Json(discovery) }),
        )
        .route(
            "/keys",
            axum::routing::get(move || async move { axum::Json(keys) }),
        )
        .route(
            "/token",
            axum::routing::post(
                move |axum::Form(form): axum::Form<HashMap<String, String>>| async move {
                    let Some(given) = state.codes.lock().unwrap().remove(&form["code"]) else {
                        return (
                            StatusCode::BAD_REQUEST,
                            axum::Json(serde_json::json!({"error": "invalid_grant"})),
                        );
                    };
                    // The verifier fits the challenge sent at the start.
                    let verifier = PkceCodeVerifier::new(form["code_verifier"].clone());
                    if PkceCodeChallenge::from_code_verifier_sha256(&verifier).as_str()
                        != given.challenge
                        || form["client_id"] != "no50kyear"
                    {
                        return (
                            StatusCode::BAD_REQUEST,
                            axum::Json(serde_json::json!({"error": "invalid_grant"})),
                        );
                    }
                    let now = chrono::Utc::now();
                    let person = given.person;
                    let claims = IdTokenClaims::new(
                        IssuerUrl::new(state.issuer.clone()).unwrap(),
                        vec![Audience::new("no50kyear".into())],
                        now + chrono::Duration::minutes(5),
                        now,
                        StandardClaims::new(SubjectIdentifier::new(person.subject.into()))
                            .set_email(Some(EndUserEmail::new(person.email.into())))
                            .set_email_verified(Some(person.verified)),
                        Groups {
                            groups: person.groups.iter().map(|g| g.to_string()).collect(),
                        },
                    )
                    .set_nonce(Some(Nonce::new(given.nonce)));
                    let token = IdToken::<
                        Groups,
                        CoreGenderClaim,
                        CoreJweContentEncryptionAlgorithm,
                        CoreJwsSigningAlgorithm,
                    >::new(
                        claims,
                        &key(),
                        CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
                        None,
                        None,
                    )
                    .unwrap();
                    (
                        StatusCode::OK,
                        axum::Json(serde_json::json!({
                            "access_token": "at",
                            "token_type": "Bearer",
                            "expires_in": 300,
                            "id_token": token.to_string(),
                        })),
                    )
                },
            ),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    idp
}

async fn site_with_sso(idp: &Idp) -> Site {
    let config = Oidc {
        issuer: idp.issuer.clone(),
        client_id: "no50kyear".into(),
        client_secret: None,
        name: "Staff login".into(),
        scopes: vec!["groups".into()],
        groups_claim: Some("groups".into()),
        create_accounts: true,
        require_verified_email: true,
        password_login: PasswordLogin::Admins,
    };
    let site = site_changed(|state| {
        let provider = Provider::new(config, "https://data.example.org", "en").unwrap();
        state.auth = Arc::new(
            Auth::new(
                state.db.clone(),
                Settings {
                    account_burst: 1000,
                    client_burst: 1000,
                    ..Settings::default()
                },
            )
            .with_oidc(provider),
        );
    })
    .await;
    with_administrators(&site).await;
    site
}

/// A parameter of an address.
fn param(address: &str, name: &str) -> String {
    let query = address.split_once('?').map_or("", |(_, q)| q);
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(n, _)| *n == name)
        .map(|(_, v)| {
            // The values the library writes: letters, digits and a few signs.
            v.replace("%3A", ":")
                .replace("%2F", "/")
                .replace("%20", " ")
        })
        .unwrap_or_default()
}

/// Starts a login in `browser`; the provider hands out a code for `person`.
/// Gives the address the provider sends the browser back to.
async fn through_provider(
    site: &Site,
    idp: &Idp,
    browser: &mut Browser,
    person: &Person,
    next: &str,
) -> String {
    let page = browser.get(site, "/login").await;
    assert!(
        page.body.contains("Sign in with Staff login"),
        "{}",
        page.body
    );
    let csrf = page.csrf();
    let started = browser
        .post(site, "/login/sso", &format!("_csrf={csrf}&next={next}"))
        .await;
    assert_eq!(started.status, StatusCode::SEE_OTHER, "{}", started.body);
    let to = started.header(LOCATION).to_string();
    assert!(
        to.starts_with(&format!("{}/authorize?", idp.issuer)),
        "{to}"
    );
    assert_eq!(
        param(&to, "redirect_uri"),
        "https://data.example.org/login/sso/back"
    );
    assert_eq!(param(&to, "code_challenge_method"), "S256");
    assert!(param(&to, "scope").contains("groups"), "{to}");
    let code = format!("code-{}", param(&to, "state"));
    idp.codes.lock().unwrap().insert(
        code.clone(),
        Given {
            person: person.clone(),
            nonce: param(&to, "nonce"),
            challenge: param(&to, "code_challenge"),
        },
    );
    format!("/login/sso/back?state={}&code={code}", param(&to, "state"))
}

/// A whole login: the session, then where it led.
async fn sign_in(site: &Site, idp: &Idp, person: &Person) -> (Browser, Answer) {
    let mut browser = Browser::default();
    let back = through_provider(site, idp, &mut browser, person, "/account").await;
    let answer = browser.get(site, &back).await;
    (browser, answer)
}

fn person(subject: &'static str, email: &'static str, groups: Vec<&'static str>) -> Person {
    Person {
        subject,
        email,
        verified: true,
        groups,
    }
}

#[tokio::test]
async fn people_sign_in_through_the_provider_and_accounts_are_linked_by_a_verified_address() {
    let idp = provider().await;
    let site = site_with_sso(&idp).await;

    // Alice has an account: the provider's address links it, and the
    // session is hers; the login goes where it was asked to.
    let alice = person("s-alice", "Alice@Example.org", vec![]);
    let (mut browser, answer) = sign_in(&site, &idp, &alice).await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER, "{}", answer.body);
    assert_eq!(answer.header(LOCATION), "/account");
    assert!(!browser.cookies.contains_key("no50kyear_sso"));
    let page = browser.get(&site, "/account").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("alice@example.org"), "{}", page.body);
    assert_eq!(
        scalar_text(&site.t, "SELECT u.email FROM meta.usr_identity i JOIN meta.usr u ON u.id = i.user_id WHERE i.subject = 's-alice'").await,
        "alice@example.org"
    );
    // From now on the subject counts, whatever address the provider gives.
    let renamed = person("s-alice", "alice.new@example.org", vec![]);
    let (mut again, answer) = sign_in(&site, &idp, &renamed).await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER, "{}", answer.body);
    assert!(
        again
            .get(&site, "/account")
            .await
            .body
            .contains("alice@example.org")
    );

    // Another subject with Alice's address does not open her account.
    let other = person("s-other", "alice@example.org", vec![]);
    let (_, answer) = sign_in(&site, &idp, &other).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert!(
        answer.body.contains("linked to another sign-in"),
        "{}",
        answer.body
    );

    // An address the provider does not call verified matches nobody.
    let unverified = Person {
        verified: false,
        ..person("s-bob", "bob@example.org", vec![])
    };
    let (_, answer) = sign_in(&site, &idp, &unverified).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert!(answer.body.contains("verified"), "{}", answer.body);

    // A disabled account stays closed.
    let dave = person("s-dave", "dave@example.org", vec![]);
    let (_, answer) = sign_in(&site, &idp, &dave).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert!(answer.body.contains("no active account"), "{}", answer.body);

    // Someone without an account gets one (oidc.create_accounts), without a password.
    let erin = person("s-erin", "erin@example.org", vec![]);
    let (_, answer) = sign_in(&site, &idp, &erin).await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER, "{}", answer.body);
    assert_eq!(
        scalar_text(&site.t, "SELECT display_name || ' ' || (password_hash IS NULL) FROM meta.usr WHERE email = 'erin@example.org'").await,
        "erin@example.org true"
    );

    // The way back is taken once, only with the cookie and the state of its start.
    let mut browser = Browser::default();
    let back = through_provider(&site, &idp, &mut browser, &erin, "/").await;
    let wrong_state = back.replace("state=", "state=x");
    let answer = browser.get(&site, &wrong_state).await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert!(
        answer.body.contains("Please start again"),
        "{}",
        answer.body
    );
    let answer = browser.get(&site, &back).await;
    assert_eq!(
        answer.status,
        StatusCode::UNAUTHORIZED,
        "used up by the wrong try"
    );
    let mut stranger = Browser::default();
    let mut browser = Browser::default();
    let back = through_provider(&site, &idp, &mut browser, &erin, "/").await;
    assert_eq!(
        stranger.get(&site, &back).await.status,
        StatusCode::UNAUTHORIZED
    );
    // The provider said no.
    let answer = browser
        .get(&site, "/login/sso/back?error=access_denied&state=x")
        .await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert!(
        answer.body.contains("did not sign you in"),
        "{}",
        answer.body
    );
    // A code the provider does not take.
    let mut browser = Browser::default();
    let back = through_provider(&site, &idp, &mut browser, &erin, "/").await;
    idp.codes.lock().unwrap().clear();
    let answer = browser.get(&site, &back).await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);

    // Passwords are for administrators of the instance only (oidc.password_login).
    let mut bob = Browser::default();
    let answer = bob.login(&site, "bob@example.org", PASSWORD).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.body);
    assert!(
        answer
            .body
            .contains("passwords are only for administrators"),
        "{}",
        answer.body
    );
    let mut root = Browser::default();
    let answer = root.login(&site, "root@example.org", PASSWORD).await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER, "{}", answer.body);
}

#[tokio::test]
async fn groups_of_the_provider_give_memberships_as_the_administrators_set_them() {
    let idp = provider().await;
    let site = site_with_sso(&idp).await;
    // Root makes workspace 4 and says what the group "stock" gives there.
    let mut root = Browser::default();
    root.login(&site, "root@example.org", PASSWORD).await;
    let mut admin = root.htmx(&site, None).await;
    let made = admin
        .post(&site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    assert!(
        made.status.is_success() || made.status.is_redirection(),
        "{}",
        made.body
    );
    let page = admin.get(&site, "/w/4/settings/members").await;
    assert!(
        page.body.contains("Groups of single sign-on"),
        "{}",
        page.body
    );
    let role = scalar_text(
        &site.t,
        "SELECT id::text FROM meta.role WHERE name = 'Warehouse'",
    )
    .await;
    let set = admin
        .post(
            &site,
            "/w/4/settings/sso-groups",
            &format!("group=stock&base_role=viewer&role={role}"),
        )
        .await;
    assert!(set.status.is_success(), "{}", set.body);
    admin
        .post(
            &site,
            "/w/4/settings/sso-groups",
            "group=leads&base_role=editor",
        )
        .await;
    let refused = admin
        .post(&site, "/w/4/settings/sso-groups", "group=&base_role=viewer")
        .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );
    // Someone who does not administer the workspace may not.
    let (mut zed, _) = sign_in(&site, &idp, &person("s-zed", "zed@example.org", vec![])).await;
    let mut zed = zed.htmx(&site, None).await;
    let refused = zed
        .post(
            &site,
            "/w/4/settings/sso-groups",
            "group=zed&base_role=admin",
        )
        .await;
    assert_eq!(refused.status, StatusCode::NOT_FOUND, "{}", refused.body);

    let membership = |who: &'static str| {
        let t = &site.t;
        async move {
            scalar_text(
                t,
                &format!(
                    "SELECT coalesce((SELECT m.base_role || ' ' || m.by_group || ' ' ||                        (SELECT count(*) FROM meta.role_assignment a WHERE a.workspace_id = 4 AND a.user_id = m.user_id)                      FROM meta.membership m JOIN meta.usr u ON u.id = m.user_id                      WHERE m.workspace_id = 4 AND u.email = '{who}'), 'none')"
                ),
            )
            .await
        }
    };
    // Erin is in both groups: the stronger base role, the custom role of the other.
    let erin = person(
        "s-erin",
        "erin@example.org",
        vec!["stock", "leads", "other"],
    );
    let (mut browser, answer) = sign_in(&site, &idp, &erin).await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER, "{}", answer.body);
    assert_eq!(membership("erin@example.org").await, "editor true 1");
    assert_eq!(browser.get(&site, "/w/4").await.status, StatusCode::OK);
    let page = admin.get(&site, "/w/4/settings/members").await;
    assert!(page.body.contains(">By group<"), "{}", page.body);
    // Out of "leads": viewer at the next login.
    let fewer = person("s-erin", "erin@example.org", vec!["stock"]);
    sign_in(&site, &idp, &fewer).await;
    assert_eq!(membership("erin@example.org").await, "viewer true 1");
    // Out of both: the membership a group gave ends.
    let none = person("s-erin", "erin@example.org", vec![]);
    sign_in(&site, &idp, &none).await;
    assert_eq!(membership("erin@example.org").await, "none");
    // Changed by hand, it is left alone.
    sign_in(&site, &idp, &fewer).await;
    let erin_id = scalar_text(
        &site.t,
        "SELECT id::text FROM meta.usr WHERE email = 'erin@example.org'",
    )
    .await;
    let changed = admin
        .patch(
            &site,
            &format!("/w/4/settings/members/{erin_id}"),
            "base_role=editor",
        )
        .await;
    assert!(changed.status.is_success(), "{}", changed.body);
    sign_in(&site, &idp, &none).await;
    assert_eq!(membership("erin@example.org").await, "editor false 0");

    // The group goes; the others are listed no more.
    let id = scalar_text(
        &site.t,
        "SELECT id::text FROM meta.sso_group WHERE group_name = 'leads'",
    )
    .await;
    let gone = admin
        .delete(&site, &format!("/w/4/settings/sso-groups/{id}"))
        .await;
    assert!(gone.status.is_success(), "{}", gone.body);
    assert_eq!(
        admin
            .delete(&site, &format!("/w/4/settings/sso-groups/{id}"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        scalar_text(&site.t, "SELECT count(*)::text FROM meta.sso_group").await,
        "1"
    );
}
