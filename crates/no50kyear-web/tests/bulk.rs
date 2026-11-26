// SPDX-License-Identifier: MIT OR Apache-2.0

//! Many records at once through the router, against PostgreSQL: one change
//! for everything a view shows, the deletion of ticked records, and the
//! copy of a record — each all or nothing, each as the visitor may.
//!
//! The workspace (id 4) is created through the pages by Olga. Alice is
//! editor, Bob viewer.

mod common;

use axum::http::StatusCode;
use common::*;
use no50kyear_catalog::testing::scalar_text;

const TABLE: &str = "/w/4/a/lab/t/items";
const VIEW: &str = "/w/4/a/lab/t/items/v/all";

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
        ("Code", "text"),
        ("Stock", "number"),
        ("Shelf", "text"),
    ] {
        olga.post(
            site,
            &format!("{TABLE}/fields"),
            &format!("name={name}&type={ty}"),
        )
        .await;
    }
    let unique = olga
        .patch(
            site,
            &format!("{TABLE}/fields/code"),
            "name=Code&internal_name=code&type=text&unique=1&searchable=1",
        )
        .await;
    assert_eq!(unique.status, StatusCode::NO_CONTENT, "{}", unique.body);
    olga.post(site, "/w/4/a/lab/tables", "name=Parts").await;
    olga.post(site, "/w/4/a/lab/t/parts/fields", "name=Name&type=text")
        .await;
    olga.post(
        site,
        "/w/4/a/lab/t/parts/fields",
        "name=Item&type=link_one&target=items&reverse_name=Parts",
    )
    .await;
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
    for (name, code, stock, shelf) in [
        ("Hex+bolt", "B-1", "5", "A"),
        ("Hex+nut", "N-1", "7", "A"),
        ("Washer", "W-1", "9", "B"),
        ("Spring", "S-1", "", "A"),
    ] {
        olga.post(
            site,
            &format!("{TABLE}/records?view=all"),
            &format!("_form=1&back=&f.name={name}&f.code={code}&f.stock={stock}&f.shelf={shelf}"),
        )
        .await;
    }
    for part in ["Thread", "Head"] {
        olga.post(
            site,
            "/w/4/a/lab/t/parts/records?view=all",
            &format!("_form=1&back=&f.name={part}&f.item=%231"),
        )
        .await;
    }
}

async fn items(site: &Site) -> String {
    scalar_text(
        &site.t,
        "SELECT coalesce(string_agg(concat_ws('|', id, name, coalesce(code, '-'), coalesce(stock::text, '-'), shelf, rev), ' / ' ORDER BY id), '') FROM ws_4_v.items",
    )
    .await
}

#[tokio::test]
async fn many_records_are_changed_deleted_and_copied_all_or_none() {
    let site = site().await;
    lab(&site).await;
    let mut alice = Browser::of(&site, "alice").await;
    let mut as_alice = alice.htmx(&site, None).await;
    let before = items(&site).await;
    assert_eq!(
        before,
        "1|Hex bolt|B-1|5|A|1 / 2|Hex nut|N-1|7|A|1 / 3|Washer|W-1|9|B|1 / 4|Spring|S-1|-|A|1"
    );

    // The view offers the three: a change for all, a tick on every row, the form that deletes them.
    let page = alice.get(&site, &format!("{VIEW}?q=hex")).await;
    assert!(
        page.body
            .contains("<a class=\"nx-bulk\" href=\"/w/4/a/lab/t/items/v/all/bulk?q=hex\""),
        "{}",
        page.body
    );
    assert!(page.body.contains("<input class=\"nx-row-pick\" type=\"checkbox\" name=\"id\" value=\"1\" form=\"nx-selected\""));
    assert!(
        page.body
            .contains("id=\"nx-selected\" hx-delete=\"/w/4/a/lab/t/items/records\"")
    );

    // The panel says how many records the view shows as it is.
    let mut panel = as_alice.clone().with("hx-target", "nx-panel");
    let form = panel.get(&site, &format!("{VIEW}/bulk?q=hex")).await;
    assert_eq!(form.status, StatusCode::OK, "{}", form.body);
    assert!(
        form.body.contains("The view shows 2 records"),
        "{}",
        form.body
    );
    assert!(form.body.contains("<option value=\"stock\">Stock</option>"));

    // One change for those two: the others are not touched, and what has the value already is not written.
    let shelved = as_alice
        .post(&site, &format!("{VIEW}/bulk?q=hex"), "field=stock&value=7")
        .await;
    assert_eq!(shelved.status, StatusCode::NO_CONTENT, "{}", shelved.body);
    assert_eq!(
        shelved.header("hx-redirect"),
        "/w/4/a/lab/t/items/v/all?q=hex"
    );
    assert_eq!(
        items(&site).await,
        "1|Hex bolt|B-1|7|A|2 / 2|Hex nut|N-1|7|A|1 / 3|Washer|W-1|9|B|1 / 4|Spring|S-1|-|A|1"
    );
    // With a filter of the address, and an empty value that empties.
    let filter = "eyJvcCI6ImVxIiwibGVmdCI6eyJvcCI6ImZpZWxkIiwibmFtZSI6InNoZWxmIn0sInJpZ2h0Ijp7Im9wIjoibGl0IiwidHlwZSI6InRleHQiLCJ2YWx1ZSI6IkEifX0";
    let emptied = as_alice
        .post(
            &site,
            &format!("{VIEW}/bulk?filter={filter}"),
            "field=stock&value=",
        )
        .await;
    assert_eq!(emptied.status, StatusCode::NO_CONTENT, "{}", emptied.body);
    assert_eq!(
        items(&site).await,
        "1|Hex bolt|B-1|-|A|3 / 2|Hex nut|N-1|-|A|2 / 3|Washer|W-1|9|B|1 / 4|Spring|S-1|-|A|1"
    );
    let now = items(&site).await;
    // What is no value of the field, and a change the second record cannot take: nothing happens.
    let refused = as_alice
        .post(&site, &format!("{VIEW}/bulk"), "field=stock&value=many")
        .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );
    assert!(
        refused.body.contains("This is not a number.") && refused.body.contains("value=\"many\"")
    );
    let twice = as_alice
        .post(&site, &format!("{VIEW}/bulk"), "field=code&value=SAME")
        .await;
    assert!(
        matches!(
            twice.status,
            StatusCode::UNPROCESSABLE_ENTITY | StatusCode::CONFLICT
        ),
        "{}: {}",
        twice.status,
        twice.body
    );
    assert_eq!(items(&site).await, now);
    let unknown = as_alice
        .post(&site, &format!("{VIEW}/bulk"), "field=nothing&value=1")
        .await;
    assert_eq!(unknown.status, StatusCode::FORBIDDEN);

    // A copy: the values, without the unique code; with its lists, the parts are copied too.
    let form = alice.get(&site, &format!("{TABLE}/r/1")).await;
    assert!(
        form.body
            .contains("hx-post=\"/w/4/a/lab/t/items/r/1/duplicate\""),
        "{}",
        form.body
    );
    assert!(form.body.contains("name=\"lists\" value=\"1\""));
    let copy = as_alice
        .post(&site, &format!("{TABLE}/r/1/duplicate"), "")
        .await;
    assert_eq!(copy.status, StatusCode::NO_CONTENT, "{}", copy.body);
    assert_eq!(copy.header("hx-redirect"), "/w/4/a/lab/t/items/r/5");
    assert!(items(&site).await.ends_with(" / 5|Hex bolt|-|-|A|1"));
    assert_eq!(site.t.count("SELECT count(*) FROM ws_4_v.parts").await, 2);
    let copy = as_alice
        .post(&site, &format!("{TABLE}/r/1/duplicate"), "lists=1")
        .await;
    assert_eq!(copy.header("hx-redirect"), "/w/4/a/lab/t/items/r/6");
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(name || '>' || item, ' ' ORDER BY id) FROM ws_4_v.parts"
        )
        .await,
        "Thread>1 Head>1 Thread>6 Head>6"
    );
    assert_eq!(
        as_alice
            .post(&site, &format!("{TABLE}/r/99/duplicate"), "")
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // The ticked records are deleted — all of them or none.
    let none = as_alice
        .delete(&site, &format!("{TABLE}/records?id=5&id=99&back={VIEW}"))
        .await;
    assert_eq!(none.status, StatusCode::NOT_FOUND, "{}", none.body);
    assert_eq!(site.t.count("SELECT count(*) FROM ws_4_v.items").await, 6);
    // A record that others link to stays, and takes the others with it.
    let held = as_alice
        .delete(&site, &format!("{TABLE}/records?id=5&id=6"))
        .await;
    assert_eq!(held.status, StatusCode::CONFLICT, "{}", held.body);
    assert_eq!(site.t.count("SELECT count(*) FROM ws_4_v.items").await, 6);
    let gone = as_alice
        .delete(
            &site,
            &format!("{TABLE}/records?id=5&id=4&back={VIEW}%3Fq%3Dhex"),
        )
        .await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT, "{}", gone.body);
    assert_eq!(gone.header("hx-redirect"), "/w/4/a/lab/t/items/v/all?q=hex");
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(id::text, ',' ORDER BY id) FROM ws_4_v.items"
        )
        .await,
        "1,2,3,6"
    );
    assert_eq!(
        as_alice
            .delete(&site, &format!("{TABLE}/records"))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );

    // Everything the view shows is deleted after a confirmation that names
    // the number — and only if the view still shows that many.
    let panel = as_alice.get(&site, &format!("{VIEW}/bulk?q=washer")).await;
    assert!(
        panel
            .body
            .contains("hx-delete=\"/w/4/a/lab/t/items/v/all/bulk?q=washer&amp;count=1\"")
            && panel
                .body
                .contains("Delete all 1 records the view shows? This cannot be undone."),
        "{}",
        panel.body
    );
    let other = as_alice
        .delete(&site, &format!("{VIEW}/bulk?q=washer&count=2"))
        .await;
    assert_eq!(other.status, StatusCode::CONFLICT, "{}", other.body);
    assert!(
        other.body.contains("The view shows 1 records now") && other.body.contains("count=1\""),
        "{}",
        other.body
    );
    // A record that others link to stops all of it.
    let held = as_alice
        .delete(&site, &format!("{VIEW}/bulk?count=4"))
        .await;
    assert_eq!(held.status, StatusCode::CONFLICT, "{}", held.body);
    assert_eq!(site.t.count("SELECT count(*) FROM ws_4_v.items").await, 4);
    let gone = as_alice
        .delete(&site, &format!("{VIEW}/bulk?q=washer&count=1"))
        .await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT, "{}", gone.body);
    assert_eq!(
        gone.header("hx-redirect"),
        "/w/4/a/lab/t/items/v/all?q=washer"
    );
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(id::text, ',' ORDER BY id) FROM ws_4_v.items"
        )
        .await,
        "1,2,6"
    );

    // Bob reads: no ticks, no change for all, and none of the three by address.
    let mut bob = Browser::of(&site, "bob").await;
    let page = bob.get(&site, VIEW).await;
    assert!(
        !page.body.contains("nx-row-pick")
            && !page.body.contains("nx-bulk")
            && !page.body.contains("nx-selected")
    );
    assert!(
        !bob.get(&site, &format!("{TABLE}/r/1"))
            .await
            .body
            .contains("/duplicate")
    );
    let mut as_bob = bob.htmx(&site, None).await;
    let state = items(&site).await;
    assert_eq!(
        as_bob.get(&site, &format!("{VIEW}/bulk")).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        as_bob
            .post(&site, &format!("{VIEW}/bulk"), "field=shelf&value=Z")
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        as_bob
            .delete(&site, &format!("{VIEW}/bulk?count=3"))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        as_bob
            .delete(&site, &format!("{TABLE}/records?id=1"))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        as_bob
            .post(&site, &format!("{TABLE}/r/1/duplicate"), "")
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(items(&site).await, state);
}

#[tokio::test]
async fn what_names_a_field_or_a_table_is_listed_before_it_goes() {
    let site = site().await;
    lab(&site).await;
    let mut olga = Browser::of(&site, "olga").await;
    let mut olga = olga.htmx(&site, None).await;
    // A view that orders by the shelf and filters by it, and a form that places it.
    let filter = "eyJvcCI6ImVxIiwibGVmdCI6eyJvcCI6ImZpZWxkIiwibmFtZSI6InNoZWxmIn0sInJpZ2h0Ijp7Im9wIjoibGl0IiwidHlwZSI6InRleHQiLCJ2YWx1ZSI6IkEifX0";
    let made = olga
        .post(
            &site,
            &format!("{TABLE}/views"),
            &format!("from=all&name=Shelf+A&sort=shelf&group=&filter={filter}"),
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let laid = olga
        .put(
            &site,
            &format!("{TABLE}/forms/default"),
            "t.0.label=&t.0.s.0.columns=1&t.0.s.0.i.0.kind=field&t.0.s.0.i.0.field=name&t.0.s.0.i.0.width=1\
             &t.0.s.0.i.1.kind=field&t.0.s.0.i.1.field=shelf&t.0.s.0.i.1.width=1",
        )
        .await;
    assert_eq!(laid.status, StatusCode::NO_CONTENT, "{}", laid.body);

    // Before the shelf goes: the view and the form that name it.
    let asked = olga.delete(&site, &format!("{TABLE}/fields/shelf")).await;
    assert_eq!(asked.status, StatusCode::CONFLICT, "{}", asked.body);
    assert!(asked.body.contains("It is used here:"), "{}", asked.body);
    assert!(
        asked
            .body
            .contains("<li>the view “Shelf A” of “Items”</li>")
    );
    assert!(asked.body.contains("<li>the form of “Items”</li>"));
    // A field nothing names has no such list.
    let asked = olga.delete(&site, &format!("{TABLE}/fields/stock")).await;
    assert_eq!(asked.status, StatusCode::CONFLICT);
    assert!(!asked.body.contains("It is used here:"), "{}", asked.body);
    // The name stands for the records where they are linked.
    let asked = olga.delete(&site, &format!("{TABLE}/fields/name")).await;
    assert!(
        asked.body.contains("the label of the records of “Items”")
            || asked.body.contains("the form of “Items”"),
        "{}",
        asked.body
    );
    // The link of the parts: its other side, the list on the item, goes with it.
    let asked = olga.delete(&site, "/w/4/a/lab/t/parts/fields/item").await;
    assert!(
        asked.body.contains("<li>the link “Parts” of “Items”</li>"),
        "{}",
        asked.body
    );
    // A table that others link to does not go at all while they do: the engine says so.
    let asked = olga.delete(&site, TABLE).await;
    assert!(
        asked.body.contains("other tables link to it"),
        "{}",
        asked.body
    );
}
