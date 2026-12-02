// SPDX-License-Identifier: MIT OR Apache-2.0

//! The home page of a workspace (plan 7.8): its apps and bookmarks, what
//! changed lately with links to the records, and the newest files of the
//! documents area — of folders the visitor sees only.
//!
//! Olga makes workspace 4 (app `lab`, table `items`) with two records and
//! two folders, one for administrators only; Alice is an editor there.

mod common;

use axum::http::{Method, StatusCode};
use common::*;

#[tokio::test]
async fn the_home_shows_recent_changes_and_the_newest_files_the_visitor_sees() {
    let site = site().await;
    with_administrators(&site).await;
    let mut olga = Browser::of(&site, "olga").await.htmx(&site, None).await;
    olga.post(&site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(&site, "/w/4/apps", "name=Lab").await;
    olga.post(&site, "/w/4/a/lab/tables", "name=Items").await;
    olga.post(&site, "/w/4/a/lab/t/items/fields", "name=Name&type=text")
        .await;
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    for name in ["Bolt", "Nut"] {
        let made = olga
            .post(
                &site,
                "/w/4/a/lab/t/items/records?view=all",
                &format!("_form=1&back=&f.name={name}"),
            )
            .await;
        assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    }
    for folder in ["Open", "Hidden"] {
        let made = olga
            .post(&site, "/w/4/documents/folders", &format!("name={folder}"))
            .await;
        assert!(made.status.is_success(), "{}", made.body);
    }
    for (file, folder) in [("sheet.txt", "Open"), ("salaries.txt", "Hidden")] {
        let uploaded = olga
            .clone()
            .with("content-type", "application/octet-stream")
            .send_raw(
                &site,
                Method::POST,
                &format!("/w/4/files?name={file}"),
                Some("some text"),
                false,
            )
            .await;
        assert_eq!(uploaded.status, StatusCode::CREATED, "{}", uploaded.body);
        let doc: i64 = uploaded
            .header(axum::http::header::LOCATION)
            .split('/')
            .nth(4)
            .unwrap()
            .parse()
            .unwrap();
        let id = no50kyear_catalog::testing::scalar_text(
            &site.t,
            &format!(
                "SELECT id::text FROM meta.folder WHERE workspace_id = 4 AND name = '{folder}'"
            ),
        )
        .await;
        let filed = olga
            .post(
                &site,
                "/w/4/documents/files",
                &format!("document={doc}&folder={id}"),
            )
            .await;
        assert!(filed.status.is_success(), "{}", filed.body);
    }
    // The second folder for administrators only; Alice an editor.
    site.t
        .owner_sql(
            "UPDATE meta.folder SET read_roles = '{}' WHERE workspace_id = 4 AND name = 'Hidden'; \
             INSERT INTO meta.membership SELECT 4, id, 'editor' FROM meta.usr WHERE email = 'alice@example.org'",
        )
        .await;

    let mut alice = Browser::of(&site, "alice").await;
    let home = alice.get(&site, "/w/4").await;
    assert_eq!(home.status, StatusCode::OK, "{}", home.body);
    let changes = home
        .body
        .split("id=\"nx-home-changes\"")
        .nth(1)
        .unwrap_or_else(|| panic!("{}", home.body));
    assert!(
        changes.contains("href=\"/w/4/a/lab/t/items/r/2\">Nut</a>")
            && changes.contains("href=\"/w/4/a/lab/t/items/r/1\">Bolt</a>"),
        "{changes}"
    );
    assert!(changes.contains("href=\"/w/4/history\""));
    let files = home
        .body
        .split("id=\"nx-home-files\"")
        .nth(1)
        .unwrap_or_else(|| panic!("{}", home.body));
    assert!(files.contains("sheet.txt"), "{files}");
    assert!(!home.body.contains("salaries.txt"), "{}", home.body);
    // Olga, an administrator, sees both files.
    let mut plain = Browser::of(&site, "olga").await;
    let home = plain.get(&site, "/w/4").await;
    assert!(home.body.contains("salaries.txt") && home.body.contains("sheet.txt"));
}
