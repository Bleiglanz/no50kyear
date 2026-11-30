// SPDX-License-Identifier: MIT OR Apache-2.0

//! The job list of a workspace through the router, against PostgreSQL.
//!
//! Workspace 1 of the sample data: Alice is its administrator, Bob a
//! viewer. Carol administers workspace 3, which has a job of its own.

mod common;

use axum::http::StatusCode;
use common::*;
use no50kyear_catalog::testing::scalar_text;

#[tokio::test]
async fn administrators_see_the_jobs_of_their_workspace_and_retry_those_that_gave_up() {
    let site = site().await;
    site.t
        .owner_sql(
            "INSERT INTO meta.job (workspace_id, kind, state, attempts, last_error, finished_at, created_by) VALUES \
             (1, 'import.csv', 'dead', 5, 'line 7: not a number', now(), '00000000-0000-7000-8000-00000000000a'), \
             (1, 'export.xlsx', 'done', 1, NULL, now(), '00000000-0000-7000-8000-00000000000b'), \
             (1, 'mail.send', 'failed', 1, 'no mail server is configured', now(), NULL), \
             (1, 'structure.followups', 'queued', 0, NULL, NULL, '00000000-0000-7000-8000-00000000000a'), \
             (3, 'import.csv', 'dead', 5, 'a secret of workspace 3', now(), NULL)",
        )
        .await;
    let mut alice = Browser::of(&site, "alice").await;
    let page = alice.get(&site, "/w/1/jobs").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("<h1>Background jobs</h1>"));
    // The four jobs of this workspace, those that need attention before the finished one.
    let order: Vec<usize> = [
        "data-job=\"4\"",
        "data-job=\"3\"",
        "data-job=\"1\"",
        "data-job=\"2\"",
    ]
    .iter()
    .map(|j| {
        page.body
            .find(j)
            .unwrap_or_else(|| panic!("{j} is missing"))
    })
    .collect();
    assert!(order.windows(2).all(|p| p[0] < p[1]), "{order:?}");
    assert!(
        !page.body.contains("data-job=\"5\"") && !page.body.contains("a secret of workspace 3")
    );
    assert!(page.body.contains("<span class=\"nx-tag\">gave up</span>"));
    assert!(
        page.body
            .contains("<span class=\"nx-field-error\">line 7: not a number</span>")
    );
    assert!(
        page.body.contains("<span class=\"nx-note\">Alice</span>")
            && page.body.contains("<span class=\"nx-note\">Bob</span>")
    );
    // Only what failed or gave up can be tried again; only what waits
    // can be taken out of the queue.
    assert_eq!(page.body.matches("hx-post=\"/w/1/jobs/").count(), 3);
    assert!(page.body.contains("hx-post=\"/w/1/jobs/4/cancel\""));
    assert!(
        page.body.contains("hx-post=\"/w/1/jobs/1\"")
            && page.body.contains("hx-post=\"/w/1/jobs/3\"")
    );
    // The link in the navigation is there for administrators.
    assert!(
        page.body
            .contains("<a class=\"nx-apps-settings\" href=\"/w/1/jobs\">Background jobs</a>")
    );

    let one = alice.get(&site, "/w/1/jobs/1").await;
    assert_eq!(one.status, StatusCode::OK);
    assert!(one.body.contains("import.csv") && one.body.contains("<dd>5 / 5</dd>"));
    assert!(
        one.body
            .contains("<dd class=\"nx-field-error\">line 7: not a number</dd>")
    );
    // A job of another workspace is not there, under any address.
    for path in [
        "/w/1/jobs/5",
        "/w/1/jobs/99",
        "/w/1/jobs/x",
        "/w/3/jobs",
        "/w/3/jobs/5",
    ] {
        assert_eq!(
            alice.get(&site, path).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }

    // Tried again: in line, counted from zero; its error stays until it runs.
    let mut like_htmx = alice.htmx(&site, None).await;
    let answer = like_htmx.post(&site, "/w/1/jobs/1", "").await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    assert_eq!(answer.header("hx-redirect"), "/w/1/jobs");
    assert_eq!(
        scalar_text(&site.t, "SELECT state || '/' || attempts || '/' || (finished_at IS NULL) FROM meta.job WHERE id = 1").await,
        "queued/0/true"
    );
    // Not a job that waits, runs or is done; not one of another workspace.
    for (job, status) in [
        (1, StatusCode::CONFLICT),
        (2, StatusCode::CONFLICT),
        (4, StatusCode::CONFLICT),
        (5, StatusCode::NOT_FOUND),
        (99, StatusCode::NOT_FOUND),
    ] {
        let answer = like_htmx.post(&site, &format!("/w/1/jobs/{job}"), "").await;
        assert_eq!(answer.status, status, "job {job}");
    }
    assert_eq!(
        like_htmx.post(&site, "/w/3/jobs/5", "").await.status,
        StatusCode::NOT_FOUND
    );

    // The viewer: neither the list, nor a job, nor a retry.
    let mut bob = Browser::of(&site, "bob").await;
    assert_eq!(
        bob.get(&site, "/w/1/jobs").await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        bob.get(&site, "/w/1/jobs/3").await.status,
        StatusCode::FORBIDDEN
    );
    assert!(!bob.get(&site, "/w/1").await.body.contains("/w/1/jobs"));
    let mut bob = bob.htmx(&site, None).await;
    assert_eq!(
        bob.post(&site, "/w/1/jobs/3", "").await.status,
        StatusCode::FORBIDDEN
    );
    // Carol sees her workspace's job and nothing of workspace 1.
    let mut carol = Browser::of(&site, "carol").await;
    assert!(
        carol
            .get(&site, "/w/3/jobs")
            .await
            .body
            .contains("a secret of workspace 3")
    );
    assert_eq!(
        carol.get(&site, "/w/1/jobs").await.status,
        StatusCode::NOT_FOUND
    );
    let mut carol = carol.htmx(&site, None).await;
    assert_eq!(
        carol.post(&site, "/w/1/jobs/3", "").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(state, ',' ORDER BY id) FROM meta.job"
        )
        .await,
        "queued,done,failed,queued,dead"
    );
}

#[tokio::test]
async fn the_monitor_counts_jobs_by_state_and_takes_one_out_of_the_queue() {
    let site = site().await;
    site.t
        .owner_sql(
            "INSERT INTO meta.job (workspace_id, kind, state, attempts, last_error, finished_at) VALUES \
             (1, 'mail.send', 'queued', 0, NULL, NULL), (1, 'mail.send', 'queued', 0, NULL, NULL), \
             (1, 'records.print', 'running', 1, NULL, NULL), (1, 'import.csv', 'dead', 5, 'x', now()), \
             (1, 'export.xlsx', 'done', 1, NULL, now()), (3, 'mail.send', 'queued', 0, NULL, NULL)",
        )
        .await;
    let mut alice = Browser::of(&site, "alice").await;
    let page = alice.get(&site, "/w/1/jobs").await;
    for (state, n) in [
        ("queued", 2),
        ("running", 1),
        ("failed", 0),
        ("dead", 1),
        ("done", 1),
    ] {
        let at = page
            .body
            .find(&format!("data-state=\"{state}\""))
            .unwrap_or_else(|| panic!("{state}"));
        assert!(
            page.body[at..].contains(&format!("<span class=\"nx-count\">{n}</span>")),
            "{state} {n}"
        );
    }
    // By state.
    let queued = alice.get(&site, "/w/1/jobs?state=queued").await;
    assert_eq!(queued.body.matches("class=\"nx-row\" data-job=").count(), 2);
    assert!(!queued.body.contains("data-job=\"3\""));

    // Taken out of the queue: dead, said so, written down, and it can be tried again.
    let mut like_htmx = alice.htmx(&site, None).await;
    let answer = like_htmx.post(&site, "/w/1/jobs/1/cancel", "").await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT, "{}", answer.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT state || '/' || last_error FROM meta.job WHERE id = 1"
        )
        .await,
        "dead/cancelled"
    );
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.audit_log WHERE action = 'job.cancelled' AND detail->>'job' = '1'")
            .await,
        1
    );
    let one = alice.get(&site, "/w/1/jobs/1").await;
    assert!(
        one.body
            .contains("taken out of the queue by an administrator"),
        "{}",
        one.body
    );
    // Not one that runs, is done or is gone; not one of another workspace.
    for (job, status) in [
        (1, StatusCode::CONFLICT),
        (3, StatusCode::CONFLICT),
        (5, StatusCode::CONFLICT),
        (6, StatusCode::NOT_FOUND),
    ] {
        let answer = like_htmx
            .post(&site, &format!("/w/1/jobs/{job}/cancel"), "")
            .await;
        assert_eq!(answer.status, status, "job {job}");
    }
    // Not for a viewer.
    let mut bob = Browser::of(&site, "bob").await;
    let mut bob = bob.htmx(&site, None).await;
    assert_eq!(
        bob.post(&site, "/w/1/jobs/2/cancel", "").await.status,
        StatusCode::FORBIDDEN
    );
}
