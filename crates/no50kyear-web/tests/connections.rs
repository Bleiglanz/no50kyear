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
        fewer
            .body
            .contains("An automation or a synced table uses the action"),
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

/// A form body from pairs, each value encoded.
fn form(pairs: &[(&str, &str)]) -> String {
    let mut out = String::new();
    for (name, value) in pairs {
        if !out.is_empty() {
            out.push('&');
        }
        out.push_str(name);
        out.push('=');
        for b in value.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

/// The cursor of the button "Next page" of a test answer, if there is one.
fn next_cursor(body: &str) -> Option<String> {
    let at = body.find("name=\"cursor\" value=\"")? + "name=\"cursor\" value=\"".len();
    let end = at + body[at..].find('"')?;
    Some(
        body[at..end]
            .replace("&quot;", "\"")
            .replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">"),
    )
}

/// A service with OAuth 2 and four ways of paging through five items,
/// two a page: numbered pages, offset and limit, a cursor in the answer, a
/// `Link` header. The first token it gives is refused once it is used;
/// `/api/slow` answers after three seconds.
async fn paged_service() -> (u16, Arc<Mutex<Vec<String>>>) {
    use axum::extract::Query;
    use axum::routing::{get, post};
    use std::collections::HashMap;
    let tokens: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let given = tokens.clone();
    let items: Vec<Value> = (1..=5).map(|n| json!({"n": n})).collect();
    let slice = move |from: usize, n: usize| -> Vec<Value> {
        items.iter().skip(from).take(n).cloned().collect()
    };
    // The bearer token of a request, if it is one the service gave and not
    // the first.
    let held = tokens.clone();
    let authorized = move |headers: &HeaderMap| {
        let auth = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let known = held.lock().unwrap();
        auth.strip_prefix("Bearer ")
            .is_some_and(|t| known.iter().skip(1).any(|k| k == t))
    };
    let (a1, a2, a3, a4) = (
        authorized.clone(),
        authorized.clone(),
        authorized.clone(),
        authorized,
    );
    let (s1, s2, s3, s4) = (slice.clone(), slice.clone(), slice.clone(), slice);
    type Q = Query<HashMap<String, String>>;
    let app = axum::Router::new()
        .route(
            "/auth/token",
            post(move |headers: HeaderMap, body: String| {
                let given = given.clone();
                async move {
                    // base64("app:s3cret")
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    if auth != "Basic YXBwOnMzY3JldA=="
                        || body != "grant_type=client_credentials&scope=read%20items"
                    {
                        return (StatusCode::UNAUTHORIZED, axum::Json(json!({"error": "invalid_client"})));
                    }
                    let mut given = given.lock().unwrap();
                    let token = format!("T{}", given.len() + 1);
                    given.push(token.clone());
                    (
                        StatusCode::OK,
                        axum::Json(json!({"access_token": token, "token_type": "bearer", "expires_in": 3600})),
                    )
                }
            }),
        )
        .route(
            "/api/pages",
            get(move |headers: HeaderMap, Query(q): Q| {
                let (ok, slice) = (a1(&headers), s1.clone());
                async move {
                    if !ok {
                        return (StatusCode::UNAUTHORIZED, axum::Json(json!({})));
                    }
                    let page: usize = q["page"].parse().unwrap();
                    let size: usize = q["per_page"].parse().unwrap();
                    (
                        StatusCode::OK,
                        axum::Json(json!({"data": {"items": slice((page - 1) * size, size)}})),
                    )
                }
            }),
        )
        .route(
            "/api/offset",
            get(move |headers: HeaderMap, Query(q): Q| {
                let (ok, slice) = (a2(&headers), s2.clone());
                async move {
                    assert!(ok);
                    let offset: usize = q["offset"].parse().unwrap();
                    let limit: usize = q["limit"].parse().unwrap();
                    axum::Json(json!({"results": slice(offset, limit)}))
                }
            }),
        )
        .route(
            "/api/cursor",
            get(move |headers: HeaderMap, Query(q): Q| {
                let (ok, slice) = (a3(&headers), s3.clone());
                async move {
                    assert!(ok);
                    let from: usize = q
                        .get("after")
                        .map_or(0, |c| c.trim_start_matches('c').parse().unwrap());
                    let next = (from + 2 < 5).then(|| format!("c{}", from + 2));
                    axum::Json(json!({"items": slice(from, 2), "meta": {"next": next}}))
                }
            }),
        )
        .route(
            "/api/linked",
            get(move |headers: HeaderMap, Query(q): Q| {
                let (ok, slice) = (a4(&headers), s4.clone());
                async move {
                    assert!(ok);
                    let p: usize = q.get("p").map_or(1, |p| p.parse().unwrap());
                    let mut answer = HeaderMap::new();
                    if p < 3 {
                        answer.insert(
                            "link",
                            format!("</api/linked?p={}>; rel=\"next\"", p + 1)
                                .parse()
                                .unwrap(),
                        );
                    }
                    (answer, axum::Json(Value::Array(slice((p - 1) * 2, 2))))
                }
            }),
        )
        .route(
            "/api/slow",
            get(|| async {
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                "late"
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (port, tokens)
}

#[tokio::test]
async fn a_list_is_read_page_by_page_with_an_oauth_token_and_each_request_is_logged() {
    let (port, tokens) = paged_service().await;
    let site = site_with_outbound(&[format!("http://127.0.0.1:{port}")]).await;
    let mut olga = lab(&site).await;
    let base = format!("http://127.0.0.1:{port}/api");
    let made = olga
        .post(
            &site,
            "/w/4/settings/connections",
            &form(&[("name", "Stock"), ("base_url", &base)]),
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let token_url = format!("http://127.0.0.1:{port}/auth/token");
    let mut settings = vec![
        ("name", "Stock"),
        ("base_url", base.as_str()),
        ("auth", "oauth2"),
        ("auth_token_url", token_url.as_str()),
        ("auth_client_id", "app"),
        ("auth_scope", "read items"),
        ("timeout", "1"),
    ];
    let actions: [[(&str, &str); 9]; 6] = [
        [
            ("name", "pages"),
            ("method", "GET"),
            ("path", "/pages"),
            ("reads", "page"),
            ("records", "data.items"),
            ("param", "page"),
            ("size_param", "per_page"),
            ("size", "2"),
            ("next", ""),
        ],
        [
            ("name", "offset"),
            ("method", "GET"),
            ("path", "/offset"),
            ("reads", "offset"),
            ("records", "results"),
            ("param", ""),
            ("size_param", ""),
            ("size", "2"),
            ("next", ""),
        ],
        [
            ("name", "cursor"),
            ("method", "GET"),
            ("path", "/cursor"),
            ("reads", "cursor"),
            ("records", "items"),
            ("param", "after"),
            ("size_param", ""),
            ("size", ""),
            ("next", "meta.next"),
        ],
        [
            ("name", "linked"),
            ("method", "GET"),
            ("path", "/linked"),
            ("reads", "link"),
            ("records", ""),
            ("param", ""),
            ("size_param", ""),
            ("size", ""),
            ("next", ""),
        ],
        [
            ("name", "slow"),
            ("method", "GET"),
            ("path", "/slow"),
            ("reads", ""),
            ("records", ""),
            ("param", ""),
            ("size_param", ""),
            ("size", ""),
            ("next", ""),
        ],
        [
            ("name", "wrong"),
            ("method", "GET"),
            ("path", "/cursor"),
            ("reads", "none"),
            ("records", "nothing.here"),
            ("param", ""),
            ("size_param", ""),
            ("size", ""),
            ("next", ""),
        ],
    ];
    let names: Vec<String> = (0..actions.len())
        .flat_map(|n| actions[n].iter().map(move |(p, _)| format!("a.{n}.{p}")))
        .collect();
    let mut k = 0;
    for row in &actions {
        for (_, value) in row {
            settings.push((names[k].as_str(), value));
            k += 1;
        }
    }
    // A list read with POST is refused in the form.
    let mut wrong = settings.clone();
    wrong
        .iter_mut()
        .find(|(n, _)| *n == "a.0.method")
        .unwrap()
        .1 = "POST";
    let refused = olga
        .post(&site, "/w/4/settings/connections/stock", &form(&wrong))
        .await;
    assert!(
        refused
            .body
            .contains("An action that reads a list has the method GET"),
        "{}",
        refused.body
    );
    let saved = olga
        .post(&site, "/w/4/settings/connections/stock", &form(&settings))
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let def: Value = serde_json::from_str(
        &scalar_text(&site.t, "SELECT definition::text FROM meta.connection").await,
    )
    .unwrap();
    assert_eq!(def["timeout_s"], 1);
    assert_eq!(def["auth"]["kind"], "oauth2");
    assert_eq!(
        def["actions"][0]["paging"],
        json!({"kind": "page", "param": "page", "size_param": "per_page", "size": 2})
    );
    assert_eq!(
        def["actions"][1]["paging"],
        json!({"kind": "offset", "param": "offset", "limit_param": "limit", "limit": 2})
    );
    assert_eq!(def["actions"][3]["records"], "");
    assert!(def["actions"][4].get("records").is_none());
    // The form shows what was saved.
    let page = olga.get(&site, "/w/4/settings/connections/stock").await;
    assert!(page.body.contains("value=\"meta.next\""), "{}", page.body);
    let set = olga
        .post(
            &site,
            "/w/4/settings/connections/stock/credentials",
            "secret=s3cret",
        )
        .await;
    assert_eq!(set.status, StatusCode::NO_CONTENT, "{}", set.body);

    // Each list, page by page through the test, to its end: five items.
    for (action, pages) in [("pages", 3), ("offset", 3), ("cursor", 3), ("linked", 3)] {
        let mut cursor: Option<String> = None;
        let mut read = 0;
        for n in 1..=pages {
            let mut sent = vec![("action", action), ("input", "")];
            if let Some(c) = &cursor {
                sent.push(("cursor", c.as_str()));
            }
            let answer = olga
                .post(&site, "/w/4/settings/connections/stock/test", &form(&sent))
                .await;
            assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
            let count = answer
                .body
                .split("records, answer 200")
                .next()
                .and_then(|b| b.rsplit('>').next())
                .and_then(|c| c.trim().parse::<usize>().ok())
                .unwrap_or_else(|| panic!("{action} page {n}: {}", answer.body));
            read += count;
            cursor = next_cursor(&answer.body);
            if n == pages {
                assert!(cursor.is_none(), "{action}: {cursor:?}");
                assert!(answer.body.contains("This was the last page"));
            } else {
                assert!(cursor.is_some(), "{action} page {n}: {}", answer.body);
            }
        }
        assert_eq!(read, 5, "{action}");
    }
    // One token for all of it, after the first was refused once.
    assert_eq!(*tokens.lock().unwrap(), vec!["T1", "T2"]);

    // A next page that leads away from the base address is not followed.
    let away = olga
        .post(
            &site,
            "/w/4/settings/connections/stock/test",
            &form(&[
                ("action", "linked"),
                ("input", ""),
                ("cursor", &format!("\"http://127.0.0.1:{port}/auth/token\"")),
            ]),
        )
        .await;
    assert!(
        away.body
            .contains("This is not where a page of this list can start"),
        "{}",
        away.body
    );
    // Records that are not where the action says.
    let wrong = olga
        .post(
            &site,
            "/w/4/settings/connections/stock/test",
            &form(&[("action", "wrong"), ("input", "")]),
        )
        .await;
    assert!(
        wrong.body.contains("The answer has no list at"),
        "{}",
        wrong.body
    );
    // The connection's time limit (one second).
    let slow = olga
        .post(
            &site,
            "/w/4/settings/connections/stock/test",
            &form(&[("action", "slow"), ("input", "")]),
        )
        .await;
    assert!(slow.body.contains("did not answer"), "{}", slow.body);

    // The log has each request with the beginning of its answer, and no
    // token or secret.
    let logged = scalar_text(
        &site.t,
        "SELECT string_agg(coalesce(request, '-') || ' ' || coalesce(answer, '-'), E'\\n' ORDER BY id) FROM meta.connection_call",
    )
    .await;
    assert!(
        logged.contains(&format!(
            "GET http://127.0.0.1:{port}/api/pages?page=1&per_page=2 {{\"data\":{{\"items\":[{{\"n\":1}}"
        )),
        "{logged}"
    );
    assert!(
        logged.contains(&format!("GET http://127.0.0.1:{port}/api/cursor?after=c2")),
        "{logged}"
    );
    assert!(
        logged.contains(&format!("GET http://127.0.0.1:{port}/api/linked?p=3")),
        "{logged}"
    );
    assert!(
        !logged.contains("T2") && !logged.contains("s3cret"),
        "{logged}"
    );
    let page = olga.get(&site, "/w/4/settings/connections/stock").await;
    assert!(
        page.body
            .contains(&format!("GET http://127.0.0.1:{port}/api/slow")),
        "{}",
        page.body
    );

    // Bob, a viewer, cannot try it.
    let mut bob = Browser::of(&site, "bob").await.htmx(&site, None).await;
    let refused = bob
        .post(
            &site,
            "/w/4/settings/connections/stock/test",
            &form(&[("action", "pages"), ("input", "")]),
        )
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
}

/// A text as a form sends it.
fn encoded(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

async fn server_script(site: &Site, olga: &mut Browser, name: &str, source: &str) {
    let made = olga
        .post(
            site,
            "/w/4/a/lab/scripts",
            &format!("name={name}&kind=server"),
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let internal = name.to_lowercase();
    let published = olga
        .post(
            site,
            &format!("/w/4/a/lab/scripts/{internal}/publish"),
            &format!(
                "name={name}&internal_name={internal}&rev=1&source={}",
                encoded(source)
            ),
        )
        .await;
    assert_eq!(
        published.status,
        StatusCode::NO_CONTENT,
        "{}",
        published.body
    );
}

/// Release 1.2 (PROGRESS Q166 (7)): a server script calls a connection
/// through the queue — nothing goes out in the write, the call is made
/// once it is saved, and its answer goes to another server script, which
/// runs as whoever wrote, in a job of its own.
#[tokio::test]
async fn a_server_script_calls_a_connection_through_the_queue_and_gets_the_answer_later() {
    no50kyear_records::scripts::configure(Arc::new(
        no50kyear_script::server::Pool::new(2, no50kyear_script::server::Limits::default())
            .await
            .unwrap(),
    ));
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
    server_script(
        &site,
        &mut olga,
        "Ask",
        "export default async function (input) {
  if (input.record.fields.name === 'Nowhere') {
    await nx.connection('stock').invoke('nothing', {});
  }
  const queued = await nx.connection('stock').invoke('item', { id: input.record.id }, { then: 'answered' });
  if (typeof queued.call !== 'number') throw new Error('no call');
}",
    )
    .await;
    server_script(
        &site,
        &mut olga,
        "Answered",
        "export default async function (answer) {
  const item = await nx.record('items', Number(answer.body.id));
  await item.update({ name: `${item.fields.name} / ${answer.status} ${answer.ok} ${answer.body.auth}` });
}",
    )
    .await;
    let made = olga
        .post(
            &site,
            "/w/4/a/lab/t/items/automations",
            "name=Ask&ev.create=1&a.0.do=run_script&a.0.script=ask",
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);

    // In the write: queued, nothing sent.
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
            .count("SELECT count(*) FROM meta.connection_call WHERE state = 'waiting' AND source = 'script'")
            .await,
        1
    );
    // An action the connection does not have refuses the write.
    let refused = olga
        .post(
            &site,
            "/w/4/a/lab/t/items/records?view=all",
            "_form=1&back=&f.name=Nowhere",
        )
        .await;
    assert!(refused.body.contains("has no action"), "{}", refused.body);
    assert_eq!(site.t.count("SELECT count(*) FROM ws_4.t_1").await, 1);

    // The call, then the answer to the other script.
    let outbound = Arc::new(no50kyear_script::http::Outbound::new(&[allow]).unwrap());
    let worker = Worker::new(
        site.t.db.clone(),
        Registry::new()
            .register(
                CALL_JOB,
                no50kyear_web::connections::call_job(outbound, Some(test_key())),
            )
            .register(
                no50kyear_records::scripts::ANSWER_JOB,
                no50kyear_web::connections::answer_job(no50kyear_catalog::CatalogCache::new()),
            ),
        Options {
            poll: std::time::Duration::from_millis(20),
            ..Options::default()
        },
    );
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(worker.run(stopped));
    for _ in 0..500 {
        if site
            .t
            .count("SELECT count(*) FROM ws_4_v.items WHERE name LIKE '%/%'")
            .await
            > 0
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    stop.send(true).unwrap();
    running.await.unwrap().unwrap();
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert_eq!(
        scalar_text(&site.t, "SELECT name FROM ws_4_v.items").await,
        "Bolt / 200 true Bearer tok-9"
    );
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT state || ' ' || source FROM meta.connection_call"
        )
        .await,
        "done script"
    );
}

/// Release 1.3 (PROGRESS Q167 (4)): `nx.http` in a server script goes
/// through the queue like a connection — nothing goes out in the write, the
/// request is made once it is saved, only to an allowed address, and the
/// answer goes to the script `then`, as whoever wrote.
#[tokio::test]
async fn a_server_script_makes_a_request_through_the_queue() {
    no50kyear_records::scripts::configure(Arc::new(
        no50kyear_script::server::Pool::new(2, no50kyear_script::server::Limits::default())
            .await
            .unwrap(),
    ));
    let (port, seen) = service().await;
    let allow = format!("http://127.0.0.1:{port}/api");
    let site = site_with_outbound(std::slice::from_ref(&allow)).await;
    let mut olga = lab(&site).await;
    server_script(
        &site,
        &mut olga,
        "Fetch",
        "export default async function (input) {
  const where = input.record.fields.name === 'Elsewhere' ? 'http://127.0.0.1:1/x' : `http://127.0.0.1:PORT/api/items/${input.record.id}`;
  const queued = await nx.http(where, { headers: { Authorization: 'Bearer plain' }, then: 'fetched' });
  if (typeof queued.queued !== 'number') throw new Error('not queued');
}"
        .replace("PORT", &port.to_string())
        .as_str(),
    )
    .await;
    server_script(
        &site,
        &mut olga,
        "Fetched",
        "export default async function (answer) {
  if (!answer.ok) {
    const all = await nx.table('items').where({ name: 'Elsewhere' }).all();
    await all[0].update({ name: `Elsewhere / ${answer.error}` });
    return;
  }
  const body = JSON.parse(answer.body);
  const item = await nx.record('items', Number(body.id));
  await item.update({ name: `${item.fields.name} / ${answer.status} ${body.auth}` });
}",
    )
    .await;
    let made = olga
        .post(
            &site,
            "/w/4/a/lab/t/items/automations",
            "name=Fetch&ev.create=1&a.0.do=run_script&a.0.script=fetch",
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    for name in ["Bolt", "Elsewhere"] {
        let record = olga
            .post(
                &site,
                "/w/4/a/lab/t/items/records?view=all",
                &format!("_form=1&back=&f.name={name}"),
            )
            .await;
        assert_eq!(record.status, StatusCode::NO_CONTENT, "{}", record.body);
    }
    // In the write: queued, nothing sent.
    assert!(seen.lock().unwrap().is_empty());
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.job WHERE kind = 'scripts.http' AND max_attempts = 1")
            .await,
        2
    );

    let outbound = Arc::new(no50kyear_script::http::Outbound::new(&[allow]).unwrap());
    let worker = Worker::new(
        site.t.db.clone(),
        Registry::new()
            .register(
                no50kyear_records::scripts::HTTP_JOB,
                no50kyear_web::connections::http_job(outbound),
            )
            .register(
                no50kyear_records::scripts::ANSWER_JOB,
                no50kyear_web::connections::answer_job(no50kyear_catalog::CatalogCache::new()),
            ),
        Options {
            poll: std::time::Duration::from_millis(20),
            ..Options::default()
        },
    );
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(worker.run(stopped));
    for _ in 0..500 {
        if site
            .t
            .count("SELECT count(*) FROM ws_4_v.items WHERE name LIKE '%/%'")
            .await
            > 1
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    stop.send(true).unwrap();
    running.await.unwrap().unwrap();
    // Only the allowed address was asked.
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(name, ' | ' ORDER BY id) FROM ws_4_v.items"
        )
        .await,
        "Bolt / 200 Bearer plain | Elsewhere / script.http_not_allowed"
    );
}
