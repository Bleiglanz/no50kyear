// SPDX-License-Identifier: MIT OR Apache-2.0

//! Release 1.2 (PROGRESS Q166 (3)) through the router, against PostgreSQL:
//! the order of an app's tables and which are hidden from members who do
//! not build, an app that shows them its pages only, and what a table
//! keeps beside its records — its history of changes, file fields.
//!
//! The workspace (id 4, app `lab`) is made by Olga, its administrator;
//! Alice is an editor.

mod common;

use axum::http::StatusCode;
use common::*;

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    for table in ["Items", "Kinds", "Notes"] {
        olga.post(site, "/w/4/a/lab/tables", &format!("name={table}"))
            .await;
    }
    olga.post(site, "/w/4/a/lab/t/items/fields", "name=Name&type=text")
        .await;
    site.t
        .owner_sql(
            "INSERT INTO meta.membership SELECT 4, id, 'editor' FROM meta.usr WHERE email = 'alice@example.org'",
        )
        .await;
    olga
}

/// The tables the app's page lists, in their order.
fn listed(body: &str) -> Vec<String> {
    body.match_indices("class=\"nx-card\" href=\"/w/4/a/lab/t/")
        .map(|(at, found)| {
            let rest = &body[at + found.len()..];
            rest[..rest.find('"').unwrap()].to_string()
        })
        .collect()
}

#[tokio::test]
async fn tables_are_ordered_and_hidden_and_an_app_can_show_its_pages_only() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let mut alice = Browser::of(&site, "alice").await;
    assert_eq!(
        listed(&alice.get(&site, "/w/4/a/lab").await.body),
        ["items", "kinds", "notes"]
    );

    // Notes first, Kinds last and hidden from who does not build.
    let page = olga.get(&site, "/w/4/a/lab").await;
    assert!(page.body.contains("name=\"pos.kinds\""), "{}", page.body);
    let arranged = olga
        .post(
            &site,
            "/w/4/a/lab/tables/arrange",
            "pos.items=2&pos.kinds=3&pos.notes=1&hidden.kinds=1",
        )
        .await;
    assert_eq!(arranged.status, StatusCode::NO_CONTENT, "{}", arranged.body);
    assert_eq!(arranged.header("hx-redirect"), "/w/4/a/lab");
    assert_eq!(
        listed(&alice.get(&site, "/w/4/a/lab").await.body),
        ["notes", "items"]
    );
    let page = olga.get(&site, "/w/4/a/lab").await;
    assert_eq!(listed(&page.body), ["notes", "items", "kinds"]);
    assert!(page.body.contains("data-nav-hidden"), "{}", page.body);
    // Hidden from the list is not a permission: the address still works.
    let kinds = alice.get(&site, "/w/4/a/lab/t/kinds").await;
    assert_eq!(kinds.status, StatusCode::SEE_OTHER);
    assert!(
        kinds
            .header("location")
            .starts_with("/w/4/a/lab/t/kinds/v/")
    );
    // In the structure log; a table of another app or none is refused.
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.structure_migration WHERE workspace_id = 4 AND after ? 'tables'")
            .await,
        1
    );
    let refused = olga
        .post(&site, "/w/4/a/lab/tables/arrange", "pos.nothing=1")
        .await;
    assert_eq!(refused.status, StatusCode::NOT_FOUND);
    // Only who builds arranges.
    let mut alice_htmx = alice.htmx(&site, None).await;
    let refused = alice_htmx
        .post(&site, "/w/4/a/lab/tables/arrange", "pos.kinds=1")
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);

    // The app shows its pages only to members who do not build: no list
    // of tables, no app navigation; administrators keep both.
    let changed = olga
        .patch(
            &site,
            "/w/4/a/lab",
            "name=Lab&internal_name=lab&label_other=&icon=&color=&nav_hidden=1",
        )
        .await;
    assert_eq!(changed.status, StatusCode::NO_CONTENT, "{}", changed.body);
    let page = alice.get(&site, "/w/4/a/lab").await;
    assert!(listed(&page.body).is_empty(), "{}", page.body);
    assert!(!page.body.contains("class=\"nx-apps\""), "{}", page.body);
    let page = Browser::of(&site, "olga")
        .await
        .get(&site, "/w/4/a/lab")
        .await;
    assert_eq!(listed(&page.body), ["notes", "items", "kinds"]);
    assert!(page.body.contains("class=\"nx-apps\""), "{}", page.body);
    let settings = olga.get(&site, "/w/4/a/lab/settings").await;
    assert!(
        settings
            .body
            .contains("name=\"nav_hidden\" value=\"1\" checked"),
        "{}",
        settings.body
    );
}

#[tokio::test]
async fn a_table_can_keep_no_history_and_no_file_fields() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let fields = olga.get(&site, "/w/4/a/lab/t/items/fields").await;
    assert!(
        fields.body.contains("name=\"no_history\""),
        "{}",
        fields.body
    );
    let history = || {
        site.t.count(
            "SELECT count(*) FROM ws_4.history h JOIN meta.tbl t ON t.id = h.tbl WHERE t.internal_name = 'items'",
        )
    };

    // No history: records are written, no entry is.
    let off = olga
        .post(&site, "/w/4/a/lab/t/items/switches", "no_history=1")
        .await;
    assert_eq!(off.status, StatusCode::NO_CONTENT, "{}", off.body);
    let made = olga
        .post(
            &site,
            "/w/4/a/lab/t/items/records?view=all",
            "_form=1&back=&f.name=Bolt",
        )
        .await;
    assert!(made.status.is_success(), "{}", made.body);
    assert_eq!(site.t.count("SELECT count(*) FROM ws_4.t_1").await, 1);
    assert_eq!(history().await, 0);
    // Switched on again, the next change has its entry.
    olga.post(&site, "/w/4/a/lab/t/items/switches", "").await;
    olga.post(
        &site,
        "/w/4/a/lab/t/items/records?view=all",
        "_form=1&back=&f.name=Nut",
    )
    .await;
    assert_eq!(history().await, 1);

    // No file fields: none is added while that holds.
    olga.post(&site, "/w/4/a/lab/t/items/switches", "no_files=1")
        .await;
    let refused = olga
        .post(&site, "/w/4/a/lab/t/items/fields", "name=Papers&type=files")
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        refused
            .body
            .contains("This table keeps no files: switch that off in its settings first."),
        "{}",
        refused.body
    );
    // A table with a file field cannot be switched so.
    olga.post(&site, "/w/4/a/lab/t/items/switches", "").await;
    let made = olga
        .post(&site, "/w/4/a/lab/t/items/fields", "name=Papers&type=files")
        .await;
    assert!(made.status.is_success(), "{}", made.body);
    let refused = olga
        .post(&site, "/w/4/a/lab/t/items/switches", "no_files=1")
        .await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.tbl WHERE internal_name = 'items' AND settings ? 'no_files'")
            .await,
        0
    );
    // Only who builds sets them.
    let mut alice = Browser::of(&site, "alice").await;
    let mut alice = alice.htmx(&site, None).await;
    let refused = alice
        .post(&site, "/w/4/a/lab/t/items/switches", "no_history=1")
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
}
