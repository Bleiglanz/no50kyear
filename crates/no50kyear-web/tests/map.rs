// SPDX-License-Identifier: MIT OR Apache-2.0

//! A view as a map through the router, against PostgreSQL (plan 7.2): its
//! settings, the GeoJSON of what is in sight — points, and groups of close
//! ones by zoom — as the visitor may read it, and the table of places on
//! an instance without map tiles.
//!
//! The workspace (id 4) is created through the pages by Olga. Alice is
//! editor, Bob viewer; Carol is no member.

mod common;

use axum::http::StatusCode;
use common::*;
use serde_json::Value;

const TABLE: &str = "/w/4/a/lab/t/sites";
const MAP: &str = "/w/4/a/lab/t/sites/v/map";
const SETTINGS: &str = "name=Map&internal_name=map&c.name.on=1&c.kind.on=1&no_filter=1";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Sites").await;
    for field in [
        "name=Name&type=text",
        "name=Place&type=location",
        "name=Kind&type=choice",
    ] {
        let made = olga.post(site, &format!("{TABLE}/fields"), field).await;
        assert_eq!(
            made.status,
            StatusCode::NO_CONTENT,
            "{field}: {}",
            made.body
        );
    }
    let options = olga
        .patch(
            site,
            &format!("{TABLE}/fields/kind"),
            "name=Kind&internal_name=kind&type=choice&o.0.label=Shop&o.0.color=red&o.1.label=Depot",
        )
        .await;
    assert_eq!(options.status, StatusCode::NO_CONTENT, "{}", options.body);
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
    for record in [
        "f.name=HQ&f.place=Marienplatz&f.place.lat=48.137&f.place.lon=11.576&f.kind=Shop",
        "f.name=Depot&f.place=&f.place.lat=48.15&f.place.lon=11.6&f.kind=Depot",
        "f.name=Berlin&f.place=&f.place.lat=52.52&f.place.lon=13.405&f.kind=Shop",
        "f.name=Hamburg&f.place=Hall+3&f.place.lat=&f.place.lon=",
        "f.name=Nowhere&f.place=&f.place.lat=&f.place.lon=",
    ] {
        let made = olga
            .post(
                site,
                &format!("{TABLE}/records?view=all"),
                &format!("_form=1&back=&{record}"),
            )
            .await;
        assert!(made.status.is_success(), "{record}: {}", made.body);
    }
    let made = olga
        .post(site, &format!("{TABLE}/views"), "from=all&name=Map")
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    olga
}

async fn map_view(site: &Site, olga: &mut Browser) {
    for (wrong, says) in [
        (
            "map_location=name",
            "A map shows the places of a location field",
        ),
        ("map_location=place&map_color=name", "Colours come from"),
        ("map_location=place&gallery=1", "or a map"),
    ] {
        let refused = olga
            .put(site, MAP, &format!("{SETTINGS}&rev=1&{wrong}"))
            .await;
        assert_eq!(
            refused.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{wrong}: {}",
            refused.body
        );
        assert!(refused.body.contains(says), "{wrong}: {}", refused.body);
    }
    let saved = olga
        .put(
            site,
            MAP,
            &format!("{SETTINGS}&rev=1&map_location=place&map_color=kind"),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
}

/// The features of a GeoJSON answer: `name` for a point, `(n)` for a group.
fn features(body: &Value) -> Vec<String> {
    let mut out: Vec<String> = body["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| match f["properties"]["count"].as_u64() {
            Some(n) => format!("({n})"),
            None => f["properties"]["title"].as_str().unwrap().to_string(),
        })
        .collect();
    out.sort();
    out
}

async fn geo(site: &Site, who: &mut Browser, query: &str) -> (StatusCode, Value) {
    let answer = who.get(site, &format!("{MAP}/geo?{query}")).await;
    let body = serde_json::from_str(&answer.body).unwrap_or(Value::Null);
    (answer.status, body)
}

#[tokio::test]
async fn a_map_view_answers_what_is_in_sight_in_points_and_groups_as_the_visitor_may() {
    let site = site_with_map(no50kyear_core::config::Map {
        tiles: "https://tiles.example.org/{z}/{x}/{y}.png".into(),
        attribution: "Example maps".into(),
    })
    .await;
    let mut olga = lab(&site).await;
    map_view(&site, &mut olga).await;
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.view WHERE internal_name = 'map' AND kind = 'map'")
            .await,
        1
    );

    // The page holds the empty map and where to fetch its points.
    let mut alice = Browser::of(&site, "alice").await;
    let page = alice.get(&site, MAP).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains(
            "class=\"nx-mapview\" id=\"nx-mapview\" data-geo=\"/w/4/a/lab/t/sites/v/map/geo\""
        ),
        "{}",
        page.body
    );
    assert!(
        page.body
            .contains("data-tiles=\"https://tiles.example.org/")
    );
    assert!(page.body.contains("js/mapview."));

    // The whole world: one group of the three points; the box around them.
    let (status, all) = geo(&site, &mut alice, "zoom=2").await;
    assert_eq!(status, StatusCode::OK, "{all}");
    assert_eq!(all["type"], "FeatureCollection");
    assert_eq!(features(&all), ["(3)"]);
    assert_eq!(
        all["bbox"],
        serde_json::json!([11.576, 48.137, 13.405, 52.52])
    );
    assert_eq!(all["more"], false);
    // Closer: Munich's two together, Berlin alone; closer still, each.
    let (_, closer) = geo(&site, &mut alice, "zoom=8").await;
    assert_eq!(features(&closer), ["(2)", "Berlin"]);
    let (_, close) = geo(&site, &mut alice, "zoom=14").await;
    assert_eq!(features(&close), ["Berlin", "Depot", "HQ"]);
    // In sight: only Munich.
    let (_, munich) = geo(&site, &mut alice, "zoom=14&bbox=11,48,12,49").await;
    assert_eq!(features(&munich), ["Depot", "HQ"]);
    let hq = munich["features"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["properties"]["title"] == "HQ")
        .unwrap();
    assert_eq!(
        hq["geometry"]["coordinates"],
        serde_json::json!([11.576, 48.137])
    );
    assert_eq!(hq["properties"]["color"], "red");
    assert_eq!(
        hq["properties"]["fields"],
        serde_json::json!([["Name", "HQ"], ["Kind", "Shop"]])
    );
    assert_eq!(hq["properties"]["open"], "/w/4/a/lab/t/sites/v/map/r/1");
    // A map turned past the date line still finds what is in sight.
    let (_, around) = geo(&site, &mut alice, "zoom=3&bbox=-350,40,-340,60").await;
    assert_eq!(features(&around), ["(3)"]);
    for wrong in ["zoom=25", "bbox=1,2", "bbox=0,60,10,50", "bbox=a,b,c,d"] {
        assert_eq!(
            geo(&site, &mut alice, wrong).await.0,
            StatusCode::BAD_REQUEST,
            "{wrong}"
        );
    }

    // The view's filter decides as everywhere: only shops.
    let filter = base64_url(
        r#"{"op":"eq","left":{"op":"field","name":"name"},"right":{"op":"lit","type":"text","value":"Berlin"}}"#,
    );
    let (_, berlin) = geo(&site, &mut alice, &format!("zoom=14&filter={filter}")).await;
    assert_eq!(features(&berlin), ["Berlin"]);

    // Bob reads it; Carol is no member; a grid view has no points.
    let mut bob = Browser::of(&site, "bob").await;
    assert_eq!(
        features(&geo(&site, &mut bob, "zoom=14").await.1),
        ["Berlin", "Depot", "HQ"]
    );
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(carol.get(&site, MAP).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        geo(&site, &mut carol, "zoom=2").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        alice.get(&site, &format!("{TABLE}/v/all/geo")).await.status,
        StatusCode::NOT_FOUND
    );
    // A field Bob may not read is not in what he gets.
    site.t
        .owner_sql(
            "UPDATE meta.field SET readable_roles = '{}' WHERE workspace_id = 4 AND internal_name = 'kind'; \
             UPDATE meta.workspace SET structure_rev = structure_rev + 1 WHERE id = 4",
        )
        .await;
    let (_, seen) = geo(&site, &mut bob, "zoom=14&bbox=13,52,14,53").await;
    let berlin = &seen["features"][0]["properties"];
    assert_eq!(
        berlin["fields"],
        serde_json::json!([["Name", "Berlin"]]),
        "{seen}"
    );
    assert_eq!(berlin["color"], Value::Null);
}

#[tokio::test]
async fn without_map_tiles_a_map_view_lists_the_places() {
    let site = site().await;
    let mut olga = lab(&site).await;
    map_view(&site, &mut olga).await;
    let mut alice = Browser::of(&site, "alice").await;
    let page = alice.get(&site, MAP).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains("no map tiles configured"),
        "{}",
        page.body
    );
    assert!(!page.body.contains("data-geo"), "{}", page.body);
    for row in [
        "<td>Marienplatz</td><td>48.137000</td><td>11.576000</td>",
        "<td>Hall 3</td><td></td><td></td>",
    ] {
        assert!(page.body.contains(row), "{row}: {}", page.body);
    }
    // Nowhere has no place.
    assert!(!page.body.contains(">Nowhere<"), "{}", page.body);
}

/// A condition for the address: its JSON, base64.
fn base64_url(text: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(text)
}

/// A map on a page of the app is the view component with the saved view
/// as its source; its points come from the view's own address (parity
/// audit of 8.8, PROGRESS Q162 d).
#[tokio::test]
async fn a_map_is_shown_on_a_page_through_the_view_component() {
    let site = site_with_map(no50kyear_core::config::Map {
        tiles: "https://tiles.example.org/{z}/{x}/{y}.png".into(),
        attribution: "Example maps".into(),
    })
    .await;
    let mut olga = lab(&site).await;
    map_view(&site, &mut olga).await;
    let page = "/w/4/a/lab/pages/places";
    let made = olga.post(&site, "/w/4/a/lab/pages", "name=Places").await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let canvas = olga
        .post(&site, &format!("{page}/components"), "kind=view")
        .await;
    assert_eq!(canvas.status, StatusCode::OK, "{}", canvas.body);
    let id = site
        .t
        .count("SELECT max(id) FROM meta.component WHERE kind = 'view'")
        .await;
    let set = olga
        .put(
            &site,
            &format!("{page}/c/{id}"),
            "rev=1&width=12&source=sites/map&rows=10",
        )
        .await;
    assert_eq!(set.status, StatusCode::NO_CONTENT, "{}", set.body);
    let mut alice = Browser::of(&site, "alice").await;
    let shown = alice.get(&site, &format!("{page}/c/{id}")).await;
    assert_eq!(shown.status, StatusCode::OK, "{}", shown.body);
    assert!(
        shown
            .body
            .contains("data-geo=\"/w/4/a/lab/t/sites/v/map/geo?filter="),
        "{}",
        shown.body
    );
}
