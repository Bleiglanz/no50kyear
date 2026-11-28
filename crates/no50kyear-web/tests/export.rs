// SPDX-License-Identifier: MIT OR Apache-2.0

//! Export of a view through the router, against PostgreSQL: the file has
//! what the visitor reads in the view, in the order and with the filter of
//! the address, and nothing else.
//!
//! The workspace (id 4) is created through the pages by Olga. Alice is
//! editor, Bob viewer, Carol no member.

mod common;

use axum::http::StatusCode;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS};
use common::*;

const VIEW: &str = "/w/4/a/lab/t/items/v/all";
const EXPORT: &str = "/w/4/a/lab/t/items/v/all/export";

async fn lab(site: &Site) {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Items").await;
    for (name, ty) in [
        ("Name", "text"),
        ("Notes", "text"),
        ("Stock", "number"),
        ("Since", "date"),
        ("Active", "bool"),
        ("Owner", "user"),
    ] {
        olga.post(
            site,
            "/w/4/a/lab/t/items/fields",
            &format!("name={name}&type={ty}"),
        )
        .await;
    }
    let limited = olga
        .patch(
            site,
            "/w/4/a/lab/t/items/fields/notes",
            "name=Notes&internal_name=notes&type=text&searchable=1&read_limit=1&read.editor=1",
        )
        .await;
    assert_eq!(limited.status, StatusCode::NO_CONTENT, "{}", limited.body);
    site.t
        .owner_sql(
            "INSERT INTO meta.membership \
             SELECT 4, id, CASE email WHEN 'alice@example.org' THEN 'editor' ELSE 'viewer' END \
             FROM meta.usr WHERE email IN ('alice@example.org', 'bob@example.org')",
        )
        .await;
    let alice = no50kyear_catalog::testing::scalar_text(
        &site.t,
        "SELECT id::text FROM meta.usr WHERE email = 'alice@example.org'",
    )
    .await;
    for (name, notes, stock, since, active, owner) in [
        (
            "Hex+bolt%2C+%22M8%22",
            "rusty+secret",
            "12.50",
            "2026-03-02",
            "true",
            alice.as_str(),
        ),
        ("Hex+nut", "shiny", "1234567.125", "", "false", ""),
        ("%3DSUM%28A1%29", "", "", "2025-12-31", "", ""),
    ] {
        let made = olga
            .post(
                site,
                "/w/4/a/lab/t/items/records?view=all",
                &format!(
                    "_form=1&back=&f.name={name}&f.notes={notes}&f.stock={stock}&f.since={since}&f.active={active}&f.owner={owner}"
                ),
            )
            .await;
        assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    }
}

#[tokio::test]
async fn a_view_is_exported_as_the_visitor_reads_it() {
    let site = site().await;
    lab(&site).await;
    let mut alice = Browser::of(&site, "alice").await;
    let mut bob = Browser::of(&site, "bob").await;

    // The view offers the three formats, with its state in their addresses.
    let page = alice.get(&site, &format!("{VIEW}?sort=-name&q=hex")).await;
    for format in ["csv", "xlsx", "json"] {
        assert!(
            page.body.contains(&format!(
                "href=\"{EXPORT}?sort=-name&amp;q=hex&amp;format={format}\""
            )),
            "{format}: {}",
            page.body
        );
    }
    assert!(
        alice
            .get(&site, VIEW)
            .await
            .body
            .contains(&format!("href=\"{EXPORT}?format=csv\""))
    );

    // CSV: every record, values that read back, a formula disarmed.
    let csv = alice.get(&site, &format!("{EXPORT}?format=csv")).await;
    assert_eq!(csv.status, StatusCode::OK, "{}", csv.body);
    assert_eq!(csv.header(CONTENT_TYPE), "text/csv; charset=utf-8");
    assert_eq!(
        csv.header(CONTENT_DISPOSITION),
        "attachment; filename=\"items-all.csv\""
    );
    assert_eq!(csv.header(X_CONTENT_TYPE_OPTIONS), "nosniff");
    assert_eq!(
        csv.body,
        "\u{feff}id,Name,Notes,Stock,Since,Active,Owner\n\
         1,\"Hex bolt, \"\"M8\"\"\",rusty secret,12.50,2026-03-02,true,alice@example.org\n\
         2,Hex nut,shiny,1234567.125,,false,\n\
         3,'=SUM(A1),,,2025-12-31,,\n"
    );
    // The order, the search and a filter of the address hold in the file.
    let csv = alice
        .get(&site, &format!("{EXPORT}?sort=-name&q=hex&format=csv"))
        .await;
    let ids: Vec<&str> = csv.body.lines().skip(1).map(|line| &line[..1]).collect();
    assert_eq!(ids, ["2", "1"]);

    // JSON: by internal names, numbers with every digit, nothing as null.
    let json = alice.get(&site, &format!("{EXPORT}?format=json")).await;
    assert_eq!(json.header(CONTENT_TYPE), "application/json");
    assert!(
        json.body.contains("\"stock\": 1234567.125"),
        "{}",
        json.body
    );
    let read: serde_json::Value = serde_json::from_str(&json.body).unwrap();
    assert_eq!(read.as_array().unwrap().len(), 3);
    assert_eq!(read[0]["name"], "Hex bolt, \"M8\"");
    assert_eq!(read[0]["owner"], "alice@example.org");
    assert_eq!(read[0]["active"], true);
    assert_eq!(read[2]["name"], "=SUM(A1)");
    assert_eq!(read[2]["stock"], serde_json::Value::Null);

    // XLSX: a workbook.
    let xlsx = alice.get(&site, &format!("{EXPORT}?format=xlsx")).await;
    assert_eq!(xlsx.status, StatusCode::OK);
    assert!(xlsx.header(CONTENT_TYPE).contains("spreadsheetml"));
    assert_eq!(
        xlsx.header(CONTENT_DISPOSITION),
        "attachment; filename=\"items-all.xlsx\""
    );
    assert!(xlsx.body.starts_with("PK"));

    // Bob does not read the notes: they are not in his file, in any format.
    for format in ["csv", "json", "xlsx"] {
        let file = bob.get(&site, &format!("{EXPORT}?format={format}")).await;
        assert_eq!(file.status, StatusCode::OK, "{format}");
        assert!(
            !file.body.contains("rusty")
                && !file.body.contains("Notes")
                && !file.body.contains("notes"),
            "{format}"
        );
    }
    let csv = bob.get(&site, &format!("{EXPORT}?format=csv")).await;
    assert!(
        csv.body
            .starts_with("\u{feff}id,Name,Stock,Since,Active,Owner\n1,"),
        "{}",
        csv.body
    );
    // Nor does he find by them.
    let csv = bob
        .get(&site, &format!("{EXPORT}?q=rusty&format=csv"))
        .await;
    assert_eq!(csv.body.lines().count(), 1);

    // What is not a format, and who is no member.
    for bad in ["", "format=pdf"] {
        assert_eq!(
            alice.get(&site, &format!("{EXPORT}?{bad}")).await.status,
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(
        carol
            .get(&site, &format!("{EXPORT}?format=csv"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    // Every export that was made is in the audit log, with who made it.
    assert_eq!(
        no50kyear_catalog::testing::scalar_text(
            &site.t,
            "SELECT string_agg(u.display_name || ':' || (a.detail->>'format') || ':' || (a.detail->>'records'), ' ' ORDER BY a.id) \
             FROM meta.audit_log a JOIN meta.usr u ON u.id = a.actor WHERE a.action = 'records.exported'"
        )
        .await,
        "Alice:csv:3 Alice:csv:2 Alice:json:3 Alice:xlsx:3 Bob:csv:3 Bob:json:3 Bob:xlsx:3 Bob:csv:3 Bob:csv:0"
    );
}

/// Runs the export jobs there are, as a worker would.
async fn work(site: &Site) {
    use std::time::Duration;
    let registry = no50kyear_jobs::Registry::new().register(
        no50kyear_web::view::export::EXPORT_JOB,
        no50kyear_web::view::export::job(
            site.files.clone(),
            no50kyear_catalog::CatalogCache::new(),
        ),
    );
    let options = no50kyear_jobs::Options {
        concurrency: 2,
        per_workspace: 2,
        poll: Duration::from_millis(50),
        timeout: Duration::from_secs(300),
        lease: Duration::from_secs(600),
        backoff_base: 0.02,
        backoff_max: 0.1,
        grace: Duration::from_secs(1),
        unknown_after: Duration::from_secs(24 * 3600),
    };
    let worker = no50kyear_jobs::Worker::new(site.t.db.clone(), registry, options);
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(worker.run(stopped));
    for _ in 0..6_000 {
        let open = site
            .t
            .count("SELECT count(*) FROM meta.job WHERE kind = 'records.export' AND state NOT IN ('done', 'dead', 'failed')")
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
async fn a_view_with_many_records_is_exported_by_a_job_and_offered_when_done() {
    let relaxed = no50kyear_auth::Settings {
        account_burst: 1000,
        client_burst: 1000,
        ..no50kyear_auth::Settings::default()
    };
    let site = site_storing(
        relaxed,
        no50kyear_core::config::SecureCookies::Auto,
        8 * 1024 * 1024,
    )
    .await;
    lab(&site).await;
    // More records than a request writes into a file.
    let many = no50kyear_records::export::EXPORT_DIRECT_MAX as i64 + 100;
    let columns = no50kyear_catalog::testing::scalar_text(
        &site.t,
        "SELECT t.physical_name || ' ' || string_agg(f.physical_column, ' ' ORDER BY f.internal_name) \
         FROM meta.tbl t JOIN meta.field f ON f.tbl_id = t.id \
         WHERE t.workspace_id = 4 AND t.internal_name = 'items' AND f.internal_name IN ('name', 'notes') GROUP BY t.physical_name",
    )
    .await;
    let columns: Vec<&str> = columns.split(' ').collect();
    site.t
        .owner_sql(&format!(
            "INSERT INTO ws_4.{} (created_by, {}, {}) \
             SELECT (SELECT id FROM meta.usr WHERE email = 'olga@example.org'), 'Bulk ' || g, 'hidden ' || g \
             FROM generate_series(1, {many}) g",
            columns[0], columns[1], columns[2]
        ))
        .await;

    // Bob, who does not read the notes, asks for the file: a page offers to have it written.
    let mut bob = Browser::of(&site, "bob").await;
    let offered = bob
        .get(&site, &format!("{EXPORT}?sort=-name&format=csv"))
        .await;
    assert_eq!(offered.status, StatusCode::OK, "{}", offered.body);
    assert!(
        offered.body.contains("id=\"nx-export-start\"")
            && offered
                .body
                .contains("action=\"/w/4/a/lab/t/items/v/all/export?sort=-name&amp;format=csv\""),
        "{}",
        offered.body
    );
    // Narrowed, the view is a file at once, as before.
    let direct = bob.get(&site, &format!("{EXPORT}?q=hex&format=csv")).await;
    assert_eq!(direct.header("content-type"), "text/csv; charset=utf-8");

    let mut bob_htmx = bob.htmx(&site, None).await;
    let started = bob_htmx
        .post(&site, &format!("{EXPORT}?sort=-name&format=csv"), "")
        .await;
    assert_eq!(started.status, StatusCode::NO_CONTENT, "{}", started.body);
    let run = started.header("hx-redirect").to_string();
    assert!(
        run.starts_with("/w/4/a/lab/t/items/v/all/export/run/"),
        "{run}"
    );
    let waiting = bob.get(&site, &run).await;
    assert!(
        waiting.body.contains("data-state=\"queued\"")
            && waiting.body.contains("hx-trigger=\"every 2s\""),
        "{}",
        waiting.body
    );

    work(&site).await;

    let done = bob.get(&site, &run).await;
    assert!(
        done.body.contains("data-state=\"done\"")
            && !done.body.contains("hx-trigger=\"every 2s\"")
            && done.body.contains("The file is ready: 20,103 records."),
        "{}",
        done.body
    );
    let at = done.body.find("class=\"nx-export-file\" href=\"").unwrap() + 29;
    let link = &done.body[at..at + done.body[at..].find('"').unwrap()];
    assert!(link.ends_with("/items-all.csv"), "{link}");
    let file = bob.get(&site, link).await;
    assert_eq!(file.status, StatusCode::OK);
    let lines: Vec<&str> = file.body.lines().collect();
    assert_eq!(lines.len() as i64, 1 + 3 + many);
    // In the order that was asked for, with the columns Bob reads: no notes.
    assert_eq!(
        lines[0].trim_start_matches('\u{feff}'),
        "id,Name,Stock,Since,Active,Owner"
    );
    assert!(lines[2].contains(",Hex nut,"), "{}", lines[2]);
    assert!(!file.body.contains("hidden"));
    assert_eq!(
        no50kyear_catalog::testing::scalar_text(
            &site.t,
            "SELECT u.email || ' ' || (a.detail ->> 'records') FROM meta.audit_log a JOIN meta.usr u ON u.id = a.actor \
             WHERE a.action = 'records.exported' AND (a.detail ->> 'records')::int > 100"
        )
        .await,
        "bob@example.org 20103"
    );

    // The run and its file are for whoever started it.
    let mut alice = Browser::of(&site, "alice").await;
    assert_eq!(alice.get(&site, &run).await.status, StatusCode::NOT_FOUND);
    assert_eq!(alice.get(&site, link).await.status, StatusCode::NOT_FOUND);
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(carol.get(&site, &run).await.status, StatusCode::NOT_FOUND);
    assert_eq!(carol.get(&site, link).await.status, StatusCode::NOT_FOUND);

    // Run again, the job writes no second file.
    let files = site.t.count("SELECT count(*) FROM meta.document").await;
    site.t
        .owner_sql("UPDATE meta.job SET state = 'queued', finished_at = NULL WHERE kind = 'records.export'")
        .await;
    work(&site).await;
    assert_eq!(
        site.t.count("SELECT count(*) FROM meta.document").await,
        files
    );
}
