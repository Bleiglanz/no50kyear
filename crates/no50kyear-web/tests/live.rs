// SPDX-License-Identifier: MIT OR Apache-2.0

//! Live updates through the router, against PostgreSQL (plan 3.1): the
//! history trigger announces a change, the listener hands it to the hub,
//! the stream of a page tells it — ids only — and the page fetches the row
//! as its visitor.
//!
//! The workspace (id 4) is created through the pages by Olga. Bob is
//! viewer; Carol is no member.

mod common;

use axum::body::Body;
use axum::http::header::{CONTENT_TYPE, COOKIE};
use axum::http::{Request, StatusCode};
use common::*;
use futures_util::StreamExt;
use std::time::Duration;
use tower::ServiceExt;

const TABLE: &str = "/w/4/a/lab/t/items";
const VIEW: &str = "/w/4/a/lab/t/items/v/all";
const EVENTS: &str = "/w/4/events?app=lab&table=items";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    for table in ["Items", "Parts"] {
        olga.post(site, "/w/4/a/lab/tables", &format!("name={table}"))
            .await;
        let fields = format!("/w/4/a/lab/t/{}/fields", table.to_lowercase());
        olga.post(site, &fields, "name=Name&type=text").await;
    }
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    site.t
        .owner_sql(
            "INSERT INTO meta.membership SELECT 4, id, 'viewer' FROM meta.usr \
             WHERE email = 'bob@example.org'",
        )
        .await;
    olga
}

/// An open stream: what the server has sent and not been read yet.
struct Stream {
    body: axum::body::BodyDataStream,
    buffer: String,
}

impl Stream {
    async fn open(site: &Site, who: &Browser, address: &str) -> Result<Stream, StatusCode> {
        let request = Request::get(address)
            .header(COOKIE, who.cookie_header())
            .body(Body::empty())
            .unwrap();
        let response = site.app.clone().oneshot(request).await.unwrap();
        if response.status() != StatusCode::OK {
            return Err(response.status());
        }
        assert_eq!(response.headers()[CONTENT_TYPE], "text/event-stream");
        assert_eq!(response.headers()["x-accel-buffering"], "no");
        let mut stream = Stream {
            body: response.into_body().into_data_stream(),
            buffer: String::new(),
        };
        // A stream that says where it stood is greeted too, at once, but
        // without a position: it keeps its own.
        if address.contains("last=") {
            let greeting = stream.next().await.unwrap();
            assert_eq!(line(&greeting, "event"), "open", "{greeting}");
            assert!(!greeting.contains("\nid:"), "{greeting}");
        }
        Ok(stream)
    }

    /// The next event (not a keep-alive comment), or nothing within a moment.
    async fn next(&mut self) -> Option<String> {
        loop {
            if let Some(end) = self.buffer.find("\n\n") {
                let event: String = self.buffer.drain(..end + 2).collect();
                if event.starts_with(':') {
                    continue;
                }
                return Some(event);
            }
            let chunk = tokio::time::timeout(Duration::from_millis(1500), self.body.next())
                .await
                .ok()??
                .unwrap();
            self.buffer.push_str(std::str::from_utf8(&chunk).unwrap());
        }
    }
}

fn line<'a>(event: &'a str, name: &str) -> &'a str {
    event
        .lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix(": "))
        .unwrap_or_else(|| panic!("no {name} in {event}"))
}

#[tokio::test]
async fn a_page_is_told_which_records_of_its_table_changed_and_what_it_missed() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let listener = no50kyear_web::live::listen(site.live.clone(), &site.t.db.app)
        .await
        .unwrap();
    let bob = Browser::of(&site, "bob").await;

    // Not for who is no member, and not for a table that is not there.
    let carol = Browser::of(&site, "carol").await;
    assert_eq!(
        Stream::open(&site, &carol, EVENTS).await.err(),
        Some(StatusCode::NOT_FOUND)
    );
    assert_eq!(
        Stream::open(&site, &bob, "/w/4/events?app=lab&table=nothing")
            .await
            .err(),
        Some(StatusCode::NOT_FOUND)
    );

    let mut stream = Stream::open(&site, &bob, EVENTS).await.unwrap();
    let opened = stream.next().await.unwrap();
    assert_eq!(line(&opened, "event"), "open", "{opened}");
    assert_eq!(line(&opened, "retry"), "2000");

    // A record is made, changed and deleted; another table's record is not this page's business.
    let made = olga
        .post(
            &site,
            &format!("{TABLE}/records?view=all"),
            "_form=1&back=&f.name=Bolt",
        )
        .await;
    assert!(
        made.status.is_success() || made.status.is_redirection(),
        "{}",
        made.body
    );
    let event = stream.next().await.unwrap();
    assert_eq!(line(&event, "event"), "record", "{event}");
    assert_eq!(line(&event, "data"), "1:insert:1");
    let after_insert = line(&event, "id").to_string();

    olga.post(
        &site,
        "/w/4/a/lab/t/parts/records?view=all",
        "_form=1&back=&f.name=Pin",
    )
    .await;
    let saved = olga
        .patch(
            &site,
            &format!("{TABLE}/r/1"),
            "_form=1&back=&rev=1&f.name=Hex+bolt",
        )
        .await;
    assert!(saved.status.is_success(), "{}", saved.body);
    let event = stream.next().await.unwrap();
    assert_eq!(line(&event, "data"), "1:update:2", "{event}");

    // A save that changes nothing writes no history and tells nobody.
    olga.patch(
        &site,
        &format!("{TABLE}/r/1"),
        "_form=1&back=&rev=2&f.name=Hex+bolt",
    )
    .await;
    assert_eq!(stream.next().await, None);

    // What is told is ids; the row is fetched, as the visitor.
    let mut bob_page = Browser::of(&site, "bob").await;
    let row = bob_page.get(&site, &format!("{VIEW}/row/1")).await;
    assert_eq!(row.status, StatusCode::OK, "{}", row.body);
    assert!(
        row.body.starts_with("<tr id=\"r1\"")
            && row.body.contains("data-rev=\"2\"")
            && row.body.contains("Hex bolt"),
        "{}",
        row.body
    );
    assert_eq!(
        carol_get(&site, &format!("{VIEW}/row/1")).await,
        StatusCode::NOT_FOUND
    );

    let deleted = olga.delete(&site, &format!("{TABLE}/r/1")).await;
    assert!(deleted.status.is_success(), "{}", deleted.body);
    let event = stream.next().await.unwrap();
    assert_eq!(line(&event, "data"), "1:delete:0", "{event}");
    let gone = bob_page.get(&site, &format!("{VIEW}/row/1")).await;
    assert_eq!((gone.status, gone.body.as_str()), (StatusCode::OK, ""));

    // A stream that comes back gets what it missed, once.
    let mut back = Stream::open(&site, &bob, &format!("{EVENTS}&last={after_insert}"))
        .await
        .unwrap();
    assert_eq!(line(&back.next().await.unwrap(), "data"), "1:update:2");
    assert_eq!(line(&back.next().await.unwrap(), "data"), "1:delete:0");
    assert_eq!(back.next().await, None);
    // One that stood somewhere this server does not know is told to look again.
    let mut lost = Stream::open(&site, &bob, &format!("{EVENTS}&last=7-7"))
        .await
        .unwrap();
    assert_eq!(line(&lost.next().await.unwrap(), "event"), "refresh");
    // So is every open stream when announcements were lost.
    site.live.lost();
    assert_eq!(line(&stream.next().await.unwrap(), "event"), "refresh");

    // A server that stops ends the streams.
    site.live.close();
    assert!(stream.body.next().await.is_none());
    listener.abort();
}

async fn carol_get(site: &Site, path: &str) -> StatusCode {
    Browser::of(site, "carol")
        .await
        .get(site, path)
        .await
        .status
}

#[tokio::test]
async fn the_grid_and_the_form_of_a_record_say_where_their_changes_are_told() {
    let site = site().await;
    let mut olga = lab(&site).await;
    olga.post(
        &site,
        &format!("{TABLE}/records?view=all"),
        "_form=1&back=&f.name=Bolt",
    )
    .await;
    let mut bob = Browser::of(&site, "bob").await;
    let page = bob.get(&site, VIEW).await;
    assert_eq!(page.status, StatusCode::OK);
    for part in [
        "data-live=\"/w/4/events?app=lab&amp;table=items&amp;last=",
        "data-row=\"/w/4/a/lab/t/items/v/all/row/{id}",
        "<p class=\"nx-note\" id=\"nx-live-stale\" role=\"status\" hidden>",
        "js/live.",
    ] {
        assert!(page.body.contains(part), "{part}: {}", page.body);
    }
    // The page says where the changes stood when it was made: what happens
    // before its stream is open is told when it opens.
    let listener = no50kyear_web::live::listen(site.live.clone(), &site.t.db.app)
        .await
        .unwrap();
    let from = page.body.split("data-live=\"").nth(1).unwrap();
    let from = from[..from.find('"').unwrap()].replace("&amp;", "&");
    olga.patch(
        &site,
        &format!("{TABLE}/r/1"),
        "_form=1&back=&rev=1&f.name=Nut",
    )
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut stream = Stream::open(&site, &bob, &from).await.unwrap();
    let event = stream.next().await.unwrap();
    assert_eq!(line(&event, "data"), "1:update:2", "{event}");
    listener.abort();
    // The form of a record, also one that only shows it, knows its revision.
    let form = bob.get(&site, &format!("{VIEW}/r/1")).await;
    assert!(
        form.body.contains(
            "id=\"nx-live-record\" role=\"status\" hidden data-record=\"1\" data-rev=\"2\""
        ),
        "{}",
        form.body
    );
}

/// A page of components watches several tables in one stream; each event
/// names its table, and every table must be one the visitor may open.
#[tokio::test]
async fn a_page_watches_the_tables_of_its_components_in_one_stream() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let _listener = no50kyear_web::live::listen(site.live.clone(), &site.t.db.app)
        .await
        .unwrap();
    let bob = Browser::of(&site, "bob").await;
    assert_eq!(
        Stream::open(&site, &bob, "/w/4/events?app=lab&tables=items,nothing")
            .await
            .err(),
        Some(StatusCode::NOT_FOUND)
    );
    assert_eq!(
        Stream::open(&site, &bob, "/w/4/events?app=lab").await.err(),
        Some(StatusCode::BAD_REQUEST)
    );
    let mut stream = Stream::open(&site, &bob, "/w/4/events?app=lab&tables=items,parts")
        .await
        .unwrap();
    assert_eq!(line(&stream.next().await.unwrap(), "event"), "open");
    for table in ["parts", "items"] {
        olga.post(
            &site,
            &format!("/w/4/a/lab/t/{table}/records?view=all"),
            "_form=1&back=&f.name=Pin",
        )
        .await;
        let event = stream.next().await.unwrap();
        assert_eq!(
            line(&event, "data"),
            format!("1:insert:1:{table}"),
            "{event}"
        );
    }
}
