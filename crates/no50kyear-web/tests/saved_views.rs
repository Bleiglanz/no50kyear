// SPDX-License-Identifier: MIT OR Apache-2.0

//! Saved views through the router, against PostgreSQL: several sort keys,
//! groups that open and close, the footer, the settings of a view, new
//! views, and the filter builder.
//!
//! The workspace (id 4, app `lab`, table `items`) is created through the
//! pages by Olga, its administrator. Alice is editor, Carol not a member.

mod common;

use axum::http::StatusCode;
use axum::http::header::LOCATION;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::*;
use no50kyear_catalog::testing::scalar_text;

const TABLE: &str = "/w/4/a/lab/t/items";
const VIEW: &str = "/w/4/a/lab/t/items/v/all";

fn hx_redirect(answer: &Answer) -> &str {
    answer.header("hx-redirect")
}

/// Olga's browser, sending like htmx. Items: name, stock, kind (A, B), since.
async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut like_htmx = olga.htmx(site, None).await;
    like_htmx
        .post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    like_htmx.post(site, "/w/4/apps", "name=Lab").await;
    like_htmx
        .post(site, "/w/4/a/lab/tables", "name=Items")
        .await;
    for (name, ty) in [
        ("Name", "text"),
        ("Stock", "number"),
        ("Kind", "choice"),
        ("Since", "date"),
    ] {
        like_htmx
            .post(
                site,
                &format!("{TABLE}/fields"),
                &format!("name={name}&type={ty}"),
            )
            .await;
    }
    let saved = like_htmx
        .patch(
            site,
            &format!("{TABLE}/fields/kind"),
            "name=Kind&internal_name=kind&type=choice&o.0.label=A&o.1.label=B",
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    for (name, stock, kind, since) in [
        ("Bolt", "5", "A", "2026-03-02"),
        ("Nut", "5", "B", ""),
        ("Washer", "", "A", "2026-03-01"),
        ("Screw", "7", "", "2026-03-01"),
        ("Rivet", "12", "B", "2026-03-03"),
    ] {
        let made = like_htmx
            .post(
                site,
                &format!("{TABLE}/records?view=all"),
                &format!(
                    "_form=1&back=&f.name={name}&f.stock={stock}&f.kind={kind}&f.since={since}"
                ),
            )
            .await;
        assert_eq!(made.status, StatusCode::NO_CONTENT, "{name}: {}", made.body);
    }
    site.t
        .owner_sql(
            "INSERT INTO meta.membership SELECT 4, id, 'editor' FROM meta.usr WHERE email = 'alice@example.org'",
        )
        .await;
    like_htmx
}

/// The names of the records a page shows, in its order.
fn names(body: &str) -> String {
    body.match_indices("<td data-f=\"name\" data-kind=\"text\">")
        .map(|(at, found)| {
            let rest = &body[at + found.len()..];
            rest[..rest.find('<').unwrap()].to_string()
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn encoded(expr: serde_json::Value) -> String {
    URL_SAFE_NO_PAD.encode(expr.to_string())
}

#[tokio::test]
async fn a_view_orders_groups_and_sums_and_is_saved_with_what_it_shows() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let mut plain = Browser::of(&site, "olga").await;

    // The views of the table above the grid; the settings for the administrator.
    let page = plain.get(&site, VIEW).await;
    assert!(page.body.contains(
        "<nav class=\"nx-views\" aria-label=\"Views\"><a href=\"/w/4/a/lab/t/items/v/all\" aria-current=\"page\">Items</a>"
    ), "{}", page.body);
    assert!(
        page.body
            .contains("class=\"nx-view-settings\" href=\"/w/4/a/lab/t/items/v/all?settings=1\"")
    );
    assert_eq!(names(&page.body), "Bolt,Nut,Washer,Screw,Rivet");

    // Two keys: stock ascending, then name descending; no stock comes last.
    let page = plain.get(&site, &format!("{VIEW}?sort=stock,-name")).await;
    assert_eq!(names(&page.body), "Nut,Bolt,Screw,Rivet,Washer");
    assert!(page.body.contains("Stock ▲<sup>1</sup>"), "{}", page.body);
    assert!(page.body.contains("Name ▼<sup>2</sup>"));
    // A click on a column makes it the one key.
    assert!(
        page.body
            .contains("href=\"/w/4/a/lab/t/items/v/all?sort=since\"")
    );

    // Grouped by kind: the heads with their numbers, no rows yet.
    let page = plain.get(&site, &format!("{VIEW}?group=kind")).await;
    assert_eq!(names(&page.body), "");
    let heads: Vec<&str> = page
        .body
        .match_indices("<span class=\"nx-group-field\">Kind: </span>")
        .map(|(at, found)| {
            let rest = &page.body[at + found.len()..];
            &rest[..rest.find("</span>").unwrap()]
        })
        .collect();
    assert_eq!(
        heads,
        [
            "A</a> <span class=\"nx-group-count\">2 records",
            "B</a> <span class=\"nx-group-count\">2 records",
            "(empty)</a> <span class=\"nx-group-count\">1 record"
        ]
    );
    // A group opens: its head and its rows; and closes again.
    let toggle = {
        let at = page.body.find("class=\"nx-group-toggle\" href=\"").unwrap();
        let rest = &page.body[at + 30..];
        rest[..rest.find('"').unwrap()].replace("&amp;", "&")
    };
    assert!(
        toggle.starts_with("/w/4/a/lab/t/items/v/all/rows?group=kind&in="),
        "{toggle}"
    );
    let open = olga.get(&site, &toggle).await;
    assert_eq!(open.status, StatusCode::OK);
    assert!(
        open.body
            .starts_with("<tbody class=\"nx-group-body\" id=\"g-"),
        "{}",
        open.body
    );
    assert!(open.body.contains("data-open"));
    assert!(open.body.contains("aria-expanded=\"true\""));
    assert_eq!(names(&open.body), "Bolt,Washer");
    assert!(open.body.contains("&amp;fold=1"));
    let closed = olga.get(&site, &format!("{toggle}&fold=1")).await;
    assert_eq!(names(&closed.body), "");
    assert!(closed.body.contains("aria-expanded=\"false\""));
    // Together with an order and a filter.
    let small = encoded(
        serde_json::json!({"op": "le", "left": {"op": "field", "name": "stock"},
        "right": {"op": "lit", "type": "number", "value": "7"}}),
    );
    let page = plain
        .get(&site, &format!("{VIEW}?group=kind&filter={small}"))
        .await;
    assert!(
        page.body
            .contains("B</a> <span class=\"nx-group-count\">1 record"),
        "{}",
        page.body
    );
    // What cannot be grouped by says so.
    let refused = plain.get(&site, &format!("{VIEW}?group=nothing")).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);

    // The settings, filled with what is on the screen.
    let mut panel = olga.clone().with("hx-target", "nx-panel");
    let shown = format!("{VIEW}?sort=stock,-name&filter={small}&group=kind&settings=1");
    let form = panel.get(&site, &shown).await;
    assert_eq!(form.status, StatusCode::OK);
    assert!(
        form.body
            .starts_with("<section class=\"nx-panel-body\" id=\"nx-view-settings\">"),
        "{}",
        &form.body[..120]
    );
    assert!(form.body.contains("hx-put=\"/w/4/a/lab/t/items/v/all\""));
    assert!(form.body.contains("<select name=\"s.0.f\" aria-label=\"Order, key 1\"><option value=\"\"></option><option value=\"name\">Name</option><option value=\"stock\" selected>Stock</option>"), "{}", form.body);
    assert!(
        form.body
            .contains("<input type=\"checkbox\" name=\"s.1.d\" value=\"1\" checked>")
    );
    assert!(
        form.body
            .contains("<option value=\"kind\" selected>Kind</option>")
    );
    assert!(form.body.contains(&format!(
        "<input type=\"hidden\" name=\"filter\" value=\"{small}\">"
    )));
    assert!(form.body.contains("data-filter=\"set\""));
    // A choice can be counted, a number summed; a text has no sum.
    assert!(form.body.contains("<select name=\"a.stock\"><option value=\"\" selected></option><option value=\"count\">Filled</option><option value=\"sum\">Sum</option>"));
    assert!(form.body.contains("<select name=\"a.name\"><option value=\"\" selected></option><option value=\"count\">Filled</option></select>"));

    // Saved: three columns in another order, one with a width; the rest as shown.
    let settings = format!(
        "rev=1&name=Small+stock&internal_name=small&c.name.on=1&c.name.pos=2&c.name.w=240&c.stock.on=1&c.stock.pos=1\
         &c.kind.on=1&c.kind.pos=3&freeze=2&s.0.f=stock&s.1.f=name&s.1.d=1&g.0=kind&a.stock=sum&a.name=count&filter={small}"
    );
    let saved = olga.put(&site, VIEW, &settings).await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert_eq!(hx_redirect(&saved), "/w/4/a/lab/t/items/v/small");
    let small_view = "/w/4/a/lab/t/items/v/small";
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT def::text FROM meta.view WHERE internal_name = 'small'"
        )
        .await,
        "{\"v\": 1, \"sort\": [{\"field\": \"stock\"}, {\"desc\": true, \"field\": \"name\"}], \"group\": [\"kind\"], \
             \"filter\": {\"op\": \"le\", \"left\": {\"op\": \"field\", \"name\": \"stock\"}, \"right\": {\"op\": \"lit\", \"type\": \"number\", \"value\": \"7\"}}, \
             \"freeze\": 2, \"columns\": [\"stock\", {\"field\": \"name\", \"width\": 240}, \"kind\"], \"aggregates\": {\"name\": \"count\", \"stock\": \"sum\"}}"
    );
    // The view as it is saved: grouped, its heads with the sums, a footer to come.
    let page = plain.get(&site, small_view).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("aria-current=\"page\">Small stock</a>"));
    assert!(
        page.body
            .contains("<colgroup><col><col><col width=\"240\"><col></colgroup>"),
        "{}",
        page.body
    );
    assert!(!page.body.contains("data-f=\"since\""));
    // An administrator drags in the head (release 1.3): a hidden form takes
    // the columns in their new order; only they change.
    assert!(
        page.body.contains("<span class=\"nx-col-resize\""),
        "{}",
        page.body
    );
    assert!(page.body.contains("id=\"nx-columns\""));
    assert!(page.body.contains("data-w=\"240\" draggable=\"true\""));
    let rev = site
        .t
        .count("SELECT rev FROM meta.view WHERE internal_name = 'small'")
        .await;
    let dragged = olga
        .post(
            &site,
            &format!("{small_view}/columns"),
            &format!("rev={rev}&c=name%3A300&c=kind&c=stock&back={small_view}"),
        )
        .await;
    assert_eq!(dragged.status, StatusCode::NO_CONTENT, "{}", dragged.body);
    assert_eq!(hx_redirect(&dragged), small_view);
    let def = scalar_text(
        &site.t,
        "SELECT def::text FROM meta.view WHERE internal_name = 'small'",
    )
    .await;
    assert!(
        def.contains("\"columns\": [{\"field\": \"name\", \"width\": 300}, \"kind\", \"stock\"]")
            && def.contains("\"freeze\": 2")
            && def.contains("\"group\": [\"kind\"]"),
        "{def}"
    );
    for (sent, status) in [
        (
            format!("rev={}&c=name&c=nothing", rev + 1),
            StatusCode::BAD_REQUEST,
        ),
        (
            format!("rev={}&c=name%3A5", rev + 1),
            StatusCode::BAD_REQUEST,
        ),
        (
            format!("rev={}&c=name&c=name", rev + 1),
            StatusCode::BAD_REQUEST,
        ),
        (format!("rev={rev}&c=name"), StatusCode::CONFLICT),
    ] {
        let refused = olga
            .post(&site, &format!("{small_view}/columns"), &sent)
            .await;
        assert_eq!(refused.status, status, "{sent}: {}", refused.body);
    }
    // And back, as it was.
    let back = olga
        .post(
            &site,
            &format!("{small_view}/columns"),
            &format!("rev={}&c=stock&c=name%3A240&c=kind", rev + 1),
        )
        .await;
    assert_eq!(back.status, StatusCode::NO_CONTENT, "{}", back.body);
    let page = plain.get(&site, small_view).await;
    // Two columns stay in place when the grid is scrolled sideways.
    assert!(page.body.contains(" data-freeze=\"2\""));
    assert!(
        page.body
            .contains("<span class=\"nx-group-total\" data-f=\"stock\">Sum Stock: 5</span>"),
        "{}",
        page.body
    );
    assert!(
        page.body
            .contains("hx-get=\"/w/4/a/lab/t/items/v/small/footer\" hx-trigger=\"load\"")
    );
    let footer = olga.get(&site, &format!("{small_view}/footer")).await;
    assert_eq!(
        footer.body,
        "<tr class=\"nx-footer\"><td class=\"nx-row-tools\">3 records</td>\
         <td data-f=\"stock\"><span class=\"nx-footer-label\">Sum </span>17</td>\
         <td data-f=\"name\"><span class=\"nx-footer-label\">Filled </span>3</td><td data-f=\"kind\"></td></tr>"
    );
    // Its rows follow its order and its filter; the address can say otherwise.
    let page = plain.get(&site, &format!("{small_view}?group=")).await;
    assert_eq!(names(&page.body), "Nut,Bolt,Screw");
    let page = plain
        .get(&site, &format!("{small_view}?group=&sort=&filter="))
        .await;
    assert_eq!(names(&page.body), "Bolt,Nut,Washer,Screw,Rivet");
    // "Not at all" and "no filter" are said where the view has its own.
    let page = plain
        .get(&site, &format!("{small_view}?group=&sort=-stock"))
        .await;
    assert!(
        page.body
            .contains("href=\"/w/4/a/lab/t/items/v/small?sort=&amp;group=\">"),
        "{}",
        page.body
    );

    // What is on the screen as a new view; it becomes the one the table opens with.
    let made = olga
        .post(
            &site,
            &format!("{TABLE}/views"),
            "from=small&name=By+date&sort=-since&group=&filter=",
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    assert_eq!(hx_redirect(&made), "/w/4/a/lab/t/items/v/by_date");
    let page = plain.get(&site, "/w/4/a/lab/t/items/v/by_date").await;
    assert_eq!(names(&page.body), "Rivet,Bolt,Screw,Washer,Nut");
    assert_eq!(
        page.body.matches("<a href=\"/w/4/a/lab/t/items/v/").count(),
        3,
        "the first view, renamed, this one, and the note of live updates that leads to it"
    );
    let saved = olga
        .put(
            &site,
            "/w/4/a/lab/t/items/v/by_date",
            "rev=1&name=By+date&internal_name=by_date&default=1&c.name.on=1&c.stock.on=1&c.kind.on=1&c.since.on=1&s.0.f=since&s.0.d=1",
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    // Without a number, one column stays.
    let page = plain.get(&site, "/w/4/a/lab/t/items/v/by_date").await;
    assert!(page.body.contains(" data-freeze=\"1\""));
    let to_default = plain.get(&site, TABLE).await;
    assert_eq!(to_default.header(LOCATION), "/w/4/a/lab/t/items/v/by_date");
    // Every column in the order of the table is stored as "all of them".
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT def::text FROM meta.view WHERE internal_name = 'by_date'"
        )
        .await,
        "{\"v\": 1, \"sort\": [{\"desc\": true, \"field\": \"since\"}], \"columns\": []}"
    );

    // What does not fit is said in the form, which keeps what was typed.
    for (change, message) in [
        ("name=", "The name must have"),
        ("name=X&c.name.on=1&c.name.w=5", "40 to 2000 pixels"),
        ("name=X&c.name.on=1&a.name=sum", "does not fit the type"),
        ("name=X&c.name.on=1&freeze=4", "At most three columns"),
        ("name=X&c.name.on=1&freeze=one", "At most three columns"),
        ("name=X&c.name.on=1&internal_name=small", "in use already"),
    ] {
        let refused = olga
            .put(
                &site,
                "/w/4/a/lab/t/items/v/by_date",
                &format!("rev=2&{change}"),
            )
            .await;
        assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY, "{change}");
        assert!(refused.body.contains(message), "{change}: {}", refused.body);
        assert!(refused.body.contains("id=\"nx-view-settings\""));
    }
    let stale = olga
        .put(&site, small_view, "rev=1&name=Small&c.name.on=1")
        .await;
    assert_eq!(stale.status, StatusCode::CONFLICT);

    // A view is deleted; the one the table opens with is not.
    let kept = olga.delete(&site, "/w/4/a/lab/t/items/v/by_date").await;
    assert_eq!(kept.status, StatusCode::CONFLICT);
    assert!(kept.body.contains("opens with"), "{}", kept.body);
    let gone = olga.delete(&site, small_view).await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT, "{}", gone.body);
    assert_eq!(hx_redirect(&gone), TABLE);
    assert_eq!(
        plain.get(&site, small_view).await.status,
        StatusCode::NOT_FOUND
    );

    // Alice sees the views and what the address says, and saves nothing.
    let by_date = "/w/4/a/lab/t/items/v/by_date";
    let mut alice = Browser::of(&site, "alice").await;
    let page = alice
        .get(&site, &format!("{by_date}?sort=-stock&settings=1"))
        .await;
    assert_eq!(names(&page.body), "Rivet,Screw,Nut,Bolt,Washer");
    assert!(page.body.contains(">By date</a>"));
    assert!(!page.body.contains("nx-view-settings"));
    let mut as_alice = alice.htmx(&site, None).await;
    for denied in [
        as_alice
            .put(&site, by_date, "rev=2&name=Hers&c.name.on=1")
            .await,
        as_alice
            .post(&site, &format!("{TABLE}/views"), "name=Hers&from=by_date")
            .await,
        as_alice.delete(&site, by_date).await,
    ] {
        assert_eq!(denied.status, StatusCode::FORBIDDEN, "{}", denied.body);
    }
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(
        carol.get(&site, &format!("{by_date}/footer")).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn a_filter_is_built_from_conditions_and_groups() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let mut plain = Browser::of(&site, "olga").await;
    let builder = format!("{VIEW}/filter");

    // The grid leads to the builder; opened anew it has one empty condition.
    let page = plain.get(&site, &format!("{VIEW}?sort=-stock")).await;
    assert!(
        page.body.contains(
            "<a class=\"nx-filter-more\" href=\"/w/4/a/lab/t/items/v/all/filter?sort=-stock\""
        ),
        "{}",
        page.body
    );
    let form = olga.get(&site, &format!("{builder}?sort=-stock")).await;
    assert_eq!(form.status, StatusCode::OK);
    assert!(
        form.body
            .starts_with("<section class=\"nx-panel-body\" id=\"nx-filter-builder\">"),
        "{}",
        &form.body[..120]
    );
    assert!(
        form.body
            .contains("<input type=\"hidden\" name=\"sort\" value=\"-stock\">")
    );
    assert!(form.body.contains("<select name=\"r.m\""));
    assert!(form.body.contains("<select name=\"r.0.f\""));
    assert!(!form.body.contains("name=\"r.1.f\""));

    // A button gives the form back with one condition more, a group more, a node less.
    let first = "r.m=all&r.0.f=name&r.0.t=contains&r.0.v=t";
    let more = olga
        .get(&site, &format!("{builder}?{first}&do=add:r"))
        .await;
    assert!(
        more.body
            .contains("<option value=\"name\" selected>Name</option>")
    );
    assert!(more.body.contains("name=\"r.0.v\" value=\"t\""));
    assert!(more.body.contains("<select name=\"r.1.f\""));
    let grouped = olga
        .get(&site, &format!("{builder}?{first}&do=group:r"))
        .await;
    assert!(
        grouped.body.contains("<select name=\"r.1.m\""),
        "{}",
        grouped.body
    );
    assert!(grouped.body.contains("<select name=\"r.1.0.f\""));
    assert!(grouped.body.contains("value=\"del:r.1\""));
    let less = olga
        .get(
            &site,
            &format!("{builder}?{first}&r.1.f=stock&r.1.t=gt&r.1.v=5&do=del:r.0"),
        )
        .await;
    assert!(
        less.body
            .contains("<option value=\"stock\" selected>Stock</option>")
    );
    assert!(!less.body.contains("name=\"r.1.f\""));

    // Applied: name contains "t", and (stock above 6 or kind is B).
    let tree = "r.m=all&r.0.f=name&r.0.t=contains&r.0.v=T&r.1.m=any&r.1.0.f=stock&r.1.0.t=gt&r.1.0.v=6&r.1.1.f=kind&r.1.1.t=eq&r.1.1.v=b";
    let applied = olga
        .get(&site, &format!("{builder}?sort=-stock&{tree}&do=apply"))
        .await;
    assert_eq!(applied.status, StatusCode::NO_CONTENT, "{}", applied.body);
    let to = hx_redirect(&applied).to_string();
    assert!(
        to.starts_with("/w/4/a/lab/t/items/v/all?sort=-stock&filter="),
        "{to}"
    );
    let page = plain.get(&site, &to).await;
    // Bolt (5, A) has a "t" and neither; Nut, Rivet: B; none above 6 with a "t" else.
    assert_eq!(names(&page.body), "Rivet,Nut");
    // The quick form shows one test of one field; this is more, and stays applied.
    assert!(!page.body.contains("<option value=\"name\" selected>"));
    // Opened again the builder shows the tree it made.
    let filter = &to[to.find("filter=").unwrap()..];
    let again = olga.get(&site, &format!("{builder}?{filter}")).await;
    assert!(
        again.body.contains("name=\"r.0.v\" value=\"T\""),
        "{}",
        again.body
    );
    assert!(
        again
            .body
            .contains("<option value=\"any\" selected>Any of these</option>")
    );
    assert!(again.body.contains("name=\"r.1.0.v\" value=\"6\""));
    assert!(again.body.contains("name=\"r.1.1.v\" value=\"B\""));

    // One condition alone is that condition; none at all is no filter.
    let one = olga
        .get(&site, &format!("{builder}?r.m=all&r.0.f=stock&r.0.t=is_empty&r.0.v=&r.1.f=&r.1.t=eq&r.1.v=&do=apply"))
        .await;
    let page = plain.get(&site, hx_redirect(&one)).await;
    assert_eq!(names(&page.body), "Washer");
    assert!(page.body.contains("<option value=\"is_empty\" selected>"));
    let none = olga
        .get(
            &site,
            &format!("{builder}?r.m=all&r.0.f=&r.0.t=eq&r.0.v=&do=apply"),
        )
        .await;
    assert_eq!(hx_redirect(&none), VIEW);

    // A value that does not fit: the form again, with the reason and what was typed.
    let refused = olga
        .get(
            &site,
            &format!("{builder}?r.m=all&r.0.f=stock&r.0.t=gt&r.0.v=many&do=apply"),
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        refused.body.contains("does not fit the field"),
        "{}",
        refused.body
    );
    assert!(refused.body.contains("name=\"r.0.v\" value=\"many\""));
    let refused = olga
        .get(
            &site,
            &format!("{builder}?r.m=all&r.0.f=name&r.0.t=gt&r.0.v=x&do=apply"),
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);

    // A condition the form cannot show is kept as it is, and still counts.
    let complex = encoded(serde_json::json!({"op": "and", "args": [
        {"op": "not", "arg": {"op": "has_role", "roles": ["editor", "viewer"]}},
        {"op": "gt", "left": {"op": "field", "name": "stock"}, "right": {"op": "lit", "type": "number", "value": "6"}}
    ]}));
    let shown = olga
        .get(&site, &format!("{builder}?filter={complex}"))
        .await;
    assert!(shown.body.contains("data-kept"), "{}", shown.body);
    assert!(shown.body.contains("name=\"r.0.x\""));
    assert!(shown.body.contains("name=\"r.1.v\" value=\"6\""));
    let kept = {
        let at = shown.body.find("name=\"r.0.x\" value=\"").unwrap();
        let rest = &shown.body[at + 20..];
        rest[..rest.find('"').unwrap()].to_string()
    };
    let applied = olga
        .get(
            &site,
            &format!("{builder}?r.m=all&r.0.x={kept}&r.1.f=stock&r.1.t=gt&r.1.v=6&do=apply"),
        )
        .await;
    let page = plain.get(&site, hx_redirect(&applied)).await;
    assert_eq!(names(&page.body), "Screw,Rivet");
    // Alice builds filters too: they are addresses, nothing is saved. She is no administrator.
    let mut alice = Browser::of(&site, "alice").await;
    let page = alice.get(&site, hx_redirect(&applied)).await;
    assert_eq!(names(&page.body), "");
    let mut as_alice = alice.htmx(&site, None).await;
    let hers = as_alice
        .get(
            &site,
            &format!("{builder}?r.m=all&r.0.f=kind&r.0.t=eq&r.0.v=A&do=apply"),
        )
        .await;
    assert_eq!(hers.status, StatusCode::NO_CONTENT);
    let page = alice.get(&site, hx_redirect(&hers)).await;
    assert_eq!(names(&page.body), "Bolt,Washer");
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(
        carol.get(&site, &builder).await.status,
        StatusCode::NOT_FOUND
    );
}

/// Release 1.3 (PROGRESS Q167 (5)): a view has calculated columns of its
/// own, made in the formula builder by an administrator and worked out for
/// each row as the visitor reads it.
#[tokio::test]
async fn a_view_has_calculated_columns_of_its_own() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let rev = || async {
        site.t
            .count("SELECT rev FROM meta.view WHERE internal_name = 'all' AND workspace_id = 4")
            .await
    };
    let column = format!("{VIEW}/computed/new");
    // The builder, from the settings.
    let settings = olga.get(&site, &format!("{VIEW}?settings=1")).await;
    assert!(
        settings.body.contains(&format!("href=\"{column}\"")),
        "{}",
        settings.body
    );
    let builder = olga.get(&site, &column).await;
    assert_eq!(builder.status, StatusCode::OK);
    assert!(builder.body.contains("name=\"label\""), "{}", builder.body);

    // Incomplete: the builder again, with what was given.
    let r = rev().await;
    let refused = olga
        .put(
            &site,
            &column,
            &format!("rev={r}&label=Double&n.k=mul&n.0.k=field&n.0.v=stock"),
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        refused.body.contains("value=\"Double\""),
        "{}",
        refused.body
    );
    let no_name = olga
        .put(
            &site,
            &column,
            &format!("rev={r}&label=&n.k=mul&n.0.k=field&n.0.v=stock&n.1.k=number&n.1.v=2"),
        )
        .await;
    assert_eq!(
        no_name.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        no_name.body
    );

    let saved = olga
        .put(
            &site,
            &column,
            &format!("rev={r}&label=Double&n.k=mul&n.0.k=field&n.0.v=stock&n.1.k=number&n.1.v=2"),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert_eq!(hx_redirect(&saved), format!("{VIEW}?settings=1"));
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT def->'computed'->0->>'label' FROM meta.view WHERE internal_name = 'all' AND workspace_id = 4"
        )
        .await,
        "Double"
    );

    // Every member sees it, worked out for each row; it is no cell to edit.
    let mut alice = Browser::of(&site, "alice").await;
    let page = alice.get(&site, &format!("{VIEW}?sort=name")).await;
    assert!(
        page.body
            .contains("<th class=\"nx-computed\" data-computed=\"0\">Double</th>"),
        "{}",
        page.body
    );
    let cells: Vec<&str> = page
        .body
        .match_indices("<td class=\"nx-computed\" data-kind=\"")
        .map(|(at, found)| {
            let rest = &page.body[at + found.len()..];
            let rest = &rest[rest.find('>').unwrap() + 1..];
            &rest[..rest.find('<').unwrap()]
        })
        .collect();
    // Bolt, Nut, Rivet, Screw, Washer.
    assert_eq!(cells, ["10", "10", "24", "14", ""]);
    // Alice may not change it.
    let r = rev().await;
    let not_hers = alice
        .put(
            &site,
            &format!("{VIEW}/computed/0"),
            &format!("rev={r}&label=Mine&n.k=field&n.v=stock"),
        )
        .await;
    assert_eq!(not_hers.status, StatusCode::FORBIDDEN);

    // A choice holds ids: no column reads it (it would show numbers).
    let choice = olga
        .put(
            &site,
            &format!("{VIEW}/computed/new"),
            &format!("rev={r}&label=Kind&n.k=field&n.v=kind"),
        )
        .await;
    assert_eq!(
        choice.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        choice.body
    );

    // A column whose field is gone since shows nothing, and the view is
    // still saved and its columns removed.
    site.t
        .superuser_sql(
            "UPDATE meta.view SET def = jsonb_set(def, '{computed,1}', \
               replace(replace((def->'computed'->0)::text, '\"stock\"', '\"gone\"'), 'Double', 'Gone')::jsonb) \
             WHERE internal_name = 'all' AND workspace_id = 4; \
             UPDATE meta.workspace SET structure_rev = structure_rev + 1 WHERE id = 4",
        )
        .await;
    let page = olga.get(&site, &format!("{VIEW}?sort=name")).await;
    assert!(page.body.contains(">Gone</th>"), "{}", page.body);
    let r = rev().await;

    // Saving the settings keeps it; removing takes it away.
    let kept = olga
        .put(
            &site,
            VIEW,
            &format!("rev={r}&name=All&internal_name=all&c.name.on=1&c.stock.on=1"),
        )
        .await;
    assert_eq!(kept.status, StatusCode::NO_CONTENT, "{}", kept.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT def->'computed'->0->>'label' FROM meta.view WHERE internal_name = 'all' AND workspace_id = 4"
        )
        .await,
        "Double"
    );
    assert_eq!(
        olga.get(&site, &format!("{VIEW}/computed/3")).await.status,
        StatusCode::NOT_FOUND
    );
    let removed = olga.delete(&site, &format!("{VIEW}/computed/1")).await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT, "{}", removed.body);
    let removed = olga.delete(&site, &format!("{VIEW}/computed/0")).await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT, "{}", removed.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT coalesce(def->>'computed', 'none') FROM meta.view WHERE internal_name = 'all' AND workspace_id = 4"
        )
        .await,
        "none"
    );
}
