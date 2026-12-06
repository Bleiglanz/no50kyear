// SPDX-License-Identifier: MIT OR Apache-2.0

//! Release 1.2 (PROGRESS Q166 (5)): the REST API for files, views and
//! printing, through the router, against PostgreSQL. A key uploads a file
//! and puts it into a record; a key reads it by number only if it may (a
//! record it reads holds it); the records a saved view shows come in its
//! order; a record comes out through a print layout as a PDF.
//!
//! The workspace (id 4, app `lab`, table `items`) is made by Olga.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::Value;

const ITEMS: &str = "/w/4/a/lab/t/items";
const API: &str = "/api/v1/workspace/4";
const TABLE: &str = "/api/v1/workspace/4/modules/lab/tables/items";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Items").await;
    for (name, ty) in [("Name", "text"), ("Stock", "number"), ("Papers", "files")] {
        let made = olga
            .post(
                site,
                &format!("{ITEMS}/fields"),
                &format!("name={name}&type={ty}"),
            )
            .await;
        assert!(made.status.is_success(), "{name}: {}", made.body);
    }
    for (name, stock) in [("Bolt", 12), ("Nut", 3), ("Screw", 7)] {
        olga.post(
            site,
            &format!("{ITEMS}/records?view=all"),
            &format!("_form=1&back=&f.name={name}&f.stock={stock}"),
        )
        .await;
    }
    olga
}

async fn key(site: &Site, olga: &mut Browser, name: &str, role: &str) -> Browser {
    let made = olga
        .post(
            site,
            "/w/4/settings/api-keys",
            &format!("name={name}&base_role={role}"),
        )
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let at = made.body.find("id=\"nx-api-key\"").expect("the key");
    let rest = &made.body[at..];
    let from = rest.find("<code>").unwrap() + 6;
    let secret = &rest[from..from + rest[from..].find('<').unwrap()];
    Browser::default().with("authorization", &format!("Bearer {secret}"))
}

async fn get(site: &Site, with: &Browser, path: &str) -> (StatusCode, String) {
    let mut sender = with.clone();
    let answer = sender.send_raw(site, Method::GET, path, None, false).await;
    (answer.status, answer.body)
}

#[tokio::test]
async fn files_views_and_prints_are_reached_through_the_api() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let editor = key(&site, &mut olga, "Writer", "editor").await;
    let viewer = key(&site, &mut olga, "Reader", "viewer").await;

    // A view saved in the pages: the records it shows, in its order.
    let made = olga
        .post(
            &site,
            &format!("{ITEMS}/views"),
            "from=all&name=By+stock&sort=-stock&group=&filter=",
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let (status, body) = get(&site, &viewer, &format!("{TABLE}/views")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("\"name\":\"by_stock\""), "{body}");
    let (status, body) = get(&site, &viewer, &format!("{TABLE}/views/by_stock/records")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let listed: Value = serde_json::from_str(&body).unwrap();
    let names: Vec<&str> = listed["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["fields"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Bolt", "Screw", "Nut"]);
    let (status, _) = get(&site, &viewer, &format!("{TABLE}/views/nothing/records")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // An upload as the editor's key; nobody else reads it yet.
    let mut sender = editor
        .clone()
        .with("content-type", "application/octet-stream");
    let uploaded = sender
        .send_raw(
            &site,
            Method::POST,
            &format!("{API}/files?name=plan.txt"),
            Some("the plan"),
            false,
        )
        .await;
    assert_eq!(uploaded.status, StatusCode::CREATED, "{}", uploaded.body);
    let file: Value = serde_json::from_str(&uploaded.body).unwrap();
    let id = file["id"].as_i64().unwrap();
    assert_eq!(file["name"], "plan.txt");
    let (status, body) = get(&site, &editor, &format!("{API}/files/{id}")).await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "the plan"));
    let (status, _) = get(&site, &viewer, &format!("{API}/files/{id}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Put into a record by the key that uploaded it: now whoever reads the record reads the file.
    let mut writer = editor.clone();
    let changed = writer
        .json(
            &site,
            Method::PATCH,
            &format!("{TABLE}/records/1"),
            &format!("{{\"fields\": {{\"papers\": [{id}]}}, \"_expected\": {{\"rev\": 1}}}}"),
        )
        .await;
    assert_eq!(changed.status, StatusCode::OK, "{}", changed.body);
    let (status, body) = get(&site, &viewer, &format!("{API}/files/{id}")).await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "the plan"));
    // A key that may not upload: a viewer may, but cannot put another's file into a record.
    let refused = viewer
        .clone()
        .json(
            &site,
            Method::PATCH,
            &format!("{TABLE}/records/2"),
            &format!("{{\"fields\": {{\"papers\": [{id}]}}, \"_expected\": {{\"rev\": 1}}}}"),
        )
        .await;
    assert!(refused.status.is_client_error(), "{}", refused.body);

    // A record through a print layout, as a PDF.
    let made = olga
        .post(&site, &format!("{ITEMS}/prints"), "name=Sheet")
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let mut reader = viewer.clone();
    let printed = reader
        .send_raw(
            &site,
            Method::GET,
            &format!("{TABLE}/records/1/print/sheet"),
            None,
            false,
        )
        .await;
    assert_eq!(printed.status, StatusCode::OK, "{}", printed.body);
    assert_eq!(printed.header("content-type"), "application/pdf");
    assert!(printed.body.starts_with("%PDF"));
    let (status, _) = get(&site, &viewer, &format!("{TABLE}/records/1/print/nothing")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // A report (release 1.3): every record of a view through the layout, one PDF.
    let report = reader
        .send_raw(
            &site,
            Method::GET,
            &format!("{TABLE}/views/by_stock/print/sheet"),
            None,
            false,
        )
        .await;
    assert_eq!(report.status, StatusCode::OK, "{}", report.body);
    assert_eq!(report.header("content-type"), "application/pdf");
    assert!(report.body.starts_with("%PDF"));
    assert!(
        report.body.matches("/Type /Page\n").count() + report.body.matches("/Type/Page/").count()
            >= 3
            || report.body.len() > printed.body.len(),
        "three records, more than one"
    );
    for wrong in ["by_stock/print/nothing", "nothing/print/sheet"] {
        let (status, _) = get(&site, &viewer, &format!("{TABLE}/views/{wrong}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{wrong}");
    }

    // The API description names them.
    let (_, described) = get(&site, &viewer, &format!("{API}/openapi.json")).await;
    for path in [
        "/api/v1/workspace/4/files",
        "/api/v1/workspace/4/files/{file}",
        "/api/v1/workspace/4/modules/lab/tables/items/views/{view}/records",
        "/api/v1/workspace/4/modules/lab/tables/items/records/{record}/print/{layout}",
        "/api/v1/workspace/4/modules/lab/tables/items/views/{view}/print/{layout}",
        "/api/v1/workspace/4/modules/lab/scripts/{script}/run",
        "/api/v1/workspace/4/modules/lab/pages/{page}",
    ] {
        assert!(described.contains(&format!("\"{path}\"")), "{path}");
    }
}
