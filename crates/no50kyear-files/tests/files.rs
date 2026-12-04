// SPDX-License-Identifier: MIT OR Apache-2.0

//! The file store against PostgreSQL: who uploads where, who gets a file
//! back, and what a refused upload leaves behind (nothing).

use bytes::Bytes;
use futures_util::StreamExt;
use futures_util::stream;
use no50kyear_catalog::db::begin_session;
use no50kyear_catalog::testing::{TestDb, who};
use no50kyear_core::error::Error;
use no50kyear_files::{Document, Files, Found};

const PNG: [u8; 12] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13];

fn body(
    parts: &[&[u8]],
) -> impl futures_util::Stream<Item = Result<Bytes, std::io::Error>> + Unpin {
    stream::iter(
        parts
            .iter()
            .map(|part| Ok(Bytes::copy_from_slice(part)))
            .collect::<Vec<_>>(),
    )
}

/// Uploads in a transaction of its own, as a request would.
async fn upload(
    t: &TestDb,
    files: &Files,
    token: &str,
    workspace: i64,
    name: &str,
    parts: &[&[u8]],
) -> Result<Document, Error> {
    let mut tx = begin_session(&t.db.app, token).await.unwrap();
    let made = files.upload(&mut tx, workspace, name, body(parts)).await;
    if made.is_ok() {
        tx.commit().await.unwrap();
    }
    made
}

async fn find(
    t: &TestDb,
    files: &Files,
    token: &str,
    workspace: i64,
    id: i64,
) -> Result<Document, Error> {
    let mut tx = begin_session(&t.db.app, token).await.unwrap();
    // No record holds a file in these tests.
    match files.find(&mut tx, workspace, id).await? {
        Found::Granted(document) => Ok(document),
        Found::IfHeld(pending) => {
            assert_eq!(pending.id(), id);
            pending.grant(false)
        }
    }
}

async fn content(files: &Files, document: &Document) -> Vec<u8> {
    let mut stream = files.read(document).await.unwrap();
    let mut all = Vec::new();
    while let Some(chunk) = stream.next().await {
        all.extend_from_slice(&chunk.unwrap());
    }
    all
}

fn code<T: std::fmt::Debug>(result: Result<T, Error>) -> String {
    result.unwrap_err().code.to_string()
}

#[tokio::test]
async fn a_file_is_stored_once_and_given_back_to_its_uploader_and_to_administrators() {
    let t = TestDb::migrated().await.with_inventory().await;
    let files = Files::memory(1024 * 1024);

    // Bob, a viewer of workspace 1, uploads a picture that calls itself a text.
    let made = upload(
        &t,
        &files,
        who::BOB,
        1,
        "C:\\tmp\\holiday.txt",
        &[&PNG[..5], &PNG[5..]],
    )
    .await
    .unwrap();
    assert_eq!(
        (
            made.file_name.as_str(),
            made.content_type.as_str(),
            made.size_bytes,
            made.state.as_str()
        ),
        ("holiday.txt", "image/png", 12, "uploaded")
    );
    assert!(made.shown_inline());
    // The row: his, with the hash of the content; the key says nothing of the name.
    assert_eq!(
        no50kyear_catalog::testing::scalar_text(
            &t,
            "SELECT u.email || ' ' || (d.sha256 = sha256('\\x89504e470d0a1a0a0000000d'::bytea)) || ' ' || \
                    (d.storage_key ~ '^ws_1/[0-9a-f]{64}$') \
             FROM meta.document d JOIN meta.usr u ON u.id = d.created_by"
        )
        .await,
        "bob@example.org true true"
    );
    assert_eq!(files.keys().await.unwrap().len(), 1);

    // He gets it back, and so does Alice, who administers the workspace.
    let his = find(&t, &files, who::BOB, 1, made.id).await.unwrap();
    assert_eq!(his, made);
    assert_eq!(content(&files, &his).await, PNG);
    assert_eq!(
        find(&t, &files, who::ALICE, 1, made.id).await.unwrap().id,
        made.id
    );
    // The key of the workspace is a member, but the file is not attached to
    // anything it could see: for it there is no such file. Nor for Carol,
    // who is no member, nor under the number of another workspace.
    assert_eq!(
        code(find(&t, &files, who::KEY, 1, made.id).await),
        "file.not_found"
    );
    assert_eq!(
        code(find(&t, &files, who::CAROL, 1, made.id).await),
        "file.not_found"
    );
    assert_eq!(
        code(find(&t, &files, who::BOB, 2, made.id).await),
        "file.not_found"
    );
    assert_eq!(
        code(find(&t, &files, who::BOB, 1, made.id + 1).await),
        "file.not_found"
    );
    // A deleted file is gone for everyone.
    t.owner_sql("UPDATE meta.document SET state = 'deleted'")
        .await;
    assert_eq!(
        code(find(&t, &files, who::ALICE, 1, made.id).await),
        "file.not_found"
    );
}

#[tokio::test]
async fn a_refused_upload_leaves_nothing_behind() {
    let t = TestDb::migrated().await.with_inventory().await;
    let files = Files::memory(1024);

    // Nobody uploads into a workspace they are no member of; a session that
    // is over uploads nowhere.
    assert_eq!(
        code(upload(&t, &files, who::CAROL, 1, "a.txt", &[b"text"]).await),
        "workspace.not_found"
    );
    assert_eq!(
        code(upload(&t, &files, who::BOB, 2, "a.txt", &[b"text"]).await),
        "workspace.not_found"
    );
    assert_eq!(
        code(upload(&t, &files, who::EXPIRED, 1, "a.txt", &[b"text"]).await),
        "workspace.not_found"
    );
    // One byte over the limit, noticed while the file comes in.
    let half = vec![b'x'; 512];
    let too_large = upload(&t, &files, who::ALICE, 1, "big.bin", &[&half, &half, b"y"]).await;
    let e = too_large.unwrap_err();
    assert_eq!(
        (e.code.to_string(), e.kind.status()),
        ("file.too_large".to_string(), 413)
    );
    // Exactly the limit is fine.
    upload(&t, &files, who::ALICE, 1, "fits.bin", &[&half, &half])
        .await
        .unwrap();
    // Nothing at all, and a connection that breaks.
    assert_eq!(
        code(upload(&t, &files, who::ALICE, 1, "empty", &[]).await),
        "file.empty"
    );
    let broken = stream::iter(vec![
        Ok(Bytes::from_static(b"begin")),
        Err(std::io::Error::other("gone")),
    ]);
    let mut tx = begin_session(&t.db.app, who::ALICE).await.unwrap();
    assert_eq!(
        code(files.upload(&mut tx, 1, "half.txt", broken).await),
        "file.incomplete"
    );
    drop(tx);

    assert_eq!(t.count("SELECT count(*) FROM meta.document").await, 1);
    assert_eq!(files.keys().await.unwrap().len(), 1);

    // Without a store nothing is taken.
    let none = Files::none(1024);
    assert!(!none.available());
    assert_eq!(
        code(upload(&t, &none, who::ALICE, 1, "a.txt", &[b"text"]).await),
        "file.no_store"
    );
}

#[tokio::test]
async fn files_in_a_directory_survive_the_process() {
    let t = TestDb::migrated().await.with_inventory().await;
    let dir = std::env::temp_dir().join(format!("no50kyear-files-test-{}", t.name));
    let path = dir.to_str().unwrap().to_string();
    let files = Files::directory(&path, 1024).unwrap();
    let made = upload(&t, &files, who::ALICE, 1, "note.txt", &[b"kept"])
        .await
        .unwrap();
    assert_eq!(made.content_type, "text/plain");
    // Another process with the same directory reads it.
    let again = Files::directory(&path, 1024).unwrap();
    let found = find(&t, &again, who::ALICE, 1, made.id).await.unwrap();
    assert_eq!(content(&again, &found).await, b"kept");
    let keys = again.keys().await.unwrap();
    assert_eq!(keys.len(), 1);
    assert_eq!(std::fs::read(dir.join(&keys[0])).unwrap(), b"kept");
    std::fs::remove_dir_all(&dir).unwrap();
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

/// Runs the thumbnail jobs there are, as a worker process would.
async fn work(t: &TestDb, files: &std::sync::Arc<Files>) {
    use std::time::Duration;
    let registry = no50kyear_jobs::Registry::new().register(
        no50kyear_files::THUMBNAIL_JOB,
        no50kyear_files::thumbnail_job(files.clone()),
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
    let worker = no50kyear_jobs::Worker::new(t.db.clone(), registry, options);
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(worker.run(stopped));
    for _ in 0..400 {
        if t.count("SELECT count(*) FROM meta.job WHERE state NOT IN ('done', 'dead', 'failed')")
            .await
            == 0
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    stop.send(true).unwrap();
    running.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_picture_gets_a_thumbnail_from_a_job_and_nothing_else_does() {
    let t = TestDb::migrated().await.with_inventory().await;
    let files = std::sync::Arc::new(Files::memory(4 * 1024 * 1024));

    let picture = upload(&t, &files, who::BOB, 1, "wide.png", &[&png(1200, 300)])
        .await
        .unwrap();
    let text = upload(&t, &files, who::BOB, 1, "note.txt", &[b"words"])
        .await
        .unwrap();
    // The head of a picture and nothing behind it: taken for one, but not readable.
    let broken = upload(&t, &files, who::BOB, 1, "broken.png", &[&png(64, 64)[..40]])
        .await
        .unwrap();
    assert_eq!(broken.content_type, "image/png");
    assert!(!picture.thumbnail);
    // A job for each picture, in Bob's name; none for the text.
    assert_eq!(
        no50kyear_catalog::testing::scalar_text(
            &t,
            "SELECT string_agg((j.payload->>'document') || ':' || u.email, ' ' ORDER BY j.id) \
             FROM meta.job j JOIN meta.usr u ON u.id = j.created_by WHERE j.kind = 'file.thumbnail'"
        )
        .await,
        format!(
            "{}:bob@example.org {}:bob@example.org",
            picture.id, broken.id
        )
    );
    // Before the job ran there is no thumbnail to be had.
    assert_eq!(code(files.thumbnail(&picture).await), "file.not_found");

    work(&t, &files).await;
    assert_eq!(
        t.count("SELECT count(*) FROM meta.job WHERE state = 'done'")
            .await,
        2
    );
    let picture = find(&t, &files, who::BOB, 1, picture.id).await.unwrap();
    assert!(picture.thumbnail);
    let (kind, small) = files.thumbnail(&picture).await.unwrap();
    assert_eq!(kind, "image/png");
    let read = image::load_from_memory(&small).unwrap();
    assert_eq!((read.width(), read.height()), (320, 80));
    // The others have none; the store holds three files and one thumbnail.
    for other in [text.id, broken.id] {
        let found = find(&t, &files, who::BOB, 1, other).await.unwrap();
        assert!(!found.thumbnail);
        assert_eq!(code(files.thumbnail(&found).await), "file.not_found");
    }
    let keys = files.keys().await.unwrap();
    assert_eq!(keys.len(), 4);
    assert_eq!(keys.iter().filter(|k| k.ends_with(".thumb")).count(), 1);
    // The file itself is what it was.
    assert_eq!(content(&files, &picture).await, png(1200, 300));
}

/// The S3 store against a real S3-compatible server. Runs only when one
/// is named: `NO50KYEAR_TEST_S3_ENDPOINT`, `_BUCKET`, `_ACCESS_KEY`,
/// `_SECRET_KEY` (see `docs/PROGRESS.md`, Q100, for a container to use).
#[cfg(feature = "s3")]
#[tokio::test]
async fn files_in_a_bucket_behave_like_files_in_a_directory() {
    use no50kyear_core::config::S3;
    let var = |name: &str| std::env::var(format!("NO50KYEAR_TEST_S3_{name}")).ok();
    let (Some(endpoint), Some(bucket), Some(access_key), Some(secret)) = (
        var("ENDPOINT"),
        var("BUCKET"),
        var("ACCESS_KEY"),
        var("SECRET_KEY"),
    ) else {
        eprintln!("skipped: no S3 server named in NO50KYEAR_TEST_S3_*");
        return;
    };
    // The secret goes through the configuration, as in a real start.
    struct Env(Vec<(String, String)>);
    impl no50kyear_core::config::Source for Env {
        fn var(&self, name: &str) -> Option<String> {
            self.0
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.clone())
        }
        fn read_file(&self, path: &str) -> Result<String, String> {
            Err(format!("no file {path}"))
        }
    }
    let configured = |secret: &str| -> S3 {
        let env = Env(vec![
            ("NO50KYEAR_S3_ENDPOINT".into(), endpoint.clone()),
            ("NO50KYEAR_S3_BUCKET".into(), bucket.clone()),
            ("NO50KYEAR_S3_ACCESS_KEY".into(), access_key.clone()),
            ("NO50KYEAR_S3_SECRET_KEY".into(), secret.to_string()),
        ]);
        no50kyear_core::config::load(None, &env)
            .unwrap()
            .files
            .s3
            .unwrap()
    };
    let t = TestDb::migrated().await.with_inventory().await;
    let files = std::sync::Arc::new(Files::s3(&configured(&secret), 16 * 1024 * 1024).unwrap());
    files.check().await.unwrap();
    // A wrong key is found out by the check, in words for the operator.
    let wrong = Files::s3(&configured("not the secret"), 1024).unwrap();
    assert!(wrong.check().await.unwrap_err().starts_with("cannot write"));

    // A text, a picture, and a file of several megabytes that goes up in parts.
    let before = files.keys().await.unwrap().len();
    let text = upload(
        &t,
        &files,
        who::ALICE,
        1,
        "note.txt",
        &[b"kept in a bucket"],
    )
    .await
    .unwrap();
    let picture = upload(&t, &files, who::ALICE, 1, "wide.png", &[&png(1200, 300)])
        .await
        .unwrap();
    let chunk = vec![7u8; 1024 * 1024];
    let parts: Vec<&[u8]> = (0..12).map(|_| chunk.as_slice()).collect();
    let large = upload(&t, &files, who::ALICE, 1, "large.bin", &parts)
        .await
        .unwrap();
    assert_eq!(large.size_bytes, 12 * 1024 * 1024);
    assert_eq!(files.keys().await.unwrap().len(), before + 3);
    let found = find(&t, &files, who::ALICE, 1, text.id).await.unwrap();
    assert_eq!(content(&files, &found).await, b"kept in a bucket");
    let found = find(&t, &files, who::ALICE, 1, large.id).await.unwrap();
    let read = content(&files, &found).await;
    assert!(read.len() == 12 * 1024 * 1024 && read.iter().all(|b| *b == 7));
    // One byte too many: nothing of it stays in the bucket.
    let small = Files::s3(&configured(&secret), 1024).unwrap();
    let refused = upload(&t, &small, who::ALICE, 1, "big.bin", &[&chunk]).await;
    assert_eq!(code(refused), "file.too_large");
    assert_eq!(files.keys().await.unwrap().len(), before + 3);

    // The thumbnail is made and read there too.
    work(&t, &files).await;
    let found = find(&t, &files, who::ALICE, 1, picture.id).await.unwrap();
    let (kind, small) = files.thumbnail(&found).await.unwrap();
    assert_eq!(
        (kind, image::load_from_memory(&small).unwrap().width()),
        ("image/png", 320)
    );
    assert_eq!(files.keys().await.unwrap().len(), before + 4);

    // Nothing holds these files: the sweep takes them, objects and thumbnail.
    t.owner_sql("UPDATE meta.document SET created_at = now() - interval '2 days'")
        .await;
    assert_eq!(files.sweep(&t.db, 24).await.unwrap(), 3);
    assert_eq!(files.keys().await.unwrap().len(), before);
}

/// Without the feature `s3` a bucket in the configuration is said to be
/// of no use to this build.
#[cfg(not(feature = "s3"))]
#[test]
fn a_build_without_s3_says_so() {
    struct Env;
    impl no50kyear_core::config::Source for Env {
        fn var(&self, name: &str) -> Option<String> {
            match name {
                "NO50KYEAR_S3_BUCKET" => Some("files".into()),
                "NO50KYEAR_S3_ACCESS_KEY" => Some("key".into()),
                "NO50KYEAR_S3_SECRET_KEY" => Some("secret".into()),
                _ => None,
            }
        }
        fn read_file(&self, path: &str) -> Result<String, String> {
            Err(format!("no file {path}"))
        }
    }
    let config = no50kyear_core::config::load(None, &Env).unwrap();
    let problem = Files::s3(&config.files.s3.unwrap(), 1024).err().unwrap();
    assert!(problem.contains("--features s3"), "{problem}");
}

/// A body that stops coming ends the upload instead of holding its
/// request's connection (PROGRESS Q159 c).
#[tokio::test]
async fn an_upload_that_stops_coming_is_ended() {
    let t = TestDb::migrated().await.with_inventory().await;
    let files = Files::memory(1024 * 1024).with_upload_idle(std::time::Duration::from_millis(200));
    let first = stream::iter(vec![Ok::<_, std::io::Error>(Bytes::from_static(
        b"some text",
    ))]);
    let stalled = first.chain(stream::pending());
    let mut tx = begin_session(&t.db.app, who::BOB).await.unwrap();
    let started = std::time::Instant::now();
    let made = files
        .upload(&mut tx, 1, "slow.txt", Box::pin(stalled))
        .await;
    assert_eq!(made.unwrap_err().code, "file.incomplete");
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
}

/// The scanner of `files.scan_command` sees every upload on its standard
/// input: what it refuses is not kept, and a scanner that cannot run keeps
/// everything out (PROGRESS Q159 h).
#[cfg(unix)]
#[tokio::test]
async fn the_scanner_decides_what_is_kept() {
    use std::os::unix::fs::PermissionsExt;
    let t = TestDb::migrated().await.with_inventory().await;
    let dir = std::env::temp_dir().join(format!("nx-scan-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let scanner = dir.join("scan.sh");
    std::fs::write(
        &scanner,
        "#!/bin/sh\nif grep -q EICAR; then exit 1; fi\nexit 0\n",
    )
    .unwrap();
    std::fs::set_permissions(&scanner, std::fs::Permissions::from_mode(0o755)).unwrap();
    let files = Files::memory(1024 * 1024).with_scan(Some(scanner.to_str().unwrap()));
    let clean = upload(&t, &files, who::BOB, 1, "note.txt", &[b"a note"]).await;
    assert!(clean.is_ok(), "{clean:?}");
    let bad = upload(&t, &files, who::BOB, 1, "x.txt", &[b"xx EIC", b"AR yy"]).await;
    assert_eq!(bad.unwrap_err().code, "file.refused_by_scan");
    let broken = Files::memory(1024 * 1024).with_scan(Some("/nonexistent/scanner --stdin"));
    let refused = upload(&t, &broken, who::BOB, 1, "note.txt", &[b"a note"]).await;
    assert_eq!(refused.unwrap_err().code, "file.scan_failed");
    let _ = std::fs::remove_dir_all(&dir);
}
