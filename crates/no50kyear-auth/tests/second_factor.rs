// SPDX-License-Identifier: MIT OR Apache-2.0

//! The second step of signing in and a person's own sessions (plan 5.8),
//! against PostgreSQL.

use no50kyear_auth::second_factor::{code_at, code_now};
use no50kyear_auth::{Auth, Device, NewUser, SecondFactor, Settings, SignIn, create_user};
use no50kyear_catalog::db::begin_session;
use no50kyear_catalog::testing::TestDb;
use no50kyear_core::error::ErrorKind;
use std::time::{SystemTime, UNIX_EPOCH};

const PASSWORD: &str = "correct horse battery";

thread_local! {
    /// The session token of the last `turned_on`.
    static LAST_TOKEN: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

async fn with_anna() -> (TestDb, Auth) {
    let t = TestDb::migrated().await;
    for (email, name) in [("anna@example.org", "Anna"), ("ben@example.org", "Ben")] {
        create_user(
            t.db.auth(),
            NewUser {
                email: email.into(),
                display_name: name.into(),
                password: PASSWORD.into(),
                locale: "en".into(),
                time_zone: "UTC".into(),
                instance_admin: false,
            },
        )
        .await
        .unwrap();
    }
    let auth = Auth::new(
        t.db.clone(),
        Settings {
            account_burst: 1000,
            client_burst: 1000,
            ..Settings::default()
        },
    );
    (t, auth)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn firefox() -> Device {
    Device {
        address: Some("198.51.100.7".parse().unwrap()),
        user_agent: Some(
            "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0".into(),
        ),
    }
}

async fn session_of(auth: &Auth, email: &str) -> no50kyear_auth::Principal {
    session_and_token(auth, email).await.0
}

async fn session_and_token(auth: &Auth, email: &str) -> (no50kyear_auth::Principal, String) {
    let login = auth.login(email, PASSWORD, None, None).await.unwrap();
    (
        auth.authenticate(&login.token).await.unwrap().unwrap(),
        login.token,
    )
}

/// Turns the second step on for Anna; gives her session, the secret and the recovery codes.
async fn turned_on(auth: &Auth) -> (no50kyear_auth::Principal, String, Vec<String>) {
    let (anna, token) = session_and_token(auth, "anna@example.org").await;
    // Her session is kept apart for the tests that look at it.
    LAST_TOKEN.with(|t| *t.borrow_mut() = token);
    let enrolment = auth.start_second_factor(&anna).await.unwrap();
    assert!(!enrolment.qr_png_base64.is_empty());
    let codes = auth
        .confirm_second_factor(&anna, &code_now(&enrolment.secret).unwrap())
        .await
        .unwrap();
    (anna, enrolment.secret, codes)
}

fn code(result: Result<impl Sized, no50kyear_core::error::Error>) -> String {
    match result {
        Ok(_) => "ok".into(),
        Err(e) => e.fields.first().map_or(e.code, |f| f.code).to_string(),
    }
}

#[tokio::test]
async fn with_a_second_step_the_password_alone_opens_no_session() {
    let (t, auth) = with_anna().await;
    let (anna, anna_token) = session_and_token(&auth, "anna@example.org").await;
    assert!(matches!(
        auth.second_factor(&anna).await.unwrap(),
        SecondFactor::Off
    ));

    // Set up: not in use until confirmed; a wrong code does not confirm it.
    let enrolment = auth.start_second_factor(&anna).await.unwrap();
    assert!(matches!(
        auth.second_factor(&anna).await.unwrap(),
        SecondFactor::Enrolling(_)
    ));
    assert!(matches!(
        auth.sign_in("anna@example.org", PASSWORD, None, &firefox(), None)
            .await
            .unwrap(),
        SignIn::Session(_)
    ));
    assert_eq!(
        code(auth.confirm_second_factor(&anna, "000000").await),
        "auth.code_wrong"
    );
    // Another browser of Anna's is signed out when it goes on.
    let elsewhere = auth
        .login("anna@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    let codes = auth
        .confirm_second_factor(&anna, &code_now(&enrolment.secret).unwrap())
        .await
        .unwrap();
    assert_eq!(codes.len(), 10);
    assert!(auth.authenticate(&elsewhere.token).await.unwrap().is_none());
    // The browser that turned it on stays signed in.
    assert!(auth.authenticate(&anna_token).await.unwrap().is_some());
    assert!(matches!(
        auth.second_factor(&anna).await.unwrap(),
        SecondFactor::On {
            recovery_codes_left: 10
        }
    ));
    // Only the hashes are kept.
    let stored: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM meta.recovery_code WHERE octet_length(code_hash) = 32",
    )
    .fetch_one(t.db.owner())
    .await
    .unwrap();
    assert_eq!(stored, 10);
    // A second set-up is refused while it is on.
    assert_eq!(
        code(auth.start_second_factor(&anna).await),
        "auth.second_factor_on"
    );

    // Now the password gives a challenge, not a session; `login` refuses.
    assert_eq!(
        code(auth.login("anna@example.org", PASSWORD, None, None).await),
        "auth.second_factor_required"
    );
    let SignIn::Code { challenge } = auth
        .sign_in("anna@example.org", PASSWORD, None, &firefox(), None)
        .await
        .unwrap()
    else {
        panic!("a session without the code");
    };
    // The challenge is no session.
    assert!(auth.authenticate(&challenge).await.unwrap().is_none());
    // The code that confirmed was used: its step is not taken again.
    let used = code_now(&enrolment.secret).unwrap();
    assert_eq!(
        code(
            auth.complete_sign_in(&challenge, &used, None, &firefox(), None)
                .await
        ),
        "auth.code_wrong"
    );
    // The code of the next step is.
    let next = code_at(&enrolment.secret, now() + 30).unwrap();
    let login = auth
        .complete_sign_in(&challenge, &next, None, &firefox(), None)
        .await
        .unwrap();
    assert!(auth.authenticate(&login.token).await.unwrap().is_some());
    // The challenge is gone with it.
    assert_eq!(
        code(
            auth.complete_sign_in(&challenge, &next, None, &firefox(), None)
                .await
        ),
        "auth.challenge_gone"
    );

    // A recovery code, typed loosely, works once.
    let SignIn::Code { challenge } = auth
        .sign_in("anna@example.org", PASSWORD, None, &firefox(), None)
        .await
        .unwrap()
    else {
        panic!()
    };
    let loose = codes[3].to_uppercase().replace('-', " ");
    auth.complete_sign_in(&challenge, &loose, None, &firefox(), None)
        .await
        .unwrap();
    let SignIn::Code { challenge } = auth
        .sign_in("anna@example.org", PASSWORD, None, &firefox(), None)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        code(
            auth.complete_sign_in(&challenge, &codes[3], None, &firefox(), None)
                .await
        ),
        "auth.code_wrong"
    );
    // Ben's codes are not Anna's: a code of another account is just wrong.
    assert_eq!(
        code(
            auth.complete_sign_in(&challenge, "abcde-fghjk", None, &firefox(), None)
                .await
        ),
        "auth.code_wrong"
    );
    let anna = auth.authenticate(&login.token).await.unwrap().unwrap();
    assert!(matches!(
        auth.second_factor(&anna).await.unwrap(),
        SecondFactor::On {
            recovery_codes_left: 9
        }
    ));
}

#[tokio::test]
async fn a_challenge_takes_five_attempts_and_then_the_password_is_asked_again() {
    let (_t, auth) = with_anna().await;
    let (_, secret, _) = turned_on(&auth).await;
    let SignIn::Code { challenge } = auth
        .sign_in("anna@example.org", PASSWORD, None, &firefox(), None)
        .await
        .unwrap()
    else {
        panic!()
    };
    for _ in 0..4 {
        assert_eq!(
            code(
                auth.complete_sign_in(&challenge, "123456", None, &firefox(), None)
                    .await
            ),
            "auth.code_wrong"
        );
    }
    // The fifth wrong one uses it up; the right code after it is too late.
    assert_eq!(
        code(
            auth.complete_sign_in(&challenge, "654321", None, &firefox(), None)
                .await
        ),
        "auth.code_wrong"
    );
    let right = code_at(&secret, now() + 30).unwrap();
    assert_eq!(
        code(
            auth.complete_sign_in(&challenge, &right, None, &firefox(), None)
                .await
        ),
        "auth.challenge_gone"
    );
    assert_eq!(
        code(
            auth.complete_sign_in("made-up", &right, None, &firefox(), None)
                .await
        ),
        "auth.challenge_gone"
    );
}

#[tokio::test]
async fn the_second_step_is_turned_off_with_the_password_or_by_an_administrator() {
    let (t, auth) = with_anna().await;
    let (anna, secret, _) = turned_on(&auth).await;
    // New recovery codes need a current code.
    assert_eq!(
        code(auth.renew_recovery_codes(&anna, "000000").await),
        "auth.code_wrong"
    );
    let renewed = auth
        .renew_recovery_codes(&anna, &code_at(&secret, now() + 30).unwrap())
        .await
        .unwrap();
    assert_eq!(renewed.len(), 10);
    // Off: the password, not just a session.
    assert_eq!(
        code(auth.remove_second_factor(&anna, "wrong").await),
        "auth.current_password_wrong"
    );
    auth.remove_second_factor(&anna, PASSWORD).await.unwrap();
    assert!(matches!(
        auth.second_factor(&anna).await.unwrap(),
        SecondFactor::Off
    ));
    assert_eq!(t.count("SELECT count(*) FROM meta.recovery_code").await, 0);
    auth.login("anna@example.org", PASSWORD, None, None)
        .await
        .unwrap();

    // Phone and codes lost: the administrator's command, which signs her out everywhere.
    turned_on(&auth).await;
    let token = LAST_TOKEN.with(|t| t.borrow().clone());
    assert!(auth.authenticate(&token).await.unwrap().is_some());
    auth.reset_second_factor("ANNA@example.org").await.unwrap();
    assert!(auth.authenticate(&token).await.unwrap().is_none());
    let login = auth
        .login("anna@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    assert!(auth.authenticate(&login.token).await.unwrap().is_some());
    assert_eq!(
        code(auth.reset_second_factor("nobody@example.org").await),
        "auth.no_such_user"
    );
    let audit: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM meta.audit_log WHERE action LIKE 'auth.second_factor%' ORDER BY id",
    )
    .fetch_all(t.db.owner())
    .await
    .unwrap();
    assert_eq!(
        audit,
        [
            "auth.second_factor_on",
            "auth.second_factor_off",
            "auth.second_factor_on",
            "auth.second_factor_reset"
        ]
    );
}

#[tokio::test]
async fn a_person_sees_and_ends_their_own_sessions_and_no_one_elses() {
    let (_t, auth) = with_anna().await;
    let first = auth
        .sign_in("anna@example.org", PASSWORD, None, &firefox(), None)
        .await
        .unwrap();
    let SignIn::Session(first) = first else {
        panic!()
    };
    let second = auth
        .login("anna@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    let anna = auth.authenticate(&second.token).await.unwrap().unwrap();
    let ben = session_of(&auth, "ben@example.org").await;

    let sessions = auth.sessions(&anna).await.unwrap();
    assert_eq!(sessions.len(), 2);
    let this = sessions.iter().find(|s| s.current).unwrap();
    let other = sessions.iter().find(|s| !s.current).unwrap();
    assert_eq!(other.address.as_deref(), Some("198.51.100.7"));
    assert!(other.user_agent.as_deref().unwrap().contains("Firefox"));
    assert_eq!(this.id.len(), 24);
    // The id is no token and leads to no session.
    assert!(auth.authenticate(&other.id).await.unwrap().is_none());
    assert_eq!(auth.sessions(&ben).await.unwrap().len(), 1);

    // Ben cannot end Anna's session; Anna can.
    assert_eq!(
        code(auth.end_session(&ben, &other.id).await),
        "auth.session_not_found"
    );
    assert!(auth.authenticate(&first.token).await.unwrap().is_some());
    auth.end_session(&anna, &other.id).await.unwrap();
    assert!(auth.authenticate(&first.token).await.unwrap().is_none());

    // Everywhere else: this one stays, Ben's too.
    auth.login("anna@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    assert_eq!(auth.end_other_sessions(&anna).await.unwrap(), 1);
    assert_eq!(auth.sessions(&anna).await.unwrap().len(), 1);
    assert!(auth.authenticate(&second.token).await.unwrap().is_some());
    assert_eq!(auth.sessions(&ben).await.unwrap().len(), 1);
}

#[tokio::test]
async fn the_app_role_cannot_reach_second_factors_codes_or_challenges() {
    let (t, auth) = with_anna().await;
    let (anna, _, _) = turned_on(&auth).await;
    let login = auth
        .login("ben@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    let _ = anna;
    for sql in [
        "SELECT secret FROM meta.second_factor",
        "SELECT code_hash FROM meta.recovery_code",
        "SELECT token_hash FROM meta.login_challenge",
        "DELETE FROM meta.second_factor",
        "UPDATE meta.recovery_code SET used_at = NULL",
        "SELECT user_agent FROM meta.session",
    ] {
        let mut tx = begin_session(&t.db.app, &login.token).await.unwrap();
        let err = sqlx::query(sqlx::AssertSqlSafe(sql.to_string()))
            .execute(&mut *tx)
            .await
            .expect_err(sql);
        assert!(
            err.to_string().contains("permission denied"),
            "{sql}: {err}"
        );
    }
    let _ = ErrorKind::NotFound;
}
