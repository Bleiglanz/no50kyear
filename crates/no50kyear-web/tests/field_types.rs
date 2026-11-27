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

#[tokio::test]
async fn appointments_have_an_end_after_their_start_and_need_not_overlap_within_a_room() {
    let site = site().await;
    let mut olga = lab(
        &site,
        &["name=Room&type=text", "name=When&type=appointment"],
    )
    .await;
    // An appointment is never unique; "no overlap" is asked for instead.
    let refused = olga
        .patch(
            &site,
            &format!("{TABLE}/fields/when"),
            "name=When&internal_name=when&type=appointment&unique=1",
        )
        .await;
    assert!(
        refused.body.contains("An appointment cannot be unique"),
        "{}",
        refused.body
    );
    // Counted within a field that is no other field of the table: refused.
    let refused = olga
        .patch(
            &site,
            &format!("{TABLE}/fields/when"),
            "name=When&internal_name=when&type=appointment&no_overlap=1&no_overlap_within=when",
        )
        .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );
    // The settings page offers it, with the fields it can be counted within.
    let mut page = Browser::of(&site, "olga").await;
    let settings = page.get(&site, &format!("{TABLE}/fields/when")).await;
    assert!(
        settings.body.contains("name=\"no_overlap\"")
            && settings
                .body
                .contains("<option value=\"room\">Room</option>"),
        "{}",
        settings.body
    );
    let set = olga
        .patch(
            &site,
            &format!("{TABLE}/fields/when"),
            "name=When&internal_name=when&type=appointment&indexed=1&no_overlap=1&no_overlap_within=room",
        )
        .await;
    assert_eq!(set.status, StatusCode::NO_CONTENT, "{}", set.body);
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM pg_constraint WHERE conname ~ '^f_[0-9]+_ex$' AND contype = 'x' AND connamespace = 'ws_4'::regnamespace")
            .await,
        1
    );

    // Through the form: start and end in the visitor's time zone (UTC here).
    let made = save(
        &site,
        &mut olga,
        "f.name=Standup&f.room=Blue&f.when=2026-07-15T09%3A00&f.when.end=2026-07-15T09%3A15",
    )
    .await;
    assert!(made.status.is_success(), "{}", made.body);
    for (form, message) in [
        // The same room at the same time.
        (
            "f.name=Clash&f.room=Blue&f.when=2026-07-15T09%3A10&f.when.end=2026-07-15T10%3A00",
            "This appointment overlaps another one.",
        ),
        (
            "f.name=Backwards&f.room=Blue&f.when=2026-07-15T11%3A00&f.when.end=2026-07-15T10%3A00",
            "The end must be later than the start.",
        ),
        (
            "f.name=Half&f.room=Blue&f.when=2026-07-15T11%3A00&f.when.end=",
            "An appointment needs both a start and an end.",
        ),
    ] {
        let refused = save(&site, &mut olga, form).await;
        assert!(refused.body.contains(message), "{form}: {}", refused.body);
    }
    // Another room, or right after: no overlap.
    for form in [
        "f.name=Review&f.room=Red&f.when=2026-07-15T09%3A00&f.when.end=2026-07-15T10%3A00",
        "f.name=Planning&f.room=Blue&f.when=2026-07-15T09%3A15&f.when.end=2026-07-15T10%3A00",
        "f.name=Anywhere&f.room=&f.when=2026-07-15T09%3A00&f.when.end=2026-07-15T10%3A00",
    ] {
        let made = save(&site, &mut olga, form).await;
        assert!(made.status.is_success(), "{form}: {}", made.body);
    }

    // The grid shows it on one line; a cell takes it typed so.
    let grid = page.get(&site, &format!("{TABLE}/v/all")).await;
    assert!(
        grid.body.contains(">2026-07-15 09:00 – 09:15</td>"),
        "{}",
        grid.body
    );
    let patched = olga
        .json(
            &site,
            Method::PATCH,
            &format!("{TABLE}/records?view=all"),
            &json!({"rows": [{"id": 1, "rev": 1, "set": {"when": "2026-07-16 22:00 – 01:00"}}]})
                .to_string(),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);
    assert!(
        patched
            .body
            .contains(">2026-07-16 22:00 – 2026-07-17 01:00</td>"),
        "{}",
        patched.body
    );
    let form = page.get(&site, &format!("{TABLE}/v/all/r/1")).await;
    assert!(
        form.body
            .contains("name=\"f.when\" value=\"2026-07-16T22:00\"")
            && form
                .body
                .contains("name=\"f.when.end\" value=\"2026-07-17T01:00\""),
        "{}",
        form.body
    );

    // The REST API: two instants.
    let mut writer = writer(&site, &mut olga).await;
    let one = writer
        .json(&site, Method::GET, &format!("{RECORDS}/1"), "")
        .await;
    let one: Value = serde_json::from_str(&one.body).unwrap();
    assert_eq!(
        one["fields"]["when"],
        json!({"start": "2026-07-16T22:00:00Z", "end": "2026-07-17T01:00:00Z"})
    );
    let clash = writer
        .json(
            &site,
            Method::POST,
            RECORDS,
            &json!({ "fields": { "name": "Late", "room": "Blue", "when": { "start": "2026-07-17T00:00:00+02:00", "end": "2026-07-17T02:00:00+02:00" } } })
                .to_string(),
        )
        .await;
    assert_eq!(
        clash.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        clash.body
    );
    for bad in [
        json!({ "start": "2026-07-20T10:00:00Z" }),
        json!({ "start": "2026-07-20T10:00:00Z", "end": "2026-07-20T09:00:00Z" }),
        json!("2026-07-20T10:00:00Z/2026-07-20T11:00:00Z"),
    ] {
        let refused = writer
            .json(
                &site,
                Method::POST,
                RECORDS,
                &json!({ "fields": { "name": "Bad", "when": bad } }).to_string(),
            )
            .await;
        assert_eq!(
            refused.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{bad}: {}",
            refused.body
        );
    }
    // Ordered by start.
    let sorted = writer
        .json(&site, Method::GET, &format!("{RECORDS}?sort=when,name"), "")
        .await;
    let sorted: Value = serde_json::from_str(&sorted.body).unwrap();
    let order: Vec<&str> = sorted["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["fields"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(order, ["Anywhere", "Review", "Planning", "Standup"]);

    // The room keeps its name, type and place while appointments are counted by it.
    for (method, form) in [
        ("patch", "name=Room&internal_name=place&type=text"),
        ("patch", "name=Room&internal_name=room&type=number"),
        ("delete", ""),
    ] {
        let answer = if method == "patch" {
            olga.patch(&site, &format!("{TABLE}/fields/room"), form)
                .await
        } else {
            olga.delete(&site, &format!("{TABLE}/fields/room")).await
        };
        assert!(
            answer
                .body
                .contains("the appointments of When are counted by it"),
            "{method} {form}: {} {}",
            answer.status,
            answer.body
        );
    }

    // The column holds itself to two ends, the start in and the end out.
    for sql in [
        "UPDATE ws_4.{t} SET {c} = tstzrange(now(), now() + interval '1 hour', '[]') WHERE id = 1",
        "UPDATE ws_4.{t} SET {c} = tstzrange(now(), NULL) WHERE id = 1",
        "UPDATE ws_4.{t} SET {c} = 'empty' WHERE id = 1",
    ] {
        assert!(as_owner(&site, "when", sql).await.is_err(), "{sql}");
    }

    // History and export.
    let history = page.get(&site, &format!("{TABLE}/r/1/history")).await;
    assert!(
        history.body.contains("2026-07-15 09:00 – 09:15")
            && history.body.contains("2026-07-16 22:00 – 2026-07-17 01:00"),
        "{}",
        history.body
    );
    let csv = page
        .get(&site, &format!("{TABLE}/v/all/export?format=csv"))
        .await;
    assert!(
        csv.body
            .contains("2026-07-16T22:00:00Z/2026-07-17T01:00:00Z"),
        "{}",
        csv.body
    );

    // A backup brings the appointments and the rule back.
    let copy = restored(&site).await;
    let grid = page
        .get(&site, &format!("/w/{copy}/a/lab/t/tasks/v/all"))
        .await;
    assert!(
        grid.body.contains(">2026-07-15 09:15 – 10:00</td>"),
        "{}",
        grid.body
    );
    assert_eq!(
        site.t
            .count(&format!("SELECT count(*) FROM pg_constraint WHERE conname ~ '^f_[0-9]+_ex$' AND contype = 'x' AND connamespace = 'ws_{copy}'::regnamespace"))
            .await,
        1
    );
}

/// A small picture, as the pad of the form sends it: a PNG.
fn png() -> Vec<u8> {
    let picture = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        40,
        12,
        image::Rgba([17, 17, 17, 255]),
    ));
    let mut out = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// Uploads bytes as the page's scripts do; the number of the document.
async fn uploaded(site: &Site, who: &Browser, name: &str, body: Vec<u8>) -> i64 {
    let made = who
        .clone()
        .with("content-type", "application/octet-stream")
        .send_body(
            site,
            Method::POST,
            &format!("/w/4/files?name={name}"),
            Some(body),
            false,
        )
        .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let at = made.body.find("data-doc=\"").unwrap() + 10;
    made.body[at..at + made.body[at..].find('"').unwrap()]
        .parse()
        .unwrap()
}

#[tokio::test]
async fn a_signature_is_a_picture_drawn_in_the_form_and_kept_like_a_file() {
    let site = site().await;
    let mut olga = lab(&site, &["name=Signed&type=signature"]).await;
    // The form has the pad, and the page its script.
    let mut page = Browser::of(&site, "olga").await;
    let empty = page.get(&site, &format!("{TABLE}/v/all")).await;
    assert!(empty.body.contains("js/signature."), "{}", empty.body);

    let drawn = uploaded(&site, &olga, "signature.png", png()).await;
    let text = uploaded(&site, &olga, "note.txt", b"not a picture".to_vec()).await;
    // Only a PNG is a signature.
    let refused = save(&site, &mut olga, &format!("f.name=Bad&f.signed={text}")).await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );
    // Nor, for an editor, one somebody else drew (an administrator may).
    site.t
        .owner_sql("INSERT INTO meta.membership SELECT 4, id, 'editor' FROM meta.usr WHERE email = 'alice@example.org' ON CONFLICT DO NOTHING")
        .await;
    let mut alice = Browser::of(&site, "alice").await;
    let mut alice = alice.htmx(&site, None).await;
    let refused = save(&site, &mut alice, &format!("f.name=Other&f.signed={drawn}")).await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );

    let made = save(
        &site,
        &mut olga,
        &format!("f.name=Delivery&f.signed={drawn}"),
    )
    .await;
    assert!(made.status.is_success(), "{}", made.body);
    // Shown as the picture, in the grid and in the form, beside the pad.
    let grid = page.get(&site, &format!("{TABLE}/v/all")).await;
    let picture = format!(
        "<img class=\"nx-signature-img\" src=\"/w/4/files/{drawn}/signature.png\" alt=\"Signed\""
    );
    assert!(grid.body.contains(&picture), "{}", grid.body);
    let form = page.get(&site, &format!("{TABLE}/v/all/r/1")).await;
    assert!(
        form.body.contains(&picture)
            && form.body.contains("class=\"nx-signature-pad\"")
            && form
                .body
                .contains(&format!("name=\"f.signed\" value=\"{drawn}\"")),
        "{}",
        form.body
    );
    let served = page
        .get(&site, &format!("/w/4/files/{drawn}/signature.png"))
        .await;
    assert_eq!(served.status, StatusCode::OK);

    // The REST API: the number of the document.
    let mut writer = writer(&site, &mut olga).await;
    let one = writer
        .json(&site, Method::GET, &format!("{RECORDS}/1"), "")
        .await;
    let one: Value = serde_json::from_str(&one.body).unwrap();
    assert_eq!(one["fields"]["signed"], json!(drawn));

    // The nightly cleanup keeps what a signature holds.
    site.t
        .owner_sql("UPDATE meta.document SET created_at = now() - interval '3 days'")
        .await;
    no50kyear_ddl::documents::mark_unheld(&site.t.db, 24)
        .await
        .unwrap();
    assert_eq!(
        site.t
            .count(&format!(
                "SELECT count(*) FROM meta.document WHERE id = {drawn} AND state <> 'deleted'"
            ))
            .await,
        1
    );
    assert_eq!(
        site.t
            .count(&format!(
                "SELECT count(*) FROM meta.document WHERE id = {text} AND state = 'deleted'"
            ))
            .await,
        1,
        "what nothing holds goes"
    );

    // A backup brings the picture back.
    let copy = restored(&site).await;
    let grid = page
        .get(&site, &format!("/w/{copy}/a/lab/t/tasks/v/all"))
        .await;
    let at = grid
        .body
        .find("class=\"nx-signature-img\" src=\"")
        .expect(&grid.body)
        + 30;
    let address = &grid.body[at..at + grid.body[at..].find('"').unwrap()];
    assert!(
        address.starts_with(&format!("/w/{copy}/files/")),
        "{address}"
    );
    let served = page.get(&site, address).await;
    assert_eq!(served.status, StatusCode::OK, "{address}");
}

#[tokio::test]
async fn a_choice_from_a_table_offers_what_a_view_shows_and_matches_the_record() {
    let site = site().await;
    let mut olga = lab(
        &site,
        &[
            "name=Building&type=text",
            "name=Room&type=dynamic_choice",
            "name=Spare+rooms&type=dynamic_multi_choice",
        ],
    )
    .await;
    // The rooms, in their own table, and a view of those that can be booked.
    olga.post(&site, "/w/4/a/lab/tables", "name=Rooms").await;
    for field in [
        "name=Name&type=text",
        "name=Building&type=text",
        "name=Bookable&type=bool",
    ] {
        let made = olga.post(&site, "/w/4/a/lab/t/rooms/fields", field).await;
        assert_eq!(
            made.status,
            StatusCode::NO_CONTENT,
            "{field}: {}",
            made.body
        );
    }
    for (name, building, bookable) in [
        ("Blue", "North", "true"),
        ("Red", "North", "false"),
        ("Green", "South", "true"),
        ("Yellow", "North", "true"),
    ] {
        let made = olga
            .post(
                &site,
                "/w/4/a/lab/t/rooms/records?view=all",
                &format!("_form=1&back=&f.name={name}&f.building={building}&f.bookable={bookable}"),
            )
            .await;
        assert!(made.status.is_success(), "{}", made.body);
    }
    let bookable = json!({"op": "eq", "left": {"op": "field", "name": "bookable"}, "right": {"op": "lit", "type": "bool", "value": true}});
    let view = olga
        .post(
            &site,
            "/w/4/a/lab/t/rooms/views",
            &format!("from=all&name=Bookable&sort=&group=&filter={}", {
                use base64::Engine;
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bookable.to_string())
            }),
        )
        .await;
    assert!(view.status.is_success(), "{}", view.body);

    // The settings page offers the tables with their views, and the pairs
    // of fields that can be matched once the table is chosen.
    let mut page = Browser::of(&site, "olga").await;
    let settings = page.get(&site, &format!("{TABLE}/fields/room")).await;
    assert!(
        settings
            .body
            .contains("<option value=\"rooms/bookable\">Rooms – Bookable</option>"),
        "{}",
        settings.body
    );
    // Fields that hold different things are not matched.
    let refused = olga
        .patch(
            &site,
            &format!("{TABLE}/fields/room"),
            "name=Room&internal_name=room&type=dynamic_choice&source=rooms%2Fbookable&matching=bookable%3Dbuilding",
        )
        .await;
    assert!(
        refused.body.contains("These two fields cannot be matched"),
        "{}",
        refused.body
    );
    let refused = olga
        .patch(
            &site,
            &format!("{TABLE}/fields/room"),
            "name=Room&internal_name=room&type=dynamic_choice&source=rooms%2Fnone",
        )
        .await;
    assert!(
        refused.body.contains("There is no such table or view."),
        "{}",
        refused.body
    );
    for (field, more) in [
        (
            "room",
            "name=Room&type=dynamic_choice&source=rooms%2Fbookable&matching=building%3Dbuilding",
        ),
        (
            "spare_rooms",
            "name=Spare+rooms&type=dynamic_multi_choice&source=rooms",
        ),
    ] {
        let set = olga
            .patch(
                &site,
                &format!("{TABLE}/fields/{field}"),
                &format!("internal_name={field}&{more}"),
            )
            .await;
        assert_eq!(set.status, StatusCode::NO_CONTENT, "{field}: {}", set.body);
    }
    let settings = page.get(&site, &format!("{TABLE}/fields/room")).await;
    assert!(
        settings
            .body
            .contains("<option value=\"building=building\" selected>"),
        "{}",
        settings.body
    );

    // In the north, the bookable rooms of the north are on offer.
    let made = save(&site, &mut olga, "f.name=Meeting&f.building=North").await;
    assert!(made.status.is_success(), "{}", made.body);
    let form = page.get(&site, &format!("{TABLE}/v/all/r/1")).await;
    let room = form.body.split("name=\"f.room\"").nth(1).unwrap();
    let room = &room[..room.find("</select>").unwrap()];
    assert!(
        room.contains(">Blue</option>") && room.contains(">Yellow</option>"),
        "{room}"
    );
    assert!(!room.contains("Red") && !room.contains("Green"), "{room}");
    // What is not on offer is refused, whichever way it comes.
    let id = |name: &str| {
        let at = form.body.find(&format!(">{name}</option>")).unwrap();
        let start = form.body[..at].rfind("value=\"#").unwrap() + 8;
        form.body[start..at].split('"').next().unwrap().to_string()
    };
    let (blue, yellow) = (id("Blue"), id("Yellow"));
    for (form, why) in [
        ("f.room=%233", "Green is in the south"),
        ("f.room=%232", "Red cannot be booked"),
    ] {
        let refused = olga
            .patch(
                &site,
                &format!("{TABLE}/r/1"),
                &format!("_form=1&rev=1&f.name=Meeting&f.building=North&{form}"),
            )
            .await;
        assert!(
            refused
                .body
                .contains("This record is not among those the field offers."),
            "{why}: {}",
            refused.body
        );
    }
    let chosen = olga
        .patch(
            &site,
            &format!("{TABLE}/r/1"),
            &format!("_form=1&rev=1&f.name=Meeting&f.building=North&f.room=%23{blue}&f.spare_rooms=&f.spare_rooms=%23{yellow}&f.spare_rooms=%232"),
        )
        .await;
    assert_eq!(chosen.status, StatusCode::NO_CONTENT, "{}", chosen.body);
    // The grid names them, and leads to them.
    let grid = page.get(&site, &format!("{TABLE}/v/all")).await;
    assert!(
        grid.body
            .contains(&format!("href=\"/w/4/a/lab/t/rooms/r/{blue}\">Blue</a>")),
        "{}",
        grid.body
    );
    assert!(grid.body.contains(">Red</a>") && grid.body.contains(">Yellow</a>"));
    // A cell takes a label; one in another building is not on offer.
    let patched = olga
        .json(
            &site,
            Method::PATCH,
            &format!("{TABLE}/records?view=all"),
            &json!({"rows": [{"id": 1, "rev": 2, "set": {"room": "Yellow"}}]}).to_string(),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);
    assert!(
        patched.body.contains(">Yellow</a></td>"),
        "{}",
        patched.body
    );
    let refused = olga
        .json(
            &site,
            Method::PATCH,
            &format!("{TABLE}/records?view=all"),
            &json!({"rows": [{"id": 1, "rev": 3, "set": {"room": "Green"}}]}).to_string(),
        )
        .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );
    // What it holds stays, even when the record moves to the south.
    let moved = olga
        .json(
            &site,
            Method::PATCH,
            &format!("{TABLE}/records?view=all"),
            &json!({"rows": [{"id": 1, "rev": 3, "set": {"building": "South"}}]}).to_string(),
        )
        .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);

    // The REST API: the numbers of the records, checked as the form checks them.
    let mut writer = writer(&site, &mut olga).await;
    let one = writer
        .json(&site, Method::GET, &format!("{RECORDS}/1"), "")
        .await;
    let one: Value = serde_json::from_str(&one.body).unwrap();
    assert_eq!(one["fields"]["room"], json!(yellow.parse::<i64>().unwrap()));
    assert_eq!(
        one["fields"]["spare_rooms"],
        json!([2, yellow.parse::<i64>().unwrap()])
    );
    let made = writer
        .json(
            &site,
            Method::POST,
            RECORDS,
            &json!({ "fields": { "name": "South meeting", "building": "South", "room": 3 } })
                .to_string(),
        )
        .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let refused = writer
        .json(
            &site,
            Method::POST,
            RECORDS,
            &json!({ "fields": { "name": "Wrong", "building": "South", "room": 1 } }).to_string(),
        )
        .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );

    // A reader who may not read the rooms is offered none and sees numbers.
    site.t
        .owner_sql("INSERT INTO meta.membership SELECT 4, id, 'editor' FROM meta.usr WHERE email = 'alice@example.org' ON CONFLICT DO NOTHING")
        .await;
    let rules = olga
        .put(&site, "/w/4/a/lab/t/rooms/rules", "roles.read.admin=1")
        .await;
    assert!(rules.status.is_success(), "{}", rules.body);
    let mut alice = Browser::of(&site, "alice").await;
    let theirs = alice.get(&site, &format!("{TABLE}/v/all")).await;
    assert!(!theirs.body.contains(">Yellow<"), "{}", theirs.body);
    assert!(
        theirs.body.contains(&format!("#{yellow}")),
        "{}",
        theirs.body
    );
    let mut as_alice = alice.htmx(&site, None).await;
    let refused = save(
        &site,
        &mut as_alice,
        &format!("f.name=Hers&f.building=North&f.room=%23{blue}"),
    )
    .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );
    olga.put(
        &site,
        "/w/4/a/lab/t/rooms/rules",
        "roles.read.editor=1&roles.read.viewer=1",
    )
    .await;

    // History and export by label.
    let history = page.get(&site, &format!("{TABLE}/r/1/history")).await;
    assert!(
        history.body.contains("Blue") && history.body.contains("Yellow"),
        "{}",
        history.body
    );
    let csv = page
        .get(&site, &format!("{TABLE}/v/all/export?format=csv"))
        .await;
    assert!(
        csv.body.contains("Meeting,South,Yellow,Red; Yellow"),
        "{}",
        csv.body
    );

    // A backup keeps the source and the numbers.
    let copy = restored(&site).await;
    let grid = page
        .get(&site, &format!("/w/{copy}/a/lab/t/tasks/v/all"))
        .await;
    assert!(
        grid.body.contains(&format!(
            "href=\"/w/{copy}/a/lab/t/rooms/r/{yellow}\">Yellow</a>"
        )),
        "{}",
        grid.body
    );
}
