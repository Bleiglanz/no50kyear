// SPDX-License-Identifier: MIT OR Apache-2.0

//! The callers the tests of this crate work with. From the sample data:
//! Alice is admin of workspace 1 and editor of workspace 2 (both in
//! organization 1), Bob is viewer of workspace 1, Carol is admin of
//! workspace 3 in organization 2. Added: Root, an instance administrator,
//! and Olga, administrator of organization 1; neither is a member of any
//! workspace.

#![allow(dead_code)]

use no50kyear_auth::{Auth, NewUser, Principal, Settings, create_user};
use no50kyear_catalog::testing::TestDb;
use no50kyear_core::error::{Error, ErrorKind};

pub const PASSWORD: &str = "correct horse battery";

pub struct World {
    pub t: TestDb,
    pub auth: Auth,
    pub alice: Principal,
    pub bob: Principal,
    pub carol: Principal,
    pub root: Principal,
    pub olga: Principal,
}

pub async fn person(t: &TestDb, auth: &Auth, name: &str, instance_admin: bool) -> Principal {
    let email = format!("{name}@example.org");
    create_user(
        t.db.auth(),
        NewUser {
            email: email.clone(),
            display_name: name.to_string(),
            password: PASSWORD.to_string(),
            locale: "en".into(),
            time_zone: "UTC".into(),
            instance_admin,
        },
    )
    .await
    .unwrap();
    let login = auth.login(&email, PASSWORD, None, None).await.unwrap();
    auth.authenticate(&login.token).await.unwrap().unwrap()
}

pub async fn world() -> World {
    let t = TestDb::migrated().await.with_inventory().await;
    let auth = Auth::new(t.db.clone(), Settings::default());
    let sample = |token: &'static str| {
        let auth = &auth;
        async move { auth.authenticate(token).await.unwrap().unwrap() }
    };
    let (alice, bob, carol) = (
        sample("tok-alice").await,
        sample("tok-bob").await,
        sample("tok-carol").await,
    );
    let root = person(&t, &auth, "root", true).await;
    let olga = person(&t, &auth, "olga", false).await;
    t.owner_sql(&format!(
        "INSERT INTO meta.organization_member VALUES (1, '{}', true)",
        olga.user_id
    ))
    .await;
    World {
        t,
        auth,
        alice,
        bob,
        carol,
        root,
        olga,
    }
}

#[track_caller]
pub fn refused<T: std::fmt::Debug>(result: Result<T, Error>, kind: ErrorKind, code: &str) {
    let e = result.expect_err("must be refused");
    assert_eq!((e.kind, e.code), (kind, code), "{e:?}");
}

/// (field, code) of a validation failure.
#[track_caller]
pub fn fields<T: std::fmt::Debug>(result: Result<T, Error>) -> Vec<(String, &'static str)> {
    let e = result.expect_err("must be refused");
    assert_eq!(e.kind, ErrorKind::NotValid, "{e:?}");
    e.fields.iter().map(|f| (f.field.clone(), f.code)).collect()
}

pub fn one(field: &str, code: &'static str) -> Vec<(String, &'static str)> {
    vec![(field.to_string(), code)]
}
