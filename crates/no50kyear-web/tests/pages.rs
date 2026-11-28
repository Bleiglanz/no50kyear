// SPDX-License-Identifier: MIT OR Apache-2.0

//! Pages of an app (plan 5.4) through the router, against PostgreSQL: an
//! administrator makes a page and arranges its components on the canvas;
//! members see it with every component that reads records as a fragment
//! of its own, filtered by the page's parameters and read as them; who may
//! not open the page, or is no member, finds nothing.
//!
//! The workspace (id 4) is created through the pages by Olga. Alice is
//! editor, Bob viewer; Carol is not a member.

mod common;

use axum::http::StatusCode;
use common::*;

const APP: &str = "/w/4/a/lab";
const TABLE: &str = "/w/4/a/lab/t/items";
const PAGE: &str = "/w/4/a/lab/pages/stock";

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
    for (name, stock) in [("Bolt", 5), ("Nut", 2), ("Washer", 0)] {
        olga.post(
            site,
            &format!("{TABLE}/records?view=all"),
            &format!("_form=1&back=&f.name={name}&f.stock={stock}&f.secret=x"),
        )
        .await;
    }
    olga
}

async fn component_id(site: &Site, kind: &str) -> i64 {
    site.t
        .count(&format!(
            "SELECT max(id) FROM meta.component WHERE kind = '{kind}'"
        ))
        .await
}

#[tokio::test]
async fn a_page_is_arranged_by_an_administrator_and_shows_each_member_what_they_may_read() {
    let site = site().await;
    let mut olga = lab(&site).await;

    // A new page leads to its canvas.
    let made = olga
        .post(&site, &format!("{APP}/pages"), "name=Stock")
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    assert_eq!(made.header("hx-redirect"), format!("{PAGE}/edit"));
    let app = olga.get(&site, APP).await;
    assert!(
        app.body.contains(&format!("href=\"{PAGE}\"")),
        "{}",
        app.body
    );

    // Components from the palette; each answer is the canvas.
    for kind in ["metric", "view", "input", "tabs", "text"] {
        let canvas = olga
            .post(
                &site,
                &format!("{PAGE}/components"),
                &format!("kind={kind}"),
            )
            .await;
        assert_eq!(canvas.status, StatusCode::OK, "{kind}: {}", canvas.body);
        assert!(canvas.body.contains("id=\"nx-canvas\""), "{}", canvas.body);
        assert!(canvas.body.contains(&format!("data-kind=\"{kind}\"")));
    }
    let unknown = olga
        .post(&site, &format!("{PAGE}/components"), "kind=gadget")
        .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);
    let (metric, view, input, tabs, text) = (
        component_id(&site, "metric").await,
        component_id(&site, "view").await,
        component_id(&site, "input").await,
        component_id(&site, "tabs").await,
        component_id(&site, "text").await,
    );

    // Settings in the panel, checked when they are saved.
    let form = olga.get(&site, &format!("{PAGE}/c/{view}/settings")).await;
    assert!(form.body.contains("name=\"source\""), "{}", form.body);
    let wrong = olga
        .put(
            &site,
            &format!("{PAGE}/c/{view}"),
            "rev=1&source=items/nothing&rows=5",
        )
        .await;
    assert_eq!(
        wrong.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        wrong.body
    );
    assert!(
        wrong.body.contains("Choose a view of the table."),
        "{}",
        wrong.body
    );
    for (id, form) in [
        (
            view,
            "rev=1&width=8&source=items/all&rows=10&filter_field_0=name&filter_test_0=contains&filter_param_0=q".to_string(),
        ),
        (metric, "rev=1&width=4&source=items/&measure=sum:stock".to_string()),
        (input, "rev=1&width=12&label=Search&param=q&offer=".to_string()),
        (tabs, "rev=1&width=12&sections=First%0ASecond".to_string()),
        (text, "rev=1&width=12&text=Stock%20today&style=heading".to_string()),
    ] {
        let saved = olga.put(&site, &format!("{PAGE}/c/{id}"), &form).await;
        assert_eq!(saved.status, StatusCode::NO_CONTENT, "{form}: {}", saved.body);
    }
    assert_eq!(
        site.t
            .count(&format!(
                "SELECT width::bigint FROM meta.component WHERE id = {view}"
            ))
            .await,
        8
    );

    // Dragged into the second tab, then made narrower.
    let placed = olga
        .patch(
            &site,
            &format!("{PAGE}/c/{text}/place"),
            &format!("parent={tabs}&slot=1&index=0"),
        )
        .await;
    assert_eq!(placed.status, StatusCode::OK, "{}", placed.body);
    let into_itself = olga
        .patch(
            &site,
            &format!("{PAGE}/c/{tabs}/place"),
            &format!("parent={tabs}&slot=0&index=0"),
        )
        .await;
    assert_eq!(into_itself.status, StatusCode::BAD_REQUEST);
    let narrower = olga
        .patch(&site, &format!("{PAGE}/c/{metric}/width"), "width=3")
        .await;
    assert_eq!(narrower.status, StatusCode::OK);
    assert!(narrower.body.contains("nx-w-3"), "{}", narrower.body);
    assert_eq!(
        site.t
            .count(&format!(
                "SELECT parent_id FROM meta.component WHERE id = {text} AND slot = 1"
            ))
            .await,
        tabs
    );

    // An editor sees the page, not the canvas, and changes nothing.
    let mut alice = Browser::of(&site, "alice").await;
    let page = alice.get(&site, PAGE).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains(&format!("hx-get=\"{PAGE}/c/{metric}\"")),
        "{}",
        page.body
    );
    assert!(
        page.body
            .contains("data-live=\"/w/4/events?app=lab&amp;tables=items&amp;last="),
        "{}",
        page.body
    );
    assert!(!page.body.contains("nx-canvas"));
    assert!(
        !page.body.contains("Stock today"),
        "the second tab is closed"
    );
    let second = alice.get(&site, &format!("{PAGE}?_tab{tabs}=1")).await;
    assert!(second.body.contains("Stock today"), "{}", second.body);
    assert_eq!(
        alice.get(&site, &format!("{PAGE}/edit")).await.status,
        StatusCode::FORBIDDEN
    );
    let mut alice_htmx = alice.htmx(&site, None).await;
    let refused = alice_htmx
        .patch(&site, &format!("{PAGE}/c/{metric}/width"), "width=6")
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);

    // The metric: the sum of every record; the view: as the page's parameter filters.
    let sum = alice.get(&site, &format!("{PAGE}/c/{metric}")).await;
    assert!(sum.body.contains("nx-metric-value\">7<"), "{}", sum.body);
    let all = alice.get(&site, &format!("{PAGE}/c/{view}")).await;
    assert!(
        all.body.contains("Bolt") && all.body.contains("Washer"),
        "{}",
        all.body
    );
    assert!(!all.body.contains("Secret"), "a field Alice may not read");
    let some = alice.get(&site, &format!("{PAGE}/c/{view}?q=bo")).await;
    assert!(
        some.body.contains("Bolt") && !some.body.contains("Washer"),
        "{}",
        some.body
    );
    // The input keeps the value and the other parameters.
    let searched = alice.get(&site, &format!("{PAGE}?q=bo&_tab{tabs}=1")).await;
    assert!(
        searched.body.contains("name=\"q\" value=\"bo\""),
        "{}",
        searched.body
    );
    assert!(
        searched
            .body
            .contains(&format!("hx-get=\"{PAGE}/c/{view}?q=bo&amp;_tab{tabs}=1\"")),
        "{}",
        searched.body
    );

    // A page for administrators only: the others find nothing, not even in the list.
    let rev = site
        .t
        .count("SELECT rev FROM meta.page WHERE internal_name = 'stock'")
        .await;
    let limited = olga
        .put(
            &site,
            PAGE,
            &format!("rev={rev}&name=Stock&internal_name=stock&roles_limit=1"),
        )
        .await;
    assert_eq!(limited.status, StatusCode::NO_CONTENT, "{}", limited.body);
    let mut bob = Browser::of(&site, "bob").await;
    assert_eq!(bob.get(&site, PAGE).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        bob.get(&site, &format!("{PAGE}/c/{metric}")).await.status,
        StatusCode::NOT_FOUND
    );
    assert!(!bob.get(&site, APP).await.body.contains(PAGE));
    assert_eq!(olga.get(&site, PAGE).await.status, StatusCode::OK);
    // Someone of another workspace finds nothing either.
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(carol.get(&site, PAGE).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        carol.get(&site, &format!("{PAGE}/c/{metric}")).await.status,
        StatusCode::NOT_FOUND
    );

    // A component whose view is gone says so; the page stays.
    site.t
        .owner_sql(&format!(
            "UPDATE meta.component SET def = '{{\"v\": 1, \"table\": \"items\", \"view\": \"gone\"}}' WHERE id = {view}"
        ))
        .await;
    let gone = olga.get(&site, &format!("{PAGE}/c/{view}")).await;
    assert_eq!(gone.status, StatusCode::OK);
    assert!(gone.body.contains("nx-component-problem"), "{}", gone.body);

    // Removing the page takes its components along.
    let removed = olga.delete(&site, PAGE).await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT, "{}", removed.body);
    assert_eq!(site.t.count("SELECT count(*) FROM meta.component").await, 0);
}
