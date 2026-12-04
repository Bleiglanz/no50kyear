// SPDX-License-Identifier: MIT OR Apache-2.0

//! Users, login and sessions against PostgreSQL.

use no50kyear_auth::{Auth, NewUser, Settings, create_user, session, set_password, token};
use no50kyear_catalog::db::begin_session;
use no50kyear_catalog::testing::TestDb;
use no50kyear_core::error::ErrorKind;
use std::net::IpAddr;
use std::time::Duration;
use uuid::Uuid;

const PASSWORD: &str = "correct horse battery";

fn anna() -> NewUser {
    NewUser {
        email: "Anna@Example.org".into(),
        display_name: "Anna".into(),
        password: PASSWORD.into(),
        locale: "de".into(),
        time_zone: "Europe/Berlin".into(),
        instance_admin: true,
    }
}

/// Limits far away, so that only the tests about limits meet them.
fn relaxed() -> Settings {
    Settings {
        account_burst: 1000,
        client_burst: 1000,
        ..Settings::default()
    }
}

async fn with_anna() -> (TestDb, Auth, Uuid) {
    let t = TestDb::migrated().await;
    let id = create_user(t.db.auth(), anna()).await.unwrap();
    let auth = Auth::new(t.db.clone(), relaxed());
    (t, auth, id)
}

/// The user the database sees for a token, asked as no50kyear_app.
async fn ctx_user(t: &TestDb, token: &str) -> Option<Uuid> {
    let mut tx = begin_session(&t.db.app, token).await.unwrap();
    sqlx::query_scalar("SELECT meta.ctx_user()")
        .fetch_one(&mut *tx)
        .await
        .unwrap()
}

// ---------------------------------------------------------------- users

#[tokio::test]
async fn a_created_user_is_stored_with_a_hash_and_an_audit_entry() {
    let (t, _, id) = with_anna().await;
    let (email, hash, admin, locale): (String, String, bool, String) = sqlx::query_as(
        "SELECT email, password_hash, is_instance_admin, locale FROM meta.usr WHERE id = $1",
    )
    .bind(id)
    .fetch_one(t.db.owner())
    .await
    .unwrap();
    assert_eq!(
        (email.as_str(), admin, locale.as_str()),
        ("Anna@Example.org", true, "de")
    );
    assert!(hash.starts_with("$argon2id$"));
    assert!(!hash.contains(PASSWORD));
    assert_eq!(
        t.count("SELECT count(*) FROM meta.audit_log WHERE action = 'user.created'")
            .await,
        1
    );
}

#[tokio::test]
async fn an_address_exists_once_whatever_its_case() {
    let (t, _, _) = with_anna().await;
    let again = NewUser {
        email: "anna@example.ORG".into(),
        ..anna()
    };
    let err = create_user(t.db.auth(), again).await.unwrap_err();
    assert_eq!(
        (err.kind, err.code),
        (ErrorKind::Conflict, "auth.email_taken")
    );
}

#[tokio::test]
async fn every_invalid_input_of_a_new_user_is_named() {
    let t = TestDb::migrated().await;
    let bad = NewUser {
        email: "no address".into(),
        display_name: "  ".into(),
        password: "short".into(),
        locale: "fr".into(),
        time_zone: "UTC".into(),
        instance_admin: false,
    };
    let err = create_user(t.db.auth(), bad).await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotValid);
    let codes: Vec<_> = err
        .fields
        .iter()
        .map(|f| (f.field.as_str(), f.code))
        .collect();
    assert_eq!(
        codes,
        vec![
            ("email", "auth.email_not_valid"),
            ("display_name", "auth.name_not_valid"),
            ("locale", "auth.locale_not_valid"),
            ("password", "auth.password_too_short"),
        ]
    );
    let zone = NewUser {
        time_zone: "Mars/Olympus".into(),
        ..anna()
    };
    let err = create_user(t.db.auth(), zone).await.unwrap_err();
    assert_eq!(err.fields[0].code, "auth.time_zone_not_valid");
    assert_eq!(t.count("SELECT count(*) FROM meta.usr").await, 0);
}

// ---------------------------------------------------------------- login

#[tokio::test]
async fn a_login_opens_a_session_the_database_recognises() {
    let (t, auth, id) = with_anna().await;
    // The address is not case-sensitive and may carry blanks.
    let login = auth
        .login(" anna@example.org ", PASSWORD, None, None)
        .await
        .unwrap();
    assert_eq!(login.user_id, id);

    // Only the hash is stored.
    let (hash, kind, idle, absolute): (Vec<u8>, String, f64, f64) = sqlx::query_as(
        "SELECT token_hash, kind, extract(epoch FROM expires_at - now())::float8, \
                extract(epoch FROM absolute_expires_at - now())::float8 FROM meta.session",
    )
    .fetch_one(t.db.owner())
    .await
    .unwrap();
    assert_eq!(hash, token::hash(&login.token));
    assert_ne!(hash, login.token.as_bytes());
    assert_eq!(kind, "browser");
    assert!((idle - 168.0 * 3600.0).abs() < 60.0, "idle {idle}");
    assert!(
        (absolute - 30.0 * 86400.0).abs() < 60.0,
        "absolute {absolute}"
    );

    // The policies' view of the request, as no50kyear_app.
    assert_eq!(ctx_user(&t, &login.token).await, Some(id));
    assert_eq!(ctx_user(&t, "something else").await, None);

    let p = auth.authenticate(&login.token).await.unwrap().unwrap();
    assert_eq!(
        (p.user_id, p.email.as_str(), p.display_name.as_str()),
        (id, "Anna@Example.org", "Anna")
    );
    assert_eq!(
        (p.locale.as_str(), p.time_zone.as_str()),
        ("de", "Europe/Berlin")
    );
    assert!(p.instance_admin);
    assert!(
        !format!("{p:?}").contains(&login.token),
        "the token is never printed"
    );

    // The principal's transaction is that session's.
    let mut tx = p.begin(&t.db).await.unwrap();
    let seen: Option<Uuid> = sqlx::query_scalar("SELECT meta.ctx_user()")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(seen, Some(id));

    assert_eq!(
        t.count("SELECT count(*) FROM meta.usr WHERE last_login_at IS NOT NULL")
            .await,
        1
    );
    assert_eq!(
        t.count("SELECT count(*) FROM meta.audit_log WHERE action = 'auth.login'")
            .await,
        1
    );
}

#[tokio::test]
async fn wrong_password_unknown_address_and_disabled_account_look_the_same() {
    let (t, auth, id) = with_anna().await;
    let mut errors = Vec::new();
    errors.push(
        auth.login("anna@example.org", "wrong password", None, None)
            .await,
    );
    errors.push(auth.login("nobody@example.org", PASSWORD, None, None).await);
    errors.push(auth.login("anna@example.org", "", None, None).await);
    errors.push(auth.login("", "", None, None).await);
    errors.push(
        auth.login("anna@example.org", &"x".repeat(5000), None, None)
            .await,
    );
    t.owner_sql("UPDATE meta.usr SET state = 'disabled'").await;
    errors.push(auth.login("anna@example.org", PASSWORD, None, None).await);
    for result in errors {
        let err = result.err().expect("refused");
        assert_eq!(
            (err.kind, err.code),
            (ErrorKind::Unauthenticated, "auth.invalid_credentials")
        );
        assert!(err.params.is_empty());
    }
    assert_eq!(t.count("SELECT count(*) FROM meta.session").await, 0);

    // A service principal has no password and cannot log in even if someone gives it one.
    t.owner_sql(&format!(
        "UPDATE meta.usr SET state = 'active', kind = 'system', email = NULL WHERE id = '{id}'"
    ))
    .await;
    assert!(
        auth.login("anna@example.org", PASSWORD, None, None)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn every_login_gets_a_new_token_and_ends_the_session_before() {
    let (t, auth, _) = with_anna().await;
    let first = auth
        .login("anna@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    let other_device = auth
        .login("anna@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    // Logging in again from the browser that holds `first`.
    let second = auth
        .login("anna@example.org", PASSWORD, None, Some(&first.token))
        .await
        .unwrap();
    assert_ne!(first.token, second.token);
    assert!(auth.authenticate(&first.token).await.unwrap().is_none());
    assert!(auth.authenticate(&second.token).await.unwrap().is_some());
    assert!(
        auth.authenticate(&other_device.token)
            .await
            .unwrap()
            .is_some(),
        "sessions of other browsers stay"
    );
    assert_eq!(ctx_user(&t, &first.token).await, None);

    // A failed login does not end the session the browser has.
    let _ = auth
        .login(
            "anna@example.org",
            "wrong password",
            None,
            Some(&second.token),
        )
        .await;
    assert!(auth.authenticate(&second.token).await.unwrap().is_some());
}

#[tokio::test]
async fn a_session_ends_when_idle_too_long_and_at_its_absolute_end() {
    let (t, auth, _) = with_anna().await;
    let idle = auth
        .login("anna@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    let old = auth
        .login("anna@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    let hash = |token: &str| -> String {
        token::hash(token)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    t.owner_sql(&format!(
        "UPDATE meta.session SET expires_at = now() - interval '1 second' WHERE token_hash = '\\x{}'; \
         UPDATE meta.session SET absolute_expires_at = now() - interval '1 second' WHERE token_hash = '\\x{}'",
        hash(&idle.token),
        hash(&old.token)
    ))
    .await;
    for token in [&idle.token, &old.token] {
        assert!(auth.authenticate(token).await.unwrap().is_none());
        assert_eq!(ctx_user(&t, token).await, None);
    }
    // An expired session is not brought back by asking for it.
    assert_eq!(
        t.count("SELECT count(*) FROM meta.session WHERE expires_at > now() AND absolute_expires_at > now()")
            .await,
        0
    );
}

#[tokio::test]
async fn use_moves_the_idle_timeout_but_never_past_the_absolute_one() {
    let t = TestDb::migrated().await;
    create_user(t.db.auth(), anna()).await.unwrap();
    let auth = Auth::new(
        t.db.clone(),
        Settings {
            idle: Duration::from_secs(3600),
            absolute: Duration::from_secs(7200),
            ..relaxed()
        },
    );
    let login = auth
        .login("anna@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    let left = || async {
        sqlx::query_as::<_, (f64, f64)>(
            "SELECT extract(epoch FROM expires_at - now())::float8, \
                    extract(epoch FROM absolute_expires_at - now())::float8 FROM meta.session",
        )
        .fetch_one(t.db.owner())
        .await
        .unwrap()
    };

    // Seen a moment ago: nothing is written.
    t.owner_sql("UPDATE meta.session SET expires_at = now() + interval '10 minutes'")
        .await;
    auth.authenticate(&login.token).await.unwrap().unwrap();
    assert!((left().await.0 - 600.0).abs() < 30.0);

    // Seen two minutes ago: a full idle period from now.
    t.owner_sql("UPDATE meta.session SET last_seen_at = now() - interval '2 minutes'")
        .await;
    auth.authenticate(&login.token).await.unwrap().unwrap();
    assert!((left().await.0 - 3600.0).abs() < 30.0);

    // Twenty minutes before the absolute end, the idle timeout stops there.
    t.owner_sql(
        "UPDATE meta.session SET last_seen_at = now() - interval '2 minutes', \
         absolute_expires_at = now() + interval '20 minutes'",
    )
    .await;
    auth.authenticate(&login.token).await.unwrap().unwrap();
    let (idle, absolute) = left().await;
    assert!((idle - 1200.0).abs() < 30.0 && (absolute - 1200.0).abs() < 30.0);
}

#[tokio::test]
async fn logout_ends_that_session_only() {
    let (t, auth, _) = with_anna().await;
    let a = auth
        .login("anna@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    let b = auth
        .login("anna@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    auth.logout(&a.token).await.unwrap();
    auth.logout(&a.token).await.unwrap();
    auth.logout("never existed").await.unwrap();
    assert!(auth.authenticate(&a.token).await.unwrap().is_none());
    assert_eq!(ctx_user(&t, &a.token).await, None);
    assert!(auth.authenticate(&b.token).await.unwrap().is_some());
    assert_eq!(
        t.count("SELECT count(*) FROM meta.audit_log WHERE action = 'auth.logout'")
            .await,
        1
    );
}

#[tokio::test]
async fn a_disabled_account_loses_its_sessions_at_once() {
    let (t, auth, _) = with_anna().await;
    let login = auth
        .login("anna@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    t.owner_sql("UPDATE meta.usr SET state = 'disabled'").await;
    assert!(auth.authenticate(&login.token).await.unwrap().is_none());
    assert_eq!(ctx_user(&t, &login.token).await, None);
}

#[tokio::test]
async fn a_new_password_replaces_the_old_one_and_ends_all_sessions() {
    let (t, auth, id) = with_anna().await;
    let login = auth
        .login("anna@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    let changed = set_password(t.db.auth(), "ANNA@example.org", "another long password")
        .await
        .unwrap();
    assert_eq!(changed, id);
    assert!(auth.authenticate(&login.token).await.unwrap().is_none());
    assert!(
        auth.login("anna@example.org", PASSWORD, None, None)
            .await
            .is_err()
    );
    assert!(
        auth.login("anna@example.org", "another long password", None, None)
            .await
            .is_ok()
    );

    let err = set_password(t.db.auth(), "nobody@example.org", "another long password")
        .await
        .unwrap_err();
    assert_eq!(
        (err.kind, err.code),
        (ErrorKind::NotFound, "auth.user_not_found")
    );
    let err = set_password(t.db.auth(), "anna@example.org", "short")
        .await
        .unwrap_err();
    assert_eq!(err.fields[0].code, "auth.password_too_short");
}

#[tokio::test]
async fn only_browser_sessions_are_accepted_as_logins() {
    let (t, auth, id) = with_anna().await;
    t.owner_sql(
        "INSERT INTO meta.organization (name) VALUES ('Acme'); \
         INSERT INTO meta.workspace (organization_id, name, internal_name, schema_name) VALUES (1, 'W', 'w', 'ws_1')",
    )
    .await;
    let job = session::issue_job_session(t.db.auth(), id, 1, Duration::from_secs(60))
        .await
        .unwrap();
    // The database knows whose it is; the web login does not take it as a cookie.
    assert_eq!(ctx_user(&t, &job).await, Some(id));
    assert!(auth.authenticate(&job).await.unwrap().is_none());
    auth.logout(&job).await.unwrap();
    assert_eq!(
        ctx_user(&t, &job).await,
        Some(id),
        "logout does not end a job session"
    );
    session::revoke(t.db.auth(), &job).await.unwrap();
    assert_eq!(ctx_user(&t, &job).await, None);
}

// ---------------------------------------------------------------- rate limit

#[tokio::test]
async fn too_many_attempts_for_one_address_are_refused_before_the_password_is_looked_at() {
    let t = TestDb::migrated().await;
    create_user(t.db.auth(), anna()).await.unwrap();
    let auth = Auth::new(
        t.db.clone(),
        Settings {
            account_burst: 3,
            account_refill: Duration::from_secs(600),
            ..relaxed()
        },
    );
    for _ in 0..3 {
        let err = auth
            .login("anna@example.org", "wrong password", None, None)
            .await
            .err()
            .unwrap();
        assert_eq!(err.code, "auth.invalid_credentials");
    }
    // Even the right password, and any spelling of the address.
    for email in ["anna@example.org", "ANNA@example.org "] {
        let err = auth.login(email, PASSWORD, None, None).await.err().unwrap();
        assert_eq!(
            (err.kind, err.code),
            (ErrorKind::TooManyRequests, "auth.too_many_attempts")
        );
        let wait: u64 = err.params[0].1.parse().unwrap();
        assert_eq!(err.params[0].0, "retry_after");
        assert!((500..=601).contains(&wait), "{wait}");
    }
    // Other addresses are not affected.
    let err = auth
        .login("someone@example.org", PASSWORD, None, None)
        .await
        .err()
        .unwrap();
    assert_eq!(err.code, "auth.invalid_credentials");
}

/// Someone else's wrong passwords from elsewhere do not lock a person out;
/// guessing from many addresses meets the limit of the account over all of
/// them (PROGRESS Q159 f).
#[tokio::test]
async fn wrong_passwords_from_elsewhere_do_not_lock_a_person_out() {
    let t = TestDb::migrated().await;
    create_user(t.db.auth(), anna()).await.unwrap();
    let auth = Auth::new(
        t.db.clone(),
        Settings {
            account_burst: 3,
            account_refill: Duration::from_secs(600),
            ..relaxed()
        },
    );
    let attacker: IpAddr = "203.0.113.9".parse().unwrap();
    let anna_at: IpAddr = "198.51.100.4".parse().unwrap();
    let mut codes = Vec::new();
    for _ in 0..5 {
        let err = auth
            .login("anna@example.org", "wrong password", Some(attacker), None)
            .await
            .err()
            .unwrap();
        codes.push(err.code);
    }
    assert_eq!(codes[2], "auth.invalid_credentials");
    assert_eq!(codes[3], "auth.too_many_attempts");
    // Anna, from her own address, still gets in.
    auth.login("anna@example.org", PASSWORD, Some(anna_at), None)
        .await
        .unwrap();
    // From many addresses, the account stops answering after fifty.
    let mut refused = None;
    for n in 0..60u8 {
        let from: IpAddr = format!("192.0.2.{n}").parse().unwrap();
        let err = auth
            .login("anna@example.org", "wrong password", Some(from), None)
            .await
            .err()
            .unwrap();
        if err.code == "auth.too_many_attempts" {
            refused = Some(n);
            break;
        }
    }
    assert!(refused.is_some_and(|n| n <= 50), "{refused:?}");
}

#[tokio::test]
async fn the_limit_refills_with_time() {
    let t = TestDb::migrated().await;
    let auth = Auth::new(
        t.db.clone(),
        Settings {
            account_burst: 1,
            account_refill: Duration::from_secs(1),
            ..relaxed()
        },
    );
    // An unknown address with an over-long password: refused without hashing,
    // so the attempts take no time of their own.
    let long = "x".repeat(5000);
    let code =
        |r: Result<no50kyear_auth::Login, no50kyear_core::error::Error>| r.err().unwrap().code;
    let attempt = || auth.login("nobody@example.org", &long, None, None);
    assert_eq!(code(attempt().await), "auth.invalid_credentials");
    assert_eq!(code(attempt().await), "auth.too_many_attempts");
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(code(attempt().await), "auth.invalid_credentials");
}

#[tokio::test]
async fn one_client_address_cannot_try_many_accounts() {
    let t = TestDb::migrated().await;
    let auth = Auth::new(
        t.db.clone(),
        Settings {
            client_burst: 4,
            client_refill: Duration::from_secs(600),
            ..relaxed()
        },
    );
    let client: IpAddr = "203.0.113.7".parse().unwrap();
    let other: IpAddr = "2001:db8::1".parse().unwrap();
    for n in 0..4 {
        let err = auth
            .login(
                &format!("user{n}@example.org"),
                PASSWORD,
                Some(client),
                None,
            )
            .await
            .err()
            .unwrap();
        assert_eq!(err.code, "auth.invalid_credentials");
    }
    let err = auth
        .login("user9@example.org", PASSWORD, Some(client), None)
        .await
        .err()
        .unwrap();
    assert_eq!(err.code, "auth.too_many_attempts");
    let err = auth
        .login("user9@example.org", PASSWORD, Some(other), None)
        .await
        .err()
        .unwrap();
    assert_eq!(err.code, "auth.invalid_credentials");
}

// ---------------------------------------------------------------- roles of the database

#[tokio::test]
async fn the_app_role_cannot_reach_users_or_sessions() {
    let (t, auth, _) = with_anna().await;
    let login = auth
        .login("anna@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    for sql in [
        "SELECT password_hash FROM meta.usr",
        "SELECT token_hash FROM meta.session",
        "DELETE FROM meta.session",
        "UPDATE meta.usr SET is_instance_admin = true",
        "INSERT INTO meta.session (token_hash, user_id, kind, expires_at) \
         SELECT sha256('x'), id, 'browser', 'infinity' FROM meta.usr",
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
}
