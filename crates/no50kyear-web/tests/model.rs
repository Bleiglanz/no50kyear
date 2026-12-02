// SPDX-License-Identifier: MIT OR Apache-2.0

//! The data-model graph of an app (plan 7.6) through the router, against
//! PostgreSQL: the sample's tables with their fields and links, a table
//! moved and the place kept (also through a bundle into another
//! workspace), a table, a field and links made from the page, refusals,
//! and the page for administrators only.
//!
//! The sample is installed by Olga as workspace 4; Alice is an editor
//! there; Carol is no member.

mod common;

use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header::LOCATION;
use common::*;
use no50kyear_catalog::testing::scalar_text;

#[tokio::test]
async fn the_graph_shows_moves_and_makes_the_tables_of_an_app() {
    let site = site().await;
    with_administrators(&site).await;
    let mut plain = Browser::of(&site, "olga").await;
    let mut olga = plain.htmx(&site, None).await;
    let installed = olga.post(&site, "/o/1/samples/inventory", "").await;
    assert_eq!(installed.header("hx-redirect"), "/w/4");
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    site.t
        .owner_sql(
            "INSERT INTO meta.membership SELECT 4, id, 'editor' FROM meta.usr WHERE email = 'alice@example.org'",
        )
        .await;

    // The app's page leads to the graph, for its administrator.
    let app = plain.get(&site, "/w/4/a/inventory").await;
    assert!(
        app.body.contains("href=\"/w/4/a/inventory/model\""),
        "{}",
        app.body
    );
    let mut alice = Browser::of(&site, "alice").await;
    let seen = alice.get(&site, "/w/4/a/inventory").await;
    assert!(!seen.body.contains("/a/inventory/model"), "{}", seen.body);
    assert_eq!(
        alice.get(&site, "/w/4/a/inventory/model").await.status,
        StatusCode::FORBIDDEN
    );
    let mut alice_htmx = alice.htmx(&site, None).await;
    assert_eq!(
        alice_htmx
            .put(
                &site,
                "/w/4/a/inventory/model/positions",
                "table=items&x=5&y=5"
            )
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        alice_htmx
            .post(&site, "/w/4/a/inventory/model/tables", "name=Sneaky")
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(
        carol.get(&site, "/w/4/a/inventory/model").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        plain.get(&site, "/w/4/a/nothing/model").await.status,
        StatusCode::NOT_FOUND
    );

    // Every table with its fields, and a line for every link.
    let graph = plain.get(&site, "/w/4/a/inventory/model").await;
    assert_eq!(graph.status, StatusCode::OK, "{}", graph.body);
    for table in [
        "categories",
        "storage_locations",
        "suppliers",
        "items",
        "purchase_orders",
        "order_lines",
        "stock_movements",
    ] {
        assert!(
            graph.body.contains(&format!("data-table=\"{table}\"")),
            "{table}: {}",
            graph.body
        );
    }
    assert!(
        graph.body.contains("data-field=\"minimum_stock\""),
        "{}",
        graph.body
    );
    let links = site
        .t
        .count("SELECT count(*) FROM meta.relation WHERE workspace_id = 4")
        .await;
    assert!(links > 0);
    assert_eq!(
        graph.body.matches("class=\"nx-model-edge").count() as i64,
        links,
        "{}",
        graph.body
    );
    assert!(
        graph
            .body
            .contains("data-from=\"items\" data-to=\"categories\""),
        "{}",
        graph.body
    );

    // A table moved: the canvas again, with the table where it was put,
    // and kept in its settings, which the catalog reads. The sample comes
    // laid out; here nothing is placed yet.
    site.t
        .owner_sql(
            "UPDATE meta.tbl SET settings = settings - 'diagram' WHERE workspace_id = 4; \
             UPDATE meta.workspace SET structure_rev = structure_rev + 1 WHERE id = 4",
        )
        .await;
    let moved = olga
        .put(
            &site,
            "/w/4/a/inventory/model/positions",
            "table=items&x=612.4&y=80",
        )
        .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    assert!(
        moved.body.starts_with("<div id=\"nx-model\""),
        "{}",
        moved.body
    );
    assert!(
        moved
            .body
            .contains("data-table=\"items\" transform=\"translate(612 80)\""),
        "{}",
        moved.body
    );
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT (settings->'diagram')::text FROM meta.tbl WHERE workspace_id = 4 AND internal_name = 'items'"
        )
        .await,
        "{\"x\": 612, \"y\": 80}"
    );
    // The others were kept where they were drawn, not put below it.
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT (settings->'diagram')::text FROM meta.tbl WHERE workspace_id = 4 AND internal_name = 'storage_locations'"
        )
        .await,
        "{\"x\": 340, \"y\": 40}"
    );
    let again = plain.get(&site, "/w/4/a/inventory/model").await;
    assert!(
        again
            .body
            .contains("data-table=\"items\" transform=\"translate(612 80)\""),
        "{}",
        again.body
    );
    // Beyond the edge: put on it. Unreadable: refused.
    olga.put(
        &site,
        "/w/4/a/inventory/model/positions",
        "table=categories&x=-50&y=99999",
    )
    .await;
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT (settings->'diagram')::text FROM meta.tbl WHERE workspace_id = 4 AND internal_name = 'categories'"
        )
        .await,
        "{\"x\": 0, \"y\": 20000}"
    );
    assert_eq!(
        olga.put(
            &site,
            "/w/4/a/inventory/model/positions",
            "table=items&x=a&y=1"
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    // Moving is no change of structure: nothing in the log.
    let log_before = site
        .t
        .count("SELECT count(*) FROM meta.structure_migration WHERE workspace_id = 4")
        .await;

    // A table made where it was asked for.
    let made = olga
        .post(
            &site,
            "/w/4/a/inventory/model/tables",
            "name=Warehouses&x=900&y=40",
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    assert_eq!(made.header("hx-redirect"), "/w/4/a/inventory/model");
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT (settings->'diagram')::text FROM meta.tbl WHERE workspace_id = 4 AND internal_name = 'warehouses'"
        )
        .await,
        "{\"x\": 900, \"y\": 40}"
    );
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.structure_migration WHERE workspace_id = 4")
            .await,
        log_before + 1
    );
    // Without a name: the form again, with its message.
    let refused = olga
        .post(&site, "/w/4/a/inventory/model/tables", "name=")
        .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );
    assert!(
        refused.body.contains("nx-model-new-table"),
        "{}",
        refused.body
    );

    // A field of it.
    let field = olga
        .post(
            &site,
            "/w/4/a/inventory/model/fields",
            "table=warehouses&name=City&type=text",
        )
        .await;
    assert_eq!(field.status, StatusCode::NO_CONTENT, "{}", field.body);
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.field f JOIN meta.tbl t ON t.id = f.tbl_id WHERE t.workspace_id = 4 AND t.internal_name = 'warehouses' AND f.internal_name = 'city'")
            .await,
        1
    );
    // A choice goes on to its options.
    let choice = olga
        .post(
            &site,
            "/w/4/a/inventory/model/fields",
            "table=warehouses&name=Kind&type=choice",
        )
        .await;
    assert_eq!(
        choice.header("hx-redirect"),
        "/w/4/a/inventory/t/warehouses/fields/kind"
    );
    // A link is a relation, not a field; a table of no app here is refused.
    let link_field = olga
        .post(
            &site,
            "/w/4/a/inventory/model/fields",
            "table=warehouses&name=Item&type=link_one",
        )
        .await;
    assert_eq!(link_field.status, StatusCode::UNPROCESSABLE_ENTITY);
    let elsewhere = olga
        .post(
            &site,
            "/w/4/a/inventory/model/fields",
            "table=nothing&name=City&type=text",
        )
        .await;
    assert_eq!(elsewhere.status, StatusCode::UNPROCESSABLE_ENTITY);

    // Links: to one record, and many to many.
    let one = olga
        .post(
            &site,
            "/w/4/a/inventory/model/relations",
            "from=items&to=warehouses&kind=one&name=Warehouse&reverse_name=Items+stored",
        )
        .await;
    assert_eq!(one.status, StatusCode::NO_CONTENT, "{}", one.body);
    let many = olga
        .post(
            &site,
            "/w/4/a/inventory/model/relations",
            "from=warehouses&to=suppliers&kind=many_to_many&name=Suppliers&reverse_name=Warehouses",
        )
        .await;
    assert_eq!(many.status, StatusCode::NO_CONTENT, "{}", many.body);
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.relation WHERE workspace_id = 4")
            .await,
        links + 2
    );
    let graph = plain.get(&site, "/w/4/a/inventory/model").await;
    assert!(
        graph
            .body
            .contains("data-from=\"items\" data-to=\"warehouses\""),
        "{}",
        graph.body
    );
    assert!(
        graph.body.contains(
            "nx-model-edge nx-model-many\" data-from=\"warehouses\" data-to=\"suppliers\" aria-label"
        ),
        "{}",
        graph.body
    );
    // From a table of no app here: refused.
    let stranger = olga
        .post(
            &site,
            "/w/4/a/inventory/model/relations",
            "from=nothing&to=items&kind=one&name=X",
        )
        .await;
    assert_eq!(stranger.status, StatusCode::UNPROCESSABLE_ENTITY);

    // The places go along in the app's bundle.
    let bundle = plain.get(&site, "/w/4/a/inventory/bundle").await;
    assert_eq!(bundle.status, StatusCode::OK);
    olga.post(&site, "/o/1/workspaces", "name=Copy&main_locale=en")
        .await;
    let made = olga
        .clone()
        .with("content-type", "application/zip")
        .send_body(
            &site,
            Method::POST,
            "/w/5/files?name=bundle.zip",
            Some(bundle.bytes.clone()),
            false,
        )
        .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let doc: i64 = made
        .header(LOCATION)
        .split('/')
        .nth(4)
        .unwrap()
        .parse()
        .unwrap();
    let imported = olga
        .post(&site, "/w/5/apps/import", &format!("doc={doc}&name="))
        .await;
    assert_eq!(imported.status, StatusCode::NO_CONTENT, "{}", imported.body);
    for (table, place) in [
        ("items", "{\"x\": 612, \"y\": 80}"),
        ("warehouses", "{\"x\": 900, \"y\": 40}"),
    ] {
        assert_eq!(
            scalar_text(
                &site.t,
                &format!(
                    "SELECT (settings->'diagram')::text FROM meta.tbl WHERE workspace_id = 5 AND internal_name = '{table}'"
                )
            )
            .await,
            place
        );
    }
}
