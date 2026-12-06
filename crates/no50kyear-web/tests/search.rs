// SPDX-License-Identifier: MIT OR Apache-2.0

//! Search through the router, against PostgreSQL: the box of a view and the
//! search over the workspace find what the visitor may read, by the fields
//! the visitor may read.
//!
//! The workspace (id 4) is created through the pages by Olga. Alice is
//! editor, Bob viewer, Carol no member.

mod common;

use axum::http::StatusCode;
use common::*;

const VIEW: &str = "/w/4/a/lab/t/items/v/all";
const RECORDS: &str = "/w/4/a/lab/t/items/records?view=all";

fn names(body: &str) -> String {
    body.match_indices("<td data-f=\"name\" data-kind=\"text\"")
        .map(|(at, _)| {
            let rest = &body[at..];
            let from = rest.find('>').unwrap() + 1;
            rest[from..from + rest[from..].find('<').unwrap()].to_string()
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// The labels the workspace search shows, table by table.
fn hits(body: &str) -> String {
    body.split("<section class=\"nx-search-table\" data-table=\"")
        .skip(1)
        .map(|section| {
            let table = &section[..section.find('"').unwrap()];
            let section = &section[..section.find("</section>").unwrap()];
            let labels: Vec<&str> = section
                .split("<li><a href=\"")
                .skip(1)
                .map(|item| {
                    let from = item.find('>').unwrap() + 1;
                    &item[from..from + item[from..].find('<').unwrap()]
                })
                .collect();
            format!("{table}: {}", labels.join(","))
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Items").await;
    for (name, ty) in [("Name", "text"), ("Notes", "text"), ("Stock", "number")] {
        olga.post(
            site,
            "/w/4/a/lab/t/items/fields",
            &format!("name={name}&type={ty}"),
        )
        .await;
    }
    // The notes are for editors only.
    let limited = olga
        .patch(
            site,
            "/w/4/a/lab/t/items/fields/notes",
            "name=Notes&internal_name=notes&type=text&searchable=1&read_limit=1&read.editor=1",
        )
        .await;
    assert_eq!(limited.status, StatusCode::NO_CONTENT, "{}", limited.body);
    // A second app with a table of its own, closed to viewers.
    olga.post(site, "/w/4/apps", "name=Office").await;
    olga.post(site, "/w/4/a/office/tables", "name=People").await;
    olga.post(site, "/w/4/a/office/t/people/fields", "name=Name&type=text")
        .await;
    let closed = olga
        .patch(
            site,
            "/w/4/a/office",
            "name=Office&internal_name=office&access_limit=1&access.editor=1",
        )
        .await;
    assert_eq!(closed.status, StatusCode::NO_CONTENT, "{}", closed.body);
    site.t
        .owner_sql(
            "INSERT INTO meta.membership \
             SELECT 4, id, CASE email WHEN 'alice@example.org' THEN 'editor' ELSE 'viewer' END \
             FROM meta.usr WHERE email IN ('alice@example.org', 'bob@example.org')",
        )
        .await;
    for (name, notes, stock) in [
        ("Hex+bolt+M8", "rusty+secret", "12.50"),
        ("Hex+nut", "shiny", "7"),
        ("Washer", "spare+for+the+bolt", ""),
        ("K-204%2Fb", "", ""),
    ] {
        let made = olga
            .post(
                site,
                RECORDS,
                &format!("_form=1&back=&f.name={name}&f.notes={notes}&f.stock={stock}"),
            )
            .await;
        assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    }
    for name in ["Bolton", "Ada"] {
        olga.post(
            site,
            "/w/4/a/office/t/people/records?view=all",
            &format!("_form=1&back=&f.name={name}"),
        )
        .await;
    }
    olga
}

#[tokio::test]
async fn the_search_of_a_view_finds_words_in_the_fields_the_visitor_reads() {
    let site = site().await;
    lab(&site).await;
    let mut alice = Browser::of(&site, "alice").await;
    let mut bob = Browser::of(&site, "bob").await;

    // The view has the box; without a search every record is there.
    let page = alice.get(&site, VIEW).await;
    assert!(
        page.body.contains("<input type=\"search\" name=\"q\" value=\"\" placeholder=\"Search …\" aria-label=\"Search in “Items”\">"),
        "{}",
        page.body
    );
    assert_eq!(names(&page.body), "Hex bolt M8,Hex nut,Washer,K-204/b");

    // Alice reads the notes: a word is found in either field, whatever its case;
    // the last word may be the beginning of one; every word must be there.
    for (q, expected) in [
        ("bolt", "Hex bolt M8,Washer"),
        ("BOLT", "Hex bolt M8,Washer"),
        ("hex", "Hex bolt M8,Hex nut"),
        ("hex+bo", "Hex bolt M8"),
        ("bo", "Hex bolt M8,Washer"),
        ("m8", "Hex bolt M8"),
        ("shiny+hex", "Hex nut"),
        ("hex+washer", ""),
        // Inside a word too, from three characters on, every part somewhere.
        ("olt", "Hex bolt M8,Washer"),
        ("OLT+hex", "Hex bolt M8"),
        ("olt+ust", "Hex bolt M8"),
        ("olt+xyz", ""),
        ("ol", ""),
        // The signs of a pattern are text.
        ("ex_", ""),
        ("b%25t", ""),
        // A part number is found as it was written, from its beginning, and
        // by what is inside it.
        ("k-204%2Fb", "K-204/b"),
        ("k-204", "K-204/b"),
        ("204", "K-204/b"),
        // Numbers are not searched: only text fields are.
        ("12.50", ""),
        // Nothing to search for is no search.
        ("%21%3F", "Hex bolt M8,Hex nut,Washer,K-204/b"),
        ("+", "Hex bolt M8,Hex nut,Washer,K-204/b"),
        // Signs of the query language are text: "!hex" is the word, not "not hex".
        ("bolt+%26+%21hex+%3A*", "Hex bolt M8"),
        ("%27%29%3B+--", "Hex bolt M8,Hex nut,Washer,K-204/b"),
    ] {
        let page = alice.get(&site, &format!("{VIEW}?q={q}")).await;
        assert_eq!(page.status, StatusCode::OK, "{q}: {}", page.body);
        assert_eq!(names(&page.body), expected, "{q}");
    }
    // The search stays in the links of the view and beside a filter and an order.
    let page = alice.get(&site, &format!("{VIEW}?q=hex&sort=-name")).await;
    assert_eq!(names(&page.body), "Hex nut,Hex bolt M8");
    assert!(page.body.contains("value=\"hex\""));
    assert!(
        page.body.contains("/v/all?sort=notes&amp;q=hex\""),
        "{}",
        page.body
    );
    assert!(
        page.body
            .contains("<input type=\"hidden\" name=\"q\" value=\"hex\">")
    );
    // The rows that load on their own and the groups are of the found records too.
    let mut as_alice = alice.htmx(&site, None).await;
    let rows = as_alice.get(&site, &format!("{VIEW}/rows?q=washer")).await;
    assert_eq!(names(&rows.body), "Washer");

    // Bob does not read the notes: he neither sees nor finds by them.
    for (q, expected) in [
        ("bolt", "Hex bolt M8"),
        ("rusty", ""),
        ("secret", ""),
        ("spare", ""),
        ("ust", ""),
        ("olt", "Hex bolt M8"),
        ("hex", "Hex bolt M8,Hex nut"),
    ] {
        let page = bob.get(&site, &format!("{VIEW}?q={q}")).await;
        assert_eq!(page.status, StatusCode::OK, "{q}");
        assert_eq!(names(&page.body), expected, "bob: {q}");
        assert!(!page.body.contains("rusty secret"));
    }

    // A table made before there was a search inside words gets it from migration 7.
    let table = no50kyear_catalog::testing::scalar_text(
        &site.t,
        "SELECT physical_name FROM meta.tbl WHERE workspace_id = 4 AND internal_name = 'items'",
    )
    .await;
    site.t
        .owner_sql(&format!("ALTER TABLE ws_4.{table} DROP COLUMN search_text"))
        .await;
    site.t
        .owner_sql(include_str!("../../../migrations/0007_search_text.sql"))
        .await;
    assert_eq!(
        site.t
            .count(&format!(
                "SELECT count(*) FROM pg_indexes WHERE schemaname = 'ws_4' AND indexname = '{table}_search_text'"
            ))
            .await,
        1
    );
    let page = alice.get(&site, &format!("{VIEW}?q=olt")).await;
    assert_eq!(names(&page.body), "Hex bolt M8,Washer");
    // And what is written afterwards is found as well.
    let mut olga = Browser::of(&site, "olga").await;
    let mut olga = olga.htmx(&site, None).await;
    let made = olga
        .post(
            &site,
            RECORDS,
            "_form=1&back=&f.name=Dolt&f.notes=&f.stock=",
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let page = alice.get(&site, &format!("{VIEW}?q=olt")).await;
    assert_eq!(names(&page.body), "Hex bolt M8,Washer,Dolt");
}

#[tokio::test]
async fn the_search_of_the_workspace_goes_through_the_tables_the_visitor_reads() {
    let site = site().await;
    lab(&site).await;
    let mut alice = Browser::of(&site, "alice").await;
    let mut bob = Browser::of(&site, "bob").await;

    // The start page of the workspace leads there.
    let home = alice.get(&site, "/w/4").await;
    assert!(home.body.contains(
        "<form class=\"nx-search\" method=\"get\" action=\"/w/4/search\" role=\"search\">"
    ));
    let page = alice.get(&site, "/w/4/search").await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(hits(&page.body), "");
    assert!(!page.body.contains("Nothing found."));

    // Alice: both tables, each record by its label, linked to itself.
    let page = alice.get(&site, "/w/4/search?q=bol").await;
    assert_eq!(
        hits(&page.body),
        "items: Hex bolt M8,Washer | people: Bolton"
    );
    assert!(
        page.body
            .contains("<li><a href=\"/w/4/a/lab/t/items/r/1\">Hex bolt M8</a></li>")
    );
    assert!(
        page.body
            .contains("<li><a href=\"/w/4/a/office/t/people/r/1\">Bolton</a></li>")
    );
    let page = alice.get(&site, "/w/4/search?q=zebra").await;
    assert!(page.body.contains("Nothing found."));
    // Bob: not the app that is closed to him, not by the field he does not read.
    let page = bob.get(&site, "/w/4/search?q=bol").await;
    assert_eq!(hits(&page.body), "items: Hex bolt M8");
    assert!(!page.body.contains("Bolton") && !page.body.contains("people"));
    assert_eq!(hits(&bob.get(&site, "/w/4/search?q=rusty").await.body), "");

    // More than five in a table: five, and the way to the rest in its view.
    let mut olga = Browser::of(&site, "olga").await;
    let mut olga = olga.htmx(&site, None).await;
    for n in 1..=6 {
        olga.post(&site, RECORDS, &format!("_form=1&back=&f.name=Gasket+{n}"))
            .await;
    }
    let page = alice.get(&site, "/w/4/search?q=gasket").await;
    assert_eq!(
        hits(&page.body),
        "items: Gasket 1,Gasket 2,Gasket 3,Gasket 4,Gasket 5"
    );
    assert!(
        page.body
            .contains("<a class=\"nx-search-more\" href=\"/w/4/a/lab/t/items/v/all?q=gasket\">"),
        "{}",
        page.body
    );

    // Carol is no member: there is no such workspace for her.
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(
        carol.get(&site, "/w/4/search?q=bolt").await.status,
        StatusCode::NOT_FOUND
    );
}

/// (kind of entry, table, record as shown) of the entries a history page lists.
fn entries(body: &str) -> Vec<String> {
    body.split("<li data-seq=\"")
        .skip(1)
        .map(|item| {
            let item = &item[..item.find("</li>").unwrap()];
            let tag = item.split("<span class=\"nx-tag\">").nth(1).unwrap();
            let tag = &tag[..tag.find('<').unwrap()];
            let table = item.split("data-table=\"").nth(1).unwrap();
            let table = &table[..table.find('"').unwrap()];
            let head = &item[..item.find("</p>").unwrap()];
            // The way back of a deleted record (release 1.2) is no label.
            let head = &head[..head
                .find("<a class=\"nx-undelete-link\"")
                .unwrap_or(head.len())];
            let label = match head.rfind("</a>") {
                Some(end) => &head[head[..end].rfind('>').unwrap() + 1..end],
                None => head.rsplit(' ').next().unwrap(),
            };
            format!("{tag} {table} {label}")
        })
        .collect()
}

#[tokio::test]
async fn the_history_of_the_workspace_shows_each_visitor_what_they_may_read() {
    let site = site().await;
    lab(&site).await;
    let mut alice = Browser::of(&site, "alice").await;
    let mut as_alice = alice.htmx(&site, None).await;
    let mut bob = Browser::of(&site, "bob").await;
    let mut olga = Browser::of(&site, "olga").await;

    // The start page leads there. Newest first: the two people, then the four items.
    let home = alice.get(&site, "/w/4").await;
    assert!(home.body.contains(
        "<a class=\"nx-history-link\" href=\"/w/4/history\">History of the workspace</a>"
    ));
    let page = alice.get(&site, "/w/4/history").await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(
        entries(&page.body),
        [
            "created people Ada",
            "created people Bolton",
            "created items K-204/b",
            "created items Washer",
            "created items Hex nut",
            "created items Hex bolt M8",
        ]
    );
    assert!(
        page.body
            .contains("<a href=\"/w/4/a/lab/t/items/r/1/history\">Hex bolt M8</a>")
    );
    assert!(page.body.contains("<dd data-f=\"notes\">rusty secret</dd>"));
    assert!(page.body.contains(" · olga · Items "), "{}", page.body);

    // Alice changes a name, then only the notes of another record; she deletes a third.
    let renamed = as_alice
        .patch(
            &site,
            "/w/4/a/lab/t/items/r/2",
            "_form=1&rev=1&f.name=Hex+nut+M6&f.notes=shiny&f.stock=7",
        )
        .await;
    assert_eq!(renamed.status, StatusCode::NO_CONTENT, "{}", renamed.body);
    let noted = as_alice
        .patch(
            &site,
            "/w/4/a/lab/t/items/r/3",
            "_form=1&rev=1&f.name=Washer&f.notes=for+the+big+bolt&f.stock=",
        )
        .await;
    assert_eq!(noted.status, StatusCode::NO_CONTENT, "{}", noted.body);
    let deleted = as_alice.delete(&site, "/w/4/a/lab/t/items/r/4?rev=1").await;
    assert!(
        deleted.status.is_success(),
        "{}: {}",
        deleted.status,
        deleted.body
    );

    let page = alice.get(&site, "/w/4/history").await;
    // The history of a deleted record is for administrators.
    assert_eq!(
        entries(&page.body)[..4],
        [
            "changed items Washer",
            "changed items Hex nut M6",
            "created people Ada",
            "created people Bolton",
        ]
    );
    assert!(
        page.body.contains("<span class=\"nx-history-old\">Hex nut</span> → <span class=\"nx-history-new\">Hex nut M6</span>"),
        "{}",
        page.body
    );
    let page = olga.get(&site, "/w/4/history").await;
    assert_eq!(entries(&page.body)[0], "deleted items #4");
    assert!(
        page.body.contains("class=\"nx-undelete-link\""),
        "{}",
        page.body
    );
    assert!(page.body.contains("<dd data-f=\"name\">K-204/b</dd>"));

    // Narrowed: by table, by who did it, by day.
    let alice_id = no50kyear_catalog::testing::scalar_text(
        &site.t,
        "SELECT id::text FROM meta.usr WHERE email = 'alice@example.org'",
    )
    .await;
    let page = alice.get(&site, "/w/4/history?table=people").await;
    assert_eq!(
        entries(&page.body),
        ["created people Ada", "created people Bolton"]
    );
    assert!(
        page.body
            .contains("<option value=\"people\" selected>People</option>")
    );
    let page = alice
        .get(&site, &format!("/w/4/history?by={alice_id}"))
        .await;
    assert_eq!(
        entries(&page.body),
        ["changed items Washer", "changed items Hex nut M6"]
    );
    assert!(page.body.contains(&format!(
        "<option value=\"{alice_id}\" selected>Alice</option>"
    )));
    let today = no50kyear_catalog::testing::scalar_text(
        &site.t,
        "SELECT (now() AT TIME ZONE 'Europe/Berlin')::date::text",
    )
    .await;
    let page = alice
        .get(&site, &format!("/w/4/history?from={today}&to={today}"))
        .await;
    assert_eq!(entries(&page.body).len(), 7);
    let page = alice.get(&site, "/w/4/history?to=2020-01-01").await;
    assert!(entries(&page.body).is_empty());
    assert!(
        page.body
            .contains("Nothing happened here that you can see.")
    );
    for bad in ["from=yesterday", "by=alice", "after=x", "table=nothing"] {
        let status = alice
            .get(&site, &format!("/w/4/history?{bad}"))
            .await
            .status;
        assert!(
            matches!(status, StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND),
            "{bad}: {status}"
        );
    }

    // Bob: no table of the closed app, no notes — and no entry that changed nothing else.
    let page = bob.get(&site, "/w/4/history").await;
    assert_eq!(
        entries(&page.body),
        [
            "changed items Hex nut M6",
            "created items Washer",
            "created items Hex nut M6",
            "created items Hex bolt M8",
        ]
    );
    assert!(
        !page.body.contains("data-f=\"notes\"")
            && !page.body.contains("rusty")
            && !page.body.contains("big bolt")
    );
    assert!(!page.body.contains("<option value=\"people\""));
    assert_eq!(
        bob.get(&site, "/w/4/history?table=people").await.status,
        StatusCode::NOT_FOUND
    );

    // More than a page: fifty, and the way to the older ones.
    let physical = no50kyear_catalog::testing::scalar_text(
        &site.t,
        "SELECT physical_name FROM meta.tbl WHERE workspace_id = 4 AND internal_name = 'people'",
    )
    .await;
    let column = no50kyear_catalog::testing::scalar_text(
        &site.t,
        "SELECT f.physical_column FROM meta.field f JOIN meta.tbl t ON t.id = f.tbl_id \
         WHERE t.workspace_id = 4 AND t.internal_name = 'people' AND f.internal_name = 'name'",
    )
    .await;
    site.t
        .owner_sql(&format!(
            "INSERT INTO ws_4.{physical} (created_by, {column}) \
             SELECT '{alice_id}', 'Person ' || n FROM generate_series(1, 60) n"
        ))
        .await;
    let first = alice.get(&site, "/w/4/history?table=people").await;
    let shown = entries(&first.body);
    assert_eq!(shown.len(), 50);
    let more = first
        .body
        .split("<a class=\"nx-history-more\" href=\"")
        .nth(1)
        .expect("a way to older entries");
    let more = more[..more.find('"').unwrap()].replace("&amp;", "&");
    let second = alice.get(&site, &more).await;
    assert_eq!(second.status, StatusCode::OK, "{more}");
    let rest = entries(&second.body);
    assert_eq!(rest.len(), 12);
    assert_eq!(rest[11], "created people Bolton");
    assert!(shown.iter().all(|entry| !rest.contains(entry)));
    assert!(!second.body.contains("nx-history-more"));

    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(
        carol.get(&site, "/w/4/history").await.status,
        StatusCode::NOT_FOUND
    );
}
