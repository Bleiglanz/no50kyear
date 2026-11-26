// SPDX-License-Identifier: MIT OR Apache-2.0

//! The table view through the router, against PostgreSQL: the grid page,
//! paging, sorting, the filter, and the batch endpoint in every outcome.
//!
//! The workspace (id 4, app `lab`, table `items`) is created through the
//! pages by Olga, its administrator. Alice is editor, Bob viewer, Carol not
//! a member.

mod common;

use axum::http::header::LOCATION;
use axum::http::{Method, StatusCode};
use common::*;
use no50kyear_catalog::testing::scalar_text;

const VIEW: &str = "/w/4/a/lab/t/items/v/all";
const RECORDS: &str = "/w/4/a/lab/t/items/records?view=all";

fn hx_redirect(answer: &Answer) -> &str {
    answer.header("hx-redirect")
}

/// Olga's browser, sending like htmx; the table has the fields name, stock,
/// active, since and notes.
async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut like_htmx = olga.htmx(site, None).await;
    like_htmx
        .post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    like_htmx.post(site, "/w/4/apps", "name=Lab").await;
    like_htmx
        .post(site, "/w/4/a/lab/tables", "name=Items")
        .await;
    for (name, ty) in [
        ("Name", "text"),
        ("Stock", "number"),
        ("Active", "bool"),
        ("Since", "date"),
        ("Notes", "multiline"),
    ] {
        let made = like_htmx
            .post(
                site,
                "/w/4/a/lab/t/items/fields",
                &format!("name={name}&type={ty}"),
            )
            .await;
        assert_eq!(made.status, StatusCode::NO_CONTENT, "{name}");
    }
    site.t
        .owner_sql(
            "INSERT INTO meta.membership \
             SELECT 4, id, CASE email WHEN 'alice@example.org' THEN 'editor' ELSE 'viewer' END \
             FROM meta.usr WHERE email IN ('alice@example.org', 'bob@example.org')",
        )
        .await;
    like_htmx
}

/// The records as the readable view shows them: `id:rev:name:stock`.
async fn stored(site: &Site) -> String {
    scalar_text(
        &site.t,
        "SELECT coalesce(string_agg(id || ':' || rev || ':' || coalesce(name, '-') || ':' || coalesce(stock::text, '-'), ' ' ORDER BY id), '') FROM ws_4_v.items",
    )
    .await
}

/// One row of a batch: id, the revision the row showed, and (field, typed text).
type Change<'a> = (i64, i64, &'a [(&'a str, &'a str)]);

fn batch(rows: &[Change]) -> String {
    let rows: Vec<serde_json::Value> = rows
        .iter()
        .map(|(id, rev, set)| {
            let set: serde_json::Map<String, serde_json::Value> = set
                .iter()
                .map(|(f, v)| (f.to_string(), serde_json::json!(v)))
                .collect();
            serde_json::json!({ "id": id, "rev": rev, "set": set })
        })
        .collect();
    serde_json::json!({ "rows": rows }).to_string()
}

/// The ids of the rows in an answer, in order.
fn row_ids(body: &str) -> Vec<i64> {
    body.match_indices("<tr id=\"r")
        .map(|(at, _)| body[at + 9..].split('"').next().unwrap().parse().unwrap())
        .collect()
}

// ---------------------------------------------------------------- the grid

#[tokio::test]
async fn records_are_added_edited_cell_by_cell_and_shown_in_the_grid() {
    let site = site().await;
    let mut olga = lab(&site).await;

    // The table leads to its default view; an empty grid says so.
    let page = olga.clone().get(&site, VIEW).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("No records."));

    // A new record: its row, to be put at the top of the grid.
    let made = olga.post(&site, RECORDS, "").await;
    assert_eq!(made.status, StatusCode::OK);
    assert!(
        made.body
            .starts_with("<tr id=\"r1\" data-id=\"1\" data-rev=\"1\">"),
        "{}",
        made.body
    );
    assert!(
        made.body
            .contains("<td data-f=\"name\" data-kind=\"text\"></td>")
    );
    olga.post(&site, RECORDS, "").await;

    // One cell, as the script sends it: the typed text and the revision of the row.
    let answer = olga
        .json(
            &site,
            Method::PATCH,
            RECORDS,
            &batch(&[(1, 1, &[("name", " Hex bolt ")])]),
        )
        .await;
    assert_eq!(answer.status, StatusCode::OK);
    assert!(
        answer
            .body
            .starts_with("<tr id=\"r1\" data-id=\"1\" data-rev=\"2\">")
    );
    assert!(
        answer
            .body
            .contains("<td data-f=\"name\" data-kind=\"text\">Hex bolt</td>")
    );
    assert!(
        answer
            .body
            .ends_with("<div id=\"nx-grid-msg\" role=\"status\"></div>")
    );
    // Several cells of two rows in one batch; every type as typed text.
    let answer = olga
        .json(
            &site,
            Method::PATCH,
            RECORDS,
            &batch(&[
                (
                    1,
                    2,
                    &[
                        ("stock", "1,250.50"),
                        ("active", "true"),
                        ("since", "2026-2-3"),
                        ("notes", "one\ntwo"),
                    ],
                ),
                (2, 1, &[("name", "Nut"), ("active", "false")]),
            ]),
        )
        .await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(row_ids(&answer.body), [1, 2]);
    assert!(
        answer
            .body
            .contains("<td data-f=\"stock\" data-kind=\"number\">1,250.50</td>")
    );
    assert!(
        answer
            .body
            .contains("<td data-f=\"active\" data-kind=\"bool\" data-raw=\"true\">✓</td>")
    );
    assert!(
        answer
            .body
            .contains("<td data-f=\"active\" data-kind=\"bool\" data-raw=\"false\">✗</td>")
    );
    assert!(
        answer
            .body
            .contains("<td data-f=\"since\" data-kind=\"date\">2026-02-03</td>")
    );
    assert!(
        answer
            .body
            .contains("<td data-f=\"notes\" data-kind=\"other\">one\ntwo</td>")
    );
    assert_eq!(stored(&site).await, "1:3:Hex bolt:1250.50 2:2:Nut:-");
    // A value typed again as it is changes nothing; an empty text empties the cell.
    let answer = olga
        .json(
            &site,
            Method::PATCH,
            RECORDS,
            &batch(&[(1, 3, &[("stock", "1250.50")])]),
        )
        .await;
    assert!(answer.body.contains("data-rev=\"3\""));
    let answer = olga
        .json(
            &site,
            Method::PATCH,
            RECORDS,
            &batch(&[(1, 3, &[("stock", "")])]),
        )
        .await;
    assert!(
        answer.body.contains("data-rev=\"4\"")
            && answer
                .body
                .contains("<td data-f=\"stock\" data-kind=\"number\"></td>")
    );

    // The page: the shell, the grid with what the script needs, the rows.
    let page = Browser::of(&site, "olga").await.get(&site, VIEW).await;
    let body = &page.body;
    assert!(body.contains("<title>Items · Lab</title>"));
    assert!(body.contains("<table id=\"nx-grid\" tabindex=\"0\" data-patch=\"/w/4/a/lab/t/items/records?view=all\" data-editor=\"/w/4/a/lab/t/items/r/{id}/f/{f}\""));
    assert!(body.contains("/js/grid.js\"></script>") && body.contains("/css/grid.css\">"));
    assert_eq!(row_ids(body), [1, 2]);
    assert!(
        body.contains("<a class=\"nx-sort\" href=\"/w/4/a/lab/t/items/v/all?sort=name\">Name</a>")
    );
    assert!(body.contains("hx-delete=\"/w/4/a/lab/t/items/r/1?rev=4\""));
    assert!(!body.contains("nx-more"));
    // The administrator gets the column menu and "+", each leading back to this view.
    assert!(
        body.contains("hx-get=\"/w/4/a/lab/t/items/fields/name?back=/w/4/a/lab/t/items/v/all\"")
    );
    assert!(
        body.contains(
            "hx-get=\"/w/4/a/lab/t/items/fields?new=1&amp;back=/w/4/a/lab/t/items/v/all\""
        )
    );

    // The editor of a cell the script does not edit itself.
    let editor = olga
        .clone()
        .get(&site, "/w/4/a/lab/t/items/r/1/f/active")
        .await;
    assert!(
        editor.body.starts_with("<select name=\"value\""),
        "{}",
        editor.body
    );
    assert!(
        editor
            .body
            .contains("<option value=\"true\" selected>Yes</option>")
    );
    let editor = olga
        .clone()
        .get(&site, "/w/4/a/lab/t/items/r/1/f/notes")
        .await;
    assert_eq!(
        editor.body,
        "<textarea name=\"value\" rows=\"6\" aria-label=\"Notes\">one\ntwo</textarea>"
    );
    for path in [
        "/w/4/a/lab/t/items/r/9/f/notes",
        "/w/4/a/lab/t/items/r/1/f/nothing",
        "/w/4/a/lab/t/items/r/x/f/notes",
    ] {
        assert_eq!(
            olga.clone().get(&site, path).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }

    // Deleting a row needs the revision the row showed.
    let answer = olga.delete(&site, "/w/4/a/lab/t/items/r/1?rev=3").await;
    assert_eq!(answer.status, StatusCode::CONFLICT);
    assert_eq!(answer.header("hx-retarget"), "#nx-messages");
    let answer = olga.delete(&site, "/w/4/a/lab/t/items/r/1?rev=4").await;
    assert_eq!((answer.status, answer.body.as_str()), (StatusCode::OK, ""));
    assert_eq!(
        olga.delete(&site, "/w/4/a/lab/t/items/r/1?rev=4")
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(stored(&site).await, "2:2:Nut:-");
}

#[tokio::test]
async fn a_batch_is_written_as_a_whole_or_not_at_all_and_says_which_cells_were_refused() {
    let site = site().await;
    let mut olga = lab(&site).await;
    for _ in 0..2 {
        olga.post(&site, RECORDS, "").await;
    }
    olga.json(
        &site,
        Method::PATCH,
        RECORDS,
        &batch(&[
            (1, 1, &[("name", "Bolt"), ("stock", "5")]),
            (2, 1, &[("name", "Nut")]),
        ]),
    )
    .await;
    let before = stored(&site).await;
    assert_eq!(before, "1:2:Bolt:5 2:2:Nut:-");

    // One good row and one with a value that is no number: neither is written.
    let answer = olga
        .json(
            &site,
            Method::PATCH,
            RECORDS,
            &batch(&[
                (1, 2, &[("name", "Changed")]),
                (2, 2, &[("stock", "many"), ("since", "31.2.2026")]),
            ]),
        )
        .await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(stored(&site).await, before);
    // Both rows come back as they are stored; the refused cells show what was typed and why.
    assert_eq!(row_ids(&answer.body), [1, 2]);
    assert!(
        answer
            .body
            .contains("<tr id=\"r1\" data-id=\"1\" data-rev=\"2\">")
    );
    assert!(
        answer
            .body
            .contains("<td data-f=\"name\" data-kind=\"text\">Bolt</td>")
    );
    assert!(answer.body.contains(
        "<td data-f=\"stock\" data-kind=\"number\" class=\"nx-cell-error\" title=\"This is not a number.\">many</td>"
    ));
    assert!(
        answer
            .body
            .contains("class=\"nx-cell-error\" title=\"This is not a date.\">31.2.2026</td>")
    );
    assert!(answer.body.contains("<div id=\"nx-grid-msg\" role=\"status\" class=\"nx-message-error\">Nothing was saved. Correct the marked cells.</div>"));

    // A row that moved on: 409, the cell marked, the row with its current state.
    let answer = olga
        .json(
            &site,
            Method::PATCH,
            RECORDS,
            &batch(&[(1, 1, &[("name", "Late")]), (2, 2, &[("name", "Fine")])]),
        )
        .await;
    assert_eq!(answer.status, StatusCode::CONFLICT);
    assert!(answer.body.contains("<td data-f=\"name\" data-kind=\"text\" class=\"nx-cell-conflict\" title=\"Someone else has changed this record in the meantime. Nothing was saved.\">Bolt</td>"));
    assert!(
        answer
            .body
            .contains("<tr id=\"r1\" data-id=\"1\" data-rev=\"2\">")
    );
    assert_eq!(stored(&site).await, before);

    // What is no cell of this grid is an error like any other, and nothing is written.
    for (body, status) in [
        (batch(&[(1, 2, &[("nothing", "x")])]), StatusCode::NOT_FOUND),
        (
            batch(&[(2, 2, &[("name", "Fine")]), (99, 1, &[("name", "x")])]),
            StatusCode::NOT_FOUND,
        ),
        (
            "{\"rows\": 5}".to_string(),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        ("not json".to_string(), StatusCode::BAD_REQUEST),
    ] {
        let answer = olga.json(&site, Method::PATCH, RECORDS, &body).await;
        assert_eq!(answer.status, status, "{body}");
    }
    let many: Vec<(String, String)> = (0..1001)
        .map(|n| (format!("f{n}"), "x".to_string()))
        .collect();
    let many: Vec<(&str, &str)> = many.iter().map(|(f, v)| (f.as_str(), v.as_str())).collect();
    let answer = olga
        .json(&site, Method::PATCH, RECORDS, &batch(&[(1, 2, &many)]))
        .await;
    assert_eq!(answer.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(answer.body.contains("at most 1000"));
    assert_eq!(stored(&site).await, before);

    // The batch after all that still works.
    let answer = olga
        .json(
            &site,
            Method::PATCH,
            RECORDS,
            &batch(&[(1, 2, &[("name", "Changed")]), (2, 2, &[("stock", "7")])]),
        )
        .await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(stored(&site).await, "1:3:Changed:5 2:3:Nut:7");
}

/// What the grid script sends for a paste over a range and for its undo
/// (plan 3.6): many rows in one batch, and the old texts with the
/// revisions the paste left, which someone else's change since makes stale.
#[tokio::test]
async fn a_paste_over_many_rows_is_one_batch_and_its_undo_does_not_overwrite_a_later_change() {
    let site = site().await;
    let mut olga = lab(&site).await;
    for _ in 0..300 {
        olga.post(&site, RECORDS, "").await;
    }
    // 300 rows of two cells, as a paste of TSV from a spreadsheet.
    let names: Vec<String> = (1..=300).map(|n| format!("Item {n}")).collect();
    let stocks: Vec<String> = (1..=300).map(|n| n.to_string()).collect();
    let sets: Vec<[(&str, &str); 2]> = (0..300)
        .map(|n| [("name", names[n].as_str()), ("stock", stocks[n].as_str())])
        .collect();
    let rows: Vec<Change> = sets
        .iter()
        .enumerate()
        .map(|(n, set)| (n as i64 + 1, 1, &set[..]))
        .collect();
    let answer = olga
        .json(&site, Method::PATCH, RECORDS, &batch(&rows))
        .await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(row_ids(&answer.body).len(), 300);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT count(*)::text FROM ws_4_v.items WHERE name = 'Item ' || id AND stock = id AND rev = 2"
        )
        .await,
        "300"
    );

    // Someone changes row 7 after the paste.
    olga.json(
        &site,
        Method::PATCH,
        RECORDS,
        &batch(&[(7, 2, &[("stock", "70")])]),
    )
    .await;
    // The undo names revision 2 for every row: row 7 is at 3, so nothing is taken back.
    let empty: [(&str, &str); 2] = [("name", ""), ("stock", "")];
    let undo: Vec<Change> = (1..=300).map(|id| (id, 2, &empty[..])).collect();
    let answer = olga
        .json(&site, Method::PATCH, RECORDS, &batch(&undo))
        .await;
    assert_eq!(answer.status, StatusCode::CONFLICT);
    assert!(
        answer
            .body
            .contains("<tr id=\"r7\" data-id=\"7\" data-rev=\"3\">")
    );
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT count(*)::text FROM ws_4_v.items WHERE name IS NOT NULL"
        )
        .await,
        "300"
    );
    // Without row 7 it goes through.
    let undo: Vec<Change> = undo.into_iter().filter(|(id, ..)| *id != 7).collect();
    let answer = olga
        .json(&site, Method::PATCH, RECORDS, &batch(&undo))
        .await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(
        scalar_text(&site.t, "SELECT string_agg(id || ':' || name || ':' || stock, ' ') FROM ws_4_v.items WHERE name IS NOT NULL").await,
        "7:Item 7:70"
    );
}

#[tokio::test]
async fn values_are_typed_and_shown_in_the_language_of_the_user() {
    let site = site().await;
    let mut olga = lab(&site).await;
    olga.post(&site, RECORDS, "").await;
    site.t
        .owner_sql("UPDATE meta.usr SET locale = 'de', time_zone = 'Europe/Berlin' WHERE email = 'alice@example.org'")
        .await;
    let mut alice = Browser::of(&site, "alice").await.htmx(&site, None).await;
    // German: comma for decimals, day first.
    let answer = alice
        .json(
            &site,
            Method::PATCH,
            RECORDS,
            &batch(&[(1, 1, &[("stock", "1.250,5"), ("since", "3.2.26")])]),
        )
        .await;
    assert_eq!(answer.status, StatusCode::OK);
    assert!(answer.body.contains(">1.250,5</td>") && answer.body.contains(">03.02.2026</td>"));
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT stock::text || ' ' || since FROM ws_4_v.items"
        )
        .await,
        "1250.5 2026-02-03"
    );
    let answer = alice
        .json(
            &site,
            Method::PATCH,
            RECORDS,
            &batch(&[(1, 2, &[("stock", "abc")])]),
        )
        .await;
    assert!(
        answer
            .body
            .contains("title=\"Das ist keine Zahl.\">abc</td>")
    );
    assert!(answer.body.contains("Es wurde nichts gespeichert."));
    // Olga reads English and sees the same values her way.
    let page = olga.clone().get(&site, VIEW).await;
    assert!(page.body.contains(">1,250.5</td>") && page.body.contains(">2026-02-03</td>"));
}

// ---------------------------------------------------------------- paging, sort, filter

#[tokio::test]
async fn the_grid_loads_page_by_page_and_can_be_sorted_and_filtered() {
    let site = site().await;
    let olga = lab(&site).await;
    // 120 records: "Item 001" …, every third without stock.
    site.t
        .owner_sql(
            "INSERT INTO ws_4_v.items (created_by, name, stock) \
             SELECT (SELECT id FROM meta.usr WHERE email = 'olga@example.org'), 'Item ' || lpad(n::text, 3, '0'), \
                    CASE WHEN n % 3 = 0 THEN NULL ELSE (n % 7)::numeric END FROM generate_series(1, 120) n",
        )
        .await;
    let mut olga = olga.clone();

    // Three pages by id: 50, 50, 20; each but the last ends with the row that loads the next.
    let mut seen = Vec::new();
    let mut page = olga.clone().get(&site, VIEW).await;
    for expected in [50, 50, 20] {
        assert_eq!(page.status, StatusCode::OK);
        let ids = row_ids(&page.body);
        assert_eq!(ids.len(), expected);
        seen.extend(ids);
        let marker = "<tr class=\"nx-more\" hx-get=\"";
        match page.body.find(marker) {
            Some(at) => {
                let next = page.body[at + marker.len()..]
                    .split('"')
                    .next()
                    .unwrap()
                    .replace("&amp;", "&");
                assert!(
                    next.starts_with("/w/4/a/lab/t/items/v/all/rows?after="),
                    "{next}"
                );
                assert!(
                    page.body
                        .contains("hx-trigger=\"intersect once\" hx-swap=\"outerHTML\"")
                );
                page = olga.get(&site, &next).await;
                // The next page is rows only.
                assert!(page.body.starts_with("<tr id=\"r"), "{}", &page.body[..60]);
            }
            None => assert_eq!(expected, 20),
        }
    }
    assert_eq!(seen, (1..=120).collect::<Vec<i64>>());

    // Sorted by stock, descending: the highest first, records without stock last; the links say so.
    let page = olga
        .clone()
        .get(&site, &format!("{VIEW}?sort=-stock"))
        .await;
    let ids = row_ids(&page.body);
    assert_eq!(&ids[..3], [118, 104, 97]);
    assert!(
        page.body
            .contains("<a class=\"nx-sort\" href=\"/w/4/a/lab/t/items/v/all\">Stock ▼</a>")
    );
    assert!(page.body.contains("/v/all/rows?sort=-stock&amp;after="));
    let page = olga.clone().get(&site, &format!("{VIEW}?sort=stock")).await;
    assert!(page.body.contains(
        "<a class=\"nx-sort\" href=\"/w/4/a/lab/t/items/v/all?sort=-stock\">Stock ▲</a>"
    ));
    assert_eq!(&row_ids(&page.body)[..2], [7, 14]);
    // All pages of a sorted view together are every record once.
    let mut all = row_ids(&page.body);
    let mut body = page.body;
    while let Some(at) = body.find("hx-get=\"/w/4/a/lab/t/items/v/all/rows") {
        let next = body[at + 8..]
            .split('"')
            .next()
            .unwrap()
            .replace("&amp;", "&");
        body = olga.get(&site, &next).await.body;
        all.extend(row_ids(&body));
    }
    assert_eq!(all.len(), 120);
    all.sort();
    all.dedup();
    assert_eq!(all.len(), 120);
    // The records without stock are the last forty.
    let page = olga.clone().get(&site, &format!("{VIEW}?sort=name")).await;
    assert_eq!(&row_ids(&page.body)[..3], [1, 2, 3]);

    // The filter form becomes an expression in the address.
    let answer = olga
        .clone()
        .get(
            &site,
            &format!("{VIEW}/filter?field=name&test=contains&value=ITEM+01&sort=-stock"),
        )
        .await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER);
    let to = answer.header(LOCATION).to_string();
    assert!(
        to.starts_with("/w/4/a/lab/t/items/v/all?sort=-stock&filter="),
        "{to}"
    );
    let page = olga.clone().get(&site, &to).await;
    assert_eq!(page.status, StatusCode::OK);
    // "Item 010" … "Item 019", whatever the capitals; sorted as asked.
    let mut ids = row_ids(&page.body);
    assert_eq!(ids.len(), 10);
    assert_eq!(ids[0], 13);
    ids.sort();
    assert_eq!(ids, (10..=19).collect::<Vec<i64>>());
    // The form shows the filter, and offers to remove it.
    assert!(
        page.body
            .contains("<option value=\"name\" selected>Name</option>")
    );
    assert!(
        page.body
            .contains("<option value=\"contains\" selected>contains</option>")
    );
    assert!(page.body.contains("name=\"value\" value=\"ITEM 01\""));
    assert!(
        page.body
            .contains("<a href=\"/w/4/a/lab/t/items/v/all?sort=-stock\">Remove filter</a>")
    );
    // Numbers and empties.
    for (form, count) in [
        ("field=stock&test=ge&value=6", 11),
        ("field=stock&test=eq&value=6.0", 11),
        ("field=stock&test=is_empty&value=", 40),
        ("field=stock&test=not_empty&value=ignored", 50),
        ("field=active&test=is_empty&value=", 50),
        ("field=", 50),
    ] {
        let answer = olga
            .clone()
            .get(&site, &format!("{VIEW}/filter?{form}"))
            .await;
        assert_eq!(answer.status, StatusCode::SEE_OTHER, "{form}");
        let page = olga.clone().get(&site, answer.header(LOCATION)).await;
        assert_eq!(row_ids(&page.body).len(), count, "{form}");
    }

    // What cannot be read is 400 (ADR 7 §4), in words.
    for (path, text) in [
        (
            format!("{VIEW}?sort=nothing"),
            "The request could not be read.",
        ),
        (
            format!("{VIEW}?filter=%25%25"),
            "The request could not be read.",
        ),
        (format!("{VIEW}?filter=e30"), "not a valid condition"),
        (
            format!("{VIEW}?after=nonsense"),
            "The request could not be read.",
        ),
        (
            format!("{VIEW}/rows?after=nonsense"),
            "The request could not be read.",
        ),
        (
            format!("{VIEW}/filter?field=stock&test=eq&value=many"),
            "does not fit the field",
        ),
        (
            format!("{VIEW}/filter?field=stock&test=contains&value=1"),
            "not possible for this field",
        ),
        (
            format!("{VIEW}/filter?field=name&test=eq&value="),
            "does not fit the field",
        ),
        (
            format!("{VIEW}/filter?field=nothing&test=eq&value=x"),
            "The request could not be read.",
        ),
    ] {
        let answer = olga.clone().get(&site, &path).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{path}");
        assert!(answer.body.contains(text), "{path}: {}", answer.body);
    }
    assert_eq!(
        olga.clone()
            .get(&site, "/w/4/a/lab/t/items/v/nothing")
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

// ---------------------------------------------------------------- rights

#[tokio::test]
async fn editors_write_viewers_read_and_strangers_find_nothing() {
    let site = site().await;
    let mut olga = lab(&site).await;
    olga.post(&site, RECORDS, "").await;
    olga.json(
        &site,
        Method::PATCH,
        RECORDS,
        &batch(&[(1, 1, &[("name", "Secret bolt")])]),
    )
    .await;
    let before = stored(&site).await;
    let change = batch(&[(1, 2, &[("name", "x")])]);

    // The editor: cells can be edited, records added and deleted; nothing of the builder.
    let mut alice = Browser::of(&site, "alice").await;
    let page = alice.get(&site, VIEW).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body
            .contains("<td data-f=\"name\" data-kind=\"text\">Secret bolt</td>")
    );
    assert!(page.body.contains("nx-add-record") && page.body.contains("nx-row-delete"));
    assert!(!page.body.contains("/fields") && !page.body.contains("nx-column-menu"));

    // The viewer: every cell read-only, no buttons, and the server refuses what the page does not offer.
    let mut bob = Browser::of(&site, "bob").await;
    let page = bob.get(&site, VIEW).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body
            .contains("<td data-f=\"name\" data-kind=\"text\" data-ro>Secret bolt</td>")
    );
    assert!(!page.body.contains("nx-add-record") && !page.body.contains("nx-row-delete"));
    let mut bob = bob.htmx(&site, None).await;
    assert_eq!(
        bob.json(&site, Method::PATCH, RECORDS, &change)
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        bob.post(&site, RECORDS, "").await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        bob.delete(&site, "/w/4/a/lab/t/items/r/1?rev=2")
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        bob.get(&site, "/w/4/a/lab/t/items/r/1/f/notes")
            .await
            .status,
        StatusCode::FORBIDDEN
    );

    // Carol is in another organization: no page, no rows, no editor, no write.
    let mut carol = Browser::of(&site, "carol").await.htmx(&site, None).await;
    for path in [
        VIEW.to_string(),
        format!("{VIEW}/rows"),
        format!("{VIEW}/filter?field=name&test=eq&value=x"),
        "/w/4/a/lab/t/items/r/1/f/name".to_string(),
    ] {
        let answer = carol.get(&site, &path).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{path}");
        assert!(!answer.body.contains("Secret"), "{path}");
    }
    assert_eq!(
        carol
            .json(&site, Method::PATCH, RECORDS, &change)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        carol.post(&site, RECORDS, "").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        carol
            .delete(&site, "/w/4/a/lab/t/items/r/1?rev=2")
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // Without the token of the session no write, also not for the administrator; nor without a session.
    let mut plain = Browser::of(&site, "olga").await;
    assert_eq!(
        plain
            .json(&site, Method::PATCH, RECORDS, &change)
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        plain
            .send(&site, Method::POST, RECORDS, Some(""))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        plain
            .delete(&site, "/w/4/a/lab/t/items/r/1?rev=2")
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    let mut nobody = Browser::default().with("hx-request", "true");
    assert_eq!(
        nobody.get(&site, VIEW).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        nobody.get(&site, &format!("{VIEW}/rows")).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(stored(&site).await, before);

    // The editor writes.
    let mut alice = alice.htmx(&site, None).await;
    assert_eq!(
        alice
            .json(&site, Method::PATCH, RECORDS, &change)
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(alice.post(&site, RECORDS, "").await.status, StatusCode::OK);
    assert_eq!(
        alice
            .delete(&site, "/w/4/a/lab/t/items/r/2?rev=1")
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(stored(&site).await, "1:3:x:-");
}

#[tokio::test]
async fn columns_are_added_and_changed_from_the_grid_and_lead_back_to_it() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let back = "/w/4/a/lab/t/items/v/all?sort=name";
    // "+" in the grid: the form for a new field in the panel, remembering where it came from.
    let mut panel = olga.clone().with("hx-target", "nx-panel");
    let form = panel
        .get(
            &site,
            &format!("/w/4/a/lab/t/items/fields?new=1&back={back}"),
        )
        .await;
    assert_eq!(form.status, StatusCode::OK);
    assert!(
        form.body.starts_with("<section class=\"nx-panel-body\">"),
        "{}",
        &form.body[..80]
    );
    assert!(form.body.contains(&format!(
        "<input type=\"hidden\" name=\"back\" value=\"{back}\">"
    )));
    let made = olga
        .post(
            &site,
            "/w/4/a/lab/t/items/fields",
            &format!(
                "name=Colour&type=text&back={}",
                back.replace('?', "%3F").replace('=', "%3D")
            ),
        )
        .await;
    assert_eq!(
        (made.status, hx_redirect(&made)),
        (StatusCode::NO_CONTENT, back)
    );
    assert!(olga.clone().get(&site, back).await.body.contains("Colour"));

    // The column menu: the field's settings in the panel; saving and trashing lead back too.
    let settings = panel
        .get(
            &site,
            &format!("/w/4/a/lab/t/items/fields/colour?back={back}"),
        )
        .await;
    assert!(
        settings
            .body
            .contains(&format!("<a class=\"nx-panel-close\" href=\"{back}\">"))
    );
    let saved = olga
        .patch(
            &site,
            "/w/4/a/lab/t/items/fields/colour",
            "name=Color&internal_name=colour&type=text&back=/w/4/a/lab/t/items/v/all",
        )
        .await;
    assert_eq!(hx_redirect(&saved), "/w/4/a/lab/t/items/v/all");
    let asked = olga
        .delete(
            &site,
            "/w/4/a/lab/t/items/fields/colour?back=/w/4/a/lab/t/items/v/all",
        )
        .await;
    assert_eq!(asked.status, StatusCode::CONFLICT);
    assert!(
        asked
            .body
            .contains("fields/colour?confirm=1&amp;back=/w/4/a/lab/t/items/v/all\"")
    );
    let gone = olga
        .delete(
            &site,
            "/w/4/a/lab/t/items/fields/colour?confirm=1&back=/w/4/a/lab/t/items/v/all",
        )
        .await;
    assert_eq!(hx_redirect(&gone), "/w/4/a/lab/t/items/v/all");
    assert!(!olga.clone().get(&site, VIEW).await.body.contains("Color"));

    // "back" is followed only into a view of the same table.
    for elsewhere in [
        "https://evil.example/",
        "//evil.example",
        "/w/4/a/lab/t/other/v/all",
        "/admin",
    ] {
        let saved = olga
            .patch(
                &site,
                "/w/4/a/lab/t/items/fields/name",
                &format!("name=Name&internal_name=name&type=text&searchable=1&back={elsewhere}"),
            )
            .await;
        assert_eq!(
            hx_redirect(&saved),
            "/w/4/a/lab/t/items/fields",
            "{elsewhere}"
        );
    }
}
