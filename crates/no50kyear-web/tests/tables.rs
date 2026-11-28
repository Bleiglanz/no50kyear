// SPDX-License-Identifier: MIT OR Apache-2.0

//! Tables, fields and the structure log through the router, against
//! PostgreSQL.
//!
//! The workspace of these tests is created through the pages by Olga, who
//! administers organization 1, so it has a real schema (id 4, app `lab`).
//! Alice is added as editor and Bob as viewer; Carol is not a member.

mod common;

use axum::http::header::LOCATION;
use axum::http::{Method, StatusCode};
use common::*;
use no50kyear_catalog::testing::scalar_text;

fn hx_redirect(answer: &Answer) -> &str {
    answer.header("hx-redirect")
}

/// Olga's browser, sending like htmx, with the workspace and its app in place.
async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut like_htmx = olga.htmx(site, None).await;
    let made = like_htmx
        .post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    assert_eq!(hx_redirect(&made), "/w/4");
    let made = like_htmx.post(site, "/w/4/apps", "name=Lab").await;
    assert_eq!(hx_redirect(&made), "/w/4/a/lab");
    site.t
        .owner_sql(
            "INSERT INTO meta.membership \
             SELECT 4, id, CASE email WHEN 'alice@example.org' THEN 'editor' ELSE 'viewer' END \
             FROM meta.usr WHERE email IN ('alice@example.org', 'bob@example.org')",
        )
        .await;
    like_htmx
}

async fn state(site: &Site) -> String {
    scalar_text(
        &site.t,
        "SELECT (SELECT coalesce(string_agg(internal_name || ':' || state || ':' || name, ',' ORDER BY id), '') FROM meta.tbl WHERE workspace_id = 4) \
         || ' ' || (SELECT coalesce(string_agg(internal_name || ':' || state || ':' || type || ':' || required, ',' ORDER BY id), '') FROM meta.field WHERE workspace_id = 4) \
         || ' ' || (SELECT count(*) FROM meta.structure_migration) \
         || ' ' || (SELECT count(*) FROM information_schema.columns WHERE table_schema = 'ws_4')",
    )
    .await
}

async fn followups(site: &Site) {
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_table_and_its_fields_are_built_changed_and_removed_through_the_pages() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let fields = "/w/4/a/lab/t/items/fields";

    // A new table: on to its fields.
    let answer = olga.post(&site, "/w/4/a/lab/tables", "name=").await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        answer
            .body
            .starts_with("<form class=\"nx-form\" method=\"post\" action=\"/w/4/a/lab/tables\"")
    );
    let answer = olga.post(&site, "/w/4/a/lab/tables", "name=Items").await;
    assert_eq!(
        (answer.status, hx_redirect(&answer)),
        (StatusCode::NO_CONTENT, fields)
    );
    let page = olga.get(&site, "/w/4/a/lab").await;
    assert!(
        page.body
            .contains("<a class=\"nx-card\" href=\"/w/4/a/lab/t/items\" data-table=\"items\">")
    );
    let page = olga.get(&site, fields).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("This table has no fields yet."));
    assert!(
        page.body
            .contains("<option value=\"datetime\">Date and time</option>")
    );

    // Fields: text is searchable from the start, a number is not.
    for (name, ty) in [("Name", "text"), ("Stock", "number"), ("Since", "date")] {
        let answer = olga
            .post(&site, fields, &format!("name={name}&type={ty}"))
            .await;
        assert_eq!(
            (answer.status, hx_redirect(&answer)),
            (StatusCode::NO_CONTENT, fields),
            "{name}"
        );
    }
    let answer = olga.post(&site, fields, "name=Status&type=formula").await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(answer.body.contains("This field type is not available."));
    let page = olga.get(&site, fields).await;
    assert!(
        page.body
            .contains("<div class=\"nx-row\" data-field=\"name\">")
    );
    assert!(page.body.contains("<span class=\"nx-note\">Number</span>"));
    assert_eq!(
        page.body
            .matches("<span class=\"nx-tag\">Searchable</span>")
            .count(),
        1
    );

    // The settings of a field: a page with the panel, or the panel alone.
    let page = olga.get(&site, &format!("{fields}/stock")).await;
    assert!(
        page.body.starts_with("<title>Field settings · Lab</title>"),
        "{}",
        &page.body[..80]
    );
    let mut panel_only = olga.clone().with("hx-target", "nx-panel");
    let panel = panel_only.get(&site, &format!("{fields}/stock")).await;
    assert!(
        panel
            .body
            .starts_with("<section class=\"nx-panel-body\" id=\"nx-field-settings\">")
    );
    assert!(
        panel
            .body
            .contains("<option value=\"number\" selected>Number</option>")
    );

    // A default that is no number: the panel again, with the message and the input.
    let answer = olga
        .patch(
            &site,
            &format!("{fields}/stock"),
            "name=Stock&internal_name=stock&type=number&default=many&indexed=1",
        )
        .await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        answer
            .body
            .starts_with("<section class=\"nx-panel-body\" id=\"nx-field-settings\">")
    );
    assert!(
        answer
            .body
            .contains("This is not a value of the field&#39;s type.")
            || answer
                .body
                .contains("This is not a value of the field's type.")
    );
    assert!(answer.body.contains("name=\"default\" value=\"many\""));
    assert!(answer.body.contains("name=\"indexed\" value=\"1\" checked"));
    // Valid: a default typed the English way, required, indexed; and a new internal name.
    let answer = olga
        .patch(
            &site,
            &format!("{fields}/stock"),
            "name=In+stock&internal_name=in_stock&type=number&default=1,250.5&required=1&indexed=1",
        )
        .await;
    assert_eq!(
        (answer.status, hx_redirect(&answer)),
        (StatusCode::NO_CONTENT, fields)
    );
    assert_eq!(
        scalar_text(&site.t, "SELECT default_value::text || required || indexed FROM meta.field WHERE workspace_id = 4 AND internal_name = 'in_stock'").await,
        "\"1250.5\"truetrue"
    );
    // The panel shows the default as it is typed.
    let panel = panel_only.get(&site, &format!("{fields}/in_stock")).await;
    assert!(panel.body.contains("name=\"default\" value=\"1,250.5\""));

    // The work that runs afterwards is queued; the log shows it waiting, then done.
    assert_eq!(site.t.count("SELECT count(*) FROM meta.job WHERE kind = 'structure.followups' AND workspace_id = 4").await, 1);
    let log = olga.get(&site, "/w/4/structure").await;
    assert!(
        log.body.contains("Work still to be done") && log.body.contains("data-state=\"pending\"")
    );
    followups(&site).await;
    let log = olga.get(&site, "/w/4/structure").await;
    assert_eq!(log.status, StatusCode::OK);
    assert!(!log.body.contains("Work still to be done"));
    assert!(log.body.contains("<span>olga</span>"));
    // Required with a default: the records there are get the default, which is a rewrite.
    assert!(log.body.contains("rewrites every record"));
    // The app, the table, three fields and the change of one.
    assert_eq!(log.body.matches("data-change=").count(), 6);
    let detail = olga.get(&site, "/w/4/structure/2").await;
    assert_eq!(detail.status, StatusCode::OK);
    assert!(detail.body.contains("<code>CREATE TABLE ws_4.t_"));
    assert_eq!(
        olga.get(&site, "/w/4/structure/999").await.status,
        StatusCode::NOT_FOUND
    );

    // Removing a field asks first: the plan comes into the panel, nothing has happened.
    let before = state(&site).await;
    let answer = olga.delete(&site, &format!("{fields}/since")).await;
    assert_eq!(answer.status, StatusCode::CONFLICT);
    assert_eq!(answer.header("hx-retarget"), "#nx-panel");
    assert!(answer.body.contains("Please confirm"));
    assert!(answer.body.contains("RENAME COLUMN f_"));
    assert!(
        answer
            .body
            .contains("hx-delete=\"/w/4/a/lab/t/items/fields/since?confirm=1\"")
    );
    assert_eq!(state(&site).await, before);
    let answer = olga
        .delete(&site, &format!("{fields}/since?confirm=1"))
        .await;
    assert_eq!(
        (answer.status, hx_redirect(&answer)),
        (StatusCode::NO_CONTENT, fields)
    );
    let page = olga.get(&site, fields).await;
    assert!(
        page.body
            .contains("<div class=\"nx-row\" data-field=\"since\" data-trashed>")
    );
    assert!(
        page.body
            .contains("hx-delete=\"/w/4/a/lab/t/items/fields/since?purge=1\"")
    );
    // A trashed field has no settings.
    assert_eq!(
        olga.get(&site, &format!("{fields}/since")).await.status,
        StatusCode::NOT_FOUND
    );
    // Back, away again, and gone for good, which asks again.
    let answer = olga
        .patch(&site, &format!("{fields}/since"), "state=active")
        .await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    assert_eq!(
        olga.get(&site, &format!("{fields}/since")).await.status,
        StatusCode::OK
    );
    olga.delete(&site, &format!("{fields}/since?confirm=1"))
        .await;
    let answer = olga.delete(&site, &format!("{fields}/since?purge=1")).await;
    assert_eq!(answer.status, StatusCode::CONFLICT);
    assert!(answer.body.contains("DROP COLUMN _trash_f_"));
    assert!(answer.body.contains("fields/since?confirm=1&amp;purge=1\""));
    let answer = olga
        .delete(&site, &format!("{fields}/since?confirm=1&purge=1"))
        .await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    assert!(!olga.get(&site, fields).await.body.contains("since"));

    // The table: renamed, trashed after confirmation, restored, purged.
    let answer = olga
        .patch(
            &site,
            "/w/4/a/lab/t/items",
            "name=Parts&internal_name=Bad+Name&icon=",
        )
        .await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        answer
            .body
            .starts_with("<form class=\"nx-form\" hx-patch=\"/w/4/a/lab/t/items\"")
    );
    let answer = olga
        .patch(
            &site,
            "/w/4/a/lab/t/items",
            "name=Parts&internal_name=parts&icon=",
        )
        .await;
    assert_eq!(hx_redirect(&answer), "/w/4/a/lab/t/parts/fields");
    assert_eq!(
        olga.get(&site, "/w/4/a/lab/t/items").await.status,
        StatusCode::NOT_FOUND
    );
    let answer = olga.delete(&site, "/w/4/a/lab/t/parts").await;
    assert_eq!(answer.status, StatusCode::CONFLICT);
    assert!(
        answer
            .body
            .contains("hx-delete=\"/w/4/a/lab/t/parts?confirm=1\"")
    );
    let answer = olga.delete(&site, "/w/4/a/lab/t/parts?confirm=1").await;
    assert_eq!(
        (answer.status, hx_redirect(&answer)),
        (StatusCode::NO_CONTENT, "/w/4/a/lab")
    );
    let page = olga.get(&site, "/w/4/a/lab").await;
    assert!(page.body.contains("This app has no tables yet."));
    assert!(
        page.body
            .contains("<div class=\"nx-row\" data-table=\"parts\" data-trashed>")
    );
    assert_eq!(
        olga.get(&site, "/w/4/a/lab/t/parts").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        olga.get(&site, "/w/4/a/lab/t/parts/fields").await.status,
        StatusCode::NOT_FOUND
    );
    let answer = olga
        .patch(&site, "/w/4/a/lab/t/parts", "state=active")
        .await;
    assert_eq!(hx_redirect(&answer), "/w/4/a/lab/t/parts/fields");
    assert_eq!(
        olga.get(&site, "/w/4/a/lab/t/parts/v/all").await.status,
        StatusCode::OK
    );
    olga.delete(&site, "/w/4/a/lab/t/parts?confirm=1").await;
    let answer = olga.delete(&site, "/w/4/a/lab/t/parts?purge=1").await;
    assert_eq!(answer.status, StatusCode::CONFLICT);
    assert!(answer.body.contains("DROP TABLE ws_4._trash_t_"));
    let answer = olga
        .delete(&site, "/w/4/a/lab/t/parts?purge=1&confirm=1")
        .await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    assert_eq!(state(&site).await.split(' ').next(), Some(""));
    assert_eq!(site.t.count("SELECT count(*) FROM pg_tables WHERE schemaname = 'ws_4' AND tablename NOT LIKE 'history%' AND tablename <> 'comment'").await, 0);
}

#[tokio::test]
async fn a_failed_follow_up_is_shown_and_tried_again() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let fields = "/w/4/a/lab/t/items/fields";
    olga.post(&site, "/w/4/a/lab/tables", "name=Items").await;
    olga.post(&site, fields, "name=Code&type=text").await;
    let table = scalar_text(
        &site.t,
        "SELECT physical_name FROM meta.tbl WHERE workspace_id = 4",
    )
    .await;
    let column = scalar_text(
        &site.t,
        "SELECT physical_column FROM meta.field WHERE workspace_id = 4",
    )
    .await;
    site.t
        .owner_sql(&format!(
            "INSERT INTO ws_4.{table} (created_by, {column}) SELECT id, 'same' FROM meta.usr WHERE email = 'olga@example.org' \
             UNION ALL SELECT id, 'same' FROM meta.usr WHERE email = 'olga@example.org'"
        ))
        .await;
    olga.patch(
        &site,
        &format!("{fields}/code"),
        "name=Code&internal_name=code&type=text&unique=1&searchable=1",
    )
    .await;
    followups(&site).await;
    let log = olga.get(&site, "/w/4/structure").await;
    assert!(log.body.contains("data-state=\"failed\""));
    assert!(log.body.contains("could not create unique index"));
    assert!(log.body.contains("hx-post=\"/w/4/structure/followups\""));

    // Alice is an editor here: she sees neither the log nor the button.
    let mut alice = Browser::of(&site, "alice").await;
    assert_eq!(
        alice.get(&site, "/w/4/structure").await.status,
        StatusCode::FORBIDDEN
    );
    let mut alice_htmx = alice.htmx(&site, None).await;
    assert_eq!(
        alice_htmx
            .post(&site, "/w/4/structure/followups", "")
            .await
            .status,
        StatusCode::FORBIDDEN
    );

    site.t
        .owner_sql(&format!(
            "UPDATE ws_4.{table} SET {column} = 'other' WHERE id = 2"
        ))
        .await;
    let answer = olga.post(&site, "/w/4/structure/followups", "").await;
    assert_eq!(
        (answer.status, hx_redirect(&answer)),
        (StatusCode::NO_CONTENT, "/w/4/structure")
    );
    followups(&site).await;
    let log = olga.get(&site, "/w/4/structure").await;
    assert!(!log.body.contains("Work still to be done"));
    assert_eq!(
        site.t
            .count(&format!(
                "SELECT count(*) FROM pg_constraint WHERE conname = '{column}_uq'"
            ))
            .await,
        1
    );
}

#[tokio::test]
async fn only_administrators_build_and_nobody_reaches_another_workspace() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let fields = "/w/4/a/lab/t/items/fields";
    olga.post(&site, "/w/4/a/lab/tables", "name=Items").await;
    olga.post(&site, fields, "name=Name&type=text").await;
    olga.post(&site, fields, "name=Old&type=text").await;
    olga.delete(&site, &format!("{fields}/old?confirm=1")).await;
    olga.post(&site, "/w/4/apps", "name=Second").await;
    let before = state(&site).await;

    let unsafe_routes: [(Method, &str, &str); 9] = [
        (Method::POST, "/w/4/a/lab/tables", "name=X"),
        (
            Method::PATCH,
            "/w/4/a/lab/t/items",
            "name=X&internal_name=items",
        ),
        (Method::DELETE, "/w/4/a/lab/t/items?confirm=1", ""),
        (
            Method::POST,
            "/w/4/a/lab/t/items/fields",
            "name=X&type=text",
        ),
        (
            Method::PATCH,
            "/w/4/a/lab/t/items/fields/name",
            "name=X&internal_name=name&type=text",
        ),
        (
            Method::DELETE,
            "/w/4/a/lab/t/items/fields/name?confirm=1",
            "",
        ),
        (
            Method::PATCH,
            "/w/4/a/lab/t/items/fields/old",
            "state=active",
        ),
        (
            Method::DELETE,
            "/w/4/a/lab/t/items/fields/old?confirm=1&purge=1",
            "",
        ),
        (Method::POST, "/w/4/structure/followups", ""),
    ];
    let builder_pages = [
        fields,
        "/w/4/a/lab/t/items/fields/name",
        "/w/4/structure",
        "/w/4/structure/1",
    ];

    // Editor and viewer see the table and nothing of the builder.
    for who in ["alice", "bob"] {
        let mut browser = Browser::of(&site, who).await;
        let page = browser.get(&site, "/w/4/a/lab").await;
        assert!(
            page.body.contains("data-table=\"items\"")
                && !page
                    .body
                    .replace("hx-post=\"/w/4/bookmarks\"", "")
                    .contains("hx-post"),
            "{who}"
        );
        // The table leads to its view, which has nothing of the builder for them.
        let page = browser.get(&site, "/w/4/a/lab/t/items").await;
        assert_eq!(page.status, StatusCode::SEE_OTHER, "{who}");
        assert_eq!(page.header(LOCATION), "/w/4/a/lab/t/items/v/all", "{who}");
        let page = browser.get(&site, "/w/4/a/lab/t/items/v/all").await;
        assert_eq!(page.status, StatusCode::OK, "{who}");
        assert!(!page.body.contains("/fields"), "{who}");
        for path in builder_pages {
            assert_eq!(
                browser.get(&site, path).await.status,
                StatusCode::FORBIDDEN,
                "{who} {path}"
            );
        }
        let mut like_htmx = browser.htmx(&site, None).await;
        for (method, path, form) in &unsafe_routes {
            let answer = like_htmx
                .send(&site, method.clone(), path, Some(form))
                .await;
            assert_eq!(
                answer.status,
                StatusCode::FORBIDDEN,
                "{who} {method} {path}"
            );
            assert_eq!(
                answer.header("hx-retarget"),
                "#nx-messages",
                "{who} {method} {path}"
            );
        }
    }
    // Carol is in another organization: nothing of it exists for her.
    let mut carol = Browser::of(&site, "carol").await;
    let mut carol_htmx = carol.htmx(&site, None).await;
    for path in ["/w/4/a/lab", "/w/4/a/lab/t/items"]
        .into_iter()
        .chain(builder_pages)
    {
        let answer = carol.get(&site, path).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{path}");
        assert!(
            !answer.body.contains("Items") && !answer.body.contains("CREATE TABLE"),
            "{path}"
        );
    }
    for (method, path, form) in &unsafe_routes {
        let answer = carol_htmx
            .send(&site, method.clone(), path, Some(form))
            .await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{method} {path}");
    }
    // Without the token of the session nothing goes, also not for the administrator.
    let mut plain = Browser::of(&site, "olga").await;
    for (method, path, form) in &unsafe_routes {
        let answer = plain.send(&site, method.clone(), path, Some(form)).await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{method} {path}");
    }
    // A table is found under its own app only, and a change of another workspace's log not at all.
    for path in [
        "/w/4/a/second/t/items",
        "/w/4/a/second/t/items/fields",
        "/w/4/a/lab/t/nothing/fields",
        "/w/4/a/lab/t/items/fields/nothing",
    ] {
        assert_eq!(
            plain.get(&site, path).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
    let answer = olga
        .patch(&site, "/w/4/a/second/t/items", "name=X&internal_name=items")
        .await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    let answer = olga
        .delete(&site, "/w/4/a/second/t/items/fields/name?confirm=1")
        .await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(state(&site).await, before);

    // A plain form, as without JavaScript, creates a table and a field too.
    let page = plain.get(&site, "/w/4/a/lab").await;
    let answer = plain
        .post(
            &site,
            "/w/4/a/lab/tables",
            &format!("_csrf={}&name=Plain", page.csrf()),
        )
        .await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER);
    assert_eq!(answer.header(LOCATION), "/w/4/a/lab/t/plain/fields");
}
