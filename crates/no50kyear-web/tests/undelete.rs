// SPDX-License-Identifier: MIT OR Apache-2.0

//! Release 1.2 (PROGRESS Q166 (4)) through the router, against PostgreSQL:
//! a deleted record comes back from its history as a new record — through
//! the pages and the REST API, for whoever sees that history and may
//! create records, with the values its deletion kept and the links whose
//! records are still there.
//!
//! The workspace (id 4, app `lab`) is made by Olga, its administrator;
//! Alice is an editor (she does not see the history of deleted records).

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use no50kyear_catalog::testing::scalar_text;

const ITEMS: &str = "/w/4/a/lab/t/items";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    for table in ["Kinds", "Items"] {
        olga.post(site, "/w/4/a/lab/tables", &format!("name={table}"))
            .await;
    }
    olga.post(site, "/w/4/a/lab/t/kinds/fields", "name=Name&type=text")
        .await;
    for (name, more) in [
        ("Name", "type=text"),
        ("Stock", "type=number"),
        ("Kind", "type=link_one&target=kinds"),
    ] {
        let made = olga
            .post(
                site,
                &format!("{ITEMS}/fields"),
                &format!("name={name}&{more}"),
            )
            .await;
        assert!(made.status.is_success(), "{name}: {}", made.body);
    }
    site.t
        .owner_sql(
            "INSERT INTO meta.membership SELECT 4, id, 'editor' FROM meta.usr WHERE email = 'alice@example.org'",
        )
        .await;
    olga
}

async fn key(site: &Site, olga: &mut Browser) -> Browser {
    let made = olga
        .post(site, "/w/4/settings/api-keys", "name=Robot&base_role=admin")
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let at = made.body.find("id=\"nx-api-key\"").expect("the key");
    let rest = &made.body[at..];
    let from = rest.find("<code>").unwrap() + 6;
    let secret = &rest[from..from + rest[from..].find('<').unwrap()];
    Browser::default().with("authorization", &format!("Bearer {secret}"))
}

#[tokio::test]
async fn a_deleted_record_comes_back_as_a_new_one_from_its_history() {
    let site = site().await;
    let mut olga = lab(&site).await;
    for kind in ["Screws", "Nuts"] {
        olga.post(
            &site,
            "/w/4/a/lab/t/kinds/records?view=all",
            &format!("_form=1&back=&f.name={kind}"),
        )
        .await;
    }
    let made = olga
        .post(
            &site,
            &format!("{ITEMS}/records?view=all"),
            "_form=1&back=&f.name=Bolt&f.stock=12&f.kind=%231",
        )
        .await;
    assert!(made.status.is_success(), "{}", made.body);
    let gone = olga.delete(&site, &format!("{ITEMS}/r/1?rev=1")).await;
    assert!(gone.status.is_success(), "{}", gone.body);
    assert_eq!(site.t.count("SELECT count(*) FROM ws_4.t_2").await, 0);

    // The history of the deleted record offers it to an administrator,
    // here and in the history of the workspace.
    let history = olga.get(&site, &format!("{ITEMS}/r/1/history")).await;
    assert!(history.body.contains("/r/1/undelete"), "{}", history.body);
    let all = Browser::of(&site, "olga")
        .await
        .get(&site, "/w/4/history")
        .await;
    assert!(all.body.contains("nx-undelete-link"), "{}", all.body);

    // An editor does not see the history of a deleted record: nothing to bring back.
    let mut alice = Browser::of(&site, "alice").await;
    let mut alice = alice.htmx(&site, None).await;
    let refused = alice
        .post(&site, &format!("{ITEMS}/r/1/undelete"), "")
        .await;
    assert_eq!(refused.status, StatusCode::NOT_FOUND, "{}", refused.body);
    assert_eq!(site.t.count("SELECT count(*) FROM ws_4.t_2").await, 0);

    // Back, as record 2, with its values and its link; its history begins anew.
    let back = olga.post(&site, &format!("{ITEMS}/r/1/undelete"), "").await;
    assert_eq!(back.status, StatusCode::NO_CONTENT, "{}", back.body);
    assert_eq!(back.header("hx-redirect"), format!("{ITEMS}/r/2/history"));
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT id || ':' || name || ':' || stock || ':' || kind FROM ws_4_v.items"
        )
        .await,
        "2:Bolt:12:1"
    );
    // Once it is back, the old one is no longer offered, and is refused.
    let again = olga.post(&site, &format!("{ITEMS}/r/2/undelete"), "").await;
    assert_eq!(again.status, StatusCode::CONFLICT, "{}", again.body);
    assert!(
        again
            .body
            .contains("This record is not deleted, so there is nothing to bring back."),
        "{}",
        again.body
    );

    // Through the REST API: a link to a record that is gone is left out.
    let gone = olga.delete(&site, &format!("{ITEMS}/r/2?rev=1")).await;
    assert!(gone.status.is_success(), "{}", gone.body);
    let kinds_gone = olga.delete(&site, "/w/4/a/lab/t/kinds/r/1?rev=1").await;
    assert!(kinds_gone.status.is_success(), "{}", kinds_gone.body);
    let mut robot = key(&site, &mut olga).await;
    let answer = robot
        .json(
            &site,
            Method::POST,
            "/api/v1/workspace/4/modules/lab/tables/items/records/2/restore",
            "",
        )
        .await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    let record: serde_json::Value = serde_json::from_str(&answer.body).unwrap();
    assert_eq!(record["id"], 3);
    assert_eq!(record["fields"]["name"], "Bolt");
    assert!(record["fields"]["kind"].is_null(), "{record}");
    let described = robot
        .send_raw(
            &site,
            Method::GET,
            "/api/v1/workspace/4/openapi.json",
            None,
            false,
        )
        .await;
    assert!(
        described
            .body
            .contains("/api/v1/workspace/4/modules/lab/tables/items/records/{record}/restore"),
        "{}",
        described.body
    );
}
