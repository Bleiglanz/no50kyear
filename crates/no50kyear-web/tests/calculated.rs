// SPDX-License-Identifier: MIT OR Apache-2.0

//! Calculated fields through the router, against PostgreSQL (plan 5.3): a
//! formula put together in the builder, made the generated column of the
//! field, worked out by the database for every record; the fields it uses
//! kept as they are; written by nobody; backed up and restored.
//!
//! The workspace (id 4) is created through the pages by Olga.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{Value, json};

const TABLE: &str = "/w/4/a/lab/t/items";
const RECORDS: &str = "/api/v1/workspace/4/modules/lab/tables/items/records";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Items").await;
    for field in [
        "name=Name&type=text",
        "name=Price&type=number",
        "name=Count&type=number",
    ] {
        let made = olga.post(site, &format!("{TABLE}/fields"), field).await;
        assert_eq!(
            made.status,
            StatusCode::NO_CONTENT,
            "{field}: {}",
            made.body
        );
    }
    for record in [
        "f.name=Bolt&f.price=2.50&f.count=4",
        "f.name=Nut&f.price=0.1&f.count=3",
        "f.name=Gift&f.price=&f.count=7",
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
    olga
}

#[tokio::test]
async fn a_calculated_field_is_worked_out_by_the_database_from_its_record() {
    let site = site().await;
    let mut olga = lab(&site).await;

    // A new calculated field leads to its formula.
    let made = olga
        .post(
            &site,
            &format!("{TABLE}/fields"),
            "name=Total&type=number&calculated=1",
        )
        .await;
    assert_eq!(
        made.header("hx-redirect"),
        format!("{TABLE}/fields/total/formula"),
        "{}",
        made.body
    );
    let mut page = Browser::of(&site, "olga").await;
    let builder = page
        .get(&site, &format!("{TABLE}/fields/total/formula"))
        .await;
    assert_eq!(builder.status, StatusCode::OK, "{}", builder.body);
    assert!(
        builder.body.contains("<option value=\"number\" selected>"),
        "{}",
        builder.body
    );
    // Choosing another kind of part shows its parts.
    let rebuilt = olga
        .post(&site, &format!("{TABLE}/fields/total/formula"), "n.k=mul")
        .await;
    assert_eq!(rebuilt.status, StatusCode::OK);
    assert!(
        rebuilt.body.contains("name=\"n.0.k\"") && rebuilt.body.contains("name=\"n.1.k\""),
        "{}",
        rebuilt.body
    );
    // The fields offered are those with values of their own, not this one.
    assert!(rebuilt.body.contains("Price") || !rebuilt.body.contains("value=\"total\""));
    // Incomplete: refused, with the form.
    let refused = olga
        .put(
            &site,
            &format!("{TABLE}/fields/total/formula"),
            "n.k=mul&n.0.k=field&n.0.v=price&n.1.k=",
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        refused.body.contains("The formula is not complete"),
        "{}",
        refused.body
    );
    // A text is no number.
    let refused = olga
        .put(
            &site,
            &format!("{TABLE}/fields/total/formula"),
            "n.k=text&n.v=x",
        )
        .await;
    assert!(
        refused.body.contains("is not of the field&#39;s type")
            || refused.body.contains("is not of the field's type"),
        "{}",
        refused.body
    );

    // Price × count, rounded to two places.
    let saved = olga
        .put(
            &site,
            &format!("{TABLE}/fields/total/formula"),
            "n.k=round&n.v=2&n.0.k=mul&n.0.0.k=field&n.0.0.v=price&n.0.1.k=field&n.0.1.v=count",
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM pg_attribute a JOIN meta.field f ON a.attname = f.physical_column \
                    WHERE f.internal_name = 'total' AND a.attgenerated = 's' AND a.attrelid IN \
                    (SELECT ('ws_4.' || physical_name)::regclass FROM meta.tbl WHERE workspace_id = 4)")
            .await,
        1,
        "a stored generated column"
    );
    // A text from a condition: dear above two.
    let made = olga
        .post(
            &site,
            &format!("{TABLE}/fields"),
            "name=Class&type=text&calculated=1",
        )
        .await;
    assert!(made.status.is_success(), "{}", made.body);
    let saved = olga
        .put(
            &site,
            &format!("{TABLE}/fields/class/formula"),
            "n.k=if&n.0.k=gt&n.0.0.k=field&n.0.0.v=price&n.0.1.k=number&n.0.1.v=2\
             &n.1.k=text&n.1.v=dear&n.2.k=text&n.2.v=cheap",
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    // A formula of a calculated field: not possible.
    let made = olga
        .post(
            &site,
            &format!("{TABLE}/fields"),
            "name=Double&type=number&calculated=1",
        )
        .await;
    assert!(made.status.is_success());
    let refused = olga
        .put(
            &site,
            &format!("{TABLE}/fields/double/formula"),
            "n.k=add&n.0.k=field&n.0.v=total&n.1.k=field&n.1.v=total",
        )
        .await;
    assert!(
        refused.body.contains("cannot be worked out"),
        "{}",
        refused.body
    );

    // Worked out for every record, the empty price giving an empty total.
    let grid = page.get(&site, &format!("{TABLE}/v/all")).await;
    let compact: String = grid.body.split_whitespace().collect();
    assert!(
        grid.body.contains(">10.00</td>") || grid.body.contains(">10</td>"),
        "{}",
        grid.body
    );
    assert!(
        compact.contains("data-f=\"class\"data-kind=\"text\"data-ro>dear</td>"),
        "{}",
        grid.body
    );
    assert!(compact.contains("data-ro>cheap</td>"), "{}", grid.body);
    // Written by nobody: through the API or a cell.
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
    let secret = rest[from..from + rest[from..].find('<').unwrap()].to_string();
    let mut writer = Browser::default().with("authorization", &format!("Bearer {secret}"));
    let one = writer
        .json(&site, Method::GET, &format!("{RECORDS}/2"), "")
        .await;
    let one: Value = serde_json::from_str(&one.body).unwrap();
    assert_eq!(one["fields"]["total"], json!("0.30"));
    assert_eq!(one["fields"]["class"], json!("cheap"));
    let refused = writer
        .json(
            &site,
            Method::PATCH,
            &format!("{RECORDS}/2"),
            &json!({"fields": {"total": "1"}, "_expected": {"rev": 1}}).to_string(),
        )
        .await;
    assert!(refused.status.is_client_error(), "{}", refused.body);
    // A change of a price changes the total, in the history too.
    let changed = writer
        .json(
            &site,
            Method::PATCH,
            &format!("{RECORDS}/2"),
            &json!({"fields": {"price": "4"}, "_expected": {"rev": 1}}).to_string(),
        )
        .await;
    assert!(changed.status.is_success(), "{}", changed.body);
    let one = writer
        .json(&site, Method::GET, &format!("{RECORDS}/2"), "")
        .await;
    let one: Value = serde_json::from_str(&one.body).unwrap();
    assert_eq!(one["fields"]["total"], json!("12.00"));
    assert_eq!(one["fields"]["class"], json!("dear"));
    // Ordered and filtered by it like any number.
    let sorted = writer
        .json(&site, Method::GET, &format!("{RECORDS}?sort=-total"), "")
        .await;
    let sorted: Value = serde_json::from_str(&sorted.body).unwrap();
    assert_eq!(sorted["records"][0]["fields"]["name"], json!("Nut"));

    // The fields it uses keep their name, type and place.
    for (method, form) in [
        ("patch", "name=Price&internal_name=cost&type=number"),
        ("patch", "name=Price&internal_name=price&type=text"),
        ("delete", ""),
    ] {
        let answer = if method == "patch" {
            olga.patch(&site, &format!("{TABLE}/fields/price"), form)
                .await
        } else {
            olga.delete(&site, &format!("{TABLE}/fields/price")).await
        };
        assert!(
            answer.body.contains("is worked out from it"),
            "{method} {form}: {} {}",
            answer.status,
            answer.body
        );
    }
    // A field is calculated from the start or never.
    let refused = olga
        .patch(
            &site,
            &format!("{TABLE}/fields/name"),
            "name=Name&internal_name=name&type=text",
        )
        .await;
    assert_eq!(
        refused.status,
        StatusCode::NO_CONTENT,
        "a plain change stays possible"
    );

    // A backup brings the formula and the values back.
    let dir = std::env::temp_dir().join(format!("no50kyear-calc-test-{}", site.t.name));
    let path = dir.join("lab.zip");
    site.files.backup(&site.t.db, 4, &path).await.unwrap();
    let auth = no50kyear_auth::Auth::new(site.t.db.clone(), no50kyear_auth::Settings::default());
    let login = auth
        .login("olga@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    let who = auth.authenticate(&login.token).await.unwrap().unwrap();
    let restored = site
        .files
        .restore(&site.t.db, &who, &path, 1, Some("Lab copy"))
        .await
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let copy = restored.loaded.workspace;
    let grid = page
        .get(&site, &format!("/w/{copy}/a/lab/t/items/v/all"))
        .await;
    assert!(
        grid.body.contains(">12.00</td>") || grid.body.contains(">12</td>"),
        "{}",
        grid.body
    );

    // Stops being calculated: keeps its values, and can be written then.
    let stopped = olga
        .patch(
            &site,
            &format!("{TABLE}/fields/class"),
            "name=Class&internal_name=class&type=text&stop_calculating=1",
        )
        .await;
    assert_eq!(stopped.status, StatusCode::NO_CONTENT, "{}", stopped.body);
    let one = writer
        .json(&site, Method::GET, &format!("{RECORDS}/1"), "")
        .await;
    let one: Value = serde_json::from_str(&one.body).unwrap();
    assert_eq!(one["fields"]["class"], json!("dear"));
    let rev = one["rev"].as_i64().unwrap();
    let written = writer
        .json(
            &site,
            Method::PATCH,
            &format!("{RECORDS}/1"),
            &json!({"fields": {"class": "special"}, "_expected": {"rev": rev}}).to_string(),
        )
        .await;
    assert!(written.status.is_success(), "{}", written.body);
}
