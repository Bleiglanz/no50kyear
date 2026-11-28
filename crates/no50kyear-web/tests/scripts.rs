// SPDX-License-Identifier: MIT OR Apache-2.0

//! Browser scripts (plan 5.5) through the router, against PostgreSQL: an
//! administrator writes, publishes and goes back to versions of a script;
//! buttons in a form layout and on the rows of a view run what is
//! published; the records endpoints for scripts answer as the visitor's
//! session, with its rules and its CSRF token; the generated `nx.d.ts`
//! names what the visitor may use.
//!
//! The workspace (id 4) is created through the pages by Olga. Alice is
//! editor, Bob viewer; Carol is not a member.

mod common;

use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, ETAG};
use axum::http::{Method, StatusCode};
use common::*;

const APP: &str = "/w/4/a/lab";
const TABLE: &str = "/w/4/a/lab/t/items";
const NX: &str = "/_nx/w/4/a/lab";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Items").await;
    for (name, ty) in [("Name", "text"), ("Stock", "number"), ("Secret", "text")] {
        olga.post(
            site,
            &format!("{TABLE}/fields"),
            &format!("name={name}&type={ty}"),
        )
        .await;
    }
    let limited = olga
        .patch(
            site,
            &format!("{TABLE}/fields/secret"),
            "name=Secret&internal_name=secret&type=text&read_limit=1",
        )
        .await;
    assert_eq!(limited.status, StatusCode::NO_CONTENT, "{}", limited.body);
    site.t
        .owner_sql(
            "INSERT INTO meta.membership \
             SELECT 4, id, CASE email WHEN 'alice@example.org' THEN 'editor' ELSE 'viewer' END \
             FROM meta.usr WHERE email IN ('alice@example.org', 'bob@example.org')",
        )
        .await;
    for (name, stock) in [("Bolt", 5), ("Nut", 0)] {
        olga.post(
            site,
            &format!("{TABLE}/records?view=all"),
            &format!("_form=1&back=&f.name={name}&f.stock={stock}&f.secret=x"),
        )
        .await;
    }
    olga
}

const SOURCE: &str = "export default async function (ctx) { nx.ui.toast('one'); }";

#[tokio::test]
async fn a_script_is_written_published_and_taken_back_by_an_administrator() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let mut alice = Browser::of(&site, "alice").await;
    let mut alice_htmx = alice.htmx(&site, None).await;

    // The app page leads administrators to its scripts.
    let mut plain = Browser::of(&site, "olga").await;
    let app = plain.get(&site, APP).await;
    assert!(
        app.body.contains("href=\"/w/4/a/lab/scripts\""),
        "{}",
        app.body
    );
    let empty = plain.get(&site, &format!("{APP}/scripts")).await;
    assert!(empty.body.contains("This app has no scripts."));

    // A button script starts from its template, as a draft.
    let made = olga
        .post(&site, &format!("{APP}/scripts"), "name=Restock&kind=button")
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    assert_eq!(made.header("hx-redirect"), "/w/4/a/lab/scripts/restock");
    let editor = plain.get(&site, &format!("{APP}/scripts/restock")).await;
    assert_eq!(editor.status, StatusCode::OK, "{}", editor.body);
    assert!(editor.body.contains("data-nx-editor"));
    assert!(editor.body.contains("@param {nx.ButtonContext} ctx"));
    assert!(editor.body.contains("not published"));
    // Only one module of global functions.
    let globals = olga
        .post(&site, &format!("{APP}/scripts"), "name=Shared&kind=globals")
        .await;
    assert_eq!(globals.status, StatusCode::NO_CONTENT, "{}", globals.body);
    let twice = olga
        .post(&site, &format!("{APP}/scripts"), "name=More&kind=globals")
        .await;
    assert_eq!(twice.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        twice
            .body
            .contains("The app has a script of this kind already.")
    );

    // Members other than administrators see neither scripts nor drafts.
    for path in [
        format!("{APP}/scripts"),
        format!("{APP}/scripts/restock"),
        format!("{NX}/scripts/restock.js?draft=1"),
    ] {
        assert_eq!(
            alice.get(&site, &path).await.status,
            StatusCode::FORBIDDEN,
            "{path}"
        );
    }
    let saved = alice_htmx
        .put(
            &site,
            &format!("{APP}/scripts/restock"),
            &format!("name=Restock&rev=1&source={SOURCE}"),
        )
        .await;
    assert_eq!(saved.status, StatusCode::FORBIDDEN);
    // Nothing runs before it is published.
    assert_eq!(
        alice
            .get(&site, &format!("{NX}/scripts/restock.js"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // Saved, then saved against the old revision: refused.
    let saved = olga
        .put(
            &site,
            &format!("{APP}/scripts/restock"),
            &format!("name=Restock&internal_name=restock&rev=1&source={SOURCE}"),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let stale = olga
        .put(
            &site,
            &format!("{APP}/scripts/restock"),
            "name=Restock&internal_name=restock&rev=1&source=x",
        )
        .await;
    assert_eq!(stale.status, StatusCode::CONFLICT, "{}", stale.body);
    assert!(
        stale
            .body
            .contains("Someone saved this script in the meantime")
    );

    // Published: every member loads it, under the address of its version for good.
    let published = olga
        .post(
            &site,
            &format!("{APP}/scripts/restock/publish"),
            &format!("name=Restock&internal_name=restock&rev=2&source={SOURCE}"),
        )
        .await;
    assert_eq!(
        published.status,
        StatusCode::NO_CONTENT,
        "{}",
        published.body
    );
    let mut bob = Browser::of(&site, "bob").await;
    let module = bob
        .get(&site, &format!("{NX}/scripts/restock.js?v=1"))
        .await;
    assert_eq!(module.status, StatusCode::OK);
    assert_eq!(module.body, SOURCE);
    assert_eq!(
        module.header(CONTENT_TYPE),
        "text/javascript; charset=utf-8"
    );
    assert_eq!(
        module.header(CACHE_CONTROL),
        "private, max-age=31536000, immutable"
    );
    assert_eq!(module.header("x-content-type-options"), "nosniff");
    let etag = module.header(ETAG).to_string();
    let again = bob
        .clone()
        .with("if-none-match", &etag)
        .get(&site, &format!("{NX}/scripts/restock.js"))
        .await;
    assert_eq!(again.status, StatusCode::NOT_MODIFIED);
    // Without the version (an import of `./restock.js`) it is asked again each time.
    let plainly = bob.get(&site, &format!("{NX}/scripts/restock.js")).await;
    assert_eq!(plainly.header(CACHE_CONTROL), "private, no-cache");
    // A stranger and a visitor without a session get nothing.
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(
        carol
            .get(&site, &format!("{NX}/scripts/restock.js"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_ne!(
        Browser::default()
            .get(&site, &format!("{NX}/scripts/restock.js"))
            .await
            .status,
        StatusCode::OK
    );

    // A second version; the first can be read and made the draft again.
    let second = olga
        .post(
            &site,
            &format!("{APP}/scripts/restock/publish"),
            "name=Restock&internal_name=restock&rev=3&source=export default () => 2;",
        )
        .await;
    assert_eq!(second.status, StatusCode::NO_CONTENT, "{}", second.body);
    assert_eq!(
        bob.get(&site, &format!("{NX}/scripts/restock.js"))
            .await
            .body,
        "export default () => 2;"
    );
    let editor = plain.get(&site, &format!("{APP}/scripts/restock")).await;
    assert!(editor.body.contains("version 2 runs"), "{}", editor.body);
    assert!(
        editor
            .body
            .contains("/w/4/a/lab/scripts/restock/versions/1")
    );
    let first = plain
        .get(&site, &format!("{APP}/scripts/restock/versions/1"))
        .await;
    assert!(
        first.body.contains("nx.ui.toast(&#39;one&#39;)")
            || first.body.contains("nx.ui.toast('one')")
    );
    let back = olga
        .post(&site, &format!("{APP}/scripts/restock/versions/1"), "")
        .await;
    assert_eq!(back.status, StatusCode::NO_CONTENT, "{}", back.body);
    let editor = plain.get(&site, &format!("{APP}/scripts/restock")).await;
    assert!(editor.body.contains("the draft has changes"));
    // Still version 2 runs until the draft is published.
    assert_eq!(
        bob.get(&site, &format!("{NX}/scripts/restock.js"))
            .await
            .body,
        "export default () => 2;"
    );

    // The draft is for administrators in the database too.
    assert_eq!(site.t.count("SELECT count(*) FROM meta.js_draft").await, 2);
    let auth = no50kyear_auth::Auth::new(site.t.db.clone(), no50kyear_auth::Settings::default());
    let login = auth
        .login("bob@example.org", PASSWORD, None, None)
        .await
        .unwrap();
    let as_bob = auth.authenticate(&login.token).await.unwrap().unwrap();
    let mut tx = as_bob.begin(&site.t.db).await.unwrap();
    let count = |sql: &'static str| sqlx::query_scalar::<_, i64>(sql);
    assert_eq!(
        count("SELECT count(*) FROM meta.js_draft")
            .fetch_one(&mut *tx)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        count("SELECT count(*) FROM meta.js_version")
            .fetch_one(&mut *tx)
            .await
            .unwrap(),
        2
    );
    assert_eq!(
        count("SELECT count(*) FROM meta.js_module")
            .fetch_one(&mut *tx)
            .await
            .unwrap(),
        2
    );
    let written = sqlx::query("UPDATE meta.js_module SET published = 0")
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(written.rows_affected(), 0, "a viewer changes no script");
    drop(tx);

    // Deleted with its versions.
    let gone = olga.delete(&site, &format!("{APP}/scripts/restock")).await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT, "{}", gone.body);
    assert_eq!(
        bob.get(&site, &format!("{NX}/scripts/restock.js"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn buttons_in_a_form_and_on_rows_run_the_published_script() {
    let site = site().await;
    let mut olga = lab(&site).await;
    olga.post(&site, &format!("{APP}/scripts"), "name=Restock&kind=button")
        .await;
    // A button of the form that names the script, before it is published.
    let layout = "t.0.label=&t.0.s.0.label=&t.0.s.0.columns=1\
        &t.0.s.0.i.0.kind=field&t.0.s.0.i.0.field=name&t.0.s.0.i.0.label=&t.0.s.0.i.0.width=1\
        &t.0.s.0.i.1.kind=button&t.0.s.0.i.1.label=Restock now&t.0.s.0.i.1.script=restock";
    let saved = olga
        .put(&site, &format!("{TABLE}/forms/default"), layout)
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let mut alice = Browser::of(&site, "alice").await;
    let form = alice.get(&site, &format!("{TABLE}/r/1")).await;
    assert!(
        form.body
            .contains("<button class=\"nx-script-button\" type=\"button\" disabled"),
        "not published: a button that does nothing"
    );
    // A button without a label is refused.
    let refused = olga
        .put(
            &site,
            &format!("{TABLE}/forms/default"),
            &layout.replace("label=Restock now", "label="),
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        refused
            .body
            .contains("A button needs a label and a script.")
    );

    olga.post(
        &site,
        &format!("{APP}/scripts/restock/publish"),
        &format!("name=Restock&internal_name=restock&rev=1&source={SOURCE}"),
    )
    .await;
    let form = alice.get(&site, &format!("{TABLE}/r/1")).await;
    assert!(
        form.body.contains(
            "data-nx-script=\"/_nx/w/4/a/lab/scripts/restock.js?v=1\" data-nx-table=\"items\" data-nx-record=\"1\">Restock now</button>"
        ),
        "{}",
        form.body
    );

    // On the rows of a view.
    let settings = "name=All&internal_name=all&rev=1&c.name.on=1&c.stock.on=1&no_filter=1";
    let saved = olga
        .put(
            &site,
            &format!("{TABLE}/v/all"),
            &format!("{settings}&a.0.script=restock&a.0.label="),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let grid = alice.get(&site, &format!("{TABLE}/v/all")).await;
    assert_eq!(
        grid.body
            .matches(
                "data-nx-script=\"/_nx/w/4/a/lab/scripts/restock.js?v=1\" data-nx-table=\"items\""
            )
            .count(),
        2,
        "a button on each row, named after the script"
    );
    assert!(
        grid.body
            .contains("data-nx-record=\"2\" data-nx-view=\"all\">Restock</button>")
    );
    // The page tells the script who is there.
    assert!(grid.body.contains("data-nx-ws=\"4\" data-nx-app=\"lab\""));
    assert!(
        grid.body.contains("&quot;roles&quot;:[&quot;editor&quot;]"),
        "{}",
        &grid.body[..2000]
    );

    // An "on open" script, once published, is on every page of the app.
    olga.post(&site, &format!("{APP}/scripts"), "name=Start&kind=on_open")
        .await;
    let before = alice.get(&site, APP).await;
    assert!(!before.body.contains("data-nx-on-open"));
    olga.post(
        &site,
        &format!("{APP}/scripts/on_open/publish"),
        "name=Start&rev=1&source=export default () => {};",
    )
    .await;
    let after = alice.get(&site, APP).await;
    assert!(
        after
            .body
            .contains("data-nx-on-open=\"/_nx/w/4/a/lab/scripts/on_open.js?v=1\""),
        "{}",
        &after.body[..1500]
    );
}

#[tokio::test]
async fn page_scripts_read_and_write_records_as_the_session() {
    let site = site().await;
    let _olga = lab(&site).await;
    let records = "/_nx/w/4/a/lab/t/items/records".to_string();
    let mut alice = Browser::of(&site, "alice").await;
    let mut alice_js = alice.htmx(&site, None).await;

    // Found by equal values, as `nx.table('items').where({…})` asks.
    let found = alice
        .get(
            &site,
            &format!("{records}?where=%7B%22name%22%3A%22Nut%22%7D"),
        )
        .await;
    assert_eq!(found.status, StatusCode::OK, "{}", found.body);
    let page: serde_json::Value = serde_json::from_str(&found.body).unwrap();
    assert_eq!(page["records"].as_array().unwrap().len(), 1);
    assert_eq!(page["records"][0]["fields"]["name"], "Nut");
    assert!(
        page["records"][0]["fields"].get("secret").is_none(),
        "a field Alice may not read is not there"
    );
    let unknown = alice
        .get(
            &site,
            &format!("{records}?where=%7B%22secret%22%3A%22x%22%7D"),
        )
        .await;
    assert_eq!(
        unknown.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        unknown.body
    );
    let empty = alice
        .get(&site, &format!("{records}?where=%7B%22stock%22%3Anull%7D"))
        .await;
    let page: serde_json::Value = serde_json::from_str(&empty.body).unwrap();
    assert_eq!(page["records"].as_array().unwrap().len(), 0);

    // Written with the CSRF token of the session; without it, refused.
    let made = alice_js
        .json(
            &site,
            Method::POST,
            &records,
            r#"{"fields": {"name": "Washer", "stock": "7"}}"#,
        )
        .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let made: serde_json::Value = serde_json::from_str(&made.body).unwrap();
    let id = made["id"].as_i64().unwrap();
    let forged = alice
        .json(
            &site,
            Method::POST,
            &records,
            r#"{"fields": {"name": "Forged"}}"#,
        )
        .await;
    assert_eq!(forged.status, StatusCode::FORBIDDEN, "{}", forged.body);
    let changed = alice_js
        .json(
            &site,
            Method::PATCH,
            &format!("{records}/{id}"),
            r#"{"fields": {"stock": "8"}, "_expected": {"rev": 1}}"#,
        )
        .await;
    assert_eq!(changed.status, StatusCode::OK, "{}", changed.body);
    let stale = alice_js
        .json(
            &site,
            Method::PATCH,
            &format!("{records}/{id}"),
            r#"{"fields": {"stock": "9"}, "_expected": {"rev": 1}}"#,
        )
        .await;
    assert_eq!(stale.status, StatusCode::CONFLICT, "{}", stale.body);
    // Errors are JSON, in the language of the visitor.
    let error: serde_json::Value = serde_json::from_str(&stale.body).unwrap();
    assert_eq!(error["error"]["code"], "record.conflict");

    // A viewer reads and may not write; a stranger and nobody see nothing.
    let mut bob = Browser::of(&site, "bob").await;
    assert_eq!(bob.get(&site, &records).await.status, StatusCode::OK);
    let mut bob_js = bob.htmx(&site, None).await;
    let refused = bob_js
        .json(
            &site,
            Method::POST,
            &records,
            r#"{"fields": {"name": "No"}}"#,
        )
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(
        carol.get(&site, &records).await.status,
        StatusCode::NOT_FOUND
    );
    let nobody = Browser::default().get(&site, &records).await;
    assert_eq!(nobody.status, StatusCode::UNAUTHORIZED, "{}", nobody.body);
    assert!(nobody.header(CONTENT_TYPE).starts_with("application/json"));

    // The types: the tables of the app, with what the visitor may read and write.
    let types = alice.get(&site, &format!("{NX}/nx.d.ts")).await;
    assert_eq!(types.status, StatusCode::OK);
    assert!(types.body.contains("declare const nx: nx.Api;"));
    assert!(types.body.contains("    items: {"));
    assert!(types.body.contains("        stock: string | null;"));
    assert!(types.body.contains("Stock — exact number as decimal text"));
    assert!(!types.body.contains("secret"), "Alice may not read it");
    let mut olga = Browser::of(&site, "olga").await;
    assert!(
        olga.get(&site, &format!("{NX}/nx.d.ts"))
            .await
            .body
            .contains("        secret: string | null;")
    );
    let write_part = |body: &str| body[body.find("write: {").unwrap()..].to_string();
    let viewer_types = bob.get(&site, &format!("{NX}/nx.d.ts")).await.body;
    assert!(
        !write_part(&viewer_types).contains("stock"),
        "a viewer writes nothing"
    );
}

#[tokio::test]
async fn scripts_come_back_with_a_backup() {
    let site = site().await;
    let mut olga = lab(&site).await;
    olga.post(&site, &format!("{APP}/scripts"), "name=Restock&kind=button")
        .await;
    for (rev, source) in [
        (1, "export default () => 1;"),
        (2, "export default () => 2;"),
    ] {
        let published = olga
            .post(
                &site,
                &format!("{APP}/scripts/restock/publish"),
                &format!("name=Restock&internal_name=restock&rev={rev}&source={source}"),
            )
            .await;
        assert_eq!(
            published.status,
            StatusCode::NO_CONTENT,
            "{}",
            published.body
        );
    }
    olga.put(
        &site,
        &format!("{APP}/scripts/restock"),
        "name=Restock&internal_name=restock&rev=3&source=export default () => 3;",
    )
    .await;
    let dir = std::env::temp_dir().join(format!("no50kyear-scripts-test-{}", site.t.name));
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
    let mut page = Browser::of(&site, "olga").await;
    let module = page
        .get(&site, &format!("/_nx/w/{copy}/a/lab/scripts/restock.js"))
        .await;
    assert_eq!(module.body, "export default () => 2;", "version 2 runs");
    let draft = page
        .get(
            &site,
            &format!("/_nx/w/{copy}/a/lab/scripts/restock.js?draft=1"),
        )
        .await;
    assert_eq!(draft.body, "export default () => 3;", "the draft too");
    let versions = site
        .t
        .count(&format!(
            "SELECT count(*) FROM meta.js_version WHERE workspace_id = {copy}"
        ))
        .await;
    assert_eq!(versions, 2);
}

/// The other server of `nx.http`: it says what it was sent, sets a cookie,
/// redirects, and answers more than the limit.
async fn elsewhere() -> u16 {
    use axum::routing::{get, post};
    let app = axum::Router::new()
        .route(
            "/ok/echo",
            post(|headers: axum::http::HeaderMap, body: String| async move {
                let seen = headers
                    .get("x-seen")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                let cookie = headers.contains_key("cookie");
                let csrf = headers.contains_key("x-csrf-token");
                (
                    [("set-cookie", "a=b"), ("x-answer", "yes")],
                    format!("{seen}|cookie={cookie}|csrf={csrf}|{body}"),
                )
            }),
        )
        .route(
            "/ok/away",
            get(|| async { (StatusCode::FOUND, [("location", "/secret")], "") }),
        )
        .route("/secret", get(|| async { "should not be reached" }))
        .route("/ok/big", get(|| async { "x".repeat(3 * 1024 * 1024) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    port
}

#[tokio::test]
async fn nx_http_calls_only_what_the_operator_allows() {
    let port = elsewhere().await;
    let site = site_with_outbound(&[format!("http://127.0.0.1:{port}/ok")]).await;
    let _olga = lab(&site).await;
    let http = format!("{NX}/http");
    let mut bob = Browser::of(&site, "bob").await;
    let mut bob_js = bob.htmx(&site, None).await;
    let ask = |url: String, extra: &str| {
        format!(r#"{{"method": "POST", "url": "{url}", "body": "hello"{extra}}}"#)
    };

    // A viewer's script calls an allowed address; the answer is the other
    // server's, without its cookie, and nothing of the session went along.
    let echo = format!("http://127.0.0.1:{port}/ok/echo");
    let answer = bob_js
        .json(
            &site,
            Method::POST,
            &http,
            &ask(echo.clone(), r#", "headers": {"X-Seen": "from a script"}"#),
        )
        .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let json: serde_json::Value = serde_json::from_str(&answer.body).unwrap();
    assert_eq!(json["status"], 200);
    assert_eq!(json["body"], "from a script|cookie=false|csrf=false|hello");
    assert_eq!(json["headers"]["x-answer"], "yes");
    assert!(json["headers"].get("set-cookie").is_none(), "{json}");

    // A redirect is the answer; it is not followed.
    let away = bob_js
        .json(
            &site,
            Method::POST,
            &http,
            &format!(r#"{{"url": "http://127.0.0.1:{port}/ok/away"}}"#),
        )
        .await;
    let json: serde_json::Value = serde_json::from_str(&away.body).unwrap();
    assert_eq!(json["status"], 302, "{json}");
    assert_eq!(json["body"], "");

    // More than the limit is refused.
    let big = bob_js
        .json(
            &site,
            Method::POST,
            &http,
            &format!(r#"{{"url": "http://127.0.0.1:{port}/ok/big"}}"#),
        )
        .await;
    assert_eq!(big.status, StatusCode::PAYLOAD_TOO_LARGE, "{}", big.body);
    assert!(big.body.contains("script.http_too_large"), "{}", big.body);

    // Outside what is allowed, refused before anything is sent.
    for url in [
        format!("http://127.0.0.1:{port}/secret"),
        format!("http://127.0.0.1:{port}/okay"),
        format!("http://localhost:{port}/ok/echo"),
        format!("http://x@127.0.0.1:{port}/ok/echo"),
        "https://example.org/".to_string(),
    ] {
        let refused = bob_js
            .json(&site, Method::POST, &http, &ask(url.clone(), ""))
            .await;
        assert_eq!(
            refused.status,
            StatusCode::FORBIDDEN,
            "{url}: {}",
            refused.body
        );
        assert!(
            refused.body.contains("script.http_not_allowed"),
            "{}",
            refused.body
        );
    }
    // A header of the connection, an unknown method, no address: not a request.
    for body in [
        ask(echo.clone(), r#", "headers": {"Host": "elsewhere"}"#),
        ask(echo.clone(), r#", "headers": {"Cookie": "a=b"}"#),
        format!(r#"{{"method": "TRACE", "url": "{echo}"}}"#),
        r#"{"method": "GET"}"#.to_string(),
        "not json".to_string(),
    ] {
        let refused = bob_js.json(&site, Method::POST, &http, &body).await;
        assert_eq!(
            refused.status,
            StatusCode::BAD_REQUEST,
            "{body}: {}",
            refused.body
        );
    }

    // Without the CSRF token, without a session, outside the workspace: no.
    let forged = bob
        .json(&site, Method::POST, &http, &ask(echo.clone(), ""))
        .await;
    assert_eq!(forged.status, StatusCode::FORBIDDEN, "{}", forged.body);
    assert!(!forged.body.contains("cookie="), "{}", forged.body);
    let mut nobody = Browser::default();
    let anonymous = nobody
        .json(&site, Method::POST, &http, &ask(echo.clone(), ""))
        .await;
    assert!(
        matches!(
            anonymous.status,
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
        ),
        "{}",
        anonymous.status
    );
    let mut carol = Browser::of(&site, "carol").await;
    let mut carol_js = carol.htmx(&site, None).await;
    let stranger = carol_js
        .json(&site, Method::POST, &http, &ask(echo.clone(), ""))
        .await;
    assert_eq!(stranger.status, StatusCode::NOT_FOUND, "{}", stranger.body);
    let elsewhere = bob_js
        .json(
            &site,
            Method::POST,
            "/_nx/w/4/a/nowhere/http",
            &ask(echo, ""),
        )
        .await;
    assert_eq!(
        elsewhere.status,
        StatusCode::NOT_FOUND,
        "{}",
        elsewhere.body
    );
}

#[tokio::test]
async fn nx_http_calls_nothing_when_nothing_is_allowed() {
    let site = site().await;
    let _olga = lab(&site).await;
    let mut alice = Browser::of(&site, "alice").await;
    let mut alice_js = alice.htmx(&site, None).await;
    let refused = alice_js
        .json(
            &site,
            Method::POST,
            &format!("{NX}/http"),
            r#"{"url": "https://example.org/"}"#,
        )
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    assert!(
        refused.body.contains("script.http_not_allowed"),
        "{}",
        refused.body
    );
}
