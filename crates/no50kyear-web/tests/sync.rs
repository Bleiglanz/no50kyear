// SPDX-License-Identifier: MIT OR Apache-2.0

//! Synced tables (plan 8.3a, 8.3b) through the router and the job, against
//! PostgreSQL and a service on this machine: the sync of a table saved
//! and checked, a run that reads the list page by page and imports it by
//! the key, a remote record that does not fit said about, a second run
//! that changes what changed and sends when the last good one started,
//! the synced fields read only for people, the connection kept while a
//! table reads through it, and a backup that brings the sync back off.
//! Both ways (8.3b): a record made here is made there and gets its key,
//! what changed on one side goes to the other, a conflict is decided by
//! the sync's policy, and the fields a sync fills keep their names.
//!
//! Olga makes workspace 4 (app `lab`, table `items` with `code` — unique —,
//! `name`, `price` and `notes`); Bob is an editor there.

mod common;

use std::sync::{Arc, Mutex};

use axum::http::{Method, StatusCode};
use common::*;
use no50kyear_catalog::testing::scalar_text;
use no50kyear_jobs::{Options, Registry, Worker};
use no50kyear_records::sync::RUN_JOB;
use serde_json::{Value, json};

const SYNC: &str = "/w/4/a/lab/t/items/sync";
const RECORDS: &str = "/w/4/a/lab/t/items/records?view=all";

/// What the service gives, and the queries it was sent.
type Remote = Arc<Mutex<(Vec<Value>, Vec<String>)>>;

/// The other system: `GET /api/items?page=N&per_page=2` gives its items
/// two a page under `data`.
async fn service(items: Vec<Value>) -> (u16, Remote) {
    use axum::extract::RawQuery;
    use axum::routing::get;
    let remote: Remote = Arc::new(Mutex::new((items, Vec::new())));
    let held = remote.clone();
    let app = axum::Router::new().route(
        "/api/items",
        get(move |RawQuery(query): RawQuery| {
            let held = held.clone();
            async move {
                let query = query.unwrap_or_default();
                let page: usize = query
                    .split('&')
                    .find_map(|p| p.strip_prefix("page="))
                    .and_then(|p| p.parse().ok())
                    .unwrap_or(1);
                let mut held = held.lock().unwrap();
                held.1.push(query);
                let items: Vec<Value> = held
                    .0
                    .iter()
                    .skip((page - 1) * 2)
                    .take(2)
                    .cloned()
                    .collect();
                axum::Json(json!({ "data": items }))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (port, remote)
}

fn items() -> Vec<Value> {
    vec![
        json!({"sku": "B-1", "name": "Bolt", "price": 0.5}),
        json!({"sku": "N-2", "name": "Nut", "price": "0.25"}),
        json!({"sku": "W-3", "name": "Washer", "price": null}),
        json!({"sku": "S-4", "name": "Screw", "price": "a lot"}),
        json!({"sku": "R-5", "name": "Rivet", "price": 2}),
    ]
}

async fn lab(site: &Site, port: u16) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Items").await;
    for field in [
        "name=Code&type=text",
        "name=Name&type=text",
        "name=Price&type=number&decimals=2",
        "name=Notes&type=text",
    ] {
        let made = olga.post(site, "/w/4/a/lab/t/items/fields", field).await;
        assert!(made.status.is_success(), "{field}: {}", made.body);
    }
    let unique = olga
        .patch(
            site,
            "/w/4/a/lab/t/items/fields/code",
            "name=Code&internal_name=code&type=text&unique=1",
        )
        .await;
    assert_eq!(unique.status, StatusCode::NO_CONTENT, "{}", unique.body);
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    site.t
        .owner_sql("INSERT INTO meta.membership SELECT 4, id, 'editor' FROM meta.usr WHERE email = 'bob@example.org'")
        .await;
    // The connection, with its list read two a page.
    let made = olga
        .post(
            site,
            "/w/4/settings/connections",
            &format!("name=ERP&base_url=http%3A%2F%2F127.0.0.1%3A{port}%2Fapi"),
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let saved = olga
        .post(
            site,
            "/w/4/settings/connections/erp",
            &format!(
                "name=ERP&base_url=http%3A%2F%2F127.0.0.1%3A{port}%2Fapi&auth=none\
                 &a.0.name=items&a.0.method=GET&a.0.path=%2Fitems&a.0.reads=page&a.0.records=data\
                 &a.0.param=page&a.0.size_param=per_page&a.0.size=2\
                 &a.1.name=one&a.1.method=GET&a.1.path=%2Fitems"
            ),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    olga
}

/// Runs the jobs of syncs until no run is running.
async fn run_syncs(site: &Site, port: u16) {
    let outbound = Arc::new(
        no50kyear_script::http::Outbound::new(&[format!("http://127.0.0.1:{port}/api")]).unwrap(),
    );
    let worker = Worker::new(
        site.t.db.clone(),
        Registry::new().register(
            RUN_JOB,
            no50kyear_web::sync_job(
                outbound,
                Some(test_key()),
                no50kyear_catalog::CatalogCache::new(),
            ),
        ),
        Options {
            poll: std::time::Duration::from_millis(20),
            ..Options::default()
        },
    );
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(worker.run(stopped));
    for _ in 0..1000 {
        let open = site
            .t
            .count("SELECT count(*) FROM meta.sync_run WHERE state = 'running'")
            .await;
        let waiting = site
            .t
            .count("SELECT count(*) FROM meta.job WHERE kind = 'sync.run' AND state IN ('queued', 'running')")
            .await;
        if open == 0 && waiting == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    stop.send(true).unwrap();
    running.await.unwrap().unwrap();
}

const SETTINGS: &str = "source=erp%2Fitems&input=%7B%22status%22%3A+%22active%22%7D&since=changed_since\
    &key=code&key_path=%2Fsku&map.name=%2Fname&map.price=%2Fprice&map.notes=&cron=&time_zone=UTC&enabled=1";

#[tokio::test]
async fn a_table_takes_its_records_from_a_list_page_by_page_and_its_fields_are_the_syncs() {
    let (port, remote) = service(items()).await;
    let site = site_with_outbound(&[format!("http://127.0.0.1:{port}/api")]).await;
    let mut olga = lab(&site, port).await;

    // The page offers the lists of the connections; what does not fit is
    // refused in the form.
    let page = olga.get(&site, SYNC).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains("value=\"erp/items\""), "{}", page.body);
    assert!(!page.body.contains("value=\"erp/one\""), "{}", page.body);
    for (wrong, says) in [
        (
            SETTINGS.replace("erp%2Fitems", "erp%2Fone"),
            "Choose an action that reads a list",
        ),
        (
            SETTINGS.replace("key=code", "key=name"),
            "unique text or number field",
        ),
        (
            SETTINGS.replace("map.name=%2Fname", "map.name=name"),
            "Give a JSON Pointer",
        ),
        (
            SETTINGS.replace("cron=", "cron=every+day"),
            "Give a cron expression",
        ),
    ] {
        let refused = olga.post(&site, SYNC, &wrong).await;
        assert!(refused.body.contains(says), "{says}: {}", refused.body);
    }
    let saved = olga.post(&site, SYNC, SETTINGS).await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let def: Value =
        serde_json::from_str(&scalar_text(&site.t, "SELECT def::text FROM meta.sync").await)
            .unwrap();
    assert_eq!(def["key"], json!({"field": "code", "path": "/sku"}));
    assert_eq!(def["input"], json!({"status": "active"}));
    assert_eq!(def["direction"], "import");

    // A run: three pages, four records taken, one refused with its reason.
    let started = olga.post(&site, &format!("{SYNC}/run"), "").await;
    assert_eq!(started.status, StatusCode::NO_CONTENT, "{}", started.body);
    // One at a time.
    let again = olga.post(&site, &format!("{SYNC}/run"), "").await;
    assert_eq!(again.status, StatusCode::CONFLICT, "{}", again.body);
    run_syncs(&site, port).await;
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT state || ' ' || pages || ' ' || read || ' ' || created || ' ' || changed || ' ' || rejected FROM meta.sync_run"
        )
        .await,
        "done 3 5 4 0 1"
    );
    let rows = scalar_text(
        &site.t,
        "SELECT string_agg(concat_ws('|', i.code, i.name, i.price), ', ' ORDER BY i.code) FROM ws_4_v.items i",
    )
    .await;
    assert_eq!(rows, "B-1|Bolt|0.5, N-2|Nut|0.25, R-5|Rivet|2, W-3|Washer");
    let page = olga.get(&site, SYNC).await;
    assert!(
        page.body.contains("the last run went well"),
        "{}",
        page.body
    );
    assert!(page.body.contains("S-4"), "{}", page.body);
    // The input of the sync went along; nothing since a good run yet.
    {
        let seen = &remote.lock().unwrap().1;
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert!(
            seen.iter()
                .all(|q| q.contains("status=active") && !q.contains("changed_since")),
            "{seen:?}"
        );
    }
    // Each page is in the log of the connection.
    assert_eq!(
        site.t
            .count(
                "SELECT count(*) FROM meta.connection_call WHERE source = 'sync' AND status = 200"
            )
            .await,
        3
    );

    // What the sync fills is the sync's: Olga can change the notes, not
    // the name; the form shows the name as it is.
    let id: i64 = scalar_text(
        &site.t,
        "SELECT id::text FROM ws_4_v.items WHERE code = 'B-1'",
    )
    .await
    .parse()
    .unwrap();
    let batch = |field: &str| {
        json!({"rows": [{"id": id, "rev": 1, "set": {field: "changed"}}]}).to_string()
    };
    let refused = olga
        .json(&site, Method::PATCH, RECORDS, &batch("name"))
        .await;
    assert!(
        scalar_text(&site.t, "SELECT name FROM ws_4_v.items WHERE code = 'B-1'").await == "Bolt",
        "{}",
        refused.body
    );
    let notes = olga
        .json(&site, Method::PATCH, RECORDS, &batch("notes"))
        .await;
    assert_eq!(notes.status, StatusCode::OK, "{}", notes.body);
    assert_eq!(
        scalar_text(&site.t, "SELECT notes FROM ws_4_v.items WHERE code = 'B-1'").await,
        "changed"
    );

    // The other side changes: the next run changes that record only, and
    // asks for what changed since the first run started.
    remote.lock().unwrap().0[0]["name"] = json!("Hex bolt");
    let started = olga.post(&site, &format!("{SYNC}/run"), "").await;
    assert_eq!(started.status, StatusCode::NO_CONTENT, "{}", started.body);
    run_syncs(&site, port).await;
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT state || ' ' || created || ' ' || changed || ' ' || unchanged FROM meta.sync_run ORDER BY id DESC LIMIT 1"
        )
        .await,
        "done 0 1 3"
    );
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT name || ' ' || notes FROM ws_4_v.items WHERE code = 'B-1'"
        )
        .await,
        "Hex bolt changed"
    );
    assert!(
        remote
            .lock()
            .unwrap()
            .1
            .last()
            .unwrap()
            .contains("changed_since=20"),
        "{:?}",
        remote.lock().unwrap().1
    );

    // Bob, an editor, sees no sync page and cannot start a run.
    let mut bob = Browser::of(&site, "bob").await.htmx(&site, None).await;
    let hidden = bob.get(&site, SYNC).await;
    assert!(
        matches!(hidden.status, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND),
        "{}",
        hidden.body
    );
    let refused = bob.post(&site, &format!("{SYNC}/run"), "").await;
    assert!(
        matches!(
            refused.status,
            StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
        ),
        "{}",
        refused.body
    );

    // The connection stays while the table reads through it.
    let kept = olga.delete(&site, "/w/4/settings/connections/erp").await;
    assert!(kept.body.contains("uses this connection"), "{}", kept.body);

    // A backup carries the sync; restored, it is there and off.
    let archive = std::env::temp_dir().join(format!("no50kyear-sync-{}.zip", std::process::id()));
    site.files.backup(&site.t.db, 4, &archive).await.unwrap();
    let auth = no50kyear_auth::Auth::new(site.t.db.clone(), no50kyear_auth::Settings::default());
    let login = auth
        .login("olga@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    let who = auth.authenticate(&login.token).await.unwrap().unwrap();
    let restored = site
        .files
        .restore(&site.t.db, &who, &archive, 1, Some("Lab copy"))
        .await
        .unwrap()
        .loaded
        .workspace;
    let _ = std::fs::remove_file(&archive);
    assert_eq!(
        scalar_text(
            &site.t,
            &format!("SELECT enabled::text || ' ' || (def -> 'key' ->> 'field') FROM meta.sync WHERE workspace_id = {restored}")
        )
        .await,
        "false code"
    );

    // Ended, the fields are everyone's again.
    let ended = olga.delete(&site, SYNC).await;
    assert_eq!(ended.status, StatusCode::NO_CONTENT, "{}", ended.body);
    let rev: i64 = scalar_text(
        &site.t,
        "SELECT rev::text FROM ws_4_v.items WHERE code = 'B-1'",
    )
    .await
    .parse()
    .unwrap();
    let changed = olga
        .json(
            &site,
            Method::PATCH,
            RECORDS,
            &json!({"rows": [{"id": id, "rev": rev, "set": {"name": "Mine"}}]}).to_string(),
        )
        .await;
    assert_eq!(changed.status, StatusCode::OK, "{}", changed.body);
    assert_eq!(
        scalar_text(&site.t, "SELECT name FROM ws_4_v.items WHERE code = 'B-1'").await,
        "Mine"
    );
}

/// The other system of a sync both ways: the list as [`service`], `POST
/// /api/items` makes an item (key `NEW-n`) and answers with it, `PUT
/// /api/items/{sku}` changes one, `DELETE /api/items/{sku}` takes it away.
/// What was written is noted.
async fn writable_service(items: Vec<Value>) -> (u16, Remote) {
    use axum::extract::{Path, RawQuery};
    use axum::routing::{get, put};
    let remote: Remote = Arc::new(Mutex::new((items, Vec::new())));
    let (listed, made, changed, removed) = (
        remote.clone(),
        remote.clone(),
        remote.clone(),
        remote.clone(),
    );
    let app = axum::Router::new()
        .route(
            "/api/items",
            get(move |RawQuery(query): RawQuery| {
                let held = listed.clone();
                async move {
                    let page: usize = query
                        .unwrap_or_default()
                        .split('&')
                        .find_map(|p| p.strip_prefix("page="))
                        .and_then(|p| p.parse().ok())
                        .unwrap_or(1);
                    let held = held.lock().unwrap();
                    let items: Vec<Value> = held
                        .0
                        .iter()
                        .skip((page - 1) * 2)
                        .take(2)
                        .cloned()
                        .collect();
                    axum::Json(json!({ "data": items }))
                }
            })
            .post(move |axum::Json(mut item): axum::Json<Value>| {
                let held = made.clone();
                async move {
                    let mut held = held.lock().unwrap();
                    held.1.push(format!("POST {item}"));
                    item["sku"] = json!(format!("NEW-{}", held.0.len()));
                    held.0.push(item.clone());
                    (StatusCode::CREATED, axum::Json(item))
                }
            }),
        )
        .route(
            "/api/items/{sku}",
            put(
                move |Path(sku): Path<String>, axum::Json(item): axum::Json<Value>| {
                    let held = changed.clone();
                    async move {
                        let mut held = held.lock().unwrap();
                        held.1.push(format!("PUT {sku} {item}"));
                        let Some(found) = held.0.iter_mut().find(|i| i["sku"] == sku) else {
                            return StatusCode::NOT_FOUND;
                        };
                        for (name, value) in item.as_object().unwrap() {
                            found[name] = value.clone();
                        }
                        StatusCode::OK
                    }
                },
            )
            .delete(move |Path(sku): Path<String>| {
                let held = removed.clone();
                async move {
                    let mut held = held.lock().unwrap();
                    held.1.push(format!("DELETE {sku}"));
                    let before = held.0.len();
                    held.0.retain(|i| i["sku"] != sku);
                    if held.0.len() < before {
                        StatusCode::NO_CONTENT
                    } else {
                        StatusCode::NOT_FOUND
                    }
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (port, remote)
}

const BOTH: &str = "source=erp%2Fitems&key=code&key_path=%2Fsku&map.name=%2Fname&map.price=%2Fprice&map.notes=\
    &direction=both&create=add&update=put&wins=table&updated=&cron=&time_zone=UTC&enabled=1";

/// The newest run: `state created changed unchanged rejected sent conflicts`.
async fn last_run(site: &Site) -> String {
    scalar_text(
        &site.t,
        "SELECT concat_ws(' ', state, created, changed, unchanged, rejected, sent, conflicts) \
         FROM meta.sync_run ORDER BY id DESC LIMIT 1",
    )
    .await
}

async fn row(site: &Site, code: &str) -> String {
    scalar_text(
        &site.t,
        &format!("SELECT concat_ws('|', name, price) FROM ws_4_v.items WHERE code = '{code}'"),
    )
    .await
}

async fn set(site: &Site, olga: &mut Browser, code: &str, field: &str, value: &str) {
    let (id, rev) = scalar_text(
        &site.t,
        &format!("SELECT id || ' ' || rev FROM ws_4_v.items WHERE code = '{code}'"),
    )
    .await
    .split_once(' ')
    .map(|(i, r)| (i.parse::<i64>().unwrap(), r.parse::<i64>().unwrap()))
    .unwrap();
    let changed = olga
        .json(
            site,
            Method::PATCH,
            RECORDS,
            &json!({"rows": [{"id": id, "rev": rev, "set": {field: value}}]}).to_string(),
        )
        .await;
    assert_eq!(changed.status, StatusCode::OK, "{}", changed.body);
}

#[tokio::test]
async fn a_table_synced_both_ways_sends_its_changes_and_a_conflict_goes_by_the_policy() {
    let (port, remote) = writable_service(items()).await;
    let site = site_with_outbound(&[format!("http://127.0.0.1:{port}/api")]).await;
    let mut olga = lab(&site, port).await;
    // Actions that write: one that makes, one that changes by the key, and
    // one whose placeholder the sync does not send.
    let saved = olga
        .post(
            &site,
            "/w/4/settings/connections/erp",
            &format!(
                "name=ERP&base_url=http%3A%2F%2F127.0.0.1%3A{port}%2Fapi&auth=none\
                 &a.0.name=items&a.0.method=GET&a.0.path=%2Fitems&a.0.reads=page&a.0.records=data\
                 &a.0.param=page&a.0.size_param=per_page&a.0.size=2\
                 &a.1.name=one&a.1.method=GET&a.1.path=%2Fitems\
                 &a.2.name=add&a.2.method=POST&a.2.path=%2Fitems\
                 &a.3.name=put&a.3.method=PUT&a.3.path=%2Fitems%2F%7Bsku%7D\
                 &a.4.name=by_id&a.4.method=PUT&a.4.path=%2Fitems%2F%7Bid%7D"
            ),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);

    let page = olga.get(&site, SYNC).await;
    assert!(page.body.contains("value=\"both\""), "{}", page.body);
    for (wrong, says) in [
        (
            BOTH.replace("create=add", "create="),
            "needs the action that makes",
        ),
        (BOTH.replace("update=put", "update=one"), "sends a body"),
        (
            BOTH.replace("update=put", "update=by_id"),
            "Each placeholder",
        ),
        (BOTH.replace("wins=table", "wins=newest"), "when it changed"),
    ] {
        let refused = olga.post(&site, SYNC, &wrong).await;
        assert!(refused.body.contains(says), "{says}: {}", refused.body);
    }
    let saved = olga.post(&site, SYNC, BOTH).await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);

    // A record made here before the first run.
    let made = olga
        .json(
            &site,
            Method::POST,
            "/_nx/w/4/a/lab/t/items/records",
            r#"{"fields": {"name": "Local", "price": "9"}}"#,
        )
        .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);

    // The first run takes the list and sends the new record, which gets
    // the key the other system gave.
    olga.post(&site, &format!("{SYNC}/run"), "").await;
    run_syncs(&site, port).await;
    assert_eq!(last_run(&site).await, "done 4 0 0 1 1 0");
    assert_eq!(row(&site, "NEW-5").await, "Local|9");
    {
        let held = remote.lock().unwrap();
        assert_eq!(held.0[5]["name"], "Local");
        assert_eq!(held.0[5]["price"], json!(9));
        assert_eq!(
            held.1,
            vec![r#"POST {"name":"Local","price":9}"#.to_string()]
        );
    }

    // The key stays the sync's; the other fields are everyone's now.
    let (id, rev) = scalar_text(
        &site.t,
        "SELECT id || ' ' || rev FROM ws_4_v.items WHERE code = 'N-2'",
    )
    .await
    .split_once(' ')
    .map(|(i, r)| (i.parse::<i64>().unwrap(), r.parse::<i64>().unwrap()))
    .unwrap();
    olga.json(
        &site,
        Method::PATCH,
        RECORDS,
        &json!({"rows": [{"id": id, "rev": rev, "set": {"code": "X"}}]}).to_string(),
    )
    .await;
    assert_eq!(row(&site, "N-2").await, "Nut|0.25");

    // Changed here, changed there, changed on both sides.
    set(&site, &mut olga, "N-2", "price", "0.3").await;
    set(&site, &mut olga, "B-1", "name", "Mine").await;
    {
        let mut held = remote.lock().unwrap();
        held.0[0]["name"] = json!("Theirs");
        held.0[4]["name"] = json!("Big rivet");
        held.1.clear();
    }
    olga.post(&site, &format!("{SYNC}/run"), "").await;
    run_syncs(&site, port).await;
    // This table wins: B-1 keeps its name and is sent, with N-2; R-5 is
    // taken; the others changed nothing.
    assert_eq!(last_run(&site).await, "done 0 1 4 1 2 1");
    assert_eq!(row(&site, "B-1").await, "Mine|0.5");
    assert_eq!(row(&site, "R-5").await, "Big rivet|2");
    {
        let held = remote.lock().unwrap();
        assert_eq!(held.0[0]["name"], "Mine");
        assert_eq!(held.0[1]["price"], json!(0.3));
        let mut writes = held.1.clone();
        writes.sort();
        assert_eq!(writes.len(), 2, "{writes:?}");
        assert!(
            writes[0].starts_with("PUT B-1 ") && writes[1].starts_with("PUT N-2 "),
            "{writes:?}"
        );
    }
    // Nothing changed since: a run sends nothing.
    remote.lock().unwrap().1.clear();
    olga.post(&site, &format!("{SYNC}/run"), "").await;
    run_syncs(&site, port).await;
    assert_eq!(last_run(&site).await, "done 0 0 5 1 0 0");
    assert!(remote.lock().unwrap().1.is_empty());

    // The other system wins.
    let saved = olga
        .post(&site, SYNC, &BOTH.replace("wins=table", "wins=remote"))
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    set(&site, &mut olga, "B-1", "name", "Mine again").await;
    remote.lock().unwrap().0[0]["name"] = json!("Theirs again");
    olga.post(&site, &format!("{SYNC}/run"), "").await;
    run_syncs(&site, port).await;
    assert_eq!(last_run(&site).await, "done 0 1 4 1 0 1");
    assert_eq!(row(&site, "B-1").await, "Theirs again|0.5");

    // The newer change wins: the remote one is older.
    let saved = olga
        .post(
            &site,
            SYNC,
            &BOTH
                .replace("wins=table", "wins=newest")
                .replace("updated=", "updated=%2Fchanged"),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    set(&site, &mut olga, "B-1", "name", "Newer here").await;
    {
        let mut held = remote.lock().unwrap();
        held.0[0]["name"] = json!("Older there");
        held.0[0]["changed"] = json!("2000-01-01T00:00:00Z");
    }
    olga.post(&site, &format!("{SYNC}/run"), "").await;
    run_syncs(&site, port).await;
    assert_eq!(last_run(&site).await, "done 0 0 5 1 1 1");
    assert_eq!(row(&site, "B-1").await, "Newer here|0.5");
    assert_eq!(remote.lock().unwrap().0[0]["name"], "Newer here");

    // Only sending: the list is not read, the change goes there.
    let saved = olga
        .post(
            &site,
            SYNC,
            &BOTH.replace("direction=both", "direction=export"),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    set(&site, &mut olga, "W-3", "price", "1.5").await;
    remote.lock().unwrap().0[4]["name"] = json!("Not read");
    olga.post(&site, &format!("{SYNC}/run"), "").await;
    run_syncs(&site, port).await;
    assert_eq!(last_run(&site).await, "done 0 0 0 0 1 0");
    assert_eq!(row(&site, "R-5").await, "Big rivet|2");
    assert_eq!(remote.lock().unwrap().0[2]["price"], json!(1.5));
    // The page shows what was sent.
    let page = olga.get(&site, SYNC).await;
    assert!(page.body.contains(">Sent<"), "{}", page.body);

    // A field the sync fills keeps its name and stays.
    let renamed = olga
        .patch(
            &site,
            "/w/4/a/lab/t/items/fields/name",
            "name=Title&internal_name=title&type=text",
        )
        .await;
    assert!(
        renamed
            .body
            .contains("The sync of this table fills this field"),
        "{}",
        renamed.body
    );
    let trashed = olga
        .delete(&site, "/w/4/a/lab/t/items/fields/price?confirm=1")
        .await;
    assert!(
        trashed
            .body
            .contains("The sync of this table fills this field"),
        "{}",
        trashed.body
    );
    // One it does not fill can go.
    let trashed = olga
        .delete(&site, "/w/4/a/lab/t/items/fields/notes?confirm=1")
        .await;
    assert!(trashed.status.is_success(), "{}", trashed.body);
}

/// Release 1.2 (PROGRESS Q166 (6)): a sync carries deletions as its
/// setting says — a record the other system no longer lists is deleted
/// here after a run that read the whole list, one deleted here is deleted
/// there; an empty list deletes nothing.
#[tokio::test]
async fn a_sync_deletes_what_is_gone_on_the_other_side_as_its_setting_says() {
    let (port, remote) = writable_service(items()).await;
    let site = site_with_outbound(&[format!("http://127.0.0.1:{port}/api")]).await;
    let mut olga = lab(&site, port).await;
    let saved = olga
        .post(
            &site,
            "/w/4/settings/connections/erp",
            &format!(
                "name=ERP&base_url=http%3A%2F%2F127.0.0.1%3A{port}%2Fapi&auth=none\
                 &a.0.name=items&a.0.method=GET&a.0.path=%2Fitems&a.0.reads=page&a.0.records=data\
                 &a.0.param=page&a.0.size_param=per_page&a.0.size=2\
                 &a.1.name=add&a.1.method=POST&a.1.path=%2Fitems\
                 &a.2.name=put&a.2.method=PUT&a.2.path=%2Fitems%2F%7Bsku%7D\
                 &a.3.name=remove&a.3.method=DELETE&a.3.path=%2Fitems%2F%7Bsku%7D\
                 &a.4.name=by_name&a.4.method=DELETE&a.4.path=%2Fitems%2F%7Bname%7D"
            ),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let page = olga.get(&site, SYNC).await;
    assert!(page.body.contains("name=\"deletions\""), "{}", page.body);
    let both = format!("{BOTH}&deletions=both&delete=remove");
    for (wrong, says) in [
        (
            both.replace("delete=remove", "delete="),
            "choose the action that deletes",
        ),
        (
            both.replace("delete=remove", "delete=by_name"),
            "can only be the key",
        ),
        (
            both.replace("direction=both", "direction=export"),
            "Deleting here needs a sync that reads",
        ),
    ] {
        let refused = olga.post(&site, SYNC, &wrong).await;
        assert!(refused.body.contains(says), "{says}: {}", refused.body);
    }
    let saved = olga.post(&site, SYNC, &both).await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let deleted = || {
        scalar_text(
            &site.t,
            "SELECT deleted::text FROM meta.sync_run ORDER BY id DESC LIMIT 1",
        )
    };
    let codes = || {
        scalar_text(
            &site.t,
            "SELECT string_agg(code, ',' ORDER BY code) FROM ws_4_v.items",
        )
    };
    olga.post(&site, &format!("{SYNC}/run"), "").await;
    run_syncs(&site, port).await;
    // S-4 is refused (its price is no number).
    assert_eq!(codes().await, "B-1,N-2,R-5,W-3");

    // Gone there: deleted here.
    remote.lock().unwrap().0.retain(|i| i["sku"] != "W-3");
    olga.post(&site, &format!("{SYNC}/run"), "").await;
    run_syncs(&site, port).await;
    assert_eq!(codes().await, "B-1,N-2,R-5");
    assert_eq!(deleted().await, "1");

    // Deleted here: deleted there.
    let (id, rev) = scalar_text(
        &site.t,
        "SELECT id || ' ' || rev FROM ws_4_v.items WHERE code = 'R-5'",
    )
    .await
    .split_once(' ')
    .map(|(i, r)| (i.to_string(), r.to_string()))
    .unwrap();
    let gone = olga
        .delete(&site, &format!("/w/4/a/lab/t/items/r/{id}?rev={rev}"))
        .await;
    assert!(gone.status.is_success(), "{}", gone.body);
    remote.lock().unwrap().1.clear();
    olga.post(&site, &format!("{SYNC}/run"), "").await;
    run_syncs(&site, port).await;
    {
        let held = remote.lock().unwrap();
        assert_eq!(held.1, vec!["DELETE R-5".to_string()]);
        assert!(held.0.iter().all(|i| i["sku"] != "R-5"));
    }
    assert_eq!(deleted().await, "1");
    assert_eq!(codes().await, "B-1,N-2");

    // An empty list is no reason to delete everything.
    remote.lock().unwrap().0.clear();
    olga.post(&site, &format!("{SYNC}/run"), "").await;
    run_syncs(&site, port).await;
    assert_eq!(deleted().await, "0");
    assert_eq!(codes().await, "B-1,N-2");

    // Kept: nothing is deleted on either side.
    remote
        .lock()
        .unwrap()
        .0
        .push(json!({"sku": "B-1", "name": "Bolt", "price": 0.5}));
    let saved = olga.post(&site, SYNC, BOTH).await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    olga.post(&site, &format!("{SYNC}/run"), "").await;
    run_syncs(&site, port).await;
    assert_eq!(deleted().await, "0");
    assert_eq!(codes().await, "B-1,N-2");

    // A sync that only reads deletes here what is no longer listed: N-2
    // now, a new one once it is gone too.
    remote
        .lock()
        .unwrap()
        .0
        .push(json!({"sku": "Z-9", "name": "Zip", "price": 1}));
    let import = "source=erp%2Fitems&key=code&key_path=%2Fsku&map.name=%2Fname&map.price=%2Fprice&map.notes=\
        &direction=import&deletions=here&cron=&time_zone=UTC&enabled=1";
    let saved = olga.post(&site, SYNC, import).await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    olga.post(&site, &format!("{SYNC}/run"), "").await;
    run_syncs(&site, port).await;
    assert_eq!(codes().await, "B-1,Z-9");
    assert_eq!(deleted().await, "1");
    remote.lock().unwrap().0.retain(|i| i["sku"] != "Z-9");
    olga.post(&site, &format!("{SYNC}/run"), "").await;
    run_syncs(&site, port).await;
    assert_eq!(codes().await, "B-1");
    assert_eq!(deleted().await, "1");
}
