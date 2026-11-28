// SPDX-License-Identifier: MIT OR Apache-2.0

//! The shell and the pages of package 1.5 through the router, against
//! PostgreSQL: each route as a full page and as a fragment, as every kind of
//! caller, with and without the CSRF token.
//!
//! Callers from the sample data: Alice is admin of workspace 1 and editor of
//! workspace 2, Bob is viewer of workspace 1, Carol is admin of workspace 3
//! in another organization. Root is an instance administrator, Olga
//! administers organization 1; neither is a member of a workspace.

mod common;

use axum::http::header::{LOCATION, VARY};
use axum::http::{Method, StatusCode};
use common::*;
use no50kyear_catalog::testing::scalar_text;

fn hx_redirect(answer: &Answer) -> &str {
    answer.header("hx-redirect")
}

/// Everything a refused request must leave alone.
async fn state(site: &Site) -> String {
    scalar_text(
        &site.t,
        "SELECT (SELECT string_agg(id || ':' || name, ',' ORDER BY id) FROM meta.organization) \
         || ' ' || (SELECT string_agg(id || ':' || name || ':' || internal_name || ':' || structure_rev, ',' ORDER BY id) FROM meta.workspace) \
         || ' ' || (SELECT string_agg(workspace_id || ':' || internal_name || ':' || name, ',' ORDER BY id) FROM meta.app) \
         || ' ' || (SELECT count(*) FROM meta.structure_migration) \
         || ' ' || (SELECT string_agg(display_name || ':' || locale, ',' ORDER BY email) FROM meta.usr WHERE email IS NOT NULL)",
    )
    .await
}

// ---------------------------------------------------------------- the shell

#[tokio::test]
async fn a_page_in_a_workspace_has_the_shell_and_an_htmx_request_gets_the_fragment() {
    let site = site().await;
    let mut alice = Browser::of(&site, "alice").await;
    let page = alice.get(&site, "/w/1").await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.header(VARY), "HX-Request");
    assert_eq!(page.header("cache-control"), "no-store");
    let body = &page.body;
    assert!(
        body.starts_with("<!DOCTYPE html><html lang=\"en\">"),
        "{body}"
    );
    assert!(body.contains("<title>Apps · Inventory</title>"));
    // Main navigation with the workspace, app navigation with its app, content, panel slot.
    assert!(body.contains("<nav class=\"nx-main\" aria-label=\"Main navigation\">"));
    assert!(body.contains("<a class=\"nx-top-workspace\" href=\"/w/1\">"));
    assert!(body.contains("<nav class=\"nx-apps\" aria-label=\"Apps of this workspace\">"));
    assert!(body.contains("<a href=\"/w/1/a/inventory\">"));
    assert!(body.contains("<main id=\"nx-content\"><h1>Inventory</h1>"));
    assert!(body.contains("<aside id=\"nx-panel\" aria-label=\"Settings panel\"></aside>"));
    assert!(body.contains("Acme · Administrator"));
    // An administrator gets the settings link and the form for a new app.
    assert!(body.contains("href=\"/w/1/settings\""));
    assert!(body.contains("hx-post=\"/w/1/apps\""));

    // The same address for htmx: the content and the panel, not the page around them.
    let mut like_htmx = alice.htmx(&site, None).await;
    let part = like_htmx.get(&site, "/w/1").await;
    assert_eq!(part.status, StatusCode::OK);
    assert_eq!(part.header(VARY), "HX-Request");
    assert!(
        part.body
            .starts_with("<title>Apps · Inventory</title><h1>Inventory</h1>"),
        "{}",
        part.body
    );
    assert!(
        part.body
            .ends_with("<aside id=\"nx-panel\" hx-swap-oob=\"innerHTML\"></aside>")
    );
    assert!(!part.body.contains("<html") && !part.body.contains("nx-top"));

    // A viewer sees the workspace without the means to change it.
    let mut bob = Browser::of(&site, "bob").await;
    let page = bob.get(&site, "/w/1").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Acme · Viewer"));
    assert!(page.body.contains("<a href=\"/w/1/a/inventory\">"));
    assert!(
        !page.body.contains("/w/1/settings")
            && !page
                .body
                .replace("hx-post=\"/w/1/bookmarks\"", "")
                .contains("hx-post")
    );
}

#[tokio::test]
async fn the_start_page_lists_workspaces_and_what_the_caller_administers() {
    let site = site().await;
    with_administrators(&site).await;
    let home = Browser::of(&site, "alice").await.get(&site, "/").await;
    assert!(home.body.contains("<h2 class=\"nx-group\">Acme</h2>"));
    assert!(home.body.contains("href=\"/w/1\"") && home.body.contains("href=\"/w/2\""));
    assert!(!home.body.contains("Administration") && !home.body.contains("/admin"));

    let home = Browser::of(&site, "olga").await.get(&site, "/").await;
    assert!(
        home.body
            .contains("You are not a member of any workspace yet.")
    );
    assert!(
        home.body
            .contains("<a href=\"/o/1\" data-organization=\"1\">Acme</a>")
    );
    assert!(!home.body.contains("/o/2") && !home.body.contains("/admin"));

    let home = Browser::of(&site, "root").await.get(&site, "/").await;
    assert!(home.body.contains("/o/1") && home.body.contains("/o/2"));
    assert!(
        home.body
            .contains("<a href=\"/admin\">Instance administration</a>")
    );
}

#[tokio::test]
async fn addresses_that_do_not_exist_answer_404_in_the_visitors_language() {
    let site = site().await;
    let mut alice = Browser::of(&site, "alice").await;
    for path in [
        "/nothing",
        "/w/abc",
        "/w/0",
        "/w/+1",
        "/w/1/",
        "/w/99",
        "/w/1/a/nothing",
        "/w/1/a/nothing/settings",
        "/o/x",
    ] {
        let answer = alice.get(&site, path).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{path}");
        assert!(
            answer
                .body
                .contains("<a href=\"/\">Back to the start page</a>"),
            "{path}"
        );
    }
    let mut german = Browser::default().with("accept-language", "de");
    let answer = german.get(&site, "/nothing").await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert!(answer.body.contains("Diese Seite gibt es nicht."));
}

// ---------------------------------------------------------------- who may do what

const UNSAFE: [(Method, &str, &str); 12] = [
    (Method::POST, "/admin/organizations", "name=X"),
    (Method::DELETE, "/admin/organizations/2", ""),
    (Method::PATCH, "/o/1", "name=X"),
    (Method::POST, "/o/1/workspaces", "name=X&main_locale=en"),
    (Method::DELETE, "/o/1/workspaces/2?confirmation=sandbox", ""),
    (Method::POST, "/w/1/apps", "name=X"),
    (
        Method::PATCH,
        "/w/1/settings",
        "name=X&internal_name=inventory&main_locale=de",
    ),
    (
        Method::PATCH,
        "/w/1/a/inventory",
        "name=X&internal_name=inventory",
    ),
    (Method::DELETE, "/w/1/a/inventory", ""),
    (Method::PATCH, "/w/3/a/other", "name=X&internal_name=other"),
    (Method::DELETE, "/w/3/a/other", ""),
    (
        Method::PATCH,
        "/account",
        "form=profile&display_name=X&locale=de&time_zone=UTC",
    ),
];

#[tokio::test]
async fn every_unsafe_route_needs_a_session_and_its_csrf_token() {
    let site = site().await;
    with_administrators(&site).await;
    let before = state(&site).await;

    // No session: htmx is sent to the login, a plain request too.
    let mut nobody = Browser::default().with("hx-request", "true");
    for (method, path, form) in UNSAFE {
        let answer = nobody.send(&site, method.clone(), path, Some(form)).await;
        // Without a session there is no token either: the CSRF check answers first.
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{method} {path}");
    }
    for path in [
        "/account",
        "/admin",
        "/o/1",
        "/w/1",
        "/w/1/settings",
        "/w/1/a/inventory",
    ] {
        let answer = Browser::default().get(&site, path).await;
        assert_eq!(answer.status, StatusCode::SEE_OTHER, "{path}");
        assert!(
            answer.header(LOCATION).starts_with("/login?next="),
            "{path}"
        );
        let answer = nobody.get(&site, path).await;
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(hx_redirect(&answer), "/login", "{path}");
    }

    // Root may do every one of these, but not without the token of the session,
    // and not with the token of another session.
    let mut root = Browser::of(&site, "root").await;
    let foreign = Browser::of(&site, "alice")
        .await
        .get(&site, "/")
        .await
        .csrf_header();
    for (method, path, form) in UNSAFE {
        let answer = root.send(&site, method.clone(), path, Some(form)).await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{method} {path}");
        let with_foreign = format!("{form}&_csrf={foreign}");
        let answer = root
            .send(&site, method.clone(), path, Some(&with_foreign))
            .await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{method} {path}");
        let mut wrong_header = root.clone().with("x-csrf-token", &foreign);
        let answer = wrong_header
            .send(&site, method.clone(), path, Some(form))
            .await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{method} {path}");
    }
    assert_eq!(state(&site).await, before);
}

#[tokio::test]
async fn nobody_reads_or_changes_what_is_not_theirs() {
    let site = site().await;
    with_administrators(&site).await;
    let before = state(&site).await;
    let (not_found, forbidden) = (StatusCode::NOT_FOUND, StatusCode::FORBIDDEN);

    // Reading. Carol is in another organization; Bob is a viewer; Olga and
    // Root administer without being members.
    for (who, path, expected) in [
        ("carol", "/w/1", not_found),
        ("carol", "/w/1/settings", not_found),
        ("carol", "/w/1/a/inventory", not_found),
        ("carol", "/w/1/a/inventory/settings", not_found),
        ("carol", "/w/3/a/inventory", not_found),
        ("carol", "/o/1", not_found),
        ("carol", "/o/2", not_found),
        ("carol", "/admin", forbidden),
        ("alice", "/w/3", not_found),
        ("alice", "/w/3/a/other", not_found),
        ("alice", "/w/1/a/other", not_found),
        ("alice", "/o/1", not_found),
        ("alice", "/admin", forbidden),
        ("alice", "/w/2/settings", forbidden),
        ("bob", "/w/2", not_found),
        ("bob", "/w/1/settings", forbidden),
        ("bob", "/w/1/a/inventory/settings", forbidden),
        ("olga", "/w/1", not_found),
        ("olga", "/o/2", not_found),
        ("olga", "/admin", forbidden),
        ("root", "/w/1", not_found),
        ("root", "/w/3/a/other", not_found),
    ] {
        let mut browser = Browser::of(&site, who).await;
        for target in [None, Some("nx-panel")] {
            let answer = match target {
                None => browser.get(&site, path).await,
                Some(_) => browser.htmx(&site, target).await.get(&site, path).await,
            };
            assert_eq!(answer.status, expected, "{who} GET {path} {target:?}");
            for secret in ["Lager", "Artikel", "Other app", "Things", "hx-patch"] {
                assert!(!answer.body.contains(secret), "{who} GET {path}: {secret}");
            }
        }
    }

    // Changing: (who, the status of each entry of UNSAFE in order). The last
    // entry, the caller's own account, is left out here.
    let n = not_found;
    let f = forbidden;
    for (who, expected) in [
        ("carol", [f, n, n, n, n, n, n, n, n, f, f]),
        ("alice", [f, n, n, n, n, f, f, f, f, n, n]),
        ("bob", [f, n, n, n, n, f, f, f, f, n, n]),
        ("olga", [f, n, f, f, f, n, f, n, n, n, n]),
    ] {
        let mut browser = Browser::of(&site, who).await;
        let mut like_htmx = browser.htmx(&site, None).await;
        for (i, (method, path, form)) in UNSAFE.iter().take(11).enumerate() {
            // What the caller could do is not tried here.
            let allowed = matches!(
                (who, i),
                ("alice", 5..=8) | ("olga", 2..=4) | ("olga", 6) | ("carol", 9..=10)
            );
            if allowed {
                continue;
            }
            let answer = like_htmx
                .send(&site, method.clone(), path, Some(form))
                .await;
            assert_eq!(answer.status, expected[i], "{who} {method} {path}");
            // An error of an htmx request goes to the message area, not into the page.
            assert_eq!(
                answer.header("hx-retarget"),
                "#nx-messages",
                "{who} {method} {path}"
            );
        }
    }
    assert_eq!(state(&site).await, before);
}

// ---------------------------------------------------------------- apps

#[tokio::test]
async fn an_app_is_created_changed_in_the_panel_and_deleted() {
    let site = site().await;
    let mut alice = Browser::of(&site, "alice").await;
    let home = alice.get(&site, "/w/1").await;

    // A plain form post, as without JavaScript: redirect to the new app.
    let form = format!("_csrf={}&name=Einkauf", home.csrf());
    let answer = alice.post(&site, "/w/1/apps", &form).await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER);
    assert_eq!(answer.header(LOCATION), "/w/1/a/einkauf");
    let page = alice.get(&site, "/w/1/a/einkauf").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("<title>Einkauf · Inventory</title>"));
    assert!(
        page.body
            .contains("<a href=\"/w/1/a/einkauf\" aria-current=\"page\">")
    );
    assert!(page.body.contains("This app has no tables yet."));
    assert!(
        page.body
            .contains("<aside id=\"nx-panel\" aria-label=\"Settings panel\"></aside>")
    );

    // An empty name: the form comes back with the message, as a page for a
    // plain request and alone for htmx.
    let answer = alice
        .post(&site, "/w/1/apps", &format!("_csrf={}&name=", home.csrf()))
        .await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(answer.body.starts_with("<!DOCTYPE html>"));
    assert!(
        answer
            .body
            .contains("The name must have 1 to 200 characters.")
    );
    let mut like_htmx = alice.htmx(&site, None).await;
    let answer = like_htmx.post(&site, "/w/1/apps", "name=").await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        answer.body.starts_with("<form class=\"nx-form\""),
        "{}",
        answer.body
    );
    assert!(answer.body.contains("aria-invalid=\"true\""));

    // The settings: a page with the panel open, or the panel alone.
    let page = alice.get(&site, "/w/1/a/einkauf/settings").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body
            .contains("<aside id=\"nx-panel\" aria-label=\"Settings panel\"><section")
    );
    assert!(page.body.contains("hx-patch=\"/w/1/a/einkauf\""));
    // Workspace 1 is written in German, so the other name is the English one.
    assert!(page.body.contains("Name in English"));
    let mut panel_only = alice.htmx(&site, Some("nx-panel")).await;
    let panel = panel_only.get(&site, "/w/1/a/einkauf/settings").await;
    assert_eq!(panel.status, StatusCode::OK);
    assert!(
        panel
            .body
            .starts_with("<section class=\"nx-panel-body\" id=\"nx-app-settings\">"),
        "{}",
        panel.body
    );
    assert!(panel.body.contains("name=\"name\" value=\"Einkauf\""));
    assert!(!panel.body.contains("nx-content"));

    // A change that is not valid: the panel again, with the message and what was typed.
    let answer = like_htmx
        .patch(
            &site,
            "/w/1/a/einkauf",
            "name=Beschaffung&internal_name=Not+Valid&label_other=Purchasing&icon=%F0%9F%9B%92&color=green",
        )
        .await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(answer.body.starts_with("<section class=\"nx-panel-body\""));
    assert!(
        answer
            .body
            .contains("An internal name starts with a letter")
    );
    assert!(answer.body.contains("name=\"name\" value=\"Beschaffung\""));
    assert!(
        answer
            .body
            .contains("name=\"internal_name\" value=\"Not Valid\"")
    );
    assert!(
        answer
            .body
            .contains("name=\"label_other\" value=\"Purchasing\"")
    );
    assert!(answer.body.contains("<option value=\"green\" selected>"));
    // A name that is taken.
    let answer = like_htmx
        .patch(&site, "/w/1/a/einkauf", "name=X&internal_name=inventory")
        .await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        answer
            .body
            .contains("This internal name is in use already.")
    );

    // A valid change: htmx is sent to the app under its new internal name.
    let answer = like_htmx
        .patch(
            &site,
            "/w/1/a/einkauf",
            "name=Beschaffung&internal_name=purchasing&label_other=Purchasing&icon=%F0%9F%9B%92&color=green&hidden=1",
        )
        .await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    assert_eq!(hx_redirect(&answer), "/w/1/a/purchasing");
    assert_eq!(
        alice.get(&site, "/w/1/a/einkauf").await.status,
        StatusCode::NOT_FOUND
    );
    // Alice reads English and gets the English name, with icon and colour.
    let page = alice.get(&site, "/w/1/a/purchasing").await;
    assert!(page.body.contains("<title>Purchasing · Inventory</title>"));
    assert!(
        page.body.contains(
            "<span class=\"nx-chip\" data-color=\"green\" aria-hidden=\"true\">🛒</span>"
        )
    );
    let list = alice.get(&site, "/w/1").await;
    assert!(list.body.contains("data-app=\"purchasing\"") && list.body.contains("hidden</span>"));

    // Bob reads German and is a viewer: the app is hidden from his list, and
    // where he opens it by its address it has its German name.
    site.t
        .owner_sql("UPDATE meta.usr SET locale = 'de' WHERE email = 'bob@example.org'")
        .await;
    let mut bob = Browser::of(&site, "bob").await;
    let list = bob.get(&site, "/w/1").await;
    assert!(list.body.contains("data-app=\"inventory\"") && !list.body.contains("purchasing"));
    let page = bob.get(&site, "/w/1/a/purchasing").await;
    assert!(page.body.contains("<title>Beschaffung · Inventory</title>"));
    assert!(!page.body.contains("/settings"));

    // Deleting: not an app with tables; the message goes to the message area.
    let answer = like_htmx.delete(&site, "/w/1/a/inventory").await;
    assert_eq!(answer.status, StatusCode::CONFLICT);
    assert_eq!(answer.header("hx-retarget"), "#nx-messages");
    assert!(answer.body.contains("This app still has tables."));
    let answer = like_htmx.delete(&site, "/w/1/a/purchasing").await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    assert_eq!(hx_redirect(&answer), "/w/1");
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(internal_name, ',') FROM meta.app WHERE workspace_id = 1"
        )
        .await,
        "inventory"
    );
}

#[tokio::test]
async fn an_app_limited_to_roles_is_there_only_for_them() {
    let site = site().await;
    site.t
        .owner_sql(
            "INSERT INTO meta.app (workspace_id, name, internal_name, position, access_roles) VALUES \
             (1, 'Intern', 'intern', 2, '{editor}'), (1, 'Halle', 'halle', 3, '{r1}'); \
             UPDATE meta.workspace SET structure_rev = structure_rev + 1 WHERE id = 1",
        )
        .await;
    // Bob is viewer with the custom role r1; Alice is admin.
    let mut bob = Browser::of(&site, "bob").await;
    let list = bob.get(&site, "/w/1").await;
    assert!(list.body.contains("data-app=\"halle\"") && !list.body.contains("ntern"));
    assert_eq!(bob.get(&site, "/w/1/a/halle").await.status, StatusCode::OK);
    assert_eq!(
        bob.get(&site, "/w/1/a/intern").await.status,
        StatusCode::NOT_FOUND
    );
    let mut alice = Browser::of(&site, "alice").await;
    let list = alice.get(&site, "/w/1").await;
    assert!(list.body.contains("data-app=\"halle\"") && list.body.contains("data-app=\"intern\""));
}

// ---------------------------------------------------------------- workspace settings

#[tokio::test]
async fn workspace_settings_are_shown_and_changed() {
    let site = site().await;
    let mut alice = Browser::of(&site, "alice").await;
    let page = alice.get(&site, "/w/1/settings").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("hx-patch=\"/w/1/settings\""));
    assert!(page.body.contains("name=\"name\" value=\"Inventory\""));
    assert!(
        page.body
            .contains("<option value=\"de\" selected>Deutsch</option>")
    );

    let mut like_htmx = alice.htmx(&site, None).await;
    let answer = like_htmx
        .patch(
            &site,
            "/w/1/settings",
            "name=Lager+Nord&internal_name=inventory&main_locale=xx&icon=&color=plaid",
        )
        .await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        answer
            .body
            .starts_with("<form class=\"nx-form\" hx-patch=\"/w/1/settings\"")
    );
    assert!(answer.body.contains("This colour is not available."));
    assert!(answer.body.contains("This language is not available."));
    assert!(answer.body.contains("value=\"Lager Nord\""));

    let answer = like_htmx
        .patch(
            &site,
            "/w/1/settings",
            "name=Lager+Nord&internal_name=inventory&main_locale=de&icon=%F0%9F%93%A6&color=teal",
        )
        .await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    assert_eq!(hx_redirect(&answer), "/w/1/settings");
    let home = alice.get(&site, "/").await;
    assert!(home.body.contains(
        "<span class=\"nx-chip\" data-color=\"teal\" aria-hidden=\"true\">📦</span><span class=\"nx-card-name\">Lager Nord</span>"
    ));
    // Bob's next page has the new name in the navigation.
    let page = Browser::of(&site, "bob").await.get(&site, "/w/1").await;
    assert!(page.body.contains("<span>Lager Nord</span>"));
}

// ---------------------------------------------------------------- organizations

#[tokio::test]
async fn organizations_and_workspaces_are_administered() {
    let site = site().await;
    with_administrators(&site).await;
    let mut root = Browser::of(&site, "root").await;
    let admin = root.get(&site, "/admin").await;
    assert_eq!(admin.status, StatusCode::OK);
    assert!(admin.body.contains("data-organization=\"1\">Acme</a>"));
    assert!(admin.body.contains("data-organization=\"2\">Other</a>"));

    // A new organization, by a plain form.
    let form = format!("_csrf={}&name=Neu+GmbH", admin.csrf());
    let answer = root.post(&site, "/admin/organizations", &form).await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER);
    assert_eq!(answer.header(LOCATION), "/o/3");
    let page = root.get(&site, "/o/3").await;
    assert!(page.body.contains("<h1>Neu GmbH</h1>"));
    assert!(
        page.body
            .contains("This organization has no workspace yet.")
    );
    assert!(page.body.contains("hx-delete=\"/admin/organizations/3\""));

    // Olga administers organization 1: she sees its workspaces and no delete button.
    let mut olga = Browser::of(&site, "olga").await;
    let page = olga.get(&site, "/o/1").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("data-workspace=\"1\"") && page.body.contains("data-workspace=\"2\"")
    );
    assert!(!page.body.contains("/admin/organizations"));
    let mut like_htmx = olga.htmx(&site, None).await;

    // Rename.
    let answer = like_htmx.patch(&site, "/o/1", "name=").await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        answer
            .body
            .starts_with("<form class=\"nx-form\" hx-patch=\"/o/1\"")
    );
    let answer = like_htmx.patch(&site, "/o/1", "name=Acme+AG").await;
    assert_eq!(
        (answer.status, hx_redirect(&answer)),
        (StatusCode::NO_CONTENT, "/o/1")
    );
    assert!(
        olga.get(&site, "/o/1")
            .await
            .body
            .contains("<h1>Acme AG</h1>")
    );

    // A new workspace: refused with the form, then created with its schema.
    let answer = like_htmx
        .post(
            &site,
            "/o/1/workspaces",
            "name=Lager&internal_name=sandbox&main_locale=de",
        )
        .await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        answer
            .body
            .starts_with("<form class=\"nx-form\" method=\"post\" action=\"/o/1/workspaces\"")
    );
    assert!(
        answer
            .body
            .contains("This internal name is in use already.")
    );
    assert!(answer.body.contains("<option value=\"de\" selected>"));
    let answer = like_htmx
        .post(
            &site,
            "/o/1/workspaces",
            "name=Lager+S%C3%BCd&internal_name=&main_locale=de",
        )
        .await;
    assert_eq!(
        (answer.status, hx_redirect(&answer)),
        (StatusCode::NO_CONTENT, "/w/4")
    );
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM pg_namespace WHERE nspname IN ('ws_4', 'ws_4_v')")
            .await,
        2
    );
    // Olga is its administrator; nobody else sees it.
    let page = olga.get(&site, "/w/4").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("<h1>Lager Süd</h1>") && page.body.contains("Acme AG · Administrator")
    );
    assert!(page.body.contains("This workspace has no app yet."));
    assert_eq!(
        Browser::of(&site, "alice")
            .await
            .get(&site, "/w/4")
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // A workspace in use is not deleted; it is archived first, which closes it.
    let answer = like_htmx
        .delete(&site, "/o/1/workspaces/4?confirmation=lager_sued")
        .await;
    assert_eq!(answer.status, StatusCode::CONFLICT);
    assert!(answer.body.contains("Archive this workspace first."));
    let answer = like_htmx
        .patch(&site, "/o/1/workspaces/4", "state=deleted")
        .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    let answer = like_htmx
        .patch(&site, "/o/2/workspaces/4", "state=archived")
        .await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    let answer = like_htmx
        .patch(&site, "/o/1/workspaces/4", "state=archived")
        .await;
    assert_eq!(
        (answer.status, hx_redirect(&answer)),
        (StatusCode::NO_CONTENT, "/o/1")
    );
    assert_eq!(olga.get(&site, "/w/4").await.status, StatusCode::NOT_FOUND);
    let page = olga.get(&site, "/o/1").await;
    assert!(page.body.contains("data-workspace=\"4\" data-archived"));
    assert!(page.body.contains("hx-delete=\"/o/1/workspaces/4\""));
    // Only the archived one offers deleting.
    assert!(!page.body.contains("hx-delete=\"/o/1/workspaces/1\""));
    // Restored and archived again.
    let answer = like_htmx
        .patch(&site, "/o/1/workspaces/4", "state=active")
        .await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    assert_eq!(olga.get(&site, "/w/4").await.status, StatusCode::OK);
    like_htmx
        .patch(&site, "/o/1/workspaces/4", "state=archived")
        .await;

    // Deleting takes the internal name, and the workspace's own organization in the address.
    let answer = like_htmx
        .delete(&site, "/o/1/workspaces/4?confirmation=Lager")
        .await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(answer.header("hx-retarget"), "#nx-messages");
    assert!(answer.body.contains("Nothing was deleted."));
    let mut root_htmx = root.htmx(&site, None).await;
    let answer = root_htmx
        .delete(&site, "/o/2/workspaces/4?confirmation=lager_sued")
        .await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(site.t.count("SELECT count(*) FROM meta.workspace").await, 4);
    let answer = like_htmx
        .delete(&site, "/o/1/workspaces/4?confirmation=lager_sued")
        .await;
    assert_eq!(
        (answer.status, hx_redirect(&answer)),
        (StatusCode::NO_CONTENT, "/o/1")
    );
    assert_eq!(
        site.t
            .count("SELECT (SELECT count(*) FROM pg_namespace WHERE nspname LIKE 'ws\\_4%') + (SELECT count(*) FROM meta.workspace WHERE id = 4)")
            .await,
        0
    );
    assert_eq!(olga.get(&site, "/w/4").await.status, StatusCode::NOT_FOUND);

    // Deleting an organization: not Olga, not one with workspaces.
    let answer = like_htmx.delete(&site, "/admin/organizations/1").await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    let answer = root_htmx.delete(&site, "/admin/organizations/1").await;
    assert_eq!(answer.status, StatusCode::CONFLICT);
    assert!(
        answer
            .body
            .contains("This organization still has workspaces.")
    );
    let answer = root_htmx.delete(&site, "/admin/organizations/3").await;
    assert_eq!(
        (answer.status, hx_redirect(&answer)),
        (StatusCode::NO_CONTENT, "/admin")
    );
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(name, ',' ORDER BY id) FROM meta.organization"
        )
        .await,
        "Acme AG,Other"
    );
}

// ---------------------------------------------------------------- the account

#[tokio::test]
async fn a_person_changes_their_own_profile() {
    let site = site().await;
    let mut alice = Browser::of(&site, "alice").await;
    let page = alice.get(&site, "/account").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("alice@example.org"));
    assert!(page.body.contains("name=\"display_name\" value=\"Alice\""));
    assert!(
        page.body
            .contains("name=\"time_zone\" value=\"Europe/Berlin\"")
    );
    assert!(
        page.body
            .contains("<option value=\"en\" selected>English</option>")
    );

    let mut like_htmx = alice.htmx(&site, None).await;
    let answer = like_htmx
        .patch(
            &site,
            "/account",
            "form=profile&display_name=&locale=fr&time_zone=Mars/Olympus",
        )
        .await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        answer
            .body
            .starts_with("<form class=\"nx-form\" hx-patch=\"/account\"")
    );
    assert!(
        answer
            .body
            .contains("The name must have 1 to 200 characters.")
    );
    assert!(answer.body.contains("This language is not available."));
    assert!(answer.body.contains("value=\"Mars/Olympus\""));
    let answer = like_htmx
        .patch(
            &site,
            "/account",
            "form=profile&display_name=Alice&locale=de&time_zone=Mars/Olympus",
        )
        .await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(answer.body.contains("This time zone is not known."));

    let answer = like_htmx
        .patch(
            &site,
            "/account",
            "form=profile&display_name=Alice+A.&locale=de&time_zone=Europe/Vienna",
        )
        .await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    assert_eq!(hx_redirect(&answer), "/account?done=profile");
    // The next page is in German and has the new name in the navigation.
    let page = alice.get(&site, "/account?done=profile").await;
    assert!(page.body.contains("<html lang=\"de\">") && page.body.contains("Gespeichert."));
    assert!(page.body.contains("<a href=\"/account\">Alice A.</a>"));
    assert!(page.body.contains("value=\"Europe/Vienna\""));
    // Only Alice changed.
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(display_name || ':' || locale, ',' ORDER BY email) FROM meta.usr WHERE email IS NOT NULL"
        )
        .await,
        "Alice A.:de,Bob:en,Carol:en,Dave:en"
    );
}

#[tokio::test]
async fn a_person_changes_their_own_password_and_is_signed_out_elsewhere() {
    let site = site().await;
    let mut here = Browser::of(&site, "alice").await;
    let mut elsewhere = Browser::of(&site, "alice").await;
    let mut bob = Browser::of(&site, "bob").await;
    let mut like_htmx = here.htmx(&site, None).await;

    let new = "a+much+better+password";
    let wrong = format!("form=password&current_password=guess&new_password={new}");
    let answer = like_htmx.patch(&site, "/account", &wrong).await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        answer
            .body
            .starts_with("<form class=\"nx-form\" hx-patch=\"/account\"")
    );
    assert!(answer.body.contains("The current password is not correct."));
    // Passwords are not put back into the form.
    assert!(!answer.body.contains("guess") && !answer.body.contains("better"));

    let short = "form=password&current_password=correct+horse+battery&new_password=short";
    let answer = like_htmx.patch(&site, "/account", short).await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        answer
            .body
            .contains("The password must have at least 10 characters.")
    );
    assert_eq!(
        elsewhere.get(&site, "/account").await.status,
        StatusCode::OK
    );

    let right = format!("form=password&current_password=correct+horse+battery&new_password={new}");
    let answer = like_htmx.patch(&site, "/account", &right).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    assert_eq!(hx_redirect(&answer), "/account?done=password");
    // This browser stays signed in, the other one of Alice is out, Bob is untouched.
    let page = here.get(&site, "/account?done=password").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Your password was changed."));
    assert_eq!(
        elsewhere.get(&site, "/account").await.status,
        StatusCode::SEE_OTHER
    );
    assert_eq!(bob.get(&site, "/account").await.status, StatusCode::OK);

    // The old password is gone, the new one works.
    let old = Browser::default()
        .login(&site, "alice@example.org", PASSWORD)
        .await;
    assert_eq!(old.status, StatusCode::UNAUTHORIZED);
    let fresh = Browser::default()
        .login(&site, "alice@example.org", "a%20much%20better%20password")
        .await;
    assert_eq!(fresh.status, StatusCode::SEE_OTHER);
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.audit_log WHERE action = 'user.password_changed'")
            .await,
        1
    );
}

#[tokio::test]
async fn an_administrator_of_the_organization_opens_a_workspace_by_joining_it() {
    let site = site().await;
    with_administrators(&site).await;
    let before = state(&site).await;
    let mut olga = Browser::of(&site, "olga").await;
    assert_eq!(olga.get(&site, "/w/1").await.status, StatusCode::NOT_FOUND);
    let page = olga.get(&site, "/o/1").await;
    assert!(page.body.contains("hx-post=\"/o/1/workspaces/1/join\""));

    // Not for people who do not administer the organization, and not through another one.
    for who in ["alice", "bob", "carol"] {
        let mut browser = Browser::of(&site, who).await;
        let mut like_htmx = browser.htmx(&site, None).await;
        for path in ["/o/1/workspaces/1/join", "/o/1/workspaces/2/join"] {
            let answer = like_htmx.post(&site, path, "").await;
            assert_eq!(answer.status, StatusCode::NOT_FOUND, "{who} {path}");
        }
        let answer = like_htmx
            .patch(&site, "/o/1/workspaces/1", "state=archived")
            .await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{who}");
    }
    let mut like_htmx = olga.htmx(&site, None).await;
    let answer = like_htmx.post(&site, "/o/2/workspaces/3/join", "").await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    let answer = like_htmx.post(&site, "/o/1/workspaces/3/join", "").await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(state(&site).await, before);
    assert_eq!(
        site.t.count("SELECT count(*) FROM meta.membership").await,
        6
    );

    // A plain form post works too; afterwards she is inside as an administrator.
    let form = format!("_csrf={}", page.csrf());
    let answer = olga.post(&site, "/o/1/workspaces/1/join", &form).await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER);
    assert_eq!(answer.header(LOCATION), "/w/1");
    let page = olga.get(&site, "/w/1").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Acme · Administrator"));
    assert!(page.body.contains("<a href=\"/w/1/a/inventory\">"));
    assert_eq!(
        olga.get(&site, "/w/1/a/inventory/settings").await.status,
        StatusCode::OK
    );
    // Workspace 2 she did not join.
    assert_eq!(olga.get(&site, "/w/2").await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        site.t.count("SELECT count(*) FROM meta.membership").await,
        7
    );
}
