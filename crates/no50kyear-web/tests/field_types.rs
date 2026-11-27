// SPDX-License-Identifier: MIT OR Apache-2.0

//! The field types of plan 5.1 through the router, against PostgreSQL:
//! typed in the record form and in a cell, sent through the REST API,
//! checked by the server and held by the column's own check; shown,
//! sorted, filtered, in the history and the export.
//!
//! The workspace (id 4) is created through the pages by Olga. Bob is viewer.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{Value, json};

const TABLE: &str = "/w/4/a/lab/t/tasks";
const RECORDS: &str = "/api/v1/workspace/4/modules/lab/tables/tasks/records";

async fn lab(site: &Site, fields: &[&str]) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Tasks").await;
    for field in std::iter::once(&"name=Name&type=text").chain(fields) {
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

/// An API key of an editor of workspace 4.
async fn writer(site: &Site, olga: &mut Browser) -> Browser {
    let made = olga
        .post(
            site,
            "/w/4/settings/api-keys",
            "name=Writer&base_role=editor",
        )
        .await;
    let at = made.body.find("id=\"nx-api-key\"").unwrap();
    let rest = &made.body[at..];
    let from = rest.find("<code>").unwrap() + 6;
    let secret = &rest[from..from + rest[from..].find('<').unwrap()];
    Browser::default().with("authorization", &format!("Bearer {secret}"))
}

/// Runs a statement as the owner on the column of a field of the table,
/// `{t}` and `{c}` standing for their names.
async fn as_owner(site: &Site, field: &str, sql: &str) -> Result<(), sqlx::Error> {
    let sql = sql.replace("{t}", "%1$I").replace("{c}", "%2$I");
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DO $$ BEGIN EXECUTE format('{}', \
         (SELECT physical_name FROM meta.tbl WHERE workspace_id = 4 AND internal_name = 'tasks'), \
         (SELECT physical_column FROM meta.field WHERE workspace_id = 4 AND internal_name = '{field}')); END $$",
        sql.replace('\'', "''")
    )))
    .execute(site.t.db.owner())
    .await
    .map(|_| ())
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
async fn durations_colours_and_icons_are_typed_shown_sent_and_checked() {
    let site = site().await;
    let mut olga = lab(
        &site,
        &[
            "name=Effort&type=duration",
            "name=Colour&type=color",
            "name=Icon&type=icon",
        ],
    )
    .await;

    // Through the form: a duration in words, a colour of the palette, an
    // icon by name.
    let made = save(
        &site,
        &mut olga,
        "f.name=Paint&f.effort=90+min&f.colour=%231a73e8&f.icon=star",
    )
    .await;
    assert!(made.status.is_success(), "{}", made.body);
    let made = save(
        &site,
        &mut olga,
        "f.name=Wait&f.effort=0%3A15&f.colour=&f.icon=",
    )
    .await;
    assert!(made.status.is_success(), "{}", made.body);
    for (form, message) in [
        ("f.name=X&f.effort=long", "This is not a duration"),
        ("f.name=X&f.colour=blue", "This is not a colour"),
        ("f.name=X&f.icon=unicorn", "There is no such icon."),
    ] {
        let refused = save(&site, &mut olga, form).await;
        assert!(refused.body.contains(message), "{form}: {}", refused.body);
    }

    // The grid: hours and minutes, a drawn square and the hex, the icon and its name.
    let mut page = Browser::of(&site, "olga").await;
    let grid = page.get(&site, &format!("{TABLE}/v/all")).await;
    assert!(grid.body.contains(">1:30</td>"), "{}", grid.body);
    assert!(grid.body.contains(">0:15</td>"), "{}", grid.body);
    assert!(
        grid.body.contains("fill=\"#1a73e8\"") && grid.body.contains("#1a73e8</td>"),
        "{}",
        grid.body
    );
    assert!(
        grid.body.contains("class=\"nx-icon\"")
            && grid
                .body
                .contains("<span class=\"nx-icon-name\">Star</span>"),
        "{}",
        grid.body
    );
    // A cell takes what is typed: a duration in hours, a colour in short, an icon by its German name.
    let patched = olga
        .json(
            &site,
            Method::PATCH,
            &format!("{TABLE}/records?view=all"),
            &json!({"rows": [{"id": 1, "rev": 1, "set": {"effort": "2,5", "colour": "#F80", "icon": "Herz"}}]})
                .to_string(),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);
    assert!(patched.body.contains(">2:30</td>"), "{}", patched.body);
    assert!(patched.body.contains("#ff8800</td>"), "{}", patched.body);
    assert!(patched.body.contains(">Heart</span>"), "{}", patched.body);

    // The form offers the palette and the icons as choices, the value chosen.
    let form = page.get(&site, &format!("{TABLE}/v/all/r/1")).await;
    assert!(
        form.body
            .contains("name=\"f.colour\" value=\"#ff8800\" checked"),
        "a colour outside the palette is offered too: {}",
        form.body
    );
    assert!(
        form.body
            .contains("name=\"f.icon\" value=\"heart\" checked"),
        "{}",
        form.body
    );
    assert!(form.body.contains("name=\"f.effort\" value=\"2:30\""));

    // The REST API: seconds, `#rrggbb`, the icon's name.
    let mut writer = writer(&site, &mut olga).await;
    let one = writer
        .json(&site, Method::GET, &format!("{RECORDS}/1"), "")
        .await;
    let one: Value = serde_json::from_str(&one.body).unwrap();
    assert_eq!(one["fields"]["effort"], json!(9000));
    assert_eq!(one["fields"]["colour"], json!("#ff8800"));
    assert_eq!(one["fields"]["icon"], json!("heart"));
    let made = writer
        .json(
            &site,
            Method::POST,
            RECORDS,
            &json!({ "fields": { "name": "Ship", "effort": 3600, "colour": "#000000", "icon": "truck" } })
                .to_string(),
        )
        .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    for bad in [
        json!({ "effort": "1:00" }),
        json!({ "effort": 1.5 }),
        json!({ "effort": 3_600_000_001_i64 }),
        json!({ "colour": "#FFF" }),
        json!({ "colour": "red" }),
        json!({ "icon": "Herz" }),
    ] {
        let mut fields = bad.clone();
        fields["name"] = json!("Bad");
        let refused = writer
            .json(
                &site,
                Method::POST,
                RECORDS,
                &json!({ "fields": fields }).to_string(),
            )
            .await;
        assert_eq!(
            refused.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{bad}: {}",
            refused.body
        );
    }

    // Ordered by duration; a colour and an icon compare as text.
    let sorted = writer
        .json(&site, Method::GET, &format!("{RECORDS}?sort=effort"), "")
        .await;
    let sorted: Value = serde_json::from_str(&sorted.body).unwrap();
    let order: Vec<&str> = sorted["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["fields"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(order, ["Wait", "Ship", "Paint"]);
    let filter = json!({"op": "eq", "left": {"op": "field", "name": "icon"}, "right": {"op": "lit", "type": "text", "value": "truck"}});
    let found = writer
        .json(
            &site,
            Method::GET,
            &format!("{RECORDS}?filter={}", encoded(&filter)),
            "",
        )
        .await;
    assert!(
        found.body.contains("\"Ship\"") && !found.body.contains("\"Paint\""),
        "{}",
        found.body
    );

    // The columns hold themselves to their forms, whoever writes.
    for (field, sql) in [
        ("colour", "UPDATE ws_4.{t} SET {c} = 'red' WHERE id = 1"),
        ("icon", "UPDATE ws_4.{t} SET {c} = 'Star' WHERE id = 1"),
        (
            "effort",
            "UPDATE ws_4.{t} SET {c} = interval '1 month' WHERE id = 1",
        ),
        (
            "effort",
            "UPDATE ws_4.{t} SET {c} = interval '1000001 hours' WHERE id = 1",
        ),
    ] {
        assert!(as_owner(&site, field, sql).await.is_err(), "{sql}");
    }

    // A change is in the history, as the visitor reads it.
    let history = page.get(&site, &format!("{TABLE}/r/1/history")).await;
    assert!(
        history.body.contains("1:30") && history.body.contains("2:30"),
        "{}",
        history.body
    );

    // The export has the text forms, which an import reads back.
    let csv = page
        .get(&site, &format!("{TABLE}/v/all/export?format=csv"))
        .await;
    assert!(
        csv.body.contains("Paint,2:30,#ff8800,heart"),
        "{}",
        csv.body
    );

    // A reader sees them, and has no controls.
    let mut bob = Browser::of(&site, "bob").await;
    let read = bob.get(&site, &format!("{TABLE}/v/all/r/1")).await;
    assert!(read.body.contains("2:30") && read.body.contains(">Heart</span>"));
    assert!(!read.body.contains("name=\"f.icon\""));

    // Text with records does not become a colour: what it holds may be none.
    let refused = olga
        .patch(
            &site,
            &format!("{TABLE}/fields/name"),
            "name=Name&internal_name=name&type=color",
        )
        .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );

    // A backup brings them back as they were.
    let copy = restored(&site).await;
    let grid = page
        .get(&site, &format!("/w/{copy}/a/lab/t/tasks/v/all"))
        .await;
    for shown in [">2:30</td>", "#ff8800</td>", ">Heart</span>", ">0:15</td>"] {
        assert!(grid.body.contains(shown), "{shown}: {}", grid.body);
    }
}

/// Workspace 4 backed up and restored as a new one in organization 1; its id.
async fn restored(site: &Site) -> i64 {
    let dir = std::env::temp_dir().join(format!("no50kyear-types-test-{}", site.t.name));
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
    no50kyear_ddl::followup::run_pending(&site.t.db, restored.loaded.workspace)
        .await
        .unwrap();
    restored.loaded.workspace
}
