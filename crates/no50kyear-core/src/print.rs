// SPDX-License-Identifier: MIT OR Apache-2.0

//! A print layout (`meta.print_layout.def`, plan 3.7): the page, and blocks
//! in its header, its body and its footer. It says what is printed where;
//! who may read which field is decided when a record is printed, by the
//! record service, as for every other way out.
//!
//! A block can also be placed (plan 7.7): put at a spot of its part in
//! millimetres, with a width and perhaps a height, instead of one under
//! the other. Placed blocks of the body stand on the first page, and the
//! blocks that flow begin below them.
//!
//! Texts a builder writes into a layout (`Text` blocks) carry their
//! translations with them: the text in the workspace's main language and,
//! per other language, what is printed instead.

use crate::catalog::{Aggregate, ViewSort};
use crate::document::Document;
use crate::i18n::Locale;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

/// Most blocks of a layout, counting those inside columns.
pub const BLOCKS_MAX: usize = 200;
/// Most columns side by side, and of a list.
pub const COLUMNS_MAX: usize = 4;
pub const LIST_COLUMNS_MAX: usize = 12;
/// Most records of a list that are printed.
pub const LIST_ROWS_MAX: u32 = 2000;
/// The longest text of a block, in characters.
pub const TEXT_MAX: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Paper {
    #[default]
    A4,
    A5,
    Letter,
}

impl Paper {
    pub const ALL: [Paper; 3] = [Paper::A4, Paper::A5, Paper::Letter];

    pub fn as_str(self) -> &'static str {
        match self {
            Paper::A4 => "a4",
            Paper::A5 => "a5",
            Paper::Letter => "letter",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Typeface {
    #[default]
    Sans,
    Serif,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

impl Align {
    pub const ALL: [Align; 3] = [Align::Left, Align::Center, Align::Right];

    pub fn as_str(self) -> &'static str {
        match self {
            Align::Left => "left",
            Align::Center => "center",
            Align::Right => "right",
        }
    }
}

fn is_default<T: Default + PartialEq>(t: &T) -> bool {
    *t == T::default()
}

fn margin() -> [u32; 4] {
    [15, 15, 15, 20]
}
fn ten() -> u32 {
    10
}
fn five() -> u32 {
    5
}

/// The grids a designer can snap to, in millimetres.
pub const GRIDS: [u32; 4] = [1, 2, 5, 10];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrintPage {
    #[serde(default)]
    pub paper: Paper,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub landscape: bool,
    /// Millimetres: top, right, bottom, left.
    #[serde(default = "margin")]
    pub margin: [u32; 4],
    /// Height of the header and of the footer in millimetres: they lie
    /// inside the top and bottom margins, which grow by as much.
    #[serde(default)]
    pub header: u32,
    #[serde(default)]
    pub footer: u32,
    #[serde(default)]
    pub typeface: Typeface,
    /// Points.
    #[serde(default = "ten")]
    pub size: u32,
    /// Millimetres: the grid placed blocks snap to in the designer.
    #[serde(default = "five")]
    pub grid: u32,
}

impl PrintPage {
    /// Width and height of the paper as it lies, in millimetres.
    pub fn paper_size(&self) -> (u32, u32) {
        let (w, h) = match self.paper {
            Paper::A4 => (210, 297),
            Paper::A5 => (148, 210),
            Paper::Letter => (216, 279),
        };
        if self.landscape { (h, w) } else { (w, h) }
    }

    /// Width and height of the area of a part, in millimetres: between the
    /// left and right margins; the header and footer as high as set, the
    /// body what is left of the page between them.
    pub fn area(&self, part: Part) -> (u32, u32) {
        let (w, h) = self.paper_size();
        let [top, right, bottom, left] = self.margin;
        let width = w.saturating_sub(left + right);
        let height = match part {
            Part::Header => self.header,
            Part::Footer => self.footer,
            Part::Body => h.saturating_sub(top + bottom + self.header + self.footer),
        };
        (width, height)
    }
}

impl Default for PrintPage {
    fn default() -> Self {
        Self {
            paper: Paper::A4,
            landscape: false,
            margin: margin(),
            header: 0,
            footer: 0,
            typeface: Typeface::Sans,
            size: 10,
            grid: 5,
        }
    }
}

/// A column of a list of records.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrintColumn {
    /// Internal name of a field of the linked table.
    pub field: String,
    /// A share of the width (1 to 12).
    #[serde(default = "one")]
    pub width: u32,
    #[serde(default, skip_serializing_if = "is_default")]
    pub align: Align,
    /// What the row below the list says about the column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<Aggregate>,
}

fn one() -> u32 {
    1
}

/// One thing on the page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PrintBlock {
    /// A text in which `{field}` stands for the value of a field of the record.
    Text {
        text: String,
        /// Language code → the text in that language.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        other: BTreeMap<String, String>,
        /// Points; none: the size of the page.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<u32>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        bold: bool,
        #[serde(default, skip_serializing_if = "is_default")]
        align: Align,
    },
    /// Fields of the record with their names, in one to four columns.
    Fields {
        fields: Vec<String>,
        #[serde(default = "one")]
        columns: u32,
    },
    /// The first picture of a file field of the record.
    Image {
        field: String,
        /// Millimetres.
        width: u32,
        #[serde(default, skip_serializing_if = "is_default")]
        align: Align,
    },
    /// The records of a list of links (a `link_many` field) as a table that
    /// continues over pages with its head repeated.
    List {
        field: String,
        columns: Vec<PrintColumn>,
        /// An expression of the AST v1 about the linked table.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<Value>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        sort: Vec<ViewSort>,
    },
    /// Blocks side by side, of equal width; inside them no columns, lists
    /// or page breaks.
    Columns {
        columns: Vec<Vec<PrintBlock>>,
    },
    /// Millimetres of empty space.
    Spacer {
        height: u32,
    },
    PageBreak,
    /// "Page x of y" in the language of the reader.
    PageNumber {
        #[serde(default, skip_serializing_if = "is_default")]
        align: Align,
    },
}

impl PrintBlock {
    /// Whether the block can be placed: it has one size and does not break
    /// over pages.
    pub fn placeable(&self) -> bool {
        matches!(
            self,
            PrintBlock::Text { .. }
                | PrintBlock::Fields { .. }
                | PrintBlock::Image { .. }
                | PrintBlock::PageNumber { .. }
        )
    }
}

/// A block put at a spot of its part (plan 7.7), in millimetres from the
/// top left of the part's area.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placed {
    pub part: Part,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    /// None: as high as what it holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    pub block: PrintBlock,
}

impl Placed {
    /// The lowest point of the block that is known: its height, or a line.
    pub fn bottom(&self) -> u32 {
        self.y + self.height.unwrap_or(PLACED_LINE)
    }
}

/// How high a placed block without a height counts, in millimetres.
pub const PLACED_LINE: u32 = 6;

/// Where a block stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Header,
    Body,
    Footer,
}

impl Part {
    pub const ALL: [Part; 3] = [Part::Header, Part::Body, Part::Footer];

    pub fn as_str(self) -> &'static str {
        match self {
            Part::Header => "header",
            Part::Body => "body",
            Part::Footer => "footer",
        }
    }

    pub fn parse(s: &str) -> Option<Part> {
        Part::ALL.into_iter().find(|p| p.as_str() == s)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PrintDef {
    #[serde(default)]
    pub page: PrintPage,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub header: Vec<PrintBlock>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body: Vec<PrintBlock>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub footer: Vec<PrintBlock>,
    /// Blocks put at a spot of their part (plan 7.7).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub placed: Vec<Placed>,
}

impl PrintDef {
    pub fn part(&self, part: Part) -> &Vec<PrintBlock> {
        match part {
            Part::Header => &self.header,
            Part::Body => &self.body,
            Part::Footer => &self.footer,
        }
    }

    /// The placed blocks of a part.
    pub fn placed_in(&self, part: Part) -> impl Iterator<Item = &Placed> {
        self.placed.iter().filter(move |p| p.part == part)
    }

    pub fn part_mut(&mut self, part: Part) -> &mut Vec<PrintBlock> {
        match part {
            Part::Header => &mut self.header,
            Part::Body => &mut self.body,
            Part::Footer => &mut self.footer,
        }
    }

    /// Every block, those inside columns too.
    pub fn blocks(&self) -> impl Iterator<Item = &PrintBlock> {
        fn all<'a>(list: &'a [PrintBlock], out: &mut Vec<&'a PrintBlock>) {
            for b in list {
                out.push(b);
                if let PrintBlock::Columns { columns } = b {
                    for c in columns {
                        all(c, out);
                    }
                }
            }
        }
        let mut out = Vec::new();
        for part in Part::ALL {
            all(self.part(part), &mut out);
        }
        for p in &self.placed {
            out.push(&p.block);
        }
        out.into_iter()
    }

    /// The internal names of the fields of the record the layout prints.
    pub fn fields(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for b in self.blocks() {
            match b {
                PrintBlock::Text { text, other, .. } => {
                    for t in std::iter::once(text).chain(other.values()) {
                        out.extend(placeholders(t));
                    }
                }
                PrintBlock::Fields { fields, .. } => out.extend(fields.iter().cloned()),
                PrintBlock::Image { field, .. } | PrintBlock::List { field, .. } => {
                    out.push(field.clone())
                }
                _ => {}
            }
        }
        out.sort();
        out.dedup();
        out
    }
}

/// The names between braces of a text: `{name}`.
pub fn placeholders(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find('{') {
        let Some(end) = rest[at..].find('}') else {
            break;
        };
        out.push(rest[at + 1..at + end].to_string());
        rest = &rest[at + end + 1..];
    }
    out
}

/// The text with every `{name}` replaced by what `value` says for it.
pub fn fill(text: &str, mut value: impl FnMut(&str) -> String) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('{') {
        let Some(end) = rest[at..].find('}') else {
            break;
        };
        out.push_str(&rest[..at]);
        out.push_str(&value(&rest[at + 1..at + end]));
        rest = &rest[at + end + 1..];
    }
    out.push_str(rest);
    out
}

/// A field of the record as it is printed.
#[derive(Debug, Clone, Default)]
pub struct Shown {
    pub label: String,
    pub text: String,
}

/// The records of a list, as text: by internal name of their fields.
#[derive(Debug, Clone, Default)]
pub struct List {
    /// The fields the reader may read, with their names.
    pub labels: HashMap<String, String>,
    pub rows: Vec<HashMap<String, String>>,
    /// What the row below the list says, per field.
    pub totals: HashMap<String, String>,
}

/// What a layout prints of one record, all of it text already.
#[derive(Debug, Clone)]
pub struct Data {
    pub locale: Locale,
    /// The document's title (its metadata).
    pub title: String,
    /// "Page {page} of {pages}" in the reader's language, split around the
    /// two numbers.
    pub page: [String; 3],
    /// The fields of the record the reader may read, by internal name.
    pub fields: HashMap<String, Shown>,
    /// Lists by the internal name of their field.
    pub lists: HashMap<String, List>,
    /// The picture of an image field, by internal name.
    pub images: HashMap<String, Vec<u8>>,
    pub today: chrono::NaiveDate,
}

/// The parts of a message with `{page}` and `{pages}` in it.
pub fn page_words(template: &str) -> [String; 3] {
    let (before, rest) = template.split_once("{page}").unwrap_or((template, ""));
    let (mid, after) = rest.split_once("{pages}").unwrap_or((rest, ""));
    [before.to_string(), mid.to_string(), after.to_string()]
}

impl Document for PrintDef {
    const KIND: &'static str = "print layout";
    const VERSION: u32 = 1;
    const KEYS: &'static [&'static str] = &["page", "header", "body", "footer"];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_are_found_and_filled() {
        assert_eq!(placeholders("Order {number} of {date}"), ["number", "date"]);
        assert_eq!(placeholders("no {end"), Vec::<String>::new());
        assert_eq!(
            fill("Order {number}, {x}!", |n| n.to_uppercase()),
            "Order NUMBER, X!"
        );
        assert_eq!(fill("{a} {", |_| "1".into()), "1 {");
    }

    #[test]
    fn a_layout_reads_and_writes_as_its_document() {
        let def: PrintDef = crate::document::decode(&serde_json::json!({
            "v": 1,
            "page": {"paper": "a5", "header": 20},
            "header": [{"kind": "text", "text": "Order {number}", "other": {"de": "Bestellung {number}"}, "bold": true}],
            "body": [
                {"kind": "fields", "fields": ["supplier", "status"], "columns": 2},
                {"kind": "list", "field": "lines", "columns": [{"field": "amount", "align": "right", "total": "sum"}]},
                {"kind": "columns", "columns": [[{"kind": "image", "field": "logo", "width": 30}], []]}
            ],
            "footer": [{"kind": "page_number", "align": "right"}]
        }))
        .unwrap();
        assert_eq!(def.page.paper, Paper::A5);
        assert_eq!(def.page.margin, [15, 15, 15, 20]);
        assert_eq!(def.blocks().count(), 6);
        assert_eq!(
            def.fields(),
            ["lines", "logo", "number", "status", "supplier"]
        );
        let again: PrintDef = crate::document::decode(&crate::document::encode(&def)).unwrap();
        assert_eq!(again, def);
        assert!(
            crate::document::decode::<PrintDef>(
                &serde_json::json!({"v": 1, "body": [{"kind": "nothing"}]})
            )
            .is_err()
        );
    }
}
