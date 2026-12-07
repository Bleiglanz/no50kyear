// SPDX-License-Identifier: MIT OR Apache-2.0

//! Links between records through the router, against PostgreSQL: making the
//! fields, the link in grid and form with its picker, the list of the
//! records that link to one, the set of records joined with one, and what
//! deleting a linked record does.
//!
//! The workspace (id 4, app `lab`) is created through the pages by Olga,
//! its administrator, with the tables `items`, `categories` and `tags`,
//! each with a `name`. Alice is editor, Bob viewer, Carol not a member.

mod common;

use axum::http::header::LOCATION;
use axum::http::{Method, StatusCode};
use common::*;
use no50kyear_catalog::testing::scalar_text;

const APP: &str = "/w/4/a/lab";
const ITEMS: &str = "/w/4/a/lab/t/items";
const CATEGORIES: &str = "/w/4/a/lab/t/categories";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut like_htmx = olga.htmx(site, None).await;
    like_htmx
        .post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    like_htmx.post(site, "/w/4/apps", "name=Lab").await;
    for table in ["Items", "Categories", "Tags"] {
        like_htmx
            .post(site, &format!("{APP}/tables"), &format!("name={table}"))
            .await;
        like_htmx
            .post(
                site,
                &format!("{APP}/t/{}/fields", table.to_lowercase()),
                "name=Name&type=text",
            )
            .await;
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

async fn add(site: &Site, who: &mut Browser, table: &str, form: &str) {
    let saved = who
        .post(
            site,
            &format!("{APP}/t/{table}/records?view=all"),
            &format!("_form=1&back=&{form}"),
        )
        .await;
    assert_eq!(
        saved.status,
        StatusCode::NO_CONTENT,
        "{table} {form}: {}",
        saved.body
    );
}

/// `name>category[tags]` of every item, by id.
async fn rows(site: &Site, junction: &str) -> String {
    scalar_text(
        &site.t,
        &format!(
            "SELECT coalesce(string_agg(i.name || '>' || coalesce(i.category::text, '-') || '[' || \
               coalesce((SELECT string_agg(j.b_id::text, ',' ORDER BY j.b_id) FROM ws_4.{junction} j WHERE j.a_id = i.id), '') || ']', \
               ' ' ORDER BY i.id), '') FROM ws_4_v.items i"
        ),
    )
    .await
}

fn set(id: i64, rev: i64, field: &str, value: &str) -> String {
    serde_json::json!({ "rows": [{ "id": id, "rev": rev, "set": { field: value } }] }).to_string()
}

#[tokio::test]
async fn records_are_linked_shown_picked_and_listed() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let fields = format!("{ITEMS}/fields");

    // The form for a new field offers the tables to link to.
    let page = olga.clone().get(&site, &format!("{fields}?new=1")).await;
    assert!(
        page.body
            .contains("<option value=\"link_one\">Link to a record</option>")
    );
    assert!(
        page.body
            .contains("<option value=\"categories\">Categories</option>")
    );
    // A link needs its table.
    let refused = olga
        .post(&site, &fields, "name=Category&type=link_one")
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        refused
            .body
            .contains("Choose the table the field links to.")
    );
    let made = olga
        .post(
            &site,
            &fields,
            "name=Category&type=link_one&target=categories&reverse_name=Its+items",
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let made = olga
        .post(
            &site,
            &fields,
            "name=Tags&type=link_many&target=tags&many_to_many=1",
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    let junction = scalar_text(
        &site.t,
        "SELECT junction_name FROM meta.relation WHERE workspace_id = 4 AND kind = 'many_to_many'",
    )
    .await;
    // Both sides are fields: the list of items on a category, the orders... of a tag.
    let page = olga.clone().get(&site, &fields).await;
    assert!(
        page.body
            .contains("<span class=\"nx-note\" data-link-target>→ Categories</span>")
    );
    let page = olga
        .clone()
        .get(&site, &format!("{CATEGORIES}/fields"))
        .await;
    assert!(
        page.body.contains("data-field=\"its_items\""),
        "{}",
        page.body
    );
    assert!(page.body.contains("List of linked records"));
    let page = olga
        .clone()
        .get(&site, &format!("{APP}/t/tags/fields"))
        .await;
    assert!(page.body.contains("data-field=\"items\""));

    // The settings of the link: where it goes, and what a deletion does.
    let mut panel = olga.clone().with("hx-target", "nx-panel");
    let form = panel.get(&site, &format!("{fields}/category")).await;
    assert!(
        form.body.contains("Links to “Categories”."),
        "{}",
        form.body
    );
    assert!(form.body.contains("<option value=\"restrict\" selected>"));
    assert!(!form.body.contains("name=\"default\""));
    assert!(!form.body.contains("name=\"searchable\""));
    let form = panel
        .get(&site, &format!("{CATEGORIES}/fields/its_items"))
        .await;
    assert_eq!(form.status, StatusCode::OK);
    assert!(!form.body.contains("name=\"required\""));

    for name in ["Screws", "Nuts", "Bolts"] {
        add(&site, &mut olga, "categories", &format!("f.name={name}")).await;
    }
    for name in ["Red", "Blue"] {
        add(&site, &mut olga, "tags", &format!("f.name={name}")).await;
    }

    // The form of an item: a select of the categories with a search, and the tags to tick.
    let form = panel.get(&site, &format!("{ITEMS}/v/all/r/new")).await;
    assert!(form.body.contains(
        "<select name=\"f.category\"><option value=\"\" selected></option><option value=\"#1\">Screws</option><option value=\"#2\">Nuts</option><option value=\"#3\">Bolts</option></select>"
    ), "{}", form.body);
    assert!(
        form.body
            .contains("hx-get=\"/w/4/a/lab/t/items/pick/category\"")
    );
    assert!(form.body.contains(
        "<select name=\"f.tags\" multiple size=\"6\"><option value=\"#1\">Red</option><option value=\"#2\">Blue</option></select>"
    ), "{}", form.body);
    // The search answers with the options that match.
    let found = olga.get(&site, &format!("{ITEMS}/pick/category?q=S")).await;
    assert_eq!(found.status, StatusCode::OK);
    assert_eq!(
        found.body,
        "<option value=\"\"></option><option value=\"#1\">Screws</option><option value=\"#2\">Nuts</option><option value=\"#3\">Bolts</option>"
    );
    let found = olga
        .get(&site, &format!("{ITEMS}/pick/category?q=scr"))
        .await;
    assert_eq!(
        found.body,
        "<option value=\"\"></option><option value=\"#1\">Screws</option>"
    );
    let none = olga.get(&site, &format!("{ITEMS}/pick/name")).await;
    assert_eq!(none.status, StatusCode::NOT_FOUND);

    add(
        &site,
        &mut olga,
        "items",
        "f.name=M8&f.category=%231&f.tags=&f.tags=%231&f.tags=%232",
    )
    .await;
    add(&site, &mut olga, "items", "f.name=M6&f.category=&f.tags=").await;
    assert_eq!(rows(&site, &junction).await, "M8>1[1,2] M6>-[]");
    // A record that is not there cannot be linked, nor joined.
    for (form, message) in [
        ("f.name=X&f.category=%2399", "This record does not exist"),
        ("f.name=X&f.tags=%2399", "This record does not exist"),
        ("f.name=X&f.category=Nope", "This record does not exist"),
    ] {
        let refused = olga
            .post(
                &site,
                &format!("{ITEMS}/records?view=all"),
                &format!("_form=1&back=&{form}"),
            )
            .await;
        assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY, "{form}");
        assert!(refused.body.contains(message), "{form}: {}", refused.body);
    }
    assert_eq!(rows(&site, &junction).await, "M8>1[1,2] M6>-[]");

    // The grid names the linked record and leads to it.
    let grid = olga.clone().get(&site, &format!("{ITEMS}/v/all")).await;
    assert!(grid.body.contains(
        "<td data-f=\"category\" data-kind=\"other\" data-raw=\"#1\"><a class=\"nx-link\" href=\"/w/4/a/lab/t/categories/r/1\">Screws</a></td>"
    ), "{}", grid.body);
    assert!(grid.body.contains("?sort=category\">Category</a>"));
    // The list of tags is no column of the grid.
    assert!(!grid.body.contains("data-f=\"tags\""));
    // Its editor is a select of the records; a cell takes a number or a label.
    let editor = olga.get(&site, &format!("{ITEMS}/r/1/f/category")).await;
    assert_eq!(
        editor.body,
        "<select name=\"value\" aria-label=\"Category\"><option value=\"\"></option><option value=\"#1\" selected>Screws</option><option value=\"#2\">Nuts</option><option value=\"#3\">Bolts</option></select>"
    );
    let records = format!("{ITEMS}/records?view=all");
    let typed = olga
        .json(
            &site,
            Method::PATCH,
            &records,
            &set(2, 1, "category", "nuts"),
        )
        .await;
    assert_eq!(typed.status, StatusCode::OK, "{}", typed.body);
    assert!(
        typed
            .body
            .contains("href=\"/w/4/a/lab/t/categories/r/2\">Nuts</a>")
    );
    let typed = olga
        .json(&site, Method::PATCH, &records, &set(2, 2, "category", "#3"))
        .await;
    assert_eq!(typed.status, StatusCode::OK, "{}", typed.body);
    for bad in ["Nope", "#99"] {
        let refused = olga
            .json(&site, Method::PATCH, &records, &set(2, 3, "category", bad))
            .await;
        assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
        assert!(
            refused.body.contains("title=\"This record does not exist"),
            "{}",
            refused.body
        );
    }
    assert_eq!(rows(&site, &junction).await, "M8>1[1,2] M6>3[]");

    // The form of the item: its category chosen, its tags ticked; saving changes both.
    let form = panel.get(&site, &format!("{ITEMS}/v/all/r/1")).await;
    assert!(
        form.body
            .contains("<option value=\"#1\" selected>Screws</option>")
    );
    assert!(
        form.body
            .contains("<option value=\"#2\" selected>Blue</option>")
    );
    let saved = olga
        .patch(
            &site,
            &format!("{ITEMS}/r/1"),
            "_form=1&back=&rev=1&f.name=M8&f.category=%232&f.tags=&f.tags=%232",
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert_eq!(rows(&site, &junction).await, "M8>2[2] M6>3[]");
    // The other sides: a category lists its items, a tag has its items to tick.
    let category = panel.get(&site, &format!("{CATEGORIES}/v/all/r/2")).await;
    assert!(category.body.contains(
        "<div class=\"nx-field nx-linked\" data-f=\"its_items\"><span class=\"nx-field-label\">Its items</span><div class=\"nx-linked-list\" hx-get=\"/w/4/a/lab/t/categories/r/2/list/its_items\" hx-trigger=\"load\" hx-target=\"this\" hx-swap=\"innerHTML\"><ul><li><a class=\"nx-link\" href=\"/w/4/a/lab/t/items/r/1\">M8</a></li></ul></div></div>"
    ), "{}", category.body);
    let category = panel.get(&site, &format!("{CATEGORIES}/v/all/r/1")).await;
    assert!(
        category
            .body
            .contains("<span class=\"nx-note\">None.</span>")
    );
    let tag = panel.get(&site, &format!("{APP}/t/tags/v/all/r/2")).await;
    assert!(tag.body.contains("<select name=\"f.items\" multiple size=\"6\"><option value=\"#1\" selected>M8</option><option value=\"#2\">M6</option></select>"), "{}", tag.body);

    // The filter by a linked record, by label or number.
    for (value, found) in [("Nuts", "M8"), ("%233", "M6")] {
        let to = olga
            .clone()
            .get(
                &site,
                &format!("{ITEMS}/v/all/filter?field=category&test=eq&value={value}"),
            )
            .await;
        assert_eq!(to.status, StatusCode::SEE_OTHER, "{value}: {}", to.body);
        let page = olga.clone().get(&site, to.header(LOCATION)).await;
        assert!(page.body.contains(&format!(
            "<td data-f=\"name\" data-kind=\"text\">{found}</td>"
        )));
        assert_eq!(page.body.matches("<tr id=\"r").count(), 1, "{value}");
    }

    // A linked record stays while it is linked; the settings can say otherwise.
    let held = olga.delete(&site, &format!("{CATEGORIES}/r/2?rev=1")).await;
    assert_eq!(held.status, StatusCode::CONFLICT);
    assert!(
        held.body.contains("Other records still link to this one."),
        "{}",
        held.body
    );
    let changed = olga
        .patch(
            &site,
            &format!("{fields}/category"),
            "name=Category&internal_name=category&type=link_one&on_delete=set_null",
        )
        .await;
    assert_eq!(changed.status, StatusCode::NO_CONTENT, "{}", changed.body);
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    let gone = olga.delete(&site, &format!("{CATEGORIES}/r/2?rev=1")).await;
    assert!(gone.status.is_success(), "{} {}", gone.status, gone.body);
    assert_eq!(rows(&site, &junction).await, "M8>-[2] M6>3[]");

    // What stands for a record is chosen in the settings of its table.
    let page = olga
        .clone()
        .get(&site, &format!("{CATEGORIES}/fields"))
        .await;
    assert!(page.body.contains("<select name=\"display_field\">"));
    assert!(
        page.body
            .contains("<option value=\"\" selected>(the first text field)</option>")
    );

    // Bob reads: the link leads on, the list is shown, nothing can be changed.
    let mut bob_browser = Browser::of(&site, "bob").await;
    let mut as_bob = bob_browser.htmx(&site, Some("nx-panel")).await;
    let form = as_bob.get(&site, &format!("{ITEMS}/v/all/r/2")).await;
    assert!(form.body.contains(
        "<span class=\"nx-field-value\" data-f=\"category\"><a class=\"nx-link\" href=\"/w/4/a/lab/t/categories/r/3\">Bolts</a></span>"
    ), "{}", form.body);
    assert!(!form.body.contains("name=\"f.tags\""));
    assert!(form.body.contains("data-f=\"tags\""));
    let denied = as_bob
        .json(&site, Method::PATCH, &records, &set(2, 3, "category", "#1"))
        .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN);
    // Alice edits records and makes no fields.
    let mut alice_browser = Browser::of(&site, "alice").await;
    let mut as_alice = alice_browser.htmx(&site, None).await;
    let typed = as_alice
        .json(
            &site,
            Method::PATCH,
            &records,
            &set(1, 2, "category", "Screws"),
        )
        .await;
    assert_eq!(typed.status, StatusCode::OK, "{}", typed.body);
    let denied = as_alice
        .post(&site, &fields, "name=More&type=link_one&target=tags")
        .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN);
    // Carol finds nothing.
    let mut carol = Browser::of(&site, "carol").await;
    for path in [
        format!("{ITEMS}/pick/category?q=S"),
        format!("{CATEGORIES}/r/1"),
    ] {
        let answer = carol.get(&site, &path).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{path}");
        assert!(!answer.body.contains("Screws"));
    }
}

/// A condition as the form of the rules carries it: base64 for addresses, without padding.
fn encoded(text: &str) -> String {
    const SIGNS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in text.as_bytes().chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (at, b)| n | (u32::from(*b) << (16 - 8 * at)));
        for at in 0..=chunk.len() {
            out.push(SIGNS[((n >> (18 - 6 * at)) & 63) as usize] as char);
        }
    }
    out
}

#[tokio::test]
async fn a_deletion_takes_linked_records_along_only_if_the_visitor_could_delete_them() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let made = olga
        .post(
            &site,
            &format!("{ITEMS}/fields"),
            "name=Category&type=link_one&target=categories",
        )
        .await;
    assert!(made.status.is_success(), "{}", made.body);
    let cascade = olga
        .patch(
            &site,
            &format!("{ITEMS}/fields/category"),
            "name=Category&internal_name=category&type=link_one&on_delete=cascade",
        )
        .await;
    assert_eq!(cascade.status, StatusCode::NO_CONTENT, "{}", cascade.body);
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    for name in ["Screws", "Nuts", "Washers"] {
        add(&site, &mut olga, "categories", &format!("f.name={name}")).await;
    }
    for (name, category) in [("M8", 1), ("Secret", 1), ("M6", 2), ("Ring", 3)] {
        add(
            &site,
            &mut olga,
            "items",
            &format!("f.name={name}&f.category=%23{category}"),
        )
        .await;
    }
    let items = || async {
        scalar_text(
            &site.t,
            "SELECT coalesce(string_agg(name, ',' ORDER BY id), '') FROM ws_4_v.items",
        )
        .await
    };
    // The view is ordered by the label of the linked record, not by its
    // number: Nuts, Screws, Washers — and the other way round.
    let names = |body: &str| -> String {
        body.match_indices("<td data-f=\"name\" data-kind=\"text\"")
            .map(|(at, _)| {
                let rest = &body[at..];
                let from = rest.find('>').unwrap() + 1;
                rest[from..from + rest[from..].find('<').unwrap()].to_string()
            })
            .collect::<Vec<_>>()
            .join(",")
    };
    let mut plain = Browser::of(&site, "olga").await;
    let page = plain.get(&site, &format!("{ITEMS}/v/all")).await;
    assert!(
        page.body
            .contains("href=\"/w/4/a/lab/t/items/v/all?sort=category\">Category</a>"),
        "{}",
        page.body
    );
    let page = plain
        .get(&site, &format!("{ITEMS}/v/all?sort=category"))
        .await;
    assert_eq!(names(&page.body), "M6,M8,Secret,Ring");
    let page = plain
        .get(&site, &format!("{ITEMS}/v/all?sort=-category"))
        .await;
    assert_eq!(names(&page.body), "Ring,Secret,M8,M6");
    let page = plain
        .get(&site, &format!("{ITEMS}/v/all?sort=category,-name"))
        .await;
    assert_eq!(names(&page.body), "M6,Secret,M8,Ring");

    // The form of a category has the items that link to it as a small grid,
    // loaded into the list, with a link that adds one.
    let form = plain.get(&site, &format!("{CATEGORIES}/v/all/r/1")).await;
    assert!(
        form.body
            .contains("hx-get=\"/w/4/a/lab/t/categories/r/1/list/items\" hx-trigger=\"load\" hx-target=\"this\" hx-swap=\"innerHTML\""),
        "{}",
        form.body
    );
    let list = plain
        .get(&site, &format!("{CATEGORIES}/r/1/list/items"))
        .await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    assert!(
        list.body.contains("<th>Name</th></tr></thead>")
            && list.body.contains("href=\"/w/4/a/lab/t/items/r/1\">M8</a>")
            && list
                .body
                .contains("href=\"/w/4/a/lab/t/items/r/2\">Secret</a>")
            && !list.body.contains("M6"),
        "{}",
        list.body
    );
    let add = "/w/4/a/lab/t/items/v/all/r/new?f.category=%231&back=/w/4/a/lab/t/categories/r/1";
    assert!(
        list.body.contains(&format!(
            "<a class=\"nx-add-linked\" href=\"{}\">",
            add.replace('&', "&amp;")
        )),
        "{}",
        list.body
    );
    // The new item comes with its category chosen, and leads back to the category.
    let new = plain.get(&site, add).await;
    assert_eq!(new.status, StatusCode::OK, "{}", new.body);
    assert!(
        new.body
            .contains("<option value=\"#1\" selected>Screws</option>")
            && new
                .body
                .contains("name=\"back\" value=\"/w/4/a/lab/t/categories/r/1\""),
        "{}",
        new.body
    );
    // Somewhere else it does not lead.
    let elsewhere = plain
        .get(
            &site,
            "/w/4/a/lab/t/items/v/all/r/new?f.category=%231&back=https://example.org/",
        )
        .await;
    assert!(
        !elsewhere.body.contains("https://example.org"),
        "{}",
        elsewhere.body
    );
    for path in [
        format!("{CATEGORIES}/r/1/list/nothing"),
        format!("{CATEGORIES}/r/99/list/items"),
        format!("{ITEMS}/r/1/list/category"),
    ] {
        assert_eq!(
            plain.get(&site, &path).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }

    let all = "roles.read.editor=1&roles.create.editor=1&roles.edit.editor=1&roles.delete.editor=1";
    let rules = olga.put(&site, &format!("{CATEGORIES}/rules"), all).await;
    assert_eq!(rules.status, StatusCode::NO_CONTENT, "{}", rules.body);
    let mut alice_browser = Browser::of(&site, "alice").await;
    let mut alice = alice_browser.htmx(&site, None).await;

    // Editors may not delete items: a category that has items stays, with them.
    let rules = olga
        .put(
            &site,
            &format!("{ITEMS}/rules"),
            "roles.read.editor=1&roles.create.editor=1&roles.edit.editor=1",
        )
        .await;
    assert_eq!(rules.status, StatusCode::NO_CONTENT, "{}", rules.body);
    let refused = alice
        .delete(&site, &format!("{CATEGORIES}/r/2?rev=1"))
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    assert!(
        refused
            .body
            .contains("you are not allowed to delete all of those"),
        "{}",
        refused.body
    );
    assert_eq!(items().await, "M8,Secret,M6,Ring");

    // Editors delete items, but do not see the one called Secret: the
    // category it links to stays, with all its items — also the one they see.
    let hidden = encoded(
        r#"{"op":"ne","left":{"op":"field","name":"name"},"right":{"op":"lit","type":"text","value":"Secret"}}"#,
    );
    let rules = olga
        .put(
            &site,
            &format!("{ITEMS}/rules"),
            &format!("{all}&cond.read={hidden}"),
        )
        .await;
    assert_eq!(rules.status, StatusCode::NO_CONTENT, "{}", rules.body);
    let refused = alice
        .delete(&site, &format!("{CATEGORIES}/r/1?rev=1"))
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    assert_eq!(items().await, "M8,Secret,M6,Ring");
    assert_eq!(
        site.t.count("SELECT count(*) FROM ws_4_v.categories").await,
        3
    );
    // The small grid shows her the items she reads, and a stranger nothing.
    let list = alice
        .get(&site, &format!("{CATEGORIES}/r/1/list/items"))
        .await;
    assert!(
        list.body.contains(">M8</a>") && !list.body.contains("Secret"),
        "{}",
        list.body
    );
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(
        carol
            .get(&site, &format!("{CATEGORIES}/r/1/list/items"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    // Among several, one such record stops all of them.
    let refused = alice
        .delete(&site, &format!("{CATEGORIES}/records?id=2&id=1"))
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    assert_eq!(items().await, "M8,Secret,M6,Ring");

    // A category whose items she can all delete goes, and they with it — as
    // her deletions, in the history under her name.
    let gone = alice
        .delete(&site, &format!("{CATEGORIES}/r/2?rev=1"))
        .await;
    assert!(gone.status.is_success(), "{} {}", gone.status, gone.body);
    assert_eq!(items().await, "M8,Secret,Ring");
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(u.email, ',' ORDER BY h.seq) FROM ws_4.history h JOIN meta.usr u ON u.id = h.\"by\" \
             WHERE h.op = 'delete'"
        )
        .await,
        "alice@example.org,alice@example.org"
    );
    // An administrator deletes what there is.
    let gone = olga.delete(&site, &format!("{CATEGORIES}/r/1?rev=1")).await;
    assert!(gone.status.is_success(), "{} {}", gone.status, gone.body);
    assert_eq!(items().await, "Ring");
    // A stale revision deletes nothing, not the linked records either.
    let stale = olga.delete(&site, &format!("{CATEGORIES}/r/3?rev=7")).await;
    assert_eq!(stale.status, StatusCode::CONFLICT, "{}", stale.body);
    assert_eq!(items().await, "Ring");
}

/// Release 1.3 (PROGRESS Q167 (6)): a table whose records belong to a
/// record of another by a cascading link is listed under it on the app's
/// page; a link that does not cascade leaves it at the top.
#[tokio::test]
async fn a_subtable_stands_under_its_parent_in_the_list_of_tables() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let made = olga
        .post(
            &site,
            &format!("{ITEMS}/fields"),
            "name=Category&type=link_one&target=categories",
        )
        .await;
    assert!(made.status.is_success(), "{}", made.body);
    let card = |t: &str| format!("data-table=\"{t}\"");
    let page = olga.get(&site, APP).await;
    assert!(
        !page.body.contains("nx-subtables"),
        "not yet: {}",
        page.body
    );
    let cascade = olga
        .patch(
            &site,
            &format!("{ITEMS}/fields/category"),
            "name=Category&internal_name=category&type=link_one&on_delete=cascade",
        )
        .await;
    assert_eq!(cascade.status, StatusCode::NO_CONTENT, "{}", cascade.body);
    let mut bob = Browser::of(&site, "bob").await;
    let page = bob.get(&site, APP).await;
    let family = page
        .body
        .find("<div class=\"nx-table-family\">")
        .expect("a family");
    let body = &page.body[family..];
    let (parent, child, tags) = (
        body.find(&card("categories")).unwrap(),
        body.find(&card("items")).unwrap(),
        page.body.find(&card("tags")).unwrap(),
    );
    assert!(parent < child, "the parent first");
    assert!(body[..child].contains("<div class=\"nx-subtables\""));
    assert!(
        body.contains("data-table=\"items\" data-depth=\"1\""),
        "{body}"
    );
    assert!(
        tags > family + child,
        "tags stays at the top, after the family"
    );
}

/// Release 1.3 (PROGRESS Q167 (7)): a linked record is changed in the form
/// of another — its card swaps to an editor saved with its own revision —
/// and the rows of the records that link to one are changed in place, each
/// only by whoever may change it.
#[tokio::test]
async fn a_linked_record_is_changed_in_the_form_of_another() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let made = olga
        .post(
            &site,
            &format!("{ITEMS}/fields"),
            "name=Category&type=link_one&target=categories",
        )
        .await;
    assert!(made.status.is_success(), "{}", made.body);
    add(&site, &mut olga, "categories", "f.name=Screws").await;
    add(&site, &mut olga, "items", "f.name=Bolt&f.category=%231").await;
    let card = format!("{CATEGORIES}/r/1/card");

    let view = olga.get(&site, &card).await;
    assert!(
        view.body.contains(&format!("hx-get=\"{card}?edit=1\"")),
        "{}",
        view.body
    );
    let editor = olga.get(&site, &format!("{card}?edit=1")).await;
    assert_eq!(editor.status, StatusCode::OK);
    assert!(
        editor
            .body
            .contains("name=\"card.1.f.name\" value=\"Screws\""),
        "{}",
        editor.body
    );
    assert!(editor.body.contains("name=\"card.1.rev\" value=\"1\""));
    // The form around it sends other fields too; only the card's count.
    let saved = olga
        .patch(
            &site,
            &card,
            "card.1.rev=1&card.1.f.name=Bolts+and+screws&f.name=Not+this&card.2.rev=7&card.2.f.name=Other",
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    assert!(saved.body.contains("Bolts and screws"), "{}", saved.body);
    assert_eq!(
        scalar_text(&site.t, "SELECT name || ' ' || rev FROM ws_4_v.categories").await,
        "Bolts and screws 2"
    );
    // Changed meanwhile: a conflict, nothing saved.
    // The editor again, with the message and the revision as it is now.
    let stale = olga
        .patch(&site, &card, "card.1.rev=1&card.1.f.name=Old")
        .await;
    assert_eq!(
        stale.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        stale.body
    );
    assert!(
        stale.body.contains("changed this record in the meantime"),
        "{}",
        stale.body
    );
    assert!(stale.body.contains("name=\"card.1.rev\" value=\"2\""));
    assert_eq!(
        scalar_text(&site.t, "SELECT name FROM ws_4_v.categories").await,
        "Bolts and screws"
    );

    // A viewer sees the card, not the editor, and cannot save.
    let mut bob = Browser::of(&site, "bob").await;
    let theirs = bob.get(&site, &card).await;
    assert_eq!(theirs.status, StatusCode::OK);
    assert!(!theirs.body.contains("edit=1"), "{}", theirs.body);
    assert_eq!(
        bob.get(&site, &format!("{card}?edit=1")).await.status,
        StatusCode::FORBIDDEN
    );
    let refused = bob
        .patch(&site, &card, "card.1.rev=2&card.1.f.name=Mine")
        .await;
    assert!(refused.status.is_client_error(), "{}", refused.body);
    assert_eq!(
        scalar_text(&site.t, "SELECT name FROM ws_4_v.categories").await,
        "Bolts and screws"
    );

    // The list of the records that link to the category: a row to its editor.
    let list = olga
        .get(&site, &format!("{CATEGORIES}/r/1/list/items"))
        .await;
    let row = format!("{ITEMS}/r/1/card?edit=1&amp;row=1");
    assert!(
        list.body.contains(&format!("hx-get=\"{row}\"")),
        "{}",
        list.body
    );
    let editor = olga
        .get(&site, &format!("{ITEMS}/r/1/card?edit=1&row=1"))
        .await;
    assert!(
        editor.body.starts_with("<tr class=\"nx-linked-edit\""),
        "{}",
        editor.body
    );
    let saved = olga
        .patch(
            &site,
            &format!("{ITEMS}/r/1/card"),
            "card.1.rev=1&card.1.f.name=Bolt+M8",
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    assert_eq!(
        scalar_text(&site.t, "SELECT name FROM ws_4_v.items").await,
        "Bolt M8"
    );
    let list = bob
        .get(&site, &format!("{CATEGORIES}/r/1/list/items"))
        .await;
    assert!(!list.body.contains("edit=1"), "{}", list.body);
}
