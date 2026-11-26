// SPDX-License-Identifier: MIT OR Apache-2.0

//! Names of tables, fields and views in the reader's language (PROGRESS
//! Q109 c), through the router against PostgreSQL.
//!
//! The workspace (id 4) is written in English by Olga, who gives a table,
//! a field and a view a German name. Bob, a viewer, reads German.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use no50kyear_catalog::testing::scalar_text;

const TABLE: &str = "/w/4/a/lab/t/items";
const VIEW: &str = "/w/4/a/lab/t/items/v/all";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Items").await;
    olga.post(site, &format!("{TABLE}/fields"), "name=Title&type=text")
        .await;
    olga.post(site, &format!("{TABLE}/fields"), "name=Stock&type=number")
        .await;
    site.t
        .owner_sql(
            "INSERT INTO meta.membership SELECT 4, id, 'viewer' FROM meta.usr WHERE email = 'bob@example.org'; \
             UPDATE meta.usr SET locale = 'de' WHERE email = 'bob@example.org'",
        )
        .await;
    olga.post(
        site,
        &format!("{TABLE}/records?view=all"),
        "_form=1&back=&f.title=Bolt&f.stock=5",
    )
    .await;
    olga
}

async fn translate(site: &Site, olga: &mut Browser) {
    for (address, form) in [
        (
            TABLE.to_string(),
            "name=Items&internal_name=items&icon=&label_other=Artikel",
        ),
        (
            format!("{TABLE}/fields/title"),
            "name=Title&internal_name=title&type=text&label_other=Bezeichnung",
        ),
    ] {
        let changed = olga.patch(site, &address, form).await;
        assert_eq!(changed.status, StatusCode::NO_CONTENT, "{}", changed.body);
    }
    let rev = scalar_text(
        &site.t,
        "SELECT rev::text FROM meta.view WHERE internal_name = 'all'",
    )
    .await;
    let name = scalar_text(
        &site.t,
        "SELECT name FROM meta.view WHERE internal_name = 'all'",
    )
    .await;
    let saved = olga
        .put(
            site,
            VIEW,
            &format!("rev={rev}&name={name}&internal_name=all&c.title.on=1&c.stock.on=1&label_other=Alle+Artikel"),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
}

#[tokio::test]
async fn a_reader_sees_names_in_their_language_through_every_path() {
    let site = site().await;
    let mut olga = lab(&site).await;
    translate(&site, &mut olga).await;
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(object_kind || ':' || locale || ':' || label, ',' ORDER BY object_kind) FROM meta.translation WHERE workspace_id = 4"
        )
        .await,
        "field:de:Bezeichnung,tbl:de:Artikel,view:de:Alle Artikel"
    );
    // The main names are what they were.
    assert_eq!(
        scalar_text(&site.t, "SELECT name FROM meta.tbl WHERE workspace_id = 4").await,
        "Items"
    );

    // The page, for the German reader and for the English one.
    let mut bob = Browser::of(&site, "bob").await;
    let german = bob.get(&site, VIEW).await;
    assert_eq!(german.status, StatusCode::OK);
    for word in ["Artikel", "Bezeichnung", "Alle Artikel", "Stock"] {
        assert!(german.body.contains(word), "{word}: {}", german.body);
    }
    assert!(!german.body.contains("Title"), "{}", german.body);
    let mut plain_olga = Browser::of(&site, "olga").await;
    let english = plain_olga.get(&site, VIEW).await;
    assert!(english.body.contains("Title") && english.body.contains("Items"));
    assert!(!english.body.contains("Bezeichnung") && !english.body.contains("Artikel"));

    // The fragment.
    let mut bob_htmx = bob.htmx(&site, None).await;
    let fragment = bob_htmx.get(&site, VIEW).await;
    assert!(fragment.body.contains("Bezeichnung") && !fragment.body.contains("Title"));

    // The record form, the app page and the search.
    let form = bob.get(&site, &format!("{TABLE}/r/1")).await;
    assert!(form.body.contains("Bezeichnung") && !form.body.contains("Title"));
    let app = bob.get(&site, "/w/4/a/lab").await;
    assert!(app.body.contains("Artikel") && !app.body.contains("Items"));

    // The export: its headings are the reader's.
    let csv = bob.get(&site, &format!("{VIEW}/export?format=csv")).await;
    assert_eq!(csv.status, StatusCode::OK);
    assert!(
        csv.body.contains("Bezeichnung") && !csv.body.contains("Title"),
        "{}",
        csv.body
    );

    // The REST API answers the same to everyone: the main names.
    let made = olga
        .post(&site, "/w/4/settings/api-keys", "name=k&base_role=viewer")
        .await;
    let at = made
        .body
        .find("id=\"nx-api-key\"")
        .expect("the key is shown");
    let rest = &made.body[at..];
    let from = rest.find("<code>").unwrap() + 6;
    let secret = &rest[from..from + rest[from..].find('<').unwrap()];
    let mut key = Browser::default().with("authorization", &format!("Bearer {secret}"));
    let schema = key
        .json(
            &site,
            Method::GET,
            "/api/v1/workspace/4/modules/lab/tables/items",
            "",
        )
        .await;
    assert_eq!(schema.status, StatusCode::OK, "{}", schema.body);
    assert!(schema.body.contains("Title") && !schema.body.contains("Bezeichnung"));
}

#[tokio::test]
async fn a_form_that_edits_a_name_shows_the_main_one_whatever_the_reader_speaks() {
    let site = site().await;
    let mut olga = lab(&site).await;
    translate(&site, &mut olga).await;
    // Olga switches to German: pages are German, the forms still edit the English names.
    site.t
        .owner_sql("UPDATE meta.usr SET locale = 'de' WHERE email = 'olga@example.org'")
        .await;
    let mut olga = Browser::of(&site, "olga").await;
    let fields = olga.get(&site, &format!("{TABLE}/fields")).await;
    assert!(
        fields.body.contains("name=\"name\" value=\"Items\""),
        "{}",
        fields.body
    );
    assert!(
        fields
            .body
            .contains("name=\"label_other\" value=\"Artikel\"")
    );
    let field = olga.get(&site, &format!("{TABLE}/fields/title")).await;
    assert!(
        field.body.contains("name=\"name\" value=\"Title\""),
        "{}",
        field.body
    );
    assert!(
        field
            .body
            .contains("name=\"label_other\" value=\"Bezeichnung\"")
    );
    let view = olga.get(&site, &format!("{VIEW}?settings=1")).await;
    assert!(view.body.contains("nx-view-settings"));
    let main = scalar_text(
        &site.t,
        "SELECT name FROM meta.view WHERE internal_name = 'all'",
    )
    .await;
    assert!(
        view.body
            .contains(&format!("name=\"name\" value=\"{main}\"")),
        "{main}"
    );
    assert!(
        view.body
            .contains("name=\"label_other\" value=\"Alle Artikel\""),
        "{}",
        view.body
    );

    // An empty label takes the translation away; a form without the control leaves it.
    let mut olga = olga.htmx(&site, None).await;
    let kept = olga
        .patch(&site, TABLE, "name=Items&internal_name=items&icon=")
        .await;
    assert_eq!(kept.status, StatusCode::NO_CONTENT, "{}", kept.body);
    let gone = olga
        .patch(
            &site,
            &format!("{TABLE}/fields/title"),
            "name=Title&internal_name=title&type=text&label_other=",
        )
        .await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT, "{}", gone.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(object_kind, ',' ORDER BY object_kind) FROM meta.translation WHERE workspace_id = 4"
        )
        .await,
        "tbl,view"
    );
}

#[tokio::test]
async fn only_an_administrator_names_things_in_another_language() {
    let site = site().await;
    let mut olga = lab(&site).await;
    translate(&site, &mut olga).await;
    let mut bob = Browser::of(&site, "bob").await;
    let mut bob = bob.htmx(&site, None).await;
    let refused = bob
        .patch(
            &site,
            TABLE,
            "name=Items&internal_name=items&icon=&label_other=Zeug",
        )
        .await;
    assert!(
        refused.status == StatusCode::FORBIDDEN || refused.status == StatusCode::NOT_FOUND,
        "{}",
        refused.status
    );
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT label FROM meta.translation WHERE workspace_id = 4 AND object_kind = 'tbl'"
        )
        .await,
        "Artikel"
    );
}
