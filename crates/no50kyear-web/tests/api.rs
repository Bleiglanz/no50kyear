// SPDX-License-Identifier: MIT OR Apache-2.0

//! The REST API through the router, against PostgreSQL: a key made on its
//! page reads and writes records with the rights of its role, and nothing
//! without a key gets an answer.
//!
//! The workspace (id 4) is created through the pages by Olga.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{Value, json};

const API: &str = "/api/v1/workspace/4";
const RECORDS: &str = "/api/v1/workspace/4/modules/lab/tables/items/records";
const KEYS: &str = "/w/4/settings/api-keys";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Items").await;
    for (name, ty) in [
        ("Name", "text"),
        ("Code", "text"),
        ("Stock", "number"),
        ("Secret", "text"),
    ] {
        olga.post(
            site,
            "/w/4/a/lab/t/items/fields",
            &format!("name={name}&type={ty}"),
        )
        .await;
    }
    for (field, settings) in [
        (
            "code",
            "name=Code&internal_name=code&type=text&unique=1&searchable=1",
        ),
        (
            "secret",
            "name=Secret&internal_name=secret&type=text&read_limit=1&read.editor=1",
        ),
    ] {
        let changed = olga
            .patch(
                site,
                &format!("/w/4/a/lab/t/items/fields/{field}"),
                settings,
            )
            .await;
        assert_eq!(
            changed.status,
            StatusCode::NO_CONTENT,
            "{field}: {}",
            changed.body
        );
    }
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    olga
}

/// Makes a key on its page and gives a browser that sends it.
async fn key(site: &Site, olga: &mut Browser, name: &str, role: &str) -> Browser {
    let made = olga
        .post(site, KEYS, &format!("name={name}&base_role={role}"))
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let at = made
        .body
        .find("id=\"nx-api-key\"")
        .expect("the key is shown");
    let rest = &made.body[at..];
    let from = rest.find("<code>").unwrap() + 6;
    let secret = &rest[from..from + rest[from..].find('<').unwrap()];
    Browser::default().with("authorization", &format!("Bearer {secret}"))
}

async fn call(
    site: &Site,
    with: &Browser,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut sender = with.clone();
    let answer = match body {
        Some(body) => sender.json(site, method, path, &body.to_string()).await,
        None => sender.send_raw(site, method, path, None, false).await,
    };
    let read = if answer.body.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&answer.body).unwrap_or_else(|_| panic!("not JSON: {}", answer.body))
    };
    (answer.status, read)
}

fn names(list: &Value) -> Vec<String> {
    list["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["fields"]["name"].as_str().unwrap_or("").to_string())
        .collect()
}

#[tokio::test]
async fn a_key_reads_and_writes_records_with_the_rights_of_its_role() {
    let site = site().await;
    let mut olga = lab(&site).await;

    // The page of the keys: none yet; a key is shown once and listed without itself.
    let page = Browser::of(&site, "olga").await.get(&site, KEYS).await;
    assert!(page.body.contains("This workspace has no keys."));
    assert!(page.body.contains("href=\"/w/4/settings/api-keys\""));
    let writer = key(&site, &mut olga, "Stock+sync", "editor").await;
    let reader = key(&site, &mut olga, "Dashboard", "viewer").await;
    let page = Browser::of(&site, "olga").await.get(&site, KEYS).await;
    assert_eq!(page.body.matches("data-key=").count(), 2);
    assert!(page.body.contains("Stock sync") && page.body.contains("never used"));
    assert!(!page.body.contains("nx-api-key"));
    let refused = olga.post(&site, KEYS, "name=&base_role=owner").await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);

    // Without a key, with a wrong one, or with a browser session: no answer but "who are you".
    let nobody = Browser::default();
    let (status, body) = call(&site, &nobody, Method::GET, API, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "api.key_needed");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Authorization: Bearer")
    );
    assert!(!body["error"]["request_id"].as_str().unwrap().is_empty());
    let wrong = Browser::default().with("authorization", "Bearer not-a-key");
    assert_eq!(
        call(&site, &wrong, Method::GET, API, None).await.0,
        StatusCode::UNAUTHORIZED
    );
    let session = Browser::of(&site, "olga").await;
    assert_eq!(
        call(&site, &session, Method::GET, RECORDS, None).await.0,
        StatusCode::UNAUTHORIZED
    );
    // A key is no session for the pages either.
    assert_eq!(
        writer.clone().get(&site, "/w/4").await.status,
        StatusCode::SEE_OTHER
    );

    // What there is: the workspace of the key and no other, its apps, tables and fields.
    let (status, body) = call(&site, &writer, Method::GET, API, None).await;
    assert_eq!(
        (status, &body["id"], &body["name"]),
        (StatusCode::OK, &json!(4), &json!("Lab"))
    );
    assert_eq!(body["roles"], json!(["editor"]));
    for other in [
        "/api/v1/workspace/1",
        "/api/v1/workspace/5",
        "/api/v1/workspace/x",
    ] {
        assert_eq!(
            call(&site, &writer, Method::GET, other, None).await.0,
            StatusCode::NOT_FOUND,
            "{other}"
        );
    }
    let (_, body) = call(&site, &writer, Method::GET, &format!("{API}/modules"), None).await;
    assert_eq!(
        body,
        json!({ "modules": [{ "name": "lab", "label": "Lab" }] })
    );
    let (_, body) = call(
        &site,
        &writer,
        Method::GET,
        &format!("{API}/modules/lab/tables"),
        None,
    )
    .await;
    assert_eq!(
        body,
        json!({ "tables": [{ "name": "items", "label": "Items" }] })
    );
    let (_, body) = call(
        &site,
        &writer,
        Method::GET,
        &format!("{API}/modules/lab/tables/items"),
        None,
    )
    .await;
    let fields: Vec<&str> = body["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(fields, ["name", "code", "stock", "secret"]);
    assert_eq!(body["fields"][1]["unique"], true);
    // The viewer's key does not read the secret: it is not in its schema.
    let (_, body) = call(
        &site,
        &reader,
        Method::GET,
        &format!("{API}/modules/lab/tables/items"),
        None,
    )
    .await;
    let fields: Vec<&str> = body["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(fields, ["name", "code", "stock"]);
    assert_eq!(body["fields"][0]["writable"], true);
    for missing in [
        format!("{API}/modules/nothing/tables"),
        format!("{API}/modules/lab/tables/nothing"),
    ] {
        assert_eq!(
            call(&site, &writer, Method::GET, &missing, None).await.0,
            StatusCode::NOT_FOUND
        );
    }

    // Create: one, and several at once — all or none.
    let (status, bolt) = call(
        &site,
        &writer,
        Method::POST,
        RECORDS,
        Some(json!({ "fields": { "name": "Bolt", "code": "B-1", "stock": "12.50", "secret": "s1" } })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{bolt}");
    assert_eq!(
        (&bolt["id"], &bolt["rev"], &bolt["fields"]["stock"]),
        (&json!(1), &json!(1), &json!("12.50"))
    );
    let (status, made) = call(
        &site,
        &writer,
        Method::POST,
        RECORDS,
        Some(json!({ "records": [
            { "fields": { "name": "Nut", "code": "N-1", "stock": "7" } },
            { "fields": { "name": "Washer", "code": "W-1" } },
        ] })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(made["records"].as_array().unwrap().len(), 2);
    let (status, body) = call(
        &site,
        &writer,
        Method::POST,
        RECORDS,
        Some(json!({ "records": [
            { "fields": { "name": "Spring", "code": "S-1" } },
            { "fields": { "name": "Twice", "code": "B-1" } },
        ] })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["fields"][0]["field"], "code");
    // What is no value of its type is named by field.
    let (status, body) = call(
        &site,
        &writer,
        Method::POST,
        RECORDS,
        Some(json!({ "fields": { "name": "X", "stock": 12.5 } })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"]["fields"][0]["field"], "stock");
    assert!(body["error"]["fields"][0]["message"].as_str().is_some());
    // The viewer's key writes nothing.
    let (status, body) = call(
        &site,
        &reader,
        Method::POST,
        RECORDS,
        Some(json!({ "fields": { "name": "No" } })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // List: order, filter, search, fields, pages.
    let (status, list) = call(&site, &reader, Method::GET, RECORDS, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(names(&list), ["Bolt", "Nut", "Washer"]);
    assert_eq!(list["next"], Value::Null);
    assert!(list["records"][0]["fields"].get("secret").is_none());
    let (_, list) = call(&site, &writer, Method::GET, RECORDS, None).await;
    assert_eq!(list["records"][0]["fields"]["secret"], "s1");
    let (_, list) = call(
        &site,
        &reader,
        Method::GET,
        &format!("{RECORDS}?sort=-name&limit=2&fields=name"),
        None,
    )
    .await;
    assert_eq!(names(&list), ["Washer", "Nut"]);
    assert_eq!(list["records"][0]["fields"], json!({ "name": "Washer" }));
    let next = list["next"].as_str().expect("a second page").to_string();
    let (_, list) = call(
        &site,
        &reader,
        Method::GET,
        &format!("{RECORDS}?sort=-name&limit=2&after={next}"),
        None,
    )
    .await;
    assert_eq!(names(&list), ["Bolt"]);
    let filter = "%7B%22op%22%3A%22gt%22%2C%22left%22%3A%7B%22op%22%3A%22field%22%2C%22name%22%3A%22stock%22%7D%2C%22right%22%3A%7B%22op%22%3A%22lit%22%2C%22type%22%3A%22number%22%2C%22value%22%3A%228%22%7D%7D";
    let (_, list) = call(
        &site,
        &reader,
        Method::GET,
        &format!("{RECORDS}?filter={filter}"),
        None,
    )
    .await;
    assert_eq!(names(&list), ["Bolt"]);
    // Equal values (plan 5.5), alone and with a filter.
    let (status, list) = call(
        &site,
        &reader,
        Method::GET,
        &format!("{RECORDS}?where=%7B%22name%22%3A%22Washer%22%7D"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(names(&list), ["Washer"]);
    let (_, list) = call(
        &site,
        &reader,
        Method::GET,
        &format!("{RECORDS}?where=%7B%22name%22%3A%22Washer%22%7D&filter={filter}"),
        None,
    )
    .await;
    assert!(names(&list).is_empty(), "both must hold");
    assert_eq!(
        call(
            &site,
            &reader,
            Method::GET,
            &format!("{RECORDS}?where=%7B%22secret%22%3Anull%7D"),
            None
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY,
        "not by a field the key may not read"
    );
    let (_, list) = call(
        &site,
        &reader,
        Method::GET,
        &format!("{RECORDS}?q=wash"),
        None,
    )
    .await;
    assert_eq!(names(&list), ["Washer"]);
    // The viewer's key cannot ask about the secret, by filter or by search.
    let by_secret = "%7B%22op%22%3A%22is_empty%22%2C%22arg%22%3A%7B%22op%22%3A%22field%22%2C%22name%22%3A%22secret%22%7D%7D";
    assert_eq!(
        call(
            &site,
            &reader,
            Method::GET,
            &format!("{RECORDS}?filter={by_secret}"),
            None
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let (_, list) = call(
        &site,
        &reader,
        Method::GET,
        &format!("{RECORDS}?q=s1"),
        None,
    )
    .await;
    assert!(names(&list).is_empty());
    // Offset paging (release 1.3): in the same order, the same rules.
    let (status, list) = call(
        &site,
        &reader,
        Method::GET,
        &format!("{RECORDS}?sort=-name&limit=1&offset=1"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(names(&list), ["Nut"]);
    let (_, list) = call(
        &site,
        &reader,
        Method::GET,
        &format!("{RECORDS}?sort=-name&limit=5&offset=2"),
        None,
    )
    .await;
    assert_eq!(names(&list), ["Bolt"]);
    assert!(list["next"].is_null());
    let (_, list) = call(
        &site,
        &reader,
        Method::GET,
        &format!("{RECORDS}?sort=-name&offset=3"),
        None,
    )
    .await;
    assert!(names(&list).is_empty());
    for wrong in ["offset=-1", "offset=10001", "offset=1&after=abc"] {
        let (status, body) = call(
            &site,
            &reader,
            Method::GET,
            &format!("{RECORDS}?{wrong}"),
            None,
        )
        .await;
        assert_eq!(
            (status, &body["error"]["code"]),
            (StatusCode::BAD_REQUEST, &json!("api.offset_not_valid")),
            "{wrong}"
        );
    }

    // One record; a change needs the revision it is made against, or "override".
    let (status, one) = call(&site, &reader, Method::GET, &format!("{RECORDS}/2"), None).await;
    assert_eq!(
        (status, &one["fields"]["name"]),
        (StatusCode::OK, &json!("Nut"))
    );
    assert_eq!(
        call(&site, &reader, Method::GET, &format!("{RECORDS}/99"), None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let change = |fields: Value, more: Value| {
        let mut body = json!({ "fields": fields });
        for (k, v) in more.as_object().unwrap() {
            body[k] = v.clone();
        }
        body
    };
    let (status, body) = call(
        &site,
        &writer,
        Method::PATCH,
        &format!("{RECORDS}/2"),
        Some(change(json!({ "stock": "8" }), json!({}))),
    )
    .await;
    assert_eq!(
        (status, &body["error"]["code"]),
        (StatusCode::BAD_REQUEST, &json!("api.rev_needed"))
    );
    let (status, changed) = call(
        &site,
        &writer,
        Method::PATCH,
        &format!("{RECORDS}/2"),
        Some(change(
            json!({ "stock": "8" }),
            json!({ "_expected": { "rev": 1 } }),
        )),
    )
    .await;
    assert_eq!(
        (status, &changed["rev"], &changed["fields"]["stock"]),
        (StatusCode::OK, &json!(2), &json!("8"))
    );
    let (status, body) = call(
        &site,
        &writer,
        Method::PATCH,
        &format!("{RECORDS}/2"),
        Some(change(
            json!({ "stock": "9" }),
            json!({ "_expected": { "rev": 1 } }),
        )),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (status, changed) = call(
        &site,
        &writer,
        Method::PATCH,
        &format!("{RECORDS}/2?override=true"),
        Some(change(json!({ "stock": "9" }), json!({}))),
    )
    .await;
    assert_eq!((status, &changed["rev"]), (StatusCode::OK, &json!(3)));
    assert_eq!(
        call(
            &site,
            &reader,
            Method::PATCH,
            &format!("{RECORDS}/2?override=true"),
            Some(change(json!({ "stock": "1" }), json!({})))
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    // Several at once: one stale revision and none is changed.
    let (status, _) = call(
        &site,
        &writer,
        Method::PATCH,
        RECORDS,
        Some(json!({ "records": [
            { "id": 1, "fields": { "stock": "1" }, "_expected": { "rev": 1 } },
            { "id": 2, "fields": { "stock": "1" }, "_expected": { "rev": 1 } },
        ] })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (_, one) = call(&site, &reader, Method::GET, &format!("{RECORDS}/1"), None).await;
    assert_eq!(one["fields"]["stock"], "12.50");
    let (status, body) = call(
        &site,
        &writer,
        Method::PATCH,
        RECORDS,
        Some(json!({ "override": true, "records": [
            { "id": 1, "fields": { "stock": "1" } },
            { "id": 2, "fields": { "stock": "2" } },
        ] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Upsert by the unique code: one changed, one new; a bad row and none of it.
    let (status, body) = call(
        &site,
        &writer,
        Method::POST,
        &format!("{RECORDS}/upsert"),
        Some(json!({ "key": "code", "records": [
            { "fields": { "code": "W-1", "name": "Washer M8", "stock": "40" } },
            { "fields": { "code": "S-1", "name": "Spring" } },
        ] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (&body["changed"], &body["created"], &body["applied"]),
        (&json!(1), &json!(1), &json!(true))
    );
    let (status, body) = call(
        &site,
        &writer,
        Method::POST,
        &format!("{RECORDS}/upsert"),
        Some(json!({ "key": "code", "records": [
            { "fields": { "code": "X-1", "name": "Extra" } },
            { "fields": { "code": "S-1", "stock": "many" } },
        ] })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        (&body["applied"], &body["rejected"][0]["fields"][0]["field"]),
        (&json!(false), &json!("stock"))
    );
    let (_, list) = call(
        &site,
        &reader,
        Method::GET,
        &format!("{RECORDS}?sort=name"),
        None,
    )
    .await;
    assert_eq!(names(&list), ["Bolt", "Nut", "Spring", "Washer M8"]);

    // CSV: a dry run, then for real.
    let csv = "Name,Code,Stock\nClip,C-1,3\nBolt long,B-1,13\n";
    let send_csv = |path: String| {
        let writer = writer.clone().with("content-type", "text/csv");
        let site = &site;
        async move {
            let answer = writer
                .clone()
                .send_raw(site, Method::POST, &path, Some(csv), false)
                .await;
            (
                answer.status,
                serde_json::from_str::<Value>(&answer.body).unwrap(),
            )
        }
    };
    let (status, body) = send_csv(format!(
        "{RECORDS}/import/csv?mode=upsert&key=code&dry_run=1"
    ))
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (&body["applied"], &body["created"], &body["changed"]),
        (&json!(false), &json!(1), &json!(1))
    );
    let (_, list) = call(
        &site,
        &reader,
        Method::GET,
        &format!("{RECORDS}?q=clip"),
        None,
    )
    .await;
    assert!(names(&list).is_empty());
    let (status, body) = send_csv(format!("{RECORDS}/import/csv?mode=upsert&key=code")).await;
    assert_eq!(
        (status, &body["applied"]),
        (StatusCode::OK, &json!(true)),
        "{body}"
    );
    let (_, one) = call(&site, &reader, Method::GET, &format!("{RECORDS}/1"), None).await;
    assert_eq!(one["fields"]["name"], "Bolt long");
    // Appended again, the codes are taken: nothing is written.
    let (status, body) = send_csv(format!("{RECORDS}/import/csv")).await;
    assert_eq!(
        (status, &body["applied"]),
        (StatusCode::UNPROCESSABLE_ENTITY, &json!(false)),
        "{body}"
    );

    // Delete: with the revision, or with "override".
    let (_, one) = call(&site, &reader, Method::GET, &format!("{RECORDS}/3"), None).await;
    assert_eq!(
        call(
            &site,
            &writer,
            Method::DELETE,
            &format!("{RECORDS}/3"),
            None
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(
            &site,
            &writer,
            Method::DELETE,
            &format!("{RECORDS}/3?rev=1"),
            None
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(
            &site,
            &reader,
            Method::DELETE,
            &format!("{RECORDS}/3?override=true"),
            None
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (status, _) = call(
        &site,
        &writer,
        Method::DELETE,
        &format!("{RECORDS}/3?rev={}", one["rev"]),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        call(&site, &reader, Method::GET, &format!("{RECORDS}/3"), None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );

    // What happened, newest first; the viewer's key sees no change of the secret.
    let (status, body) = call(
        &site,
        &writer,
        Method::GET,
        &format!("{RECORDS}/changes?limit=3"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let changes = body["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 3);
    assert_eq!(
        (&changes[0]["op"], &changes[0]["id"]),
        (&json!("changed"), &json!(1))
    );
    assert_eq!(changes[0]["fields"]["name"], json!(["Bolt", "Bolt long"]));
    assert!(body["next"].as_str().is_some());
    let (_, body) = call(
        &site,
        &reader,
        Method::GET,
        &format!("{RECORDS}/changes?since=2000-01-01T00:00:00Z"),
        None,
    )
    .await;
    assert!(!body.to_string().contains("secret") && !body.to_string().contains("s1"));
    let (_, body) = call(
        &site,
        &writer,
        Method::GET,
        &format!("{RECORDS}/changes?since=2999-01-01T00:00:00Z"),
        None,
    )
    .await;
    assert_eq!(body["changes"], json!([]));

    // The description of the API is the key's own: no field it cannot read.
    let (status, doc) = call(
        &site,
        &reader,
        Method::GET,
        &format!("{API}/openapi.json"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(doc["openapi"], "3.0.3");
    assert!(doc["paths"].get(RECORDS).is_some());
    assert!(doc["paths"].get(format!("{RECORDS}/{{record}}")).is_some());
    let properties =
        &doc["components"]["schemas"]["lab_items"]["properties"]["fields"]["properties"];
    assert_eq!(properties["stock"]["type"], "string");
    assert!(properties.get("secret").is_none());
    let (_, doc) = call(
        &site,
        &writer,
        Method::GET,
        &format!("{API}/openapi.json"),
        None,
    )
    .await;
    assert!(
        doc["components"]["schemas"]["lab_items"]["properties"]["fields"]["properties"]
            .get("secret")
            .is_some()
    );

    // The keys were used; one is ended and is nobody at once.
    let page = Browser::of(&site, "olga").await.get(&site, KEYS).await;
    let id = {
        let at = page.body.find("Dashboard").unwrap();
        let before = &page.body[..at];
        let from = before.rfind("data-key=\"").unwrap() + 10;
        before[from..from + 36].to_string()
    };
    let ended = olga.delete(&site, &format!("{KEYS}/{id}")).await;
    assert_eq!(ended.status, StatusCode::NO_CONTENT, "{}", ended.body);
    assert_eq!(
        call(&site, &reader, Method::GET, RECORDS, None).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(&site, &writer, Method::GET, RECORDS, None).await.0,
        StatusCode::OK
    );
    // What the key did is in the history under its name.
    assert_eq!(
        no50kyear_catalog::testing::scalar_text(
            &site.t,
            "SELECT string_agg(DISTINCT u.display_name, ',') FROM ws_4.history h JOIN meta.usr u ON u.id = h.\"by\""
        )
        .await,
        "Stock sync"
    );
}

/// What the reference of 8.8 found and 1.0 keeps (PROGRESS Q162 b): an
/// upsert takes the ids of the JSON form as `POST …/records` does (and a
/// label still), a refused record of a request is counted from 1, and a
/// key that asks too often is told when to come back.
#[tokio::test]
async fn upsert_takes_ids_and_a_busy_key_is_told_when_to_come_back() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let made = olga
        .post(&site, "/w/4/a/lab/t/items/fields", "name=Kind&type=choice")
        .await;
    assert!(made.status.is_success(), "{}", made.body);
    let options = olga
        .patch(
            &site,
            "/w/4/a/lab/t/items/fields/kind",
            "name=Kind&internal_name=kind&type=choice&o.0.label=Part&o.1.label=Tool",
        )
        .await;
    assert_eq!(options.status, StatusCode::NO_CONTENT, "{}", options.body);
    let tool: i64 = no50kyear_catalog::testing::scalar_text(
        &site.t,
        "SELECT id::text FROM meta.choice_option WHERE label = 'Tool'",
    )
    .await
    .parse()
    .unwrap();
    let writer = key(&site, &mut olga, "Writer", "editor").await;
    let (status, body) = call(
        &site,
        &writer,
        Method::POST,
        &format!("{RECORDS}/upsert"),
        Some(json!({ "key": "code", "records": [
            { "fields": { "code": "H-1", "name": "Hammer", "kind": tool } },
            { "fields": { "code": "P-1", "name": "Pin", "kind": "Part" } },
        ] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        no50kyear_catalog::testing::scalar_text(
            &site.t,
            "SELECT string_agg(i.name || ' ' || o.label, ', ' ORDER BY i.name) \
             FROM ws_4_v.items i JOIN meta.choice_option o ON o.id = i.kind"
        )
        .await,
        "Hammer Tool, Pin Part"
    );
    let (status, body) = call(
        &site,
        &writer,
        Method::POST,
        &format!("{RECORDS}/upsert"),
        Some(json!({ "key": "code", "records": [
            { "fields": { "code": "N-1", "name": "Nail" } },
            { "fields": { "code": "N-2", "stock": "many" } },
        ] })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["rejected"][0]["row"], 2, "{body}");

    // Asked too often: 429 with the seconds to wait.
    let mut busy = None;
    for _ in 0..150 {
        let answer = writer
            .clone()
            .send_raw(&site, Method::GET, RECORDS, None, false)
            .await;
        if answer.status == StatusCode::TOO_MANY_REQUESTS {
            busy = Some(answer);
            break;
        }
    }
    let busy = busy.expect("the key is limited");
    let wait: u64 = busy.headers["retry-after"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=60).contains(&wait), "{wait}");
    assert!(busy.body.contains("api.too_many_requests"), "{}", busy.body);
}
