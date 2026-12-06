// SPDX-License-Identifier: MIT OR Apache-2.0

//! The settings of a saved view, for the administrators of the workspace:
//! its name, its columns with their order and widths, the order of its
//! records, the fields it groups by, what its footer says, and the filter.
//! Also: saving what is on the screen as a new view, and deleting one.
//!
//! The form is filled with what the view shows right now — the saved
//! definition with what the address says instead — so that "save" keeps
//! what the administrator sees.

use super::*;
use no50kyear_core::catalog::{
    VIEW_FREEZE_MAX, VIEW_GROUP_MAX, VIEW_SORT_MAX, ViewColumn, ViewSort,
};
use no50kyear_records::views::ViewInput;

/// The controls of a form by name, as it sent them.
fn typed<'t>(pairs: &'t [(String, String)], name: &str) -> Option<&'t str> {
    pairs
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

/// The filter of an address or a form: an expression as JSON, base64url.
fn decode_filter(encoded: &str) -> Result<Option<serde_json::Value>, Error> {
    if encoded.trim().is_empty() {
        return Ok(None);
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(encoded.trim())
        .map_err(|_| bad_request())?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| bad_request())
}

fn encode_filter(filter: Option<&serde_json::Value>) -> String {
    filter.map_or(String::new(), |f| URL_SAFE_NO_PAD.encode(f.to_string()))
}

/// The settings of the view in the panel. `sent` is what a refused form
/// held, to show it again.
pub(super) fn panel(
    grid: &Grid,
    query: &ViewQuery,
    problems: &page::Problems,
    sent: &[(String, String)],
) -> Markup {
    let inside = grid.inside();
    let l = grid.l();
    let def = &grid.def;
    let address = grid.address();
    let state = query.to(query.sort.as_deref(), query.filter.as_deref(), None);
    let again = !sent.is_empty();
    let value = |name: &str, saved: &str| typed(sent, name).unwrap_or(saved).to_string();
    let ticked = |name: &str, saved: bool| {
        if again {
            typed(sent, name).is_some()
        } else {
            saved
        }
    };
    let fields: Vec<&Field> = grid
        .records
        .readable()
        .into_iter()
        .filter(|f| f.physical_column.is_some())
        .collect();
    // What is on the screen: the saved definition, with what the address says instead.
    let keys = query.keys(def);
    let groups = query.groups(def);
    let filter = query.condition(def).ok().flatten();
    let sortable_fields: Vec<(String, String)> = std::iter::once((String::new(), String::new()))
        .chain(
            fields
                .iter()
                .filter(|f| sortable(f.ty))
                .map(|f| (f.internal_name.clone(), f.name.clone())),
        )
        .collect();
    let groupable_fields: Vec<(String, String)> = std::iter::once((String::new(), String::new()))
        .chain(
            fields
                .iter()
                .filter(|f| groupable(f.ty))
                .map(|f| (f.internal_name.clone(), f.name.clone())),
        )
        .collect();
    let shown = |field: &Field| {
        def.columns.is_empty() || def.columns.iter().any(|c| c.field == field.internal_name)
    };
    let position = |field: &Field| {
        def.columns
            .iter()
            .position(|c| c.field == field.internal_name)
            .map(|at| (at + 1).to_string())
            .unwrap_or_default()
    };
    let width = |field: &Field| {
        def.columns
            .iter()
            .find(|c| c.field == field.internal_name)
            .and_then(|c| c.width)
            .map(|w| w.to_string())
            .unwrap_or_default()
    };
    html! {
        section.nx-panel-body #nx-view-settings {
            header.nx-panel-head {
                h2 { (i18n::t(l, "view.settings")) }
                a.nx-panel-close href={ (address) (state) } { (i18n::t(l, "form.close")) }
            }
            form.nx-form hx-put=(address) hx-target="#nx-view-settings" hx-swap="outerHTML" {
                (page::form_start(&inside.principal.csrf(), problems))
                input type="hidden" name="rev" value=(value("rev", &grid.view.rev.to_string()));
                // The form edits the name in the main language, whatever the reader's is.
                @let plain = inside.plain.view(grid.view.tbl_id, &grid.view.internal_name).map_or(grid.view.name.as_str(), |v| v.name.as_str());
                (page::field(&i18n::t(l, "form.name"), "name", "text", &value("name", plain), true, problems))
                (inside.other_name_field(&value("label_other", &inside.other_name(no50kyear_core::catalog::Labelled::View, grid.view.id)), problems))
                (page::field(&i18n::t(l, "form.internal_name"), "internal_name", "text", &value("internal_name", &grid.view.internal_name), true, problems))
                label.nx-check {
                    input type="checkbox" name="default" value="1" checked[ticked("default", grid.view.is_default)];
                    span { (i18n::t(l, "view.is_default")) }
                }

                fieldset.nx-view-part {
                    legend { (i18n::t(l, "view.columns")) }
                    @if let Some(problem) = problems.field("columns") {
                        span.nx-field-error role="alert" { (problem) }
                    }
                    table {
                        thead { tr {
                            th { (i18n::t(l, "field.option.position")) }
                            th { (i18n::t(l, "view.column_shown")) }
                            th { (i18n::t(l, "view.column_width")) }
                        } }
                        tbody {
                            @for field in &fields {
                                @let name = &field.internal_name;
                                tr {
                                    td {
                                        input.nx-option-pos type="number" min="1" name={ "c." (name) ".pos" }
                                          value=(value(&format!("c.{name}.pos"), &position(field)))
                                          aria-label=(i18n::t(l, "field.option.position"));
                                    }
                                    td {
                                        label.nx-check {
                                            input type="checkbox" name={ "c." (name) ".on" } value="1"
                                              checked[ticked(&format!("c.{name}.on"), shown(field))];
                                            span { (field.name) }
                                        }
                                    }
                                    td {
                                        input.nx-option-pos type="number" min="40" max="2000" name={ "c." (name) ".w" }
                                          value=(value(&format!("c.{name}.w"), &width(field)))
                                          aria-label=(i18n::t(l, "view.column_width"));
                                    }
                                }
                            }
                        }
                    }
                    @if let Some(problem) = problems.field("freeze") {
                        span.nx-field-error role="alert" { (problem) }
                    }
                    label.nx-field {
                        span.nx-field-label { (i18n::t(l, "view.freeze")) }
                        input.nx-option-pos type="number" min="0" max=(VIEW_FREEZE_MAX) name="freeze"
                          value=(value("freeze", &def.frozen().to_string()));
                    }
                }

                fieldset.nx-view-part {
                    legend { (i18n::t(l, "view.order")) }
                    @if let Some(problem) = problems.field("sort") {
                        span.nx-field-error role="alert" { (problem) }
                    }
                    @for at in 0..VIEW_SORT_MAX {
                        @let saved = keys.get(at);
                        div.nx-view-key {
                            select name={ "s." (at) ".f" } aria-label=(i18n::t_with(l, "view.order_key", &[("n", (at + 1).to_string())])) {
                                @let chosen = value(&format!("s.{at}.f"), saved.map_or("", |(name, _)| name.as_str()));
                                @for (name, label) in &sortable_fields {
                                    option value=(name) selected[*name == chosen] { (label) }
                                }
                            }
                            label.nx-check {
                                input type="checkbox" name={ "s." (at) ".d" } value="1"
                                  checked[ticked(&format!("s.{at}.d"), saved.is_some_and(|(_, descending)| *descending))];
                                span { (i18n::t(l, "view.descending")) }
                            }
                        }
                    }
                }

                fieldset.nx-view-part {
                    legend { (i18n::t(l, "board.settings")) }
                    @for code in ["board_by", "board_sum"] {
                        @if let Some(problem) = problems.field(code) {
                            span.nx-field-error role="alert" { (problem) }
                        }
                    }
                    @let saved = grid.def.board.clone().unwrap_or_default();
                    label.nx-field {
                        span.nx-field-label { (i18n::t(l, "board.by")) }
                        select name="board_by" {
                            @let chosen = value("board_by", &saved.by);
                            option value="" { (i18n::t(l, "board.none")) }
                            @for field in grid.records.readable().into_iter().filter(|f| no50kyear_records::views::board_field(f.ty)) {
                                option value=(field.internal_name) selected[field.internal_name == chosen] { (field.name) }
                            }
                        }
                    }
                    label.nx-field {
                        span.nx-field-label { (i18n::t(l, "board.sum")) }
                        select name="board_sum" {
                            @let chosen = value("board_sum", saved.sum.as_deref().unwrap_or(""));
                            option value="" { "—" }
                            @for field in grid.records.readable().into_iter().filter(|f| f.ty == FieldType::Number) {
                                option value=(field.internal_name) selected[field.internal_name == chosen] { (field.name) }
                            }
                        }
                    }
                    p.nx-note { (i18n::t(l, "board.hint")) }
                }

                fieldset.nx-view-part {
                    legend { (i18n::t(l, "calendar.settings")) }
                    @for code in ["calendar_start", "calendar_end", "calendar_color"] {
                        @if let Some(problem) = problems.field(code) {
                            span.nx-field-error role="alert" { (problem) }
                        }
                    }
                    @let saved = grid.def.calendar.clone().unwrap_or_default();
                    @let dates: Vec<_> = grid.records.readable().into_iter().filter(|f| no50kyear_records::views::calendar_field(f.ty)).collect();
                    label.nx-field {
                        span.nx-field-label { (i18n::t(l, "calendar.start")) }
                        select name="calendar_start" {
                            @let chosen = value("calendar_start", &saved.start);
                            option value="" { (i18n::t(l, "calendar.none")) }
                            @for field in &dates {
                                option value=(field.internal_name) selected[field.internal_name == chosen] { (field.name) }
                            }
                        }
                    }
                    label.nx-field {
                        span.nx-field-label { (i18n::t(l, "calendar.end")) }
                        select name="calendar_end" {
                            @let chosen = value("calendar_end", saved.end.as_deref().unwrap_or(""));
                            option value="" { "—" }
                            @for field in &dates {
                                option value=(field.internal_name) selected[field.internal_name == chosen] { (field.name) }
                            }
                        }
                    }
                    label.nx-field {
                        span.nx-field-label { (i18n::t(l, "calendar.color")) }
                        select name="calendar_color" {
                            @let chosen = value("calendar_color", saved.color.as_deref().unwrap_or(""));
                            option value="" { "—" }
                            @for field in grid.records.readable().into_iter().filter(|f| f.ty == FieldType::Choice) {
                                option value=(field.internal_name) selected[field.internal_name == chosen] { (field.name) }
                            }
                        }
                    }
                    p.nx-note { (i18n::t(l, "calendar.hint")) }
                }

                // A Gantt chart (plan 7.1).
                fieldset.nx-view-part {
                    legend { (i18n::t(l, "gantt.settings")) }
                    @for code in ["gantt_start", "gantt_end", "gantt_progress", "gantt_depends", "gantt_group", "gantt_color", "gantt_milestone", "gantt_baseline", "gantt_critical"] {
                        @if let Some(problem) = problems.field(code) {
                            span.nx-field-error role="alert" { (problem) }
                        }
                    }
                    @let saved = grid.def.gantt.clone().unwrap_or_default();
                    @let gantt_fields = grid.records.readable();
                    @let gantt_dates: Vec<&Field> = gantt_fields.iter().copied().filter(|f| no50kyear_records::views::calendar_field(f.ty)).collect();
                    @let gantt_numbers: Vec<&Field> = gantt_fields.iter().copied().filter(|f| f.ty == FieldType::Number).collect();
                    @let gantt_links: Vec<&Field> = gantt_fields.iter().copied().chain(grid.records.link_lists()).filter(|f| grid.records.links_to_itself(f)).collect();
                    @let gantt_groups: Vec<&Field> = gantt_fields.iter().copied().filter(|f| no50kyear_records::views::board_field(f.ty)).collect();
                    @let gantt_choices: Vec<&Field> = gantt_fields.iter().copied().filter(|f| f.ty == FieldType::Choice).collect();
                    @let gantt_bools: Vec<&Field> = gantt_fields.iter().copied().filter(|f| f.ty == FieldType::Bool).collect();
                    @for (name, label, list, saved_value, none) in [
                        ("gantt_start", "gantt.start", &gantt_dates, saved.start.as_str(), "gantt.none"),
                        ("gantt_end", "gantt.end", &gantt_dates, saved.end.as_deref().unwrap_or(""), ""),
                        ("gantt_progress", "gantt.progress", &gantt_numbers, saved.progress.as_deref().unwrap_or(""), ""),
                        ("gantt_depends", "gantt.depends", &gantt_links, saved.depends.as_deref().unwrap_or(""), ""),
                        ("gantt_group", "gantt.group", &gantt_groups, saved.group.as_deref().unwrap_or(""), ""),
                        ("gantt_color", "gantt.color", &gantt_choices, saved.color.as_deref().unwrap_or(""), ""),
                        ("gantt_milestone", "gantt.milestone", &gantt_bools, saved.milestone.as_deref().unwrap_or(""), ""),
                        ("gantt_baseline_start", "gantt.baseline_start", &gantt_dates, saved.baseline_start.as_deref().unwrap_or(""), ""),
                        ("gantt_baseline_end", "gantt.baseline_end", &gantt_dates, saved.baseline_end.as_deref().unwrap_or(""), ""),
                    ] {
                        label.nx-field {
                            span.nx-field-label { (gantt_label(l, label)) }
                            select name=(name) {
                                @let chosen = value(name, saved_value);
                                option value="" { @if none.is_empty() { "—" } @else { (i18n::t(l, "gantt.none")) } }
                                @for field in list {
                                    option value=(field.internal_name) selected[field.internal_name == chosen] { (field.name) }
                                }
                            }
                        }
                    }
                    label.nx-check {
                        input type="checkbox" name="gantt_critical" value="1" checked[ticked("gantt_critical", saved.critical)];
                        span { (i18n::t(l, "gantt.critical")) }
                    }
                    p.nx-note { (i18n::t(l, "gantt.hint")) }
                }

                // A map (plan 7.2).
                fieldset.nx-view-part {
                    legend { (i18n::t(l, "map.settings")) }
                    @for code in ["map_location", "map_color"] {
                        @if let Some(problem) = problems.field(code) {
                            span.nx-field-error role="alert" { (problem) }
                        }
                    }
                    @let saved = grid.def.map.clone().unwrap_or_default();
                    label.nx-field {
                        span.nx-field-label { (i18n::t(l, "map.location")) }
                        select name="map_location" {
                            @let chosen = value("map_location", &saved.location);
                            option value="" { (i18n::t(l, "map.none")) }
                            @for field in grid.records.readable().into_iter().filter(|f| f.ty == FieldType::Location) {
                                option value=(field.internal_name) selected[field.internal_name == chosen] { (field.name) }
                            }
                        }
                    }
                    label.nx-field {
                        span.nx-field-label { (i18n::t(l, "map.color")) }
                        select name="map_color" {
                            @let chosen = value("map_color", saved.color.as_deref().unwrap_or(""));
                            option value="" { "—" }
                            @for field in grid.records.readable().into_iter().filter(|f| f.ty == FieldType::Choice) {
                                option value=(field.internal_name) selected[field.internal_name == chosen] { (field.name) }
                            }
                        }
                    }
                    p.nx-note { (i18n::t(l, "map.hint")) }
                }

                // Conditional formatting (plan 5.3): up to five rules of one test each.
                fieldset.nx-view-part {
                    legend { (i18n::t(l, "highlight.settings")) }
                    @if let Some(problem) = problems.field("formats") {
                        span.nx-field-error role="alert" { (problem) }
                    }
                    @let testable: Vec<&Field> = grid.records.readable().into_iter().filter(|f| f.physical_column.is_some()).collect();
                    @for at in 0..no50kyear_core::catalog::HIGHLIGHTS_MAX {
                        @let saved = grid.def.formats.get(at);
                        @let simple = saved.and_then(|h| grid.records.simple_filter(&h.when));
                        @let chosen_field = value(&format!("h.{at}.f"), simple.as_ref().map_or("", |f| f.field.internal_name.as_str()));
                        @let saved_test = simple.as_ref().and_then(|f| TESTS.iter().find(|(t, _)| *t == f.test)).map_or("eq", |(_, n)| *n);
                        @let chosen_test = value(&format!("h.{at}.t"), saved_test);
                        @let saved_value = simple.as_ref().map(|f| grid.text(f.field, &f.value)).unwrap_or_default();
                        @let chosen_value = value(&format!("h.{at}.v"), &saved_value);
                        @let chosen_color = value(&format!("h.{at}.c"), saved.map_or("yellow", |h| h.color.as_str()));
                        div.nx-view-key.nx-highlight {
                            select name={ "h." (at) ".f" } aria-label=(i18n::t_with(l, "highlight.rule", &[("n", (at + 1).to_string())])) {
                                option value="" { "—" }
                                @for field in &testable {
                                    option value=(field.internal_name) selected[field.internal_name == chosen_field] { (field.name) }
                                }
                            }
                            select name={ "h." (at) ".t" } aria-label=(i18n::t(l, "highlight.test")) {
                                @for (test, name) in TESTS {
                                    option value=(name) selected[*name == chosen_test] { (test_label(l, test)) }
                                }
                            }
                            input type="text" name={ "h." (at) ".v" } value=(chosen_value) aria-label=(i18n::t(l, "highlight.value"));
                            select name={ "h." (at) ".c" } aria-label=(i18n::t(l, "highlight.color")) {
                                @for color in no50kyear_core::catalog::COLORS {
                                    option value=(color) selected[color == chosen_color] { (crate::workspace::color_label(l, color)) }
                                }
                            }
                            label.nx-check {
                                input type="checkbox" name={ "h." (at) ".cell" } value="1"
                                  checked[ticked(&format!("h.{at}.cell"), saved.is_some_and(|h| h.field.is_some()))];
                                span { (i18n::t(l, "highlight.cell")) }
                            }
                        }
                    }
                    p.nx-note { (i18n::t(l, "highlight.hint")) }
                }

                // Buttons on the rows (plan 5.5): a button script of the app each.
                @let scripts: Vec<&no50kyear_core::catalog::Script> = grid.inside().catalog
                    .scripts(grid.place.app.id).filter(|s| s.kind == "button").collect();
                @if !scripts.is_empty() || !grid.def.actions.is_empty() {
                    fieldset.nx-view-part {
                        legend { (i18n::t(l, "view.actions")) }
                        @if let Some(problem) = problems.field("actions") {
                            span.nx-field-error role="alert" { (problem) }
                        }
                        @for at in 0..no50kyear_core::catalog::ROW_ACTIONS_MAX {
                            @let saved = grid.def.actions.get(at);
                            @let chosen_script = value(&format!("a.{at}.script"), saved.map_or("", |a| a.script.as_str()));
                            @let chosen_label = value(&format!("a.{at}.label"), saved.map_or("", |a| a.label.as_str()));
                            div.nx-view-key {
                                select name={ "a." (at) ".script" } aria-label=(i18n::t_with(l, "view.action", &[("n", (at + 1).to_string())])) {
                                    option value="" { "—" }
                                    @if !chosen_script.is_empty() && !scripts.iter().any(|s| s.internal_name == chosen_script) {
                                        option value=(chosen_script) selected { (chosen_script) }
                                    }
                                    @for s in &scripts {
                                        option value=(s.internal_name) selected[s.internal_name == chosen_script] { (s.name) }
                                    }
                                }
                                input type="text" name={ "a." (at) ".label" } value=(chosen_label)
                                  aria-label=(i18n::t(l, "view.action_label")) placeholder=(i18n::t(l, "view.action_label"));
                            }
                        }
                        p.nx-note { (i18n::t(l, "view.actions_hint")) }
                    }
                }

                // A gallery, a chart, a pivot (plan 5.2).
                @let readable = grid.records.readable();
                @let measures: Vec<(String, String)> = std::iter::once((String::new(), i18n::t(l, "chart.count")))
                    .chain(readable.iter().flat_map(|f| {
                        Aggregate::ALL.into_iter()
                            .filter(move |a| *a != Aggregate::Count && a.fits(f.ty) && f.ty == FieldType::Number)
                            .map(move |a| (format!("{}:{}", a.as_str(), f.internal_name), format!("{} – {}", aggregate_label(l, a), f.name)))
                    }))
                    .collect();
                @let groupable: Vec<&Field> = readable.iter().copied().filter(|f| no50kyear_records::groupable(f.ty)).collect();
                fieldset.nx-view-part {
                    legend { (i18n::t(l, "gallery.settings")) }
                    @for code in ["gallery_cover", "kind"] {
                        @if let Some(problem) = problems.field(code) {
                            span.nx-field-error role="alert" { (problem) }
                        }
                    }
                    @let saved = grid.def.gallery.clone();
                    label.nx-check {
                        input type="checkbox" name="gallery" value="1" checked[ticked("gallery", saved.is_some())];
                        span { (i18n::t(l, "gallery.on")) }
                    }
                    label.nx-field {
                        span.nx-field-label { (i18n::t(l, "gallery.cover")) }
                        select name="gallery_cover" {
                            @let chosen = value("gallery_cover", saved.as_ref().and_then(|g| g.cover.as_deref()).unwrap_or(""));
                            option value="" { "—" }
                            @for field in readable.iter().filter(|f| f.ty.holds_documents()) {
                                option value=(field.internal_name) selected[field.internal_name == chosen] { (field.name) }
                            }
                        }
                    }
                }
                fieldset.nx-view-part {
                    legend { (i18n::t(l, "chart.settings")) }
                    @for code in ["chart_by", "chart_measure", "chart_across", "chart_second", "chart_goal"] {
                        @if let Some(problem) = problems.field(code) {
                            span.nx-field-error role="alert" { (problem) }
                        }
                    }
                    @let saved = grid.def.chart.clone();
                    label.nx-field {
                        span.nx-field-label { (i18n::t(l, "chart.by")) }
                        select name="chart_by" {
                            @let chosen = value("chart_by", saved.as_ref().map_or("", |c| c.by.as_str()));
                            option value="" { (i18n::t(l, "chart.none")) }
                            @for field in &groupable {
                                option value=(field.internal_name) selected[field.internal_name == chosen] { (field.name) }
                            }
                        }
                    }
                    label.nx-field {
                        span.nx-field-label { (i18n::t(l, "chart.kind")) }
                        select name="chart_kind" {
                            @let chosen = value("chart_kind", saved.as_ref().map_or("bar", |c| c.kind.as_str()));
                            @for (kind, label) in [
                                ("bar", i18n::t(l, "chart.bar")), ("line", i18n::t(l, "chart.line")), ("pie", i18n::t(l, "chart.pie")),
                                ("area", i18n::t(l, "chart.area")), ("stacked", i18n::t(l, "chart.stacked")), ("scatter", i18n::t(l, "chart.scatter")),
                                ("gauge", i18n::t(l, "chart.gauge")), ("funnel", i18n::t(l, "chart.funnel")), ("heatmap", i18n::t(l, "chart.heatmap")),
                            ] {
                                option value=(kind) selected[kind == chosen] { (label) }
                            }
                        }
                    }
                    label.nx-field {
                        span.nx-field-label { (i18n::t(l, "chart.measure_label")) }
                        select name="chart_measure" {
                            @let saved_measure = saved.as_ref().and_then(|c| c.measure.as_ref()).map(|m| format!("{}:{}", m.aggregate.as_str(), m.field)).unwrap_or_default();
                            @let chosen = value("chart_measure", &saved_measure);
                            @for (code, label) in &measures {
                                option value=(code) selected[*code == chosen] { (label) }
                            }
                        }
                    }
                    // Release 1.2: what the newer kinds need.
                    label.nx-field {
                        span.nx-field-label { (i18n::t(l, "chart.across")) }
                        select name="chart_across" {
                            @let chosen = value("chart_across", saved.as_ref().and_then(|c| c.across.as_deref()).unwrap_or(""));
                            option value="" { "—" }
                            @for field in &groupable {
                                option value=(field.internal_name) selected[field.internal_name == chosen] { (field.name) }
                            }
                        }
                    }
                    label.nx-field {
                        span.nx-field-label { (i18n::t(l, "chart.second")) }
                        select name="chart_second" {
                            @let saved_measure = saved.as_ref().and_then(|c| c.second.as_ref()).map(|m| format!("{}:{}", m.aggregate.as_str(), m.field)).unwrap_or_default();
                            @let chosen = value("chart_second", &saved_measure);
                            @for (code, label) in &measures {
                                option value=(code) selected[*code == chosen] { (label) }
                            }
                        }
                    }
                    label.nx-field {
                        span.nx-field-label { (i18n::t(l, "chart.goal")) }
                        input type="text" inputmode="decimal" name="chart_goal" value=(value("chart_goal", saved.as_ref().and_then(|c| c.goal.as_deref()).unwrap_or("")));
                    }
                    p.nx-note { (i18n::t(l, "chart.hint")) }
                }
                fieldset.nx-view-part {
                    legend { (i18n::t(l, "pivot.settings")) }
                    @for code in ["pivot_rows", "pivot_columns", "pivot_measure"] {
                        @if let Some(problem) = problems.field(code) {
                            span.nx-field-error role="alert" { (problem) }
                        }
                    }
                    @let saved = grid.def.pivot.clone();
                    @for (code, label, saved_field) in [
                        ("pivot_rows", i18n::t(l, "pivot.rows"), saved.as_ref().map_or("", |p| p.rows.as_str())),
                        ("pivot_columns", i18n::t(l, "pivot.columns"), saved.as_ref().map_or("", |p| p.columns.as_str())),
                    ] {
                        label.nx-field {
                            span.nx-field-label { (label) }
                            select name=(code) {
                                @let chosen = value(code, saved_field);
                                option value="" { (i18n::t(l, "pivot.none")) }
                                @for field in &groupable {
                                    option value=(field.internal_name) selected[field.internal_name == chosen] { (field.name) }
                                }
                            }
                        }
                    }
                    label.nx-field {
                        span.nx-field-label { (i18n::t(l, "chart.measure_label")) }
                        select name="pivot_measure" {
                            @let saved_measure = saved.as_ref().and_then(|p| p.measure.as_ref()).map(|m| format!("{}:{}", m.aggregate.as_str(), m.field)).unwrap_or_default();
                            @let chosen = value("pivot_measure", &saved_measure);
                            @for (code, label) in &measures {
                                option value=(code) selected[*code == chosen] { (label) }
                            }
                        }
                    }
                }

                fieldset.nx-view-part {
                    legend { (i18n::t(l, "view.groups")) }
                    @if let Some(problem) = problems.field("group") {
                        span.nx-field-error role="alert" { (problem) }
                    }
                    @for at in 0..VIEW_GROUP_MAX {
                        select name={ "g." (at) } aria-label=(i18n::t_with(l, "view.group_key", &[("n", (at + 1).to_string())])) {
                            @let chosen = value(&format!("g.{at}"), groups.get(at).map_or("", String::as_str));
                            @for (name, label) in &groupable_fields {
                                option value=(name) selected[*name == chosen] { (label) }
                            }
                        }
                    }
                }

                fieldset.nx-view-part {
                    legend { (i18n::t(l, "view.footer")) }
                    @if let Some(problem) = problems.field("aggregates") {
                        span.nx-field-error role="alert" { (problem) }
                    }
                    @for field in &fields {
                        @let name = &field.internal_name;
                        @let saved = def.aggregates.get(name).map_or("", |a| a.as_str());
                        @let chosen = value(&format!("a.{name}"), saved);
                        label.nx-view-key {
                            span { (field.name) }
                            select name={ "a." (name) } {
                                option value="" selected[chosen.is_empty()] { "" }
                                @for aggregate in Aggregate::ALL.into_iter().filter(|a| a.fits(field.ty)) {
                                    option value=(aggregate.as_str()) selected[aggregate.as_str() == chosen] {
                                        (aggregate_label(l, aggregate))
                                    }
                                }
                            }
                        }
                    }
                }

                fieldset.nx-view-part {
                    legend { (i18n::t(l, "view.filter")) }
                    @if let Some(problem) = problems.field("filter") {
                        span.nx-field-error role="alert" { (problem) }
                    }
                    // The filter that is applied right now; the builder changes it.
                    input type="hidden" name="filter" value=(value("filter", &encode_filter(filter.as_ref())));
                    p.nx-note data-filter=(if filter.is_some() { "set" } else { "none" }) {
                        @if filter.is_some() { (i18n::t(l, "view.filter_kept")) } @else { (i18n::t(l, "view.filter_none")) }
                    }
                    label.nx-check {
                        input type="checkbox" name="no_filter" value="1" checked[ticked("no_filter", false)];
                        span { (i18n::t(l, "view.filter_drop")) }
                    }
                }
                button type="submit" { (i18n::t(l, "form.save")) }
            }

            (super::computed::list(grid))

            // What is on the screen, as a view of its own.
            form.nx-form hx-post={ (grid.place.base()) "/views" } {
                h2 { (i18n::t(l, "view.new")) }
                input type="hidden" name="from" value=(grid.view.internal_name);
                input type="hidden" name="sort" value=(keys.iter().map(|(name, d)| format!("{}{name}", if *d { "-" } else { "" })).collect::<Vec<_>>().join(","));
                input type="hidden" name="group" value=(groups.join(","));
                input type="hidden" name="filter" value=(encode_filter(filter.as_ref()));
                (page::field(&i18n::t(l, "form.name"), "name", "text", "", true, &page::Problems::none()))
                button type="submit" { (i18n::t(l, "form.create")) }
            }

            @if inside.admin() {
                p { a #nx-public-links href={ (address) "/links" } { (i18n::t(l, "link.manage")) } }
            }

            @if !grid.view.is_default {
                form.nx-form hx-delete=(address) hx-confirm=(i18n::t(l, "view.delete_confirm_view")) {
                    button.nx-danger type="submit" { (i18n::t(l, "view.delete")) }
                }
            }
        }
    }
}

/// The definition a settings form describes.
fn definition(grid: &Grid, sent: &[(String, String)]) -> Result<ViewDef, Error> {
    let fields: Vec<&Field> = grid
        .records
        .readable()
        .into_iter()
        .filter(|f| f.physical_column.is_some())
        .collect();
    // The columns that are ticked, by their numbers; those without one keep their place behind.
    let mut columns: Vec<(u32, usize, ViewColumn)> = Vec::new();
    for (at, field) in fields.iter().enumerate() {
        let name = &field.internal_name;
        if typed(sent, &format!("c.{name}.on")).is_none() {
            continue;
        }
        let position = typed(sent, &format!("c.{name}.pos"))
            .and_then(|p| p.trim().parse::<u32>().ok())
            .unwrap_or(u32::MAX);
        let width = match typed(sent, &format!("c.{name}.w")).map(str::trim) {
            None | Some("") => None,
            Some(w) => Some(w.parse::<u32>().map_err(|_| {
                Error::not_valid(vec![no50kyear_core::FieldError::new(
                    "columns",
                    "view.width_not_valid",
                )])
            })?),
        };
        columns.push((
            position,
            at,
            ViewColumn {
                field: name.clone(),
                width,
            },
        ));
    }
    columns.sort_by_key(|(position, at, _)| (*position, *at));
    let in_table_order = columns.windows(2).all(|pair| pair[0].1 < pair[1].1);
    let plain = columns.len() == fields.len()
        && in_table_order
        && columns.iter().all(|(_, _, c)| c.width.is_none());
    let mut def = ViewDef {
        // Every field as the table has them: said by listing none, so that new fields show too.
        columns: if plain {
            Vec::new()
        } else {
            columns.into_iter().map(|(_, _, c)| c).collect()
        },
        ..ViewDef::default()
    };
    // One column stays by itself: only another number is said.
    def.freeze = match typed(sent, "freeze").map(str::trim) {
        None | Some("") => None,
        Some(n) => match n.parse::<u32>() {
            Ok(1) => None,
            Ok(n) => Some(n),
            Err(_) => {
                return Err(Error::not_valid(vec![no50kyear_core::FieldError::new(
                    "freeze",
                    "view.freeze_not_valid",
                )]));
            }
        },
    };
    for at in 0..VIEW_SORT_MAX {
        if let Some(field) = typed(sent, &format!("s.{at}.f")).filter(|f| !f.is_empty()) {
            def.sort.push(ViewSort {
                field: field.to_string(),
                desc: typed(sent, &format!("s.{at}.d")).is_some(),
            });
        }
    }
    for at in 0..VIEW_GROUP_MAX {
        if let Some(field) = typed(sent, &format!("g.{at}")).filter(|f| !f.is_empty()) {
            def.group.push(field.to_string());
        }
    }
    for field in &fields {
        if let Some(chosen) =
            typed(sent, &format!("a.{}", field.internal_name)).filter(|a| !a.is_empty())
        {
            let aggregate = Aggregate::parse(chosen).ok_or_else(bad_request)?;
            def.aggregates
                .insert(field.internal_name.clone(), aggregate);
        }
    }
    if typed(sent, "no_filter").is_none() {
        def.filter = decode_filter(typed(sent, "filter").unwrap_or(""))?;
    }
    // A field to make columns of: the view is a board.
    // A start field: the view is a calendar.
    if let Some(start) = typed(sent, "calendar_start").filter(|f| !f.is_empty()) {
        let other = |name: &str| {
            typed(sent, name)
                .filter(|f| !f.is_empty())
                .map(String::from)
        };
        def.calendar = Some(no50kyear_core::catalog::Calendar {
            start: start.to_string(),
            end: other("calendar_end"),
            color: other("calendar_color"),
        });
    }
    // A start field for the Gantt chart: the view is one.
    if let Some(start) = typed(sent, "gantt_start").filter(|f| !f.is_empty()) {
        let other = |name: &str| {
            typed(sent, name)
                .filter(|f| !f.is_empty())
                .map(String::from)
        };
        def.gantt = Some(no50kyear_core::catalog::Gantt {
            start: start.to_string(),
            end: other("gantt_end"),
            progress: other("gantt_progress"),
            depends: other("gantt_depends"),
            group: other("gantt_group"),
            color: other("gantt_color"),
            milestone: other("gantt_milestone"),
            baseline_start: other("gantt_baseline_start"),
            baseline_end: other("gantt_baseline_end"),
            critical: typed(sent, "gantt_critical").is_some(),
        });
    }
    // A location field for the map: the view is one.
    if let Some(location) = typed(sent, "map_location").filter(|f| !f.is_empty()) {
        def.map = Some(no50kyear_core::catalog::MapView {
            location: location.to_string(),
            color: typed(sent, "map_color")
                .filter(|f| !f.is_empty())
                .map(String::from),
        });
    }
    // A measure as the form sends it: `aggregate:field`, or nothing for the count.
    let measure = |name: &str| -> Result<Option<no50kyear_core::catalog::Measure>, Error> {
        match typed(sent, name).filter(|m| !m.is_empty()) {
            None => Ok(None),
            Some(code) => {
                let (aggregate, field) = code.split_once(':').ok_or_else(bad_request)?;
                Ok(Some(no50kyear_core::catalog::Measure {
                    field: field.to_string(),
                    aggregate: Aggregate::parse(aggregate).ok_or_else(bad_request)?,
                }))
            }
        }
    };
    if typed(sent, "gallery").is_some() {
        def.gallery = Some(no50kyear_core::catalog::Gallery {
            cover: typed(sent, "gallery_cover")
                .filter(|f| !f.is_empty())
                .map(String::from),
        });
    }
    if let Some(by) = typed(sent, "chart_by").filter(|f| !f.is_empty()) {
        def.chart = Some(no50kyear_core::catalog::Chart {
            kind: no50kyear_core::catalog::ChartKind::parse(
                typed(sent, "chart_kind").unwrap_or("bar"),
            )
            .ok_or_else(bad_request)?,
            by: by.to_string(),
            measure: measure("chart_measure")?,
            across: typed(sent, "chart_across")
                .filter(|f| !f.is_empty())
                .map(String::from),
            second: measure("chart_second")?,
            // As typed: a comma is a decimal point.
            goal: typed(sent, "chart_goal")
                .map(|g| g.trim().replace(',', "."))
                .filter(|g| !g.is_empty()),
        });
    }
    if let (Some(rows), Some(columns)) = (
        typed(sent, "pivot_rows").filter(|f| !f.is_empty()),
        typed(sent, "pivot_columns").filter(|f| !f.is_empty()),
    ) {
        def.pivot = Some(no50kyear_core::catalog::Pivot {
            rows: rows.to_string(),
            columns: columns.to_string(),
            measure: measure("pivot_measure")?,
        });
    }
    if let Some(by) = typed(sent, "board_by").filter(|f| !f.is_empty()) {
        def.board = Some(no50kyear_core::catalog::Board {
            by: by.to_string(),
            sum: typed(sent, "board_sum")
                .filter(|f| !f.is_empty())
                .map(String::from),
        });
    }
    Ok(def)
}

/// Saves the settings of a view (PUT `…/v/{view}`).
pub async fn save_view(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
    axum::Form(sent): axum::Form<Vec<(String, String)>>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    let l = grid.l();
    let saved = async {
        let rev: i64 = typed(&sent, "rev")
            .and_then(|r| r.parse().ok())
            .ok_or_else(bad_request)?;
        let mut def = definition(&grid, &sent)?;
        // The calculated columns are made in their own builder (`computed`).
        def.computed = grid.view.definition().computed;
        // The rules of conditional formatting: one test of one field each,
        // read like the quick filter reads it.
        for at in 0..no50kyear_core::catalog::HIGHLIGHTS_MAX {
            let part = |name: &str| typed(&sent, &format!("h.{at}.{name}")).unwrap_or("");
            let Some(when) = super::leaf(&grid, &mut tx, part("f"), part("t"), part("v"))
                .await
                .map_err(|_| {
                    Error::not_valid(vec![no50kyear_core::FieldError::new(
                        "formats",
                        "view.format_not_valid",
                    )])
                })?
            else {
                continue;
            };
            def.formats.push(no50kyear_core::catalog::Highlight {
                when,
                color: part("c").to_string(),
                field: typed(&sent, &format!("h.{at}.cell"))
                    .is_some()
                    .then(|| part("f").to_string()),
            });
        }
        for at in 0..no50kyear_core::catalog::ROW_ACTIONS_MAX {
            let part = |name: &str| typed(&sent, &format!("a.{at}.{name}")).unwrap_or("");
            if part("script").is_empty() {
                continue;
            }
            let label = match part("label").trim() {
                "" => grid
                    .inside()
                    .catalog
                    .script(grid.place.app.id, part("script"))
                    .map_or_else(|| part("script").to_string(), |s| s.name.clone()),
                label => label.to_string(),
            };
            def.actions.push(no50kyear_core::catalog::RowAction {
                label,
                script: part("script").to_string(),
            });
        }
        let input = ViewInput {
            name: typed(&sent, "name").unwrap_or("").to_string(),
            internal_name: typed(&sent, "internal_name").unwrap_or("").to_string(),
            def,
        };
        let name = grid
            .records
            .update_view(&mut tx, &grid.view.internal_name, rev, &input)
            .await?;
        if typed(&sent, "default").is_some() && !grid.view.is_default {
            grid.records
                .make_default_view(&mut tx, &grid.view.internal_name)
                .await?;
        }
        tx.commit().await.map_err(Error::internal)?;
        inside
            .save_other_name(
                &state,
                no50kyear_ddl::structure::Named::View,
                grid.view.id,
                typed(&sent, "label_other"),
            )
            .await?;
        Ok::<_, Error>(name)
    }
    .await;
    match saved {
        Ok(name) => page::go(&inside.visitor, &format!("{}/v/{name}", grid.place.base())),
        Err(e) if page::Problems::belongs_in_form(&e) => {
            let problems = page::Problems::of(&e, &inside.visitor);
            let panel = panel(&grid, &ViewQuery::default(), &problems, &sent);
            page::form_again(
                &e,
                &inside.visitor,
                &inside.principal,
                &i18n::t(l, "view.settings"),
                panel,
            )
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// A new view of the table (POST `…/views`): the columns and the footer of
/// the view it was made from, with the order, the groups and the filter
/// that were on the screen.
pub async fn create_view(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): Path<(String, String, String)>,
    axum::Form(sent): axum::Form<Vec<(String, String)>>,
) -> Response {
    let from = typed(&sent, "from")
        .filter(|f| !f.is_empty())
        .unwrap_or("all")
        .to_string();
    grid!(state, session, ws, app, table, from => inside, tx, grid);
    let made = async {
        let shown = ViewQuery {
            sort: typed(&sent, "sort").map(String::from),
            group: typed(&sent, "group").map(String::from),
            ..ViewQuery::default()
        };
        let mut def = grid.def.clone();
        def.sort = shown
            .keys(&grid.def)
            .into_iter()
            .map(|(field, desc)| ViewSort { field, desc })
            .collect();
        def.group = shown.groups(&grid.def);
        if let Some(filter) = typed(&sent, "filter") {
            def.filter = decode_filter(filter)?;
        }
        let input = ViewInput {
            name: typed(&sent, "name").unwrap_or("").to_string(),
            internal_name: String::new(),
            def,
        };
        let name = grid.records.create_view(&mut tx, &input).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(name)
    }
    .await;
    match made {
        Ok(name) => page::go(&inside.visitor, &format!("{}/v/{name}", grid.place.base())),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// Deletes a view (DELETE `…/v/{view}`) and leads to the table.
pub async fn delete_view(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    let done = async {
        grid.records
            .delete_view(&mut tx, &grid.view.internal_name)
            .await?;
        tx.commit().await.map_err(Error::internal)
    }
    .await;
    match done {
        Ok(()) => page::go(&inside.visitor, &grid.place.base()),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// The label of a control of the Gantt chart's settings: literal keys, so
/// that the check of message keys sees them.
fn gantt_label(l: Locale, key: &str) -> String {
    match key {
        "gantt.start" => i18n::t(l, "gantt.start"),
        "gantt.end" => i18n::t(l, "gantt.end"),
        "gantt.progress" => i18n::t(l, "gantt.progress"),
        "gantt.depends" => i18n::t(l, "gantt.depends"),
        "gantt.group" => i18n::t(l, "gantt.group"),
        "gantt.milestone" => i18n::t(l, "gantt.milestone"),
        "gantt.baseline_start" => i18n::t(l, "gantt.baseline_start"),
        "gantt.baseline_end" => i18n::t(l, "gantt.baseline_end"),
        _ => i18n::t(l, "gantt.color"),
    }
}

/// The narrowest and widest a column is dragged to, in pixels.
const COLUMN_WIDTH: std::ops::RangeInclusive<u32> = 40..=2000;

/// The columns of a view after a drag in its head (POST `…/v/{view}/columns`,
/// release 1.3): `c` once per column in the new order, `name` or
/// `name:width`. Only the columns change; the rest of the view stays as it
/// is saved. Administrators only, like the settings.
pub async fn save_columns(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
    axum::Form(sent): axum::Form<Vec<(String, String)>>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    let saved = async {
        let rev: i64 = typed(&sent, "rev")
            .and_then(|r| r.parse().ok())
            .ok_or_else(bad_request)?;
        let readable = grid.records.readable();
        let mut columns: Vec<ViewColumn> = Vec::new();
        for (key, value) in &sent {
            if key != "c" {
                continue;
            }
            let (name, width) = match value.split_once(':') {
                Some((name, w)) => (
                    name,
                    Some(
                        w.parse::<u32>()
                            .ok()
                            .filter(|w| COLUMN_WIDTH.contains(w))
                            .ok_or_else(bad_request)?,
                    ),
                ),
                None => (value.as_str(), None),
            };
            let known = readable.iter().any(|f| f.internal_name == name);
            if !known || columns.iter().any(|c| c.field == name) {
                return Err(bad_request());
            }
            columns.push(ViewColumn {
                field: name.to_string(),
                width,
            });
        }
        if columns.is_empty() {
            return Err(bad_request());
        }
        // Every field in the table's order and no width: said by listing none.
        let plain = columns.len() == readable.len()
            && columns
                .iter()
                .zip(&readable)
                .all(|(c, f)| c.field == f.internal_name && c.width.is_none());
        let mut def = grid.view.definition();
        def.columns = if plain { Vec::new() } else { columns };
        let name = inside
            .plain
            .view(grid.view.tbl_id, &grid.view.internal_name)
            .map_or(grid.view.name.clone(), |v| v.name.clone());
        let input = ViewInput {
            name,
            internal_name: grid.view.internal_name.clone(),
            def,
        };
        let name = grid
            .records
            .update_view(&mut tx, &grid.view.internal_name, rev, &input)
            .await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(name)
    }
    .await;
    match saved {
        Ok(name) => {
            let back = typed(&sent, "back")
                .filter(|b| b.starts_with(&format!("{}/v/{name}", grid.place.base())))
                .map(str::to_string)
                .unwrap_or_else(|| format!("{}/v/{name}", grid.place.base()));
            page::go(&inside.visitor, &back)
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}
