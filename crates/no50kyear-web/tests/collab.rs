// SPDX-License-Identifier: MIT OR Apache-2.0

//! Collaboration (plan 5.6) through the router, against PostgreSQL:
//! comments follow the record they are on — whoever may read it reads and
//! writes them, nobody else —, mentions tell members, who read the comment
//! only if they may read its record, and bookmarks belong to whoever kept
//! them.
//!
//! The workspace (id 4) is made through the pages by Olga. Alice is
//! editor, Bob viewer; both read only the item "Open". Carol is no member.

mod common;

use axum::http::StatusCode;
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
    olga.post(site, "/w/4/a/lab/tables", "name=Items").await;
    olga.post(site, &format!("{TABLE}/fields"), "name=Name&type=text")
        .await;
    for name in ["Open", "Closed"] {
        olga.post(
            site,
            &format!("{TABLE}/records?view=all"),
            &format!("_form=1&back=&f.name={name}"),
        )
        .await;
    }
    site.t
        .owner_sql(
            "INSERT INTO meta.membership \
             SELECT 4, id, CASE email WHEN 'alice@example.org' THEN 'editor' ELSE 'viewer' END \
             FROM meta.usr WHERE email IN ('alice@example.org', 'bob@example.org')",
        )
        .await;
    // Members read only the item "Open".
    let open = URL_SAFE_NO_PAD.encode(
        r#"{"op":"eq","left":{"op":"field","name":"name"},"right":{"op":"lit","type":"text","value":"Open"}}"#,
    );
    let rules = olga
        .put(
            site,
            &format!("{TABLE}/rules"),
            &format!(
                "roles.read.editor=1&roles.read.viewer=1&cond.read={open}&roles.create.editor=1"
            ),
        )
        .await;
    assert_eq!(rules.status, StatusCode::NO_CONTENT, "{}", rules.body);
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    olga
}

async fn id_of(site: &Site, who: &str) -> String {
    scalar_text(
        &site.t,
        &format!("SELECT id::text FROM meta.usr WHERE email = '{who}@example.org'"),
    )
    .await
}

#[tokio::test]
async fn comments_follow_their_record_and_mentions_tell_only_what_may_be_read() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let (alice_id, bob_id, carol_id) = (
        id_of(&site, "alice").await,
        id_of(&site, "bob").await,
        id_of(&site, "carol").await,
    );

    // The record form fetches its comments.
    let form = olga.get(&site, &format!("{TABLE}/v/all/r/1")).await;
    assert!(
        form.body
            .contains(&format!("hx-get=\"{TABLE}/r/1/comments\"")),
        "{}",
        form.body
    );
    // Olga, administrator, writes on both records and mentions Bob on each.
    for (record, text) in [(1, "Check+the+open+one"), (2, "Closed+for+good")] {
        let made = olga
            .post(
                &site,
                &format!("{TABLE}/r/{record}/comments"),
                &format!("body={text}&mention={bob_id}&mention={alice_id}"),
            )
            .await;
        assert_eq!(made.status, StatusCode::OK, "{}", made.body);
        assert!(made.body.contains("@Bob"), "{}", made.body);
    }
    // Someone who is no member is not mentioned; an empty comment is none.
    let stranger = olga
        .post(
            &site,
            &format!("{TABLE}/r/1/comments"),
            &format!("body=Hello&mention={carol_id}"),
        )
        .await;
    assert_eq!(stranger.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        stranger
            .body
            .contains("Only members of the workspace can be mentioned")
    );
    let empty = olga
        .post(&site, &format!("{TABLE}/r/1/comments"), "body=+")
        .await;
    assert_eq!(empty.status, StatusCode::UNPROCESSABLE_ENTITY);

    // Bob reads the comments of the record he reads, and of no other.
    let mut bob = Browser::of(&site, "bob").await;
    let mut bob = bob.htmx(&site, None).await;
    let open = bob.get(&site, &format!("{TABLE}/r/1/comments")).await;
    assert_eq!(open.status, StatusCode::OK);
    assert!(open.body.contains("Check the open one"), "{}", open.body);
    assert!(!open.body.contains("Closed for good"));
    let closed = bob.get(&site, &format!("{TABLE}/r/2/comments")).await;
    assert_eq!(closed.status, StatusCode::NOT_FOUND);
    let behind = bob
        .post(&site, &format!("{TABLE}/r/2/comments"), "body=Let+me+in")
        .await;
    assert_eq!(behind.status, StatusCode::NOT_FOUND);
    // A viewer may comment on what he reads; and remove only his own.
    let his = bob
        .post(&site, &format!("{TABLE}/r/1/comments"), "body=Done")
        .await;
    assert_eq!(his.status, StatusCode::OK, "{}", his.body);
    let olgas = site.t.count("SELECT min(id) FROM ws_4.comment").await;
    let bobs = site.t.count("SELECT max(id) FROM ws_4.comment").await;
    let refused = bob
        .delete(&site, &format!("{TABLE}/r/1/comments/{olgas}"))
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    // The database says so too, whatever the page would do.
    assert_eq!(site.t.count("SELECT count(*) FROM ws_4.comment").await, 3);

    // Bob was told twice; the comment on the record he may not read shows nothing of it.
    let count = bob.get(&site, "/notifications/count").await;
    assert!(count.body.contains("nx-badge\">2<"), "{}", count.body);
    let told = bob.get(&site, "/notifications").await;
    assert!(
        told.body.contains("olga mentioned you") && told.body.contains("Check the open one"),
        "{}",
        told.body
    );
    assert!(!told.body.contains("Closed for good"), "{}", told.body);
    assert!(
        told.body.contains("In a record you may not open."),
        "{}",
        told.body
    );
    let first = site
        .t
        .count(&format!(
            "SELECT min(id) FROM meta.notification WHERE user_id = '{bob_id}'"
        ))
        .await;
    // Alice cannot open Bob's notification; Bob can, and it leads to the record.
    let mut alice = Browser::of(&site, "alice").await;
    let mut alice = alice.htmx(&site, None).await;
    let not_hers = alice
        .post(&site, &format!("/notifications/{first}"), "")
        .await;
    assert_eq!(not_hers.status, StatusCode::NOT_FOUND);
    let opened = bob
        .post(&site, &format!("/notifications/{first}"), "")
        .await;
    assert_eq!(opened.status, StatusCode::NO_CONTENT, "{}", opened.body);
    assert_eq!(opened.header("hx-redirect"), format!("{TABLE}/r/1"));
    let count = bob.get(&site, "/notifications/count").await;
    assert!(count.body.contains("nx-badge\">1<"), "{}", count.body);
    let all = bob.post(&site, "/notifications/read", "").await;
    assert_eq!(all.status, StatusCode::NO_CONTENT);
    assert!(
        !bob.get(&site, "/notifications/count")
            .await
            .body
            .contains("nx-badge")
    );
    // Carol was told nothing and reads nothing.
    let mut carol = Browser::of(&site, "carol").await;
    assert!(
        carol
            .get(&site, "/notifications")
            .await
            .body
            .contains("Nothing to tell.")
    );
    assert_eq!(
        carol
            .get(&site, &format!("{TABLE}/r/1/comments"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // An administrator removes any comment.
    let removed = olga
        .delete(&site, &format!("{TABLE}/r/1/comments/{bobs}"))
        .await;
    assert_eq!(removed.status, StatusCode::OK, "{}", removed.body);
    assert!(!removed.body.contains(">Done<"));
}

#[tokio::test]
async fn bookmarks_keep_addresses_of_the_workspace_for_whoever_kept_them() {
    let site = site().await;
    lab(&site).await;
    let mut bob = Browser::of(&site, "bob").await;
    let mut bob = bob.htmx(&site, None).await;
    let here = format!("http://localhost{TABLE}/v/all?q=open");
    let kept = bob
        .clone()
        .with("hx-current-url", &here)
        .post(&site, "/w/4/bookmarks", "title=Items+%C2%B7+Lab")
        .await;
    assert_eq!(kept.status, StatusCode::OK, "{}", kept.body);
    assert!(kept.body.contains("Kept among your bookmarks."));
    // Only the path is kept, and only one inside this workspace.
    for elsewhere in [
        "http://localhost/w/4//evil.test",
        "http://localhost/w/5/a/lab",
    ] {
        let refused = bob
            .clone()
            .with("hx-current-url", elsewhere)
            .post(&site, "/w/4/bookmarks", "title=X")
            .await;
        assert_eq!(
            refused.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{elsewhere}"
        );
    }
    let home = bob.get(&site, "/w/4").await;
    assert!(
        home.body
            .contains(&format!("<a href=\"{TABLE}/v/all?q=open\">Items</a>")),
        "{}",
        home.body
    );
    // Nobody else sees it.
    let mut alice = Browser::of(&site, "alice").await;
    assert!(!alice.get(&site, "/w/4").await.body.contains("q=open"));
    let id = site.t.count("SELECT max(id) FROM meta.bookmark").await;
    let mut alice = alice.htmx(&site, None).await;
    assert_eq!(
        alice
            .delete(&site, &format!("/w/4/bookmarks/{id}"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let removed = bob.delete(&site, &format!("/w/4/bookmarks/{id}")).await;
    assert_eq!(removed.status, StatusCode::OK);
    assert_eq!(site.t.count("SELECT count(*) FROM meta.bookmark").await, 0);
}
