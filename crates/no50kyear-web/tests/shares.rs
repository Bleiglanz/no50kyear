// SPDX-License-Identifier: MIT OR Apache-2.0

//! Read-only public links to a view (plan 5.7) through the router, against
//! PostgreSQL. The exit criterion of 0.4: a public link shows exactly the
//! view's rows and fields and nothing else — and its token reads nothing
//! else in the database either, whatever statement it is used for.
//!
//! The workspace (id 4) is made through the pages by Olga. Items has a
//! name, a quantity, a note only administrators read, and an owner; the
//! view "open" shows the items named "Open". Kinds is another table. Bob
//! is a viewer.

mod common;

use axum::http::{Method, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::*;
use no50kyear_catalog::testing::scalar_text;

const TABLE: &str = "/w/4/a/lab/t/items";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Kinds").await;
    olga.post(site, "/w/4/a/lab/t/kinds/fields", "name=Name&type=text")
        .await;
    olga.post(
        site,
        "/w/4/a/lab/t/kinds/records?view=all",
        "_form=1&back=&f.name=Hidden+kind",
    )
    .await;
    olga.post(site, "/w/4/a/lab/tables", "name=Items").await;
    for field in [
        "name=Name&type=text",
        "name=Qty&type=number",
        "name=Note&type=text",
        "name=Owner&type=user",
    ] {
        let made = olga.post(site, &format!("{TABLE}/fields"), field).await;
        assert!(made.status.is_success(), "{field}: {}", made.body);
    }
    for (name, qty, note) in [
        ("Open", 11, "first+note"),
        ("Closed", 22, "second+note"),
        ("Open", 33, "third+note"),
    ] {
        let made = olga
            .post(
                site,
                &format!("{TABLE}/records?view=all"),
                &format!("_form=1&back=&f.name={name}&f.qty={qty}&f.note={note}"),
            )
            .await;
        assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    }
    // The note is for administrators only.
    site.t
        .owner_sql(
            "UPDATE meta.field SET readable_roles = '{}' WHERE workspace_id = 4 AND internal_name = 'note'; \
             UPDATE meta.workspace SET structure_rev = structure_rev + 1 WHERE id = 4",
        )
        .await;
    site.t
        .owner_sql(
            "INSERT INTO meta.membership SELECT 4, id, 'viewer' FROM meta.usr WHERE email = 'bob@example.org'",
        )
        .await;
    let open = URL_SAFE_NO_PAD.encode(
        r#"{"op":"eq","left":{"op":"field","name":"name"},"right":{"op":"lit","type":"text","value":"Open"}}"#,
    );
    let view = olga
        .post(
            site,
            &format!("{TABLE}/views"),
            &format!("from=all&name=Open&sort=-qty&filter={open}"),
        )
        .await;
    assert!(view.status.is_success(), "{}", view.body);
    olga
}

fn token_in(body: &str) -> String {
    let start = body.find("<code>/p/").expect("the address is shown") + "<code>/p/".len();
    body[start..].split('<').next().unwrap().to_string()
}

#[tokio::test]
async fn a_public_link_shows_exactly_the_rows_and_fields_of_its_view() {
    let site = site().await;
    let mut olga = lab(&site).await;

    // Not for viewers: neither the page of the links nor making one.
    let mut bob = Browser::of(&site, "bob").await;
    let mut bob = bob.htmx(&site, None).await;
    assert_eq!(
        bob.get(&site, &format!("{TABLE}/v/open/links"))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    let refused = bob
        .post(&site, &format!("{TABLE}/v/open/links"), "label=Mine")
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    assert_eq!(
        site.t.count("SELECT count(*) FROM meta.public_link").await,
        0
    );

    // Olga makes one; its address is shown once.
    let settings = olga.get(&site, &format!("{TABLE}/v/open?settings=1")).await;
    assert!(
        settings
            .body
            .contains(&format!("href=\"{TABLE}/v/open/links\"")),
        "{}",
        settings.body
    );
    let made = olga
        .post(&site, &format!("{TABLE}/v/open/links"), "label=Shop+window")
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let token = token_in(&made.body);
    let listed = olga.get(&site, &format!("{TABLE}/v/open/links")).await;
    assert!(listed.body.contains("Shop window") && !listed.body.contains(&token));

    // Anyone with the address: the two open items, by quantity downwards,
    // with name and quantity — not the note, not the owner.
    let mut anyone = Browser::default();
    let page = anyone.get(&site, &format!("/p/{token}")).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert_eq!(page.header("cache-control"), "no-store");
    assert_eq!(page.header("referrer-policy"), "no-referrer");
    assert!(page.body.contains("<h1>Shop window</h1>"), "{}", page.body);
    let (at33, at11) = (
        page.body.find(">33<").unwrap(),
        page.body.find(">11<").unwrap(),
    );
    assert!(at33 < at11, "{}", page.body);
    let main = &page.body[page.body.find("<main").unwrap()..];
    for absent in [
        "Closed",
        "22",
        "first note",
        "third note",
        ">Note<",
        "Owner",
        "Hidden kind",
        "Lab",
    ] {
        assert!(!main.contains(absent), "{absent}: {main}");
    }
    // Nothing to change and nothing to follow into the workspace.
    assert!(!page.body.contains("hx-post") && !page.body.contains("/w/4"));
    // A wrong token, and the token as a session or a key, open nothing.
    assert_eq!(
        anyone.get(&site, "/p/not-a-token").await.status,
        StatusCode::NOT_FOUND
    );
    let mut as_cookie = Browser::default();
    as_cookie
        .cookies
        .insert("no50kyear_session".to_string(), token.clone());
    assert_eq!(
        as_cookie.get(&site, "/w/4").await.status,
        StatusCode::SEE_OTHER
    );
    let as_key = Browser::default()
        .with("authorization", &format!("Bearer {token}"))
        .get(
            &site,
            "/api/v1/workspace/4/modules/lab/tables/items/records",
        )
        .await;
    assert_eq!(as_key.status, StatusCode::UNAUTHORIZED, "{}", as_key.body);
    // No files unless the link shows them.
    assert_eq!(
        anyone
            .get(&site, &format!("/p/{token}/files/1/a.txt"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    let said = olga
        .post(&site, &format!("{TABLE}/r/1/comments"), "body=Inside+only")
        .await;
    assert_eq!(said.status, StatusCode::OK, "{}", said.body);
    // In the database, the token reads the two rows and nothing else.
    let items = scalar_text(
        &site.t,
        "SELECT physical_name FROM meta.tbl WHERE workspace_id = 4 AND internal_name = 'items'",
    )
    .await;
    let kinds = scalar_text(
        &site.t,
        "SELECT physical_name FROM meta.tbl WHERE workspace_id = 4 AND internal_name = 'kinds'",
    )
    .await;
    let mut tx = no50kyear_catalog::db::begin_session(&site.t.db.app, &token)
        .await
        .unwrap();
    let count = |sql: String| sql;
    for (sql, expected) in [
        (count(format!("SELECT count(*) FROM ws_4.{items}")), 2),
        (count(format!("SELECT count(*) FROM ws_4.{kinds}")), 0),
        (count("SELECT count(*) FROM ws_4.history".into()), 0),
        (count("SELECT count(*) FROM ws_4.comment".into()), 0),
        (
            count("SELECT count(*) FROM meta.workspace_members(4)".into()),
            0,
        ),
        (count("SELECT count(*) FROM meta.document".into()), 0),
        (count("SELECT count(*) FROM meta.job".into()), 0),
        (count("SELECT count(*) FROM meta.bookmark".into()), 0),
        (count("SELECT count(*) FROM meta.notification".into()), 0),
        (count("SELECT count(*) FROM meta.public_link".into()), 1),
        (
            count("SELECT count(*) FROM meta.structure_migration".into()),
            0,
        ),
        (
            count("SELECT coalesce(array_length(meta.ctx_roles(4), 1), 0)::bigint".into()),
            0,
        ),
    ] {
        let found: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.clone()))
            .fetch_one(&mut *tx)
            .await
            .unwrap_or_else(|e| panic!("{sql}: {e}"));
        assert_eq!(found, expected, "{sql}");
    }
    // It writes nothing.
    let changed = sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE ws_4.{items} SET rev = rev + 1"
    )))
    .execute(&mut *tx)
    .await;
    assert!(changed.is_err() || changed.unwrap().rows_affected() == 0);
    drop(tx);

    // The view changes; the link shows what it showed.
    let all = olga
        .put(
            &site,
            &format!("{TABLE}/v/open"),
            &format!(
                "rev={}&name=Open&internal_name=open&no_filter=1",
                scalar_text(
                    &site.t,
                    "SELECT rev::text FROM meta.view WHERE internal_name = 'open'"
                )
                .await
            ),
        )
        .await;
    assert!(all.status.is_success(), "{}", all.body);
    let again = anyone.get(&site, &format!("/p/{token}")).await;
    assert!(
        again.body.contains(">33<") && !again.body.contains("Closed"),
        "{}",
        again.body
    );
    // The field its filter names stays as it is while the link is there.
    let id = site.t.count("SELECT max(id) FROM meta.public_link").await;
    let renamed = olga
        .patch(
            &site,
            &format!("{TABLE}/fields/name"),
            "name=Title&internal_name=title&type=text",
        )
        .await;
    assert_eq!(renamed.status, StatusCode::CONFLICT, "{}", renamed.body);
    assert!(renamed.body.contains("Shop window"), "{}", renamed.body);

    // Revoked: the address leads nowhere, and its policy and token are gone.
    let gone = olga
        .delete(&site, &format!("{TABLE}/v/open/links/{id}"))
        .await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT, "{}", gone.body);
    assert_eq!(
        anyone.get(&site, &format!("/p/{token}")).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM pg_policies WHERE policyname LIKE 'nx_link_%'")
            .await,
        0
    );
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.session WHERE kind = 'public_link'")
            .await,
        0
    );
    // Now the field can be renamed.
    let renamed = olga
        .patch(
            &site,
            &format!("{TABLE}/fields/name"),
            "name=Title&internal_name=title&type=text",
        )
        .await;
    assert_eq!(renamed.status, StatusCode::NO_CONTENT, "{}", renamed.body);
}

#[tokio::test]
async fn a_link_ends_on_its_day_and_scripts_make_links_as_the_pages_do() {
    let site = site().await;
    let mut olga = lab(&site).await;
    // A day that has passed is no end.
    let past = olga
        .post(
            &site,
            &format!("{TABLE}/v/open/links"),
            "label=Old&expires=2020-01-01",
        )
        .await;
    assert_eq!(
        past.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        past.body
    );
    // Through `nx.share.view()`: JSON, for administrators.
    let made = olga
        .json(
            &site,
            Method::POST,
            "/_nx/w/4/a/lab/t/items/v/open/links",
            r#"{"label":"From a script","expires":"2099-12-31"}"#,
        )
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let url: serde_json::Value = serde_json::from_str(&made.body).unwrap();
    let address = url["url"].as_str().unwrap().to_string();
    assert!(address.starts_with("/p/"), "{address}");
    let mut bob = Browser::of(&site, "bob").await;
    let mut bob = bob.htmx(&site, None).await;
    let refused = bob
        .json(
            &site,
            Method::POST,
            "/_nx/w/4/a/lab/t/items/v/open/links",
            r#"{"label":"Mine"}"#,
        )
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    let mut anyone = Browser::default();
    assert_eq!(anyone.get(&site, &address).await.status, StatusCode::OK);
    // New rules make the table's policies anew, the link's among them.
    let rules = olga
        .put(&site, &format!("{TABLE}/rules"), "roles.read.viewer=1")
        .await;
    assert_eq!(rules.status, StatusCode::NO_CONTENT, "{}", rules.body);
    let shown = anyone.get(&site, &address).await;
    assert!(
        shown.body.contains(">33<") && shown.body.contains(">11<"),
        "{}",
        shown.body
    );
    // Its day has passed: nothing.
    site.t
        .owner_sql("UPDATE meta.public_link SET expires_at = now() - interval '1 second'")
        .await;
    assert_eq!(
        anyone.get(&site, &address).await.status,
        StatusCode::NOT_FOUND
    );
}

/// Release 1.2 (PROGRESS Q166 (8)): a link that is made to give its
/// records as data gives the same rows and fields as its page, as CSV and
/// JSON; one that is not answers 404 there.
#[tokio::test]
async fn a_link_gives_its_records_as_csv_and_json_only_if_it_was_made_to() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let plain = olga
        .post(&site, &format!("{TABLE}/v/open/links"), "label=Page")
        .await;
    let page_only = token_in(&plain.body);
    let made = olga
        .post(&site, &format!("{TABLE}/v/open/links"), "label=Feed&data=1")
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    assert!(made.body.contains("/data/records.csv"), "{}", made.body);
    let token = token_in(&made.body);
    let listed = olga.get(&site, &format!("{TABLE}/v/open/links")).await;
    assert!(listed.body.contains("as data"), "{}", listed.body);

    let mut anyone = Browser::default();
    let csv = anyone
        .get(&site, &format!("/p/{token}/data/records.csv"))
        .await;
    assert_eq!(csv.status, StatusCode::OK, "{}", csv.body);
    assert!(csv.header("content-type").starts_with("text/csv"));
    assert_eq!(csv.header("cache-control"), "no-store");
    assert_eq!(
        csv.body
            .trim_start_matches('\u{feff}')
            .replace("\r\n", "\n"),
        "Name,Qty\nOpen,33\nOpen,11\n"
    );
    let json = anyone
        .get(&site, &format!("/p/{token}/data/records.json"))
        .await;
    assert_eq!(json.status, StatusCode::OK, "{}", json.body);
    let data: serde_json::Value = serde_json::from_str(&json.body).unwrap();
    assert_eq!(data["label"], "Feed");
    assert_eq!(
        data["records"],
        serde_json::json!([{"name": "Open", "qty": 33}, {"name": "Open", "qty": 11}])
    );
    assert!(!json.body.contains("note"), "{}", json.body);
    // And as a workbook (release 1.3).
    let sheet = anyone
        .get(&site, &format!("/p/{token}/data/records.xlsx"))
        .await;
    assert_eq!(sheet.status, StatusCode::OK);
    assert_eq!(
        sheet.header("content-type"),
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
    );
    assert!(sheet.body.starts_with("PK"));

    // Not made for it, another file name, no link: not found.
    for path in [
        format!("/p/{page_only}/data/records.csv"),
        format!("/p/{token}/data/records.ods"),
        "/p/no-such-token/data/records.json".to_string(),
    ] {
        assert_eq!(
            anyone.get(&site, &path).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
}
