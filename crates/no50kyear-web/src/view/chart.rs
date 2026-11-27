// SPDX-License-Identifier: MIT OR Apache-2.0

//! A view as a chart (plan 5.2): one bar, point or slice for each value of
//! a field, as big as the number of its records or an aggregate of a
//! number field. The groups are counted by the same statement as the
//! groups of a grid (`Records::groups`), with the view's filter, so the
//! rules of the table decide as everywhere.
//!
//! Drawn here as SVG, with the value of each mark in its `<title>` (the
//! browser shows it on hover) and the same numbers as a table below for
//! whoever does not see the picture. No script and no chart library
//! (PROGRESS Q123); the SVG is also what a print would use.

use super::*;
use no50kyear_core::catalog::{Aggregate, Chart, ChartKind, Measure};
use no50kyear_core::format;

/// The most groups a bar or line chart draws; a pie draws fewer.
const MARKS_MAX: usize = 50;
const SLICES_MAX: usize = 12;
/// How many colours the marks take in turn (`nx-chart-c0` …, in the CSS).
const COLORS: usize = 8;

/// One group: its label, its value as text and as a number to draw.
pub(super) struct Mark {
    pub(super) label: String,
    pub(super) shown: String,
    pub(super) size: f64,
}

/// The value of a group: its count, or its aggregate.
pub(super) fn group_value(measure: Option<&Measure>, group: &GroupRow) -> Value {
    match measure {
        None => Value::Number(group.count.to_string()),
        Some(_) => group.aggregates.first().cloned().unwrap_or(Value::Null),
    }
}

/// What is asked of the groups for a measure.
pub(super) fn wanted(measure: Option<&Measure>) -> Vec<(String, Aggregate)> {
    measure
        .map(|m| (m.field.clone(), m.aggregate))
        .into_iter()
        .collect()
}

/// A value of a group as text, and as a number where it is one.
pub(super) fn shown(grid: &Grid, measure: Option<&Measure>, value: &Value) -> (String, f64) {
    let l = grid.l();
    match value {
        Value::Number(n) => (format::decimal(l, n), n.parse().unwrap_or(0.0)),
        Value::Null => (String::new(), 0.0),
        other => {
            // Min and max of a field that is no number: as the field shows it.
            let field = measure.and_then(|m| {
                grid.records
                    .readable()
                    .into_iter()
                    .find(|f| f.internal_name == m.field)
            });
            let text = match field {
                Some(f) => grid.text(f, other),
                None => other.to_text(l, zone(grid.inside())),
            };
            (text, 0.0)
        }
    }
}

/// What a measure is called: "Number of records", "Sum of Stock".
pub(super) fn measure_name(grid: &Grid, measure: Option<&Measure>) -> String {
    let l = grid.l();
    let Some(measure) = measure else {
        return i18n::t(l, "chart.count");
    };
    let field = grid
        .records
        .readable()
        .into_iter()
        .find(|f| f.internal_name == measure.field)
        .map_or_else(|| measure.field.clone(), |f| f.name.clone());
    i18n::t_with(
        l,
        "chart.measure",
        &[
            ("aggregate", aggregate_label(l, measure.aggregate)),
            ("field", field),
        ],
    )
}

fn bars(marks: &[Mark], title: &str) -> Markup {
    let row = 26.0;
    let (label_width, width) = (190.0, 680.0);
    let room = width - label_width - 90.0;
    let most = marks.iter().map(|m| m.size.abs()).fold(0.0_f64, f64::max);
    let scale = if most > 0.0 { room / most } else { 0.0 };
    let height = row * marks.len() as f64 + 8.0;
    html! {
        svg.nx-chart viewBox={ "0 0 " (width) " " (height) } role="img" aria-label=(title) {
            @for (at, mark) in marks.iter().enumerate() {
                @let y = 4.0 + row * at as f64;
                @let length = (mark.size.abs() * scale).max(if mark.size != 0.0 { 1.0 } else { 0.0 });
                g {
                    title { (mark.label) ": " (mark.shown) }
                    text.nx-chart-label x=(label_width - 8.0) y=(y + row / 2.0 + 4.0) text-anchor="end" { (short(&mark.label, 28)) }
                    rect class={ "nx-chart-c" (at % COLORS) } x=(label_width) y=(y + 3.0) width=(length) height=(row - 8.0) rx="2" {}
                    text.nx-chart-value x=(label_width + length + 6.0) y=(y + row / 2.0 + 4.0) { (mark.shown) }
                }
            }
        }
    }
}

fn line(marks: &[Mark], title: &str) -> Markup {
    let (width, height) = (680.0, 300.0);
    let (left, right, top, bottom) = (70.0, 20.0, 16.0, 90.0);
    let low = marks.iter().map(|m| m.size).fold(0.0_f64, f64::min);
    let high = marks.iter().map(|m| m.size).fold(0.0_f64, f64::max);
    let span = if high > low { high - low } else { 1.0 };
    let plot = height - top - bottom;
    let y = |v: f64| top + plot - (v - low) / span * plot;
    let step = if marks.len() > 1 {
        (width - left - right) / (marks.len() - 1) as f64
    } else {
        0.0
    };
    let x = |at: usize| {
        left + step * at as f64
            + if marks.len() == 1 {
                (width - left - right) / 2.0
            } else {
                0.0
            }
    };
    let points: Vec<String> = marks
        .iter()
        .enumerate()
        .map(|(at, m)| format!("{:.1},{:.1}", x(at), y(m.size)))
        .collect();
    html! {
        svg.nx-chart viewBox={ "0 0 " (width) " " (height) } role="img" aria-label=(title) {
            // Four lines across, the lowest and highest value at the ends.
            @for n in 0..=4 {
                @let v = low + span * f64::from(n) / 4.0;
                line.nx-chart-grid x1=(left) x2=(width - right) y1=(y(v)) y2=(y(v)) {}
                text.nx-chart-axis x=(left - 6.0) y=(y(v) + 4.0) text-anchor="end" { (axis_number(v)) }
            }
            polyline.nx-chart-line points=(points.join(" ")) {}
            @for (at, mark) in marks.iter().enumerate() {
                g {
                    title { (mark.label) ": " (mark.shown) }
                    circle.nx-chart-c0 cx=(x(at)) cy=(y(mark.size)) r="4" {}
                    text.nx-chart-label transform={ "translate(" (x(at)) " " (height - bottom + 14.0) ") rotate(-40)" } text-anchor="end" { (short(&mark.label, 18)) }
                }
            }
        }
    }
}

fn pie(marks: &[Mark], title: &str) -> Markup {
    let positive: Vec<&Mark> = marks.iter().filter(|m| m.size > 0.0).collect();
    let all: f64 = positive.iter().map(|m| m.size).sum();
    let (cx, cy, r) = (130.0, 130.0, 115.0);
    let point = |a: f64| (cx + r * a.cos(), cy + r * a.sin());
    // Each slice from where the one before ended, clockwise from the top.
    let mut angle = -std::f64::consts::FRAC_PI_2;
    let mut slices = Vec::new();
    for mark in &positive {
        let part = mark.size / all;
        let (x1, y1) = point(angle);
        angle += part * std::f64::consts::TAU;
        let (x2, y2) = point(angle);
        slices.push(format!(
            "M{cx},{cy} L{x1:.2},{y1:.2} A{r},{r} 0 {} 1 {x2:.2},{y2:.2} Z",
            u8::from(part > 0.5)
        ));
    }
    html! {
        svg.nx-chart viewBox="0 0 680 270" role="img" aria-label=(title) {
            @for (at, (mark, slice)) in positive.iter().zip(&slices).enumerate() {
                g {
                    title { (mark.label) ": " (mark.shown) }
                    @if positive.len() == 1 {
                        circle class={ "nx-chart-c" (at % COLORS) } cx=(cx) cy=(cy) r=(r) {}
                    } @else {
                        path class={ "nx-chart-c" (at % COLORS) } d=(slice) {}
                    }
                    rect class={ "nx-chart-c" (at % COLORS) } x="290" y=(16.0 + 20.0 * at as f64) width="12" height="12" rx="2" {}
                    text.nx-chart-label x="310" y=(26.0 + 20.0 * at as f64) { (short(&mark.label, 34)) " – " (mark.shown) }
                }
            }
        }
    }
}

/// A label that fits beside a mark.
fn short(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        text.to_string()
    } else {
        format!("{}…", text.chars().take(most - 1).collect::<String>())
    }
}

/// A number on an axis: no more digits than it needs.
fn axis_number(v: f64) -> String {
    if v.fract().abs() < 1e-9 || v.abs() >= 100.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.2}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    }
}

/// The chart of a view that is one, for the page and for the fragment.
pub(super) async fn read(
    grid: &mut Grid<'_>,
    tx: &mut sqlx::PgConnection,
    query: &ViewQuery,
) -> Result<Markup, Error> {
    let chart: Chart = grid.def.chart.clone().unwrap_or_default();
    let by = grid
        .records
        .readable()
        .into_iter()
        .find(|f| f.internal_name == chart.by)
        // A field that is gone, or that this visitor may not read: no chart for them.
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "view.not_found"))?;
    let filter = query.request(&grid.def)?.filter;
    let measure = chart.measure.as_ref();
    let groups = grid
        .records
        .groups(
            tx,
            filter.as_ref(),
            std::slice::from_ref(&by.internal_name),
            &wanted(measure),
        )
        .await?;
    grid.name_group_links(tx, &[by], &groups).await?;
    let l = grid.l();
    let most = if chart.kind == ChartKind::Pie {
        SLICES_MAX
    } else {
        MARKS_MAX
    };
    let detail: Vec<&GroupRow> = groups.iter().filter(|g| !g.total).collect();
    let marks: Vec<Mark> = detail
        .iter()
        .take(most)
        .map(|group| {
            let key = group.keys.first().unwrap_or(&Value::Null);
            let label = if key.is_null() {
                i18n::t(l, "view.no_value")
            } else {
                grid.text(by, key)
            };
            let (shown, size) = shown(grid, measure, &group_value(measure, group));
            Mark { label, shown, size }
        })
        .collect();
    let title = format!("{} · {}", measure_name(grid, measure), by.name);
    let drawn = match chart.kind {
        ChartKind::Bar => bars(&marks, &title),
        ChartKind::Line => line(&marks, &title),
        ChartKind::Pie => pie(&marks, &title),
    };
    let total = groups
        .iter()
        .find(|g| g.total)
        .map(|g| shown(grid, measure, &group_value(measure, g)).0);
    Ok(html! {
        div #nx-chart data-kind=(chart.kind.as_str()) {
            h2.nx-chart-title { (title) }
            @if detail.len() > most {
                p.nx-note { (i18n::t_with(l, "chart.more", &[("count", most.to_string())])) }
            }
            @if chart.kind == ChartKind::Pie && marks.iter().any(|m| m.size < 0.0) {
                p.nx-note { (i18n::t(l, "chart.pie_negative")) }
            }
            @if marks.is_empty() {
                p.nx-empty { (i18n::t(l, "view.no_records")) }
            } @else {
                figure.nx-chart-figure { (drawn) }
            }
            details.nx-chart-data {
                summary { (i18n::t(l, "chart.as_table")) }
                table.nx-pivot {
                    thead { tr { th { (by.name) } th { (measure_name(grid, measure)) } } }
                    tbody {
                        @for mark in &marks {
                            tr { th scope="row" { (mark.label) } td.nx-num { (mark.shown) } }
                        }
                    }
                    @if let Some(total) = total {
                        tfoot { tr { th scope="row" { (i18n::t(l, "pivot.total")) } td.nx-num { (total) } } }
                    }
                }
            }
        }
    })
}
