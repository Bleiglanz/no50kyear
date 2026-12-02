// SPDX-License-Identifier: MIT OR Apache-2.0

use super::*;
use chrono::NaiveDate;
use no50kyear_core::catalog::Aggregate;
use no50kyear_core::print::PrintColumn;
use std::collections::HashMap;

fn layout() -> PrintDef {
    no50kyear_core::document::decode(&json!({
        "v": 1,
        "page": {"paper": "a4", "header": 20, "footer": 8},
        "header": [{"kind": "columns", "columns": [
            [{"kind": "image", "field": "logo", "width": 30}],
            [{"kind": "text", "text": "Purchase order {number}", "other": {"de": "Bestellung {number}"}, "bold": true, "size": 14, "align": "right"}]
        ]}],
        "body": [
            {"kind": "fields", "fields": ["supplier", "secret", "ordered_on"], "columns": 2},
            {"kind": "spacer", "height": 4},
            {"kind": "list", "field": "lines", "columns": [
                {"field": "item", "width": 6},
                {"field": "cost", "width": 2, "align": "right"},
                {"field": "amount", "width": 2, "align": "right", "total": "sum"}
            ]},
            {"kind": "text", "text": "Notes:\n{notes}"}
        ],
        "footer": [{"kind": "page_number", "align": "right"}]
    }))
    .unwrap()
}

fn png() -> Vec<u8> {
    // The smallest PNG there is: one white pixel.
    vec![
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x08, 0xd7, 0x63, 0xf8,
        0xff, 0xff, 0x3f, 0x00, 0x05, 0xfe, 0x02, 0xfe, 0xdc, 0xcc, 0x59, 0xe7, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ]
}

fn data(locale: Locale, lines: usize, supplier: &str) -> Data {
    let shown = |label: &str, text: &str| Shown {
        label: label.into(),
        text: text.into(),
    };
    let mut list = List::default();
    // "cost" is a field the reader may not read: no label, no column.
    list.labels.insert("item".into(), "Item".into());
    list.labels.insert("amount".into(), "Amount".into());
    for n in 0..lines {
        list.rows.push(HashMap::from([
            ("item".to_string(), format!("Bolt {n}")),
            ("amount".to_string(), format!("{n}.00")),
            ("cost".to_string(), "hidden".to_string()),
        ]));
    }
    list.totals.insert("amount".into(), "1,234.00".into());
    Data {
        locale,
        title: format!("Order {supplier}"),
        page: page_words(if locale == Locale::De {
            "Seite {page} von {pages}"
        } else {
            "Page {page} of {pages}"
        }),
        fields: HashMap::from([
            ("number".to_string(), shown("Number", "PO-7")),
            ("supplier".to_string(), shown("Supplier", supplier)),
            ("ordered_on".to_string(), shown("Ordered on", "26.11.2026")),
            (
                "notes".to_string(),
                shown("Notes", "first line\nsecond line"),
            ),
        ]),
        lists: HashMap::from([("lines".to_string(), list)]),
        images: HashMap::from([("logo".to_string(), png())]),
        today: NaiveDate::from_ymd_opt(2026, 11, 26).unwrap(),
    }
}

/// The text of a PDF as lopdf reads it.
fn text(pdf: &[u8]) -> String {
    let doc = lopdf::Document::load_mem(pdf).unwrap();
    let pages: Vec<u32> = doc.get_pages().keys().copied().collect();
    // Words as they stand, whatever lines they were set on.
    doc.extract_text(&pages)
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn a_record_is_printed_with_its_lists_over_pages() {
    let printed = render(&layout(), &data(Locale::En, 150, "Müller & Söhne")).unwrap();
    assert!(printed.pdf.starts_with(b"%PDF-"));
    let n = printed.pages;
    assert!(n >= 3, "{n} pages");
    assert_eq!(pages(&printed.pdf), Some(n));
    let text = text(&printed.pdf);
    assert!(text.contains("Purchase order PO-7"), "{text}");
    assert!(text.contains("Müller & Söhne"));
    assert!(text.contains(&format!("Page 1 of {n}")));
    assert!(text.contains(&format!("Page {n} of {n}")));
    assert!(text.contains("Bolt 149"));
    // The head of the list on every page, the total once.
    assert_eq!(text.matches("Amount").count(), n);
    assert_eq!(text.matches("1,234.00").count(), 1);
    // What the reader may not read is not there.
    assert!(!text.contains("hidden"));
    assert!(text.contains("second line"));
}

#[test]
fn texts_are_printed_in_the_readers_language() {
    let printed = render(&layout(), &data(Locale::De, 3, "x")).unwrap();
    let text = text(&printed.pdf);
    assert!(text.contains("Bestellung PO-7"), "{text}");
    assert!(text.contains("Seite 1 von 1"));
}

#[test]
fn values_are_never_read_as_markup() {
    let evil = "*bold* #panic(\"boom\") ] [ $x$ \\ <l> @r // c = h #{ \"{\" }";
    let mut d = data(Locale::En, 2, evil);
    d.fields.get_mut("number").unwrap().text = "#pagebreak() #pagebreak()".into();
    d.lists
        .get_mut("lines")
        .unwrap()
        .labels
        .insert("item".into(), "])#panic()".into());
    let printed = render(&layout(), &d).unwrap();
    assert_eq!(printed.pages, 1);
    let text = text(&printed.pdf);
    assert!(text.contains("#panic(\"boom\")"), "{text}");
    assert!(text.contains("#pagebreak() #pagebreak()"), "{text}");
}

#[test]
fn an_empty_layout_and_missing_data_still_print() {
    let mut d = data(Locale::En, 0, "x");
    d.images.clear();
    d.lists.clear();
    d.fields.clear();
    let printed = render(&layout(), &d).unwrap();
    assert_eq!(printed.pages, 1);
    let printed = render(&PrintDef::default(), &d).unwrap();
    assert_eq!(printed.pages, 1);
}

#[test]
fn documents_are_joined_into_one() {
    let a = render(&layout(), &data(Locale::En, 150, "a")).unwrap();
    let b = render(&layout(), &data(Locale::En, 2, "b")).unwrap().pdf;
    let joined = join(&[a.pdf.clone(), b, a.pdf]).unwrap();
    assert_eq!(pages(&joined), Some(2 * a.pages + 1));
    let text = text(&joined);
    // Each part counts its own pages.
    assert!(text.contains("Page 1 of 1"));
    assert_eq!(
        text.matches(&format!("Page {0} of {0}", a.pages)).count(),
        2
    );
    assert!(
        join(&[b"no pdf".to_vec()]).is_ok(),
        "one part is given back as it is"
    );
    assert!(join(&[b"no pdf".to_vec(), b"none".to_vec()]).is_err());
}

#[test]
fn page_words_split_around_the_numbers() {
    assert_eq!(page_words("Page {page} of {pages}"), ["Page ", " of ", ""]);
    assert_eq!(page_words("{page}/{pages}"), ["", "/", ""]);
    assert_eq!(page_words("x"), ["x", "", ""]);
}

#[test]
fn a_total_and_columns_come_from_the_layout() {
    let def = PrintDef {
        body: vec![PrintBlock::List {
            field: "lines".into(),
            columns: vec![PrintColumn {
                field: "amount".into(),
                width: 1,
                align: Align::Right,
                total: Some(Aggregate::Sum),
            }],
            filter: None,
            sort: Vec::new(),
        }],
        ..PrintDef::default()
    };
    let text = text(&render(&def, &data(Locale::En, 2, "x")).unwrap().pdf);
    assert!(
        text.contains("1,234.00") && !text.contains("Bolt"),
        "{text}"
    );
}

#[test]
fn placed_blocks_stand_at_their_spot_and_the_flow_begins_below_them() {
    let with = |placed: serde_json::Value| -> PrintDef {
        let mut def = layout();
        def.placed = serde_json::from_value(placed).unwrap();
        def
    };
    let plain = render(&layout(), &data(Locale::En, 150, "x")).unwrap();
    // A placed block in the header is printed on every page; one in the
    // body stands on the first page, and the list begins below it.
    let def = with(json!([
        {"part": "header", "x": 120, "y": 2, "width": 60, "block": {"kind": "text", "text": "Placed head {number}"}},
        {"part": "body", "x": 100, "y": 150, "width": 80, "height": 40, "block": {"kind": "text", "text": "Window {supplier}"}}
    ]));
    let printed = render(&def, &data(Locale::En, 150, "Müller")).unwrap();
    let words = text(&printed.pdf);
    assert_eq!(
        words.matches("Placed head PO-7").count(),
        printed.pages,
        "{words}"
    );
    assert_eq!(words.matches("Window Müller").count(), 1, "{words}");
    let first = |pdf: &[u8]| {
        let doc = lopdf::Document::load_mem(pdf).unwrap();
        doc.extract_text(&[1]).unwrap().matches("Bolt").count()
    };
    let (moved, before) = (first(&printed.pdf), first(&plain.pdf));
    assert!(
        moved > 0 && moved < before,
        "the list begins below the placed block: {moved} rows on the first page, {before} without"
    );
    // A box with a height cuts off what does not fit (the text stays in
    // the file, hidden: the markup says so). Only numbers reach the markup.
    let def = with(json!([
        {"part": "body", "x": 7, "y": 3, "width": 30, "height": 5, "block": {"kind": "text", "text": "] #panic() ["}}
    ]));
    let d = data(Locale::En, 1, "x");
    let markup = Markup::new(&d).document(&def);
    assert!(
        markup.contains(
            "#place(top + left, dx: 7mm, dy: 3mm, box(width: 30mm, height: 5mm, clip: true, )"
        ),
        "{markup}"
    );
    assert!(!markup.contains("panic"), "{markup}");
    assert_eq!(render(&def, &d).unwrap().pages, 1);
}
