// SPDX-License-Identifier: MIT OR Apache-2.0

//! The reference app, Inventory, as far as step 1 goes: its first two
//! tables, categories and items with scalar fields, built and used through
//! the pages. This is the standing acceptance test (CLAUDE.md, "Testing and
//! definition of done"); every step extends it by what the step adds.
//!
//! Olga administers the organization and builds the app. Alice enters data
//! as editor, Bob reads as viewer, Carol belongs to another organization.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use no50kyear_catalog::testing::scalar_text;

const APP: &str = "/w/4/a/inventory";

fn hx_redirect(answer: &Answer) -> &str {
    answer.header("hx-redirect")
}

/// Adds a field and then gives it its settings, as a builder does: "+", then the column menu.
async fn field(
    site: &Site,
    builder: &mut Browser,
    table: &str,
    name: &str,
    ty: &str,
    settings: &str,
) {
    let fields = format!("{APP}/t/{table}/fields");
    let made = builder
        .post(site, &fields, &format!("name={name}&type={ty}"))
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{table}.{name}");
    if !settings.is_empty() {
        let internal = name.to_lowercase();
        let saved = builder
            .patch(
                site,
                &format!("{fields}/{internal}"),
                &format!("name={name}&internal_name={internal}&type={ty}&{settings}"),
            )
            .await;
        assert_eq!(
            saved.status,
            StatusCode::NO_CONTENT,
            "{table}.{name}: {}",
            saved.body
        );
    }
}

async fn create(site: &Site, who: &mut Browser, table: &str, form: &str) -> Answer {
    who.post(
        site,
        &format!("{APP}/t/{table}/records?view=all"),
        &format!("_form=1&{form}"),
    )
    .await
}

/// One row of a batch: id, the revision the row showed, and (field, typed text).
type Change<'a> = (i64, i64, &'a [(&'a str, &'a str)]);

fn cells(rows: &[Change]) -> String {
    let rows: Vec<serde_json::Value> = rows
        .iter()
        .map(|(id, rev, set)| {
            let set: serde_json::Map<String, serde_json::Value> = set
                .iter()
                .map(|(f, v)| (f.to_string(), serde_json::json!(v)))
                .collect();
            serde_json::json!({ "id": id, "rev": rev, "set": set })
        })
        .collect();
    serde_json::json!({ "rows": rows }).to_string()
}

fn row_ids(body: &str) -> Vec<i64> {
    body.match_indices("<tr id=\"r")
        .map(|(at, _)| body[at + 9..].split('"').next().unwrap().parse().unwrap())
        .collect()
}

#[tokio::test]
async fn inventory_step_1_categories_and_items_are_built_and_used() {
    let site = site().await;
    with_administrators(&site).await;

    // ---- An administrator of the organization makes the workspace and the app.
    let mut olga = Browser::of(&site, "olga").await.htmx(&site, None).await;
    let made = olga
        .post(&site, "/o/1/workspaces", "name=Inventory+2&main_locale=en")
        .await;
    assert_eq!(hx_redirect(&made), "/w/4");
    let made = olga.post(&site, "/w/4/apps", "name=Inventory").await;
    assert_eq!(hx_redirect(&made), APP);
    olga.patch(
        &site,
        APP,
        "name=Inventory&internal_name=inventory&label_other=Lager&icon=%F0%9F%93%A6&color=teal",
    )
    .await;

    // ---- Two tables with their fields.
    for table in ["Categories", "Items"] {
        let made = olga
            .post(&site, &format!("{APP}/tables"), &format!("name={table}"))
            .await;
        assert_eq!(made.status, StatusCode::NO_CONTENT, "{table}");
    }
    field(
        &site,
        &mut olga,
        "categories",
        "Name",
        "text",
        "required=1&unique=1&searchable=1",
    )
    .await;
    field(
        &site,
        &mut olga,
        "categories",
        "Description",
        "multiline",
        "searchable=1",
    )
    .await;
    field(
        &site,
        &mut olga,
        "items",
        "Name",
        "text",
        "required=1&searchable=1&indexed=1",
    )
    .await;
    field(
        &site,
        &mut olga,
        "items",
        "SKU",
        "text",
        "unique=1&searchable=1",
    )
    .await;
    field(
        &site,
        &mut olga,
        "items",
        "Stock",
        "number",
        "default=0&required=1",
    )
    .await;
    field(&site, &mut olga, "items", "Price", "number", "").await;
    field(&site, &mut olga, "items", "Active", "bool", "default=true").await;
    field(&site, &mut olga, "items", "Purchased", "date", "").await;
    field(&site, &mut olga, "items", "Notes", "multiline", "").await;
    // What runs after the structure changes (index builds, validation) is run by the job in a server.
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.structure_followup WHERE state <> 'ready'")
            .await,
        0
    );

    // The database is what the permission model needs: every table with forced row-level security.
    let open = site
        .t
        .count(
            "SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = 'ws_4' AND c.relkind IN ('r', 'p') AND NOT c.relispartition \
               AND NOT (c.relrowsecurity AND c.relforcerowsecurity)",
        )
        .await;
    assert_eq!(open, 0);
    // And the readable views name things as the builder did.
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(table_name || ':' || column_name, ' ' ORDER BY table_name, ordinal_position) \
             FROM information_schema.columns WHERE table_schema = 'ws_4_v' AND ordinal_position > 6"
        )
        .await,
        "categories:name categories:description items:name items:sku items:stock items:price items:active items:purchased items:notes"
    );

    // ---- Members: Alice enters data, Bob reads.
    site.t
        .owner_sql(
            "INSERT INTO meta.membership \
             SELECT 4, id, CASE email WHEN 'alice@example.org' THEN 'editor' ELSE 'viewer' END \
             FROM meta.usr WHERE email IN ('alice@example.org', 'bob@example.org')",
        )
        .await;
    let mut alice = Browser::of(&site, "alice").await.htmx(&site, None).await;
    let mut bob = Browser::of(&site, "bob").await.htmx(&site, None).await;

    // The app in the navigation, with its tables.
    let home = Browser::of(&site, "alice").await.get(&site, APP).await;
    assert!(
        home.body.contains("data-table=\"categories\"")
            && home.body.contains("data-table=\"items\"")
    );
    assert!(
        home.body
            .contains("<span class=\"nx-chip\" data-color=\"teal\" aria-hidden=\"true\">📦</span>")
    );

    // ---- Categories through the form.
    for (name, description) in [
        ("Fasteners", "Bolts, nuts, washers"),
        ("Tools", ""),
        ("Paint", "Indoor and outdoor"),
    ] {
        let made = create(
            &site,
            &mut alice,
            "categories",
            &format!(
                "f.name={name}&f.description={}",
                description.replace(' ', "+")
            ),
        )
        .await;
        assert_eq!(made.status, StatusCode::NO_CONTENT, "{name}");
    }
    // A name twice: refused at its field, in words.
    let twice = create(&site, &mut alice, "categories", "f.name=Tools").await;
    assert_eq!(twice.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        twice
            .body
            .contains("Another record has this value already.")
    );
    let unnamed = create(&site, &mut alice, "categories", "f.name=&f.description=x").await;
    assert!(unnamed.body.contains("This field is required."));
    assert_eq!(
        site.t.count("SELECT count(*) FROM ws_4_v.categories").await,
        3
    );

    // ---- Items: two through the form, then the grid for the rest and for changes.
    let made = create(&site, &mut alice, "items", "f.name=Hex+bolt+M8&f.sku=HB-8&f.stock=250&f.price=0.12&f.active=true&f.purchased=2026-10-01&f.notes=Box+of+250").await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    // Stock and active are not named: their defaults apply.
    create(
        &site,
        &mut alice,
        "items",
        "f.name=Claw+hammer&f.sku=CH-1&f.price=14.90",
    )
    .await;
    let records = format!("{APP}/t/items/records?view=all");
    for name in ["Wall paint 10 l", "Washer M8", "Screwdriver set"] {
        let made = create(
            &site,
            &mut alice,
            "items",
            &format!("f.name={}", name.replace(' ', "+")),
        )
        .await;
        assert_eq!(made.status, StatusCode::NO_CONTENT, "{name}");
    }
    let edited = alice
        .json(
            &site,
            Method::PATCH,
            &records,
            &cells(&[
                (
                    3,
                    1,
                    &[("sku", "WP-10"), ("stock", "12"), ("price", "39.50")],
                ),
                (
                    4,
                    1,
                    &[("sku", "WA-8"), ("stock", "1,000"), ("price", "0.02")],
                ),
                (
                    5,
                    1,
                    &[("sku", "SD-6"), ("stock", "7"), ("active", "false")],
                ),
            ]),
        )
        .await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.body);
    // A SKU that another item has: nothing of the batch is written, the cell is marked.
    let clash = alice
        .json(
            &site,
            Method::PATCH,
            &records,
            &cells(&[(5, 2, &[("sku", "HB-8")]), (4, 2, &[("stock", "999")])]),
        )
        .await;
    assert_eq!(clash.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(clash.body.contains(
        "class=\"nx-cell-error\" title=\"Another record has this value already.\">HB-8</td>"
    ));
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(sku || '=' || stock, ' ' ORDER BY id) FROM ws_4_v.items"
        )
        .await,
        "HB-8=250 CH-1=0 WP-10=12 WA-8=1000 SD-6=7"
    );

    // ---- Reading: sorted, filtered, and in the reader's language.
    let by_stock = bob
        .get(&site, &format!("{APP}/t/items/v/all?sort=-stock"))
        .await;
    assert_eq!(row_ids(&by_stock.body), [4, 1, 3, 5, 2]);
    assert!(
        by_stock
            .body
            .contains("<td data-f=\"stock\" data-kind=\"number\" data-ro>1,000</td>")
    );
    let found = bob
        .get(
            &site,
            &format!("{APP}/t/items/v/all/filter?field=name&test=contains&value=m8"),
        )
        .await;
    let found = bob.get(&site, found.header("location")).await;
    assert_eq!(row_ids(&found.body), [1, 4]);
    let inactive = bob
        .get(
            &site,
            &format!("{APP}/t/items/v/all/filter?field=active&test=eq&value=false"),
        )
        .await;
    let inactive = bob.get(&site, inactive.header("location")).await;
    assert_eq!(row_ids(&inactive.body), [5]);
    site.t
        .owner_sql("UPDATE meta.usr SET locale = 'de' WHERE email = 'bob@example.org'")
        .await;
    let mut bob = Browser::of(&site, "bob").await.htmx(&site, None).await;
    let german = bob.get(&site, &format!("{APP}/t/items/v/all")).await;
    assert!(
        german.body.contains(">1.000</td>")
            && german.body.contains(">39,50</td>")
            && german.body.contains(">01.10.2026</td>")
    );
    // The viewer changes nothing.
    assert_eq!(
        bob.json(
            &site,
            Method::PATCH,
            &records,
            &cells(&[(1, 1, &[("stock", "0")])])
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        create(&site, &mut bob, "items", "f.name=x").await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        bob.get(&site, &format!("{APP}/t/items/fields"))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    // Carol finds none of it.
    let mut carol = Browser::of(&site, "carol").await.htmx(&site, None).await;
    for path in [
        "/w/4",
        APP,
        &format!("{APP}/t/items/v/all"),
        &format!("{APP}/t/categories/r/1"),
    ] {
        assert_eq!(
            carol.get(&site, path).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }

    // ---- History: a stock correction and its undoing.
    let sold = alice
        .patch(
            &site,
            &format!("{APP}/t/items/r/1"),
            "_form=1&rev=1&f.name=Hex+bolt+M8&f.stock=200",
        )
        .await;
    assert_eq!(sold.status, StatusCode::NO_CONTENT);
    let history = alice
        .get(&site, &format!("{APP}/t/items/r/1/history"))
        .await;
    assert!(history.body.contains(
        "<span class=\"nx-history-old\">250</span> → <span class=\"nx-history-new\">200</span>"
    ));
    assert!(history.body.contains(" · Alice</p>"));
    // The newest entry is the first in the list.
    let marker = "data-seq=\"";
    let at = history.body.find(marker).expect("an entry") + marker.len();
    let seq = history.body[at..].split('"').next().unwrap();
    let undone = alice
        .post(
            &site,
            &format!("{APP}/t/items/r/1/history"),
            &format!("seq={seq}&field=stock&rev=2"),
        )
        .await;
    assert_eq!(undone.status, StatusCode::NO_CONTENT, "{}", undone.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT stock || '/' || rev FROM ws_4_v.items WHERE id = 1"
        )
        .await,
        "250/3"
    );

    // ---- The builder goes on working while there is data.
    // A new required field needs a default for the items there are.
    let fields = format!("{APP}/t/items/fields");
    olga.post(&site, &fields, "name=Unit&type=text").await;
    let unit = olga
        .patch(
            &site,
            &format!("{fields}/unit"),
            "name=Unit&internal_name=unit&type=text&required=1&default=pcs",
        )
        .await;
    assert_eq!(unit.status, StatusCode::NO_CONTENT);
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    // A number with values does not become a date (package 2.2a has no way
    // for that); the message says why.
    let retype = olga
        .patch(
            &site,
            &format!("{fields}/price"),
            "name=Price&internal_name=price&type=date",
        )
        .await;
    assert_eq!(retype.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        retype
            .body
            .contains("This change of type is only possible while the table has no records.")
    );
    // A field goes to the trash after confirmation and comes back with its values.
    let asked = olga.delete(&site, &format!("{fields}/notes")).await;
    assert_eq!(asked.status, StatusCode::CONFLICT);
    olga.delete(&site, &format!("{fields}/notes?confirm=1"))
        .await;
    assert!(
        !alice
            .get(&site, &format!("{APP}/t/items/v/all"))
            .await
            .body
            .contains("Box of 250")
    );
    olga.patch(&site, &format!("{fields}/notes"), "state=active")
        .await;
    assert!(
        alice
            .get(&site, &format!("{APP}/t/items/v/all"))
            .await
            .body
            .contains("Box of 250")
    );
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    // The structure log has every change, with who made it.
    let log = olga.get(&site, "/w/4/structure").await;
    assert_eq!(log.status, StatusCode::OK);
    assert!(
        log.body.matches("data-change=").count() >= 20,
        "{}",
        log.body.matches("data-change=").count()
    );
    let open = scalar_text(
        &site.t,
        "SELECT coalesce(string_agg(kind || ':' || state || ':' || left(statement, 90) || ':' || coalesce(error, ''), ' | '), 'none') \
         FROM meta.structure_followup WHERE state <> 'ready'",
    )
    .await;
    assert_eq!(open, "none");
    assert!(
        !log.body.contains("data-state=\"failed\"") && !log.body.contains("data-state=\"pending\"")
    );
    // After all of it the data is whole.
    assert_eq!(
        scalar_text(&site.t, "SELECT count(*) || ' items, ' || sum(stock) || ' in stock, units: ' || string_agg(DISTINCT unit, ',') FROM ws_4_v.items").await,
        "5 items, 1269 in stock, units: pcs"
    );
}
