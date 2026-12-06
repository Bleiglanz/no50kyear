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
/// The most columns a heat map draws (stacked bars: as many as colours).
const HEAT_COLUMNS: usize = 20;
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

fn line(marks: &[Mark], title: &str, filled: bool) -> Markup {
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
            @if filled && !marks.is_empty() {
                // An area: down to the lowest line from the first point to the last.
                @let base = y(low);
                polygon.nx-chart-area points={ (format!("{:.1},{base:.1} ", x(0))) (points.join(" ")) (format!(" {:.1},{base:.1}", x(marks.len() - 1))) } {}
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

/// A funnel: one bar a stage, centred, as wide as its value.
fn funnel(marks: &[Mark], title: &str) -> Markup {
    let row = 34.0;
    let (label_width, width) = (190.0, 680.0);
    let room = width - label_width - 20.0;
    let middle = label_width + room / 2.0;
    let most = marks
        .iter()
        .map(|m| m.size.max(0.0))
        .fold(0.0_f64, f64::max);
    let scale = if most > 0.0 { room / most } else { 0.0 };
    let height = row * marks.len() as f64 + 8.0;
    html! {
        svg.nx-chart viewBox={ "0 0 " (width) " " (height) } role="img" aria-label=(title) {
            @for (at, mark) in marks.iter().enumerate() {
                @let y = 4.0 + row * at as f64;
                @let w = (mark.size.max(0.0) * scale).max(2.0);
                g {
                    title { (mark.label) ": " (mark.shown) }
                    text.nx-chart-label x=(label_width - 8.0) y=(y + row / 2.0 + 4.0) text-anchor="end" { (short(&mark.label, 28)) }
                    rect class={ "nx-chart-c" (at % COLORS) } x=(middle - w / 2.0) y=(y + 2.0) width=(w) height=(row - 4.0) rx="3" {}
                    text.nx-chart-value.nx-chart-inside x=(middle) y=(y + row / 2.0 + 4.0) text-anchor="middle" { (mark.shown) }
                }
            }
        }
    }
}

/// One point of a scatter chart: a group at its two values.
struct Point {
    label: String,
    x_shown: String,
    x: f64,
    y_shown: String,
    y: f64,
}

/// Lowest and highest of some numbers, with room if they are all one.
fn range(values: impl Iterator<Item = f64>) -> (f64, f64) {
    let (low, high) = values.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
        (lo.min(v), hi.max(v))
    });
    if !low.is_finite() {
        (0.0, 1.0)
    } else if high > low {
        (low.min(0.0), high)
    } else {
        (low.min(0.0), low.min(0.0) + high.abs().max(1.0))
    }
}

fn scatter(points: &[Point], title: &str, x_name: &str, y_name: &str) -> Markup {
    let (width, height) = (680.0, 340.0);
    let (left, right, top, bottom) = (70.0, 20.0, 16.0, 50.0);
    let (x_low, x_high) = range(points.iter().map(|p| p.x));
    let (y_low, y_high) = range(points.iter().map(|p| p.y));
    let (plot_w, plot_h) = (width - left - right, height - top - bottom);
    let x = |v: f64| left + (v - x_low) / (x_high - x_low) * plot_w;
    let y = |v: f64| top + plot_h - (v - y_low) / (y_high - y_low) * plot_h;
    html! {
        svg.nx-chart viewBox={ "0 0 " (width) " " (height) } role="img" aria-label=(title) {
            @for n in 0..=4 {
                @let v = y_low + (y_high - y_low) * f64::from(n) / 4.0;
                line.nx-chart-grid x1=(left) x2=(width - right) y1=(y(v)) y2=(y(v)) {}
                text.nx-chart-axis x=(left - 6.0) y=(y(v) + 4.0) text-anchor="end" { (axis_number(v)) }
                @let u = x_low + (x_high - x_low) * f64::from(n) / 4.0;
                text.nx-chart-axis x=(x(u)) y=(height - bottom + 16.0) text-anchor="middle" { (axis_number(u)) }
            }
            text.nx-chart-label x=(left + plot_w / 2.0) y=(height - 8.0) text-anchor="middle" { (short(x_name, 60)) }
            text.nx-chart-label transform={ "translate(14 " (top + plot_h / 2.0) ") rotate(-90)" } text-anchor="middle" { (short(y_name, 40)) }
            @for point in points {
                g {
                    title { (point.label) ": " (point.x_shown) " · " (point.y_shown) }
                    circle.nx-chart-c0.nx-chart-point cx=(x(point.x)) cy=(y(point.y)) r="5" {}
                }
            }
        }
    }
}

/// A gauge: half a circle, filled as far as the value reaches its goal.
fn gauge(value: f64, shown: &str, goal: f64, goal_shown: &str, title: &str) -> Markup {
    let (cx, cy, r) = (340.0, 190.0, 150.0);
    let share = if goal > 0.0 {
        (value / goal).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let point = |part: f64| {
        let a = std::f64::consts::PI * (1.0 - part);
        (cx + r * a.cos(), cy - r * a.sin())
    };
    let (x0, y0) = point(0.0);
    let (x1, y1) = point(1.0);
    let (xv, yv) = point(share);
    html! {
        svg.nx-chart viewBox="0 0 680 240" role="img" aria-label=(title) {
            title { (shown) " / " (goal_shown) }
            path.nx-chart-track d=(format!("M{x0:.1} {y0:.1} A{r} {r} 0 0 1 {x1:.1} {y1:.1}")) {}
            @if share > 0.0 {
                path.nx-chart-gauge.nx-chart-c0 d=(format!("M{x0:.1} {y0:.1} A{r} {r} 0 0 1 {xv:.1} {yv:.1}")) {}
            }
            text.nx-chart-big x=(cx) y=(cy - 20.0) text-anchor="middle" { (shown) }
            text.nx-chart-label x=(cx) y=(cy + 10.0) text-anchor="middle" { "/ " (goal_shown) }
            text.nx-chart-axis x=(x0) y=(cy + 22.0) text-anchor="middle" { "0" }
            text.nx-chart-axis x=(x1) y=(cy + 22.0) text-anchor="middle" { (goal_shown) }
        }
    }
}

/// The values of groups split by a second field: rows by the first, one
/// value for each of `columns`.
struct Split {
    rows: Vec<(String, Vec<(String, f64)>)>,
    columns: Vec<String>,
}

/// The parts of a stacked bar with something in them: column, where it
/// begins, how wide it is, its value as text.
fn placed(parts: &[(String, f64)], from: f64, scale: f64) -> Vec<(usize, f64, f64, &str)> {
    let mut x = from;
    let mut out = Vec::new();
    for (column, (shown, size)) in parts.iter().enumerate() {
        let w = size.max(0.0) * scale;
        if w > 0.0 {
            out.push((column, x, w, shown.as_str()));
        }
        x += w;
    }
    out
}

/// Stacked bars: one bar a row, a part for each column, a legend.
fn stacked(split: &Split, title: &str) -> Markup {
    let row = 26.0;
    let (label_width, width) = (190.0, 680.0);
    let room = width - label_width - 20.0;
    let most = split
        .rows
        .iter()
        .map(|(_, parts)| parts.iter().map(|p| p.1.max(0.0)).sum::<f64>())
        .fold(0.0_f64, f64::max);
    let scale = if most > 0.0 { room / most } else { 0.0 };
    let legend = 22.0 * split.columns.len().div_ceil(3) as f64;
    let height = legend + row * split.rows.len() as f64 + 8.0;
    html! {
        svg.nx-chart viewBox={ "0 0 " (width) " " (height) } role="img" aria-label=(title) {
            @for (at, column) in split.columns.iter().enumerate() {
                @let (lx, ly) = (label_width + 160.0 * (at % 3) as f64, 4.0 + 22.0 * (at / 3) as f64);
                rect class={ "nx-chart-c" (at % COLORS) } x=(lx) y=(ly) width="12" height="12" rx="2" {}
                text.nx-chart-label x=(lx + 18.0) y=(ly + 10.0) { (short(column, 20)) }
            }
            @for (at, (label, parts)) in split.rows.iter().enumerate() {
                @let y = legend + 4.0 + row * at as f64;
                text.nx-chart-label x=(label_width - 8.0) y=(y + row / 2.0 + 4.0) text-anchor="end" { (short(label, 28)) }
                @for (column, x, w, shown) in placed(parts, label_width, scale) {
                    g {
                        title { (label) " · " (split.columns[column]) ": " (shown) }
                        rect class={ "nx-chart-c" (column % COLORS) } x=(x) y=(y + 3.0) width=(w) height=(row - 8.0) {}
                    }
                }
            }
        }
    }
}

/// A heat map: a cell for each row and column, the darker the more.
fn heatmap(split: &Split, title: &str) -> Markup {
    let (label_width, cell_w, cell_h, head) = (190.0, 54.0, 24.0, 70.0);
    let width = label_width + cell_w * split.columns.len() as f64 + 10.0;
    let height = head + cell_h * split.rows.len() as f64 + 4.0;
    let most = split
        .rows
        .iter()
        .flat_map(|(_, parts)| parts.iter().map(|p| p.1.abs()))
        .fold(0.0_f64, f64::max);
    html! {
        svg.nx-chart viewBox={ "0 0 " (width) " " (height) } role="img" aria-label=(title) {
            @for (at, column) in split.columns.iter().enumerate() {
                @let x = label_width + cell_w * at as f64 + cell_w / 2.0;
                text.nx-chart-label transform={ "translate(" (x) " " (head - 6.0) ") rotate(-40)" } { (short(column, 14)) }
            }
            @for (at, (label, parts)) in split.rows.iter().enumerate() {
                @let y = head + cell_h * at as f64;
                text.nx-chart-label x=(label_width - 8.0) y=(y + cell_h / 2.0 + 4.0) text-anchor="end" { (short(label, 28)) }
                @for (column, (shown, size)) in parts.iter().enumerate() {
                    @let strength = if most > 0.0 { 0.08 + 0.92 * size.abs() / most } else { 0.0 };
                    g {
                        title { (label) " · " (split.columns[column]) ": " (shown) }
                        rect.nx-chart-c0.nx-chart-cell x=(label_width + cell_w * column as f64 + 1.0) y=(y + 1.0)
                          width=(cell_w - 2.0) height=(cell_h - 2.0) fill-opacity=(format!("{strength:.2}")) {}
                    }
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

/// What the table under a chart says: its head and its rows.
type Rows = (Vec<String>, Vec<Vec<String>>, Option<String>);

/// The chart of a view that is one, for the page and for the fragment.
pub(super) async fn read(
    grid: &mut Grid<'_>,
    tx: &mut sqlx::PgConnection,
    query: &ViewQuery,
) -> Result<Markup, Error> {
    let chart: Chart = grid.def.chart.clone().unwrap_or_default();
    let readable = grid.records.readable();
    let find = |name: &str| readable.iter().copied().find(|f| f.internal_name == name);
    // A field that is gone, or that this visitor may not read: no chart for them.
    let not_found = || Error::new(ErrorKind::NotFound, "view.not_found");
    let by = find(&chart.by).ok_or_else(not_found)?;
    let split_kind = matches!(chart.kind, ChartKind::Stacked | ChartKind::Heatmap);
    let across = match (split_kind, chart.across.as_deref()) {
        (true, Some(name)) => Some(find(name).ok_or_else(not_found)?),
        (true, None) => return Err(not_found()),
        (false, _) => None,
    };
    let filter = query.request(&grid.def)?.filter;
    let measure = chart.measure.as_ref();
    let second = chart.second.as_ref();
    // A scatter asks for both of its values at once.
    let mut asked = wanted(measure);
    if chart.kind == ChartKind::Scatter {
        asked.extend(wanted(second));
    }
    let groups = grid
        .records
        .groups(
            tx,
            filter.as_ref(),
            std::slice::from_ref(&by.internal_name),
            &asked,
        )
        .await?;
    let cells = match across {
        Some(across) => {
            let both = [by.internal_name.clone(), across.internal_name.clone()];
            let cells = grid
                .records
                .groups(tx, filter.as_ref(), &both, &asked)
                .await?;
            let columns = grid
                .records
                .groups(
                    tx,
                    filter.as_ref(),
                    std::slice::from_ref(&across.internal_name),
                    &asked,
                )
                .await?;
            grid.name_group_links(tx, &[by, across], &cells).await?;
            Some((cells, columns))
        }
        None => {
            grid.name_group_links(tx, &[by], &groups).await?;
            None
        }
    };
    let l = grid.l();
    let label = |field: &Field, key: &Value| {
        if key.is_null() {
            i18n::t(l, "view.no_value")
        } else {
            grid.text(field, key)
        }
    };
    let most = match chart.kind {
        ChartKind::Pie => SLICES_MAX,
        _ => MARKS_MAX,
    };
    let detail: Vec<&GroupRow> = groups.iter().filter(|g| !g.total).collect();
    let marks: Vec<Mark> = detail
        .iter()
        .take(most)
        .map(|group| {
            let key = group.keys.first().unwrap_or(&Value::Null);
            let (shown, size) = shown(grid, measure, &group_value(measure, group));
            Mark {
                label: label(by, key),
                shown,
                size,
            }
        })
        .collect();
    let total = groups
        .iter()
        .find(|g| g.total)
        .map(|g| shown(grid, measure, &group_value(measure, g)));
    let measure_title = measure_name(grid, measure);
    let mut title = format!("{measure_title} · {}", by.name);
    let mut more = detail.len() > most;
    let mut note = None;
    let (drawn, rows): (Markup, Rows) = match chart.kind {
        ChartKind::Bar | ChartKind::Line | ChartKind::Pie | ChartKind::Area | ChartKind::Funnel => {
            let drawn = match chart.kind {
                ChartKind::Line => line(&marks, &title, false),
                ChartKind::Area => line(&marks, &title, true),
                ChartKind::Pie => pie(&marks, &title),
                ChartKind::Funnel => funnel(&marks, &title),
                _ => bars(&marks, &title),
            };
            if chart.kind == ChartKind::Pie && marks.iter().any(|m| m.size < 0.0) {
                note = Some(i18n::t(l, "chart.pie_negative"));
            }
            let rows = marks
                .iter()
                .map(|m| vec![m.label.clone(), m.shown.clone()])
                .collect();
            (
                drawn,
                (
                    vec![by.name.clone(), measure_title.clone()],
                    rows,
                    total.as_ref().map(|t| t.0.clone()),
                ),
            )
        }
        ChartKind::Scatter => {
            let y_title = measure_name(grid, second);
            title = format!("{measure_title} × {y_title} · {}", by.name);
            // The second value of a group: after the first measure's, if there is one.
            let y_of = |group: &GroupRow| match second {
                None => Value::Number(group.count.to_string()),
                Some(_) => group
                    .aggregates
                    .get(usize::from(measure.is_some()))
                    .cloned()
                    .unwrap_or(Value::Null),
            };
            let points: Vec<Point> = detail
                .iter()
                .take(most)
                .map(|group| {
                    let key = group.keys.first().unwrap_or(&Value::Null);
                    let (x_shown, x) = shown(grid, measure, &group_value(measure, group));
                    let (y_shown, y) = shown(grid, second, &y_of(group));
                    Point {
                        label: label(by, key),
                        x_shown,
                        x,
                        y_shown,
                        y,
                    }
                })
                .collect();
            let rows = points
                .iter()
                .map(|p| vec![p.label.clone(), p.x_shown.clone(), p.y_shown.clone()])
                .collect();
            (
                scatter(&points, &title, &measure_title, &y_title),
                (
                    vec![by.name.clone(), measure_title.clone(), y_title],
                    rows,
                    None,
                ),
            )
        }
        ChartKind::Gauge => {
            title = measure_title.clone();
            let goal_text = chart.goal.clone().unwrap_or_default();
            let goal_shown = format::decimal(l, &goal_text);
            let goal: f64 = goal_text.parse().unwrap_or(0.0);
            let (shown, value) = total.clone().unwrap_or_default();
            if value > goal {
                note = Some(i18n::t(l, "chart.over_goal"));
            }
            more = false;
            (
                gauge(value, &shown, goal, &goal_shown, &title),
                (
                    vec![measure_title.clone(), i18n::t(l, "chart.goal_short")],
                    vec![vec![shown, goal_shown]],
                    None,
                ),
            )
        }
        ChartKind::Stacked | ChartKind::Heatmap => {
            let across = across.ok_or_else(not_found)?;
            let (cells, column_groups) = cells.as_ref().ok_or_else(not_found)?;
            title = format!("{measure_title} · {} × {}", by.name, across.name);
            let width = if chart.kind == ChartKind::Stacked {
                COLORS
            } else {
                HEAT_COLUMNS
            };
            let column_keys: Vec<&Value> = column_groups
                .iter()
                .filter(|g| !g.total)
                .map(|g| g.keys.first().unwrap_or(&Value::Null))
                .collect();
            more = more || column_keys.len() > width;
            let column_keys = &column_keys[..column_keys.len().min(width)];
            let rows: Vec<(String, Vec<(String, f64)>)> = detail
                .iter()
                .take(most)
                .map(|group| {
                    let key = group.keys.first().unwrap_or(&Value::Null);
                    let parts = column_keys
                        .iter()
                        .map(|column| {
                            cells
                                .iter()
                                .find(|c| {
                                    !c.total
                                        && c.keys.first() == Some(key)
                                        && c.keys.get(1) == Some(*column)
                                })
                                .map(|c| shown(grid, measure, &group_value(measure, c)))
                                .unwrap_or_default()
                        })
                        .collect();
                    (label(by, key), parts)
                })
                .collect();
            let split = Split {
                columns: column_keys.iter().map(|k| label(across, k)).collect(),
                rows,
            };
            let drawn = if chart.kind == ChartKind::Stacked {
                stacked(&split, &title)
            } else {
                heatmap(&split, &title)
            };
            let head = std::iter::once(by.name.clone())
                .chain(split.columns.iter().cloned())
                .collect();
            let rows = split
                .rows
                .iter()
                .map(|(label, parts)| {
                    std::iter::once(label.clone())
                        .chain(parts.iter().map(|p| p.0.clone()))
                        .collect()
                })
                .collect();
            (drawn, (head, rows, None))
        }
    };
    let (head, rows, total) = rows;
    let empty = rows.is_empty() || (chart.kind == ChartKind::Gauge && groups.is_empty());
    Ok(html! {
        div #nx-chart data-kind=(chart.kind.as_str()) {
            h2.nx-chart-title { (title) }
            @if more {
                p.nx-note { (i18n::t_with(l, "chart.more", &[("count", most.to_string())])) }
            }
            @if let Some(note) = &note {
                p.nx-note { (note) }
            }
            @if empty {
                p.nx-empty { (i18n::t(l, "view.no_records")) }
            } @else {
                figure.nx-chart-figure { (drawn) }
            }
            details.nx-chart-data {
                summary { (i18n::t(l, "chart.as_table")) }
                table.nx-pivot {
                    thead { tr { @for h in &head { th { (h) } } } }
                    tbody {
                        @for row in &rows {
                            tr {
                                @for (at, cell) in row.iter().enumerate() {
                                    @if at == 0 { th scope="row" { (cell) } } @else { td.nx-num { (cell) } }
                                }
                            }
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
