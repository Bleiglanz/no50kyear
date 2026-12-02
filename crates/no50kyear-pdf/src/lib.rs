// SPDX-License-Identifier: MIT OR Apache-2.0

//! Print layouts as PDF (plan 3.7, spike S5): a layout ([`PrintDef`]) and
//! the values of one record, already read as their reader may and written
//! as text in the reader's language ([`Data`]), become Typst markup and then
//! a PDF — in the process, without files or network.
//!
//! **No text of a user or a builder is ever written into the markup.** The
//! markup is made from the layout's structure alone (numbers, positions,
//! choices from fixed lists); every name, value and text goes into
//! `/data.json`, which the markup reads with `json()` and prints as strings,
//! which Typst never reads as markup. There is nothing to escape.
//!
//! Compiling is synchronous and takes milliseconds to a second: callers in
//! async code run it with `spawn_blocking`.

mod world;

use chrono::Datelike;
use no50kyear_core::error::Error;
use no50kyear_core::i18n::Locale;
use no50kyear_core::print::{Align, Paper, Part, Placed, PrintBlock, PrintDef, Typeface, fill};
pub use no50kyear_core::print::{Data, List, Shown, page_words};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fmt::Write;

pub use world::IMAGES_MAX;

/// A PDF and how many pages it has.
#[derive(Debug, Clone)]
pub struct Printed {
    pub pdf: Vec<u8>,
    pub pages: usize,
}

/// Typst refused the markup made here, or lopdf a PDF: a defect, for the log.
#[derive(Debug)]
struct Failed(String);

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "printing failed: {}", self.0)
    }
}

impl std::error::Error for Failed {}

fn failed(detail: impl std::fmt::Display) -> Error {
    Error::internal(Failed(detail.to_string()))
}

/// The layout with the record's data as a PDF.
pub fn render(def: &PrintDef, data: &Data) -> Result<Printed, Error> {
    let mut made = Markup::new(data);
    let markup = made.document(def);
    let today = typst::foundations::Datetime::from_ymd(
        data.today.year(),
        data.today.month() as u8,
        data.today.day() as u8,
    )
    .ok_or_else(|| failed("date"))?;
    let doc = world::Doc::new(
        markup,
        serde_json::to_vec(&made.json()).map_err(failed)?,
        made.images,
        today,
    );
    let compiled = typst::compile::<typst_layout::PagedDocument>(&doc);
    // Typst keeps what it worked out for the next compilation; a server
    // keeps nothing of one document for the next.
    let result = compiled.output.map_err(|e| {
        failed(
            e.iter()
                .map(|d| d.message.to_string())
                .collect::<Vec<_>>()
                .join("; "),
        )
    });
    let printed = result.and_then(|document| {
        let pages = document.pages().len();
        typst_pdf::pdf(&document, &typst_pdf::PdfOptions::default())
            .map(|pdf| Printed { pdf, pages })
            .map_err(|e| {
                failed(
                    e.iter()
                        .map(|d| d.message.to_string())
                        .collect::<Vec<_>>()
                        .join("; "),
                )
            })
    });
    comemo::evict(0);
    printed
}

/// The markup of a document and the data it reads, made together.
struct Markup<'a> {
    data: &'a Data,
    texts: Vec<String>,
    fields: Vec<[String; 2]>,
    lists: Vec<Value>,
    image_paths: Vec<String>,
    images: Vec<Vec<u8>>,
}

fn align(a: Align) -> &'static str {
    match a {
        Align::Left => "left",
        Align::Center => "center",
        Align::Right => "right",
    }
}

impl<'a> Markup<'a> {
    fn new(data: &'a Data) -> Self {
        Self {
            data,
            texts: Vec::new(),
            fields: Vec::new(),
            lists: Vec::new(),
            image_paths: Vec::new(),
            images: Vec::new(),
        }
    }

    fn json(&self) -> Value {
        json!({
            "title": self.data.title,
            "page": self.data.page,
            "texts": self.texts,
            "fields": self.fields,
            "lists": self.lists,
            "images": self.image_paths,
        })
    }

    /// A text of the data, by its place.
    fn text(&mut self, text: String) -> String {
        self.texts.push(text);
        format!("lines(d.texts.at({}))", self.texts.len() - 1)
    }

    fn document(&mut self, def: &PrintDef) -> String {
        let p = &def.page;
        let lang = match self.data.locale {
            Locale::De => "de",
            Locale::En => "en",
        };
        let font = match p.typeface {
            Typeface::Sans => "Noto Sans",
            Typeface::Serif => "Libertinus Serif",
        };
        let paper = match p.paper {
            Paper::A4 => "a4",
            Paper::A5 => "a5",
            Paper::Letter => "us-letter",
        };
        let [top, right, bottom, left] = p.margin;
        let header = self.part(def, Part::Header);
        let footer = self.part(def, Part::Footer);
        let body = format!("{}{}", self.placed(def, Part::Body), self.blocks(&def.body));
        let mut m = String::new();
        m.push_str("#let d = json(\"/data.json\")\n");
        // A text with line breaks keeps them.
        m.push_str("#let lines(s) = s.split(\"\\n\").join(linebreak())\n");
        m.push_str("#set document(title: d.title)\n");
        writeln!(
            m,
            "#set text(font: \"{font}\", size: {}pt, lang: \"{lang}\", fallback: true)",
            p.size.clamp(6, 24)
        )
        .unwrap();
        writeln!(
            m,
            "#set page(paper: \"{paper}\", flipped: {}, margin: (top: {}mm, right: {right}mm, bottom: {}mm, left: {left}mm), \
             header-ascent: 4mm, footer-descent: 4mm, header: {header}, footer: {footer})",
            p.landscape,
            top + p.header,
            bottom + p.footer,
        )
        .unwrap();
        m.push_str("#set table(stroke: none, inset: (x: 4pt, y: 3pt))\n");
        m.push_str("#set par(spacing: 0.8em)\n");
        m.push_str(&body);
        m
    }

    fn part(&mut self, def: &PrintDef, part: Part) -> String {
        let placed = self.placed(def, part);
        let blocks = def.part(part);
        if blocks.is_empty() && placed.is_empty() {
            "none".to_string()
        } else {
            format!("[{placed}{}]", self.blocks(blocks))
        }
    }

    /// The placed blocks of a part (plan 7.7): an area as high as the part
    /// (the body: down to its lowest placed block), each block put at its
    /// spot in a box of its size. Only numbers are written into the markup.
    fn placed(&mut self, def: &PrintDef, part: Part) -> String {
        let placed: Vec<&Placed> = def.placed_in(part).collect();
        if placed.is_empty() {
            return String::new();
        }
        let height = match part {
            Part::Body => placed.iter().map(|p| p.bottom()).max().unwrap_or(0),
            _ => def.page.area(part).1,
        };
        let mut m = format!("#block(width: 100%, height: {height}mm, breakable: false)[\n");
        for p in placed {
            let inner = self.block(&p.block);
            let size = match p.height {
                Some(h) => format!("height: {h}mm, clip: true, "),
                None => String::new(),
            };
            writeln!(
                m,
                "#place(top + left, dx: {}mm, dy: {}mm, box(width: {}mm, {size})[{inner}])",
                p.x, p.y, p.width
            )
            .unwrap();
        }
        m.push_str("]\n");
        m
    }

    fn blocks(&mut self, blocks: &[PrintBlock]) -> String {
        let mut m = String::new();
        for b in blocks {
            m.push_str(&self.block(b));
            m.push('\n');
        }
        m
    }

    fn block(&mut self, b: &PrintBlock) -> String {
        let data = self.data;
        match b {
            PrintBlock::Text {
                text,
                other,
                size,
                bold,
                align: a,
            } => {
                let lang = data.locale.code();
                let chosen = other.get(lang).filter(|t| !t.is_empty()).unwrap_or(text);
                let filled = fill(chosen, |name| {
                    data.fields
                        .get(name)
                        .map(|f| f.text.clone())
                        .unwrap_or_default()
                });
                let t = self.text(filled);
                let size = size
                    .map(|s| format!("size: {}pt, ", s.clamp(6, 48)))
                    .unwrap_or_default();
                let weight = if *bold { "weight: \"bold\", " } else { "" };
                format!(
                    "#block(width: 100%, align({})[#text({size}{weight}{t})])",
                    align(*a)
                )
            }
            PrintBlock::Fields { fields, columns } => {
                let from = self.fields.len();
                for name in fields {
                    if let Some(f) = data.fields.get(name) {
                        self.fields.push([f.label.clone(), f.text.clone()]);
                    }
                }
                let to = self.fields.len();
                if from == to {
                    return String::new();
                }
                let cols = vec!["auto, 1fr"; (*columns).clamp(1, 4) as usize].join(", ");
                format!(
                    "#grid(columns: ({cols}), column-gutter: 8pt, row-gutter: 6pt, \
                     ..d.fields.slice({from}, {to}).map(f => (strong(lines(f.at(0))), lines(f.at(1)))).flatten())"
                )
            }
            PrintBlock::Image {
                field,
                width,
                align: a,
            } => {
                let Some(bytes) = data.images.get(field) else {
                    return String::new();
                };
                if self.images.len() >= IMAGES_MAX {
                    return String::new();
                }
                self.images.push(bytes.clone());
                self.image_paths
                    .push(world::image_path(self.images.len() - 1));
                format!(
                    "#align({})[#image(d.images.at({}), width: {}mm)]",
                    align(*a),
                    self.image_paths.len() - 1,
                    (*width).clamp(5, 300)
                )
            }
            PrintBlock::List { field, columns, .. } => {
                let Some(list) = data.lists.get(field) else {
                    return String::new();
                };
                // The columns the reader may read.
                let shown: Vec<_> = columns
                    .iter()
                    .filter(|c| list.labels.contains_key(&c.field))
                    .collect();
                if shown.is_empty() {
                    return String::new();
                }
                let pick = |row: &HashMap<String, String>| -> Vec<String> {
                    shown
                        .iter()
                        .map(|c| row.get(&c.field).cloned().unwrap_or_default())
                        .collect()
                };
                let totals = shown.iter().any(|c| c.total.is_some());
                self.lists.push(json!({
                    "labels": pick(&list.labels),
                    "rows": list.rows.iter().map(pick).collect::<Vec<_>>(),
                    "totals": pick(&list.totals),
                }));
                let at = self.lists.len() - 1;
                let widths: Vec<String> = shown
                    .iter()
                    .map(|c| format!("{}fr", c.width.clamp(1, 12)))
                    .collect();
                let aligns: Vec<&str> = shown.iter().map(|c| align(c.align)).collect();
                let mut s = format!(
                    "#table(columns: ({}), align: ({}),\n  \
                     table.header(repeat: true, ..d.lists.at({at}).labels.map(l => strong(lines(l)))),\n  \
                     table.hline(stroke: 0.6pt),\n  \
                     ..d.lists.at({at}).rows.flatten().map(lines),\n",
                    widths.join(", "),
                    aligns.join(", ")
                );
                if totals {
                    writeln!(
                        s,
                        "  table.hline(stroke: 0.6pt),\n  ..d.lists.at({at}).totals.map(v => strong(lines(v))),"
                    )
                    .unwrap();
                }
                s.push(')');
                s
            }
            PrintBlock::Columns { columns } => {
                if columns.is_empty() {
                    return String::new();
                }
                let inner: Vec<String> = columns
                    .iter()
                    .map(|c| format!("[{}]", self.blocks(c)))
                    .collect();
                format!(
                    "#grid(columns: ({}), column-gutter: 8mm, {})",
                    vec!["1fr"; inner.len()].join(", "),
                    inner.join(", ")
                )
            }
            PrintBlock::Spacer { height } => format!("#v({}mm)", (*height).min(200)),
            PrintBlock::PageBreak => "#pagebreak(weak: true)".to_string(),
            PrintBlock::PageNumber { align: a } => format!(
                "#align({})[#context [#d.page.at(0)#counter(page).display()#d.page.at(1)#counter(page).final().first()#d.page.at(2)]]",
                align(*a)
            ),
        }
    }
}

/// Several PDFs one after the other in one: a document per record of a
/// view, or a document with the PDFs attached to its record.
pub fn join(parts: &[Vec<u8>]) -> Result<Vec<u8>, Error> {
    use lopdf::{Document, Object, ObjectId};
    use std::collections::BTreeMap;
    if parts.len() == 1 {
        return Ok(parts[0].clone());
    }
    let mut max_id = 1;
    let mut pages: Vec<(ObjectId, Object)> = Vec::new();
    let mut objects: BTreeMap<ObjectId, Object> = BTreeMap::new();
    for bytes in parts {
        let mut doc = Document::load_mem(bytes).map_err(failed)?;
        doc.renumber_objects_with(max_id);
        max_id = doc.max_id + 1;
        for (_, id) in doc.get_pages() {
            pages.push((id, doc.get_object(id).map_err(failed)?.to_owned()));
        }
        objects.extend(doc.objects);
    }
    let mut out = Document::with_version("1.7");
    let mut catalog: Option<(ObjectId, Object)> = None;
    let mut root: Option<(ObjectId, Object)> = None;
    for (id, object) in objects {
        match object.type_name().unwrap_or(b"") {
            b"Catalog" => {
                if catalog.is_none() {
                    catalog = Some((id, object));
                }
            }
            b"Pages" => {
                if let Ok(dict) = object.as_dict() {
                    let mut dict = dict.clone();
                    if let Some((_, Object::Dictionary(old))) = &root {
                        dict.extend(old);
                    }
                    root = Some((root.as_ref().map_or(id, |r| r.0), Object::Dictionary(dict)));
                }
            }
            // Pages are put back below; outlines and the structure tree
            // belong to the parts, not to the whole.
            b"Page" | b"Outlines" | b"Outline" | b"StructTreeRoot" | b"StructElem" => {}
            _ => {
                out.objects.insert(id, object);
            }
        }
    }
    let (Some((catalog_id, catalog)), Some((pages_id, pages_root))) = (catalog, root) else {
        return Err(failed("no pages"));
    };
    for (id, object) in &pages {
        if let Ok(dict) = object.as_dict() {
            let mut dict = dict.clone();
            dict.set("Parent", pages_id);
            dict.remove(b"StructParents");
            out.objects.insert(*id, Object::Dictionary(dict));
        }
    }
    if let Ok(dict) = pages_root.as_dict() {
        let mut dict = dict.clone();
        dict.set("Count", pages.len() as u32);
        dict.set(
            "Kids",
            pages
                .iter()
                .map(|(id, _)| Object::Reference(*id))
                .collect::<Vec<_>>(),
        );
        out.objects.insert(pages_id, Object::Dictionary(dict));
    }
    if let Ok(dict) = catalog.as_dict() {
        let mut dict = dict.clone();
        dict.set("Pages", pages_id);
        for key in [
            &b"Outlines"[..],
            b"StructTreeRoot",
            b"MarkInfo",
            b"Names",
            b"Dests",
        ] {
            dict.remove(key);
        }
        out.objects.insert(catalog_id, Object::Dictionary(dict));
    }
    out.trailer.set("Root", catalog_id);
    out.max_id = out.objects.keys().map(|(n, _)| *n).max().unwrap_or(0);
    out.renumber_objects();
    out.compress();
    let mut bytes = Vec::new();
    out.save_to(&mut bytes).map_err(failed)?;
    Ok(bytes)
}

/// The number of pages of a PDF, if it can be read.
pub fn pages(pdf: &[u8]) -> Option<usize> {
    lopdf::Document::load_mem(pdf)
        .ok()
        .map(|d| d.get_pages().len())
}

#[cfg(test)]
mod tests;
