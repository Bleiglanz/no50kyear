// SPDX-License-Identifier: MIT OR Apache-2.0

//! Connections (plan 8.1) through the router, the call of page scripts and
//! the job of automations, against PostgreSQL and a service on this
//! machine: credentials sealed and never readable by the app role, an
//! action called with them by a script of whom the connection lets, the
//! test on its page, the call of an automation once its write is saved,
//! the log, and what a backup carries.
//!
//! Olga makes workspace 4 (app `lab`, table `items` with `name`); Bob is a
//! viewer there, Carol is no member.

mod common;

use std::sync::{Arc, Mutex};

use axum::http::{HeaderMap, Method, StatusCode};
use common::*;
use no50kyear_catalog::testing::scalar_text;
use no50kyear_jobs::{Options, Registry, Worker};
use no50kyear_records::connections::CALL_JOB;
use serde_json::{Value, json};

/// What the service was sent: (method and path, authorization, body).
type Seen = Arc<Mutex<Vec<(String, String, String)>>>;

/// The other system: `GET /api/items/{id}` answers the item with the
/// authorization it saw, `POST /api/items` takes one, `/api/broken` fails.
async fn service() -> (u16, Seen) {
    use axum::extract::Path;
    use axum::routing::{get, post};
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let (one, two) = (seen.clone(), seen.clone());
    let app = axum::Router::new()
        .route(
            "/api/items/{id}",
            get(
                move |Path(id): Path<String>,
                      headers: HeaderMap,
                      query: axum::extract::RawQuery| {
                    let one = one.clone();
                    async move {
                        let auth = headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("")
                            .to_string();
                        one.lock().unwrap().push((
                            format!("GET /items/{id}"),
                            auth.clone(),
                            String::new(),
                        ));
                        axum::Json(json!({"id": id, "auth": auth, "query": query.0}))
                    }
                },
            ),
        )
        .route(
            "/api/items",
            post(move |headers: HeaderMap, body: String| {
                let two = two.clone();
                async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    two.lock().unwrap().push(("POST /items".into(), auth, body));
                    (StatusCode::CREATED, "made")
                }
            }),
        )
        .route(
            "/api/broken",
            get(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "no") }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (port, seen)
}

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Items").await;
    let made = olga
        .post(site, "/w/4/a/lab/t/items/fields", "name=Name&type=text")
        .await;
    assert!(made.status.is_success(), "{}", made.body);
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    site.t
        .owner_sql("INSERT INTO meta.membership SELECT 4, id, 'viewer' FROM meta.usr WHERE email = 'bob@example.org'")
        .await;
    olga
}

/// The connection `stock` to the service, with bearer authentication and
/// its three actions, and an empty row as the form sends it.
fn settings(port: u16) -> String {
    format!(
        "name=Stock&base_url=http%3A%2F%2F127.0.0.1%3A{port}%2Fapi&auth=bearer&auth_header=&auth_user=\
         &a.0.name=item&a.0.method=GET&a.0.path=%2Fitems%2F%7Bid%7D\
         &a.1.name=add&a.1.method=POST&a.1.path=%2Fitems\
         &a.2.name=broken&a.2.method=GET&a.2.path=%2Fbroken\
         &a.3.name=&a.3.method=GET&a.3.path="
    )
}

fn json_of(body: &str) -> Value {
    serde_json::from_str(body).unwrap_or_else(|_| panic!("{body}"))
}

#[tokio::test]
async fn a_page_script_calls_an_action_with_sealed_credentials_if_the_connection_lets_it() {
    let (port, seen) = service().await;
    let site = site_with_outbound(&[format!("http://127.0.0.1:{port}/api")]).await;
    let mut olga = lab(&site).await;

    // Made with its base address; then its actions and authentication.
    let made = olga
        .post(
            &site,
            "/w/4/settings/connections",
            &format!("name=Stock&base_url=http%3A%2F%2F127.0.0.1%3A{port}%2Fapi"),
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    assert_eq!(
        made.header(axum::http::HeaderName::from_static("hx-redirect")),
        "/w/4/settings/connections/stock"
    );
    // Administrators only, as made: the box of roles is ticked, none chosen.
    let saved = olga
        .post(
            &site,
            "/w/4/settings/connections/stock",
            &(settings(port) + "&roles_limit=1"),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    // A path that is not one is refused in the form, the typed rows kept.
    let wrong = olga
        .post(
            &site,
            "/w/4/settings/connections/stock",
            &settings(port).replace("%2Fbroken", "broken"),
        )
        .await;
    assert!(
        wrong.body.contains("A path starts with /"),
        "{}",
        wrong.body
    );
    assert!(wrong.body.contains("value=\"broken\""), "{}", wrong.body);

    // The credentials: sealed, never shown, not readable by the app role.
    let set = olga
        .post(
            &site,
            "/w/4/settings/connections/stock/credentials",
            "secret=tok-123",
        )
        .await;
    assert_eq!(set.status, StatusCode::NO_CONTENT, "{}", set.body);
    let sealed = scalar_text(&site.t, "SELECT credentials FROM meta.connection").await;
    assert!(
        sealed.starts_with("v1:") && !sealed.contains("tok-123"),
        "{sealed}"
    );
    let read = sqlx::query_scalar::<_, String>("SELECT credentials FROM meta.connection")
        .fetch_one(&site.t.db.app)
        .await;
    assert!(read.is_err(), "the app role reads no credentials");
    let page = olga.get(&site, "/w/4/settings/connections/stock").await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(!page.body.contains("tok-123"));
    assert!(page.body.contains("Credentials are set"), "{}", page.body);

    // Olga's script calls an action: the path takes the input's value, the
    // rest goes as the query, the token as bearer.
    let nx = "/_nx/w/4/a/lab/connections/stock";
    let answer = olga
        .json(
            &site,
            Method::POST,
            &format!("{nx}/item"),
            r#"{"id": "a b", "full": true}"#,
        )
        .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let json = json_of(&answer.body);
    assert_eq!(json["status"], 200);
    assert_eq!(json["body"]["id"], "a b");
    assert_eq!(json["body"]["auth"], "Bearer tok-123");
    assert_eq!(json["body"]["query"], "full=true");
    // A body for POST.
    let added = olga
        .json(
            &site,
            Method::POST,
            &format!("{nx}/add"),
            r#"{"name": "Bolt"}"#,
        )
        .await;
    assert_eq!(json_of(&added.body)["status"], 201, "{}", added.body);
    assert_eq!(seen.lock().unwrap().last().unwrap().2, r#"{"name":"Bolt"}"#);
    // The other side's failure is the script's answer, and the
    // connection's status.
    let broken = olga
        .json(&site, Method::POST, &format!("{nx}/broken"), "{}")
        .await;
    assert_eq!(json_of(&broken.body)["status"], 500, "{}", broken.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT status || ' ' || last_error FROM meta.connection"
        )
        .await,
        "failed HTTP 500"
    );
    // What is not there or does not fit.
    let none = olga
        .json(&site, Method::POST, &format!("{nx}/nothing"), "{}")
        .await;
    assert_eq!(none.status, StatusCode::NOT_FOUND, "{}", none.body);
    let missing = olga
        .json(&site, Method::POST, &format!("{nx}/item"), "{}")
        .await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST, "{}", missing.body);
    assert!(missing.body.contains("connection.input_missing"));
    let list = olga
        .json(&site, Method::POST, &format!("{nx}/item"), "[1]")
        .await;
    assert_eq!(list.status, StatusCode::BAD_REQUEST, "{}", list.body);

    // Bob, a viewer, may not while the connection is for administrators;
    // he may once viewers may. Carol, no member, finds nothing.
    let mut bob = Browser::of(&site, "bob").await.htmx(&site, None).await;
    let refused = bob
        .json(&site, Method::POST, &format!("{nx}/item"), r#"{"id": 1}"#)
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    let opened = olga
        .post(
            &site,
            "/w/4/settings/connections/stock",
            &(settings(port) + "&roles_limit=1&roles.viewer=1"),
        )
        .await;
    assert_eq!(opened.status, StatusCode::NO_CONTENT, "{}", opened.body);
    let allowed = bob
        .json(&site, Method::POST, &format!("{nx}/item"), r#"{"id": 1}"#)
        .await;
    assert_eq!(
        json_of(&allowed.body)["body"]["auth"],
        "Bearer tok-123",
        "{}",
        allowed.body
    );
    // His page of the connection, and its credentials, stay closed.
    let page = bob.get(&site, "/w/4/settings/connections/stock").await;
    assert_eq!(page.status, StatusCode::FORBIDDEN, "{}", page.body);
    let creds = bob
        .post(
            &site,
            "/w/4/settings/connections/stock/credentials",
            "secret=mine",
        )
        .await;
    assert_eq!(creds.status, StatusCode::FORBIDDEN, "{}", creds.body);
    let mut carol = Browser::of(&site, "carol").await.htmx(&site, None).await;
    let stranger = carol
        .json(&site, Method::POST, &format!("{nx}/item"), r#"{"id": 1}"#)
        .await;
    assert_eq!(stranger.status, StatusCode::NOT_FOUND, "{}", stranger.body);

    // The test on the page, and the log of every call with where it came from.
    let tested = olga
        .post(
            &site,
            "/w/4/settings/connections/stock/test",
            "action=item&input=%7B%22id%22%3A+9%7D",
        )
        .await;
    assert!(
        tested.body.contains("The other side answered 200"),
        "{}",
        tested.body
    );
    assert!(
        tested.body.contains("&quot;Bearer tok-123&quot;")
            || tested.body.contains("\"Bearer tok-123\""),
        "{}",
        tested.body
    );
    let calls = site
        .t
        .count("SELECT count(*) FROM meta.connection_call WHERE source = 'script'")
        .await;
    // Olga's four that reached the connection (the unknown action and the
    // list were refused before), and Bob's allowed one.
    assert_eq!(calls, 5);
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.connection_call WHERE source = 'test'")
            .await,
        1
    );
    assert_eq!(
        scalar_text(&site.t, "SELECT status FROM meta.connection").await,
        "ok"
    );

    // Taken away, the credentials go no more; a bearer call is refused.
    let removed = olga
        .post(
            &site,
            "/w/4/settings/connections/stock/credentials",
            "remove=1",
        )
        .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT, "{}", removed.body);
    let without = olga
        .json(&site, Method::POST, &format!("{nx}/item"), r#"{"id": 1}"#)
        .await;
    assert!(
        without.body.contains("connection.no_credentials"),
        "{}",
        without.body
    );
}

/// Runs the job of automations' calls until `until` counts something.
async fn run_calls(site: &Site, allow: &str, until: &str) {
    let outbound = Arc::new(no50kyear_script::http::Outbound::new(&[allow.to_string()]).unwrap());
    let worker = Worker::new(
        site.t.db.clone(),
        Registry::new().register(
            CALL_JOB,
            no50kyear_web::connections::call_job(outbound, Some(test_key())),
        ),
        Options {
            poll: std::time::Duration::from_millis(20),
            ..Options::default()
        },
    );
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(worker.run(stopped));
    for _ in 0..500 {
        if site.t.count(until).await > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    stop.send(true).unwrap();
    running.await.unwrap().unwrap();
}

#[tokio::test]
async fn an_automation_calls_an_action_once_its_write_is_saved_and_a_backup_keeps_no_secret() {
    let (port, seen) = service().await;
    let allow = format!("http://127.0.0.1:{port}/api");
    let site = site_with_outbound(std::slice::from_ref(&allow)).await;
    let mut olga = lab(&site).await;
    olga.post(
        &site,
        "/w/4/settings/connections",
        &format!("name=Stock&base_url=http%3A%2F%2F127.0.0.1%3A{port}%2Fapi"),
    )
    .await;
    let saved = olga
        .post(&site, "/w/4/settings/connections/stock", &settings(port))
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    olga.post(
        &site,
        "/w/4/settings/connections/stock/credentials",
        "secret=tok-9",
    )
    .await;

    // An automation calls `add` when an item is made; one naming an
    // action that is not there is refused.
    let unknown = olga
        .post(
            &site,
            "/w/4/a/lab/t/items/automations",
            "name=Nowhere&ev.create=1&a.0.do=call_connection&a.0.call=stock%2Fnothing",
        )
        .await;
    assert!(unknown.body.contains("has no action"), "{}", unknown.body);
    let made = olga
        .post(
            &site,
            "/w/4/a/lab/t/items/automations",
            "name=Tell+stock&ev.create=1&a.0.do=call_connection&a.0.call=stock%2Fadd",
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);

    // The record made: nothing is called in the write, the call waits.
    let record = olga
        .post(
            &site,
            "/w/4/a/lab/t/items/records?view=all",
            "_form=1&back=&f.name=Bolt",
        )
        .await;
    assert_eq!(record.status, StatusCode::NO_CONTENT, "{}", record.body);
    assert!(seen.lock().unwrap().is_empty());
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.connection_call WHERE state = 'waiting' AND source = 'automation'")
            .await,
        1
    );
    run_calls(
        &site,
        &allow,
        "SELECT count(*) FROM meta.connection_call WHERE state <> 'waiting'",
    )
    .await;
    let calls = seen.lock().unwrap().clone();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].0, "POST /items");
    assert_eq!(calls[0].1, "Bearer tok-9");
    let body = json_of(&calls[0].2);
    assert_eq!(body["event"], "create");
    assert_eq!(body["record"]["fields"]["name"], "Bolt");
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT state || ' ' || status FROM meta.connection_call"
        )
        .await,
        "done 201"
    );
    let page = olga.get(&site, "/w/4/settings/connections/stock").await;
    assert!(page.body.contains("data-state=\"done\""), "{}", page.body);

    // What the automation calls stays: neither the connection nor its action
    // can be taken away.
    let gone = olga.delete(&site, "/w/4/settings/connections/stock").await;
    assert_eq!(gone.status, StatusCode::CONFLICT, "{}", gone.body);
    let fewer = olga
        .post(
            &site,
            "/w/4/settings/connections/stock",
            &settings(port).replace("a.1.name=add", "a.1.name="),
        )
        .await;
    assert!(
        fewer.body.contains("An automation calls the action"),
        "{}",
        fewer.body
    );

    // A backup has the connection, without credentials or how it went.
    let archive =
        std::env::temp_dir().join(format!("no50kyear-connections-{}.zip", std::process::id()));
    site.files.backup(&site.t.db, 4, &archive).await.unwrap();
    let file = std::fs::File::open(&archive).unwrap();
    let mut zip = zip::ZipArchive::new(file).unwrap();
    let mut catalog = String::new();
    std::io::Read::read_to_string(&mut zip.by_name("catalog.json").unwrap(), &mut catalog).unwrap();
    let catalog = json_of(&catalog);
    let kept = &catalog["connections"][0];
    assert_eq!(kept["internal_name"], "stock");
    assert_eq!(kept["definition"]["actions"][1]["name"], "add");
    assert!(
        kept.get("credentials").is_none() && kept.get("status").is_none(),
        "{kept}"
    );
    assert!(!catalog.to_string().contains("v1:"));

    // Restored as a new workspace: the connection is there, before the
    // automation that calls it, and waits for credentials.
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
        .unwrap();
    let _ = std::fs::remove_file(&archive);
    let copy = restored.loaded.workspace;
    assert_eq!(
        scalar_text(
            &site.t,
            &format!(
                "SELECT internal_name || ' ' || has_credentials || ' ' || status || ' ' || (definition->'actions'->1->>'name') \
                 FROM meta.connection WHERE workspace_id = {copy}"
            )
        )
        .await,
        "stock false new add"
    );
    let page = olga
        .get(&site, &format!("/w/{copy}/settings/connections/stock"))
        .await;
    assert!(
        page.body.contains("No credentials are set"),
        "{}",
        page.body
    );
}
