// SPDX-License-Identifier: MIT OR Apache-2.0

//! Files through the router, against PostgreSQL: upload as the body of a
//! request, download by whoever may have the file.
//!
//! The workspace (id 4) is created through the pages by Olga, its
//! administrator. Alice is editor, Bob viewer, Carol no member.

mod common;

use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
    ETAG, LOCATION, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{Method, StatusCode};
use common::*;

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut like_htmx = olga.htmx(site, None).await;
    like_htmx
        .post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    site.t
        .owner_sql(
            "INSERT INTO meta.membership \
             SELECT 4, id, CASE email WHEN 'alice@example.org' THEN 'editor' ELSE 'viewer' END \
             FROM meta.usr WHERE email IN ('alice@example.org', 'bob@example.org')",
        )
        .await;
    like_htmx
}

/// Sends a file as the body of a request, as the page's script does.
async fn upload(site: &Site, as_htmx: &Browser, path: &str, content: &str) -> Answer {
    as_htmx
        .clone()
        .with("content-type", "application/octet-stream")
        .send_raw(site, Method::POST, path, Some(content), false)
        .await
}

#[tokio::test]
async fn a_file_goes_up_as_a_body_and_comes_down_for_those_who_may_have_it() {
    let site = site().await;
    let olga = lab(&site).await;
    let mut alice = Browser::of(&site, "alice").await;
    let as_alice = alice.htmx(&site, None).await;

    // Alice uploads a PDF that calls itself a page.
    let made = upload(
        &site,
        &as_alice,
        "/w/4/files?name=..%2F..%2FBericht%20%C3%9Cbersicht.html",
        "%PDF-1.7\nnot much of a document",
    )
    .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let address = made.header(LOCATION).to_string();
    assert_eq!(address, "/w/4/files/1/Bericht%20%C3%9Cbersicht.html");
    assert_eq!(
        made.body,
        format!(
            "<a class=\"nx-file\" href=\"{address}\" data-doc=\"1\" data-type=\"application/pdf\">Bericht Übersicht.html</a>"
        )
    );

    // She gets it back: what it is, not what it was called; never part of a page here.
    let got = alice.get(&site, &address).await;
    assert_eq!(got.status, StatusCode::OK);
    assert_eq!(got.body, "%PDF-1.7\nnot much of a document");
    assert_eq!(got.header(CONTENT_TYPE), "application/pdf");
    assert_eq!(got.header(CONTENT_LENGTH), "31");
    assert_eq!(
        got.header(CONTENT_DISPOSITION),
        "inline; filename*=UTF-8''Bericht%20%C3%9Cbersicht.html"
    );
    assert_eq!(got.header(X_CONTENT_TYPE_OPTIONS), "nosniff");
    assert_eq!(
        got.header(CONTENT_SECURITY_POLICY),
        "sandbox; default-src 'none'"
    );
    assert_eq!(got.header(CACHE_CONTROL), "private, no-cache");
    // A browser that has it asks and is told it has not changed.
    let tag = got.header(ETAG).to_string();
    assert_eq!(tag.len(), 66);
    let again = alice
        .clone()
        .with("if-none-match", &tag)
        .get(&site, &address)
        .await;
    assert_eq!(again.status, StatusCode::NOT_MODIFIED);
    assert_eq!(again.body, "");
    // The name in the address is for people; the number decides.
    assert_eq!(
        alice.get(&site, "/w/4/files/1/other-name").await.body,
        got.body
    );

    // A page someone uploads is offered for saving, not shown.
    let page = upload(
        &site,
        &as_alice,
        "/w/4/files?name=page.html",
        "<!doctype html><script>alert(1)</script>",
    )
    .await;
    assert_eq!(page.status, StatusCode::CREATED);
    let got = alice.get(&site, page.header(LOCATION)).await;
    assert_eq!(got.header(CONTENT_TYPE), "text/html");
    assert_eq!(
        got.header(CONTENT_DISPOSITION),
        "attachment; filename*=UTF-8''page.html"
    );

    // Olga administers the workspace and may have it. Bob is a member, but
    // the file is attached to nothing he could see; Carol is no member;
    // nobody gets it without a session.
    let mut plain = Browser::of(&site, "olga").await;
    assert_eq!(plain.get(&site, &address).await.status, StatusCode::OK);
    let mut bob = Browser::of(&site, "bob").await;
    let denied = bob.get(&site, &address).await;
    assert_eq!(denied.status, StatusCode::NOT_FOUND);
    assert!(!denied.body.contains("PDF"));
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(
        carol.get(&site, &address).await.status,
        StatusCode::NOT_FOUND
    );
    for path in [
        "/w/5/files/1/x",
        "/w/4/files/99/x",
        "/w/4/files/x/x",
        "/w/x/files/1/x",
    ] {
        assert_eq!(
            alice.get(&site, path).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
    let mut nobody = Browser::default();
    let sent_away = nobody.get(&site, &address).await;
    assert_eq!(sent_away.status, StatusCode::SEE_OTHER);

    // Uploads that are refused: by a stranger, without the token, too large, empty.
    let as_carol = carol.htmx(&site, None).await;
    let stranger = upload(&site, &as_carol, "/w/4/files?name=a.txt", "text").await;
    assert_eq!(stranger.status, StatusCode::NOT_FOUND);
    let forged = alice
        .clone()
        .with("content-type", "application/octet-stream")
        .send_raw(
            &site,
            Method::POST,
            "/w/4/files?name=a.txt",
            Some("text"),
            false,
        )
        .await;
    assert_eq!(forged.status, StatusCode::FORBIDDEN);
    let large = "x".repeat(FILE_MAX as usize + 1);
    let too_large = upload(&site, &as_alice, "/w/4/files?name=big.txt", &large).await;
    assert_eq!(too_large.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(
        too_large.body.contains("The file is too large"),
        "{}",
        too_large.body
    );
    let empty = upload(&site, &as_alice, "/w/4/files?name=none.txt", "").await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);
    assert!(empty.body.contains("The file is empty."), "{}", empty.body);
    // A viewer may upload: what becomes of a file is decided where it is attached.
    let as_bob = bob.htmx(&site, None).await;
    let his = upload(&site, &as_bob, "/w/4/files", "his notes").await;
    assert_eq!(his.status, StatusCode::CREATED);
    assert_eq!(his.header(LOCATION), "/w/4/files/3/file");
    assert_eq!(bob.get(&site, "/w/4/files/3/file").await.body, "his notes");
    assert_eq!(
        alice.get(&site, "/w/4/files/3/file").await.status,
        StatusCode::NOT_FOUND
    );

    assert_eq!(site.t.count("SELECT count(*) FROM meta.document").await, 3);
    drop(olga);
}

const TABLE: &str = "/w/4/a/lab/t/docs";
const RECORDS: &str = "/w/4/a/lab/t/docs/records?view=all";

/// The link a page shows for a document, if it shows one.
fn file_link(body: &str, document: i64) -> Option<String> {
    let mark = format!("data-doc=\"{document}\"");
    let at = body.find(&mark)?;
    let start = body[..at].rfind("href=\"")? + 6;
    Some(body[start..start + body[start..].find('"')?].to_string())
}

#[tokio::test]
async fn a_file_in_a_record_is_for_those_who_read_the_record_and_the_field() {
    let site = site().await;
    let mut olga = lab(&site).await;
    olga.post(&site, "/w/4/apps", "name=Lab").await;
    olga.post(&site, "/w/4/a/lab/tables", "name=Docs").await;
    // The types a builder can choose have the file among them.
    let mut panel = olga.clone().with("hx-target", "nx-panel");
    let form = panel.get(&site, &format!("{TABLE}/fields?new=1")).await;
    assert!(
        form.body.contains("<option value=\"file\">File</option>"),
        "{}",
        form.body
    );
    for (name, more) in [
        ("Title", "type=text"),
        ("Plan", "type=file"),
        ("Internal", "type=file"),
    ] {
        let made = olga
            .post(
                &site,
                &format!("{TABLE}/fields"),
                &format!("name={name}&{more}"),
            )
            .await;
        assert_eq!(made.status, StatusCode::NO_CONTENT, "{name}: {}", made.body);
    }
    // Only editors see the internal file.
    let limited = olga
        .patch(
            &site,
            &format!("{TABLE}/fields/internal"),
            "name=Internal&internal_name=internal&type=file&read_limit=1&read.editor=1",
        )
        .await;
    assert_eq!(limited.status, StatusCode::NO_CONTENT, "{}", limited.body);
    // A file field has its index, asked for or not: every download looks there.
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    assert_eq!(
        site.t
            .count(
                "SELECT count(*) FROM meta.field f JOIN pg_indexes i ON i.schemaname = 'ws_4' \
                   AND i.indexname = f.physical_column || '_ix' \
                 WHERE f.workspace_id = 4 AND f.type = 'file' AND f.indexed"
            )
            .await,
        2
    );
    let mut alice = Browser::of(&site, "alice").await;
    let mut as_alice = alice.htmx(&site, None).await;
    let mut bob = Browser::of(&site, "bob").await;
    let as_bob = bob.htmx(&site, None).await;

    // The form of a new record has the upload control.
    let form = alice.get(&site, &format!("{TABLE}/v/all/r/new")).await;
    assert_eq!(form.status, StatusCode::OK);
    assert!(
        form.body
            .contains("class=\"nx-field nx-file-control\" data-upload=\"/w/4/files\""),
        "{}",
        form.body
    );
    assert!(
        form.body
            .contains("<input type=\"hidden\" name=\"f.plan\" value=\"\">")
    );
    assert!(
        form.body
            .contains("<input type=\"file\" aria-label=\"Plan\">")
    );

    // Alice uploads two files (1, 2) and puts them into a record; Bob uploads one (3).
    for (name, content) in [
        ("plan.pdf", "%PDF-1.7 the plan"),
        ("costs.txt", "what it costs"),
    ] {
        let made = upload(
            &site,
            &as_alice,
            &format!("/w/4/files?name={name}"),
            content,
        )
        .await;
        assert_eq!(made.status, StatusCode::CREATED);
    }
    upload(&site, &as_bob, "/w/4/files?name=his.txt", "his own").await;
    // Bob's file is not hers to attach, whatever its number; nor one that does not exist.
    for document in ["3", "99", "x"] {
        let refused = as_alice
            .post(
                &site,
                RECORDS,
                &format!("_form=1&back=&f.title=First&f.plan={document}"),
            )
            .await;
        assert_eq!(
            refused.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{document}"
        );
        assert!(
            refused.body.contains("it is not yours to attach"),
            "{document}: {}",
            refused.body
        );
    }
    let made = as_alice
        .post(
            &site,
            RECORDS,
            "_form=1&back=&f.title=First&f.plan=1&f.internal=2",
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.document WHERE state = 'attached'")
            .await,
        2
    );

    // The view and the record show the files by name, as links to them.
    let page = alice.get(&site, &format!("{TABLE}/v/all")).await;
    let plan = file_link(&page.body, 1).expect("a link to the plan");
    assert_eq!(plan, "/w/4/files/1/plan.pdf");
    assert!(page.body.contains(">plan.pdf</a>") && page.body.contains(">costs.txt</a>"));
    // In the grid a file is not typed into a cell.
    assert!(
        page.body
            .contains("<td data-f=\"plan\" data-kind=\"other\" data-ro data-raw=\"#1\">"),
        "{}",
        page.body
    );
    let form = alice.get(&site, &format!("{TABLE}/r/1")).await;
    assert!(
        form.body
            .contains("<input type=\"hidden\" name=\"f.plan\" value=\"1\">")
    );
    assert_eq!(
        file_link(&form.body, 2).as_deref(),
        Some("/w/4/files/2/costs.txt")
    );

    // Bob reads the record: the plan is his to download now, the internal file is not —
    // he does not see that field, in the view or by the number of its document.
    let page = bob.get(&site, &format!("{TABLE}/v/all")).await;
    assert_eq!(
        file_link(&page.body, 1).as_deref(),
        Some("/w/4/files/1/plan.pdf")
    );
    assert!(file_link(&page.body, 2).is_none() && !page.body.contains("costs.txt"));
    let got = bob.get(&site, &plan).await;
    assert_eq!(got.status, StatusCode::OK);
    assert_eq!(got.body, "%PDF-1.7 the plan");
    assert_eq!(
        bob.get(&site, "/w/4/files/2/costs.txt").await.status,
        StatusCode::NOT_FOUND
    );
    // Carol is no member: nothing.
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(carol.get(&site, &plan).await.status, StatusCode::NOT_FOUND);

    // The app is closed to viewers: the file goes with it. Open again, it is back.
    let closed = olga
        .patch(
            &site,
            "/w/4/a/lab",
            "name=Lab&internal_name=lab&access_limit=1&access.editor=1",
        )
        .await;
    assert_eq!(closed.status, StatusCode::NO_CONTENT, "{}", closed.body);
    assert_eq!(bob.get(&site, &plan).await.status, StatusCode::NOT_FOUND);
    olga.patch(&site, "/w/4/a/lab", "name=Lab&internal_name=lab")
        .await;
    assert_eq!(bob.get(&site, &plan).await.status, StatusCode::OK);
    // The table is closed to viewers: the same.
    let rules = olga
        .put(
            &site,
            &format!("{TABLE}/rules"),
            "roles.read.editor=1&roles.create.editor=1&roles.edit.editor=1&roles.delete.editor=1",
        )
        .await;
    assert_eq!(rules.status, StatusCode::NO_CONTENT, "{}", rules.body);
    assert_eq!(bob.get(&site, &plan).await.status, StatusCode::NOT_FOUND);
    olga.put(
        &site,
        &format!("{TABLE}/rules"),
        "roles.read.editor=1&roles.read.viewer=1&roles.create.editor=1&roles.edit.editor=1&roles.delete.editor=1",
    )
    .await;
    assert_eq!(bob.get(&site, &plan).await.status, StatusCode::OK);

    // Alice saves the record again as it is — what it holds may stay — and then without the plan.
    let same = as_alice
        .patch(
            &site,
            &format!("{TABLE}/r/1"),
            "_form=1&rev=1&f.title=First+again&f.plan=1&f.internal=2",
        )
        .await;
    assert_eq!(same.status, StatusCode::NO_CONTENT, "{}", same.body);
    let cleared = as_alice
        .patch(
            &site,
            &format!("{TABLE}/r/1"),
            "_form=1&rev=2&f.title=First+again&f.plan=&f.internal=2",
        )
        .await;
    assert_eq!(cleared.status, StatusCode::NO_CONTENT, "{}", cleared.body);
    // No record holds the plan any more: it is Alice's again, and Olga's, and nobody else's.
    assert_eq!(bob.get(&site, &plan).await.status, StatusCode::NOT_FOUND);
    assert_eq!(alice.get(&site, &plan).await.status, StatusCode::OK);
    // The history of the record names the file it held.
    let history = alice.get(&site, &format!("{TABLE}/r/1/history")).await;
    assert_eq!(history.status, StatusCode::OK);
    assert!(history.body.contains("Plan"), "{}", history.body);
}

/// A red picture of this size, as a PNG.
fn png(width: u32, height: u32) -> Vec<u8> {
    let picture = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        width,
        height,
        image::Rgba([200, 30, 30, 255]),
    ));
    let mut out = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// Runs the jobs there are with the store of the site, as a worker would.
async fn work(site: &Site) {
    use std::time::Duration;
    let registry = no50kyear_jobs::Registry::new().register(
        no50kyear_files::THUMBNAIL_JOB,
        no50kyear_files::thumbnail_job(site.files.clone()),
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
            .count("SELECT count(*) FROM meta.job WHERE kind = 'file.thumbnail' AND state NOT IN ('done', 'dead', 'failed')")
            .await;
        if open == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    stop.send(true).unwrap();
    running.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_table_with_attachments_holds_several_files_and_shows_their_thumbnails() {
    let site = site().await;
    let mut olga = lab(&site).await;
    olga.post(&site, "/w/4/apps", "name=Lab").await;
    // The form of a new table offers attachments; ticked, the table starts with the field.
    let page = Browser::of(&site, "olga")
        .await
        .get(&site, "/w/4/a/lab")
        .await;
    assert!(
        page.body.contains("name=\"attachments\" value=\"1\""),
        "{}",
        page.body
    );
    let made = olga
        .post(&site, "/w/4/a/lab/tables", "name=Docs&attachments=1")
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    olga.post(&site, &format!("{TABLE}/fields"), "name=Title&type=text")
        .await;
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    assert_eq!(
        no50kyear_catalog::testing::scalar_text(
            &site.t,
            "SELECT f.internal_name || ' ' || f.type || ' ' || c.data_type || ' ' || (i.indexdef LIKE '%USING gin%') \
             FROM meta.field f JOIN information_schema.columns c ON c.table_schema = 'ws_4' AND c.column_name = f.physical_column \
             JOIN pg_indexes i ON i.schemaname = 'ws_4' AND i.indexname = f.physical_column || '_ix' \
             WHERE f.workspace_id = 4 AND f.type = 'files'"
        )
        .await,
        "attachments files ARRAY true"
    );

    let mut alice = Browser::of(&site, "alice").await;
    let mut as_alice = alice.htmx(&site, None).await;
    let mut bob = Browser::of(&site, "bob").await;
    let as_bob = bob.htmx(&site, None).await;
    // The form has the control for several files.
    let form = alice.get(&site, &format!("{TABLE}/v/all/r/new")).await;
    assert!(
        form.body.contains("class=\"nx-field nx-file-control\" data-many data-sep=\"; \" data-upload=\"/w/4/files\""),
        "{}",
        form.body
    );
    assert!(
        form.body
            .contains("<input type=\"file\" multiple aria-label=\"Attachments\">")
    );

    // Alice's files 1 and 2, Bob's 3, and a picture of Alice's, 4 — sent by the
    // service, as her: the test browser sends text only.
    upload(&site, &as_alice, "/w/4/files?name=a.txt", "first").await;
    upload(&site, &as_alice, "/w/4/files?name=b.txt", "second").await;
    upload(&site, &as_bob, "/w/4/files?name=his.txt", "his own").await;
    site.t
        .owner_sql(
            "INSERT INTO meta.session (token_hash, user_id, kind, workspace_id, expires_at) \
             VALUES (sha256('tok-upload'), '00000000-0000-7000-8000-00000000000a', 'browser', NULL, now() + interval '1 hour')",
        )
        .await;
    let mut tx = no50kyear_catalog::db::begin_session(&site.t.db.app, "tok-upload")
        .await
        .unwrap();
    let picture = png(900, 300);
    let body = futures_util::stream::iter(vec![Ok::<_, std::io::Error>(bytes::Bytes::from(
        picture.clone(),
    ))]);
    let stored = site
        .files
        .upload(&mut tx, 4, "photo.png", body)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(stored.id, 4);
    work(&site).await;

    // Someone else's file among them: nothing is saved.
    let refused = as_alice
        .post(
            &site,
            RECORDS,
            "_form=1&back=&f.title=One&f.attachments=1%3B+3",
        )
        .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );
    assert!(refused.body.contains("it is not yours to attach"));
    let made = as_alice
        .post(
            &site,
            RECORDS,
            "_form=1&back=&f.title=One&f.attachments=2%3B+1%3B+2",
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    // In the order given, none twice.
    assert_eq!(
        no50kyear_catalog::testing::scalar_text(
            &site.t,
            "SELECT attachments::text FROM ws_4_v.docs"
        )
        .await,
        "{2,1}"
    );
    let page = bob.get(&site, &format!("{TABLE}/v/all")).await;
    assert_eq!(
        file_link(&page.body, 2).as_deref(),
        Some("/w/4/files/2/b.txt")
    );
    assert_eq!(
        file_link(&page.body, 1).as_deref(),
        Some("/w/4/files/1/a.txt")
    );
    assert!(page.body.find("b.txt").unwrap() < page.body.find("a.txt").unwrap());
    // Bob reads the record, so both are his to download; the picture is not in it yet.
    assert_eq!(bob.get(&site, "/w/4/files/1/a.txt").await.body, "first");
    assert_eq!(bob.get(&site, "/w/4/files/2/b.txt").await.body, "second");
    for path in ["/w/4/files/4/photo.png", "/w/4/files/4/photo.png?thumb=1"] {
        assert_eq!(
            bob.get(&site, path).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }

    // The form shows what the record holds; saved with one kept, one out, the picture in.
    let form = alice.get(&site, &format!("{TABLE}/r/1")).await;
    assert!(
        form.body
            .contains("<input type=\"hidden\" name=\"f.attachments\" value=\"2; 1\">"),
        "{}",
        form.body
    );
    assert!(
        form.body
            .contains("<span class=\"nx-file-item\" data-item=\"2\">")
    );
    let changed = as_alice
        .patch(
            &site,
            &format!("{TABLE}/r/1"),
            "_form=1&rev=1&f.title=One&f.attachments=1%3B+4",
        )
        .await;
    assert_eq!(changed.status, StatusCode::NO_CONTENT, "{}", changed.body);
    assert_eq!(
        bob.get(&site, "/w/4/files/2/b.txt").await.status,
        StatusCode::NOT_FOUND
    );
    // The picture is shown small beside its name, and the small picture is Bob's to have now.
    let page = bob.get(&site, &format!("{TABLE}/v/all")).await;
    assert!(
        page.body.contains("<img class=\"nx-thumb\" src=\"/w/4/files/4/photo.png?thumb=1\" alt=\"\" loading=\"lazy\">"),
        "{}",
        page.body
    );
    let small = bob.get(&site, "/w/4/files/4/photo.png?thumb=1").await;
    assert_eq!(small.status, StatusCode::OK);
    assert_eq!(small.header(CONTENT_TYPE), "image/png");
    assert_eq!(small.header(X_CONTENT_TYPE_OPTIONS), "nosniff");
    assert_ne!(small.header(CONTENT_LENGTH), picture.len().to_string());
    assert_eq!(
        bob.get(&site, "/w/4/files/4/photo.png")
            .await
            .header(CONTENT_LENGTH),
        picture.len().to_string()
    );
    // A file without a small picture has none to give; a stranger gets nothing.
    assert_eq!(
        bob.get(&site, "/w/4/files/1/a.txt?thumb=1").await.status,
        StatusCode::NOT_FOUND
    );
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(
        carol
            .get(&site, "/w/4/files/4/photo.png?thumb=1")
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    // Emptied: the field holds nothing, and nothing is Bob's any more.
    let emptied = as_alice
        .patch(
            &site,
            &format!("{TABLE}/r/1"),
            "_form=1&rev=2&f.title=One&f.attachments=",
        )
        .await;
    assert_eq!(emptied.status, StatusCode::NO_CONTENT, "{}", emptied.body);
    assert_eq!(
        bob.get(&site, "/w/4/files/1/a.txt").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        no50kyear_catalog::testing::scalar_text(
            &site.t,
            "SELECT coalesce(attachments::text, 'none') FROM ws_4_v.docs"
        )
        .await,
        "none"
    );
}

#[tokio::test]
async fn what_no_record_holds_is_swept_and_what_one_holds_stays() {
    let site = site().await;
    let mut olga = lab(&site).await;
    olga.post(&site, "/w/4/apps", "name=Lab").await;
    olga.post(&site, "/w/4/a/lab/tables", "name=Docs&attachments=1")
        .await;
    olga.post(&site, &format!("{TABLE}/fields"), "name=Plan&type=file")
        .await;
    olga.post(&site, &format!("{TABLE}/fields"), "name=Old&type=file")
        .await;
    let mut alice = Browser::of(&site, "alice").await;
    let as_alice = alice.htmx(&site, None).await;
    let mut as_alice = as_alice;
    // Six files: 1 in a file field, 2 and 3 among the attachments, 4 in a field
    // that goes into the trash, 5 held by nothing, 6 held by nothing and new.
    for n in 1..=6 {
        let made = upload(
            &site,
            &as_alice,
            &format!("/w/4/files?name={n}.txt"),
            &format!("file {n}"),
        )
        .await;
        assert_eq!(made.status, StatusCode::CREATED);
    }
    let made = as_alice
        .post(
            &site,
            RECORDS,
            "_form=1&back=&f.plan=1&f.attachments=2%3B+3&f.old=4",
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let trashed = olga
        .delete(&site, &format!("{TABLE}/fields/old?confirm=1"))
        .await;
    assert!(
        trashed.status.is_success(),
        "{}: {}",
        trashed.status,
        trashed.body
    );
    site.t
        .owner_sql("UPDATE meta.document SET created_at = now() - interval '2 days' WHERE id <> 6")
        .await;
    assert_eq!(site.files.keys().await.unwrap().len(), 6);

    // The sweep takes the one old file nothing holds: its row and its object.
    assert_eq!(site.files.sweep(&site.t.db, 24).await.unwrap(), 1);
    assert_eq!(
        no50kyear_catalog::testing::scalar_text(
            &site.t,
            "SELECT string_agg(id::text, ',' ORDER BY id) FROM meta.document"
        )
        .await,
        "1,2,3,4,6"
    );
    assert_eq!(site.files.keys().await.unwrap().len(), 5);
    assert_eq!(
        alice.get(&site, "/w/4/files/5/5.txt").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(alice.get(&site, "/w/4/files/1/1.txt").await.body, "file 1");
    // Again: nothing more to do.
    assert_eq!(site.files.sweep(&site.t.db, 24).await.unwrap(), 0);

    // Taken out of the record, the files go with the next sweep; the one in the
    // trashed field stays until the field is gone for good.
    let cleared = as_alice
        .patch(
            &site,
            &format!("{TABLE}/r/1"),
            "_form=1&rev=1&f.plan=&f.attachments=3",
        )
        .await;
    assert_eq!(cleared.status, StatusCode::NO_CONTENT, "{}", cleared.body);
    assert_eq!(site.files.sweep(&site.t.db, 24).await.unwrap(), 2);
    assert_eq!(
        no50kyear_catalog::testing::scalar_text(
            &site.t,
            "SELECT string_agg(id::text, ',' ORDER BY id) FROM meta.document"
        )
        .await,
        "3,4,6"
    );
    // A document that is marked cannot be put into a record any more.
    site.t
        .owner_sql("UPDATE meta.document SET state = 'deleted' WHERE id = 6")
        .await;
    let late = as_alice
        .patch(
            &site,
            &format!("{TABLE}/r/1"),
            "_form=1&rev=2&f.plan=6&f.attachments=3",
        )
        .await;
    assert_eq!(
        late.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        late.body
    );
}
