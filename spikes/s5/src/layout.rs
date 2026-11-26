// SPDX-License-Identifier: MIT OR Apache-2.0

//! A print layout as JSON and its translation into Typst markup.
//!
//! The rule that keeps this safe: **no text of a user or a builder is ever
//! written into the markup.** The markup is made from the structure of the
//! layout only (numbers, field positions, choices from fixed lists); every
//! label, value and literal text goes into `/data.json`, which the markup
//! reads with `json()` and puts on the page as strings — Typst shows a string
//! as it is, it does not read it as markup.

use serde::Deserialize;
use std::fmt::Write;

#[derive(Debug, Deserialize)]
pub struct Layout {
    pub v: u32,
    pub page: Page,
    #[serde(default)]
    pub header: Vec<Block>,
    #[serde(default)]
    pub body: Vec<Block>,
    #[serde(default)]
    pub footer: Vec<Block>,
}

#[derive(Debug, Deserialize)]
pub struct Page {
    pub paper: Paper,
    /// Margins in millimetres: top, right, bottom, left.
    pub margin: [u32; 4],
    /// Height of the header and the footer in millimetres; they lie in the margins.
    #[serde(default)]
    pub header: u32,
    #[serde(default)]
    pub footer: u32,
    #[serde(default = "ten")]
    pub font_size: u32,
}

fn ten() -> u32 {
    10
}

#[derive(Debug, Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum Paper {
    A4,
    A5,
    Letter,
}

#[derive(Debug, Deserialize, Clone, Copy, Default)]
#[serde(rename_all = "lowercase")]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Block {
    /// A text with `{field}` placeholders.
    Text {
        text: String,
        #[serde(default)]
        size: Option<u32>,
        #[serde(default)]
        bold: bool,
        #[serde(default)]
        align: Align,
    },
    /// The value of one field, with or without its label.
    Field {
        field: String,
        #[serde(default)]
        label: bool,
    },
    /// Fields with their labels, in columns.
    Fields { fields: Vec<String>, columns: u32 },
    /// A picture: a file of the record (`field`) or of the layout (`asset`).
    Image {
        #[serde(default)]
        field: Option<String>,
        #[serde(default)]
        asset: Option<String>,
        width: u32,
    },
    /// The records of a list (link many) as a table that breaks over pages.
    Table {
        list: String,
        columns: Vec<Column>,
    },
    /// Blocks side by side.
    Columns { columns: Vec<Vec<Block>> },
    Spacer { mm: u32 },
    PageBreak,
    /// "Page x of y".
    PageNumber {
        #[serde(default)]
        align: Align,
    },
}

#[derive(Debug, Deserialize)]
pub struct Column {
    pub field: String,
    #[serde(default = "one")]
    pub width: u32,
    #[serde(default)]
    pub align: Align,
    /// sum, count, min, max — shown in the row below the table.
    #[serde(default)]
    pub total: Option<String>,
}

fn one() -> u32 {
    1
}

/// What the markup needs from the data, collected while the markup is made:
/// texts in the order they are used, tables, images.
#[derive(Default)]
pub struct Needs {
    pub texts: Vec<String>,
    pub fields: Vec<String>,
    pub tables: Vec<(String, Vec<String>, Vec<Option<String>>)>,
    pub images: Vec<(Option<String>, Option<String>)>,
}

fn align(a: Align) -> &'static str {
    match a {
        Align::Left => "left",
        Align::Center => "center",
        Align::Right => "right",
    }
}

pub fn markup(layout: &Layout, lang: &str) -> (String, Needs) {
    let mut n = Needs::default();
    let p = &layout.page;
    let paper = match p.paper {
        Paper::A4 => "a4",
        Paper::A5 => "a5",
        Paper::Letter => "us-letter",
    };
    let mut m = String::new();
    let [top, right, bottom, left] = p.margin;
    writeln!(m, "#let d = json(\"/data.json\")").unwrap();
    writeln!(m, "#set document(title: d.title)").unwrap();
    writeln!(
        m,
        "#set text(font: \"Libertinus Serif\", size: {}pt, lang: \"{lang}\")",
        p.font_size
    )
    .unwrap();
    let header = blocks(&layout.header, &mut n);
    let footer = blocks(&layout.footer, &mut n);
    writeln!(
        m,
        "#set page(paper: \"{paper}\", margin: (top: {}mm, right: {right}mm, bottom: {}mm, left: {left}mm), \
         header-ascent: 4mm, footer-descent: 4mm, header: [{header}], footer: [{footer}])",
        top + p.header,
        bottom + p.footer
    )
    .unwrap();
    writeln!(m, "#set table(stroke: none, inset: (x: 4pt, y: 3pt))").unwrap();
    m.push_str(&blocks(&layout.body, &mut n));
    (m, n)
}

fn blocks(list: &[Block], n: &mut Needs) -> String {
    let mut m = String::new();
    for b in list {
        m.push_str(&block(b, n));
        m.push('\n');
    }
    m
}

fn text_ref(n: &mut Needs, text: String) -> String {
    n.texts.push(text);
    format!("d.texts.at({})", n.texts.len() - 1)
}

fn block(b: &Block, n: &mut Needs) -> String {
    match b {
        Block::Text {
            text,
            size,
            bold,
            align: a,
        } => {
            let t = text_ref(n, text.clone());
            let size = size.map(|s| format!(", size: {s}pt")).unwrap_or_default();
            let weight = if *bold { ", weight: \"bold\"" } else { "" };
            format!("#align({})[#text({}{size}{weight})]", align(*a), t)
        }
        Block::Field { field, label } => {
            n.fields.push(field.clone());
            let at = n.fields.len() - 1;
            if *label {
                format!("#strong(d.fields.at({at}).at(0)): #d.fields.at({at}).at(1)")
            } else {
                format!("#d.fields.at({at}).at(1)")
            }
        }
        Block::Fields { fields, columns } => {
            let from = n.fields.len();
            n.fields.extend(fields.iter().cloned());
            let to = n.fields.len();
            let cols = vec!["auto, 1fr"; (*columns).max(1) as usize].join(", ");
            format!(
                "#grid(columns: ({cols}), column-gutter: 6pt, row-gutter: 5pt, \
                 ..d.fields.slice({from}, {to}).map(f => (strong(f.at(0)), f.at(1))).flatten())"
            )
        }
        Block::Image {
            field,
            asset,
            width,
        } => {
            n.images.push((field.clone(), asset.clone()));
            // The path is made by the data step (it knows the picture's kind).
            format!(
                "#if d.images.at({i}) != none {{ image(d.images.at({i}), width: {width}mm) }}",
                i = n.images.len() - 1
            )
        }
        Block::Table { list, columns } => {
            n.tables.push((
                list.clone(),
                columns.iter().map(|c| c.field.clone()).collect(),
                columns.iter().map(|c| c.total.clone()).collect(),
            ));
            let t = n.tables.len() - 1;
            let widths: Vec<String> = columns.iter().map(|c| format!("{}fr", c.width)).collect();
            let aligns: Vec<&str> = columns.iter().map(|c| align(c.align)).collect();
            let has_totals = columns.iter().any(|c| c.total.is_some());
            let mut s = format!(
                "#table(columns: ({}), align: ({}),\n  table.header(repeat: true, ..d.tables.at({t}).labels.map(l => strong(l))),\n  table.hline(stroke: 0.6pt),\n  ..d.tables.at({t}).rows.flatten(),\n",
                widths.join(", "),
                aligns.join(", ")
            );
            if has_totals {
                writeln!(
                    s,
                    "  table.hline(stroke: 0.6pt),\n  ..d.tables.at({t}).totals.map(v => strong(v)),"
                )
                .unwrap();
            }
            s.push(')');
            s
        }
        Block::Columns { columns } => {
            let inner: Vec<String> = columns
                .iter()
                .map(|c| format!("[{}]", blocks(c, n)))
                .collect();
            format!(
                "#grid(columns: ({}), column-gutter: 8mm, {})",
                vec!["1fr"; columns.len()].join(", "),
                inner.join(", ")
            )
        }
        Block::Spacer { mm } => format!("#v({mm}mm)"),
        Block::PageBreak => "#pagebreak()".to_string(),
        Block::PageNumber { align: a } => format!(
            "#align({})[#context [#d.page.at(0)#counter(page).display()#d.page.at(1)#counter(page).final().first()#d.page.at(2)]]",
            align(*a)
        ),
    }
}
