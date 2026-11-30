// SPDX-License-Identifier: MIT OR Apache-2.0

//! The automation pages of a table (plan 6.1b) through the router, against
//! PostgreSQL: the list, the editor that holds nothing and comes back after
//! every change of its controls, saving as versions, on / off, order,
//! delete — for administrators only.
//!
//! The workspace (id 4) is made through the pages by Olga: Items (name,
//! stock) and Movements (quantity, the item it moves). Bob is a viewer.

mod common;

use axum::http::StatusCode;
use common::*;
use no50kyear_catalog::testing::scalar_text;

const MOVES: &str = "/w/4/a/lab/t/movements";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    for (table, fields) in [
        (
            "Items",
            vec!["name=Name&type=text", "name=Stock&type=number"],
        ),
        (
            "Movements",
            vec![
                "name=Qty&type=number",
                "name=Item&type=link_one&target=items&reverse_name=Movements",
            ],
        ),
    ] {
        olga.post(site, "/w/4/a/lab/tables", &format!("name={table}"))
            .await;
        for field in fields {
            let made = olga
                .post(
                    site,
                    &format!("/w/4/a/lab/t/{}/fields", table.to_lowercase()),
                    field,
                )
                .await;
            assert!(made.status.is_success(), "{field}: {}", made.body);
        }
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

/// The stock of the item moves by the quantity, less what it was before.
const STOCK: &str = "name=Stock+follows&ev.create=1&ev.update=1&watch=qty\
    &c.0.f=qty&c.0.op=ne&c.0.v.k=number&c.0.v.v=0\
    &a.0.do=update_linked&a.0.link=item&a.0.s.0.f=stock&a.0.s.0.m=add\
    &a.0.s.0.v.k=sub&a.0.s.0.v.0.k=field&a.0.s.0.v.0.v=qty&a.0.s.0.v.1.k=coalesce\
    &a.0.s.0.v.1.0.k=field&a.0.s.0.v.1.0.v=old%3Aqty&a.0.s.0.v.1.1.k=number&a.0.s.0.v.1.1.v=0\
    &run_as=writer";

async fn def(site: &Site) -> String {
    scalar_text(
        &site.t,
        "SELECT def::text FROM meta.automation WHERE workspace_id = 4 ORDER BY id LIMIT 1",
    )
    .await
}

#[tokio::test]
async fn automations_are_put_together_by_pointing_and_kept_as_versions() {
    let site = site().await;
    let mut olga = lab(&site).await;

    // Nobody but administrators.
    let mut bob = Browser::of(&site, "bob").await;
    for path in [
        format!("{MOVES}/automations"),
        format!("{MOVES}/automations?new=1"),
    ] {
        let seen = bob.get(&site, &path).await;
        assert_eq!(seen.status, StatusCode::FORBIDDEN, "{path}");
    }
    let mut bob = bob.htmx(&site, None).await;
    let made = bob
        .post(&site, &format!("{MOVES}/automations"), STOCK)
        .await;
    assert_eq!(made.status, StatusCode::FORBIDDEN);

    // The fields page leads there; the list is empty, the editor new.
    let fields = olga.get(&site, &format!("{MOVES}/fields")).await;
    assert!(
        fields.body.contains("nx-automations-link"),
        "{}",
        fields.body
    );
    let list = olga.get(&site, &format!("{MOVES}/automations")).await;
    assert_eq!(list.status, StatusCode::OK);
    assert!(list.body.contains("no automations yet"), "{}", list.body);
    let new = olga.get(&site, &format!("{MOVES}/automations?new=1")).await;
    assert!(new.body.contains("id=\"nx-automation\""), "{}", new.body);

    // The editor comes back as its controls say, with what a button asked.
    let more = olga
        .post(
            &site,
            &format!("{MOVES}/automation-form"),
            "ev.create=1&a.0.do=update_linked&a.0.link=item&do=set_more.0",
        )
        .await;
    assert_eq!(more.status, StatusCode::OK);
    assert!(more.body.contains("name=\"a.0.s.0.f\""), "{}", more.body);
    // The stock of the items is among the fields to set; and the value
    // before the change is among the parts of a value.
    assert!(more.body.contains("value=\"stock\""), "{}", more.body);
    let step = olga
        .post(
            &site,
            &format!("{MOVES}/automation-form"),
            "ev.update=1&a.0.do=refuse&a.0.msg=No&do=step_more",
        )
        .await;
    assert!(step.body.contains("name=\"a.1.do\""), "{}", step.body);
    assert!(
        step.body.contains("name=\"watch\""),
        "fields to watch on a change"
    );

    // What does not fit comes back with the message, nothing saved.
    let text_into_number = olga
        .post(
            &site,
            &format!("{MOVES}/automations"),
            "name=Wrong&ev.create=1&a.0.do=set_field&a.0.s.0.f=qty&a.0.s.0.v.k=text&a.0.s.0.v.v=x",
        )
        .await;
    assert_eq!(text_into_number.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        text_into_number.body.contains("does not fit the field"),
        "{}",
        text_into_number.body
    );
    let incomplete = olga
        .post(
            &site,
            &format!("{MOVES}/automations"),
            "name=Wrong&ev.create=1&a.0.do=set_field&a.0.s.0.f=qty",
        )
        .await;
    assert_eq!(incomplete.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        incomplete.body.contains("not complete"),
        "{}",
        incomplete.body
    );
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.automation WHERE workspace_id = 4")
            .await,
        0
    );

    // Saved: the parts became the value, the field before the change `old`.
    let made = olga
        .post(&site, &format!("{MOVES}/automations"), STOCK)
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let saved = def(&site).await;
    for part in [
        r#""events": ["create", "update"]"#,
        r#""fields": ["qty"]"#,
        r#""mode": "add""#,
        r#"{"op": "old", "name": "qty"}"#,
        r#""condition": {"op": "ne", "left": {"op": "field", "name": "qty"}"#,
    ] {
        assert!(saved.contains(part), "{part} in {saved}");
    }

    // The editor shows it as saved: the test, the parts, version 1.
    let editor = olga
        .get(&site, &format!("{MOVES}/automations/stock_follows"))
        .await;
    assert_eq!(editor.status, StatusCode::OK, "{}", editor.body);
    for shown in [
        "name=\"c.0.f\"",
        "value=\"old:qty\" selected",
        "Version 1, “Stock follows”",
    ] {
        assert!(editor.body.contains(shown), "{shown}: {}", editor.body);
    }

    // Saved again: version 2; with the old revision: refused.
    let again = format!("{STOCK}&rev=1").replace("Stock+follows", "Stock");
    let saved = olga
        .put(&site, &format!("{MOVES}/automations/stock_follows"), &again)
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let stale = olga
        .put(&site, &format!("{MOVES}/automations/stock_follows"), &again)
        .await;
    assert_eq!(stale.status, StatusCode::CONFLICT, "{}", stale.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT format('%s %s %s', name, version, (SELECT count(*) FROM meta.automation_version)) FROM meta.automation"
        )
        .await,
        "Stock 2 2"
    );

    // Off and on again; the order of two.
    let off = olga
        .patch(
            &site,
            &format!("{MOVES}/automations/stock_follows/enabled"),
            "rev=2&enabled=0",
        )
        .await;
    assert_eq!(off.status, StatusCode::NO_CONTENT, "{}", off.body);
    let list = olga.get(&site, &format!("{MOVES}/automations")).await;
    assert!(list.body.contains("Switch on"), "{}", list.body);
    let second = olga
        .post(
            &site,
            &format!("{MOVES}/automations"),
            "name=Never+zero&ev.create=1&c.0.f=qty&c.0.op=empty&a.0.do=refuse&a.0.msg=Give+a+quantity&a.0.msg_other=Bitte+eine+Menge",
        )
        .await;
    assert_eq!(second.status, StatusCode::NO_CONTENT, "{}", second.body);
    let ordered = olga
        .post(
            &site,
            &format!("{MOVES}/automations/order"),
            "order=never_zero&order=stock_follows",
        )
        .await;
    assert_eq!(ordered.status, StatusCode::NO_CONTENT, "{}", ordered.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(internal_name, ',' ORDER BY position) FROM meta.automation"
        )
        .await,
        "never_zero,stock_follows"
    );
    assert!(
        scalar_text(
            &site.t,
            "SELECT def::text FROM meta.automation WHERE internal_name = 'never_zero'"
        )
        .await
        .contains(r#""other": {"de": "Bitte eine Menge"}"#)
    );

    // Deleted.
    let gone = olga
        .delete(&site, &format!("{MOVES}/automations/never_zero"))
        .await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT, "{}", gone.body);
    let missing = olga
        .get(&site, &format!("{MOVES}/automations/never_zero"))
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}
