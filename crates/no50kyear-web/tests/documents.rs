// SPDX-License-Identifier: MIT OR Apache-2.0

//! The documents area (plan 7.4) through the router, against PostgreSQL:
//! folders made by editors, files filed in them and read by whoever sees
//! the folder, a folder limited to a role, the search of names and of the
//! text found in files — filed ones and those of records — the records
//! that hold a file, links that give a file to anyone until they end, the
//! nightly sweep leaving what is filed, and a backup that keeps folders.
//!
//! The workspace (id 4) is created through the pages by Olga. Alice is
//! editor, Bob viewer; Carol is not a member.

mod common;

use axum::http::header::{CACHE_CONTROL, LOCATION, REFERRER_POLICY};
use axum::http::{Method, StatusCode};
use common::*;
use std::time::Duration;

const DOCS: &str = "/w/4/documents";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Items").await;
    for field in ["name=Name&type=text", "name=Drawing&type=file"] {
        olga.post(site, "/w/4/a/lab/t/items/fields", field).await;
    }
    site.t
        .owner_sql(
            "INSERT INTO meta.membership \
             SELECT 4, id, CASE email WHEN 'alice@example.org' THEN 'editor' ELSE 'viewer' END \
             FROM meta.usr WHERE email IN ('alice@example.org', 'bob@example.org')",
        )
        .await;
    olga
}

/// Uploads a file as `who`; its number.
async fn upload(site: &Site, who: &Browser, name: &str, content: &str) -> i64 {
    let made = who
        .clone()
        .with("content-type", "application/octet-stream")
        .send_raw(
            site,
            Method::POST,
            &format!("/w/4/files?name={name}"),
            Some(content),
            false,
        )
        .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    made.header(LOCATION)
        .split('/')
        .nth(4)
        .unwrap()
        .parse()
        .unwrap()
}

/// Runs the jobs that find the text of files, as a worker would.
async fn find_text(site: &Site) {
    let registry = no50kyear_jobs::Registry::new().register(
        no50kyear_files::TEXT_JOB,
        no50kyear_files::text_job(site.files.clone()),
    );
    let options = no50kyear_jobs::Options {
        concurrency: 2,
        per_workspace: 2,
        poll: Duration::from_millis(50),
        timeout: Duration::from_secs(20),
        lease: Duration::from_secs(30),
        backoff_base: 0.02,
        backoff_max: 0.1,
        grace: Duration::from_secs(1),
        unknown_after: Duration::from_secs(24 * 3600),
    };
    let worker = no50kyear_jobs::Worker::new(site.t.db.clone(), registry, options);
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(worker.run(stopped));
    for _ in 0..400 {
        let open = site
            .t
            .count("SELECT count(*) FROM meta.job WHERE kind = 'file.text' AND state NOT IN ('done', 'dead', 'failed')")
            .await;
        if open == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    stop.send(true).unwrap();
    running.await.unwrap().unwrap();
}

/// The token in the answer that made a link.
fn token_in(body: &str) -> String {
    let at = body.find("href=\"/f/").expect(body) + "href=\"/f/".len();
    body[at..].split('"').next().unwrap().to_string()
}

#[tokio::test]
async fn folders_hold_files_for_whoever_sees_them_and_the_search_finds_what_each_may_have() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let mut alice = Browser::of(&site, "alice").await;
    let mut alice_htmx = alice.htmx(&site, None).await;
    let mut bob = Browser::of(&site, "bob").await;
    let mut bob_htmx = bob.htmx(&site, None).await;
    let mut carol = Browser::of(&site, "carol").await;

    // Every member has the area; it starts empty; a viewer changes nothing.
    let empty = bob.get(&site, DOCS).await;
    assert_eq!(empty.status, StatusCode::OK, "{}", empty.body);
    assert!(empty.body.contains("No folders yet."), "{}", empty.body);
    assert!(
        empty.body.contains("href=\"/w/4/documents\""),
        "the navigation leads there"
    );
    assert!(!empty.body.contains("New folder"), "{}", empty.body);
    let refused = bob_htmx
        .post(&site, &format!("{DOCS}/folders"), "name=Mine")
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    assert_eq!(carol.get(&site, DOCS).await.status, StatusCode::NOT_FOUND);

    // An editor makes a folder, and one in it; names are unique where they are.
    let made = alice_htmx
        .post(&site, &format!("{DOCS}/folders"), "name=Plans")
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let plans = site.t.count("SELECT max(id) FROM meta.folder").await;
    assert_eq!(made.header("hx-redirect"), format!("{DOCS}?folder={plans}"));
    let twice = alice_htmx
        .post(&site, &format!("{DOCS}/folders"), "name=plans")
        .await;
    assert_eq!(twice.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        twice
            .body
            .contains("There is a folder of that name here already.")
    );
    alice_htmx
        .post(
            &site,
            &format!("{DOCS}/folders"),
            &format!("name=Old&parent={plans}"),
        )
        .await;
    let old = site.t.count("SELECT max(id) FROM meta.folder").await;

    // Alice uploads a file and files it; Bob reads it there.
    let plan = upload(
        &site,
        &alice_htmx,
        "plan.txt",
        "Hex bolt drawing, scale 1:2",
    )
    .await;
    let filed = alice_htmx
        .post(
            &site,
            &format!("{DOCS}/files"),
            &format!("document={plan}&folder={plans}"),
        )
        .await;
    assert_eq!(filed.status, StatusCode::NO_CONTENT, "{}", filed.body);
    let folder = bob.get(&site, &format!("{DOCS}?folder={plans}")).await;
    assert!(folder.body.contains("plan.txt"), "{}", folder.body);
    assert!(folder.body.contains("📁 Old"), "{}", folder.body);
    assert!(!folder.body.contains("Add files"), "a viewer adds nothing");
    let read = bob.get(&site, &format!("/w/4/files/{plan}/plan.txt")).await;
    assert_eq!(read.status, StatusCode::OK);
    assert_eq!(read.body, "Hex bolt drawing, scale 1:2");
    assert_eq!(
        carol
            .get(&site, &format!("/w/4/files/{plan}/plan.txt"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    // Someone else's upload is not Bob's to file, nor Carol's to move.
    let bobs = upload(&site, &bob_htmx, "bob.txt", "mine").await;
    let refused = alice_htmx
        .post(
            &site,
            &format!("{DOCS}/files"),
            &format!("document={bobs}&folder={plans}"),
        )
        .await;
    assert_eq!(refused.status, StatusCode::NOT_FOUND, "{}", refused.body);

    // A record's file: Olga attaches one to an item.
    let spec = upload(&site, &olga, "spec.txt", "bolt specification M8").await;
    let record = olga
        .post(
            &site,
            "/w/4/a/lab/t/items/records?view=all",
            &format!("_form=1&back=&f.name=Bolt&f.drawing={spec}"),
        )
        .await;
    assert!(record.status.is_success(), "{}", record.body);
    find_text(&site).await;
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.document WHERE text_content LIKE '%bolt%'")
            .await,
        2
    );

    // The search: the folder's file by its text, the record's by its name and text.
    let found = bob.get(&site, &format!("{DOCS}?q=bolt")).await;
    assert!(found.body.contains("2 files with “bolt”"), "{}", found.body);
    assert!(found.body.contains("plan.txt") && found.body.contains("spec.txt"));
    assert!(found.body.contains("in records"), "{}", found.body);
    let by_name = bob.get(&site, &format!("{DOCS}?q=spec")).await;
    assert!(
        by_name.body.contains("1 files with “spec”"),
        "{}",
        by_name.body
    );
    // Bob's own upload is in no folder and no record: nobody else finds it.
    let mine = alice.get(&site, &format!("{DOCS}?q=mine")).await;
    assert!(mine.body.contains("0 files"), "{}", mine.body);

    // A file shows the records that hold it.
    let page = bob.get(&site, &format!("{DOCS}/files/{spec}")).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body
            .contains("href=\"/w/4/a/lab/t/items/r/1\">Items #1</a>"),
        "{}",
        page.body
    );
    let page = bob.get(&site, &format!("{DOCS}/files/{plan}")).await;
    assert!(page.body.contains("No record you read holds this file."));
    assert_eq!(
        carol
            .get(&site, &format!("{DOCS}/files/{plan}"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // Olga limits the folder to editors: Bob loses it and its file, Alice keeps both.
    let limited = olga
        .post(
            &site,
            &format!("{DOCS}/folders/{plans}"),
            "name=Plans&read_limit=1&read.editor=1",
        )
        .await;
    assert_eq!(limited.status, StatusCode::NO_CONTENT, "{}", limited.body);
    assert_eq!(
        bob.get(&site, &format!("{DOCS}?folder={plans}"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        bob.get(&site, &format!("{DOCS}?folder={old}")).await.status,
        StatusCode::NOT_FOUND,
        "a folder in a hidden one is hidden too"
    );
    assert_eq!(
        bob.get(&site, &format!("/w/4/files/{plan}/plan.txt"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let found = bob.get(&site, &format!("{DOCS}?q=bolt")).await;
    assert!(found.body.contains("1 files with “bolt”"), "{}", found.body);
    assert_eq!(
        alice
            .get(&site, &format!("/w/4/files/{plan}/plan.txt"))
            .await
            .status,
        StatusCode::OK
    );
    // An editor renames, but does not set who reads.
    alice_htmx
        .post(&site, &format!("{DOCS}/folders/{plans}"), "name=Drawings")
        .await;
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.folder WHERE name = 'Drawings' AND read_roles = '{editor}'")
            .await,
        1
    );

    // A folder that holds something is not deleted; taken out, the file goes at night.
    let full = alice_htmx
        .post(&site, &format!("{DOCS}/folders/{plans}/delete"), "")
        .await;
    assert_eq!(full.status, StatusCode::CONFLICT, "{}", full.body);
    site.t
        .owner_sql("UPDATE meta.document SET created_at = now() - interval '3 days'")
        .await;
    no50kyear_ddl::documents::mark_unheld(&site.t.db, 24)
        .await
        .unwrap();
    assert_eq!(
        site.t
            .count(&format!(
                "SELECT count(*) FROM meta.document WHERE state = 'deleted' AND id IN ({plan}, {spec}, {bobs})"
            ))
            .await,
        1,
        "only Bob's loose upload is swept"
    );
    let out = alice_htmx
        .post(&site, &format!("{DOCS}/files/{plan}/out"), "")
        .await;
    assert_eq!(out.status, StatusCode::NO_CONTENT, "{}", out.body);
    for folder in [old, plans] {
        let gone = alice_htmx
            .post(&site, &format!("{DOCS}/folders/{folder}/delete"), "")
            .await;
        assert_eq!(gone.status, StatusCode::NO_CONTENT, "{}", gone.body);
    }
    no50kyear_ddl::documents::mark_unheld(&site.t.db, 24)
        .await
        .unwrap();
    assert_eq!(
        site.t
            .count(&format!(
                "SELECT count(*) FROM meta.document WHERE state = 'deleted' AND id = {plan}"
            ))
            .await,
        1
    );
}

#[tokio::test]
async fn a_link_gives_a_file_to_anyone_until_it_expires_or_is_ended() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let spec = upload(&site, &olga, "spec.txt", "bolt specification M8").await;
    olga.post(
        &site,
        "/w/4/a/lab/t/items/records?view=all",
        &format!("_form=1&back=&f.name=Bolt&f.drawing={spec}"),
    )
    .await;
    let mut bob = Browser::of(&site, "bob").await;
    let mut bob_htmx = bob.htmx(&site, None).await;

    // Bob reads the record, so he may give its file away; the link is shown once.
    let wrong = bob_htmx
        .post(&site, &format!("{DOCS}/files/{spec}/shares"), "days=0")
        .await;
    assert_eq!(
        wrong.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        wrong.body
    );
    let made = bob_htmx
        .post(&site, &format!("{DOCS}/files/{spec}/shares"), "days=3")
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    assert_eq!(made.header(CACHE_CONTROL), "no-store");
    let token = token_in(&made.body);
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.file_share WHERE expires_at BETWEEN now() + interval '71 hours' AND now() + interval '73 hours'")
            .await,
        1
    );
    // Only its SHA-256 is kept.
    assert_eq!(
        site.t
            .count(&format!(
                "SELECT count(*) FROM meta.file_share WHERE token_sha = sha256(convert_to('{token}', 'UTF8'))"
            ))
            .await,
        1
    );

    // Anyone with the address gets the file, without a session.
    let mut nobody = Browser::default();
    let got = nobody.get(&site, &format!("/f/{token}")).await;
    assert_eq!(got.status, StatusCode::OK, "{}", got.body);
    assert_eq!(got.body, "bolt specification M8");
    assert_eq!(got.header(REFERRER_POLICY), "no-referrer");
    assert_eq!(got.header(CACHE_CONTROL), "no-store");
    assert_eq!(got.header("x-robots-tag"), "noindex, nofollow");
    assert_eq!(
        nobody.get(&site, "/f/not-a-token").await.status,
        StatusCode::NOT_FOUND
    );
    // Carol, no member, cannot make one.
    let mut carol = Browser::of(&site, "carol").await;
    let mut carol_htmx = carol.htmx(&site, None).await;
    assert_eq!(
        carol_htmx
            .post(&site, &format!("{DOCS}/files/{spec}/shares"), "days=3")
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // The file page lists the link; ended, it gives nothing.
    let page = bob.get(&site, &format!("{DOCS}/files/{spec}")).await;
    assert!(page.body.contains("A link until"), "{}", page.body);
    let ended = bob_htmx
        .post(&site, &format!("{DOCS}/files/{spec}/shares/end"), "")
        .await;
    assert_eq!(ended.status, StatusCode::NO_CONTENT, "{}", ended.body);
    assert_eq!(
        nobody.get(&site, &format!("/f/{token}")).await.status,
        StatusCode::NOT_FOUND
    );

    // Through nx: `nx.files.share` and `unshare`.
    let made = bob_htmx
        .json(
            &site,
            Method::POST,
            &format!("/_nx/w/4/files/{spec}/shares"),
            r#"{"days": 2}"#,
        )
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let json: serde_json::Value = serde_json::from_str(&made.body).unwrap();
    let url = json["url"].as_str().unwrap().to_string();
    assert!(url.starts_with("/f/"), "{url}");
    assert!(json["expires"].as_str().is_some());
    assert_eq!(nobody.get(&site, &url).await.status, StatusCode::OK);
    // An expired link gives nothing.
    site.t
        .owner_sql("UPDATE meta.file_share SET expires_at = now() - interval '1 second'")
        .await;
    assert_eq!(nobody.get(&site, &url).await.status, StatusCode::NOT_FOUND);
    site.t
        .owner_sql("UPDATE meta.file_share SET expires_at = now() + interval '1 day'")
        .await;
    // A member who leaves takes their links along.
    site.t
        .owner_sql("UPDATE meta.membership SET base_role = 'none' WHERE user_id = (SELECT id FROM meta.usr WHERE email = 'bob@example.org')")
        .await;
    assert_eq!(nobody.get(&site, &url).await.status, StatusCode::NOT_FOUND);
    site.t
        .owner_sql("UPDATE meta.membership SET base_role = 'viewer' WHERE user_id = (SELECT id FROM meta.usr WHERE email = 'bob@example.org')")
        .await;
    let ended = bob_htmx
        .json(
            &site,
            Method::DELETE,
            &format!("/_nx/w/4/files/{spec}/shares"),
            "",
        )
        .await;
    assert_eq!(ended.status, StatusCode::OK, "{}", ended.body);
    assert_eq!(ended.body, r#"{"ended":1}"#);
    assert_eq!(nobody.get(&site, &url).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_backup_keeps_the_folders_and_what_is_filed_in_them() {
    let site = site().await;
    let mut olga = lab(&site).await;
    olga.post(&site, &format!("{DOCS}/folders"), "name=Plans")
        .await;
    let plans = site.t.count("SELECT max(id) FROM meta.folder").await;
    olga.post(
        &site,
        &format!("{DOCS}/folders"),
        &format!("name=Old&parent={plans}"),
    )
    .await;
    let old = site.t.count("SELECT max(id) FROM meta.folder").await;
    olga.post(
        &site,
        &format!("{DOCS}/folders/{plans}"),
        "name=Plans&read_limit=1&read.editor=1",
    )
    .await;
    let plan = upload(&site, &olga, "plan.txt", "Hex bolt drawing").await;
    olga.post(
        &site,
        &format!("{DOCS}/files"),
        &format!("document={plan}&folder={old}"),
    )
    .await;
    find_text(&site).await;

    let dir = std::env::temp_dir().join(format!("no50kyear-documents-{}", site.t.name));
    let path = dir.join("lab.zip");
    site.files.backup(&site.t.db, 4, &path).await.unwrap();
    let auth = no50kyear_auth::Auth::new(site.t.db.clone(), no50kyear_auth::Settings::default());
    let login = auth
        .login("olga@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    let who = auth.authenticate(&login.token).await.unwrap().unwrap();
    let restored = site
        .files
        .restore(&site.t.db, &who, &path, 1, Some("Lab copy"))
        .await
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(restored.loaded.workspace, 5);
    assert_eq!(
        site.t
            .count(
                "SELECT count(*) FROM meta.document d JOIN meta.folder f ON f.id = d.folder_id \
                 JOIN meta.folder p ON p.id = f.parent_id \
                 WHERE d.workspace_id = 5 AND f.name = 'Old' AND p.name = 'Plans' AND p.read_roles = '{editor}' \
                 AND d.text_content = 'Hex bolt drawing' AND d.file_name = 'plan.txt'"
            )
            .await,
        1
    );
    let mut plain = Browser::of(&site, "olga").await;
    let found = plain.get(&site, "/w/5/documents?q=drawing").await;
    assert!(found.body.contains("plan.txt"), "{}", found.body);
}
