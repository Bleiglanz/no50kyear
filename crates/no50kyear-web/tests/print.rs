// SPDX-License-Identifier: MIT OR Apache-2.0

//! Print layouts through the pages (plan 3.7): made and designed by an
//! administrator, a record printed as PDF by whoever may — with what they
//! may read, in their language —, the PDF kept in a file field, every
//! record of a view printed by a job, and the preview of the designer.
//!
//! Workspace 4 (app `lab`): `items` (name, stock, picture, docs) and
//! `lines` (label, qty, item → items, whose list on items is `lines`).
//! Olga administers it, Alice is editor, Bob viewer (who may not read
//! stock), Carol is no member.

mod common;

use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{Method, StatusCode};
use common::*;
use no50kyear_catalog::testing::scalar_text;

const TABLE: &str = "/w/4/a/lab/t/items";

/// A form body from pairs.
fn form(pairs: &[(&str, &str)]) -> String {
    let encode = |s: &str| {
        s.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => {
                    (b as char).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect::<String>()
    };
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// The words of a PDF.
fn text(pdf: &[u8]) -> String {
    let doc = lopdf::Document::load_mem(pdf).expect("a PDF");
    let pages: Vec<u32> = doc.get_pages().keys().copied().collect();
    doc.extract_text(&pages)
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn pages(pdf: &[u8]) -> usize {
    lopdf::Document::load_mem(pdf).unwrap().get_pages().len()
}

const SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"20\" height=\"10\"><rect width=\"20\" height=\"10\" fill=\"#1e3a5f\"/></svg>";

/// The layout the designer's controls describe.
fn layout(rev: &str, roles: &[(&str, &str)]) -> String {
    let mut pairs = vec![
        ("name", "Sheet"),
        ("internal_name", "sheet"),
        ("rev", rev),
        ("p.paper", "a4"),
        ("p.header", "15"),
        ("p.footer", "8"),
        ("b.header.0.kind", "text"),
        ("b.header.0.text", "Item {name}"),
        ("b.header.0.other", "Artikel {name}"),
        ("b.header.0.bold", "1"),
        ("b.body.0.kind", "fields"),
        ("b.body.0.fields", "name"),
        ("b.body.0.fields", "stock"),
        ("b.body.0.columns", "2"),
        ("b.body.1.kind", "image"),
        ("b.body.1.field", "picture"),
        ("b.body.1.width", "30"),
        ("b.body.2.kind", "list"),
        ("b.body.2.field", "lines"),
        ("b.body.2.col.0.field", "label"),
        ("b.body.2.col.0.width", "3"),
        ("b.body.2.col.1.field", "qty"),
        ("b.body.2.col.1.align", "right"),
        ("b.body.2.col.1.total", "sum"),
        ("b.footer.0.kind", "page_number"),
        ("b.footer.0.align", "right"),
    ];
    pairs.extend_from_slice(roles);
    form(&pairs)
}

/// Runs the print jobs there are, as a worker would.
async fn work(site: &Site) {
    use std::time::Duration;
    let registry = no50kyear_jobs::Registry::new().register(
        no50kyear_web::view::print::PRINT_JOB,
        no50kyear_web::view::print::job(site.files.clone(), no50kyear_catalog::CatalogCache::new()),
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
            .count("SELECT count(*) FROM meta.job WHERE kind = 'records.print' AND state NOT IN ('done', 'dead', 'failed')")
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
async fn a_record_is_printed_through_its_layout_as_whoever_prints_it_may_read() {
    let site = site().await;
    with_administrators(&site).await;
    let mut olga = Browser::of(&site, "olga").await.htmx(&site, None).await;
    olga.post(&site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(&site, "/w/4/apps", "name=Lab").await;
    for table in ["Items", "Lines"] {
        olga.post(&site, "/w/4/a/lab/tables", &format!("name={table}"))
            .await;
    }
    for (table, field) in [
        ("items", "name=Name&type=text"),
        ("items", "name=Stock&type=number"),
        ("items", "name=Picture&type=file"),
        ("items", "name=Docs&type=files"),
        ("lines", "name=Label&type=text"),
        ("lines", "name=Qty&type=number"),
        (
            "lines",
            "name=Item&type=link_one&target=items&reverse_name=Lines",
        ),
    ] {
        let made = olga
            .post(&site, &format!("/w/4/a/lab/t/{table}/fields"), field)
            .await;
        assert_eq!(
            made.status,
            StatusCode::NO_CONTENT,
            "{field}: {}",
            made.body
        );
    }
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    site.t
        .owner_sql(
            "INSERT INTO meta.membership SELECT 4, id, CASE email WHEN 'alice@example.org' THEN 'editor' ELSE 'viewer' END \
             FROM meta.usr WHERE email IN ('alice@example.org', 'bob@example.org'); \
             UPDATE meta.field SET readable_roles = '{editor}' WHERE workspace_id = 4 AND internal_name = 'stock'; \
             UPDATE meta.usr SET locale = 'de' WHERE email = 'bob@example.org'; \
             UPDATE meta.workspace SET structure_rev = structure_rev + 1 WHERE id = 4",
        )
        .await;
    let picture = olga
        .clone()
        .with("content-type", "application/octet-stream")
        .send_raw(
            &site,
            Method::POST,
            "/w/4/files?name=logo.svg",
            Some(SVG),
            false,
        )
        .await;
    assert_eq!(picture.status, StatusCode::CREATED, "{}", picture.body);
    for item in [
        "_form=1&back=&f.name=Bolt&f.stock=5&f.picture=1",
        "_form=1&back=&f.name=Nut&f.stock=7",
    ] {
        let made = olga
            .post(&site, &format!("{TABLE}/records?view=all"), item)
            .await;
        assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    }
    for line in [
        "_form=1&back=&f.label=Washer+set&f.qty=2&f.item=%231",
        "_form=1&back=&f.label=Spring&f.qty=3&f.item=%231",
    ] {
        let made = olga
            .post(&site, "/w/4/a/lab/t/lines/records?view=all", line)
            .await;
        assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    }

    // Olga makes a layout; it starts with the record's fields.
    let made = olga
        .post(&site, &format!("{TABLE}/prints"), "name=Sheet")
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    assert_eq!(made.header("hx-redirect"), format!("{TABLE}/prints/sheet"));
    let designer = olga.get(&site, &format!("{TABLE}/prints/sheet")).await;
    assert_eq!(designer.status, StatusCode::OK);
    assert!(
        designer.body.contains("data-block=\"body.0\""),
        "{}",
        designer.body
    );
    assert!(designer.body.contains("name=\"nx-preview\""));
    // A button of the designer adds a block and gives the controls back.
    let added = olga
        .get(
            &site,
            &format!(
                "{TABLE}/prints/sheet?{}&do=add%3Abody&new.body=list",
                layout("1", &[])
            ),
        )
        .await;
    assert!(
        added.body.contains("data-block=\"body.3\""),
        "{}",
        added.body
    );
    assert!(added.body.contains("name=\"b.body.3.field\""));
    // Saved: what the controls say.
    let saved = olga
        .put(&site, &format!("{TABLE}/prints/sheet"), &layout("1", &[]))
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT def -> 'header' -> 0 ->> 'other' || ' ' || (def -> 'body' -> 2 -> 'columns' -> 1 ->> 'total') || ' ' || rev \
             FROM meta.print_layout WHERE internal_name = 'sheet'"
        )
        .await,
        "{\"de\": \"Artikel {name}\"} sum 2"
    );
    // A layout that does not fit the table comes back with its message.
    let refused = olga
        .put(
            &site,
            &format!("{TABLE}/prints/sheet"),
            &form(&[
                ("name", "Sheet"),
                ("rev", "2"),
                ("p.paper", "a4"),
                ("b.header.0.kind", "list"),
                ("b.header.0.field", "lines"),
                ("b.header.0.col.0.field", "label"),
            ]),
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        refused.body.contains("belong in the body"),
        "{}",
        refused.body
    );

    // The record form names the documents there are.
    let mut alice = Browser::of(&site, "alice").await;
    let page = alice.get(&site, &format!("{TABLE}/r/1")).await;
    assert!(
        page.body.contains(&format!(
            "href=\"{TABLE}/r/1/print/sheet\" target=\"_blank\""
        )),
        "{}",
        page.body
    );

    // Alice prints Bolt: her language, her stock, the lines and their sum.
    let pdf = alice.get(&site, &format!("{TABLE}/r/1/print/sheet")).await;
    assert_eq!(pdf.status, StatusCode::OK, "{}", pdf.body);
    assert_eq!(pdf.header(CONTENT_TYPE), "application/pdf");
    assert_eq!(
        pdf.header(CONTENT_DISPOSITION),
        "inline; filename*=UTF-8''Sheet%20Bolt.pdf"
    );
    assert_eq!(pdf.header("x-content-type-options"), "nosniff");
    let words = text(&pdf.bytes);
    for expected in [
        "Item Bolt",
        "Stock 5",
        "Washer set",
        "Spring",
        "Qty",
        "Page 1 of 1",
    ] {
        assert!(words.contains(expected), "{expected}: {words}");
    }
    assert!(
        words.ends_with("5 Page 1 of 1") || words.contains(" 5 "),
        "the sum: {words}"
    );

    // Bob reads German and no stock.
    let mut bob = Browser::of(&site, "bob").await;
    let pdf = bob.get(&site, &format!("{TABLE}/r/1/print/sheet")).await;
    assert_eq!(pdf.status, StatusCode::OK);
    let words = text(&pdf.bytes);
    assert!(
        words.contains("Artikel Bolt") && words.contains("Seite 1 von 1"),
        "{words}"
    );
    assert!(
        !words.contains("Stock") && !words.contains("Bestand"),
        "{words}"
    );
    // Carol is no member; a record or a layout that is not there is not printed.
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(
        carol
            .get(&site, &format!("{TABLE}/r/1/print/sheet"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    for path in [
        format!("{TABLE}/r/99/print/sheet"),
        format!("{TABLE}/r/1/print/other"),
    ] {
        assert_eq!(
            bob.get(&site, &path).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }

    // Only administrators: Alice no longer finds it.
    let limited = olga
        .put(
            &site,
            &format!("{TABLE}/prints/sheet"),
            &layout("2", &[("roles_limit", "1")]),
        )
        .await;
    assert_eq!(limited.status, StatusCode::NO_CONTENT, "{}", limited.body);
    assert_eq!(
        alice
            .get(&site, &format!("{TABLE}/r/1/print/sheet"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert!(
        !alice
            .get(&site, &format!("{TABLE}/r/1"))
            .await
            .body
            .contains("/print/sheet")
    );
    // Editors may again.
    let opened = olga
        .put(
            &site,
            &format!("{TABLE}/prints/sheet"),
            &layout("3", &[("roles_limit", "1"), ("roles.editor", "1")]),
        )
        .await;
    assert_eq!(opened.status, StatusCode::NO_CONTENT, "{}", opened.body);
    assert_eq!(
        bob.get(&site, &format!("{TABLE}/r/1/print/sheet"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // Alice keeps the PDF in the record's documents.
    let mut as_alice = alice.htmx(&site, None).await;
    let kept = as_alice
        .post(&site, &format!("{TABLE}/r/1/print/sheet"), "field=docs")
        .await;
    assert_eq!(kept.status, StatusCode::NO_CONTENT, "{}", kept.body);
    let held = scalar_text(
        &site.t,
        "SELECT d.file_name || ' ' || d.content_type FROM ws_4_v.items i, meta.document d \
         WHERE i.id = 1 AND d.id = i.docs[1]",
    )
    .await;
    assert_eq!(held, "Sheet Bolt.pdf application/pdf");
    // Not into a field that holds no files.
    let wrong = as_alice
        .post(&site, &format!("{TABLE}/r/1/print/sheet"), "field=name")
        .await;
    assert_eq!(wrong.status, StatusCode::NOT_FOUND);

    // The designer's preview: what the controls say, without saving; administrators only.
    let mut olga_plain = Browser::of(&site, "olga").await;
    let draft = form(&[
        ("record", "2"),
        ("p.paper", "a5"),
        ("b.body.0.kind", "text"),
        ("b.body.0.text", "Draft of {name}"),
    ]);
    let preview = olga
        .post(&site, &format!("{TABLE}/prints/sheet/preview"), &draft)
        .await;
    assert_eq!(preview.status, StatusCode::OK, "{}", preview.body);
    assert!(text(&preview.bytes).contains("Draft of Nut"));
    let saved_preview = olga_plain
        .get(&site, &format!("{TABLE}/prints/sheet/preview"))
        .await;
    assert!(text(&saved_preview.bytes).contains("Item Bolt"));
    assert_eq!(
        as_alice
            .post(&site, &format!("{TABLE}/prints/sheet/preview"), &draft)
            .await
            .status,
        StatusCode::FORBIDDEN
    );

    // Every record of the view, by a job, with the PDFs the records hold.
    let started = as_alice
        .post(&site, &format!("{TABLE}/v/all/print/sheet"), "attach=1")
        .await;
    assert_eq!(started.status, StatusCode::NO_CONTENT, "{}", started.body);
    let run = started.header("hx-redirect").to_string();
    assert!(
        run.starts_with(&format!("{TABLE}/v/all/print/run/")),
        "{run}"
    );
    let waiting = alice.get(&site, &run).await;
    assert!(
        waiting.body.contains("data-state=\"queued\""),
        "{}",
        waiting.body
    );
    work(&site).await;
    let done = alice.get(&site, &run).await;
    assert!(done.body.contains("2 records printed"), "{}", done.body);
    let file = done
        .body
        .split("class=\"nx-print-file\" href=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("a link to the file")
        .replace("&amp;", "&");
    let whole = alice.get(&site, &file).await;
    assert_eq!(whole.status, StatusCode::OK);
    // Bolt, the PDF Bolt holds, Nut.
    assert_eq!(pages(&whole.bytes), 3);
    let words = text(&whole.bytes);
    assert_eq!(words.matches("Item Bolt").count(), 2, "{words}");
    assert!(words.contains("Item Nut"));
    // The run is Alice's: not Bob's.
    assert_eq!(bob.get(&site, &run).await.status, StatusCode::NOT_FOUND);

    // Before a field goes, the layouts that print it are named.
    let asked = olga.delete(&site, &format!("{TABLE}/fields/stock")).await;
    assert_eq!(asked.status, StatusCode::CONFLICT);
    assert!(
        asked
            .body
            .contains("<li>the print layout “Sheet” of “Items”</li>"),
        "{}",
        asked.body
    );
    let asked = olga.delete(&site, "/w/4/a/lab/t/lines/fields/qty").await;
    assert!(
        asked
            .body
            .contains("<li>the print layout “Sheet” of “Items”</li>"),
        "{}",
        asked.body
    );

    // Deleted, it is gone for everyone.
    let gone = olga.delete(&site, &format!("{TABLE}/prints/sheet")).await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT);
    assert_eq!(
        alice
            .get(&site, &format!("{TABLE}/r/1/print/sheet"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

/// Blocks placed on the canvas of a part (plan 7.7): a block of the flow
/// is placed and put back, the numbers of a placed block are saved and
/// printed, and what cannot be placed or lies outside its part is refused.
#[tokio::test]
async fn blocks_are_placed_at_a_spot_of_their_part_saved_and_printed() {
    let site = site().await;
    with_administrators(&site).await;
    let mut olga = Browser::of(&site, "olga").await.htmx(&site, None).await;
    olga.post(&site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(&site, "/w/4/apps", "name=Lab").await;
    olga.post(&site, "/w/4/a/lab/tables", "name=Items").await;
    olga.post(&site, &format!("{TABLE}/fields"), "name=Name&type=text")
        .await;
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    let made = olga
        .post(
            &site,
            &format!("{TABLE}/records?view=all"),
            "_form=1&back=&f.name=Bolt",
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    olga.post(&site, &format!("{TABLE}/prints"), "name=Sheet")
        .await;

    // Nothing placed yet: no canvas.
    let designer = olga.get(&site, &format!("{TABLE}/prints/sheet")).await;
    assert!(
        designer.body.contains("name=\"p.grid\""),
        "{}",
        designer.body
    );
    assert!(
        !designer.body.contains("nx-print-canvas"),
        "{}",
        designer.body
    );
    let base = [
        ("name", "Sheet"),
        ("internal_name", "sheet"),
        ("rev", "1"),
        ("p.paper", "a4"),
        ("p.header", "15"),
        ("p.footer", "8"),
        ("p.grid", "5"),
        ("b.body.0.kind", "text"),
        ("b.body.0.text", "Flowing {name}"),
        ("b.body.1.kind", "spacer"),
        ("b.body.1.height", "4"),
    ];
    // "Place" takes a text out of the flow; a space has no such button.
    let placed = olga
        .get(
            &site,
            &format!("{TABLE}/prints/sheet?{}&do=place%3Abody.0", form(&base)),
        )
        .await;
    assert!(
        placed.body.contains("data-block=\"placed.0\""),
        "{}",
        placed.body
    );
    assert!(placed.body.contains("name=\"b.placed.0.x\""));
    assert!(
        placed
            .body
            .contains("class=\"nx-print-placed\" data-placed=\"0\"")
    );
    // The body's canvas: 180 mm wide on A4 with margins of 15 mm.
    assert!(
        placed
            .body
            .contains("class=\"nx-print-canvas\" data-part=\"body\""),
        "{}",
        placed.body
    );
    assert!(
        placed.body.contains("data-width=\"180\""),
        "{}",
        placed.body
    );
    assert!(!placed.body.contains("data-part=\"footer\" data-grid"));
    assert!(
        !placed.body.contains("value=\"place:body.1\""),
        "{}",
        placed.body
    );
    // "Back into the flow" puts it at the end of its part.
    let mut spot = vec![
        ("name", "Sheet"),
        ("internal_name", "sheet"),
        ("rev", "1"),
        ("p.paper", "a4"),
        ("p.header", "15"),
        ("p.footer", "8"),
        ("p.grid", "5"),
        ("b.body.0.kind", "spacer"),
        ("b.body.0.height", "4"),
        ("b.placed.0.kind", "text"),
        ("b.placed.0.text", "Window {name}"),
        ("b.placed.0.part", "body"),
        ("b.placed.0.x", "100"),
        ("b.placed.0.y", "20"),
        ("b.placed.0.width", "70"),
        ("b.placed.0.height", "25"),
        ("b.placed.1.kind", "page_number"),
        ("b.placed.1.part", "footer"),
        ("b.placed.1.x", "150"),
        ("b.placed.1.y", "0"),
        ("b.placed.1.width", "25"),
    ];
    let back = olga
        .get(
            &site,
            &format!("{TABLE}/prints/sheet?{}&do=flow%3A0", form(&spot)),
        )
        .await;
    assert!(back.body.contains("data-block=\"body.1\""), "{}", back.body);
    assert!(back.body.contains("data-block=\"placed.0\""));
    assert!(!back.body.contains("data-block=\"placed.1\""));

    // Saved with their spots, and printed.
    let saved = olga
        .put(&site, &format!("{TABLE}/prints/sheet"), &form(&spot))
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT ((def -> 'placed' -> 0) - 'block')::text || ' ' || (def -> 'placed' -> 1 ->> 'part') \
             FROM meta.print_layout WHERE internal_name = 'sheet'"
        )
        .await,
        "{\"x\": 100, \"y\": 20, \"part\": \"body\", \"width\": 70, \"height\": 25} footer"
    );
    let mut plain = Browser::of(&site, "olga").await;
    let pdf = plain.get(&site, &format!("{TABLE}/r/1/print/sheet")).await;
    assert_eq!(pdf.status, StatusCode::OK);
    let words = text(&pdf.bytes);
    assert!(
        words.contains("Window Bolt") && words.contains("1"),
        "{words}"
    );

    // Outside its part, or a kind that flows: refused with the form again.
    spot[11] = ("b.placed.0.x", "150");
    let outside = olga
        .put(&site, &format!("{TABLE}/prints/sheet"), &form(&spot))
        .await;
    assert_eq!(outside.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        outside.body.contains("lies outside its part"),
        "{}",
        outside.body
    );
    spot[11] = ("b.placed.0.x", "100");
    spot[9] = ("b.placed.0.kind", "spacer");
    spot.push(("b.placed.0.height", "4"));
    let flows = olga
        .put(&site, &format!("{TABLE}/prints/sheet"), &form(&spot))
        .await;
    assert_eq!(flows.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        flows.body.contains("can be placed freely"),
        "{}",
        flows.body
    );
}
