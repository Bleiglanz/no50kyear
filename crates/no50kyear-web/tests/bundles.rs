// SPDX-License-Identifier: MIT OR Apache-2.0

//! The bundle of an app (plan 7.5) through the router, against PostgreSQL:
//! the sample's app exported with and without its records, what the
//! archive holds and what it does not (the people's addresses, history),
//! imported into another workspace as a new app with everything it is made
//! of, under another name, refused where its tables' names are taken, and
//! for administrators only.
//!
//! The sample is installed by Olga as workspace 4; Alice is an editor
//! there; Carol is no member.

mod common;

use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE, LOCATION};
use axum::http::{Method, StatusCode};
use common::*;
use no50kyear_catalog::testing::scalar_text;
use std::io::Read;

/// The files of an archive, by name.
fn entries(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    (0..archive.len())
        .map(|i| {
            let mut entry = archive.by_index(i).unwrap();
            let mut content = Vec::new();
            entry.read_to_end(&mut content).unwrap();
            (entry.name().unwrap().to_string(), content)
        })
        .collect()
}

fn entry<'e>(all: &'e [(String, Vec<u8>)], name: &str) -> &'e [u8] {
    &all.iter()
        .find(|(n, _)| n == name)
        .unwrap_or_else(|| panic!("no {name}"))
        .1
}

/// Uploads a bundle into a workspace as `who`; the number of its document.
async fn upload(site: &Site, who: &Browser, ws: i64, bytes: &[u8]) -> i64 {
    let made = who
        .clone()
        .with("content-type", "application/zip")
        .send_body(
            site,
            Method::POST,
            &format!("/w/{ws}/files?name=bundle.zip"),
            Some(bytes.to_vec()),
            false,
        )
        .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    made.header(LOCATION)
        .split('/')
        .nth(4)
        .unwrap()
        .parse()
        .unwrap()
}

async fn records(site: &Site, ws: i64) -> i64 {
    let mut all = 0;
    for table in [
        "categories",
        "storage_locations",
        "suppliers",
        "items",
        "purchase_orders",
        "order_lines",
        "stock_movements",
    ] {
        all += site
            .t
            .count(&format!("SELECT count(*) FROM ws_{ws}_v.{table}"))
            .await;
    }
    all
}

#[tokio::test]
async fn an_app_goes_from_one_workspace_into_another_as_a_bundle() {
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

    // The app's page offers the bundle to its administrator, not to an editor.
    let page = plain.get(&site, "/w/4/a/inventory").await;
    assert!(
        page.body.contains("action=\"/w/4/a/inventory/bundle\""),
        "{}",
        page.body
    );
    let mut alice = Browser::of(&site, "alice").await;
    let seen = alice.get(&site, "/w/4/a/inventory").await;
    assert!(!seen.body.contains("/bundle"), "{}", seen.body);
    assert_eq!(
        alice
            .get(&site, "/w/4/a/inventory/bundle?data=1")
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(
        carol.get(&site, "/w/4/a/inventory/bundle").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        plain.get(&site, "/w/4/a/nothing/bundle").await.status,
        StatusCode::NOT_FOUND
    );

    // With its records: a zip named after the app.
    let full = plain.get(&site, "/w/4/a/inventory/bundle?data=1").await;
    assert_eq!(full.status, StatusCode::OK, "{}", full.body);
    assert_eq!(full.header(CONTENT_TYPE), "application/zip");
    assert_eq!(
        full.header(CONTENT_DISPOSITION),
        "attachment; filename=\"inventory.zip\""
    );
    let all = entries(&full.bytes);
    let manifest: serde_json::Value = serde_json::from_slice(entry(&all, "manifest.json")).unwrap();
    assert_eq!(manifest["kind"], "app");
    assert_eq!(manifest["data"], true);
    assert_eq!(manifest["app"]["internal_name"], "inventory");
    assert_eq!(manifest["tables"].as_array().unwrap().len(), 7);
    let catalog = String::from_utf8(entry(&all, "catalog.json").to_vec()).unwrap();
    // Nobody's address or name, no folder, no history.
    assert!(!catalog.contains("@example.org"), "{catalog}");
    assert!(!catalog.contains("\"display_name\""), "{catalog}");
    let parsed: serde_json::Value = serde_json::from_str(&catalog).unwrap();
    assert_eq!(parsed["folders"], serde_json::json!([]));
    assert!(entry(&all, "data/history.csv").is_empty());
    assert!(!all.iter().any(|(n, _)| n == "data/comments.csv"));
    // The scripts once more as files to read.
    let script = String::from_utf8(entry(&all, "scripts/take_one_out.js").to_vec()).unwrap();
    assert!(script.contains("export default"), "{script}");
    assert!(all.iter().any(|(n, _)| n == "scripts/running_low.html"));
    // The export is in the audit log.
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.audit_log WHERE action = 'app.exported' AND workspace_id = 4")
            .await,
        1
    );

    // Without its records: definitions only.
    let bare = plain.get(&site, "/w/4/a/inventory/bundle").await;
    let bare_entries = entries(&bare.bytes);
    let bare_manifest: serde_json::Value =
        serde_json::from_slice(entry(&bare_entries, "manifest.json")).unwrap();
    assert_eq!(bare_manifest["data"], false);
    assert_eq!(bare_manifest["tables"], serde_json::json!([]));
    assert!(!bare_entries.iter().any(|(n, _)| n.starts_with("data/t_")));

    // A workspace of its own takes it, with everything it is made of.
    olga.post(&site, "/o/1/workspaces", "name=Copy&main_locale=en")
        .await;
    let home = plain.get(&site, "/w/5").await;
    assert!(
        home.body.contains("hx-post=\"/w/5/apps/import\""),
        "{}",
        home.body
    );
    let doc = upload(&site, &olga, 5, &full.bytes).await;
    let imported = olga
        .post(&site, "/w/5/apps/import", &format!("doc={doc}&name="))
        .await;
    assert_eq!(imported.status, StatusCode::NO_CONTENT, "{}", imported.body);
    assert_eq!(imported.header("hx-redirect"), "/w/5/a/inventory");
    no50kyear_ddl::followup::run_pending(&site.t.db, 5)
        .await
        .unwrap();
    assert_eq!(records(&site, 5).await, records(&site, 4).await);
    for (what, sql) in [
        (
            "views",
            "SELECT count(*) FROM meta.view WHERE workspace_id = {}",
        ),
        (
            "forms",
            "SELECT count(*) FROM meta.form_layout WHERE workspace_id = {}",
        ),
        (
            "prints",
            "SELECT count(*) FROM meta.print_layout WHERE workspace_id = {}",
        ),
        (
            "rules",
            "SELECT count(*) FROM meta.permission_rule WHERE workspace_id = {}",
        ),
        (
            "scripts",
            "SELECT count(*) FROM meta.js_module WHERE workspace_id = {} AND published > 0",
        ),
        (
            "automations",
            "SELECT count(*) FROM meta.automation WHERE workspace_id = {}",
        ),
        (
            "pages",
            "SELECT count(*) FROM meta.page WHERE workspace_id = {}",
        ),
        (
            "components",
            "SELECT count(*) FROM meta.component WHERE workspace_id = {}",
        ),
        (
            "options",
            "SELECT count(*) FROM meta.choice_option o JOIN meta.field f ON f.id = o.field_id WHERE f.workspace_id = {}",
        ),
    ] {
        let there = site.t.count(&sql.replace("{}", "4")).await;
        // The sample has no form layout of its own.
        assert!(there > 0 || what == "forms", "{what}");
        assert_eq!(site.t.count(&sql.replace("{}", "5")).await, there, "{what}");
    }
    // A condition that names an option names the option of the same label
    // here (the ids differ: the options of workspace 4 came first).
    let condition = |ws: i64| {
        format!(
            "SELECT string_agg(o.label || '/' || (o.id::text = '{{}}')::text, ',') FROM meta.automation a \
             JOIN meta.choice_option o ON o.id = (a.def #>> '{{condition,right,value}}')::int \
             JOIN meta.field f ON f.id = o.field_id AND f.workspace_id = {ws} \
             WHERE a.workspace_id = {ws} AND a.def #>> '{{condition,right,type}}' = 'choice'"
        )
    };
    let there = scalar_text(&site.t, &condition(4)).await;
    assert!(!there.is_empty());
    assert_eq!(scalar_text(&site.t, &condition(5)).await, there);
    // Everything it attributes to someone is Olga's.
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(DISTINCT u.email, ',') FROM ws_5_v.items i JOIN meta.usr u ON u.id = i.created_by"
        )
        .await,
        "olga@example.org"
    );
    let items = plain.get(&site, "/w/5/a/inventory/t/items/v/all").await;
    assert_eq!(items.status, StatusCode::OK, "{}", items.body);
    assert!(items.body.contains("Hex bolt M8") && items.body.contains(">Fasteners</a>"));
    let stock = plain.get(&site, "/w/5/a/inventory/t/items/v/stock").await;
    assert!(
        stock.body.contains(">Take one out</button>"),
        "{}",
        stock.body
    );

    // Once more: its tables are there now, and nothing is made.
    let doc = upload(&site, &olga, 5, &bare.bytes).await;
    let apps = site
        .t
        .count("SELECT count(*) FROM meta.app WHERE workspace_id = 5")
        .await;
    let again = olga
        .post(&site, "/w/5/apps/import", &format!("doc={doc}&name=Second"))
        .await;
    assert!(
        again
            .body
            .contains("already has tables of these internal names: categories, items"),
        "{}",
        again.body
    );
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.app WHERE workspace_id = 5")
            .await,
        apps
    );

    // Under another name, without records, in a third workspace.
    olga.post(&site, "/o/1/workspaces", "name=Third&main_locale=en")
        .await;
    let doc = upload(&site, &olga, 6, &bare.bytes).await;
    let named = olga
        .post(
            &site,
            "/w/6/apps/import",
            &format!("doc={doc}&name=Stock+room"),
        )
        .await;
    assert_eq!(
        named.header("hx-redirect"),
        "/w/6/a/stock_room",
        "{}",
        named.body
    );
    assert_eq!(records(&site, 6).await, 0);
    assert_eq!(
        scalar_text(&site.t, "SELECT name FROM meta.app WHERE workspace_id = 6").await,
        "Stock room"
    );
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.view WHERE workspace_id = 6")
            .await,
        site.t
            .count("SELECT count(*) FROM meta.view WHERE workspace_id = 4")
            .await
    );

    // Not a bundle; nothing named; an editor; a file of another workspace.
    let backup_doc = upload(&site, &olga, 6, b"PK not really").await;
    let wrong = olga
        .post(&site, "/w/6/apps/import", &format!("doc={backup_doc}"))
        .await;
    assert!(
        wrong
            .body
            .contains("This file is not the bundle of an app."),
        "{}",
        wrong.body
    );
    let nothing = olga.post(&site, "/w/6/apps/import", "doc=").await;
    assert!(
        nothing.body.contains("Choose the bundle first."),
        "{}",
        nothing.body
    );
    let mut alice_htmx = alice.htmx(&site, None).await;
    let hers = upload(&site, &alice_htmx, 4, &bare.bytes).await;
    let editor = alice_htmx
        .post(&site, "/w/4/apps/import", &format!("doc={hers}&name=Mine"))
        .await;
    assert_eq!(editor.status, StatusCode::FORBIDDEN, "{}", editor.body);
    // A document of another workspace is no document here.
    let others = olga
        .post(&site, "/w/6/apps/import", &format!("doc={hers}&name=Mine"))
        .await;
    assert!(
        others.body.contains("This file does not exist."),
        "{}",
        others.body
    );
}

/// The internal names of the tables of an app, in order.
async fn tables_of(site: &Site, ws: i64, app: &str) -> String {
    scalar_text(
        &site.t,
        &format!(
            "SELECT coalesce(string_agg(t.internal_name, ',' ORDER BY t.internal_name), '') FROM meta.tbl t \
             JOIN meta.app a ON a.id = t.app_id WHERE t.workspace_id = {ws} AND a.internal_name = '{app}' AND t.state = 'active'"
        ),
    )
    .await
}

#[tokio::test]
async fn a_newer_bundle_goes_over_the_app_after_a_comparison_and_takes_nothing_away() {
    let site = site().await;
    with_administrators(&site).await;
    let mut plain = Browser::of(&site, "olga").await;
    let mut olga = plain.htmx(&site, None).await;
    olga.post(&site, "/o/1/samples/inventory", "").await;
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    let first = plain.get(&site, "/w/4/a/inventory/bundle").await.bytes;

    // The app grows in workspace 4: a table of brands that items link to,
    // a note on items, a view renamed, a script changed.
    olga.post(&site, "/w/4/a/inventory/tables", "name=Brands")
        .await;
    olga.post(
        &site,
        "/w/4/a/inventory/t/brands/fields",
        "name=Name&type=text",
    )
    .await;
    for field in [
        "name=Shelf+note&type=text",
        "name=Brand&type=link_one&target=brands&reverse_name=Items",
    ] {
        let made = olga
            .post(&site, "/w/4/a/inventory/t/items/fields", field)
            .await;
        assert!(
            made.status.is_success() || made.status.is_redirection(),
            "{}",
            made.body
        );
    }
    site.t
        .owner_sql("UPDATE meta.view SET name = 'Stock levels' WHERE workspace_id = 4 AND internal_name = 'stock'")
        .await;
    site.t
        .owner_sql(
            "WITH m AS (SELECT id, published FROM meta.js_module WHERE workspace_id = 4 AND internal_name = 'take_one_out'), \
                  v AS (INSERT INTO meta.js_version (module_id, workspace_id, version, source, template, style, props, sandboxed) \
                        SELECT m.id, 4, m.published + 1, x.source || '\n// two', x.template, x.style, x.props, x.sandboxed \
                        FROM m JOIN meta.js_version x ON x.module_id = m.id AND x.version = m.published RETURNING version) \
             UPDATE meta.js_module SET published = (SELECT version FROM v) WHERE id = (SELECT id FROM m)",
        )
        .await;
    site.t
        .owner_sql("UPDATE meta.workspace SET structure_rev = structure_rev + 1 WHERE id = 4")
        .await;
    let second = plain.get(&site, "/w/4/a/inventory/bundle").await.bytes;

    // Workspace 5 has the first one, with records, and a field of its own.
    olga.post(&site, "/o/1/workspaces", "name=Copy&main_locale=en")
        .await;
    let doc = upload(&site, &olga, 5, &first).await;
    olga.post(&site, "/w/5/apps/import", &format!("doc={doc}"))
        .await;
    olga.post(
        &site,
        "/w/5/a/inventory/t/items/fields",
        "name=Local+note&type=text",
    )
    .await;
    let records_before = records(&site, 5).await;
    let page = plain.get(&site, "/w/5").await;
    assert!(
        page.body.contains("over the app “Inventory”"),
        "{}",
        page.body
    );

    // The comparison: what comes, what changes, what stays; nothing yet.
    let doc = upload(&site, &olga, 5, &second).await;
    let compared = olga
        .post(
            &site,
            "/w/5/apps/import",
            &format!("doc={doc}&into=inventory"),
        )
        .await;
    assert_eq!(compared.status, StatusCode::OK, "{}", compared.body);
    let rows: Vec<&str> = compared.body.split("<tr data-status=").skip(1).collect();
    let row = |status: &str, kind: &str, name: &str| {
        rows.iter().any(|r| {
            r.starts_with(&format!("\"{status}\" data-kind=\"{kind}\""))
                && r.contains(&format!("<code>{name}</code>"))
        })
    };
    assert!(row("added", "table", "brands"), "{}", compared.body);
    assert!(row("added", "field", "shelf_note"), "{}", compared.body);
    assert!(row("added", "field", "brand"), "{}", compared.body);
    assert!(row("changed", "view", "stock"), "{}", compared.body);
    assert!(
        row("changed", "script", "take_one_out"),
        "{}",
        compared.body
    );
    assert!(row("only_here", "field", "local_note"), "{}", compared.body);
    assert!(
        !rows
            .iter()
            .any(|r| r.starts_with("\"changed\" data-kind=\"automation\"")),
        "{}",
        compared.body
    );
    assert!(compared.body.contains("name=\"confirm\" value=\"1\""));
    assert_eq!(
        tables_of(&site, 5, "inventory").await.matches(',').count(),
        6
    );

    // Written over the app.
    let applied = olga
        .post(
            &site,
            "/w/5/apps/import",
            &format!("doc={doc}&into=inventory&confirm=1"),
        )
        .await;
    assert_eq!(applied.status, StatusCode::NO_CONTENT, "{}", applied.body);
    assert_eq!(applied.header("hx-redirect"), "/w/5/a/inventory");
    no50kyear_ddl::followup::run_pending(&site.t.db, 5)
        .await
        .unwrap();
    assert_eq!(
        tables_of(&site, 5, "inventory").await,
        "brands,categories,items,order_lines,purchase_orders,stock_movements,storage_locations,suppliers"
    );
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(f.internal_name, ',' ORDER BY f.internal_name) FROM meta.field f JOIN meta.tbl t ON t.id = f.tbl_id \
             WHERE t.workspace_id = 5 AND t.internal_name = 'items' AND f.internal_name IN ('shelf_note', 'brand', 'local_note')"
        )
        .await,
        "brand,local_note,shelf_note"
    );
    assert_eq!(records(&site, 5).await, records_before);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT name FROM meta.view WHERE workspace_id = 5 AND internal_name = 'stock'"
        )
        .await,
        "Stock levels"
    );
    assert!(
        scalar_text(
            &site.t,
            "SELECT v.source FROM meta.js_module m JOIN meta.js_version v ON v.module_id = m.id AND v.version = m.published \
             WHERE m.workspace_id = 5 AND m.internal_name = 'take_one_out'"
        )
        .await
        .ends_with("// two")
    );
    // The older versions stay; the new one is the next.
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.js_version v JOIN meta.js_module m ON m.id = v.module_id WHERE m.workspace_id = 5 AND m.internal_name = 'take_one_out'")
            .await,
        2
    );
    let items = plain.get(&site, "/w/5/a/inventory/t/items/v/all").await;
    assert_eq!(items.status, StatusCode::OK, "{}", items.body);

    // The same bundle once more: the app is what it holds.
    let doc = upload(&site, &olga, 5, &second).await;
    let again = olga
        .post(
            &site,
            "/w/5/apps/import",
            &format!("doc={doc}&into=inventory"),
        )
        .await;
    let changed: Vec<&str> = again
        .body
        .split("<tr data-status=")
        .skip(1)
        .filter(|r| r.starts_with("\"added\"") || r.starts_with("\"changed\""))
        .collect();
    assert!(changed.is_empty(), "{changed:?}");
    assert!(!again.body.contains("name=\"confirm\""), "{}", again.body);

    // Where a table of the bundle is another app's, it is refused.
    olga.post(&site, "/o/1/workspaces", "name=Third&main_locale=en")
        .await;
    let doc = upload(&site, &olga, 6, &first).await;
    olga.post(&site, "/w/6/apps/import", &format!("doc={doc}"))
        .await;
    olga.post(&site, "/w/6/apps", "name=Extra").await;
    olga.post(&site, "/w/6/a/extra/tables", "name=Brands").await;
    let doc = upload(&site, &olga, 6, &second).await;
    let refused = olga
        .post(
            &site,
            "/w/6/apps/import",
            &format!("doc={doc}&into=inventory"),
        )
        .await;
    assert!(
        refused
            .body
            .contains("Tables of the bundle are tables of other apps here"),
        "{}",
        refused.body
    );
    assert!(!refused.body.contains("name=\"confirm\""));
    let forced = olga
        .post(
            &site,
            "/w/6/apps/import",
            &format!("doc={doc}&into=inventory&confirm=1"),
        )
        .await;
    assert!(
        forced
            .body
            .contains("Tables of the bundle are tables of other apps here"),
        "{}",
        forced.body
    );
    assert!(!tables_of(&site, 6, "inventory").await.contains("brands"));
}
