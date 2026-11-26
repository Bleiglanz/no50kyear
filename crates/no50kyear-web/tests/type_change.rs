// SPDX-License-Identifier: MIT OR Apache-2.0

//! Changing the type of a field in a table that has records, through the
//! pages: the confirmation when values would be lost, the field while the
//! change runs, and the grid, the form and the history afterwards.
//!
//! The workspace (id 4, app `lab`, table `items`) is created through the
//! pages by Olga, its administrator. Alice is editor.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use no50kyear_catalog::testing::scalar_text;

const VIEW: &str = "/w/4/a/lab/t/items/v/all";
const TABLE: &str = "/w/4/a/lab/t/items";
const RECORDS: &str = "/w/4/a/lab/t/items/records?view=all";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut like_htmx = olga.htmx(site, None).await;
    like_htmx
        .post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    like_htmx.post(site, "/w/4/apps", "name=Lab").await;
    like_htmx
        .post(site, "/w/4/a/lab/tables", "name=Items")
        .await;
    for name in ["Name", "Stock"] {
        like_htmx
            .post(
                site,
                &format!("{TABLE}/fields"),
                &format!("name={name}&type=text"),
            )
            .await;
    }
    site.t
        .owner_sql(
            "INSERT INTO meta.membership SELECT 4, id, 'editor' FROM meta.usr WHERE email = 'alice@example.org'",
        )
        .await;
    like_htmx
}

fn set(id: i64, rev: i64, field: &str, value: &str) -> String {
    serde_json::json!({ "rows": [{ "id": id, "rev": rev, "set": { field: value } }] }).to_string()
}

#[tokio::test]
async fn a_type_is_changed_with_records_after_saying_what_is_lost() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let settings = format!("{TABLE}/fields/stock");
    for (name, stock) in [("Bolt", "12.50"), ("Nut", "many"), ("Washer", "7")] {
        let saved = olga
            .post(
                &site,
                RECORDS,
                &format!("_form=1&back=&f.name={name}&f.stock={stock}"),
            )
            .await;
        assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    }

    // One value is no number: the change is shown first, with what it costs.
    let form = "name=Stock&internal_name=stock&type=number&default=0&searchable=1";
    let asked = olga.patch(&site, &settings, form).await;
    assert_eq!(asked.status, StatusCode::CONFLICT);
    assert_eq!(asked.header("hx-retarget"), "#nx-panel");
    assert!(
        asked
            .body
            .contains("One value has no form in the new type."),
        "{}",
        asked.body
    );
    assert!(asked.body.contains("ADD COLUMN"));
    // The button sends the form once more, confirmed.
    for hidden in [
        "<input type=\"hidden\" name=\"type\" value=\"number\">",
        "<input type=\"hidden\" name=\"default\" value=\"0\">",
        "<input type=\"hidden\" name=\"confirm\" value=\"1\">",
    ] {
        assert!(asked.body.contains(hidden), "{hidden}: {}", asked.body);
    }
    assert!(asked.body.contains(&format!("hx-patch=\"{settings}\"")));
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(type || ':' || state, ' ' ORDER BY id) FROM meta.field WHERE workspace_id = 4"
        )
        .await,
        "text:active text:active"
    );
    let done = olga
        .patch(&site, &settings, &format!("{form}&confirm=1"))
        .await;
    assert_eq!(done.status, StatusCode::NO_CONTENT, "{}", done.body);

    // While it runs the field is text as before, and says what it is becoming.
    let page = olga.clone().get(&site, &format!("{TABLE}/fields")).await;
    assert!(
        page.body
            .contains("<span class=\"nx-tag\" data-changing>becoming Number</span>"),
        "{}",
        page.body
    );
    assert_eq!(page.body.matches("data-field=\"stock\"").count(), 1);
    let grid = olga.clone().get(&site, VIEW).await;
    assert!(
        grid.body
            .contains("<td data-f=\"stock\" data-kind=\"text\">many</td>")
    );
    let typed = olga
        .json(&site, Method::PATCH, RECORDS, &set(3, 1, "stock", "8"))
        .await;
    assert_eq!(typed.status, StatusCode::OK, "{}", typed.body);
    // It cannot be changed again or thrown away meanwhile.
    let again = olga
        .patch(&site, &settings, "name=Stock&internal_name=stock&type=text")
        .await;
    assert_eq!(again.status, StatusCode::CONFLICT);
    assert!(again.body.contains("still being changed"), "{}", again.body);
    let trash = olga.delete(&site, &settings).await;
    assert_eq!(trash.status, StatusCode::CONFLICT);

    // The work behind it, as the worker does it.
    let summary = no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    assert_eq!(summary.failed, 0);

    // Now it is a number: shown and typed as one, empty where the text was none.
    let grid = olga.clone().get(&site, VIEW).await;
    for cell in [
        "<td data-f=\"stock\" data-kind=\"number\">12.50</td>",
        "<td data-f=\"stock\" data-kind=\"number\"></td>",
        "<td data-f=\"stock\" data-kind=\"number\">8</td>",
    ] {
        assert!(grid.body.contains(cell), "{cell}: {}", grid.body);
    }
    let page = olga.clone().get(&site, &format!("{TABLE}/fields")).await;
    assert!(!page.body.contains("data-changing"));
    assert!(
        page.body
            .contains("<div class=\"nx-row\" data-field=\"stock_old\" data-trashed>")
    );
    let refused = olga
        .json(&site, Method::PATCH, RECORDS, &set(2, 1, "stock", "many"))
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    let typed = olga
        .json(
            &site,
            Method::PATCH,
            RECORDS,
            &set(2, 1, "stock", "1,000.5"),
        )
        .await;
    assert_eq!(typed.status, StatusCode::OK, "{}", typed.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(name || '=' || coalesce(stock::text, '-') || '/' || rev, ' ' ORDER BY id) FROM ws_4_v.items"
        )
        .await,
        "Bolt=12.50/1 Nut=1000.5/2 Washer=8/2"
    );
    // A new record gets the default of the new type.
    olga.post(&site, RECORDS, "_form=1&back=&f.name=Screw")
        .await;
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT stock::text FROM ws_4_v.items WHERE name = 'Screw'"
        )
        .await,
        "0"
    );

    // The history keeps what the field held as text, and goes on with the numbers.
    let mut panel = olga.clone().with("hx-target", "nx-panel");
    let history = panel.get(&site, &format!("{TABLE}/r/2/history")).await;
    assert_eq!(history.status, StatusCode::OK);
    assert!(history.body.contains("many"), "{}", history.body);
    assert!(history.body.contains("1,000.5"), "{}", history.body);
    // An editor sees and writes the field like any other number.
    let mut alice = Browser::of(&site, "alice").await;
    let mut as_alice = alice.htmx(&site, None).await;
    let typed = as_alice
        .json(&site, Method::PATCH, RECORDS, &set(1, 1, "stock", "13"))
        .await;
    assert_eq!(typed.status, StatusCode::OK, "{}", typed.body);
    // And cannot change types.
    let denied = as_alice
        .patch(
            &site,
            &settings,
            "name=Stock&internal_name=stock&type=text&confirm=1",
        )
        .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN);
}
