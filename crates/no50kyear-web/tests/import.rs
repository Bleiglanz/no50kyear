// SPDX-License-Identifier: MIT OR Apache-2.0

//! Import through the router, against PostgreSQL: a file is uploaded,
//! mapped, checked and imported, and every row is treated as if the
//! visitor had typed it.
//!
//! The workspace (id 4) is created through the pages by Olga. Alice is
//! editor, Bob viewer, Carol no member.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use no50kyear_catalog::testing::scalar_text;

const IMPORT: &str = "/w/4/a/lab/t/items/import";

async fn lab(site: &Site) {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Kinds").await;
    olga.post(site, "/w/4/a/lab/t/kinds/fields", "name=Name&type=text")
        .await;
    olga.post(site, "/w/4/a/lab/tables", "name=Items").await;
    for (name, more) in [
        ("Name", "type=text"),
        ("Code", "type=text"),
        ("Stock", "type=number"),
        ("Since", "type=date"),
        ("Active", "type=bool"),
        ("Kind", "type=link_one&target=kinds"),
        ("Secret", "type=text"),
    ] {
        let made = olga
            .post(
                site,
                "/w/4/a/lab/t/items/fields",
                &format!("name={name}&{more}"),
            )
            .await;
        assert_eq!(made.status, StatusCode::NO_CONTENT, "{name}: {}", made.body);
    }
    // The code is unique; the secret is written by administrators only.
    for (field, settings) in [
        (
            "code",
            "name=Code&internal_name=code&type=text&unique=1&searchable=1",
        ),
        (
            "secret",
            "name=Secret&internal_name=secret&type=text&write_limit=1",
        ),
    ] {
        let changed = olga
            .patch(
                site,
                &format!("/w/4/a/lab/t/items/fields/{field}"),
                settings,
            )
            .await;
        assert_eq!(
            changed.status,
            StatusCode::NO_CONTENT,
            "{field}: {}",
            changed.body
        );
    }
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    site.t
        .owner_sql(
            "INSERT INTO meta.membership \
             SELECT 4, id, CASE email WHEN 'alice@example.org' THEN 'editor' ELSE 'viewer' END \
             FROM meta.usr WHERE email IN ('alice@example.org', 'bob@example.org')",
        )
        .await;
    for kind in ["Screws", "Nuts"] {
        olga.post(
            site,
            "/w/4/a/lab/t/kinds/records?view=all",
            &format!("_form=1&back=&f.name={kind}"),
        )
        .await;
    }
    olga.post(
        site,
        "/w/4/a/lab/t/items/records?view=all",
        "_form=1&back=&f.name=Old+bolt&f.code=B-1&f.stock=5&f.secret=keep",
    )
    .await;
}

/// Uploads a file as the page's script does and gives the number of its document.
async fn upload(site: &Site, as_htmx: &Browser, name: &str, content: &str) -> String {
    let made = as_htmx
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
    let at = made.body.find("data-doc=\"").unwrap() + 10;
    made.body[at..at + made.body[at..].find('"').unwrap()].to_string()
}

async fn items(site: &Site) -> String {
    scalar_text(
        &site.t,
        "SELECT coalesce(string_agg(concat_ws('|', i.name, i.code, i.stock, i.since, i.active, k.name, i.secret), ' / ' ORDER BY i.id), '') \
         FROM ws_4_v.items i LEFT JOIN ws_4_v.kinds k ON k.id = i.kind",
    )
    .await
}

fn count(body: &str, what: &str) -> String {
    let at = body
        .find(&format!("data-count=\"{what}\">"))
        .unwrap_or_else(|| panic!("no count of {what}: {body}"));
    let rest = &body[at..];
    let from = rest.find(": ").unwrap() + 2;
    rest[from..from + rest[from..].find('<').unwrap()].to_string()
}

#[tokio::test]
async fn a_file_is_mapped_checked_and_imported_row_by_row() {
    let site = site().await;
    lab(&site).await;
    let mut alice = Browser::of(&site, "alice").await;
    let as_alice = alice.htmx(&site, None).await;

    // The view leads to the import; its first step asks for a file.
    let view = alice.get(&site, "/w/4/a/lab/t/items/v/all").await;
    assert!(
        view.body
            .contains("<a class=\"nx-import\" href=\"/w/4/a/lab/t/items/import\">Import …</a>")
    );
    let page = alice.get(&site, IMPORT).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("<h1>Import into “Items”</h1>"));
    assert!(page.body.contains("data-upload=\"/w/4/files\"") && page.body.contains("name=\"doc\""));

    // A German file: semicolons, a comma in numbers, days first.
    let file = "Name;Code;Stock;Since;Active;Kind;Remark\n\
                Hex bolt;B-1;12,50;02.03.2026;ja;Screws;x\n\
                Hex nut;N-1;1.234,125;2026-01-31;nein;nuts;y\n\
                Washer;W-1;abc;31.02.2026;maybe;Springs;z\n\
                Spring;S-1;7;;;Nowhere;\n";
    let doc = upload(&site, &as_alice, "items.csv", file).await;

    // The second step: columns go to the fields of their names; the rest is left out.
    let page = alice.get(&site, &format!("{IMPORT}?doc={doc}")).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains("The file has 4 rows."));
    assert!(
        page.body
            .contains("<select name=\"map.0\" aria-label=\"Name\">")
    );
    assert!(
        page.body
            .contains("<option value=\"stock\" selected>Stock</option>")
    );
    assert!(page.body.contains("<td class=\"nx-note\">12,50</td>"));
    // The field she may not write is not on offer.
    assert!(!page.body.contains("<option value=\"secret\""));
    // The key can be the number of the record or the unique field.
    assert!(page.body.contains("<option value=\"code\">Code</option>"));

    // Checked as an upsert by code, read the German way: nothing is saved.
    let plan = format!(
        "doc={doc}&map.0=name&map.1=code&map.2=stock&map.3=since&map.4=active&map.5=kind&map.6=&mode=upsert&key=code&style=de"
    );
    let before = items(&site).await;
    assert_eq!(before, "Old bolt|B-1|5|keep");
    let checked = alice.get(&site, &format!("{IMPORT}?{plan}&run=dry")).await;
    assert_eq!(checked.status, StatusCode::OK, "{}", checked.body);
    assert!(
        checked
            .body
            .contains("What the import would do — nothing is saved yet")
    );
    assert_eq!(
        (
            count(&checked.body, "created"),
            count(&checked.body, "changed"),
            count(&checked.body, "unchanged"),
            count(&checked.body, "rejected"),
        ),
        (
            "1".to_string(),
            "1".to_string(),
            "0".to_string(),
            "2".to_string()
        )
    );
    // What is wrong is said by row and field.
    assert!(
        checked.body.contains("<li data-row=\"4\">Row 4:"),
        "{}",
        checked.body
    );
    for (field, text) in [
        ("stock", "This is not a number."),
        ("since", "This is not a date."),
        ("active", "This is neither yes nor no."),
        ("kind", "Kind: "),
    ] {
        assert!(
            checked.body.contains(&format!("<span data-f=\"{field}\">"))
                && checked.body.contains(text),
            "{field}: {}",
            checked.body
        );
    }
    // Row 5 names a kind there is not.
    assert!(
        checked
            .body
            .contains("<li data-row=\"5\">Row 5: <span data-f=\"kind\">"),
        "{}",
        checked.body
    );
    assert_eq!(items(&site).await, before);

    // Applied without "leave the rejected out": nothing happens, and it is said why.
    let token = checked.csrf();
    let refused = alice
        .post(&site, IMPORT, &format!("_csrf={token}&{plan}"))
        .await;
    assert_eq!(refused.status, StatusCode::OK, "{}", refused.body);
    assert!(!refused.body.contains("data-applied"));
    assert_eq!(items(&site).await, before);
    // With it: the two good rows, in one go. Her secret stays what it was.
    let applied = alice
        .post(&site, IMPORT, &format!("_csrf={token}&{plan}&skip=1"))
        .await;
    assert_eq!(applied.status, StatusCode::OK, "{}", applied.body);
    assert!(
        applied
            .body
            .contains("<section class=\"nx-import-report\" data-applied>"),
        "{}",
        applied.body
    );
    assert!(applied.body.contains("<h2>Imported</h2>"));
    assert_eq!(
        items(&site).await,
        "Hex bolt|B-1|12.50|2026-03-02|t|Screws|keep / Hex nut|N-1|1234.125|2026-01-31|f|Nuts"
    );
    // Each row is a change like any other: in the history, in her name.
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(h.op || ':' || u.display_name, ' ' ORDER BY h.seq) FROM ws_4.history h \
             JOIN meta.usr u ON u.id = h.\"by\" JOIN meta.tbl t ON t.id = h.tbl WHERE t.internal_name = 'items'"
        )
        .await,
        "insert:olga update:Alice insert:Alice"
    );

    // The same file again changes nothing.
    let again = alice.get(&site, &format!("{IMPORT}?{plan}&run=dry")).await;
    assert_eq!(count(&again.body, "unchanged"), "2");
    assert_eq!(count(&again.body, "created"), "0");
    assert!(!again.body.contains("id=\"nx-import-apply\""));

    // An export of the view is a file the import takes back: by record number.
    let exported = alice
        .get(&site, "/w/4/a/lab/t/items/v/all/export?format=csv")
        .await;
    let changed = exported.body.replace("Hex nut", "Hex nut M6");
    let doc = upload(&site, &as_alice, "export.csv", &changed).await;
    let page = alice.get(&site, &format!("{IMPORT}?doc={doc}")).await;
    assert!(
        page.body
            .contains("<option value=\"id\" selected>Record number (id)</option>")
    );
    let plan = format!(
        "doc={doc}&map.0=id&map.1=name&map.2=code&map.3=stock&map.4=since&map.5=active&map.6=kind&map.7=&mode=update&key=id&style=en"
    );
    let checked = alice.get(&site, &format!("{IMPORT}?{plan}&run=dry")).await;
    assert_eq!(
        (
            count(&checked.body, "changed"),
            count(&checked.body, "unchanged"),
            count(&checked.body, "rejected")
        ),
        ("1".to_string(), "1".to_string(), "0".to_string()),
        "{}",
        checked.body
    );
    let applied = alice
        .post(&site, IMPORT, &format!("_csrf={}&{plan}", checked.csrf()))
        .await;
    assert!(applied.body.contains("data-applied"), "{}", applied.body);
    assert!(items(&site).await.contains("Hex nut M6|N-1|1234.125"));

    // A plan that does not hold together is said, not run.
    for (plan, text) in [
        (
            format!("doc={doc}&map.0=&map.1=&mode=append&run=dry"),
            "No column goes into a field.",
        ),
        (
            format!("doc={doc}&map.1=name&map.2=name&mode=append&run=dry"),
            "Two columns go into the same field.",
        ),
        (
            format!("doc={doc}&map.1=name&mode=update&run=dry"),
            "say what a row finds its record by",
        ),
        (
            format!("doc={doc}&map.1=name&mode=update&key=code&run=dry"),
            "is left out",
        ),
        (
            format!("doc={doc}&map.1=secret&mode=append&run=dry"),
            "does not fit the file or the table",
        ),
    ] {
        let page = alice.get(&site, &format!("{IMPORT}?{plan}")).await;
        assert!(page.body.contains(text), "{plan}: {}", page.body);
    }
    // What is no table, and a file that is not hers.
    let doc = upload(&site, &as_alice, "picture.csv", "\u{0}\u{1}").await;
    let page = alice.get(&site, &format!("{IMPORT}?doc={doc}")).await;
    assert!(
        page.body.contains("cannot be read as a table"),
        "{}",
        page.body
    );
    let mut bob = Browser::of(&site, "bob").await;
    let as_bob = bob.htmx(&site, None).await;
    let his = upload(&site, &as_bob, "his.csv", "Name\nFrom Bob\n").await;
    let page = alice.get(&site, &format!("{IMPORT}?doc={his}")).await;
    assert!(
        page.body.contains("This file does not exist."),
        "{}",
        page.body
    );

    // Bob may neither create nor change: there is no import for him, by page or by POST.
    assert_eq!(bob.get(&site, IMPORT).await.status, StatusCode::FORBIDDEN);
    let mut as_bob = as_bob;
    let tried = as_bob
        .post(&site, IMPORT, &format!("doc={his}&map.0=name&mode=append"))
        .await;
    assert_eq!(tried.status, StatusCode::FORBIDDEN);
    assert!(
        !bob.get(&site, "/w/4/a/lab/t/items/v/all")
            .await
            .body
            .contains("nx-import")
    );
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(carol.get(&site, IMPORT).await.status, StatusCode::NOT_FOUND);
    assert!(!items(&site).await.contains("From Bob"));
}

/// Runs the import jobs there are, as a worker would.
async fn work(site: &Site) {
    use std::time::Duration;
    let registry = no50kyear_jobs::Registry::new().register(
        no50kyear_web::import::IMPORT_JOB,
        no50kyear_web::import::job(site.files.clone(), no50kyear_catalog::CatalogCache::new()),
    );
    let options = no50kyear_jobs::Options {
        concurrency: 2,
        per_workspace: 2,
        poll: Duration::from_millis(50),
        timeout: Duration::from_secs(600),
        lease: Duration::from_secs(900),
        backoff_base: 0.02,
        backoff_max: 0.1,
        grace: Duration::from_secs(1),
        unknown_after: Duration::from_secs(24 * 3600),
    };
    let worker = no50kyear_jobs::Worker::new(site.t.db.clone(), registry, options);
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(worker.run(stopped));
    for _ in 0..12_000 {
        let open = site
            .t
            .count("SELECT count(*) FROM meta.job WHERE kind = 'records.import' AND state NOT IN ('done', 'dead', 'failed')")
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
async fn a_large_file_is_imported_by_a_job_that_says_how_far_it_is_and_what_it_refused() {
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
    let mut olga = Browser::of(&site, "olga").await;
    let as_htmx = olga.htmx(&site, None).await;
    // More rows than one request writes; three of them cannot be imported:
    // no number, a code that is taken, a kind that does not exist.
    let rows = no50kyear_records::import::ROWS_MAX + 500;
    let mut file = String::from("Name,Code,Stock,Kind\n");
    for n in 1..=rows {
        let (code, stock, kind) = match n {
            10 => (format!("C-{n}"), "many".to_string(), "Screws"),
            20 => ("C-1".to_string(), "1".to_string(), "Screws"),
            30 => (format!("C-{n}"), "1".to_string(), "Rivets"),
            _ => (
                format!("C-{n}"),
                (n % 50).to_string(),
                if n % 2 == 0 { "Nuts" } else { "Screws" },
            ),
        };
        file.push_str(&format!("Item {n},{code},{stock},{kind}\n"));
    }
    let doc = upload(&site, &as_htmx, "many.csv", &file).await;
    let plan =
        format!("doc={doc}&map.0=name&map.1=code&map.2=stock&map.3=kind&mode=append&key=&style=en");

    // The plan says that this one runs in the background; the check is of the first rows.
    let checked = olga.get(&site, &format!("{IMPORT}?{plan}&run=dry")).await;
    assert_eq!(checked.status, StatusCode::OK, "{}", checked.body);
    assert!(
        checked.body.contains("id=\"nx-import-large\""),
        "{}",
        checked.body
    );
    assert_eq!(count(&checked.body, "created"), "997");
    assert_eq!(count(&checked.body, "rejected"), "3");
    assert!(checked.body.contains("Start the import"));
    assert_eq!(site.t.count("SELECT count(*) FROM ws_4_v.items").await, 1);

    // Started only by whoever accepts that refused rows are left out.
    let mut olga_htmx = olga.htmx(&site, None).await;
    let refused = olga_htmx.post(&site, IMPORT, &plan).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    let started = olga_htmx
        .post(&site, IMPORT, &format!("{plan}&skip=1"))
        .await;
    assert_eq!(started.status, StatusCode::NO_CONTENT, "{}", started.body);
    let run = started.header("hx-redirect").to_string();
    assert!(run.starts_with("/w/4/a/lab/t/items/import/run/"), "{run}");
    assert_eq!(site.t.count("SELECT count(*) FROM ws_4_v.items").await, 1);

    // Waiting: the page asks again by itself.
    let waiting = olga.get(&site, &run).await;
    assert_eq!(waiting.status, StatusCode::OK, "{}", waiting.body);
    assert!(
        waiting.body.contains("data-state=\"queued\"")
            && waiting.body.contains("hx-trigger=\"every 2s\""),
        "{}",
        waiting.body
    );

    let before = std::time::Instant::now();
    work(&site).await;
    eprintln!("{rows} rows imported in {:?}", before.elapsed());

    let done = olga.get(&site, &run).await;
    assert!(
        done.body.contains("data-state=\"done\"") && !done.body.contains("hx-trigger=\"every 2s\""),
        "{}",
        done.body
    );
    assert_eq!(count(&done.body, "created"), "20,497");
    assert_eq!(count(&done.body, "rejected"), "3");
    assert!(
        done.body.contains("20,500 of 20,500 rows done."),
        "{}",
        done.body
    );
    // The refused rows by their number in the file, each with what is wrong.
    for (row, problem) in [("11", "Stock: "), ("21", "Code: "), ("31", "Kind: ")] {
        let at = done
            .body
            .find(&format!("<li data-row=\"{row}\">"))
            .unwrap_or_else(|| panic!("row {row}: {}", done.body));
        let item = &done.body[at..at + done.body[at..].find("</li>").unwrap()];
        assert!(item.contains(problem), "{item}");
    }
    assert_eq!(
        site.t.count("SELECT count(*) FROM ws_4_v.items").await,
        1 + rows as i64 - 3
    );
    // Linked by the label, written as Olga, with history like every record.
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT concat_ws('|', i.name, i.stock, k.name, u.email) FROM ws_4_v.items i \
             JOIN ws_4_v.kinds k ON k.id = i.kind JOIN meta.usr u ON u.id = i.created_by WHERE i.code = 'C-20500'"
        )
        .await,
        "Item 20500|0|Nuts|olga@example.org"
    );
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM ws_4.history WHERE op = 'insert'")
            .await,
        3 + rows as i64 - 3
    );

    // The run is for whoever started it.
    let mut alice = Browser::of(&site, "alice").await;
    assert_eq!(alice.get(&site, &run).await.status, StatusCode::NOT_FOUND);
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(carol.get(&site, &run).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        olga.get(&site, "/w/4/a/lab/t/kinds/import/run/1")
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // Run again (a worker that died before the bookkeeping): nothing is written twice.
    site.t
        .owner_sql("UPDATE meta.job SET state = 'queued', finished_at = NULL WHERE kind = 'records.import'")
        .await;
    work(&site).await;
    assert_eq!(
        site.t.count("SELECT count(*) FROM ws_4_v.items").await,
        1 + rows as i64 - 3
    );
}

/// The size the user guide names: 100 000 rows in one file. Takes minutes,
/// so it runs only when asked for (`cargo test … -- --ignored`).
#[tokio::test]
#[ignore = "takes minutes"]
async fn a_hundred_thousand_rows_are_imported_by_the_job() {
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
    let mut olga = Browser::of(&site, "olga").await;
    let as_htmx = olga.htmx(&site, None).await;
    let rows = 100_000;
    let mut file = String::from("Name,Code,Stock,Kind\n");
    for n in 1..=rows {
        let kind = if n % 2 == 0 { "Nuts" } else { "Screws" };
        file.push_str(&format!("Item {n},H-{n},{},{kind}\n", n % 50));
    }
    let doc = upload(&site, &as_htmx, "big.csv", &file).await;
    let plan =
        format!("doc={doc}&map.0=name&map.1=code&map.2=stock&map.3=kind&mode=append&key=&style=en");
    let mut olga_htmx = olga.htmx(&site, None).await;
    let started = olga_htmx
        .post(&site, IMPORT, &format!("{plan}&skip=1"))
        .await;
    assert_eq!(started.status, StatusCode::NO_CONTENT, "{}", started.body);
    let run = started.header("hx-redirect").to_string();

    let before = std::time::Instant::now();
    work(&site).await;
    eprintln!("{rows} rows imported in {:?}", before.elapsed());

    let done = olga.get(&site, &run).await;
    assert!(done.body.contains("data-state=\"done\""), "{}", done.body);
    assert_eq!(count(&done.body, "created"), "100,000");
    assert_eq!(count(&done.body, "rejected"), "0");
    assert_eq!(
        site.t.count("SELECT count(*) FROM ws_4_v.items").await,
        100_001
    );
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.import_row WHERE state = 'new'")
            .await,
        0
    );
}
