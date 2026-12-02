// SPDX-License-Identifier: MIT OR Apache-2.0

//! Print layouts of a table in builder mode (plan 3.7):
//! `…/t/{table}/prints` lists them and makes a new one,
//! `…/t/{table}/prints/{print}` is the designer (GET, PUT, DELETE), and
//! `…/prints/{print}/preview` the PDF of one record through the layout —
//! as saved (GET) or as the designer's controls say (POST, into the frame
//! beside it).
//!
//! The designer holds nothing, like the form editor: the whole layout is in
//! the controls of its form. A button that adds, moves or removes a block
//! asks for the page again with the controls and what to do (`do`), and
//! gets it back changed; "save" sends the controls (PUT) and the record
//! service checks and stores the layout.
//!
//! Placed blocks (plan 7.7) are drawn on a canvas per part, where
//! `assets/js/printcanvas.js` moves and resizes them: it only writes the
//! numbers of their controls (`b.placed.<n>.x`, `.y`, `.width`,
//! `.height`), which can as well be typed.

use super::*;
use crate::members::{role_choices, role_limit, sent_roles};
use crate::view::bad_request;
use no50kyear_core::catalog::{Aggregate, FieldState, PrintLayout, ViewSort};
use no50kyear_core::print::{
    Align, GRIDS, Paper, Part, Placed, PrintBlock, PrintColumn, PrintDef, PrintPage, Typeface,
};
use no50kyear_records::prints::PrintInput;
use no50kyear_records::{PageRequest, Records};

fn sent<'p>(pairs: &'p [(String, String)], name: &str) -> Option<&'p str> {
    pairs
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

fn all<'p>(pairs: &'p [(String, String)], name: &str) -> Vec<&'p str> {
    pairs
        .iter()
        .filter(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
        .collect()
}

fn number(pairs: &[(String, String)], name: &str, or: u32) -> u32 {
    sent(pairs, name)
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(or)
}

fn align_of(text: Option<&str>) -> Align {
    Align::ALL
        .into_iter()
        .find(|a| Some(a.as_str()) == text)
        .unwrap_or_default()
}

/// The language a layout's texts are translated into: the one that is not
/// the workspace's main language.
fn other_language(inside: &Inside) -> &'static str {
    if inside.catalog.workspace.settings.main_locale == "de" {
        "en"
    } else {
        "de"
    }
}

/// The blocks whose controls begin with `prefix` (`b.body`, `b.body.2.c.0`).
fn read_blocks(pairs: &[(String, String)], prefix: &str, other: &str) -> Vec<PrintBlock> {
    let mut out = Vec::new();
    for k in 0.. {
        let at = format!("{prefix}.{k}");
        let Some(kind) = sent(pairs, &format!("{at}.kind")) else {
            break;
        };
        let text = |name: &str| {
            sent(pairs, &format!("{at}.{name}"))
                .unwrap_or("")
                .to_string()
        };
        let block = match kind {
            "text" => {
                let mut translated = std::collections::BTreeMap::new();
                let o = text("other");
                if !o.trim().is_empty() {
                    translated.insert(other.to_string(), o);
                }
                PrintBlock::Text {
                    text: text("text").replace("\r\n", "\n"),
                    other: translated,
                    size: sent(pairs, &format!("{at}.size")).and_then(|s| s.trim().parse().ok()),
                    bold: sent(pairs, &format!("{at}.bold")).is_some(),
                    align: align_of(sent(pairs, &format!("{at}.align"))),
                }
            }
            "fields" => PrintBlock::Fields {
                fields: all(pairs, &format!("{at}.fields"))
                    .into_iter()
                    .map(String::from)
                    .collect(),
                columns: number(pairs, &format!("{at}.columns"), 1),
            },
            "image" => PrintBlock::Image {
                field: text("field"),
                width: number(pairs, &format!("{at}.width"), 40),
                align: align_of(sent(pairs, &format!("{at}.align"))),
            },
            "list" => {
                let mut columns = Vec::new();
                for n in 0.. {
                    let c = format!("{at}.col.{n}");
                    let Some(field) = sent(pairs, &format!("{c}.field")) else {
                        break;
                    };
                    columns.push(PrintColumn {
                        field: field.to_string(),
                        width: number(pairs, &format!("{c}.width"), 1),
                        align: align_of(sent(pairs, &format!("{c}.align"))),
                        total: sent(pairs, &format!("{c}.total")).and_then(Aggregate::parse),
                    });
                }
                let mut sort = Vec::new();
                for n in 0..3 {
                    if let Some(field) =
                        sent(pairs, &format!("{at}.sort.{n}")).filter(|f| !f.is_empty())
                    {
                        sort.push(ViewSort {
                            field: field.to_string(),
                            desc: sent(pairs, &format!("{at}.sort.{n}.desc")).is_some(),
                        });
                    }
                }
                PrintBlock::List {
                    field: text("field"),
                    columns,
                    filter: sent(pairs, &format!("{at}.filter"))
                        .filter(|f| !f.is_empty())
                        .and_then(|f| serde_json::from_str(f).ok()),
                    sort,
                }
            }
            "columns" => {
                let count = number(pairs, &format!("{at}.cols"), 2).clamp(1, 4) as usize;
                PrintBlock::Columns {
                    columns: (0..count)
                        .map(|m| read_blocks(pairs, &format!("{at}.c.{m}"), other))
                        .collect(),
                }
            }
            "spacer" => PrintBlock::Spacer {
                height: number(pairs, &format!("{at}.height"), 5),
            },
            "page_break" => PrintBlock::PageBreak,
            _ => PrintBlock::PageNumber {
                align: align_of(sent(pairs, &format!("{at}.align"))),
            },
        };
        out.push(block);
    }
    out
}

/// The placed blocks of the controls: `b.placed.<n>` with their part and
/// spot beside the controls of the block itself.
fn read_placed(pairs: &[(String, String)], other: &str) -> Vec<Placed> {
    read_blocks(pairs, "b.placed", other)
        .into_iter()
        .enumerate()
        .map(|(n, block)| {
            let at = format!("b.placed.{n}");
            Placed {
                part: sent(pairs, &format!("{at}.part"))
                    .and_then(Part::parse)
                    .unwrap_or(Part::Body),
                x: number(pairs, &format!("{at}.x"), 0),
                y: number(pairs, &format!("{at}.y"), 0),
                width: number(pairs, &format!("{at}.width"), 60),
                height: sent(pairs, &format!("{at}.height"))
                    .and_then(|h| h.trim().parse().ok())
                    .filter(|h| *h > 0),
                block,
            }
        })
        .collect()
}

/// What the designer's controls hold.
struct Draft {
    name: String,
    internal_name: String,
    roles: Option<Vec<String>>,
    def: PrintDef,
}

fn read(pairs: &[(String, String)], other: &str) -> Option<Draft> {
    sent(pairs, "p.paper")?;
    let page = PrintPage {
        paper: Paper::ALL
            .into_iter()
            .find(|p| Some(p.as_str()) == sent(pairs, "p.paper"))
            .unwrap_or_default(),
        landscape: sent(pairs, "p.landscape").is_some(),
        margin: [0, 1, 2, 3].map(|n| number(pairs, &format!("p.margin.{n}"), 15)),
        header: number(pairs, "p.header", 0),
        footer: number(pairs, "p.footer", 0),
        typeface: if sent(pairs, "p.typeface") == Some("serif") {
            Typeface::Serif
        } else {
            Typeface::Sans
        },
        size: number(pairs, "p.size", 10),
        grid: number(pairs, "p.grid", 5),
    };
    let def = PrintDef {
        page,
        header: read_blocks(pairs, "b.header", other),
        body: read_blocks(pairs, "b.body", other),
        footer: read_blocks(pairs, "b.footer", other),
        placed: read_placed(pairs, other),
    };
    Some(Draft {
        name: sent(pairs, "name").unwrap_or("").to_string(),
        internal_name: sent(pairs, "internal_name").unwrap_or("").to_string(),
        roles: sent_roles(pairs.iter().map(|(n, v)| (n.as_str(), v.as_str())), "roles"),
        def,
    })
}

/// The list a block lives in and its place there, by its path
/// (`body.3`, `header.0.c.1.2`).
fn locate<'d>(def: &'d mut PrintDef, path: &str) -> Option<(&'d mut Vec<PrintBlock>, usize)> {
    let parts: Vec<&str> = path.split('.').collect();
    let part = Part::parse(parts.first()?)?;
    let k: usize = parts.get(1)?.parse().ok()?;
    let list = def.part_mut(part);
    match parts.as_slice() {
        [_, _] => Some((list, k)),
        [_, _, "c", m, n] => {
            let (m, n): (usize, usize) = (m.parse().ok()?, n.parse().ok()?);
            match list.get_mut(k)? {
                PrintBlock::Columns { columns } => Some((columns.get_mut(m)?, n)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// A new block of a kind, filled with what the table offers for it.
fn new_block(kind: &str, place: &Place) -> Option<PrintBlock> {
    let active = || {
        place
            .table
            .fields
            .iter()
            .filter(|f| f.state == FieldState::Active)
    };
    Some(match kind {
        "text" => PrintBlock::Text {
            text: place.table.name.clone(),
            other: Default::default(),
            size: None,
            bold: false,
            align: Align::Left,
        },
        "fields" => PrintBlock::Fields {
            fields: active()
                .filter(|f| f.physical_column.is_some())
                .take(4)
                .map(|f| f.internal_name.clone())
                .collect(),
            columns: 2,
        },
        "image" => PrintBlock::Image {
            field: active()
                .find(|f| f.ty.holds_documents())?
                .internal_name
                .clone(),
            width: 40,
            align: Align::Left,
        },
        "list" => {
            let field = active().find(|f| f.ty == FieldType::LinkMany)?;
            let target = place
                .inside
                .catalog
                .table_by_id(field.link.as_ref()?.target_tbl_id)?;
            PrintBlock::List {
                field: field.internal_name.clone(),
                columns: target
                    .active_fields()
                    .filter(|f| f.physical_column.is_some())
                    .take(3)
                    .map(|f| PrintColumn {
                        field: f.internal_name.clone(),
                        width: 1,
                        align: Align::Left,
                        total: None,
                    })
                    .collect(),
                filter: None,
                sort: Vec::new(),
            }
        }
        "columns" => PrintBlock::Columns {
            columns: vec![Vec::new(), Vec::new()],
        },
        "spacer" => PrintBlock::Spacer { height: 5 },
        "page_break" => PrintBlock::PageBreak,
        "page_number" => PrintBlock::PageNumber {
            align: Align::Right,
        },
        _ => return None,
    })
}

/// The layout a new print layout starts with: the record's label as a
/// heading, its fields, the page number.
fn starting(place: &Place) -> PrintDef {
    let title = match place.table.display_field() {
        Some(f) => format!("{{{}}}", f.internal_name),
        None => place.table.name.clone(),
    };
    PrintDef {
        page: PrintPage {
            header: 12,
            footer: 8,
            ..PrintPage::default()
        },
        header: vec![PrintBlock::Text {
            text: title,
            other: Default::default(),
            size: Some(14),
            bold: true,
            align: Align::Left,
        }],
        body: vec![PrintBlock::Fields {
            fields: place
                .table
                .active_fields()
                .filter(|f| f.physical_column.is_some())
                .map(|f| f.internal_name.clone())
                .collect(),
            columns: 2,
        }],
        footer: vec![PrintBlock::PageNumber {
            align: Align::Right,
        }],
        placed: Vec::new(),
    }
}

fn swap(list: &mut [PrintBlock], at: usize, down: bool) {
    let other = if down { at + 1 } else { at.wrapping_sub(1) };
    if at < list.len() && other < list.len() {
        list.swap(at, other);
    }
}

/// Does what a button of the designer says (`do`): `add:<part>` (with
/// `new.<part>`), `addin:<path>.<m>` (with `new.<path>.<m>`), `up:`,
/// `down:`, `del:` with the path of a block, `col:<path>` (with
/// `addcol.<path>`), `delcol:<path>.<n>`, `cond:<path>` (with
/// `view.<path>`: the condition and order of that view of the other
/// table), `nocond:<path>`, `colplus:<path>`; `place:<part>.<k>` puts a
/// block of the flow at a spot of its part, `flow:<n>` puts placed block
/// `n` back at the end of the flow, `unplace:<n>` removes it.
fn act(def: &mut PrintDef, action: &str, pairs: &[(String, String)], place: &Place) {
    let (verb, path) = action.split_once(':').unwrap_or((action, ""));
    match verb {
        "place" => {
            let Some((part, k)) = path
                .split_once('.')
                .and_then(|(p, k)| Some((Part::parse(p)?, k.parse::<usize>().ok()?)))
            else {
                return;
            };
            let (width, _) = def.page.area(part);
            let y = match part {
                Part::Body => def.placed_in(part).map(Placed::bottom).max().unwrap_or(0),
                _ => 0,
            };
            let list = def.part_mut(part);
            if k < list.len() && list[k].placeable() {
                let block = list.remove(k);
                def.placed.push(Placed {
                    part,
                    x: 0,
                    y,
                    width: width.clamp(5, 80),
                    height: None,
                    block,
                });
            }
        }
        "flow" | "unplace" => {
            if let Ok(n) = path.parse::<usize>()
                && n < def.placed.len()
            {
                let placed = def.placed.remove(n);
                if verb == "flow" {
                    def.part_mut(placed.part).push(placed.block);
                }
            }
        }
        "add" => {
            if let (Some(part), Some(block)) = (
                Part::parse(path),
                sent(pairs, &format!("new.{path}")).and_then(|k| new_block(k, place)),
            ) {
                def.part_mut(part).push(block);
            }
        }
        "addin" => {
            let Some((block, m)) = path.rsplit_once('.') else {
                return;
            };
            let kind = sent(pairs, &format!("new.{path}")).unwrap_or("");
            let Some(new) = new_block(kind, place) else {
                return;
            };
            if let (Some((list, k)), Ok(m)) = (locate(def, block), m.parse::<usize>())
                && let Some(PrintBlock::Columns { columns }) = list.get_mut(k)
                && let Some(column) = columns.get_mut(m)
            {
                column.push(new);
            }
        }
        "up" | "down" => {
            if let Some((list, k)) = locate(def, path) {
                swap(list, k, verb == "down");
            }
        }
        "del" => {
            if let Some((list, k)) = locate(def, path)
                && k < list.len()
            {
                list.remove(k);
            }
        }
        "colplus" => {
            if let Some((list, k)) = locate(def, path)
                && let Some(PrintBlock::Columns { columns }) = list.get_mut(k)
                && columns.len() < 4
            {
                columns.push(Vec::new());
            }
        }
        "col" => {
            let field = sent(pairs, &format!("addcol.{path}"))
                .unwrap_or("")
                .to_string();
            if let Some((list, k)) = locate(def, path)
                && let Some(PrintBlock::List { columns, .. }) = list.get_mut(k)
                && !field.is_empty()
            {
                columns.push(PrintColumn {
                    field,
                    width: 1,
                    align: Align::Left,
                    total: None,
                });
            }
        }
        "delcol" => {
            let Some((block, n)) = path.rsplit_once('.') else {
                return;
            };
            if let (Some((list, k)), Ok(n)) = (locate(def, block), n.parse::<usize>())
                && let Some(PrintBlock::List { columns, .. }) = list.get_mut(k)
                && n < columns.len()
            {
                columns.remove(n);
            }
        }
        "cond" | "nocond" => {
            let chosen = sent(pairs, &format!("view.{path}"))
                .unwrap_or("")
                .to_string();
            let catalog = &place.inside.catalog;
            if let Some((list, k)) = locate(def, path)
                && let Some(PrintBlock::List {
                    field,
                    filter,
                    sort,
                    ..
                }) = list.get_mut(k)
            {
                if verb == "nocond" {
                    *filter = None;
                    sort.clear();
                    return;
                }
                let target = place
                    .table
                    .field(field)
                    .and_then(|f| f.link.as_ref())
                    .and_then(|l| catalog.table_by_id(l.target_tbl_id));
                if let Some(view) = target.and_then(|t| catalog.view(t.id, &chosen)) {
                    let view = view.definition();
                    *filter = view.filter;
                    *sort = view.sort;
                }
            }
        }
        _ => {}
    }
}

/// Options of a select: (value, label).
fn options(list: &[(&str, String)], chosen: &str) -> Markup {
    html! {
        @for (value, label) in list {
            option value=(value) selected[*value == chosen] { (label) }
        }
    }
}

fn aligns(l: Locale) -> Vec<(&'static str, String)> {
    vec![
        ("left", i18n::t(l, "print_layout.left")),
        ("center", i18n::t(l, "print_layout.center")),
        ("right", i18n::t(l, "print_layout.right")),
    ]
}

fn kind_label(l: Locale, kind: &str) -> String {
    match kind {
        "text" => i18n::t(l, "print_layout.kind_text"),
        "fields" => i18n::t(l, "print_layout.kind_fields"),
        "image" => i18n::t(l, "print_layout.kind_image"),
        "list" => i18n::t(l, "print_layout.kind_list"),
        "columns" => i18n::t(l, "print_layout.kind_columns"),
        "spacer" => i18n::t(l, "print_layout.kind_spacer"),
        "page_break" => i18n::t(l, "print_layout.kind_page_break"),
        _ => i18n::t(l, "print_layout.kind_page_number"),
    }
}

fn part_label(l: Locale, part: Part) -> String {
    match part {
        Part::Header => i18n::t(l, "print_layout.part_header"),
        Part::Body => i18n::t(l, "print_layout.part_body"),
        Part::Footer => i18n::t(l, "print_layout.part_footer"),
    }
}

fn margin_labels(l: Locale) -> [String; 4] {
    [
        i18n::t(l, "print_layout.margin_top"),
        i18n::t(l, "print_layout.margin_right"),
        i18n::t(l, "print_layout.margin_bottom"),
        i18n::t(l, "print_layout.margin_left"),
    ]
}

/// What the designer shows of one block; `inner` for one inside columns.
fn block_controls(
    place: &Place,
    path: &str,
    block: &PrintBlock,
    other: &str,
    address: &str,
    spot: Option<&Placed>,
) -> Markup {
    let l = place.inside.visitor.locale;
    let at = format!("b.{path}");
    let catalog = &place.inside.catalog;
    let fields: Vec<&Field> = place.table.active_fields().collect();
    let scalar: Vec<(&str, String)> = fields
        .iter()
        .filter(|f| f.physical_column.is_some())
        .map(|f| (f.internal_name.as_str(), f.name.clone()))
        .collect();
    // A placed block goes back into the flow or away; a block of the flow
    // that can be placed (not one inside columns) can be put at a spot.
    let placed_n = path.strip_prefix("placed.");
    let top_level = placed_n.is_none() && path.split('.').count() == 2;
    let moves = html! {
        span.nx-form-moves {
            @if let Some(n) = placed_n {
                button type="button" hx-get=(address) hx-include="closest form" name="do" value={ "flow:" (n) } { (i18n::t(l, "print_layout.to_flow")) }
                button type="button" hx-get=(address) hx-include="closest form" name="do" value={ "unplace:" (n) } aria-label=(i18n::t(l, "form_layout.remove")) { "×" }
            } @else {
                button type="button" hx-get=(address) hx-include="closest form" name="do" value={ "up:" (path) } aria-label=(i18n::t(l, "form_layout.up")) { "↑" }
                button type="button" hx-get=(address) hx-include="closest form" name="do" value={ "down:" (path) } aria-label=(i18n::t(l, "form_layout.down")) { "↓" }
                @if top_level && block.placeable() {
                    button type="button" hx-get=(address) hx-include="closest form" name="do" value={ "place:" (path) } { (i18n::t(l, "print_layout.place")) }
                }
                button type="button" hx-get=(address) hx-include="closest form" name="do" value={ "del:" (path) } aria-label=(i18n::t(l, "form_layout.remove")) { "×" }
            }
        }
    };
    // Where a placed block stands: the numbers the canvas writes.
    let where_placed = html! {
        @if let Some(spot) = spot {
            input type="hidden" name={ (at) ".part" } value=(spot.part.as_str());
            div.nx-row.nx-print-spot {
                label { (i18n::t(l, "print_layout.from_left")) " "
                    input type="number" min="0" max="500" name={ (at) ".x" } value=(spot.x); }
                label { (i18n::t(l, "print_layout.from_top")) " "
                    input type="number" min="0" max="500" name={ (at) ".y" } value=(spot.y); }
                label { (i18n::t(l, "print_layout.width_mm")) " "
                    input type="number" min="5" max="500" name={ (at) ".width" } value=(spot.width); }
                label { (i18n::t(l, "print_layout.height_auto")) " "
                    input type="number" min="0" max="500" name={ (at) ".height" } value=[spot.height]; }
            }
        }
    };
    let align_select = |name: String, chosen: Align| {
        html! {
            select name=(name) aria-label=(i18n::t(l, "print_layout.align")) {
                (options(&aligns(l), chosen.as_str()))
            }
        }
    };
    let kind_name = |kind: &str| kind_label(l, kind);
    html! {
        fieldset.nx-view-part.nx-print-block data-block=(path) {
            @match block {
                PrintBlock::Text { text, other: translated, size, bold, align } => {
                    legend { (kind_name("text")) " " (moves) }
                    input type="hidden" name={ (at) ".kind" } value="text";
                    label.nx-field {
                        span.nx-field-label { (i18n::t(l, "print_layout.text")) }
                        textarea name={ (at) ".text" } rows="2" { (text) }
                    }
                    label.nx-field {
                        span.nx-field-label { (i18n::t_with(l, "print_layout.text_other", &[("language", i18n::message(l, &format!("language.{other}"), &[]).unwrap_or_default())])) }
                        textarea name={ (at) ".other" } rows="2" { (translated.get(other).map_or("", String::as_str)) }
                    }
                    div.nx-row {
                        input type="number" min="6" max="48" name={ (at) ".size" } value=[size.map(|s| s.to_string())]
                          placeholder=(i18n::t(l, "print_layout.size")) aria-label=(i18n::t(l, "print_layout.size"));
                        label.nx-check {
                            input type="checkbox" name={ (at) ".bold" } value="1" checked[*bold];
                            span { (i18n::t(l, "print_layout.bold")) }
                        }
                        (align_select(format!("{at}.align"), *align))
                    }
                }
                PrintBlock::Fields { fields: chosen, columns } => {
                    legend { (kind_name("fields")) " " (moves) }
                    input type="hidden" name={ (at) ".kind" } value="fields";
                    div.nx-row {
                        select name={ (at) ".fields" } multiple size=(scalar.len().clamp(2, 8)) aria-label=(i18n::t(l, "print_layout.fields")) {
                            @for (value, label) in &scalar {
                                option value=(value) selected[chosen.iter().any(|c| c == value)] { (label) }
                            }
                        }
                        label.nx-field {
                            span.nx-field-label { (i18n::t(l, "form_layout.columns")) }
                            select name={ (at) ".columns" } {
                                @for n in 1..=4u32 { option value=(n) selected[n == *columns] { (n) } }
                            }
                        }
                    }
                }
                PrintBlock::Image { field, width, align } => {
                    legend { (kind_name("image")) " " (moves) }
                    input type="hidden" name={ (at) ".kind" } value="image";
                    div.nx-row {
                        select name={ (at) ".field" } aria-label=(i18n::t(l, "print_layout.field")) {
                            @for f in fields.iter().filter(|f| f.ty.holds_documents()) {
                                option value=(f.internal_name) selected[f.internal_name == *field] { (f.name) }
                            }
                        }
                        input type="number" min="5" max="300" name={ (at) ".width" } value=(width)
                          aria-label=(i18n::t(l, "print_layout.width_mm"));
                        (align_select(format!("{at}.align"), *align))
                    }
                }
                PrintBlock::List { field, columns, filter, sort } => {
                    legend { (kind_name("list")) " " (moves) }
                    input type="hidden" name={ (at) ".kind" } value="list";
                    @let target = place.table.field(field).and_then(|f| f.link.as_ref()).and_then(|l| catalog.table_by_id(l.target_tbl_id));
                    @let target_fields: Vec<&Field> = target.map(|t| t.active_fields().filter(|f| f.physical_column.is_some()).collect()).unwrap_or_default();
                    select name={ (at) ".field" } aria-label=(i18n::t(l, "print_layout.list_field")) {
                        @for f in fields.iter().filter(|f| f.ty == FieldType::LinkMany) {
                            option value=(f.internal_name) selected[f.internal_name == *field] { (f.name) }
                        }
                    }
                    @for (n, column) in columns.iter().enumerate() {
                        @let c = format!("{at}.col.{n}");
                        div.nx-row data-column=(n) {
                            select name={ (c) ".field" } aria-label=(i18n::t(l, "print_layout.field")) {
                                @for f in &target_fields {
                                    option value=(f.internal_name) selected[f.internal_name == column.field] { (f.name) }
                                }
                            }
                            input type="number" min="1" max="12" name={ (c) ".width" } value=(column.width)
                              aria-label=(i18n::t(l, "print_layout.share"));
                            (align_select(format!("{c}.align"), column.align))
                            select name={ (c) ".total" } aria-label=(i18n::t(l, "print_layout.total")) {
                                option value="" { "—" }
                                @let ty = target_fields.iter().find(|f| f.internal_name == column.field).map(|f| f.ty);
                                @for a in Aggregate::ALL.into_iter().filter(|a| ty.is_some_and(|t| a.fits(t))) {
                                    option value=(a.as_str()) selected[column.total == Some(a)] {
                                        (i18n::message(l, &format!("view.aggregate.{}", a.as_str()), &[]).unwrap_or_default())
                                    }
                                }
                            }
                            button type="button" hx-get=(address) hx-include="closest form" name="do" value={ "delcol:" (path) "." (n) } aria-label=(i18n::t(l, "form_layout.remove")) { "×" }
                        }
                    }
                    div.nx-row {
                        select name={ "addcol." (path) } aria-label=(i18n::t(l, "print_layout.add_column")) {
                            @for f in &target_fields { option value=(f.internal_name) { (f.name) } }
                        }
                        button type="button" hx-get=(address) hx-include="closest form" name="do" value={ "col:" (path) } { (i18n::t(l, "print_layout.add_column")) }
                    }
                    // The condition and order, taken from a view of the other table.
                    input type="hidden" name={ (at) ".filter" } value=(filter.as_ref().map(|f| f.to_string()).unwrap_or_default());
                    @for (n, key) in sort.iter().enumerate() {
                        input type="hidden" name={ (at) ".sort." (n) } value=(key.field);
                        @if key.desc { input type="hidden" name={ (at) ".sort." (n) ".desc" } value="1"; }
                    }
                    div.nx-row {
                        span.nx-note data-condition=(if filter.is_some() || !sort.is_empty() { "set" } else { "none" }) {
                            @if filter.is_some() || !sort.is_empty() { (i18n::t(l, "print_layout.condition_set")) } @else { (i18n::t(l, "print_layout.condition_none")) }
                        }
                        @if let Some(target) = target {
                            select name={ "view." (path) } aria-label=(i18n::t(l, "print_layout.condition_from")) {
                                @for v in catalog.views(target.id) { option value=(v.internal_name) { (v.name) } }
                            }
                            button type="button" hx-get=(address) hx-include="closest form" name="do" value={ "cond:" (path) } { (i18n::t(l, "print_layout.condition_from")) }
                        }
                        @if filter.is_some() || !sort.is_empty() {
                            button type="button" hx-get=(address) hx-include="closest form" name="do" value={ "nocond:" (path) } { (i18n::t(l, "print_layout.condition_drop")) }
                        }
                    }
                }
                PrintBlock::Columns { columns } => {
                    legend { (kind_name("columns")) " " (moves) }
                    input type="hidden" name={ (at) ".kind" } value="columns";
                    input type="hidden" name={ (at) ".cols" } value=(columns.len());
                    div.nx-print-columns {
                        @for (m, column) in columns.iter().enumerate() {
                            div.nx-print-column {
                                @for (n, inside_block) in column.iter().enumerate() {
                                    (block_controls(place, &format!("{path}.c.{m}.{n}"), inside_block, other, address, None))
                                }
                                div.nx-row {
                                    select name={ "new." (path) "." (m) } aria-label=(i18n::t(l, "form_layout.add")) {
                                        @for kind in ["text", "fields", "image", "spacer", "page_number"] {
                                            option value=(kind) { (kind_name(kind)) }
                                        }
                                    }
                                    button type="button" hx-get=(address) hx-include="closest form" name="do" value={ "addin:" (path) "." (m) } { (i18n::t(l, "form_layout.add")) }
                                }
                            }
                        }
                    }
                    @if columns.len() < 4 {
                        button type="button" hx-get=(address) hx-include="closest form" name="do" value={ "colplus:" (path) } { (i18n::t(l, "print_layout.add_side")) }
                    }
                }
                PrintBlock::Spacer { height } => {
                    legend { (kind_name("spacer")) " " (moves) }
                    input type="hidden" name={ (at) ".kind" } value="spacer";
                    input type="number" min="0" max="200" name={ (at) ".height" } value=(height)
                      aria-label=(i18n::t(l, "print_layout.height_mm"));
                }
                PrintBlock::PageBreak => {
                    legend { (kind_name("page_break")) " " (moves) }
                    input type="hidden" name={ (at) ".kind" } value="page_break";
                }
                PrintBlock::PageNumber { align } => {
                    legend { (kind_name("page_number")) " " (moves) }
                    input type="hidden" name={ (at) ".kind" } value="page_number";
                    (align_select(format!("{at}.align"), *align))
                }
            }
            (where_placed)
        }
    }
}

/// Pixels per millimetre on the canvas.
const SCALE: u32 = 2;

/// The canvas of a part (plan 7.7): its area at scale, with its placed
/// blocks as boxes to drag and resize, and under it their controls.
fn canvas(place: &Place, draft: &Draft, part: Part, other: &str, address: &str) -> Markup {
    let l = place.inside.visitor.locale;
    let page = &draft.def.page;
    let (width, height) = page.area(part);
    let placed: Vec<(usize, &Placed)> = draft
        .def
        .placed
        .iter()
        .enumerate()
        .filter(|(_, p)| p.part == part)
        .collect();
    let label = |block: &PrintBlock| -> String {
        let kind = match block {
            PrintBlock::Text { .. } => "text",
            PrintBlock::Fields { .. } => "fields",
            PrintBlock::Image { .. } => "image",
            _ => "page_number",
        };
        match block {
            PrintBlock::Text { text, .. } => {
                let short: String = text.chars().take(40).collect();
                format!("{}: {short}", kind_label(l, kind))
            }
            _ => kind_label(l, kind),
        }
    };
    // A part without placed blocks shows no canvas: "Place" makes one.
    if placed.is_empty() {
        return html! {};
    }
    html! {
        div.nx-print-area {
            @if height == 0 {
                p.nx-note { (i18n::t(l, "print_layout.no_height")) }
            } @else {
                div.nx-print-canvas data-part=(part.as_str()) data-grid=(page.grid) data-scale=(SCALE)
                  data-width=(width) data-height=(height)
                  role="group" aria-label=(i18n::t_with(l, "print_layout.canvas", &[("part", part_label(l, part))]))
                  style={ "width:" (width * SCALE) "px;height:" (height * SCALE) "px;background-size:" (page.grid * SCALE) "px " (page.grid * SCALE) "px" } {
                    @for (n, p) in &placed {
                        div.nx-print-placed data-placed=(n)
                          style={ "left:" (p.x * SCALE) "px;top:" (p.y * SCALE) "px;width:" (p.width * SCALE) "px;"
                                  @if let Some(h) = p.height { "height:" (h * SCALE) "px" } @else { "min-height:" (no50kyear_core::print::PLACED_LINE * SCALE) "px" } } {
                            span.nx-print-placed-label { (label(&p.block)) }
                            span.nx-print-resize aria-hidden="true" {}
                        }
                    }
                }
            }
            @for (n, p) in &placed {
                (block_controls(place, &format!("placed.{n}"), &p.block, other, address, Some(p)))
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn designer(
    place: &Place,
    print: &str,
    draft: &Draft,
    rev: i64,
    record: Option<i64>,
    roles: &[(String, String)],
    problems: &Problems,
) -> Markup {
    let inside = place.inside;
    let l = inside.visitor.locale;
    let address = format!("{}/prints/{print}", place.base());
    let other = other_language(inside);
    let p = &draft.def.page;
    let margins = margin_labels(l);
    let kinds = |part: Part| -> Vec<&'static str> {
        match part {
            Part::Body => vec![
                "text",
                "fields",
                "image",
                "list",
                "columns",
                "spacer",
                "page_break",
                "page_number",
            ],
            _ => vec![
                "text",
                "fields",
                "image",
                "columns",
                "spacer",
                "page_number",
            ],
        }
    };
    let preview = format!(
        "{address}/preview{}",
        record.map(|r| format!("?record={r}")).unwrap_or_default()
    );
    html! {
        h1 { (i18n::t_with(l, "print_layout.title", &[("table", place.table.name.clone()), ("print", draft.name.clone())])) }
        p { a href={ (place.base()) "/prints" } { (i18n::t(l, "print_layout.list")) } }
        details.nx-help open {
            summary { (i18n::t(l, "form_layout.help_title")) }
            ul {
                li { (i18n::t(l, "print_layout.help_parts")) }
                li { (i18n::t_with(l, "print_layout.help_fields", &[("example", "{name}".to_string())])) }
                li { (i18n::t(l, "print_layout.help_place")) }
                li { (i18n::t(l, "print_layout.help_preview")) }
            }
        }
        @if let Some(problem) = problems.field("layout") {
            p.nx-message-error role="alert" { (problem) }
        }
        div.nx-print-designer {
            form.nx-form #nx-print-layout method="post" action={ (address) "/preview" } target="nx-preview"
              hx-target="#nx-content" {
                (form_start(&inside.principal.csrf(), problems))
                input type="hidden" name="rev" value=(rev);
                (field(&i18n::t(l, "form.name"), "name", "text", &draft.name, true, problems))
                (field(&i18n::t(l, "form.internal_name"), "internal_name", "text", &draft.internal_name, true, problems))
                (role_limit(&i18n::t(l, "print_layout.roles"), &i18n::t(l, "print_layout.roles_limit"), "roles", roles, draft.roles.as_deref()))
                fieldset.nx-view-part {
                    legend { (i18n::t(l, "print_layout.page")) }
                    div.nx-row {
                        select name="p.paper" aria-label=(i18n::t(l, "print_layout.paper")) {
                            @for paper in Paper::ALL { option value=(paper.as_str()) selected[paper == p.paper] { (paper.as_str().to_uppercase()) } }
                        }
                        label.nx-check {
                            input type="checkbox" name="p.landscape" value="1" checked[p.landscape];
                            span { (i18n::t(l, "print_layout.landscape")) }
                        }
                        select name="p.typeface" aria-label=(i18n::t(l, "print_layout.typeface")) {
                            option value="sans" selected[p.typeface == Typeface::Sans] { (i18n::t(l, "print_layout.sans")) }
                            option value="serif" selected[p.typeface == Typeface::Serif] { (i18n::t(l, "print_layout.serif")) }
                        }
                        input type="number" min="6" max="24" name="p.size" value=(p.size) aria-label=(i18n::t(l, "print_layout.size"));
                    }
                    div.nx-row {
                        span { (i18n::t(l, "print_layout.margins")) }
                        @for (n, label) in margins.iter().enumerate() {
                            input type="number" min="0" max="100" name={ "p.margin." (n) } value=(p.margin[n])
                              aria-label=(label);
                        }
                    }
                    div.nx-row {
                        label { (i18n::t(l, "print_layout.header_height")) " "
                            input type="number" min="0" max="100" name="p.header" value=(p.header); }
                        label { (i18n::t(l, "print_layout.footer_height")) " "
                            input type="number" min="0" max="100" name="p.footer" value=(p.footer); }
                        label { (i18n::t(l, "print_layout.grid")) " "
                            select name="p.grid" {
                                @for g in GRIDS { option value=(g) selected[g == p.grid] { (g) } }
                            }
                        }
                    }
                }
                @for part in Part::ALL {
                    fieldset.nx-view-part data-part=(part.as_str()) {
                        legend { (part_label(l, part)) }
                        @for (k, block) in draft.def.part(part).iter().enumerate() {
                            (block_controls(place, &format!("{}.{k}", part.as_str()), block, other, &address, None))
                        }
                        div.nx-row {
                            select name={ "new." (part.as_str()) } aria-label=(i18n::t(l, "form_layout.add")) {
                                @for kind in kinds(part) {
                                    option value=(kind) { (kind_label(l, kind)) }
                                }
                            }
                            button type="button" hx-get=(address) hx-include="closest form" name="do" value={ "add:" (part.as_str()) } { (i18n::t(l, "form_layout.add")) }
                        }
                        (canvas(place, draft, part, other, &address))
                    }
                }
                div.nx-row {
                    label { (i18n::t(l, "print_layout.preview_record")) " "
                        input type="number" min="1" name="record" value=[record]; }
                    button type="submit" { (i18n::t(l, "print_layout.preview")) }
                    button type="button" hx-put=(address) { (i18n::t(l, "form.save")) }
                    button.nx-danger type="button" hx-delete=(address) hx-confirm=(i18n::t(l, "print_layout.delete_confirm")) {
                        (i18n::t(l, "print_layout.delete"))
                    }
                }
            }
            iframe.nx-print-preview name="nx-preview" title=(i18n::t(l, "print_layout.preview")) src=(preview) {}
        }
    }
}

/// The list of a table's print layouts, and the form that makes one.
pub async fn list(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): Path<(String, String, String)>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    let l = inside.visitor.locale;
    let title = i18n::t_with(
        l,
        "print_layout.list_title",
        &[("table", place.table.name.clone())],
    );
    let prints: Vec<&PrintLayout> = inside.catalog.prints(place.table.id).collect();
    let content = html! {
        h1 { (title) }
        p { a href={ (place.base()) "/fields" } { (i18n::t(l, "field.list")) } }
        @if prints.is_empty() {
            p.nx-note { (i18n::t(l, "print_layout.none")) }
        } @else {
            ul.nx-print-layouts {
                @for p in &prints {
                    li { a href={ (place.base()) "/prints/" (p.internal_name) } { (p.name) } }
                }
            }
        }
        form.nx-form method="post" action={ (place.base()) "/prints" } hx-post={ (place.base()) "/prints" } hx-target="#nx-content" {
            (form_start(&inside.principal.csrf(), &Problems::none()))
            (field(&i18n::t(l, "form.name"), "name", "text", "", true, &Problems::none()))
            button type="submit" { (i18n::t(l, "print_layout.new")) }
        }
    };
    inside.page(&title, Some(&app), content, None)
}

#[derive(Deserialize, Default)]
pub struct NewPrint {
    #[serde(default)]
    name: String,
}

/// Makes a print layout with the starting layout and leads to its designer.
pub async fn create(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): Path<(String, String, String)>,
    axum::Form(new): axum::Form<NewPrint>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let place = match place(&inside, &app, &table, false) {
        Ok(place) => place,
        Err(answer) => return *answer,
    };
    let made = async {
        // Made with the names as loaded: the main language is what is stored.
        let records = Records::open(&mut tx, &inside.plain, &table).await?;
        let input = PrintInput {
            name: new.name.clone(),
            internal_name: String::new(),
            roles: None,
            def: starting(&place),
        };
        let name = records.create_print(&mut tx, &input).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(name)
    }
    .await;
    match made {
        Ok(name) => page::go(&inside.visitor, &format!("{}/prints/{name}", place.base())),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// The first record of the table the visitor reads, for the preview.
async fn first_record(records: &Records<'_>, tx: &mut sqlx::PgConnection) -> Option<i64> {
    records
        .page(
            tx,
            &PageRequest {
                limit: 1,
                ..PageRequest::default()
            },
        )
        .await
        .ok()?
        .records
        .first()
        .map(|r| r.id)
}

/// The designer: the saved layout, or what its controls say after a button.
pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, print)): Path<(String, String, String, String)>,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let place = match place(&inside, &app, &table, false) {
        Ok(place) => place,
        Err(answer) => return *answer,
    };
    if !inside.admin() {
        return inside.forbidden();
    }
    let l = inside.visitor.locale;
    // The saved layout, its name as stored (in the main language).
    let Some(saved) = inside
        .plain
        .print(place.table.id, &print)
        .filter(|p| p.definition().is_some())
    else {
        return respond(
            &Error::new(ErrorKind::NotFound, "print.not_found"),
            &inside.visitor,
        );
    };
    let mut draft = read(&pairs, other_language(&inside)).unwrap_or_else(|| Draft {
        name: saved.name.clone(),
        internal_name: saved.internal_name.clone(),
        roles: saved.roles.clone(),
        def: saved.definition().unwrap_or_default(),
    });
    if let Some(action) = sent(&pairs, "do") {
        act(&mut draft.def, action, &pairs, &place);
    }
    let rev = sent(&pairs, "rev")
        .and_then(|r| r.parse().ok())
        .unwrap_or(saved.rev);
    let record = match sent(&pairs, "record").and_then(|r| r.parse().ok()) {
        Some(r) => Some(r),
        None => match Records::open(&mut tx, &inside.catalog, &table).await {
            Ok(records) => first_record(&records, &mut tx).await,
            Err(_) => None,
        },
    };
    drop(tx);
    let roles = role_choices(&state, &inside).await;
    let title = i18n::t_with(
        l,
        "print_layout.title",
        &[
            ("table", place.table.name.clone()),
            ("print", draft.name.clone()),
        ],
    );
    inside.page(
        &title,
        Some(&app),
        designer(
            &place,
            &print,
            &draft,
            rev,
            record,
            &roles,
            &Problems::none(),
        ),
        None,
    )
}

/// Saves what the designer's controls hold.
pub async fn save(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, print)): Path<(String, String, String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let place = match place(&inside, &app, &table, false) {
        Ok(place) => place,
        Err(answer) => return *answer,
    };
    if !inside.admin() {
        return inside.forbidden();
    }
    let l = inside.visitor.locale;
    let Some(draft) = read(&pairs, other_language(&inside)) else {
        return respond(&bad_request(), &inside.visitor);
    };
    let rev: i64 = sent(&pairs, "rev")
        .and_then(|r| r.parse().ok())
        .unwrap_or(0);
    let record = sent(&pairs, "record").and_then(|r| r.parse().ok());
    let done = async {
        let records = Records::open(&mut tx, &inside.plain, &table).await?;
        let input = PrintInput {
            name: draft.name.clone(),
            internal_name: draft.internal_name.clone(),
            roles: draft.roles.clone(),
            def: draft.def.clone(),
        };
        let name = records.update_print(&mut tx, &print, rev, &input).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(name)
    }
    .await;
    match done {
        Ok(name) => page::go(&inside.visitor, &format!("{}/prints/{name}", place.base())),
        Err(e) if Problems::belongs_in_form(&e) => {
            let roles = role_choices(&state, &inside).await;
            page::form_again(
                &e,
                &inside.visitor,
                &inside.principal,
                &i18n::t_with(
                    l,
                    "print_layout.title",
                    &[
                        ("table", place.table.name.clone()),
                        ("print", draft.name.clone()),
                    ],
                ),
                designer(
                    &place,
                    &print,
                    &draft,
                    rev,
                    record,
                    &roles,
                    &Problems::of(&e, &inside.visitor),
                ),
            )
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// Deletes a print layout and leads to the list.
pub async fn delete(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, print)): Path<(String, String, String, String)>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let place = match place(&inside, &app, &table, false) {
        Ok(place) => place,
        Err(answer) => return *answer,
    };
    let done = async {
        let records = Records::open(&mut tx, &inside.catalog, &table).await?;
        records.delete_print(&mut tx, &print).await?;
        tx.commit().await.map_err(Error::internal)
    }
    .await;
    match done {
        Ok(()) => page::go(&inside.visitor, &format!("{}/prints", place.base())),
        Err(e) => respond(&e, &inside.visitor),
    }
}

#[derive(Deserialize, Default)]
pub struct Previewed {
    #[serde(default)]
    record: String,
}

/// The PDF of one record through the saved layout (GET) or through what
/// the designer's controls say (POST). For administrators; the record is
/// read as them like any print.
pub async fn preview(
    state: State<AppState>,
    session: SessionTx,
    path: Path<(String, String, String, String)>,
    query: Query<Previewed>,
) -> Response {
    previewed(state, session, path, query.0.record, None).await
}

pub async fn preview_draft(
    state: State<AppState>,
    session: SessionTx,
    path: Path<(String, String, String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let record = sent(&pairs, "record").unwrap_or("").to_string();
    previewed(state, session, path, record, Some(pairs)).await
}

async fn previewed(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, print)): Path<(String, String, String, String)>,
    record: String,
    pairs: Option<Vec<(String, String)>>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let place = match place(&inside, &app, &table, false) {
        Ok(place) => place,
        Err(answer) => return *answer,
    };
    if !inside.admin() {
        return inside.forbidden();
    }
    let made = async {
        let records = Records::open(&mut tx, &inside.catalog, &table).await?;
        let saved = inside
            .catalog
            .print(place.table.id, &print)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "print.not_found"))?;
        let def = match pairs
            .as_deref()
            .and_then(|p| read(p, other_language(&inside)))
        {
            Some(draft) => {
                records.check_print(&draft.def)?;
                draft.def
            }
            None => saved.definition().ok_or_else(bad_request)?,
        };
        let id = match record.trim().parse::<i64>() {
            Ok(id) => id,
            Err(_) => first_record(&records, &mut tx)
                .await
                .ok_or_else(|| Error::new(ErrorKind::NotFound, "record.not_found"))?,
        };
        let (printed, title) = crate::view::print::printed(
            &state.files,
            &mut tx,
            &inside.catalog,
            &records,
            &def,
            id,
            inside.visitor.locale,
            zone(&inside),
            false,
        )
        .await?;
        Ok::<_, Error>((printed.pdf, format!("{} {title}.pdf", saved.name)))
    }
    .await;
    drop(tx);
    match made {
        Ok((pdf, name)) => crate::view::print::pdf_answer(pdf, &name),
        Err(e) => respond(&e, &inside.visitor),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_controls_are_read_as_a_layout() {
        let pairs: Vec<(String, String)> = [
            ("name", "Sheet"),
            ("p.paper", "a5"),
            ("p.landscape", "1"),
            ("p.margin.3", "25"),
            ("b.body.0.kind", "text"),
            ("b.body.0.text", "Item {name}"),
            ("b.body.0.other", "Artikel {name}"),
            ("b.body.1.kind", "columns"),
            ("b.body.1.cols", "2"),
            ("b.body.1.c.1.0.kind", "spacer"),
            ("b.body.1.c.1.0.height", "7"),
        ]
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        let draft = read(&pairs, "de").unwrap();
        assert_eq!(draft.def.page.paper, Paper::A5);
        assert!(draft.def.page.landscape);
        assert_eq!(draft.def.page.margin, [15, 15, 15, 25]);
        assert_eq!(
            draft.def.body[1],
            PrintBlock::Columns {
                columns: vec![Vec::new(), vec![PrintBlock::Spacer { height: 7 }]]
            }
        );
        let PrintBlock::Text { other, .. } = &draft.def.body[0] else {
            panic!()
        };
        assert_eq!(other["de"], "Artikel {name}");
    }
}
