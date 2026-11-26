// SPDX-License-Identifier: MIT OR Apache-2.0

//! Spike S5: print layouts as JSON → Typst markup + data → PDF, in-process.
//! Writes into `out/` and prints the measurements of RESULT.md.

mod layout;
mod world;

use chrono::NaiveDate;
use no50kyear_core::format;
use no50kyear_core::i18n::Locale;
use serde_json::{Value as J, json};
use std::collections::HashMap;
use std::time::Instant;

/// A value of the spike's records. Exact numbers are decimal strings.
#[derive(Clone)]
enum Val {
    Text(String),
    Int(i64),
    Money(i64), // cents
    Date(NaiveDate),
    Picture(Vec<u8>),
}

#[derive(Clone, Default)]
struct Record {
    /// field → (English label, German label, value)
    fields: HashMap<String, (&'static str, &'static str, Val)>,
    lists: HashMap<String, Vec<Record>>,
}

fn cents(c: i64) -> String {
    let sign = if c < 0 { "-" } else { "" };
    format!("{sign}{}.{:02}", c.abs() / 100, c.abs() % 100)
}

fn show(l: Locale, v: &Val) -> String {
    match v {
        Val::Text(t) => t.clone(),
        Val::Int(i) => format::integer(l, *i),
        Val::Money(c) => format::decimal(l, &cents(*c)),
        Val::Date(d) => format::date(l, *d),
        Val::Picture(_) => String::new(),
    }
}

fn label(l: Locale, r: &Record, f: &str) -> String {
    r.fields
        .get(f)
        .map(|(en, de, _)| if l == Locale::De { *de } else { *en }.to_string())
        .unwrap_or_default()
}

fn value(l: Locale, r: &Record, f: &str) -> String {
    r.fields.get(f).map(|(_, _, v)| show(l, v)).unwrap_or_default()
}

/// `{field}` → the value as the reader's language writes it.
fn fill(l: Locale, r: &Record, text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        match rest[at..].find('}') {
            Some(end) => {
                out.push_str(&value(l, r, &rest[at + 1..at + end]));
                rest = &rest[at + end + 1..];
            }
            None => {
                out.push_str(&rest[at..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

fn kind(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\x89PNG") {
        "png"
    } else if bytes.starts_with(b"\xff\xd8") {
        "jpg"
    } else {
        "svg"
    }
}

/// The data a layout's markup reads, and the pictures it shows.
fn data(
    l: Locale,
    needs: &layout::Needs,
    r: &Record,
    title: &str,
    assets: &HashMap<&str, Vec<u8>>,
) -> (Vec<u8>, Vec<(String, Vec<u8>)>) {
    let (before, mid, after) = match l {
        Locale::De => ("Seite ", " von ", ""),
        Locale::En => ("Page ", " of ", ""),
    };
    let mut images = Vec::new();
    let image_paths: Vec<J> = needs
        .images
        .iter()
        .map(|(field, asset)| {
            let bytes = match (field, asset) {
                (Some(f), _) => match r.fields.get(f) {
                    Some((_, _, Val::Picture(b))) => Some(b.clone()),
                    _ => None,
                },
                (None, Some(a)) => assets.get(a.as_str()).cloned(),
                _ => None,
            };
            match bytes {
                Some(b) => {
                    let path = format!("/img/{}.{}", images.len(), kind(&b));
                    images.push((path.clone(), b));
                    J::String(path)
                }
                None => J::Null,
            }
        })
        .collect();
    let tables: Vec<J> = needs
        .tables
        .iter()
        .map(|(list, cols, totals)| {
            let rows = r.lists.get(list).cloned().unwrap_or_default();
            let first = rows.first().cloned().unwrap_or_default();
            let labels: Vec<String> = cols.iter().map(|c| label(l, &first, c)).collect();
            let cells: Vec<Vec<String>> = rows
                .iter()
                .map(|row| cols.iter().map(|c| value(l, row, c)).collect())
                .collect();
            let sums: Vec<String> = cols
                .iter()
                .zip(totals)
                .map(|(c, t)| match t.as_deref() {
                    Some("sum") => {
                        let mut total = 0i64;
                        for row in &rows {
                            match row.fields.get(c) {
                                Some((_, _, Val::Money(v) | Val::Int(v))) => total += v,
                                _ => {}
                            }
                        }
                        match first.fields.get(c) {
                            Some((_, _, Val::Money(_))) => show(l, &Val::Money(total)),
                            _ => show(l, &Val::Int(total)),
                        }
                    }
                    Some("count") => format::integer(l, rows.len() as i64),
                    _ => String::new(),
                })
                .collect();
            json!({ "labels": labels, "rows": cells, "totals": sums })
        })
        .collect();
    let d = json!({
        "title": title,
        "page": [before, mid, after],
        "texts": needs.texts.iter().map(|t| fill(l, r, t)).collect::<Vec<_>>(),
        "fields": needs.fields.iter().map(|f| [label(l, r, f), value(l, r, f)]).collect::<Vec<_>>(),
        "tables": tables,
        "images": image_paths,
    });
    (serde_json::to_vec(&d).unwrap(), images)
}

fn render(
    lay: &layout::Layout,
    l: Locale,
    r: &Record,
    title: &str,
    assets: &HashMap<&str, Vec<u8>>,
) -> Result<(Vec<u8>, usize), String> {
    let lang = if l == Locale::De { "de" } else { "en" };
    let (markup, needs) = layout::markup(lay, lang);
    let (bytes, images) = data(l, &needs, r, title, assets);
    let doc = world::Doc::new(markup.clone(), bytes, images);
    let compiled = typst::compile::<typst_layout::PagedDocument>(&doc);
    let document = compiled.output.map_err(|e| {
        format!(
            "{:?}\n--- markup ---\n{markup}",
            e.iter().map(|d| d.message.to_string()).collect::<Vec<_>>()
        )
    })?;
    let pages = document.pages().len();
    // Typst memoizes across compilations; a server keeps nothing of one document for the next.
    if std::env::var_os("S5_KEEP_CACHE").is_none() {
        comemo::evict(0);
    }
    let pdf = typst_pdf::pdf(&document, &typst_pdf::PdfOptions::default())
        .map_err(|e| format!("{:?}", e.iter().map(|d| d.message.to_string()).collect::<Vec<_>>()))?;
    Ok((pdf, pages))
}

fn picture() -> Vec<u8> {
    let img = image::RgbImage::from_fn(240, 160, |x, y| {
        image::Rgb([(x % 256) as u8, (y * 255 / 160) as u8, 160])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

const LOGO: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="40" viewBox="0 0 120 40"><rect width="120" height="40" rx="6" fill="#1e3a5f"/><text x="60" y="26" font-size="16" text-anchor="middle" fill="#fff">Inventory</text></svg>"##;

fn purchase_order(lines: usize, supplier: &str) -> Record {
    let mut po = Record::default();
    let f = &mut po.fields;
    f.insert("number".into(), ("Number", "Nummer", Val::Text("PO-2026-0042".into())));
    f.insert("supplier".into(), ("Supplier", "Lieferant", Val::Text(supplier.into())));
    f.insert("ordered_on".into(), ("Ordered on", "Bestellt am", Val::Date(NaiveDate::from_ymd_opt(2026, 11, 26).unwrap())));
    f.insert("delivery".into(), ("Delivery by", "Liefern bis", Val::Date(NaiveDate::from_ymd_opt(2026, 12, 15).unwrap())));
    f.insert("status".into(), ("Status", "Status", Val::Text("Ordered".into())));
    f.insert("photo".into(), ("Photo", "Foto", Val::Picture(picture())));
    let rows = (1..=lines)
        .map(|n| {
            let mut line = Record::default();
            let qty = (n as i64 * 7) % 40 + 1;
            let price = 1234 + n as i64 * 517; // cents
            let g = &mut line.fields;
            g.insert("pos".into(), ("Pos.", "Pos.", Val::Int(n as i64)));
            g.insert("item".into(), ("Item", "Artikel", Val::Text(format!("Hex bolt M{} × {} mm, zinc plated", 4 + n % 8, 10 + n % 50))));
            g.insert("quantity".into(), ("Quantity", "Menge", Val::Int(qty)));
            g.insert("price".into(), ("Unit price", "Einzelpreis", Val::Money(price)));
            g.insert("amount".into(), ("Amount", "Betrag", Val::Money(price * qty)));
            line
        })
        .collect();
    po.lists.insert("lines".into(), rows);
    po
}

fn stock_list(items: usize) -> Record {
    let mut loc = Record::default();
    loc.fields.insert("name".into(), ("Location", "Lagerort", Val::Text("Hall 3 / Shelf B".into())));
    let rows = (1..=items)
        .map(|n| {
            let mut it = Record::default();
            let g = &mut it.fields;
            g.insert("sku".into(), ("SKU", "Artikelnr.", Val::Text(format!("HB-{n:05}"))));
            g.insert("name".into(), ("Item", "Artikel", Val::Text(format!("Item number {n} with a longer name that may wrap"))));
            g.insert("stock".into(), ("Stock", "Bestand", Val::Int((n as i64 * 37) % 5000)));
            g.insert("value".into(), ("Value", "Wert", Val::Money(n as i64 * 98765)));
            it
        })
        .collect();
    loc.lists.insert("items".into(), rows);
    loc
}

fn main() {
    let out = std::path::Path::new("out");
    std::fs::create_dir_all(out).unwrap();
    let po_layout: layout::Layout =
        serde_json::from_str(&std::fs::read_to_string("layouts/purchase_order.json").unwrap()).unwrap();
    let sl_layout: layout::Layout =
        serde_json::from_str(&std::fs::read_to_string("layouts/stock_list.json").unwrap()).unwrap();
    let assets: HashMap<&str, Vec<u8>> = [("logo", LOGO.to_vec())].into();

    // Fonts and library are made on first use: measured apart.
    let t = Instant::now();
    let _ = render(&po_layout, Locale::En, &purchase_order(1, "x"), "warm-up", &assets).unwrap();
    println!("first document (fonts, library): {:?}", t.elapsed());

    for (l, tag) in [(Locale::En, "en"), (Locale::De, "de")] {
        let po = purchase_order(60, "Schraubenwerk Müller & Söhne GmbH");
        let t = Instant::now();
        let (pdf, pages) = render(&po_layout, l, &po, "Purchase order PO-2026-0042", &assets).unwrap();
        println!("purchase order {tag}: 60 lines, {pages} pages, {} KB, {:?}", pdf.len() / 1024, t.elapsed());
        std::fs::write(out.join(format!("purchase_order_{tag}.pdf")), &pdf).unwrap();

        let sl = stock_list(300);
        let t = Instant::now();
        let (pdf, pages) = render(&sl_layout, l, &sl, "Stock list", &assets).unwrap();
        println!("stock list {tag}: 300 items, {pages} pages, {} KB, {:?}", pdf.len() / 1024, t.elapsed());
        std::fs::write(out.join(format!("stock_list_{tag}.pdf")), &pdf).unwrap();
    }

    // Text that would be markup if it were written into the markup.
    let evil = "*not bold* #panic(\"boom\") ] [ $x^2$ \\ <label> @ref // comment = heading";
    let po = purchase_order(2, evil);
    let (pdf, _) = render(&po_layout, Locale::En, &po, evil, &assets).unwrap();
    std::fs::write(out.join("injection.pdf"), &pdf).unwrap();
    println!("injection: rendered");

    // Many documents: 200 purchase orders of 10 lines, one at a time.
    let t = Instant::now();
    let mut parts = Vec::new();
    for n in 0..200 {
        let po = purchase_order(10, &format!("Supplier {n}"));
        parts.push(render(&po_layout, Locale::De, &po, "PO", &assets).unwrap().0);
    }
    let each = t.elapsed();
    println!("200 purchase orders of 10 lines: {:?} ({:?} each)", each, each / 200);

    // One file of them, joined with lopdf; and an attachment appended.
    let t = Instant::now();
    let joined = join(&parts);
    std::fs::write(out.join("batch_200.pdf"), &joined).unwrap();
    println!("joined with lopdf: {} KB, {:?}", joined.len() / 1024, t.elapsed());
    let po = std::fs::read(out.join("purchase_order_en.pdf")).unwrap();
    let sl = std::fs::read(out.join("stock_list_en.pdf")).unwrap();
    std::fs::write(out.join("order_with_attachment.pdf"), join(&[po, sl])).unwrap();
}

/// Documents one after the other in one PDF (lopdf's merge example, shortened).
fn join(parts: &[Vec<u8>]) -> Vec<u8> {
    use lopdf::{Document, Object, ObjectId, dictionary};
    let mut max_id = 1;
    let mut pages: Vec<(ObjectId, Object)> = Vec::new();
    let mut objects: std::collections::BTreeMap<ObjectId, Object> = Default::default();
    for bytes in parts {
        let mut doc = Document::load_mem(bytes).unwrap();
        doc.renumber_objects_with(max_id);
        max_id = doc.max_id + 1;
        for (_, id) in doc.get_pages() {
            pages.push((id, doc.get_object(id).unwrap().to_owned()));
        }
        objects.extend(doc.objects);
    }
    let mut out = Document::with_version("1.7");
    let mut catalog: Option<(ObjectId, Object)> = None;
    let mut root_pages: Option<(ObjectId, Object)> = None;
    for (id, object) in objects {
        match object.type_name().unwrap_or(b"") {
            b"Catalog" => catalog = Some((catalog.map(|c| c.0).unwrap_or(id), object)),
            b"Pages" => {
                if let Ok(dict) = object.as_dict() {
                    let mut dict = dict.clone();
                    if let Some((_, ref old)) = root_pages {
                        if let Ok(old) = old.as_dict() {
                            dict.extend(old);
                        }
                    }
                    root_pages = Some((root_pages.as_ref().map(|p| p.0).unwrap_or(id), Object::Dictionary(dict)));
                }
            }
            b"Page" | b"Outlines" | b"Outline" => {}
            _ => {
                out.objects.insert(id, object);
            }
        }
    }
    let (pages_id, pages_obj) = root_pages.unwrap();
    for (id, object) in &pages {
        if let Ok(dict) = object.as_dict() {
            let mut dict = dict.clone();
            dict.set("Parent", pages_id);
            out.objects.insert(*id, Object::Dictionary(dict));
        }
    }
    let (catalog_id, catalog_obj) = catalog.unwrap();
    if let Ok(dict) = pages_obj.as_dict() {
        let mut dict = dict.clone();
        dict.set("Count", pages.len() as u32);
        dict.set("Kids", pages.iter().map(|(id, _)| Object::Reference(*id)).collect::<Vec<_>>());
        out.objects.insert(pages_id, Object::Dictionary(dict));
    }
    if let Ok(dict) = catalog_obj.as_dict() {
        let mut dict = dict.clone();
        dict.set("Pages", pages_id);
        dict.remove(b"Outlines");
        dict.remove(b"StructTreeRoot");
        dict.remove(b"MarkInfo");
        out.objects.insert(catalog_id, Object::Dictionary(dict));
    }
    out.trailer.set("Root", catalog_id);
    out.max_id = out.objects.len() as u32;
    out.renumber_objects();
    out.compress();
    let _ = dictionary! {};
    let mut bytes = Vec::new();
    out.save_to(&mut bytes).unwrap();
    bytes
}
