// SPDX-License-Identifier: MIT OR Apache-2.0

//! Gallery, chart and pivot views through the router, against PostgreSQL
//! (plan 5.2): set in a view's settings, read with the view's filter and as
//! the visitor may.
//!
//! The workspace (id 4) is created through the pages by Olga. Bob is viewer.

mod common;

use axum::http::{Method, StatusCode};
use common::*;

const TABLE: &str = "/w/4/a/lab/t/items";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Items").await;
    for field in [
        "name=Name&type=text",
        "name=Kind&type=choice",
        "name=Place&type=choice",
        "name=Stock&type=number",
        "name=Photo&type=file",
    ] {
        let made = olga.post(site, &format!("{TABLE}/fields"), field).await;
        assert_eq!(
            made.status,
            StatusCode::NO_CONTENT,
            "{field}: {}",
            made.body
        );
    }
    for (field, label, options) in [
        ("kind", "Kind", "o.0.label=Screws&o.1.label=Nuts"),
        ("place", "Place", "o.0.label=Hall&o.1.label=Yard"),
    ] {
        let set = olga
            .patch(
                site,
                &format!("{TABLE}/fields/{field}"),
                &format!("name={label}&internal_name={field}&type=choice&{options}"),
            )
            .await;
        assert_eq!(set.status, StatusCode::NO_CONTENT, "{}", set.body);
    }
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    site.t
        .owner_sql(
            "INSERT INTO meta.membership SELECT 4, id, 'viewer' FROM meta.usr WHERE email = 'bob@example.org'",
        )
        .await;
    for record in [
        "f.name=Bolt&f.kind=Screws&f.place=Hall&f.stock=10",
        "f.name=Washer&f.kind=Screws&f.place=Yard&f.stock=2",
        "f.name=Hex&f.kind=Nuts&f.place=Hall&f.stock=4",
        "f.name=Cap&f.kind=Nuts&f.place=Hall&f.stock=8",
        "f.name=Loose&f.stock=1",
    ] {
        let made = olga
            .post(
                site,
                &format!("{TABLE}/records?view=all"),
                &format!("_form=1&back=&{record}"),
            )
            .await;
        assert!(made.status.is_success(), "{record}: {}", made.body);
    }
    olga
}

/// A view made from `all` and saved with these settings.
async fn view(site: &Site, olga: &mut Browser, name: &str, settings: &str) -> Answer {
    olga.post(
        site,
        &format!("{TABLE}/views"),
        &format!("from=all&name={name}"),
    )
    .await;
    let internal = name.to_lowercase();
    olga.put(
        site,
        &format!("{TABLE}/v/{internal}"),
        &format!("name={name}&internal_name={internal}&rev=1&c.name.on=1&c.kind.on=1&c.stock.on=1&c.photo.on=1&no_filter=1&{settings}"),
    )
    .await
}

#[tokio::test]
async fn a_view_is_a_gallery_a_chart_or_a_pivot_table() {
    let site = site().await;
    let mut olga = lab(&site).await;

    // One kind at a time; a pivot of two fields; a measure that fits.
    for (settings, says) in [
        ("gallery=1&chart_by=kind", "A view is one of these"),
        ("pivot_rows=kind&pivot_columns=kind", "two different fields"),
        ("chart_by=photo", "A chart needs a field"),
        ("gallery=1&gallery_cover=name", "The picture of a card"),
    ] {
        let refused = view(&site, &mut olga, "Wrong", settings).await;
        assert_eq!(
            refused.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{settings}"
        );
        assert!(refused.body.contains(says), "{settings}: {}", refused.body);
    }

    // A gallery: a card for each record, a picture on top where there is one.
    let picture = {
        let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            8,
            6,
            image::Rgba([200, 30, 30, 255]),
        ));
        let mut out = std::io::Cursor::new(Vec::new());
        image.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    };
    let up = olga
        .clone()
        .with("content-type", "application/octet-stream")
        .send_body(
            &site,
            Method::POST,
            "/w/4/files?name=bolt.png",
            Some(picture),
            false,
        )
        .await;
    assert_eq!(up.status, StatusCode::CREATED, "{}", up.body);
    let at = up.body.find("data-doc=\"").unwrap() + 10;
    let doc = &up.body[at..at + up.body[at..].find('"').unwrap()];
    let held = olga
        .patch(
            &site,
            &format!("{TABLE}/r/1"),
            &format!("_form=1&rev=1&f.name=Bolt&f.photo={doc}"),
        )
        .await;
    assert_eq!(held.status, StatusCode::NO_CONTENT, "{}", held.body);
    let saved = view(&site, &mut olga, "Cards", "gallery=1&gallery_cover=photo").await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert_eq!(
        site.t
            .count(
                "SELECT count(*) FROM meta.view WHERE internal_name = 'cards' AND kind = 'gallery'"
            )
            .await,
        1
    );
    let mut page = Browser::of(&site, "olga").await;
    let cards = page.get(&site, &format!("{TABLE}/v/cards")).await;
    assert_eq!(cards.status, StatusCode::OK, "{}", cards.body);
    assert_eq!(
        cards.body.matches("class=\"nx-gcard\"").count(),
        5,
        "{}",
        cards.body
    );
    assert!(
        cards.body.contains("<h3 class=\"nx-gtitle\">Bolt</h3>"),
        "{}",
        cards.body
    );
    assert!(
        cards
            .body
            .contains(&format!("src=\"/w/4/files/{doc}/bolt.png")),
        "{}",
        cards.body
    );
    assert!(
        cards.body.contains("<dt>Stock</dt><dd>10</dd>"),
        "{}",
        cards.body
    );
    // With a filter in the address, as any view.
    let some = page.get(&site, &format!("{TABLE}/v/cards?q=hex")).await;
    assert_eq!(
        some.body.matches("class=\"nx-gcard\"").count(),
        1,
        "{}",
        some.body
    );

    // A chart of the number of records by kind, and of the sum of the stock.
    let saved = view(&site, &mut olga, "Counts", "chart_by=kind&chart_kind=bar").await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let chart = page.get(&site, &format!("{TABLE}/v/counts")).await;
    assert_eq!(chart.status, StatusCode::OK, "{}", chart.body);
    for mark in [
        "<title>Screws: 2</title>",
        "<title>Nuts: 2</title>",
        "<title>(none): 1</title>",
    ] {
        assert!(chart.body.contains(mark), "{mark}: {}", chart.body);
    }
    assert!(
        chart.body.contains("Number of records · Kind"),
        "{}",
        chart.body
    );
    let saved = view(
        &site,
        &mut olga,
        "Stock",
        "chart_by=kind&chart_kind=pie&chart_measure=sum%3Astock",
    )
    .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let pie = page.get(&site, &format!("{TABLE}/v/stock")).await;
    assert!(
        pie.body.contains("<title>Screws: 12</title>"),
        "{}",
        pie.body
    );
    assert!(pie.body.contains("<title>Nuts: 12</title>"), "{}", pie.body);
    assert!(
        pie.body.contains("<path class=\"nx-chart-c0\""),
        "{}",
        pie.body
    );
    // The numbers as a table too, with the total.
    assert!(
        pie.body
            .contains("<th scope=\"row\">Total</th><td class=\"nx-num\">25</td>"),
        "{}",
        pie.body
    );
    let saved = view(
        &site,
        &mut olga,
        "Trend",
        "chart_by=place&chart_kind=line&chart_measure=avg%3Astock",
    )
    .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let line = page.get(&site, &format!("{TABLE}/v/trend")).await;
    assert!(
        line.body.contains("<polyline class=\"nx-chart-line\""),
        "{}",
        line.body
    );
    assert!(
        line.body.contains("<title>Hall: 7.3333</title>"),
        "{}",
        line.body
    );

    // A pivot: kinds down, places across, the average stock; the totals
    // are worked out from the records, not from the cells.
    let saved = view(
        &site,
        &mut olga,
        "Grid",
        "pivot_rows=kind&pivot_columns=place&pivot_measure=avg%3Astock",
    )
    .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let pivot = page.get(&site, &format!("{TABLE}/v/grid")).await;
    assert_eq!(pivot.status, StatusCode::OK, "{}", pivot.body);
    let compact: String = pivot.body.split_whitespace().collect();
    for row in [
        // Places across, those without one last.
        "<thscope=\"col\">Hall</th><thscope=\"col\">Yard</th><thscope=\"col\">(none)</th>",
        // Screws: Hall 10, Yard 2, row 6.
        "<thscope=\"row\">Screws</th><tdclass=\"nx-num\">10</td><tdclass=\"nx-num\">2</td><tdclass=\"nx-num\"></td><tdclass=\"nx-numnx-pivot-total\">6</td>",
        // Nuts: Hall 6 (4 and 8), Yard none.
        "<thscope=\"row\">Nuts</th><tdclass=\"nx-num\">6</td><tdclass=\"nx-num\"></td>",
        // The totals by place: Hall (10+4+8)/3, Yard 2; all of them (with the loose one) 5.
        "<thscope=\"row\">Total</th><tdclass=\"nx-num\">7.3333</td><tdclass=\"nx-num\">2</td><tdclass=\"nx-num\">1</td><tdclass=\"nx-numnx-pivot-total\">5</td>",
    ] {
        assert!(compact.contains(row), "{row}: {}", pivot.body);
    }

    // A reader sees the same views, through the same rules.
    let mut bob = Browser::of(&site, "bob").await;
    let theirs = bob.get(&site, &format!("{TABLE}/v/grid")).await;
    assert_eq!(theirs.status, StatusCode::OK, "{}", theirs.body);
    // A field they may not read: the chart that sums it is not for them.
    let limited = olga
        .patch(
            &site,
            &format!("{TABLE}/fields/stock"),
            "name=Stock&internal_name=stock&type=number&read_limit=1&read.admin=1",
        )
        .await;
    assert_eq!(limited.status, StatusCode::NO_CONTENT, "{}", limited.body);
    let hidden = bob.get(&site, &format!("{TABLE}/v/stock")).await;
    assert!(
        !hidden.body.contains("<title>Screws: 12</title>"),
        "{}",
        hidden.body
    );
}

#[tokio::test]
async fn rows_and_cells_are_coloured_where_a_rule_holds() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let settings =
        "name=All&internal_name=all&rev=1&c.name.on=1&c.kind.on=1&c.stock.on=1&no_filter=1";
    // A rule whose value does not fit its field is refused.
    let refused = olga
        .put(
            &site,
            &format!("{TABLE}/v/all"),
            &format!("{settings}&h.0.f=stock&h.0.t=lt&h.0.v=many&h.0.c=red"),
        )
        .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );
    assert!(
        refused.body.contains("A highlight rule is not complete"),
        "{}",
        refused.body
    );
    // Little stock: the row red; nuts: the kind blue.
    let saved = olga
        .put(
            &site,
            &format!("{TABLE}/v/all"),
            &format!("{settings}&h.0.f=stock&h.0.t=lt&h.0.v=5&h.0.c=red&h.1.f=kind&h.1.t=eq&h.1.v=Nuts&h.1.c=blue&h.1.cell=1"),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let mut page = Browser::of(&site, "olga").await;
    let grid = page.get(&site, &format!("{TABLE}/v/all")).await;
    let row = |name: &str| -> String {
        let at = grid.body.find(&format!(">{name}</td>")).expect(name);
        let start = grid.body[..at].rfind("<tr ").unwrap();
        let end = at + grid.body[at..].find("</tr>").unwrap();
        grid.body[start..end].to_string()
    };
    for (name, red) in [
        ("Bolt", false),
        ("Washer", true),
        ("Hex", true),
        ("Cap", false),
        ("Loose", true),
    ] {
        assert_eq!(
            row(name).starts_with("<tr")
                && row(name)[..row(name).find('>').unwrap()].contains("data-color=\"red\""),
            red,
            "{name}: {}",
            row(name)
        );
    }
    assert!(
        row("Hex").contains("data-f=\"kind\" data-kind=\"other\" data-color=\"blue\""),
        "{}",
        row("Hex")
    );
    assert!(
        !row("Bolt").contains("data-color=\"blue\""),
        "{}",
        row("Bolt")
    );
    // The settings show the rules as they were saved.
    let form = page.get(&site, &format!("{TABLE}/v/all?settings=1")).await;
    assert!(
        form.body.contains("name=\"h.1.v\" value=\"Nuts\""),
        "{}",
        form.body
    );
    // A reader sees the same colours.
    let mut bob = Browser::of(&site, "bob").await;
    let theirs = bob.get(&site, &format!("{TABLE}/v/all")).await;
    assert!(
        theirs.body.contains("data-color=\"red\""),
        "{}",
        theirs.body
    );
}

/// Release 1.2 (PROGRESS Q166 (11)): stacked bars and a heat map split by
/// a second field, a scatter chart of two values, a gauge against a goal,
/// a funnel and an area — all counted by the same groups as the grid.
#[tokio::test]
async fn charts_are_stacked_scattered_gauges_funnels_heat_maps_and_areas() {
    let site = site().await;
    let mut olga = lab(&site).await;
    for (settings, says) in [
        (
            "chart_by=kind&chart_kind=stacked",
            "a second field to split by",
        ),
        (
            "chart_by=kind&chart_kind=heatmap&chart_across=kind",
            "a second field to split by",
        ),
        ("chart_by=kind&chart_kind=gauge", "A gauge needs a goal"),
        (
            "chart_by=kind&chart_kind=gauge&chart_goal=-3",
            "A gauge needs a goal",
        ),
    ] {
        let refused = view(&site, &mut olga, "Wrong", settings).await;
        assert_eq!(
            refused.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{settings}"
        );
        assert!(refused.body.contains(says), "{settings}: {}", refused.body);
    }
    let mut page = Browser::of(&site, "olga").await;
    let shown = |name: &str| format!("{TABLE}/v/{name}");
    for (name, settings, marks) in [
        (
            "Stacked",
            "chart_by=kind&chart_kind=stacked&chart_across=place&chart_measure=sum%3Astock",
            &[
                "<title>Screws · Hall: 10</title>",
                "<title>Screws · Yard: 2</title>",
                "<title>Nuts · Hall: 12</title>",
            ][..],
        ),
        (
            "Heat",
            "chart_by=kind&chart_kind=heatmap&chart_across=place&chart_measure=sum%3Astock",
            &["<title>Nuts · Hall: 12</title>", "fill-opacity=\"1.00\""][..],
        ),
        (
            "Scatter",
            "chart_by=kind&chart_kind=scatter&chart_measure=sum%3Astock",
            &[
                "<title>Screws: 12 · 2</title>",
                "<title>Nuts: 12 · 2</title>",
                "Sum of Stock × Number of records",
            ][..],
        ),
        (
            "Gauge",
            "chart_by=kind&chart_kind=gauge&chart_measure=sum%3Astock&chart_goal=50",
            &["<title>25 / 50</title>", "nx-chart-gauge"][..],
        ),
        (
            "Funnel",
            "chart_by=kind&chart_kind=funnel",
            &["data-kind=\"funnel\"", "<title>Screws: 2</title>"][..],
        ),
        (
            "Area",
            "chart_by=kind&chart_kind=area",
            &["data-kind=\"area\"", "<polygon class=\"nx-chart-area\""][..],
        ),
    ] {
        let saved = view(&site, &mut olga, name, settings).await;
        assert_eq!(
            saved.status,
            StatusCode::NO_CONTENT,
            "{name}: {}",
            saved.body
        );
        let chart = page.get(&site, &shown(&name.to_lowercase())).await;
        assert_eq!(chart.status, StatusCode::OK, "{name}: {}", chart.body);
        for mark in marks {
            assert!(chart.body.contains(mark), "{name} {mark}: {}", chart.body);
        }
    }
    // The settings come back as saved.
    let settings = page
        .get(&site, &format!("{TABLE}/v/gauge?settings=1"))
        .await;
    assert!(
        settings.body.contains("name=\"chart_goal\" value=\"50\""),
        "{}",
        settings.body
    );
}
