// SPDX-License-Identifier: MIT OR Apache-2.0

//! The backups page of a workspace (plan 7.8): a backup written now and
//! listed, downloaded, restored as a new workspace and put in the place of
//! the workspace after a confirmation; for its administrators only, only
//! archives of that workspace, and in the audit log.
//!
//! Olga makes workspace 4 (app `lab`, table `items` with one record);
//! Alice is an editor there.

mod common;

use axum::http::StatusCode;
use common::*;
use no50kyear_catalog::testing::scalar_text;

fn directory() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "no50kyear-backups-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[tokio::test]
async fn a_workspace_is_backed_up_downloaded_and_restored_from_its_page() {
    let dir = directory();
    let given = dir.clone();
    let site = site_changed(move |state| state.backups = Some(std::sync::Arc::new(given))).await;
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
    let made = olga
        .post(
            &site,
            "/w/4/a/lab/t/items/records?view=all",
            "_form=1&back=&f.name=Bolt",
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    site.t
        .owner_sql(
            "INSERT INTO meta.membership SELECT 4, id, 'editor' FROM meta.usr WHERE email = 'alice@example.org'",
        )
        .await;

    // Nothing there yet; the settings lead to the page.
    let mut plain = Browser::of(&site, "olga").await;
    let page = plain.get(&site, "/w/4/settings/backups").await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains("href=\"/w/4/settings/backups\""));
    assert!(
        page.body
            .contains("There is no backup of this workspace yet.")
    );

    // Written now, listed with its time and size, and in the audit log.
    let written = olga.post(&site, "/w/4/settings/backups", "").await;
    assert_eq!(written.status, StatusCode::NO_CONTENT, "{}", written.body);
    assert_eq!(written.header("hx-redirect"), "/w/4/settings/backups");
    let names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
    let name = names[0].clone();
    assert!(
        name.starts_with("ws_4-") && name.ends_with("Z.zip"),
        "{name}"
    );
    let page = plain.get(&site, "/w/4/settings/backups").await;
    assert!(
        page.body.contains(&format!("data-backup=\"{name}\"")),
        "{}",
        page.body
    );
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.audit_log WHERE workspace_id = 4 AND action = 'workspace.backed_up'")
            .await,
        1
    );

    // Downloaded as it is.
    let file = plain
        .get(&site, &format!("/w/4/settings/backups/{name}"))
        .await;
    assert_eq!(file.status, StatusCode::OK);
    assert_eq!(file.header("content-type"), "application/zip");
    assert_eq!(file.bytes, std::fs::read(dir.join(&name)).unwrap());
    assert_eq!(
        site.t
            .count(
                "SELECT count(*) FROM meta.audit_log WHERE action = 'workspace.backup_downloaded'"
            )
            .await,
        1
    );

    // Only archives of this workspace, by their exact name.
    std::fs::write(dir.join("ws_5-20261202T010000Z.zip"), b"PK").unwrap();
    std::fs::write(dir.join("secret.zip"), b"PK").unwrap();
    for wrong in [
        "/w/4/settings/backups/ws_5-20261202T010000Z.zip",
        "/w/4/settings/backups/secret.zip",
        "/w/4/settings/backups/..%2Fsecret.zip",
        "/w/4/settings/backups/ws_4-20261202T010000Z.zip",
    ] {
        assert_eq!(
            plain.get(&site, wrong).await.status,
            StatusCode::NOT_FOUND,
            "{wrong}"
        );
    }
    let page = plain.get(&site, "/w/4/settings/backups").await;
    assert!(!page.body.contains("secret.zip") && !page.body.contains("ws_5-"));

    // Not for an editor.
    let mut alice = Browser::of(&site, "alice").await;
    assert_eq!(
        alice.get(&site, "/w/4/settings/backups").await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        alice
            .get(&site, &format!("/w/4/settings/backups/{name}"))
            .await
            .status,
        StatusCode::FORBIDDEN
    );

    // Restored as a new workspace of the organization, with its record.
    let restored = olga
        .post(
            &site,
            &format!("/w/4/settings/backups/{name}/restore"),
            "name=Lab+copy",
        )
        .await;
    assert_eq!(restored.status, StatusCode::NO_CONTENT, "{}", restored.body);
    let new = restored.header("hx-redirect").to_string();
    let id: i64 = new.trim_start_matches("/w/").parse().unwrap();
    assert_eq!(
        scalar_text(
            &site.t,
            &format!("SELECT name FROM meta.workspace WHERE id = {id}")
        )
        .await,
        "Lab copy"
    );
    assert_eq!(
        scalar_text(&site.t, &format!("SELECT name FROM ws_{id}_v.items")).await,
        "Bolt"
    );

    // Put in the place of the workspace: only with the box ticked.
    let changed = olga
        .patch(
            &site,
            "/w/4/a/lab/t/items/r/1",
            "_form=1&rev=1&f.name=Changed",
        )
        .await;
    assert!(changed.status.is_success(), "{}", changed.body);
    let unconfirmed = olga
        .post(&site, &format!("/w/4/settings/backups/{name}/replace"), "")
        .await;
    assert_eq!(unconfirmed.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        scalar_text(&site.t, "SELECT name FROM ws_4_v.items").await,
        "Changed"
    );
    let replaced = olga
        .post(
            &site,
            &format!("/w/4/settings/backups/{name}/replace"),
            "confirm=1",
        )
        .await;
    assert_eq!(replaced.status, StatusCode::NO_CONTENT, "{}", replaced.body);
    assert_eq!(replaced.header("hx-redirect"), "/w/4");
    assert_eq!(
        scalar_text(&site.t, "SELECT name FROM ws_4_v.items").await,
        "Bolt"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn without_a_backup_directory_the_page_says_so() {
    let site = site().await;
    with_administrators(&site).await;
    let mut olga = Browser::of(&site, "olga").await.htmx(&site, None).await;
    olga.post(&site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    let mut plain = Browser::of(&site, "olga").await;
    let page = plain.get(&site, "/w/4/settings/backups").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("id=\"nx-backups-none\""),
        "{}",
        page.body
    );
    assert_eq!(
        olga.post(&site, "/w/4/settings/backups", "").await.status,
        StatusCode::NOT_FOUND
    );
}
