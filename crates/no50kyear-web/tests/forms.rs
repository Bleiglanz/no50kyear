// SPDX-License-Identifier: MIT OR Apache-2.0

//! The layout of a form through the router, against PostgreSQL: an
//! administrator arranges it, and the form of a record follows — without
//! giving anyone a field they may not read.
//!
//! The workspace (id 4) is created through the pages by Olga. Alice is
//! editor, Bob viewer.

mod common;

use axum::http::StatusCode;
use common::*;
use no50kyear_catalog::testing::scalar_text;

const TABLE: &str = "/w/4/a/lab/t/items";
const EDITOR: &str = "/w/4/a/lab/t/items/forms/default";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Items").await;
    for (name, ty) in [
        ("Name", "text"),
        ("Stock", "number"),
        ("Notes", "text"),
        ("Secret", "text"),
    ] {
        olga.post(
            site,
            &format!("{TABLE}/fields"),
            &format!("name={name}&type={ty}"),
        )
        .await;
    }
    for (field, settings) in [
        (
            "name",
            "name=Name&internal_name=name&type=text&required=1&searchable=1",
        ),
        (
            "secret",
            "name=Secret&internal_name=secret&type=text&read_limit=1&read.editor=1",
        ),
    ] {
        let changed = olga
            .patch(site, &format!("{TABLE}/fields/{field}"), settings)
            .await;
        assert_eq!(
            changed.status,
            StatusCode::NO_CONTENT,
            "{field}: {}",
            changed.body
        );
    }
    // Parts link to an item: the item has the list of its parts.
    olga.post(site, "/w/4/a/lab/tables", "name=Parts").await;
    olga.post(site, "/w/4/a/lab/t/parts/fields", "name=Name&type=text")
        .await;
    let linked = olga
        .post(
            site,
            "/w/4/a/lab/t/parts/fields",
            "name=Item&type=link_one&target=items&reverse_name=Parts",
        )
        .await;
    assert_eq!(linked.status, StatusCode::NO_CONTENT, "{}", linked.body);
    site.t
        .owner_sql(
            "INSERT INTO meta.membership \
             SELECT 4, id, CASE email WHEN 'alice@example.org' THEN 'editor' ELSE 'viewer' END \
             FROM meta.usr WHERE email IN ('alice@example.org', 'bob@example.org')",
        )
        .await;
    olga.post(
        site,
        &format!("{TABLE}/records?view=all"),
        "_form=1&back=&f.name=Bolt&f.stock=5&f.notes=steel&f.secret=classified",
    )
    .await;
    olga.post(
        site,
        "/w/4/a/lab/t/parts/records?view=all",
        "_form=1&back=&f.name=Thread&f.item=%231",
    )
    .await;
    olga
}

/// The layout the test saves, as the controls of the editor send it.
const LAYOUT: &str = "t.0.label=Main\
    &t.0.s.0.label=Basics&t.0.s.0.columns=2\
    &t.0.s.0.i.0.kind=field&t.0.s.0.i.0.field=name&t.0.s.0.i.0.label=Title&t.0.s.0.i.0.width=2\
    &t.0.s.0.i.1.kind=field&t.0.s.0.i.1.field=stock&t.0.s.0.i.1.label=&t.0.s.0.i.1.width=1&t.0.s.0.i.1.ro=1\
    &t.0.s.1.label=&t.0.s.1.columns=1\
    &t.0.s.1.i.0.kind=heading&t.0.s.1.i.0.text=More\
    &t.0.s.1.i.1.kind=separator\
    &t.0.s.1.i.2.kind=field&t.0.s.1.i.2.field=notes&t.0.s.1.i.2.label=&t.0.s.1.i.2.width=1\
    &t.0.s.1.i.3.kind=links&t.0.s.1.i.3.field=parts\
    &t.1.label=Other\
    &t.1.s.0.label=&t.1.s.0.columns=1\
    &t.1.s.0.i.0.kind=field&t.1.s.0.i.0.field=secret&t.1.s.0.i.0.label=&t.1.s.0.i.0.width=1";

#[tokio::test]
async fn a_form_is_laid_out_by_an_administrator_and_shown_to_each_as_they_may_read() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let mut plain = Browser::of(&site, "olga").await;
    let mut alice = Browser::of(&site, "alice").await;
    let mut bob = Browser::of(&site, "bob").await;

    // Without a layout the form is the fields, one under the other.
    let form = alice.get(&site, &format!("{TABLE}/r/1")).await;
    assert!(!form.body.contains("nx-form-layout"));
    assert!(form.body.contains("name=\"f.stock\""));

    // The editor starts from that form; the fields page leads to it.
    let fields = plain.get(&site, &format!("{TABLE}/fields")).await;
    assert!(
        fields.body.contains(
            "<a class=\"nx-form-link\" href=\"/w/4/a/lab/t/items/forms/default\">Form</a>"
        )
    );
    let page = plain.get(&site, EDITOR).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("<h1>Form of “Items”</h1>"));
    assert!(page.body.contains("This table has no layout of its own"));
    assert_eq!(
        page.body.matches("data-item=").count(),
        5,
        "four fields and the list of parts"
    );
    assert!(
        page.body
            .contains("name=\"t.0.s.0.i.4.kind\" value=\"links\"")
    );
    assert!(!page.body.contains("id=\"nx-form-left\""));

    // The buttons change what the controls hold, and nothing else.
    let start = "t.0.label=&t.0.s.0.label=&t.0.s.0.columns=1\
        &t.0.s.0.i.0.kind=field&t.0.s.0.i.0.field=name&t.0.s.0.i.0.width=1\
        &t.0.s.0.i.1.kind=field&t.0.s.0.i.1.field=stock&t.0.s.0.i.1.width=1";
    let page = plain
        .get(&site, &format!("{EDITOR}?{start}&do=down:0.0.0"))
        .await;
    assert!(
        page.body
            .contains("name=\"t.0.s.0.i.0.field\" value=\"stock\""),
        "{}",
        page.body
    );
    assert!(
        page.body
            .contains("name=\"t.0.s.0.i.1.field\" value=\"name\"")
    );
    // What is not placed is said, the required field with its mark.
    assert!(page.body.contains("<span data-left=\"notes\">Notes</span>"));
    let page = plain
        .get(&site, &format!("{EDITOR}?{start}&do=del:0.0.0"))
        .await;
    assert!(
        page.body
            .contains("<span data-left=\"name\" data-required>Name *</span>"),
        "{}",
        page.body
    );
    let page = plain
        .get(&site, &format!("{EDITOR}?{start}&do=sec:0"))
        .await;
    assert_eq!(page.body.matches("data-section=").count(), 2);
    let page = plain
        .get(
            &site,
            &format!("{EDITOR}?{start}&t.0.s.1.columns=1&new.0.1=heading&do=add:0.1"),
        )
        .await;
    assert!(
        page.body
            .contains("name=\"t.0.s.1.i.0.kind\" value=\"heading\""),
        "{}",
        page.body
    );
    let page = plain
        .get(
            &site,
            &format!("{EDITOR}?{start}&new.0.0=links:parts&do=add:0.0"),
        )
        .await;
    assert!(
        page.body
            .contains("name=\"t.0.s.0.i.2.kind\" value=\"links\"")
    );
    let page = plain.get(&site, &format!("{EDITOR}?{start}&do=tab")).await;
    assert_eq!(page.body.matches("data-tab=").count(), 2);
    assert_eq!(
        site.t.count("SELECT count(*) FROM meta.form_layout").await,
        0
    );

    // Saved: two tabs, a section of two columns, a heading, a separator, the list.
    let saved = olga.put(&site, EDITOR, LAYOUT).await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert_eq!(saved.header("hx-redirect"), EDITOR);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT (def->>'v') || ' ' || jsonb_array_length(def->'tabs') || ' ' || (def #>> '{tabs,0,sections,0,items,0,label}') || ' ' || is_default FROM meta.form_layout"
        )
        .await,
        "1 2 Title true"
    );
    let page = plain.get(&site, EDITOR).await;
    assert!(
        page.body
            .contains("The form of a record is laid out as below.")
    );
    assert!(
        page.body
            .contains("name=\"t.0.s.0.i.1.ro\" value=\"1\" checked")
    );

    // The form of a record follows the layout.
    let form = alice.get(&site, &format!("{TABLE}/r/1")).await;
    assert!(
        form.body.contains(
            "<details class=\"nx-form-tab\" name=\"nx-form-tab\" open><summary>Main</summary>"
        ),
        "{}",
        form.body
    );
    assert!(
        form.body.contains(
            "<details class=\"nx-form-tab\" name=\"nx-form-tab\"><summary>Other</summary>"
        )
    );
    assert!(form.body.contains("<fieldset class=\"nx-form-section\" data-columns=\"2\"><legend>Basics</legend><div class=\"nx-form-item\" data-span=\"2\">"));
    // Another label; a field that is not changed here is text, not a control.
    assert!(form.body.contains("Title") && !form.body.contains(">Name<"));
    assert!(form.body.contains("name=\"f.name\"") && !form.body.contains("name=\"f.stock\""));
    assert!(
        form.body
            .contains("<span class=\"nx-field-value\" data-f=\"stock\">5</span>")
    );
    assert!(form.body.contains("<h3 class=\"nx-form-heading\" data-span=\"1\">More</h3><hr class=\"nx-form-separator\" data-span=\"1\">"));
    // The list of parts stands where the layout puts it, behind the notes.
    let (notes, parts, other) = (
        form.body.find("name=\"f.notes\"").unwrap(),
        form.body.find("Thread").unwrap(),
        form.body.find("<summary>Other</summary>").unwrap(),
    );
    assert!(notes < parts && parts < other);
    assert!(form.body.contains("name=\"f.secret\""));
    // Saving the form works as before; what the form does not send stays.
    let mut as_alice = alice.htmx(&site, None).await;
    let changed = as_alice
        .patch(
            &site,
            &format!("{TABLE}/r/1"),
            "_form=1&rev=1&f.name=Bolt+M8&f.notes=steel&f.secret=classified",
        )
        .await;
    assert_eq!(changed.status, StatusCode::NO_CONTENT, "{}", changed.body);
    assert_eq!(
        scalar_text(&site.t, "SELECT name || '|' || stock FROM ws_4_v.items").await,
        "Bolt M8|5"
    );
    // The form of a new record is laid out too.
    let new = alice.get(&site, &format!("{TABLE}/v/all/r/new")).await;
    assert!(new.body.contains("<summary>Main</summary>") && new.body.contains("name=\"f.name\""));

    // Bob does not read the secret: the layout does not give it to him.
    let form = bob.get(&site, &format!("{TABLE}/r/1")).await;
    assert!(form.body.contains("<summary>Other</summary>"));
    assert!(!form.body.contains("secret") && !form.body.contains("classified"));
    assert!(form.body.contains("Bolt M8"));

    // Layouts that do not hold together are refused, with the editor as it was sent.
    for (layout, text) in [
        (
            LAYOUT.replace("field=notes", "field=name"),
            "is in the form twice",
        ),
        (
            LAYOUT.replace("field=notes", "field=nothing"),
            "has no field “nothing”",
        ),
        (
            LAYOUT.replace("t.0.s.1.i.2.width=1", "t.0.s.1.i.2.width=3"),
            "wider than its section",
        ),
        (
            LAYOUT.replace(
                "kind=links&t.0.s.1.i.3.field=parts",
                "kind=links&t.0.s.1.i.3.field=stock",
            ),
            "has no field “stock”",
        ),
        (
            LAYOUT.replace("text=More", "text="),
            "A heading needs a text",
        ),
        ("x=1".to_string(), "1 to 10 tabs"),
    ] {
        let refused = olga.put(&site, EDITOR, &format!("rev=1&{layout}")).await;
        assert_eq!(
            refused.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{text}: {}",
            refused.body
        );
        assert!(refused.body.contains(text), "{text}: {}", refused.body);
    }
    // A change against an old revision, and a change of someone who is no administrator.
    let again = olga.put(&site, EDITOR, &format!("rev=1&{LAYOUT}")).await;
    assert_eq!(again.status, StatusCode::NO_CONTENT, "{}", again.body);
    let stale = olga.put(&site, EDITOR, &format!("rev=1&{LAYOUT}")).await;
    assert_eq!(stale.status, StatusCode::CONFLICT, "{}", stale.body);
    assert_eq!(alice.get(&site, EDITOR).await.status, StatusCode::FORBIDDEN);
    assert_eq!(
        as_alice.put(&site, EDITOR, LAYOUT).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        plain
            .get(&site, "/w/4/a/lab/t/items/forms/Not%20a%20name")
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // Back to the automatic form.
    let reset = olga.put(&site, EDITOR, "auto=1").await;
    assert_eq!(reset.status, StatusCode::NO_CONTENT, "{}", reset.body);
    assert_eq!(
        site.t.count("SELECT count(*) FROM meta.form_layout").await,
        0
    );
    let form = alice.get(&site, &format!("{TABLE}/r/1")).await;
    assert!(!form.body.contains("nx-form-layout") && form.body.contains("name=\"f.stock\""));
}

#[tokio::test]
async fn a_field_of_the_form_is_shown_or_changed_only_where_its_condition_holds() {
    let site = site().await;
    let mut olga = lab(&site).await;
    // Notes are shown only for an item with stock; the stock is changed only while the name is "open".
    let layout = "rev=1&t.0.label=&t.0.s.0.label=&t.0.s.0.columns=1\
        &t.0.s.0.i.0.kind=field&t.0.s.0.i.0.field=name&t.0.s.0.i.0.label=&t.0.s.0.i.0.width=1\
        &t.0.s.0.i.1.kind=field&t.0.s.0.i.1.field=stock&t.0.s.0.i.1.label=&t.0.s.0.i.1.width=1\
        &t.0.s.0.i.1.ef=name&t.0.s.0.i.1.et=eq&t.0.s.0.i.1.ev=open\
        &t.0.s.0.i.2.kind=field&t.0.s.0.i.2.field=notes&t.0.s.0.i.2.label=&t.0.s.0.i.2.width=1\
        &t.0.s.0.i.2.vf=stock&t.0.s.0.i.2.vt=gt&t.0.s.0.i.2.vv=0";
    // A condition whose value does not fit its field is refused.
    let refused = olga
        .put(&site, EDITOR, &layout.replace("vv=0", "vv=many"))
        .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );
    let saved = olga.put(&site, EDITOR, layout).await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    // The editor shows them as they were saved.
    let mut page = Browser::of(&site, "olga").await;
    let editor = page.get(&site, EDITOR).await;
    assert!(
        editor
            .body
            .contains("name=\"t.0.s.0.i.1.ev\" value=\"open\""),
        "{}",
        editor.body
    );

    let made = olga
        .post(
            &site,
            &format!("{TABLE}/records?view=all"),
            "_form=1&back=&f.name=open&f.stock=0&f.notes=hidden+text",
        )
        .await;
    assert!(made.status.is_success(), "{}", made.body);
    // No stock: the notes were not shown, so they were not taken.
    let form = page.get(&site, &format!("{TABLE}/v/all/r/1")).await;
    assert!(!form.body.contains("hidden text"), "{}", form.body);
    // The form carries the conditions for its script.
    assert!(
        form.body
            .contains("data-visible-if=\"{&quot;c&quot;:&quot;f.stock&quot;"),
        "{}",
        form.body
    );
    assert!(form.body.contains("js/conditions."));
    // While the name is "open", the stock can change; the notes are taken now.
    let changed = olga
        .patch(
            &site,
            &format!("{TABLE}/r/1"),
            "_form=1&rev=1&f.name=open&f.stock=5&f.notes=kept",
        )
        .await;
    assert_eq!(changed.status, StatusCode::NO_CONTENT, "{}", changed.body);
    // Closed: the stock may not change any more.
    let closed = olga
        .patch(
            &site,
            &format!("{TABLE}/r/1"),
            "_form=1&rev=2&f.name=closed&f.stock=5&f.notes=kept",
        )
        .await;
    assert_eq!(closed.status, StatusCode::NO_CONTENT, "{}", closed.body);
    let refused = olga
        .patch(
            &site,
            &format!("{TABLE}/r/1"),
            "_form=1&rev=3&f.name=closed&f.stock=9&f.notes=kept",
        )
        .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );
    assert!(
        refused.body.contains("cannot be changed now"),
        "{}",
        refused.body
    );
    let form = page.get(&site, &format!("{TABLE}/v/all/r/1")).await;
    assert!(form.body.contains("kept"), "{}", form.body);
}

/// Release 1.2 (PROGRESS Q166 (9), (10)): a section shown only where its
/// condition holds (its fields then not taken), a linked record shown in
/// the form as its reader sees it, items moved by dragging, and a layout
/// for members of some roles.
#[tokio::test]
async fn sections_have_conditions_layouts_go_by_role_and_a_linked_record_is_shown_in_the_form() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let layout = "t.0.label=&t.0.s.0.label=&t.0.s.0.columns=1\
        &t.0.s.0.i.0.kind=field&t.0.s.0.i.0.field=name&t.0.s.0.i.0.label=&t.0.s.0.i.0.width=1\
        &t.0.s.0.i.1.kind=field&t.0.s.0.i.1.field=stock&t.0.s.0.i.1.label=&t.0.s.0.i.1.width=1\
        &t.0.s.1.label=Stocked&t.0.s.1.columns=1&t.0.s.1.vf=stock&t.0.s.1.vt=gt&t.0.s.1.vv=0\
        &t.0.s.1.i.0.kind=field&t.0.s.1.i.0.field=notes&t.0.s.1.i.0.label=&t.0.s.1.i.0.width=1";
    let saved = olga.put(&site, EDITOR, layout).await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let made = olga
        .post(
            &site,
            &format!("{TABLE}/records?view=all"),
            "_form=1&back=&f.name=Empty&f.stock=0&f.notes=not+taken",
        )
        .await;
    assert!(made.status.is_success(), "{}", made.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT coalesce(notes, '-') FROM ws_4_v.items WHERE name = 'Empty'"
        )
        .await,
        "-"
    );
    let mut page = Browser::of(&site, "olga").await;
    let form = page.get(&site, &format!("{TABLE}/v/all/r/1")).await;
    assert!(
        form.body.contains("nx-form-section nx-cond"),
        "{}",
        form.body
    );

    // Dragged: the stock to the start of the second section.
    let moved = page
        .get(&site, &format!("{EDITOR}?{layout}&do=move%3A0.0.1%3E0.1.0"))
        .await;
    assert!(
        moved
            .body
            .contains("name=\"t.0.s.1.i.0.field\" value=\"stock\""),
        "{}",
        moved.body
    );
    assert!(moved.body.contains("data-drag=\"0.1.0\""));
    assert!(moved.body.contains("js/formdesign."));

    // A layout for viewers: only the name. Without roles it is refused.
    let mine = "/w/4/a/lab/t/items/forms/for_viewers";
    let only_name = "t.0.label=&t.0.s.0.label=&t.0.s.0.columns=1\
        &t.0.s.0.i.0.kind=field&t.0.s.0.i.0.field=name&t.0.s.0.i.0.label=&t.0.s.0.i.0.width=1";
    let refused = olga.put(&site, mine, only_name).await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        refused.body.contains("Choose the roles"),
        "{}",
        refused.body
    );
    let mut bob = Browser::of(&site, "bob").await;
    let before = bob.get(&site, &format!("{TABLE}/v/all/r/1")).await;
    assert!(
        before.body.contains("nx-field-value\" data-f=\"stock\""),
        "{}",
        before.body
    );
    let saved = olga
        .put(&site, mine, &format!("{only_name}&roles=viewer"))
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let after = bob.get(&site, &format!("{TABLE}/v/all/r/1")).await;
    assert!(
        !after.body.contains("nx-field-value\" data-f=\"stock\""),
        "{}",
        after.body
    );
    let mut alice = Browser::of(&site, "alice").await;
    let editor_form = alice.get(&site, &format!("{TABLE}/v/all/r/1")).await;
    assert!(editor_form.body.contains("name=\"f.stock\""));
    let listed = page.get(&site, EDITOR).await;
    assert!(listed.body.contains("forms/for_viewers"), "{}", listed.body);

    // The part's form shows its item, as each reads it.
    let parts = "t.0.label=&t.0.s.0.label=&t.0.s.0.columns=1\
        &t.0.s.0.i.0.kind=field&t.0.s.0.i.0.field=name&t.0.s.0.i.0.label=&t.0.s.0.i.0.width=1\
        &t.0.s.0.i.1.kind=embedded&t.0.s.0.i.1.field=item";
    let saved = olga
        .put(&site, "/w/4/a/lab/t/parts/forms/default", parts)
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let part = alice.get(&site, "/w/4/a/lab/t/parts/v/all/r/1").await;
    assert!(
        part.body.contains("/w/4/a/lab/t/items/r/1/card"),
        "{}",
        part.body
    );
    let card = alice.get(&site, "/w/4/a/lab/t/items/r/1/card").await;
    assert_eq!(card.status, StatusCode::OK);
    assert!(card.body.contains("Bolt") && card.body.contains("classified"));
    let card = bob.get(&site, "/w/4/a/lab/t/items/r/1/card").await;
    assert!(card.body.contains("Bolt") && !card.body.contains("classified"));
    let none = alice.get(&site, "/w/4/a/lab/t/items/r/99/card").await;
    assert_eq!(none.status, StatusCode::NOT_FOUND);
    // An embedded item names a link to one record.
    let wrong = olga
        .put(
            &site,
            "/w/4/a/lab/t/parts/forms/default",
            &parts
                .replace("field=item", "field=name")
                .replace("i.0.field=name", "i.0.field=item"),
        )
        .await;
    assert_eq!(wrong.status, StatusCode::UNPROCESSABLE_ENTITY);
}
