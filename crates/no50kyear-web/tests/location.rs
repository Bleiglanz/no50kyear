// SPDX-License-Identifier: MIT OR Apache-2.0

//! Locations through the router, against PostgreSQL (plan 3.5): an address,
//! a point or both, typed in the record form or sent through the REST API,
//! checked by the server and held by the column's own check; shown as text,
//! found by its address, asked "is set / is empty", required, exported, in
//! the history — and a map in the form only where a tile source is set.
//!
//! The workspace (id 4) is created through the pages by Olga. Bob is viewer.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{Value, json};

const TABLE: &str = "/w/4/a/lab/t/places";
const RECORDS: &str = "/api/v1/workspace/4/modules/lab/tables/places/records";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Places").await;
    for field in ["name=Name&type=text", "name=Place&type=location"] {
        let made = olga.post(site, &format!("{TABLE}/fields"), field).await;
        assert_eq!(
            made.status,
            StatusCode::NO_CONTENT,
            "{field}: {}",
            made.body
        );
    }
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    site.t
        .owner_sql(
            "INSERT INTO meta.membership SELECT 4, id, 'viewer' FROM meta.usr WHERE email = 'bob@example.org'",
        )
        .await;
    olga
}

async fn save(site: &Site, olga: &mut Browser, form: &str) -> Answer {
    olga.post(
        site,
        &format!("{TABLE}/records?view=all"),
        &format!("_form=1&back=&{form}"),
    )
    .await
}

/// The names of the records a REST list answers.
fn names(list: &str) -> Vec<String> {
    let list: Value = serde_json::from_str(list).unwrap();
    list["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["fields"]["name"].as_str().unwrap_or_default().to_string())
        .collect()
}

fn encoded(json: &Value) -> String {
    json.to_string()
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[tokio::test]
async fn a_location_is_an_address_a_point_or_both_and_is_checked_on_every_way_in() {
    let site = site().await;
    let mut olga = lab(&site).await;

    // Not a key: neither unique nor indexed.
    for setting in ["unique=1", "indexed=1"] {
        let refused = olga
            .patch(
                &site,
                &format!("{TABLE}/fields/place"),
                &format!("name=Place&internal_name=place&type=location&searchable=1&{setting}"),
            )
            .await;
        assert_eq!(
            refused.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{setting}"
        );
        assert!(
            refused
                .body
                .contains("A location can be neither unique nor indexed."),
            "{}",
            refused.body
        );
    }

    // Through the form: the address, and coordinates with a comma or a point.
    let made = save(
        &site,
        &mut olga,
        "f.name=HQ&f.place=Marienplatz++1&f.place.lat=48%2C137154&f.place.lon=11.576124",
    )
    .await;
    assert!(made.status.is_success(), "{}", made.body);
    let made = save(
        &site,
        &mut olga,
        "f.name=Depot&f.place=Hall+3&f.place.lat=&f.place.lon=",
    )
    .await;
    assert!(made.status.is_success(), "{}", made.body);
    // What is wrong comes back with the form and its message.
    for (form, message) in [
        (
            "f.name=X&f.place=&f.place.lat=48&f.place.lon=",
            "A point needs both latitude and longitude.",
        ),
        (
            "f.name=X&f.place=&f.place.lat=91&f.place.lon=0",
            "Latitude goes from -90 to 90",
        ),
        (
            "f.name=X&f.place=&f.place.lat=NaN&f.place.lon=0",
            "Latitude goes from -90 to 90",
        ),
    ] {
        let refused = save(&site, &mut olga, form).await;
        assert!(refused.body.contains(message), "{form}: {}", refused.body);
        assert!(refused.body.contains("value=\"X\""), "the typed text stays");
    }

    // The grid shows the text; the cell is changed in the form.
    let mut page = Browser::of(&site, "olga").await;
    let grid = page.get(&site, &format!("{TABLE}/v/all")).await;
    assert!(
        grid.body
            .contains("data-ro>Marienplatz 1 (48.137154, 11.576124)</td>"),
        "{}",
        grid.body
    );
    assert!(grid.body.contains("data-ro>Hall 3</td>"));
    // The form has the three inputs, with the point as numbers; no map without a tile source.
    let form = page.get(&site, &format!("{TABLE}/v/all/r/1")).await;
    for input in [
        "name=\"f.place\" value=\"Marienplatz 1\"",
        "name=\"f.place.lat\" value=\"48.137154\"",
        "name=\"f.place.lon\" value=\"11.576124\"",
    ] {
        assert!(form.body.contains(input), "{input}: {}", form.body);
    }
    assert!(!form.body.contains("nx-map"));
    // A reader sees it as text.
    let mut bob = Browser::of(&site, "bob").await;
    let read = bob.get(&site, &format!("{TABLE}/v/all/r/1")).await;
    assert!(read.body.contains("Marienplatz 1 (48.137154, 11.576124)"));
    assert!(!read.body.contains("name=\"f.place.lat\""));

    // The REST API: the canonical form is an object of three parts.
    let made = olga
        .post(
            &site,
            "/w/4/settings/api-keys",
            "name=Writer&base_role=editor",
        )
        .await;
    let at = made.body.find("id=\"nx-api-key\"").unwrap();
    let rest = &made.body[at..];
    let from = rest.find("<code>").unwrap() + 6;
    let secret = &rest[from..from + rest[from..].find('<').unwrap()];
    let mut writer = Browser::default().with("authorization", &format!("Bearer {secret}"));
    let one = writer
        .json(&site, Method::GET, &format!("{RECORDS}/1"), "")
        .await;
    let one: Value = serde_json::from_str(&one.body).unwrap();
    assert_eq!(
        one["fields"]["place"],
        json!({"address": "Marienplatz 1", "lat": 48.137154, "lon": 11.576124})
    );
    let made = writer
        .json(
            &site,
            Method::POST,
            RECORDS,
            &json!({ "fields": { "name": "Buoy", "place": { "lat": -33.9, "lon": 18.4 } } })
                .to_string(),
        )
        .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    for bad in [
        json!({ "lat": 1 }),
        json!({ "lat": 1, "lon": 200 }),
        json!("Marienplatz 1"),
        json!({ "address": "x", "zoom": 3 }),
    ] {
        let refused = writer
            .json(
                &site,
                Method::POST,
                RECORDS,
                &json!({ "fields": { "name": "Bad", "place": bad } }).to_string(),
            )
            .await;
        assert_eq!(
            refused.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{bad}: {}",
            refused.body
        );
    }

    // Required, while every record has a part of a place: a place with an
    // address and no point has a value (the column is a row value, for which
    // `IS NOT NULL` would say otherwise).
    let required = olga
        .patch(
            &site,
            &format!("{TABLE}/fields/place"),
            "name=Place&internal_name=place&type=location&required=1&searchable=1",
        )
        .await;
    assert_eq!(required.status, StatusCode::NO_CONTENT, "{}", required.body);
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    assert_eq!(
        site.t
            .count(
                "SELECT count(*) FROM pg_attribute a JOIN meta.field f ON a.attname = f.physical_column \
                 JOIN meta.tbl t ON t.id = f.tbl_id AND a.attrelid = ('ws_4.' || t.physical_name)::regclass \
                 WHERE f.internal_name = 'place' AND a.attnotnull"
            )
            .await,
        1,
        "the follow-ups made the column NOT NULL"
    );
    let refused = save(
        &site,
        &mut olga,
        "f.name=Nowhere&f.place=&f.place.lat=&f.place.lon=",
    )
    .await;
    assert!(
        refused.body.contains("This field is required."),
        "{}",
        refused.body
    );
    olga.patch(
        &site,
        &format!("{TABLE}/fields/place"),
        "name=Place&internal_name=place&type=location&searchable=1",
    )
    .await;
    let made = save(
        &site,
        &mut olga,
        "f.name=Nowhere&f.place=&f.place.lat=&f.place.lon=",
    )
    .await;
    assert!(made.status.is_success(), "{}", made.body);

    // "Is empty" and its negation: a place with one part is not empty.
    let empty = json!({"op": "is_empty", "arg": {"op": "field", "name": "place"}});
    let set = json!({"op": "not", "arg": empty});
    for (filter, expected) in [
        (&empty, vec!["Nowhere"]),
        (&set, vec!["HQ", "Depot", "Buoy"]),
    ] {
        let list = writer
            .json(
                &site,
                Method::GET,
                &format!("{RECORDS}?filter={}", encoded(filter)),
                "",
            )
            .await;
        assert_eq!(list.status, StatusCode::OK, "{}", list.body);
        assert_eq!(names(&list.body), expected, "{filter}");
    }
    // Nothing else is asked of a place.
    let compared = json!({"op": "eq", "left": {"op": "field", "name": "place"}, "right": {"op": "field", "name": "place"}});
    let refused = writer
        .json(
            &site,
            Method::GET,
            &format!("{RECORDS}?filter={}", encoded(&compared)),
            "",
        )
        .await;
    assert!(!refused.status.is_success(), "{}", refused.body);

    // The search finds the address; a point has no words.
    for (q, found) in [("Marienplatz", true), ("Hall", true), ("48.137154", false)] {
        let page = page.get(&site, &format!("{TABLE}/v/all?q={q}")).await;
        assert_eq!(
            page.body.contains("Marienplatz 1 (") || page.body.contains(">Hall 3<"),
            found,
            "{q}: {}",
            page.body
        );
    }

    // The column holds itself to the ranges, whoever writes.
    let wrong = sqlx::query(
        "DO $$ BEGIN EXECUTE format('UPDATE ws_4.%I SET %I = ROW(NULL, 91, 0)::meta.location WHERE id = 1', \
         (SELECT physical_name FROM meta.tbl WHERE workspace_id = 4 AND internal_name = 'places'), \
         (SELECT physical_column FROM meta.field WHERE workspace_id = 4 AND internal_name = 'place')); END $$",
    )
    .execute(site.t.db.owner())
    .await;
    assert!(wrong.is_err(), "the CHECK refuses a latitude of 91");

    // A change is in the history, as text.
    let changed = olga
        .patch(
            &site,
            &format!("{TABLE}/r/2"),
            "_form=1&rev=1&f.name=Depot&f.place=Hall+4&f.place.lat=50&f.place.lon=8",
        )
        .await;
    assert_eq!(changed.status, StatusCode::NO_CONTENT, "{}", changed.body);
    let history = page.get(&site, &format!("{TABLE}/r/2/history")).await;
    assert!(history.body.contains("Hall 3"), "{}", history.body);
    assert!(history.body.contains("Hall 4 (50, 8)"), "{}", history.body);

    // The export has the text form, which an import reads back.
    let csv = page
        .get(&site, &format!("{TABLE}/v/all/export?format=csv"))
        .await;
    assert!(
        csv.body
            .contains("\"Marienplatz 1 (48.137154, 11.576124)\""),
        "{}",
        csv.body
    );
    // A text that starts like a formula is disarmed; the import takes the apostrophe off.
    assert!(csv.body.contains("\"'-33.9, 18.4\""), "{}", csv.body);
}

#[tokio::test]
async fn the_form_has_a_map_only_where_a_tile_source_is_set() {
    let site = site_with_map(no50kyear_core::config::Map {
        tiles: "https://tiles.example.org/{z}/{x}/{y}.png".into(),
        attribution: "<b>Example</b> maps".into(),
    })
    .await;
    let mut olga = lab(&site).await;
    let made = save(
        &site,
        &mut olga,
        "f.name=HQ&f.place=&f.place.lat=48.1&f.place.lon=11.5",
    )
    .await;
    assert!(made.status.is_success(), "{}", made.body);
    let mut page = Browser::of(&site, "olga").await;
    let form = page.get(&site, &format!("{TABLE}/v/all/r/1")).await;
    assert!(
        form.body.contains(
            "class=\"nx-map\" data-tiles=\"https://tiles.example.org/{z}/{x}/{y}.png\" \
             data-attribution=\"&lt;b&gt;Example&lt;/b&gt; maps\""
        ),
        "{}",
        form.body
    );
    assert!(form.body.contains("/vendor/leaflet.js\""), "{}", form.body);
    assert!(form.body.contains("js/location."));
    // The vendored files are served.
    let at = form.body.find("data-leaflet-css=\"").unwrap() + 18;
    let css = &form.body[at..at + form.body[at..].find('"').unwrap()];
    let served = page.get(&site, css).await;
    assert_eq!(served.status, StatusCode::OK);
    assert!(served.body.contains(".leaflet-container"));
}
