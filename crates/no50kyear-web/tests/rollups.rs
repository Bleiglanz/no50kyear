// SPDX-License-Identifier: MIT OR Apache-2.0

//! Rollups through the router, against PostgreSQL (plan 5.3): a field of
//! orders that counts, sums or joins their lines, worked out when it is read
//! — as the reader sees the lines — written by nobody, and the fields it is
//! made of kept as they are.
//!
//! The workspace (id 4) is created through the pages by Olga. Bob is viewer.

mod common;

use axum::http::{Method, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::*;
use serde_json::{Value, json};

const ORDERS: &str = "/w/4/a/lab/t/orders";
const LINES: &str = "/w/4/a/lab/t/lines";
const RECORDS: &str = "/api/v1/workspace/4/modules/lab/tables/orders/records";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    for table in ["Orders", "Lines", "Tags"] {
        olga.post(site, "/w/4/a/lab/tables", &format!("name={table}"))
            .await;
    }
    for (table, field) in [
        ("orders", "name=Name&type=text"),
        ("orders", "name=Count&type=number"),
        ("orders", "name=Pieces&type=number"),
        ("orders", "name=Items&type=text"),
        ("orders", "name=Note&type=text"),
        ("orders", "name=Labels&type=number"),
        ("tags", "name=Name&type=text"),
        (
            "orders",
            "name=Tags&type=link_many&target=tags&many_to_many=1&reverse_name=Orders",
        ),
        ("lines", "name=Item&type=text"),
        ("lines", "name=Qty&type=number"),
        (
            "lines",
            "name=Order&type=link_one&target=orders&reverse_name=Lines",
        ),
    ] {
        let made = olga
            .post(site, &format!("/w/4/a/lab/t/{table}/fields"), field)
            .await;
        assert!(made.status.is_success(), "{field}: {}", made.body);
    }
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    site.t
        .owner_sql("INSERT INTO meta.membership SELECT 4, id, 'viewer' FROM meta.usr WHERE email = 'bob@example.org'")
        .await;
    for (table, record) in [
        ("orders", "f.name=First&f.note=keep"),
        ("orders", "f.name=Second"),
        ("tags", "f.name=Urgent"),
        ("tags", "f.name=Paid"),
        ("lines", "f.item=Bolt&f.qty=4&f.order=%231"),
        ("lines", "f.item=Nut&f.qty=1&f.order=%231"),
        ("lines", "f.item=Cap&f.qty=10&f.order=%232"),
    ] {
        let made = olga
            .post(
                site,
                &format!("/w/4/a/lab/t/{table}/records?view=all"),
                &format!("_form=1&back=&{record}"),
            )
            .await;
        assert!(made.status.is_success(), "{record}: {}", made.body);
    }
    // Order 1 has both tags.
    let tagged = olga
        .patch(
            site,
            &format!("{ORDERS}/r/1"),
            "_form=1&rev=1&f.name=First&f.tags=&f.tags=%231&f.tags=%232",
        )
        .await;
    assert!(tagged.status.is_success(), "{}", tagged.body);
    olga
}

async fn rollup(
    site: &Site,
    olga: &mut Browser,
    field: &str,
    ty: &str,
    of: &str,
    aggregate: &str,
) -> Answer {
    olga.patch(
        site,
        &format!("{ORDERS}/fields/{field}"),
        &format!("name={field}&internal_name={field}&type={ty}&rollup_of={of}&rollup_aggregate={aggregate}"),
    )
    .await
}

#[tokio::test]
async fn a_rollup_sums_up_the_linked_records_as_the_reader_sees_them() {
    let site = site().await;
    let mut olga = lab(&site).await;

    // The settings page offers the lists and the fields of their records.
    let mut page = Browser::of(&site, "olga").await;
    let settings = page.get(&site, &format!("{ORDERS}/fields/count")).await;
    assert!(
        settings
            .body
            .contains("<option value=\"lines.qty\">Lines – Qty</option>"),
        "{}",
        settings.body
    );
    // What does not fit is refused.
    for (field, ty, of, aggregate, says) in [
        (
            "count",
            "number",
            "lines.item",
            "sum",
            "is not of the field",
        ),
        ("items", "text", "lines.qty", "sum", "is not of the field"),
        ("count", "number", "nothing", "count", "is not there"),
        (
            "note",
            "text",
            "lines.item",
            "concat",
            "Only an empty field",
        ),
    ] {
        let refused = rollup(&site, &mut olga, field, ty, of, aggregate).await;
        assert_eq!(
            refused.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{of} {aggregate}"
        );
        assert!(
            refused.body.contains(says),
            "{of} {aggregate}: {}",
            refused.body
        );
    }
    for (field, ty, of, aggregate) in [
        ("count", "number", "lines", "count"),
        ("pieces", "number", "lines.qty", "sum"),
        ("items", "text", "lines.item", "concat"),
        ("labels", "number", "tags", "count"),
    ] {
        let set = rollup(&site, &mut olga, field, ty, of, aggregate).await;
        assert_eq!(set.status, StatusCode::NO_CONTENT, "{field}: {}", set.body);
    }

    // Worked out when read: in the API, the grid, a filter.
    let made = olga
        .post(
            &site,
            "/w/4/settings/api-keys",
            "name=Reader&base_role=editor",
        )
        .await;
    let at = made.body.find("id=\"nx-api-key\"").unwrap();
    let rest = &made.body[at..];
    let from = rest.find("<code>").unwrap() + 6;
    let secret = rest[from..from + rest[from..].find('<').unwrap()].to_string();
    let mut api = Browser::default().with("authorization", &format!("Bearer {secret}"));
    let one = api
        .json(&site, Method::GET, &format!("{RECORDS}/1"), "")
        .await;
    let one: Value = serde_json::from_str(&one.body).unwrap();
    assert_eq!(one["fields"]["count"], json!("2"));
    assert_eq!(one["fields"]["pieces"], json!("5"));
    assert_eq!(one["fields"]["items"], json!("Bolt; Nut"));
    assert_eq!(one["fields"]["labels"], json!("2"));
    let filter = json!({"op": "gt", "left": {"op": "field", "name": "pieces"}, "right": {"op": "lit", "type": "number", "value": "6"}});
    let found = api
        .json(
            &site,
            Method::GET,
            &format!(
                "{RECORDS}?filter={}",
                URL_SAFE_NO_PAD.encode(filter.to_string())
            ),
            "",
        )
        .await;
    let found: Value = serde_json::from_str(&found.body).unwrap();
    let names: Vec<&str> = found["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["fields"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Second"]);
    let grid = page.get(&site, &format!("{ORDERS}/v/all")).await;
    assert!(grid.body.contains(">Bolt; Nut</td>"), "{}", grid.body);
    // A new line counts at once.
    olga.post(
        &site,
        &format!("{LINES}/records?view=all"),
        "_form=1&back=&f.item=Pin&f.qty=2&f.order=%231",
    )
    .await;
    let one = api
        .json(&site, Method::GET, &format!("{RECORDS}/1"), "")
        .await;
    let one: Value = serde_json::from_str(&one.body).unwrap();
    assert_eq!(one["fields"]["pieces"], json!("7"));

    // Written by nobody; not an order of a view.
    let refused = api
        .json(
            &site,
            Method::PATCH,
            &format!("{RECORDS}/1"),
            &json!({"fields": {"count": "9"}, "_expected": {"rev": 2}}).to_string(),
        )
        .await;
    assert!(refused.status.is_client_error(), "{}", refused.body);
    let refused = api
        .json(&site, Method::GET, &format!("{RECORDS}?sort=count"), "")
        .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);

    // A reader counts what the rules let them see: Bob sees lines of more than one piece.
    let read = URL_SAFE_NO_PAD.encode(
        json!({"op": "gt", "left": {"op": "field", "name": "qty"}, "right": {"op": "lit", "type": "number", "value": "1"}}).to_string(),
    );
    let rules = olga
        .put(&site, &format!("{LINES}/rules"), &format!("roles.read.editor=1&roles.read.viewer=1&cond.read={read}&roles.create.editor=1&cond.create=&roles.edit.editor=1&cond.edit=&cond.after=&roles.delete.editor=1&cond.delete="))
        .await;
    assert_eq!(rules.status, StatusCode::NO_CONTENT, "{}", rules.body);
    let mut bob = Browser::of(&site, "bob").await;
    let theirs = bob.get(&site, &format!("{ORDERS}/v/all/r/1")).await;
    assert!(
        theirs.body.contains("Bolt; Pin") && !theirs.body.contains("Nut"),
        "{}",
        theirs.body
    );

    // The list and the field it is made of keep their name, type and place.
    let refused = olga
        .patch(
            &site,
            &format!("{LINES}/fields/item"),
            "name=Item&internal_name=article&type=text",
        )
        .await;
    assert!(
        refused.body.contains("is worked out from it"),
        "{}",
        refused.body
    );
    let refused = olga.delete(&site, &format!("{ORDERS}/fields/lines")).await;
    assert!(
        refused.body.contains("is worked out from it"),
        "{}",
        refused.body
    );

    // Not summed up any more: an empty field again, which can be written.
    let plain = rollup(&site, &mut olga, "items", "text", "", "count").await;
    assert_eq!(plain.status, StatusCode::NO_CONTENT, "{}", plain.body);
    let one = api
        .json(&site, Method::GET, &format!("{RECORDS}/2"), "")
        .await;
    let one: Value = serde_json::from_str(&one.body).unwrap();
    assert_eq!(one["fields"]["items"], Value::Null);
}
