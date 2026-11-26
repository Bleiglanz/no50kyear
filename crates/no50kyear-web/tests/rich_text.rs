// SPDX-License-Identifier: MIT OR Apache-2.0

//! Rich text through the router, against PostgreSQL (plan 3.4): HTML is
//! cleaned on every way in — the record form, the REST API, a type change
//! — shown cleaned, read as words in a cell and by the search.
//!
//! The workspace (id 4) is created through the pages by Olga. Bob is viewer.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{Value, json};

const TABLE: &str = "/w/4/a/lab/t/notes";
const RECORDS: &str = "/api/v1/workspace/4/modules/lab/tables/notes/records";

const DIRTY: &str = "<p onclick=\"steal()\">Hello <b>world</b> &amp; more</p>\
     <script>alert('x')</script><img src=x onerror=\"steal()\">\
     <a href=\"javascript:steal()\">bad</a> <a href=\"https://example.org\">good</a>";
const CLEAN: &str = "<p>Hello <b>world</b> &amp; more</p>\
     <a rel=\"noopener noreferrer nofollow\">bad</a> \
     <a href=\"https://example.org\" rel=\"noopener noreferrer nofollow\">good</a>";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Notes").await;
    for field in [
        "name=Title&type=text",
        "name=Body&type=rich_text",
        "name=Plain&type=text",
    ] {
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

/// The stored HTML of record `id`, read as the table's administrator.
async fn stored(site: &Site, olga: &mut Browser, id: i64) -> String {
    let form = olga.get(site, &format!("{TABLE}/v/all/r/{id}")).await;
    let body = &form.body;
    let at = body
        .find("<textarea class=\"nx-rich-source\" name=\"f.body\"")
        .expect("the rich text control");
    let text = &body[at..];
    let from = text.find('>').unwrap() + 1;
    let to = text.find("</textarea>").unwrap();
    text[from..to]
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
}

#[tokio::test]
async fn rich_text_is_cleaned_on_every_way_in_and_shown_as_words_in_a_cell() {
    let site = site().await;
    let mut olga = lab(&site).await;

    // Through the record form: what is not on the list is gone.
    let made = olga
        .post(
            &site,
            &format!("{TABLE}/records?view=all"),
            &format!(
                "_form=1&back=&f.title=Greeting&f.body={}",
                urlencoding(DIRTY)
            ),
        )
        .await;
    assert!(made.status.is_success(), "{}", made.body);
    assert_eq!(stored(&site, &mut olga, 1).await, CLEAN);
    // Markup without words is no value.
    let made = olga
        .post(
            &site,
            &format!("{TABLE}/records?view=all"),
            "_form=1&back=&f.title=Empty&f.body=%3Cp%3E%3Cbr%3E%3C%2Fp%3E",
        )
        .await;
    assert!(made.status.is_success(), "{}", made.body);
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.field WHERE internal_name = 'body' AND type = 'rich_text'")
            .await,
        1
    );

    // The form has the editor over the HTML; the page has nothing of what was taken out.
    let mut olga_page = Browser::of(&site, "olga").await;
    let form = olga_page.get(&site, &format!("{TABLE}/v/all/r/1")).await;
    assert!(
        form.body
            .contains("<div class=\"nx-rich-area\" contenteditable=\"true\""),
        "{}",
        form.body
    );
    assert!(form.body.contains("<p>Hello <b>world</b> &amp; more</p>"));
    for gone in ["steal()", "alert('x')", "onerror", "javascript:"] {
        assert!(!form.body.contains(gone), "{gone}: {}", form.body);
    }
    assert!(form.body.contains("js/rich."));

    // The grid shows the words, not the tags, and the cell is edited in the form.
    let grid = olga_page.get(&site, &format!("{TABLE}/v/all")).await;
    assert!(
        grid.body
            .contains("data-kind=\"other\" data-ro>Hello world &amp; more bad good</td>"),
        "{}",
        grid.body
    );

    // Someone who only reads sees the text formatted, cleaned once more.
    let mut bob = Browser::of(&site, "bob").await;
    let form = bob.get(&site, &format!("{TABLE}/v/all/r/1")).await;
    assert!(
        form.body
            .contains("<div class=\"nx-rich-view\"><p>Hello <b>world</b> &amp; more</p>"),
        "{}",
        form.body
    );
    assert!(!form.body.contains("contenteditable"));

    // The search reads the words: "world" finds it, a tag or an attribute does not.
    for (q, found) in [
        ("world", true),
        ("Hello+more", true),
        ("onclick", false),
        ("href", false),
        ("noopener", false),
    ] {
        let page = olga_page.get(&site, &format!("{TABLE}/v/all?q={q}")).await;
        assert_eq!(
            page.body.contains("data-id=\"1\""),
            found,
            "{q}: {}",
            page.body
        );
    }

    // Through the REST API: cleaned the same way.
    let made = olga
        .post(
            &site,
            "/w/4/settings/api-keys",
            "name=Writer&base_role=editor",
        )
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let at = made.body.find("id=\"nx-api-key\"").unwrap();
    let rest = &made.body[at..];
    let from = rest.find("<code>").unwrap() + 6;
    let secret = &rest[from..from + rest[from..].find('<').unwrap()];
    let mut writer = Browser::default().with("authorization", &format!("Bearer {secret}"));
    let answer = writer
        .json(
            &site,
            Method::POST,
            RECORDS,
            &json!({ "fields": { "title": "By key", "body": DIRTY } }).to_string(),
        )
        .await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    let read: Value = serde_json::from_str(&answer.body).unwrap();
    assert_eq!(read["fields"]["body"], json!(CLEAN));

    // A field with records becomes rich text, or stops being it, only while
    // the table is empty: plain text would be read as markup.
    for (field, ty) in [("plain", "rich_text"), ("body", "text")] {
        olga.post(
            &site,
            &format!("{TABLE}/records?view=all"),
            "_form=1&back=&f.title=x&f.plain=a+%3C+b",
        )
        .await;
        let name = if field == "plain" { "Plain" } else { "Body" };
        let refused = olga
            .patch(
                &site,
                &format!("{TABLE}/fields/{field}"),
                &format!("name={name}&internal_name={field}&type={ty}"),
            )
            .await;
        assert_eq!(
            refused.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{field}: {}",
            refused.body
        );
    }
}

/// Percent-encoding for a form body.
fn urlencoding(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}
