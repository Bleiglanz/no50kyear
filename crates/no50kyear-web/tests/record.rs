// SPDX-License-Identifier: MIT OR Apache-2.0

//! The record form through the router, against PostgreSQL: in the panel of
//! a view, on a page of its own, saving, creating and the refusals.
//!
//! The workspace (id 4, app `lab`, table `items`) is created through the
//! pages by Olga, its administrator. Alice is editor, Bob viewer, Carol not
//! a member.

mod common;

use axum::http::StatusCode;
use axum::http::header::LOCATION;
use common::*;
use no50kyear_catalog::testing::scalar_text;

const VIEW: &str = "/w/4/a/lab/t/items/v/all";
const TABLE: &str = "/w/4/a/lab/t/items";

fn hx_redirect(answer: &Answer) -> &str {
    answer.header("hx-redirect")
}

/// Olga's browser, sending like htmx. The table has the fields name
/// (required), stock, active, since, opens, seen and notes.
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
        ("Opens", "time"),
        ("Seen", "datetime"),
        ("Notes", "multiline"),
    ] {
        like_htmx
            .post(
                site,
                &format!("{TABLE}/fields"),
                &format!("name={name}&type={ty}"),
            )
            .await;
    }
    let required = like_htmx
        .patch(
            site,
            &format!("{TABLE}/fields/name"),
            "name=Name&internal_name=name&type=text&required=1&searchable=1",
        )
        .await;
    assert_eq!(required.status, StatusCode::NO_CONTENT);
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    site.t
        .owner_sql(
            "INSERT INTO meta.membership \
             SELECT 4, id, CASE email WHEN 'alice@example.org' THEN 'editor' ELSE 'viewer' END \
             FROM meta.usr WHERE email IN ('alice@example.org', 'bob@example.org'); \
             UPDATE meta.usr SET time_zone = 'Europe/Berlin' WHERE email = 'olga@example.org'",
        )
        .await;
    // The time zone is read with the session: a new login.
    Browser::of(site, "olga").await.htmx(site, None).await
}

async fn stored(site: &Site) -> String {
    scalar_text(
        &site.t,
        "SELECT coalesce(string_agg(concat_ws('|', id, rev, name, stock, active, since, opens, seen AT TIME ZONE 'UTC', notes), ' / ' ORDER BY id), '') FROM ws_4_v.items",
    )
    .await
}

const FULL: &str = "_form=1&back=%2Fw%2F4%2Fa%2Flab%2Ft%2Fitems%2Fv%2Fall&f.name=Hex+bolt&f.stock=1%2C250.50&f.active=true&f.since=2026-02-03&f.opens=08%3A30&f.seen=2026-07-15T14%3A00&f.notes=one%0D%0Atwo";

#[tokio::test]
async fn a_record_is_created_shown_and_changed_with_its_form() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let mut panel = olga.clone().with("hx-target", "nx-panel");

    // "New record" in the grid opens the empty form in the panel.
    let page = Browser::of(&site, "olga").await.get(&site, VIEW).await;
    assert!(page.body.contains("<a class=\"nx-add-record\" href=\"/w/4/a/lab/t/items/v/all/r/new\" hx-get=\"/w/4/a/lab/t/items/v/all/r/new\" hx-target=\"#nx-panel\" hx-push-url=\"true\">New record</a>"));
    let form = panel.get(&site, &format!("{VIEW}/r/new")).await;
    assert_eq!(form.status, StatusCode::OK);
    assert!(
        form.body
            .starts_with("<section class=\"nx-panel-body\" id=\"nx-record\">"),
        "{}",
        &form.body[..90]
    );
    assert!(form.body.contains("<h2>New record</h2>"));
    assert!(
        form.body
            .contains("hx-post=\"/w/4/a/lab/t/items/records?view=all\" hx-target=\"#nx-record\"")
    );
    // The fields in the order of the catalog, each with the control of its type.
    let order: Vec<usize> = [
        "name=\"f.name\"",
        "name=\"f.stock\"",
        "name=\"f.active\"",
        "name=\"f.since\"",
        "name=\"f.opens\"",
        "name=\"f.seen\"",
        "name=\"f.notes\"",
    ]
    .iter()
    .map(|c| {
        form.body
            .find(c)
            .unwrap_or_else(|| panic!("{c} is missing"))
    })
    .collect();
    assert!(order.windows(2).all(|p| p[0] < p[1]));
    assert!(
        form.body
            .contains("<input type=\"text\" name=\"f.name\" value=\"\" required>")
    );
    assert!(form.body.contains("<select name=\"f.active\">"));
    assert!(
        form.body
            .contains("<input type=\"date\" name=\"f.since\" value=\"\">")
    );
    assert!(
        form.body
            .contains("<input type=\"time\" name=\"f.opens\" value=\"\">")
    );
    assert!(
        form.body
            .contains("<input type=\"datetime-local\" name=\"f.seen\" value=\"\">")
    );
    assert!(
        form.body
            .contains("<textarea name=\"f.notes\" rows=\"5\"></textarea>")
    );

    // Sent empty: the form again, the message at its field, nothing created.
    let answer = olga
        .post(
            &site,
            &format!("{TABLE}/records?view=all"),
            "_form=1&f.name=&f.stock=twelve&f.notes=kept",
        )
        .await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        answer
            .body
            .starts_with("<section class=\"nx-panel-body\" id=\"nx-record\">")
    );
    assert!(answer.body.contains("name=\"f.stock\" value=\"twelve\" aria-invalid=\"true\"><span class=\"nx-field-error\" role=\"alert\">This is not a number.</span>"));
    assert!(
        answer
            .body
            .contains("<textarea name=\"f.notes\" rows=\"5\">kept</textarea>")
    );
    let answer = olga
        .post(
            &site,
            &format!("{TABLE}/records?view=all"),
            "_form=1&f.name=&f.stock=12",
        )
        .await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(answer.body.contains("aria-invalid=\"true\"><span class=\"nx-field-error\" role=\"alert\">This field is required.</span>"));
    assert!(answer.body.contains("name=\"f.stock\" value=\"12\""));
    assert_eq!(stored(&site).await, "");

    // Filled in: created, and on to the view it came from.
    let answer = olga
        .post(&site, &format!("{TABLE}/records?view=all"), FULL)
        .await;
    assert_eq!(
        (answer.status, hx_redirect(&answer)),
        (StatusCode::NO_CONTENT, VIEW)
    );
    // The date-time was typed in Olga's time zone (Berlin, summer) and is stored as the instant.
    assert_eq!(
        stored(&site).await,
        "1|1|Hex bolt|1250.50|t|2026-02-03|08:30:00|2026-07-15 12:00:00|one\ntwo"
    );

    // The row in the grid opens the record; the address is the view with the record in the panel.
    let page = Browser::of(&site, "olga")
        .await
        .get(&site, &format!("{VIEW}/r/1?sort=-name"))
        .await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("<title>Hex bolt · Lab</title>"));
    assert!(page.body.contains("<table id=\"nx-grid\""));
    assert!(page.body.contains(
        "hx-get=\"/w/4/a/lab/t/items/v/all/r/1\" hx-target=\"#nx-panel\" hx-push-url=\"true\""
    ));
    assert!(page.body.contains("<aside id=\"nx-panel\" aria-label=\"Settings panel\"><section class=\"nx-panel-body\" id=\"nx-record\">"));
    // Closing leads back to the view as it was sorted.
    assert!(
        page.body
            .contains("<a class=\"nx-panel-close\" href=\"/w/4/a/lab/t/items/v/all?sort=-name\">")
    );
    // The values in the form, as its controls want them.
    let form = panel.get(&site, &format!("{VIEW}/r/1")).await;
    assert!(
        form.body
            .starts_with("<section class=\"nx-panel-body\" id=\"nx-record\">")
    );
    assert!(!form.body.contains("nx-grid"));
    assert!(form.body.contains("hx-patch=\"/w/4/a/lab/t/items/r/1\""));
    assert!(
        form.body
            .contains("<input type=\"hidden\" name=\"rev\" value=\"1\">")
    );
    assert!(
        form.body
            .contains("name=\"f.name\" value=\"Hex bolt\" required>")
    );
    assert!(form.body.contains("name=\"f.stock\" value=\"1,250.50\">"));
    assert!(
        form.body
            .contains("<option value=\"true\" selected>Yes</option>")
    );
    assert!(form.body.contains("name=\"f.since\" value=\"2026-02-03\">"));
    assert!(form.body.contains("name=\"f.opens\" value=\"08:30\">"));
    assert!(
        form.body
            .contains("name=\"f.seen\" value=\"2026-07-15T14:00\">")
    );
    assert!(
        form.body
            .contains("<textarea name=\"f.notes\" rows=\"5\">one\ntwo</textarea>")
    );
    assert!(form.body.contains("Last changed: 2026-"));
    // The record on a page of its own.
    let own = Browser::of(&site, "olga")
        .await
        .get(&site, &format!("{TABLE}/r/1"))
        .await;
    assert_eq!(own.status, StatusCode::OK);
    assert!(
        own.body
            .contains("<main id=\"nx-content\"><section class=\"nx-panel-body\" id=\"nx-record\">")
    );
    assert!(!own.body.contains("nx-grid\""));

    // Saving: all fields at once, with the revision of the form.
    let change = "_form=1&back=%2Fw%2F4%2Fa%2Flab%2Ft%2Fitems%2Fv%2Fall%3Fsort%3D-name&rev=1&f.name=Hex+bolt+M8&f.stock=&f.active=false&f.since=2026-02-03&f.opens=08%3A30&f.seen=2026-07-15T14%3A00&f.notes=one%0D%0Atwo";
    let answer = olga.patch(&site, &format!("{TABLE}/r/1"), change).await;
    assert_eq!(
        (answer.status, hx_redirect(&answer)),
        (
            StatusCode::NO_CONTENT,
            "/w/4/a/lab/t/items/v/all?sort=-name"
        )
    );
    assert_eq!(
        stored(&site).await,
        "1|2|Hex bolt M8|f|2026-02-03|08:30:00|2026-07-15 12:00:00|one\ntwo"
    );
    // The same form again, as it was filled from revision 1: the record has moved on.
    let answer = olga
        .patch(&site, &format!("{TABLE}/r/1"), &change.replace("M8", "M10"))
        .await;
    assert_eq!(answer.status, StatusCode::CONFLICT);
    assert!(
        answer
            .body
            .starts_with("<section class=\"nx-panel-body\" id=\"nx-record\">")
    );
    assert!(
        answer
            .body
            .contains("Someone else has changed this record in the meantime. Nothing was saved.")
    );
    // What was typed is still there, and so is the old revision: saving again is refused again.
    assert!(
        answer
            .body
            .contains("name=\"f.name\" value=\"Hex bolt M10\"")
    );
    assert!(
        answer
            .body
            .contains("<input type=\"hidden\" name=\"rev\" value=\"1\">")
    );
    // Not valid: messages at the fields, input kept, nothing saved.
    let bad = "_form=1&rev=2&f.name=&f.stock=abc&f.since=2026-02-31&f.seen=nonsense";
    let answer = olga.patch(&site, &format!("{TABLE}/r/1"), bad).await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    for message in [
        "This is not a number.",
        "This is not a date.",
        "This is not a date with a time.",
    ] {
        assert!(answer.body.contains(message), "{message}");
    }
    let answer = olga
        .patch(&site, &format!("{TABLE}/r/1"), "_form=1&rev=2&f.name=")
        .await;
    assert!(answer.body.contains("This field is required."));
    assert_eq!(
        scalar_text(&site.t, "SELECT name || rev FROM ws_4_v.items").await,
        "Hex bolt M82"
    );
    // Without "back" a save leads to the record's own page; a field that is not in the form is left alone.
    let answer = olga
        .patch(&site, &format!("{TABLE}/r/1"), "_form=1&rev=2&f.name=Bolt")
        .await;
    assert_eq!(hx_redirect(&answer), "/w/4/a/lab/t/items/r/1");
    assert_eq!(
        scalar_text(&site.t, "SELECT name || rev || notes FROM ws_4_v.items").await,
        "Bolt3one\ntwo"
    );

    // Deleting from the form leads back to the view.
    let answer = olga
        .delete(
            &site,
            &format!("{TABLE}/r/1?rev=3&back=%2Fw%2F4%2Fa%2Flab%2Ft%2Fitems%2Fv%2Fall"),
        )
        .await;
    assert_eq!(
        (answer.status, hx_redirect(&answer)),
        (StatusCode::NO_CONTENT, VIEW)
    );
    assert_eq!(stored(&site).await, "");
    for path in [
        format!("{VIEW}/r/1"),
        format!("{TABLE}/r/1"),
        format!("{VIEW}/r/x"),
        format!("{TABLE}/r/0"),
    ] {
        assert_eq!(
            olga.get(&site, &path).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
}

#[tokio::test]
async fn the_form_follows_the_rights_and_the_language_of_its_reader() {
    let site = site().await;
    let mut olga = lab(&site).await;
    olga.post(&site, &format!("{TABLE}/records?view=all"), FULL)
        .await;
    let before = stored(&site).await;
    let change = "_form=1&rev=1&f.name=Changed";

    // The viewer reads the record as text: no controls, no buttons; the server refuses the rest.
    let mut bob = Browser::of(&site, "bob")
        .await
        .htmx(&site, Some("nx-panel"))
        .await;
    let form = bob.get(&site, &format!("{VIEW}/r/1")).await;
    assert_eq!(form.status, StatusCode::OK);
    assert!(
        form.body
            .contains("<span class=\"nx-field-value\" data-f=\"name\">Hex bolt</span>")
    );
    assert!(
        form.body
            .contains("<span class=\"nx-field-value\" data-f=\"active\">Yes</span>")
    );
    for absent in [
        "<input type=\"text\"",
        "<textarea",
        "hx-patch",
        "hx-delete",
        "<button",
    ] {
        assert!(!form.body.contains(absent), "{absent}");
    }
    assert_eq!(
        bob.get(&site, &format!("{VIEW}/r/new")).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        bob.patch(&site, &format!("{TABLE}/r/1"), change)
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        bob.post(
            &site,
            &format!("{TABLE}/records?view=all"),
            "_form=1&f.name=x"
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );

    // Carol is in another organization.
    let mut carol = Browser::of(&site, "carol").await.htmx(&site, None).await;
    for path in [
        format!("{VIEW}/r/1"),
        format!("{VIEW}/r/new"),
        format!("{TABLE}/r/1"),
    ] {
        let answer = carol.get(&site, &path).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{path}");
        assert!(!answer.body.contains("Hex"));
    }
    assert_eq!(
        carol
            .patch(&site, &format!("{TABLE}/r/1"), change)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        carol
            .post(
                &site,
                &format!("{TABLE}/records?view=all"),
                "_form=1&f.name=x"
            )
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    // No token, no save.
    let mut plain = Browser::of(&site, "olga").await;
    assert_eq!(
        plain
            .patch(&site, &format!("{TABLE}/r/1"), change)
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(stored(&site).await, before);

    // The editor reads German and UTC: numbers her way, the date-time in her zone.
    site.t
        .owner_sql("UPDATE meta.usr SET locale = 'de', time_zone = 'UTC' WHERE email = 'alice@example.org'")
        .await;
    let mut alice = Browser::of(&site, "alice")
        .await
        .htmx(&site, Some("nx-panel"))
        .await;
    let form = alice.get(&site, &format!("{VIEW}/r/1")).await;
    assert!(form.body.contains("name=\"f.stock\" value=\"1.250,50\">"));
    assert!(
        form.body
            .contains("name=\"f.seen\" value=\"2026-07-15T12:00\">")
    );
    assert!(form.body.contains("Zuletzt geändert:"));
    // She saves the form unchanged: every value survives the trip through her language, and nothing is written.
    let unchanged = "_form=1&rev=1&f.name=Hex+bolt&f.stock=1.250%2C50&f.active=true&f.since=2026-02-03&f.opens=08%3A30&f.seen=2026-07-15T12%3A00&f.notes=one%0D%0Atwo";
    let answer = alice.patch(&site, &format!("{TABLE}/r/1"), unchanged).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    assert_eq!(stored(&site).await, before);
    let answer = alice
        .patch(
            &site,
            &format!("{TABLE}/r/1"),
            &unchanged.replace("1.250%2C50", "2%2C5"),
        )
        .await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT stock::text || '/' || rev FROM ws_4_v.items"
        )
        .await,
        "2.5/2"
    );

    // A plain form post without JavaScript creates a record too.
    let mut plain = Browser::of(&site, "olga").await;
    let page = plain.get(&site, &format!("{TABLE}/r/new")).await;
    assert_eq!(page.status, StatusCode::OK);
    let answer = plain
        .post(
            &site,
            &format!("{TABLE}/records?view=all"),
            &format!("_csrf={}&_form=1&f.name=Plain", page.csrf()),
        )
        .await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER);
    assert_eq!(answer.header(LOCATION), VIEW);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(name, ',' ORDER BY id) FROM ws_4_v.items"
        )
        .await,
        "Hex bolt,Plain"
    );
}

#[tokio::test]
async fn the_history_of_a_record_is_shown_and_a_value_can_be_put_back() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let back = "%2Fw%2F4%2Fa%2Flab%2Ft%2Fitems%2Fv%2Fall";
    olga.post(&site, &format!("{TABLE}/records?view=all"), FULL)
        .await;
    // Alice changes two fields, Olga one.
    let mut alice = Browser::of(&site, "alice").await.htmx(&site, None).await;
    alice
        .patch(
            &site,
            &format!("{TABLE}/r/1"),
            "_form=1&rev=1&f.name=Hex+bolt&f.stock=40&f.active=false",
        )
        .await;
    olga.patch(
        &site,
        &format!("{TABLE}/r/1"),
        "_form=1&rev=2&f.name=Hex+bolt+M8",
    )
    .await;

    // The form has the two tabs; the history tab keeps the way back to the view.
    let mut panel = olga.clone().with("hx-target", "nx-panel");
    let form = panel.get(&site, &format!("{VIEW}/r/1")).await;
    assert!(
        form.body
            .contains("<nav class=\"nx-tabs\"><a href=\"/w/4/a/lab/t/items/v/all/r/1\"")
    );
    assert!(form.body.contains(&format!(
        "hx-get=\"/w/4/a/lab/t/items/r/1/history?back={}\" hx-target=\"#nx-panel\">History</a>",
        "/w/4/a/lab/t/items/v/all"
    )));

    let history = panel
        .get(&site, &format!("{TABLE}/r/1/history?back={back}"))
        .await;
    assert_eq!(history.status, StatusCode::OK);
    assert!(
        history
            .body
            .starts_with("<section class=\"nx-panel-body\" id=\"nx-record\">"),
        "{}",
        &history.body[..90]
    );
    assert!(history.body.contains("aria-current=\"page\">History</a>"));
    // Three entries, newest first, each with who and what.
    let order: Vec<usize> = ["data-seq=\"3\"", "data-seq=\"2\"", "data-seq=\"1\""]
        .iter()
        .map(|s| {
            history
                .body
                .find(s)
                .unwrap_or_else(|| panic!("{s} is missing"))
        })
        .collect();
    assert!(order.windows(2).all(|p| p[0] < p[1]));
    assert!(
        history
            .body
            .contains("<span class=\"nx-tag\">created</span>")
    );
    assert_eq!(
        history
            .body
            .matches("<span class=\"nx-tag\">changed</span>")
            .count(),
        2
    );
    assert!(history.body.contains(" · olga</p>") && history.body.contains(" · Alice</p>"));
    assert!(history.body.contains(
        "<dt>Stock</dt><dd data-f=\"stock\"><span class=\"nx-history-old\">1,250.50</span> → <span class=\"nx-history-new\">40</span>"
    ));
    assert!(history.body.contains(
        "<span class=\"nx-history-old\">Yes</span> → <span class=\"nx-history-new\">No</span>"
    ));
    assert!(history.body.contains("<span class=\"nx-history-old\">Hex bolt</span> → <span class=\"nx-history-new\">Hex bolt M8</span>"));
    // What was created: the values as they were typed then.
    assert!(
        history
            .body
            .contains("<dt>Notes</dt><dd data-f=\"notes\">one\ntwo</dd>")
    );
    // Three earlier values can be put back, each with the current revision.
    assert_eq!(
        history
            .body
            .matches("hx-post=\"/w/4/a/lab/t/items/r/1/history\"")
            .count(),
        3
    );
    assert!(
        history
            .body
            .contains("<input type=\"hidden\" name=\"rev\" value=\"3\">")
    );

    // The stock goes back to what it was before entry 2.
    let answer = olga
        .post(
            &site,
            &format!("{TABLE}/r/1/history"),
            &format!("seq=2&field=stock&rev=3&back={back}"),
        )
        .await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    assert_eq!(
        hx_redirect(&answer),
        "/w/4/a/lab/t/items/r/1/history?back=/w/4/a/lab/t/items/v/all"
    );
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT name || '|' || stock || '|' || active || '|' || rev FROM ws_4_v.items"
        )
        .await,
        "Hex bolt M8|1250.50|false|4"
    );
    let history = panel.get(&site, &format!("{TABLE}/r/1/history")).await;
    assert!(history.body.contains("data-seq=\"4\""));
    assert!(history.body.contains(
        "<span class=\"nx-history-old\">40</span> → <span class=\"nx-history-new\">1,250.50</span>"
    ));
    // The entry whose old value is the current one offers nothing to put back.
    assert_eq!(history.body.matches("hx-post=").count(), 3);
    // With a revision that is no longer current, or for an entry that did not change the field: refused.
    let stale = olga
        .post(
            &site,
            &format!("{TABLE}/r/1/history"),
            "seq=2&field=active&rev=3",
        )
        .await;
    assert_eq!(stale.status, StatusCode::CONFLICT);
    let nothing = olga
        .post(
            &site,
            &format!("{TABLE}/r/1/history"),
            "seq=3&field=stock&rev=4",
        )
        .await;
    assert_eq!(nothing.status, StatusCode::NOT_FOUND);
    assert!(
        nothing
            .body
            .contains("There is no earlier value of this field to put back.")
    );

    // The viewer reads the history, in his language, and puts nothing back.
    site.t
        .owner_sql("UPDATE meta.usr SET locale = 'de' WHERE email = 'bob@example.org'")
        .await;
    let mut bob = Browser::of(&site, "bob")
        .await
        .htmx(&site, Some("nx-panel"))
        .await;
    let seen = bob.get(&site, &format!("{TABLE}/r/1/history")).await;
    assert_eq!(seen.status, StatusCode::OK);
    assert!(
        seen.body.contains("<span class=\"nx-tag\">geändert</span>")
            && seen.body.contains("1.250,50")
    );
    assert!(!seen.body.contains("hx-post"));
    assert_eq!(
        bob.post(
            &site,
            &format!("{TABLE}/r/1/history"),
            "seq=2&field=active&rev=4"
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
    // Carol finds nothing; without the token nothing is put back.
    let mut carol = Browser::of(&site, "carol").await.htmx(&site, None).await;
    assert_eq!(
        carol
            .get(&site, &format!("{TABLE}/r/1/history"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        carol
            .post(
                &site,
                &format!("{TABLE}/r/1/history"),
                "seq=2&field=active&rev=4"
            )
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let mut plain = Browser::of(&site, "olga").await;
    assert_eq!(
        plain
            .post(
                &site,
                &format!("{TABLE}/r/1/history"),
                "seq=2&field=active&rev=4"
            )
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        scalar_text(&site.t, "SELECT active || '|' || rev FROM ws_4_v.items").await,
        "false|4"
    );

    // After the record is deleted its history is there for the administrator only, on a page of its own.
    alice.delete(&site, &format!("{TABLE}/r/1?rev=4")).await;
    let page = plain.get(&site, &format!("{TABLE}/r/1/history")).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("<h1>Record 1</h1>"));
    assert!(page.body.contains("<span class=\"nx-tag\">deleted</span>"));
    assert!(page.body.contains(" · Alice</p>"));
    assert!(
        !page
            .body
            .contains("hx-post=\"/w/4/a/lab/t/items/r/1/history\"")
            && !page.body.contains("nx-tabs")
    );
    assert_eq!(
        alice
            .get(&site, &format!("{TABLE}/r/1/history"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        plain
            .get(&site, &format!("{TABLE}/r/99/history"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}
