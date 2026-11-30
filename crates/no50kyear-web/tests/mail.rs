// SPDX-License-Identifier: MIT OR Apache-2.0

//! Mail as a service (plan 6.5a): the page of the mail server with its
//! test mail, the sender of a workspace's mails, and mails that wait in the
//! queue for the hourly limit — against the SMTP sink of the harness.

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use common::*;
use no50kyear_auth::{Mailer, Outgoing};
use no50kyear_catalog::testing::scalar_text;
use no50kyear_jobs::mail::{MAIL_JOB, enqueue, job};
use no50kyear_jobs::{Options, Registry, Worker};

fn mail_config(port: u16) -> no50kyear_core::config::Mail {
    no50kyear_core::config::Mail {
        host: "127.0.0.1".into(),
        port,
        security: no50kyear_core::config::MailSecurity::Off,
        login: None,
        from: "no-reply@example.org".into(),
        per_hour: 1,
    }
}

#[tokio::test]
async fn the_mail_server_is_tried_from_its_page() {
    let sink = smtp_sink().await;
    let site = site_mailing(sink.port).await;
    with_administrators(&site).await;
    let mut root = Browser::of(&site, "root").await;
    let page = root.get(&site, "/admin/mail").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains(&format!(
            "127.0.0.1:{} (no TLS), from no-reply@example.org",
            sink.port
        )),
        "{}",
        page.body
    );
    let mut root = root.htmx(&site, None).await;
    let sent = root
        .post(&site, "/admin/mail", "to=gina%40example.org")
        .await;
    assert!(
        sent.body
            .contains("The server took the test mail to gina@example.org"),
        "{}",
        sent.body
    );
    let mails = sink.mails();
    assert_eq!(mails.len(), 1);
    assert!(mails[0].contains("To: <gina@example.org>"), "{}", mails[0]);
    // What the server says when it refuses is shown.
    let refused = root.post(&site, "/admin/mail", "to=not+an+address").await;
    assert!(
        refused.body.contains("could not be sent") && refused.body.contains("recipient"),
        "{}",
        refused.body
    );

    // Not for an administrator of a workspace only.
    let mut olga = Browser::of(&site, "olga").await;
    assert_eq!(
        olga.get(&site, "/admin/mail").await.status,
        StatusCode::FORBIDDEN
    );
    let mut olga = olga.htmx(&site, None).await;
    assert_eq!(
        olga.post(&site, "/admin/mail", "to=x%40example.org")
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(sink.mails().len(), 1);
}

#[tokio::test]
async fn without_a_mail_server_the_page_says_so() {
    let site = site().await;
    with_administrators(&site).await;
    let mut root = Browser::of(&site, "root").await;
    let page = root.get(&site, "/admin/mail").await;
    assert!(
        page.body.contains("No mail server is configured"),
        "{}",
        page.body
    );
    assert!(!page.body.contains("name=\"to\""));
}

#[tokio::test]
async fn mails_wait_in_the_queue_and_keep_to_the_hourly_limit() {
    let sink = smtp_sink().await;
    let site = site_mailing(sink.port).await;
    with_administrators(&site).await;
    let mut olga = Browser::of(&site, "olga").await;
    let mut olga = olga.htmx(&site, None).await;
    olga.post(&site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;

    // The sender of the workspace's mails.
    let wrong = olga
        .patch(&site, "/w/4/settings/mail", "mail_reply_to=nowhere")
        .await;
    assert_eq!(wrong.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        wrong.body.contains("This is not an e-mail address."),
        "{}",
        wrong.body
    );
    let set = olga
        .patch(
            &site,
            "/w/4/settings/mail",
            "mail_sender_name=Lager+S%C3%BCd&mail_reply_to=lager%40example.org",
        )
        .await;
    assert!(set.status.is_success(), "{}", set.body);
    let settings = olga.get(&site, "/w/4/settings").await;
    assert!(
        settings.body.contains("value=\"lager@example.org\""),
        "{}",
        settings.body
    );
    // Changing the workspace's name keeps them.
    let renamed = olga
        .patch(
            &site,
            "/w/4/settings",
            "name=Lab+2&internal_name=lab&main_locale=en",
        )
        .await;
    assert!(renamed.status.is_success(), "{}", renamed.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT settings->>'mail_sender_name' FROM meta.workspace WHERE id = 4"
        )
        .await,
        "Lager Süd"
    );

    // Two mails in one transaction: nothing goes before it commits.
    let mut tx = site.t.db.owner().begin().await.unwrap();
    for to in ["anna@example.org", "ben@example.org"] {
        enqueue(
            &mut tx,
            4,
            &Outgoing {
                to: to.into(),
                subject: "Low stock".into(),
                text: "Bolt".into(),
                html: Some("<p>Bolt</p>".into()),
                ..Outgoing::default()
            },
        )
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();

    // A worker with a limit of one mail an hour.
    let mailer =
        Arc::new(Mailer::new(&mail_config(sink.port), "https://data.example.org").unwrap());
    let worker = Worker::new(
        site.t.db.clone(),
        Registry::new().register(MAIL_JOB, job(Some(mailer), 1)),
        Options {
            poll: Duration::from_millis(20),
            backoff_base: 600.0,
            ..Options::default()
        },
    );
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(worker.run(stopped));
    let waiting = || {
        site.t.count(
            "SELECT count(*) FROM meta.job WHERE kind = 'mail.send' AND state = 'queued' \
             AND last_error LIKE '%mail.per_hour%'",
        )
    };
    for _ in 0..500 {
        if sink.mails().len() == 1 && waiting().await == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    stop.send(true).unwrap();
    running.await.unwrap().unwrap();
    let mails = sink.mails();
    assert_eq!(mails.len(), 1, "one mail in the hour");
    assert_eq!(waiting().await, 1, "the other waits");
    let mail = &mails[0];
    // The instance's address, the workspace's name and reply-to; both parts.
    assert!(mail.contains(" <no-reply@example.org>\r\n"), "{mail}");
    assert!(mail.contains("From: =?UTF-8?B?"), "{mail}");
    assert!(mail.contains("Reply-To: <lager@example.org>"), "{mail}");
    assert!(mail.contains("multipart/alternative"), "{mail}");
}

#[tokio::test]
async fn without_a_mail_server_a_mail_fails_at_once() {
    let site = site().await;
    with_administrators(&site).await;
    let mut olga = Browser::of(&site, "olga").await;
    let mut olga = olga.htmx(&site, None).await;
    olga.post(&site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    let mut conn = site.t.db.owner().acquire().await.unwrap();
    enqueue(
        &mut conn,
        4,
        &Outgoing {
            to: "anna@example.org".into(),
            subject: "Low stock".into(),
            text: "Bolt".into(),
            ..Outgoing::default()
        },
    )
    .await
    .unwrap();
    drop(conn);
    let worker = Worker::new(
        site.t.db.clone(),
        Registry::new().register(MAIL_JOB, job(None, 500)),
        Options {
            poll: Duration::from_millis(20),
            ..Options::default()
        },
    );
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(worker.run(stopped));
    let failed = || {
        site.t.count(
            "SELECT count(*) FROM meta.job WHERE kind = 'mail.send' AND state = 'failed' \
             AND last_error = 'no mail server is configured'",
        )
    };
    for _ in 0..500 {
        if failed().await == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    stop.send(true).unwrap();
    running.await.unwrap().unwrap();
    assert_eq!(failed().await, 1);
}
