// SPDX-License-Identifier: MIT OR Apache-2.0

//! The reference app, Inventory, as a sample that can be installed.
//!
//! The bundle (`assets/samples/inventory.zip`) is a backup of a workspace
//! that this file builds through the pages. It is made by the test
//! `make_the_inventory_bundle`, which is ignored in a normal run:
//!
//! ```text
//! cargo test -p no50kyear-web --test sample -- --ignored make_the_inventory_bundle
//! ```
//!
//! Run it and commit the file whenever what a workspace is made of
//! changes. The other test installs the bundle that is embedded in the
//! binary and uses it.

mod common;

use axum::http::StatusCode;
use common::*;
use no50kyear_catalog::testing::scalar_text;

const APP: &str = "/w/4/a/inventory";

async fn post(site: &Site, olga: &mut Browser, path: &str, form: &str) {
    let answer = olga.post(site, path, form).await;
    assert!(
        answer.status.is_success(),
        "{path} {form}: {} {}",
        answer.status,
        answer.body
    );
}

async fn patch(site: &Site, olga: &mut Browser, path: &str, form: &str) {
    let answer = olga.patch(site, path, form).await;
    assert!(
        answer.status.is_success(),
        "{path} {form}: {} {}",
        answer.status,
        answer.body
    );
}

async fn put(site: &Site, olga: &mut Browser, path: &str, form: &str) {
    let answer = olga.put(site, path, form).await;
    assert!(
        answer.status.is_success(),
        "{path} {form}: {} {}",
        answer.status,
        answer.body
    );
}

/// Builds the Inventory workspace (id 4) through the pages, as Olga.
async fn build(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    post(
        site,
        &mut olga,
        "/o/1/workspaces",
        "name=Inventory&main_locale=en",
    )
    .await;
    post(site, &mut olga, "/w/4/apps", "name=Inventory").await;
    patch(
        site,
        &mut olga,
        APP,
        "name=Inventory&internal_name=inventory&label_other=Lager&icon=%F0%9F%93%A6&color=teal",
    )
    .await;

    // The tables, each with its fields: (name, what the new-field form takes, settings).
    type Fields<'a> = &'a [(&'a str, &'a str, &'a str)];
    let tables: [(&str, &str, Fields); 7] = [
        (
            "Categories",
            "",
            &[("Name", "type=text", "required=1&searchable=1")],
        ),
        (
            "Storage locations",
            "",
            &[
                ("Name", "type=text", "required=1&searchable=1"),
                ("Notes", "type=multiline", ""),
            ],
        ),
        (
            "Suppliers",
            "",
            &[
                ("Name", "type=text", "required=1&searchable=1"),
                ("Email", "type=email", ""),
                ("Phone", "type=phone", ""),
                ("Website", "type=url", ""),
                ("Place", "type=location", ""),
            ],
        ),
        (
            "Items",
            "&attachments=1",
            &[
                ("Name", "type=text", "required=1&searchable=1"),
                ("Number", "type=text", "unique=1&searchable=1"),
                (
                    "Category",
                    "type=link_one&target=categories&reverse_name=Items",
                    "",
                ),
                (
                    "Location",
                    "type=link_one&target=storage_locations&reverse_name=Items",
                    "",
                ),
                ("Stock", "type=number", ""),
                ("Minimum stock", "type=number", ""),
                ("Active", "type=bool", ""),
            ],
        ),
        (
            "Purchase orders",
            "",
            &[
                ("Number", "type=text", "required=1&unique=1&searchable=1"),
                (
                    "Supplier",
                    "type=link_one&target=suppliers&reverse_name=Purchase+orders",
                    "",
                ),
                ("Ordered on", "type=date", ""),
                ("Delivery on", "type=date", ""),
                (
                    "State",
                    "type=choice",
                    "o.0.label=Draft&o.1.label=Ordered&o.2.label=Received",
                ),
            ],
        ),
        (
            "Order lines",
            "",
            &[
                (
                    "Order",
                    "type=link_one&target=purchase_orders&reverse_name=Lines",
                    "",
                ),
                (
                    "Item",
                    "type=link_one&target=items&reverse_name=Order+lines",
                    "",
                ),
                ("Quantity", "type=number", ""),
                ("Price", "type=number", ""),
            ],
        ),
        (
            "Stock movements",
            "",
            &[
                (
                    "Item",
                    "type=link_one&target=items&reverse_name=Movements",
                    "",
                ),
                ("Moved at", "type=datetime", ""),
                ("Quantity", "type=number", ""),
                (
                    "Kind",
                    "type=choice",
                    "o.0.label=In&o.1.label=Out&o.2.label=Correction",
                ),
                ("Note", "type=text", "searchable=1"),
            ],
        ),
    ];
    for (table, more, fields) in tables {
        let internal = table.to_lowercase().replace(' ', "_");
        post(
            site,
            &mut olga,
            &format!("{APP}/tables"),
            &format!("name={}{more}", table.replace(' ', "+")),
        )
        .await;
        for (name, new, settings) in fields {
            let fields = format!("{APP}/t/{internal}/fields");
            post(
                site,
                &mut olga,
                &fields,
                &format!("name={}&{new}", name.replace(' ', "+")),
            )
            .await;
            if !settings.is_empty() {
                let field = name.to_lowercase().replace(' ', "_");
                let ty = new.split('&').next().unwrap();
                patch(
                    site,
                    &mut olga,
                    &format!("{fields}/{field}"),
                    &format!(
                        "name={}&internal_name={field}&{ty}&{settings}",
                        name.replace(' ', "+")
                    ),
                )
                .await;
            }
        }
    }
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();

    // The names in German, for whoever reads the workspace in that language.
    for (kind, table, field, label) in [
        ("tbl", "categories", "", "Kategorien"),
        ("tbl", "storage_locations", "", "Lagerorte"),
        ("tbl", "suppliers", "", "Lieferanten"),
        ("tbl", "items", "", "Artikel"),
        ("tbl", "purchase_orders", "", "Bestellungen"),
        ("tbl", "order_lines", "", "Bestellpositionen"),
        ("tbl", "stock_movements", "", "Lagerbewegungen"),
        ("field", "items", "number", "Artikelnummer"),
        ("field", "items", "category", "Kategorie"),
        ("field", "items", "location", "Lagerort"),
        ("field", "items", "stock", "Bestand"),
        ("field", "items", "minimum_stock", "Mindestbestand"),
        ("field", "items", "active", "Aktiv"),
        ("field", "items", "attachments", "Anhänge"),
        ("field", "suppliers", "place", "Ort"),
        ("field", "purchase_orders", "number", "Bestellnummer"),
        ("field", "purchase_orders", "supplier", "Lieferant"),
        ("field", "purchase_orders", "ordered_on", "Bestellt am"),
        ("field", "purchase_orders", "delivery_on", "Liefertermin"),
        ("field", "purchase_orders", "state", "Status"),
        ("field", "order_lines", "order", "Bestellung"),
        ("field", "order_lines", "item", "Artikel"),
        ("field", "order_lines", "quantity", "Menge"),
        ("field", "order_lines", "price", "Preis"),
        ("field", "stock_movements", "item", "Artikel"),
        ("field", "stock_movements", "moved_at", "Bewegt am"),
        ("field", "stock_movements", "quantity", "Menge"),
        ("field", "stock_movements", "kind", "Art"),
        ("field", "stock_movements", "note", "Notiz"),
    ] {
        let object = if kind == "tbl" {
            format!("SELECT id FROM meta.tbl WHERE workspace_id = 4 AND internal_name = '{table}'")
        } else {
            format!(
                "SELECT f.id FROM meta.field f JOIN meta.tbl t ON t.id = f.tbl_id \
                 WHERE t.workspace_id = 4 AND t.internal_name = '{table}' AND f.internal_name = '{field}'"
            )
        };
        site.t
            .owner_sql(&format!(
                "INSERT INTO meta.translation (workspace_id, object_kind, object_id, locale, label) \
                 SELECT 4, '{kind}', x.id, 'de', '{label}' FROM ({object}) x"
            ))
            .await;
    }

    // Records to look at.
    let records: [(&str, &[&str]); 7] = [
        (
            "categories",
            &["f.name=Fasteners", "f.name=Tools", "f.name=Packaging"],
        ),
        (
            "storage_locations",
            &[
                "f.name=Shelf+A&f.notes=Left+of+the+door",
                "f.name=Shelf+B&f.notes=",
                "f.name=Yard&f.notes=Pallets+only",
            ],
        ),
        (
            "suppliers",
            &[
                "f.name=Bolt+%26+Nut+Ltd&f.email=sales%40boltnut.example&f.phone=%2B44+20+7946+0000&f.website=https%3A%2F%2Fboltnut.example&f.place=London&f.place.lat=51.5074&f.place.lon=-0.1278",
                "f.name=Werkzeug+M%C3%BCller&f.email=info%40mueller.example&f.phone=&f.website=&f.place=M%C3%BCnchen&f.place.lat=48.1372&f.place.lon=11.5756",
            ],
        ),
        (
            "items",
            &[
                "f.name=Hex+bolt+M8&f.number=F-1001&f.category=%231&f.location=%231&f.stock=420&f.minimum_stock=100&f.active=true",
                "f.name=Hex+nut+M8&f.number=F-1002&f.category=%231&f.location=%231&f.stock=80&f.minimum_stock=100&f.active=true",
                "f.name=Washer+M8&f.number=F-1003&f.category=%231&f.location=%232&f.stock=1500&f.minimum_stock=200&f.active=true",
                "f.name=Torque+wrench&f.number=T-2001&f.category=%232&f.location=%232&f.stock=3&f.minimum_stock=1&f.active=true",
                "f.name=Pallet+wrap&f.number=P-3001&f.category=%233&f.location=%233&f.stock=12&f.minimum_stock=5&f.active=false",
            ],
        ),
        (
            "purchase_orders",
            &[
                "f.number=PO-2026-001&f.supplier=%231&f.ordered_on=2026-03-02&f.delivery_on=2026-03-09&f.state=Received",
                "f.number=PO-2026-002&f.supplier=%232&f.ordered_on=2026-04-14&f.delivery_on=2026-04-28&f.state=Ordered",
            ],
        ),
        (
            "order_lines",
            &[
                "f.order=%231&f.item=%231&f.quantity=500&f.price=0.12",
                "f.order=%231&f.item=%232&f.quantity=500&f.price=0.05",
                "f.order=%232&f.item=%234&f.quantity=2&f.price=89.90",
            ],
        ),
        (
            "stock_movements",
            &[
                "f.item=%231&f.moved_at=2026-03-09T09%3A30&f.quantity=500&f.kind=In&f.note=PO-2026-001",
                "f.item=%232&f.moved_at=2026-03-09T09%3A35&f.quantity=500&f.kind=In&f.note=PO-2026-001",
                "f.item=%231&f.moved_at=2026-03-20T14%3A00&f.quantity=-80&f.kind=Out&f.note=",
                "f.item=%232&f.moved_at=2026-04-01T08%3A15&f.quantity=-420&f.kind=Out&f.note=",
            ],
        ),
    ];
    for (table, rows) in records {
        for row in rows {
            post(
                site,
                &mut olga,
                &format!("{APP}/t/{table}/records?view=all"),
                &format!("_form=1&back=&{row}"),
            )
            .await;
        }
    }
    // A view that shows what is in which category.
    post(
        site,
        &mut olga,
        &format!("{APP}/t/items/views"),
        "from=all&name=By+category&sort=name&group=category&filter=",
    )
    .await;
    // The orders as a board by their state, as a calendar of their
    // deliveries, and on a time line from order to delivery (0.6).
    let orders = format!("{APP}/t/purchase_orders");
    for (name, internal, settings) in [
        ("By state", "by_state", "board_by=state"),
        (
            "Deliveries",
            "deliveries",
            "calendar_start=delivery_on&calendar_color=state",
        ),
        (
            "Timeline",
            "timeline",
            "gantt_start=ordered_on&gantt_end=delivery_on&gantt_group=supplier&gantt_color=state",
        ),
    ] {
        post(
            site,
            &mut olga,
            &format!("{orders}/views"),
            &format!("from=all&name={}", name.replace(' ', "+")),
        )
        .await;
        put(
            site,
            &mut olga,
            &format!("{orders}/v/{internal}"),
            &format!(
                "name={}&internal_name={internal}&rev=1&c.number.on=1&c.supplier.on=1&c.delivery_on.on=1&no_filter=1&{settings}",
                name.replace(' ', "+")
            ),
        )
        .await;
    }
    // The suppliers on a map (0.6).
    post(
        site,
        &mut olga,
        &format!("{APP}/t/suppliers/views"),
        "from=all&name=Map",
    )
    .await;
    put(
        site,
        &mut olga,
        &format!("{APP}/t/suppliers/v/map"),
        "name=Map&internal_name=map&rev=1&c.name.on=1&c.phone.on=1&c.website.on=1&no_filter=1&map_location=place",
    )
    .await;
    // A chart of the stock by category.
    post(
        site,
        &mut olga,
        &format!("{APP}/t/items/views"),
        "from=all&name=Stock+by+category",
    )
    .await;
    put(
        site,
        &mut olga,
        &format!("{APP}/t/items/v/stock_by_category"),
        "name=Stock+by+category&internal_name=stock_by_category&rev=1&c.name.on=1&c.stock.on=1&no_filter=1\
         &chart_by=category&chart_kind=bar&chart_measure=sum%3Astock",
    )
    .await;
    // The dashboard (plan 5.4): numbers of three tables, the chart, and the
    // items of the category chosen above them.
    post(site, &mut olga, &format!("{APP}/pages"), "name=Dashboard").await;
    let dashboard = format!("{APP}/pages/dashboard");
    let components: [(&str, &str); 7] = [
        ("text", "width=12&text=Stock+at+a+glance&style=heading"),
        ("metric", "width=4&title=Items&source=items/"),
        (
            "metric",
            "width=4&title=Items+in+stock&source=items/&measure=sum%3Astock",
        ),
        (
            "metric",
            "width=4&title=Purchase+orders&source=purchase_orders/",
        ),
        (
            "view",
            "width=6&title=Stock+by+category&source=items/stock_by_category&rows=10",
        ),
        (
            "input",
            "width=12&label=Category&param=category&offer=items/category",
        ),
        (
            "view",
            "width=6&title=Items+of+the+category&source=items/all&rows=10\
             &filter_field_0=category&filter_test_0=eq&filter_param_0=category",
        ),
    ];
    for (at, (kind, settings)) in components.iter().enumerate() {
        post(
            site,
            &mut olga,
            &format!("{dashboard}/components"),
            &format!("kind={kind}"),
        )
        .await;
        put(
            site,
            &mut olga,
            &format!("{dashboard}/c/{}", at + 1),
            &format!("rev=1&{settings}"),
        )
        .await;
    }
    // The input above the chart and the list it filters.
    patch(
        site,
        &mut olga,
        &format!("{dashboard}/c/6/place"),
        "parent=&slot=0&index=4",
    )
    .await;

    // A custom component (plan 7.3) on the dashboard: the items that run
    // lowest, each with a bar of its stock against its minimum.
    post(
        site,
        &mut olga,
        &format!("{APP}/scripts"),
        "name=Running+low&kind=component",
    )
    .await;
    post(
        site,
        &mut olga,
        &format!("{APP}/scripts/running_low/publish"),
        &format!(
            "name=Running+low&internal_name=running_low&rev=1&source={}&template={}&style={}&props=count",
            encode(RUNNING_LOW),
            encode(RUNNING_LOW_TEMPLATE),
            encode(RUNNING_LOW_STYLE)
        ),
    )
    .await;
    post(
        site,
        &mut olga,
        &format!("{dashboard}/components"),
        "kind=custom",
    )
    .await;
    put(
        site,
        &mut olga,
        &format!("{dashboard}/c/8"),
        "rev=1&width=6&title=Running+low&script=running_low&prop.count=5",
    )
    .await;

    // The documents area (plan 7.4): a folder of data sheets with one in it.
    post(
        site,
        &mut olga,
        "/w/4/documents/folders",
        "name=Data+sheets",
    )
    .await;
    let sheet = olga
        .clone()
        .with("content-type", "application/octet-stream")
        .send_raw(
            site,
            axum::http::Method::POST,
            "/w/4/files?name=hex-bolt-m8.txt",
            Some(DATA_SHEET),
            false,
        )
        .await;
    assert_eq!(sheet.status, StatusCode::CREATED, "{}", sheet.body);
    let sheet: i64 = sheet
        .header(axum::http::header::LOCATION)
        .split('/')
        .nth(4)
        .unwrap()
        .parse()
        .unwrap();
    post(
        site,
        &mut olga,
        "/w/4/documents/files",
        &format!("document={sheet}&folder=1"),
    )
    .await;

    // A button script (exit criterion of 0.4): on the rows of the view
    // "Stock", it books one piece out — a stock movement — and lowers the
    // stock of the item, through `nx` as the person who presses it.
    post(
        site,
        &mut olga,
        &format!("{APP}/scripts"),
        "name=Take+one+out&kind=button",
    )
    .await;
    post(
        site,
        &mut olga,
        &format!("{APP}/scripts/take_one_out/publish"),
        &format!(
            "name=Take+one+out&internal_name=take_one_out&rev=1&source={}",
            encode(TAKE_ONE_OUT)
        ),
    )
    .await;
    post(
        site,
        &mut olga,
        &format!("{APP}/t/items/views"),
        "from=all&name=Stock",
    )
    .await;
    put(
        site,
        &mut olga,
        &format!("{APP}/t/items/v/stock"),
        "name=Stock&internal_name=stock&rev=1&c.number.on=1&c.name.on=1&c.stock.on=1&c.minimum_stock.on=1\
         &no_filter=1&a.0.script=take_one_out&a.0.label=Take+one+out",
    )
    .await;

    // Two print layouts: an order with its lines, and what a place holds.
    for (table, name, internal, layout) in [
        (
            "purchase_orders",
            "Purchase order",
            "purchase_order",
            ORDER_LAYOUT,
        ),
        (
            "storage_locations",
            "Stock list",
            "stock_list",
            STOCK_LAYOUT,
        ),
    ] {
        let prints = format!("{APP}/t/{table}/prints");
        post(
            site,
            &mut olga,
            &prints,
            &format!("name={}", name.replace(' ', "+")),
        )
        .await;
        let mut form = format!(
            "name={}&internal_name={internal}&rev=1",
            name.replace(' ', "+")
        );
        for (key, value) in layout {
            form.push('&');
            form.push_str(key);
            form.push('=');
            form.push_str(&encode(value));
        }
        put(site, &mut olga, &format!("{prints}/{internal}"), &form).await;
    }

    // Automations (exit criteria of 0.5), made after the records above, so
    // that the stocks they start with stay as they are.
    // 1. Every stock movement moves the stock of its item — however it is
    //    made: in a form, the grid, an import, the API or a script (the
    //    button above only books the movement, Q20).
    for (path, form) in [
        (
            "stock_movements",
            "name=Stock+follows+movements&ev.create=1&ev.update=1&watch=quantity&watch=item\
             &a.0.do=update_linked&a.0.link=item&a.0.s.0.f=stock&a.0.s.0.m=add\
             &a.0.s.0.v.k=sub&a.0.s.0.v.0.k=coalesce&a.0.s.0.v.0.0.k=field&a.0.s.0.v.0.0.v=quantity\
             &a.0.s.0.v.0.1.k=number&a.0.s.0.v.0.1.v=0\
             &a.0.s.0.v.1.k=coalesce&a.0.s.0.v.1.0.k=field&a.0.s.0.v.1.0.v=old%3Aquantity\
             &a.0.s.0.v.1.1.k=number&a.0.s.0.v.1.1.v=0&run_as=writer",
        ),
        (
            "stock_movements",
            "name=Stock+back+on+deletion&ev.delete=1\
             &a.0.do=update_linked&a.0.link=item&a.0.s.0.f=stock&a.0.s.0.m=subtract\
             &a.0.s.0.v.k=coalesce&a.0.s.0.v.0.k=field&a.0.s.0.v.0.v=quantity\
             &a.0.s.0.v.1.k=number&a.0.s.0.v.1.v=0&run_as=writer",
        ),
        // 2. An item that falls below its minimum: a mail to the
        //    administrators of the workspace (Q21: no address in the sample).
        (
            "items",
            "name=Low+stock&ev.update=1&watch=stock\
             &c.0.f=stock&c.0.op=lt&c.0.v.k=field&c.0.v.v=minimum_stock\
             &a.0.do=send_mail&a.0.r.0.k=role&a.0.r.0.v=admin\
             &a.0.subj=Low+stock%3A+%7Bname%7D\
             &a.0.text=%7Bname%7D+%28%7Bnumber%7D%29+has+%7Bstock%7D+in+stock%3B+the+minimum+is+%7Bminimum_stock%7D.\
             &a.0.subj_other=Wenig+Bestand%3A+%7Bname%7D\
             &a.0.text_other=%7Bname%7D+%28%7Bnumber%7D%29+hat+noch+%7Bstock%7D%3B+das+Minimum+ist+%7Bminimum_stock%7D.\
             &run_as=writer",
        ),
    ] {
        post(
            site,
            &mut olga,
            &format!("{APP}/t/{path}/automations"),
            form,
        )
        .await;
    }
    // 3. An order that is placed goes out as a PDF (exit criterion: a
    //    purchase order PDF made and mailed by a rule). "State is Ordered"
    //    is a test of a choice option, which the editor keeps as it is.
    let ordered = scalar_text(
        &site.t,
        "SELECT o.id::text FROM meta.choice_option o JOIN meta.field f ON f.id = o.field_id \
         WHERE f.workspace_id = 4 AND f.internal_name = 'state' AND o.label = 'Ordered'",
    )
    .await;
    let condition = format!(
        r#"{{"op": "eq", "left": {{"op": "field", "name": "state"}}, "right": {{"op": "lit", "type": "choice", "value": {ordered}}}}}"#
    );
    post(
        site,
        &mut olga,
        &format!("{APP}/t/purchase_orders/automations"),
        &format!(
            "name=Send+the+order&ev.update=1&watch=state&c.raw={}\
             &a.0.do=send_mail&a.0.r.0.k=role&a.0.r.0.v=admin\
             &a.0.subj=Purchase+order+%7Bnumber%7D&a.0.text=Purchase+order+%7Bnumber%7D+is+placed%3B+the+PDF+is+attached.\
             &a.0.subj_other=Bestellung+%7Bnumber%7D&a.0.text_other=Die+Bestellung+%7Bnumber%7D+ist+aufgegeben%3B+das+PDF+liegt+bei.\
             &a.0.print=purchase_order&run_as=writer",
            base64_url(&condition)
        ),
    )
    .await;
    // 4. Nightly proposals: a server script on a schedule (Q21) — it runs
    //    only where the operator has switched server scripts on, so the
    //    automation comes switched off.
    post(
        site,
        &mut olga,
        &format!("{APP}/scripts"),
        "name=Nightly+proposals&kind=server",
    )
    .await;
    post(
        site,
        &mut olga,
        &format!("{APP}/scripts/nightly_proposals/publish"),
        &format!(
            "name=Nightly+proposals&internal_name=nightly_proposals&rev=1&source={}",
            encode(NIGHTLY_PROPOSALS)
        ),
    )
    .await;
    post(
        site,
        &mut olga,
        &format!("{APP}/t/items/automations"),
        "name=Nightly+proposals+%28needs+server+scripts%29&on=schedule&cron=0+2+*+*+*&tz=Europe%2FBerlin\
         &c.0.f=stock&c.0.op=lt&c.0.v.k=field&c.0.v.v=minimum_stock\
         &a.0.do=run_script&a.0.script=nightly_proposals",
    )
    .await;
    patch(
        site,
        &mut olga,
        &format!("{APP}/t/items/automations/nightly_proposals_needs_server_scripts/enabled"),
        "rev=1&enabled=0",
    )
    .await;
    // The data model laid out from left to right (plan 7.6): what is
    // looked up, the items, what moves them, the orders.
    for (table, x, y) in [
        ("categories", 40, 40),
        ("storage_locations", 40, 300),
        ("items", 340, 40),
        ("stock_movements", 340, 420),
        ("order_lines", 640, 40),
        ("purchase_orders", 940, 40),
        ("suppliers", 940, 360),
    ] {
        put(
            site,
            &mut olga,
            &format!("{APP}/model/positions"),
            &format!("table={table}&x={x}&y={y}"),
        )
        .await;
    }
    olga
}

/// A condition the editor keeps as it is: its JSON, base64 for the URL.
fn base64_url(text: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(text)
}

/// The nightly proposals (server script, Q21): for an item below its
/// minimum, a line on today's draft order for twice the minimum less what
/// is there — unless the draft has one for the item already.
const NIGHTLY_PROPOSALS: &str = r#"// Runs on the server, each night, for every item below its minimum stock.
export default async function (input) {
  const item = input.record;
  const today = new Date().toISOString().slice(0, 10);
  const number = `PROP-${today}`;
  let order = await nx.table('purchase_orders').where({ number }).first();
  if (!order) {
    order = await nx.table('purchase_orders').create({ number, ordered_on: today });
  }
  const lines = await nx.table('order_lines').where({ order: order.id, item: item.id }).all();
  if (lines.length) return;
  const missing = Number(item.fields.minimum_stock ?? 0) * 2 - Number(item.fields.stock ?? 0);
  await nx.table('order_lines').create({ order: order.id, item: item.id, quantity: String(missing) });
}
"#;

/// The button script of the view "Stock": one piece out of stock — a stock
/// movement; the automation "Stock follows movements" lowers the stock.
/// The custom component of the dashboard: the items with the least stock,
/// each with its stock against its minimum.
const RUNNING_LOW: &str = r#"/**
 * The items with the least stock, each with a bar of its stock against its
 * minimum. ctx.props.count says how many (5 if not given).
 * @param {nx.ComponentContext} ctx
 */
export default async function (ctx) {
  const count = Number(ctx.props.count || 5);
  const items = await ctx.nx.table('items').orderBy('stock').limit(count).all();
  const list = ctx.root.querySelector('ul');
  for (const item of items) {
    const stock = Number(item.fields.stock ?? 0);
    const minimum = Number(item.fields.minimum_stock ?? 0);
    const row = document.createElement('li');
    const name = document.createElement('span');
    name.textContent = `${item.fields.name}: ${stock} / ${minimum}`;
    const bar = document.createElement('meter');
    bar.min = 0;
    bar.max = Math.max(minimum * 2, stock, 1);
    bar.low = minimum;
    bar.value = stock;
    row.append(name, bar);
    list.append(row);
  }
}
"#;

const RUNNING_LOW_TEMPLATE: &str = "<ul class=\"low\"></ul>";

const RUNNING_LOW_STYLE: &str = ".low { list-style: none; margin: 0; padding: 0; }\n\
.low li { display: flex; justify-content: space-between; gap: 0.5rem; padding: 0.2rem 0; }\n\
meter { width: 8rem; }";

const DATA_SHEET: &str = "Hex bolt M8 x 40, DIN 933, steel 8.8, zinc plated.\n\
Tightening torque 25 Nm. Data sheet of the sample.";

const TAKE_ONE_OUT: &str = r#"/**
 * Takes one piece of the item out of stock: a stock movement of -1. The
 * automation "Stock follows movements" lowers the item's stock with it.
 * @param {nx.ButtonContext} ctx
 */
export default async function (ctx) {
  const item = await nx.record('items', ctx.record);
  const stock = Number(item.fields.stock ?? 0);
  if (!(await nx.ui.confirm(`Take one "${item.fields.name}" out of stock (${stock} now)?`))) return;
  await nx.table('stock_movements').create({
    item: item.id,
    moved_at: new Date().toISOString(),
    quantity: '-1',
    note: `Taken out by ${nx.user.name}`,
  });
  const now = await item.reload();
  nx.ui.toast(`${now.fields.name}: ${now.fields.stock} in stock.`);
  nx.ui.refresh();
}
"#;

/// The purchase order: its number above every page, the supplier and the
/// dates, the lines as a table that goes on over pages, the page number.
const ORDER_LAYOUT: &[(&str, &str)] = &[
    ("p.paper", "a4"),
    ("p.header", "18"),
    ("p.footer", "8"),
    ("b.header.0.kind", "text"),
    ("b.header.0.text", "Purchase order {number}"),
    ("b.header.0.other", "Bestellung {number}"),
    ("b.header.0.size", "14"),
    ("b.header.0.bold", "1"),
    ("b.body.0.kind", "fields"),
    ("b.body.0.fields", "supplier"),
    ("b.body.0.fields", "ordered_on"),
    ("b.body.0.fields", "delivery_on"),
    ("b.body.0.fields", "state"),
    ("b.body.0.columns", "2"),
    ("b.body.1.kind", "spacer"),
    ("b.body.1.height", "6"),
    ("b.body.2.kind", "list"),
    ("b.body.2.field", "lines"),
    ("b.body.2.col.0.field", "item"),
    ("b.body.2.col.0.width", "4"),
    ("b.body.2.col.1.field", "quantity"),
    ("b.body.2.col.1.align", "right"),
    ("b.body.2.col.1.total", "sum"),
    ("b.body.2.col.2.field", "price"),
    ("b.body.2.col.2.align", "right"),
    ("b.footer.0.kind", "page_number"),
    ("b.footer.0.align", "right"),
];

/// The stock list of a storage location: its items by number.
const STOCK_LAYOUT: &[(&str, &str)] = &[
    ("p.paper", "a4"),
    ("p.header", "15"),
    ("p.footer", "8"),
    ("b.header.0.kind", "text"),
    ("b.header.0.text", "Stock list {name}"),
    ("b.header.0.other", "Bestandsliste {name}"),
    ("b.header.0.size", "14"),
    ("b.header.0.bold", "1"),
    ("b.body.0.kind", "text"),
    ("b.body.0.text", "{notes}"),
    ("b.body.1.kind", "list"),
    ("b.body.1.field", "items"),
    ("b.body.1.col.0.field", "number"),
    ("b.body.1.col.1.field", "name"),
    ("b.body.1.col.1.width", "3"),
    ("b.body.1.col.2.field", "stock"),
    ("b.body.1.col.2.align", "right"),
    ("b.body.1.col.2.total", "sum"),
    ("b.body.1.col.3.field", "minimum_stock"),
    ("b.body.1.col.3.align", "right"),
    ("b.body.1.sort.0", "number"),
    ("b.footer.0.kind", "page_number"),
    ("b.footer.0.align", "right"),
];

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The words of a PDF.
fn text(pdf: &[u8]) -> String {
    let doc = lopdf::Document::load_mem(pdf).expect("a PDF");
    let pages: Vec<u32> = doc.get_pages().keys().copied().collect();
    doc.extract_text(&pages)
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The words of each page of a PDF.
fn page_texts(pdf: &[u8]) -> Vec<String> {
    let doc = lopdf::Document::load_mem(pdf).expect("a PDF");
    doc.get_pages()
        .keys()
        .map(|&n| {
            doc.extract_text(&[n])
                .unwrap()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

fn bundle() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/samples/inventory.zip")
}

#[tokio::test]
#[ignore = "writes assets/samples/inventory.zip; run it when the bundle has to be made anew"]
async fn make_the_inventory_bundle() {
    let site = site().await;
    build(&site).await;
    let written = site.files.backup(&site.t.db, 4, &bundle()).await.unwrap();
    // The data sheet of the documents area (plan 7.4).
    assert_eq!(written.documents, 1);
    println!("{} bytes written to {}", written.bytes, bundle().display());
}

#[tokio::test]
async fn the_sample_is_installed_from_the_binary_and_belongs_to_whoever_installs_it() {
    let site = site().await;
    with_administrators(&site).await;
    let mut plain = Browser::of(&site, "olga").await;
    let mut olga = plain.htmx(&site, None).await;

    // The page of the organization offers it.
    let page = plain.get(&site, "/o/1").await;
    assert!(
        page.body.contains("hx-post=\"/o/1/samples/inventory\""),
        "{}",
        page.body
    );
    assert!(
        page.body
            .contains("Install the sample workspace “Inventory”")
    );
    let users = site.t.count("SELECT count(*) FROM meta.usr").await;

    let installed = olga.post(&site, "/o/1/samples/inventory", "").await;
    assert_eq!(
        installed.status,
        StatusCode::NO_CONTENT,
        "{}",
        installed.body
    );
    assert_eq!(installed.header("hx-redirect"), "/w/4");
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();

    // Seven tables in one app, with their records.
    let home = plain.get(&site, "/w/4").await;
    assert_eq!(home.status, StatusCode::OK);
    assert!(home.body.contains("Inventory"));
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(t.internal_name, ',' ORDER BY t.id) FROM meta.tbl t WHERE t.workspace_id = 4"
        )
        .await,
        "categories,storage_locations,suppliers,items,purchase_orders,order_lines,stock_movements"
    );
    for (table, rows) in [
        ("categories", 3),
        ("storage_locations", 3),
        ("suppliers", 2),
        ("items", 5),
        ("purchase_orders", 2),
        ("order_lines", 3),
        ("stock_movements", 4),
    ] {
        assert_eq!(
            site.t
                .count(&format!("SELECT count(*) FROM ws_4_v.{table}"))
                .await,
            rows,
            "{table}"
        );
    }
    // The items as a person sees them: the link by its label, the numbers, the state of an order.
    let items = plain.get(&site, "/w/4/a/inventory/t/items/v/all").await;
    assert_eq!(items.status, StatusCode::OK, "{}", items.body);
    assert!(
        items.body.contains("Hex bolt M8") && items.body.contains(">Fasteners</a>"),
        "{}",
        items.body
    );
    assert!(items.body.contains("F-1001") && items.body.contains("420"));
    let orders = plain
        .get(&site, "/w/4/a/inventory/t/purchase_orders/v/all")
        .await;
    assert!(orders.body.contains(">Received</span>") && orders.body.contains("Bolt &amp; Nut Ltd"));
    // An item with the lists of what links to it.
    let item = plain.get(&site, "/w/4/a/inventory/t/items/r/1").await;
    assert!(
        item.body.contains("Movements") && item.body.contains("Order lines"),
        "{}",
        item.body
    );
    // The saved view came along, grouped.
    let grouped = plain
        .get(&site, "/w/4/a/inventory/t/items/v/by_category")
        .await;
    assert_eq!(grouped.status, StatusCode::OK);
    assert!(grouped.body.contains("nx-group"), "{}", grouped.body);
    // The button script on the rows of "Stock", published, and its module.
    let stock = plain.get(&site, "/w/4/a/inventory/t/items/v/stock").await;
    assert_eq!(stock.status, StatusCode::OK, "{}", stock.body);
    assert!(
        stock.body.contains(">Take one out</button>")
            && stock
                .body
                .contains("data-nx-script=\"/_nx/w/4/a/inventory/scripts/take_one_out.js?v=1\""),
        "{}",
        stock.body
    );
    let module = plain
        .get(&site, "/_nx/w/4/a/inventory/scripts/take_one_out.js?v=1")
        .await;
    assert!(
        module.body.contains("nx.table('stock_movements').create(")
            && module.body.contains("item.reload()"),
        "{}",
        module.body
    );
    // The orders as a board by their state and as a calendar of deliveries.
    let board = plain
        .get(&site, "/w/4/a/inventory/t/purchase_orders/v/by_state")
        .await;
    assert_eq!(board.status, StatusCode::OK, "{}", board.body);
    assert!(
        board.body.contains("id=\"nx-board\"") && board.body.contains("PO-2026-002"),
        "{}",
        board.body
    );
    let calendar = plain
        .get(
            &site,
            "/w/4/a/inventory/t/purchase_orders/v/deliveries?at=2026-04-28&span=month",
        )
        .await;
    assert_eq!(calendar.status, StatusCode::OK, "{}", calendar.body);
    assert!(
        calendar.body.contains("id=\"nx-calendar\"") && calendar.body.contains("PO-2026-002"),
        "{}",
        calendar.body
    );
    // On a time line from order to delivery, grouped by supplier (0.6).
    let timeline = plain
        .get(
            &site,
            "/w/4/a/inventory/t/purchase_orders/v/timeline?at=2026-04-01&span=month",
        )
        .await;
    assert_eq!(timeline.status, StatusCode::OK, "{}", timeline.body);
    for shown in [
        "id=\"nx-gantt\"",
        "PO-2026-001",
        "PO-2026-002",
        "Werkzeug Müller",
    ] {
        assert!(timeline.body.contains(shown), "{shown}: {}", timeline.body);
    }
    // The suppliers on a map: without tiles here, their places listed.
    let map = plain.get(&site, "/w/4/a/inventory/t/suppliers/v/map").await;
    assert_eq!(map.status, StatusCode::OK, "{}", map.body);
    assert!(
        map.body
            .contains("<td>London</td><td>51.507400</td><td>-0.127800</td>"),
        "{}",
        map.body
    );
    // The dashboard: three numbers, the chart, and the items of a category.
    let dashboard = plain.get(&site, "/w/4/a/inventory/pages/dashboard").await;
    assert_eq!(dashboard.status, StatusCode::OK, "{}", dashboard.body);
    // The custom component, and the data sheet in its folder.
    assert!(
        dashboard.body.contains(
            "data-src=\"/_nx/w/4/a/inventory/components/running_low.json?v=1\" data-props=\"{&quot;count&quot;:&quot;5&quot;}\""
        ),
        "{}",
        dashboard.body
    );
    let parts = plain
        .get(
            &site,
            "/_nx/w/4/a/inventory/components/running_low.json?v=1",
        )
        .await;
    assert!(
        parts.body.contains("<ul class=\\\"low\\\"></ul>"),
        "{}",
        parts.body
    );
    let sheets = plain.get(&site, "/w/4/documents?folder=1").await;
    assert!(sheets.body.contains("Data sheets"), "{}", sheets.body);
    assert!(sheets.body.contains("hex-bolt-m8.txt"), "{}", sheets.body);
    assert!(
        dashboard.body.contains("Stock at a glance"),
        "{}",
        dashboard.body
    );
    let items = plain
        .get(&site, "/w/4/a/inventory/pages/dashboard/c/2")
        .await;
    assert!(items.body.contains("nx-metric-value"), "{}", items.body);
    let chart = plain
        .get(&site, "/w/4/a/inventory/pages/dashboard/c/5")
        .await;
    assert!(chart.body.contains("id=\"nx-chart\""), "{}", chart.body);
    let offered = plain
        .get(&site, "/w/4/a/inventory/pages/dashboard/c/6")
        .await;
    let first = offered
        .body
        .split("<option value=\"#")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("a category on offer")
        .to_string();
    let all = plain
        .get(&site, "/w/4/a/inventory/pages/dashboard/c/7")
        .await;
    let some = plain
        .get(
            &site,
            &format!("/w/4/a/inventory/pages/dashboard/c/7?category=%23{first}"),
        )
        .await;
    let rows = |body: &str| body.matches("<tr data-id=").count();
    assert!(rows(&some.body) >= 1, "{}", some.body);
    assert!(rows(&some.body) < rows(&all.body), "{}", some.body);
    // And their print layouts: an order, and the stock list of a place.
    let order = plain
        .get(
            &site,
            "/w/4/a/inventory/t/purchase_orders/r/1/print/purchase_order",
        )
        .await;
    assert_eq!(order.status, StatusCode::OK, "{}", order.body);
    let words = text(&order.bytes);
    assert!(
        words.contains("Purchase order PO-2026-001")
            && words.contains("Bolt & Nut Ltd")
            && words.contains("Hex bolt M8"),
        "{words}"
    );
    let stock = plain
        .get(
            &site,
            "/w/4/a/inventory/t/storage_locations/r/1/print/stock_list",
        )
        .await;
    assert_eq!(stock.status, StatusCode::OK, "{}", stock.body);
    let words = text(&stock.bytes);
    assert!(
        words.contains("Stock list Shelf A") && words.contains("F-1001") && words.contains("500"),
        "{words}"
    );
    // In German the app is called by its German name. The German names of
    // tables and fields came along too; the pages do not show them yet.
    site.t
        .owner_sql("UPDATE meta.usr SET locale = 'de' WHERE email = 'olga@example.org'")
        .await;
    let german = plain.get(&site, "/w/4/a/inventory").await;
    assert!(
        german.body.contains("<span>Lager</span>"),
        "{}",
        german.body
    );
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(object_kind || ':' || count, ' ' ORDER BY object_kind) FROM \
             (SELECT object_kind, count(*) FROM meta.translation WHERE workspace_id = 4 AND locale = 'de' GROUP BY 1) x"
        )
        .await,
        "app:1 field:22 tbl:7"
    );
    site.t
        .owner_sql("UPDATE meta.usr SET locale = 'en' WHERE email = 'olga@example.org'")
        .await;

    // Everything belongs to Olga: no one of the bundle became a user here, and she alone is a member.
    assert_eq!(site.t.count("SELECT count(*) FROM meta.usr").await, users);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(DISTINCT u.email, ',') FROM ws_4_v.items i JOIN meta.usr u ON u.id = i.created_by"
        )
        .await,
        "olga@example.org"
    );
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT string_agg(u.email || ':' || m.base_role, ',') FROM meta.membership m JOIN meta.usr u ON u.id = m.user_id WHERE m.workspace_id = 4"
        )
        .await,
        "olga@example.org:admin"
    );
    // The unique number is unique here too, and a new item continues the numbers.
    let twice = olga
        .post(
            &site,
            "/w/4/a/inventory/t/items/records?view=all",
            "_form=1&back=&f.name=Copy&f.number=F-1001",
        )
        .await;
    assert_eq!(
        twice.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        twice.body
    );
    let made = olga
        .post(
            &site,
            "/w/4/a/inventory/t/items/records?view=all",
            "_form=1&back=&f.name=New+item&f.number=N-1",
        )
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    // The refused record used up a number, as sequences do: the new one is behind the old ones.
    assert!(site.t.count("SELECT max(id) FROM ws_4_v.items").await > 5);

    // Installed twice, there are two; someone who administers nothing installs none.
    let again = olga.post(&site, "/o/1/samples/inventory", "").await;
    assert_eq!(again.header("hx-redirect"), "/w/5");
    let mut alice = Browser::of(&site, "alice").await;
    let mut as_alice = alice.htmx(&site, None).await;
    let before = site.t.count("SELECT count(*) FROM meta.workspace").await;
    let refused = as_alice.post(&site, "/o/1/samples/inventory", "").await;
    assert!(
        matches!(
            refused.status,
            StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
        ),
        "{}",
        refused.status
    );
    assert_eq!(
        olga.post(&site, "/o/1/samples/nothing", "").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        site.t.count("SELECT count(*) FROM meta.workspace").await,
        before
    );
}

/// The exit criterion of 0.2: an order whose lines fill more than a page
/// is printed in English and in German, with its number above every page
/// and the heading of its lines again on every page they go on to.
#[tokio::test]
async fn a_long_purchase_order_prints_on_several_pages_in_both_languages() {
    let site = site().await;
    with_administrators(&site).await;
    let mut olga = Browser::of(&site, "olga").await;
    let mut installer = olga.htmx(&site, None).await;
    let installed = installer.post(&site, "/o/1/samples/inventory", "").await;
    assert_eq!(
        installed.status,
        StatusCode::NO_CONTENT,
        "{}",
        installed.body
    );
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    for n in 0..70 {
        let item = n % 5 + 1;
        post(
            &site,
            &mut installer,
            "/w/4/a/inventory/t/order_lines/records?view=all",
            &format!(
                "_form=1&back=&f.order=%231&f.item=%23{item}&f.quantity={}&f.price=1.50",
                n + 1
            ),
        )
        .await;
    }
    let address = "/w/4/a/inventory/t/purchase_orders/r/1/print/purchase_order";
    let english = olga.get(&site, address).await;
    assert_eq!(english.status, StatusCode::OK, "{}", english.body);
    assert_eq!(english.header("content-type"), "application/pdf");
    let pages = page_texts(&english.bytes);
    assert!(pages.len() >= 2, "{} pages", pages.len());
    let last = pages.len();
    for (n, words) in pages.iter().enumerate() {
        assert!(
            words.contains("Purchase order PO-2026-001"),
            "page {n}: {words}"
        );
        assert!(words.contains("Item Quantity Price"), "page {n}: {words}");
        assert!(
            words.contains(&format!("{} / {last}", n + 1))
                || words.contains(&format!("{} of {last}", n + 1)),
            "page {n}: {words}"
        );
    }
    // Every line is there, and the sum of the quantities under the last: 500 + 500 + 70·71/2.
    let all = pages.join(" ");
    assert!(all.contains("3,485"), "{all}");

    // The same order for someone who reads German.
    site.t
        .owner_sql("UPDATE meta.usr SET locale = 'de' WHERE email = 'olga@example.org'")
        .await;
    let german = olga.get(&site, address).await;
    assert_eq!(german.status, StatusCode::OK, "{}", german.body);
    let pages = page_texts(&german.bytes);
    assert!(pages.len() >= 2, "{} pages", pages.len());
    for (n, words) in pages.iter().enumerate() {
        assert!(
            words.contains("Bestellung PO-2026-001"),
            "page {n}: {words}"
        );
        assert!(words.contains("Artikel Menge Preis"), "page {n}: {words}");
    }
    let all = pages.join(" ");
    assert!(
        all.contains("3.485") && all.contains("Lieferant") && all.contains("Liefertermin"),
        "{all}"
    );
}

#[tokio::test]
async fn the_samples_automations_keep_the_stock_mail_low_stock_and_send_orders() {
    let sink = smtp_sink().await;
    let site = site_mailing(sink.port).await;
    with_administrators(&site).await;
    let mut olga = Browser::of(&site, "olga").await;
    let mut olga = olga.htmx(&site, None).await;
    let installed = olga.post(&site, "/o/1/samples/inventory", "").await;
    assert_eq!(
        installed.status,
        StatusCode::NO_CONTENT,
        "{}",
        installed.body
    );
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    let stock = |number: &'static str| {
        scalar_text(
            &site.t,
            Box::leak(
                format!("SELECT stock::text FROM ws_4_v.items WHERE number = '{number}'")
                    .into_boxed_str(),
            ),
        )
    };
    // The sample's stocks are as they were made.
    assert_eq!(stock("F-1002").await, "80");

    // A movement in the form: the stock follows, and it is low — a mail to
    // the administrators of the workspace.
    let moved = olga
        .post(
            &site,
            &format!("{APP}/t/stock_movements/records?view=all"),
            "_form=1&back=&f.item=%232&f.quantity=5&f.note=Found+some",
        )
        .await;
    assert!(moved.status.is_success(), "{}", moved.body);
    assert_eq!(stock("F-1002").await, "85");
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT (payload->>'to') || ' | ' || (payload->>'subject') FROM meta.job WHERE kind = 'mail.send'"
        )
        .await,
        "olga@example.org | Low stock: Hex nut M8"
    );
    // Deleted again: the stock goes back.
    let movement: i64 = site
        .t
        .count("SELECT max(id) FROM ws_4_v.stock_movements")
        .await;
    let gone = olga
        .delete(
            &site,
            &format!("{APP}/t/stock_movements/records?id={movement}"),
        )
        .await;
    assert!(gone.status.is_success(), "{}", gone.body);
    assert_eq!(stock("F-1002").await, "80");

    // An order that is placed: its PDF goes out by mail once the change is saved.
    let rev = site
        .t
        .count("SELECT rev FROM ws_4_v.purchase_orders WHERE number = 'PO-2026-001'")
        .await;
    let placed = olga
        .json(
            &site,
            axum::http::Method::PATCH,
            &format!("{APP}/t/purchase_orders/records?view=all"),
            &format!(r#"{{"rows":[{{"id":1,"rev":{rev},"set":{{"state":"Ordered"}}}}]}}"#),
        )
        .await;
    assert!(placed.status.is_success(), "{}", placed.body);
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT payload->'action'->>'attach' FROM meta.job WHERE kind = 'automations.after_commit'"
        )
        .await,
        "purchase_order"
    );
    // The worker makes the PDF and the mails go out with it (exit criterion
    // of 0.5: a purchase order PDF made and mailed by a rule).
    let config = no50kyear_core::config::Mail {
        host: "127.0.0.1".into(),
        port: sink.port,
        security: no50kyear_core::config::MailSecurity::Off,
        login: None,
        from: "no-reply@example.org".into(),
        per_hour: 500,
    };
    let mailer = std::sync::Arc::new(
        no50kyear_auth::Mailer::new(&config, "https://data.example.org").unwrap(),
    );
    let worker = no50kyear_jobs::Worker::new(
        site.t.db.clone(),
        no50kyear_jobs::Registry::new()
            .register(
                no50kyear_records::hooks::AFTER_COMMIT_JOB,
                no50kyear_web::view::print::automation_job(
                    site.files.clone(),
                    no50kyear_catalog::CatalogCache::new(),
                ),
            )
            .register(
                no50kyear_jobs::mail::MAIL_JOB,
                no50kyear_jobs::mail::job(Some(mailer), 500),
            ),
        no50kyear_jobs::Options {
            poll: std::time::Duration::from_millis(20),
            ..no50kyear_jobs::Options::default()
        },
    );
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(worker.run(stopped));
    let with_pdf = || {
        sink.mails()
            .iter()
            .filter(|m| m.contains("application/pdf"))
            .count()
    };
    for _ in 0..1000 {
        if with_pdf() > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    stop.send(true).unwrap();
    running.await.unwrap().unwrap();
    let mails = sink.mails();
    let order = mails
        .iter()
        .find(|m| m.contains("application/pdf"))
        .unwrap_or_else(|| panic!("no mail with the PDF: {mails:?}"));
    assert!(order.contains("To: <olga@example.org>"), "{order}");
    assert!(
        order.contains("filename=\"Purchase order PO-2026-001.pdf\""),
        "{order}"
    );

    // The nightly proposals: there, switched off, with no schedule.
    assert_eq!(
        scalar_text(
            &site.t,
            "SELECT kind || ' ' || enabled FROM meta.automation WHERE internal_name = 'nightly_proposals_needs_server_scripts'"
        )
        .await,
        "schedule false"
    );
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM meta.job_schedule WHERE workspace_id = 4")
            .await,
        0
    );
}

/// Two installs at the same moment (PROGRESS Q158 a, b): each makes choice
/// fields with keys to the options of the instance, which two changes once
/// locked in opposite order; now the second waits for the first. And a
/// batch settles the follow-ups of the tables it made in its transaction:
/// nothing is left for the job, every index is there and valid.
#[tokio::test]
async fn two_samples_installed_at_once_both_arrive_settled() {
    let site = site().await;
    with_administrators(&site).await;
    let mut olga = Browser::of(&site, "olga").await.htmx(&site, None).await;
    let mut again = olga.clone();
    let (first, second) = tokio::join!(
        olga.post(&site, "/o/1/samples/inventory", ""),
        again.post(&site, "/o/1/samples/inventory", ""),
    );
    for installed in [&first, &second] {
        assert_eq!(
            installed.status,
            StatusCode::NO_CONTENT,
            "{}",
            installed.body
        );
    }
    let mut made = [first.header("hx-redirect"), second.header("hx-redirect")];
    made.sort_unstable();
    assert_eq!(made, ["/w/4", "/w/5"]);
    for ws in [4, 5] {
        assert_eq!(
            site.t
                .count(&format!(
                    "SELECT count(*) FROM meta.structure_followup WHERE workspace_id = {ws} AND state <> 'ready'"
                ))
                .await,
            0,
            "workspace {ws}"
        );
        // The indexes the fields ask for, built in the transaction.
        assert!(
            site.t
                .count(&format!(
                    "SELECT count(*) FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid \
                     JOIN pg_namespace n ON n.oid = c.relnamespace \
                     WHERE n.nspname = 'ws_{ws}' AND c.relname ~ '^f_[0-9]+_(uq|ix)$' AND i.indisvalid"
                ))
                .await
                > 0
        );
        assert_eq!(
            site.t
                .count(&format!(
                    "SELECT count(*) FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid \
                     JOIN pg_namespace n ON n.oid = c.relnamespace \
                     WHERE n.nspname = 'ws_{ws}' AND NOT i.indisvalid"
                ))
                .await,
            0
        );
    }
}
