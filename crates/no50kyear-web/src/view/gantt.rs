// SPDX-License-Identifier: MIT OR Apache-2.0

//! A view as a Gantt chart (plan 7.1): a row for every record, a bar from
//! its start to its end on a time line of days, weeks or months, the
//! arrows of its dependencies, rows in groups by a field, and today
//! marked. The time line is SVG drawn here; what it shows is read through
//! `Records::page` with the view's filter and the calendar's condition on
//! the days (`calendar::within`), so the rules of the table decide as
//! everywhere. Where it stands is in the address (`at`, `span`).
//!
//! Every change is one request that answers the chart as it is then: a
//! bar dragged by some days (`PATCH …/v/{view}/gantt/move`) moves start
//! and end through `Records::update` with the record's revision; its end
//! dragged (`…/gantt/end`) moves the end alone; a line drawn from one bar
//! to another (`…/gantt/link`) makes the second wait for the first, in
//! the dependency field — a link to one record through `update`, a list of
//! many to many through `set_linked`. The script (`assets/js/gantt.js`)
//! holds no data: it says which record moved by how many days.

use super::*;
use calendar::{day, last_day, shifted, within};
use chrono::{Datelike, Days, Months, NaiveDate, Utc};
use no50kyear_core::catalog::Gantt;
use no50kyear_core::format;

/// The most records a chart shows.
const ROWS_MAX: u32 = 300;
/// Height of a row and of each of the two bands of the head, in pixels.
const ROW: f64 = 30.0;
const BAND: f64 = 22.0;

#[derive(Clone, Copy, PartialEq)]
enum Zoom {
    Day,
    Week,
    Month,
}

impl Zoom {
    fn name(self, l: Locale) -> String {
        match self {
            Zoom::Day => i18n::t(l, "gantt.days"),
            Zoom::Week => i18n::t(l, "gantt.weeks"),
            Zoom::Month => i18n::t(l, "gantt.months"),
        }
    }

    fn word(self) -> Option<&'static str> {
        match self {
            Zoom::Day => Some("day"),
            Zoom::Week => None,
            Zoom::Month => Some("month"),
        }
    }
}

/// The days the chart shows and how wide a day is.
struct Period {
    zoom: Zoom,
    at: NaiveDate,
    first: NaiveDate,
    last: NaiveDate,
    /// Pixels of one day.
    px: f64,
}

fn monday(d: NaiveDate) -> NaiveDate {
    d - Days::new(u64::from(d.weekday().num_days_from_monday()))
}

impl Period {
    fn of(query: &ViewQuery, today: NaiveDate) -> Result<Period, Error> {
        let zoom = match query.span.as_deref() {
            None | Some("" | "week") => Zoom::Week,
            Some("day") => Zoom::Day,
            Some("month") => Zoom::Month,
            Some(_) => return Err(bad_request()),
        };
        let at = match query.at.as_deref().filter(|a| !a.is_empty()) {
            None => today,
            Some(text) => NaiveDate::parse_from_str(text, "%Y-%m-%d").map_err(|_| bad_request())?,
        };
        let back = |d: NaiveDate, days: u64| d.checked_sub_days(Days::new(days));
        let (first, last, px) = match zoom {
            // Six weeks from the week before.
            Zoom::Day => {
                let first = back(monday(at), 7).ok_or_else(bad_request)?;
                (first, first + Days::new(41), 28.0)
            }
            // Half a year of weeks from two weeks before.
            Zoom::Week => {
                let first = back(monday(at), 14).ok_or_else(bad_request)?;
                (first, first + Days::new(7 * 26 - 1), 6.0)
            }
            // A year of months from the month before.
            Zoom::Month => {
                let first = at
                    .with_day(1)
                    .and_then(|d| d.checked_sub_months(Months::new(1)))
                    .ok_or_else(bad_request)?;
                let last = first
                    .checked_add_months(Months::new(12))
                    .and_then(|d| back(d, 1))
                    .ok_or_else(bad_request)?;
                (first, last, 2.5)
            }
        };
        Ok(Period {
            zoom,
            at,
            first,
            last,
            px,
        })
    }

    fn step(&self, ahead: bool) -> Option<NaiveDate> {
        match (self.zoom, ahead) {
            (Zoom::Day, true) => self.at.checked_add_days(Days::new(28)),
            (Zoom::Day, false) => self.at.checked_sub_days(Days::new(28)),
            (Zoom::Week, true) => self.at.checked_add_days(Days::new(91)),
            (Zoom::Week, false) => self.at.checked_sub_days(Days::new(91)),
            (Zoom::Month, true) => self.at.checked_add_months(Months::new(6)),
            (Zoom::Month, false) => self.at.checked_sub_months(Months::new(6)),
        }
    }

    fn days(&self) -> i64 {
        (self.last - self.first).num_days() + 1
    }

    fn width(&self) -> f64 {
        self.days() as f64 * self.px
    }

    /// Where a day begins, from the left.
    fn x(&self, d: NaiveDate) -> f64 {
        (d - self.first).num_days() as f64 * self.px
    }
}

/// The fields of the chart as this visitor reads them.
struct Fields<'a> {
    start: &'a Field,
    end: Option<&'a Field>,
    progress: Option<&'a Field>,
    depends: Option<&'a Field>,
    group: Option<&'a Field>,
    color: Option<&'a Field>,
    milestone: Option<&'a Field>,
    baseline_start: Option<&'a Field>,
    baseline_end: Option<&'a Field>,
    critical: bool,
}

impl<'a> Fields<'a> {
    fn of(grid: &Grid<'a>, gantt: &Gantt) -> Result<Fields<'a>, Error> {
        let readable = grid.records.readable();
        let find = |name: &str| readable.iter().copied().find(|f| f.internal_name == name);
        // A field that is gone, or that this visitor may not read: no chart for them.
        let start =
            find(&gantt.start).ok_or_else(|| Error::new(ErrorKind::NotFound, "view.not_found"))?;
        let lists = grid.records.link_lists();
        let depends = gantt.depends.as_deref().and_then(|name| {
            find(name)
                .or_else(|| lists.iter().copied().find(|f| f.internal_name == name))
                .filter(|f| grid.records.links_to_itself(f))
        });
        Ok(Fields {
            start,
            end: gantt.end.as_deref().and_then(find),
            progress: gantt.progress.as_deref().and_then(find),
            depends,
            group: gantt.group.as_deref().and_then(find),
            color: gantt.color.as_deref().and_then(find),
            milestone: gantt.milestone.as_deref().and_then(find),
            baseline_start: gantt.baseline_start.as_deref().and_then(find),
            baseline_end: gantt.baseline_end.as_deref().and_then(find),
            critical: gantt.critical && depends.is_some(),
        })
    }

    fn calendar(&self) -> calendar::Fields<'a> {
        calendar::Fields {
            start: self.start,
            end: self.end,
            color: self.color,
        }
    }

    /// Who may draw a line from one bar to another.
    fn may_link(&self, grid: &Grid) -> bool {
        self.depends.is_some_and(|f| grid.may_edit(f))
    }
}

struct Read {
    records: Vec<Record>,
    more: bool,
    /// (record, the record it waits for), both among `records`.
    waits: Vec<(i64, i64)>,
}

async fn records(
    grid: &mut Grid<'_>,
    tx: &mut sqlx::PgConnection,
    query: &ViewQuery,
    fields: &Fields<'_>,
    period: &Period,
) -> Result<Read, Error> {
    let filter = query.request(&grid.def)?.filter;
    let request = PageRequest {
        sort: Some(fields.start.internal_name.clone()),
        filter: Some(within(
            &fields.calendar(),
            period.first,
            period.last,
            filter,
        )),
        limit: ROWS_MAX,
        ..PageRequest::default()
    };
    let page = grid.records.page(tx, &request).await?;
    let shown: Vec<&Record> = page.records.iter().collect();
    grid.name_links(tx, &shown).await?;
    let ids: Vec<i64> = page.records.iter().map(|r| r.id).collect();
    let mut waits = match fields.depends {
        Some(field) if field.physical_column.is_some() => page
            .records
            .iter()
            .filter_map(|r| match r.value(field.id) {
                Value::Link(on) => Some((r.id, *on)),
                _ => None,
            })
            .collect(),
        Some(field) => grid.records.joins(tx, field, &ids).await?,
        None => Vec::new(),
    };
    // Arrows only between records this visitor sees here.
    waits.retain(|(id, on)| id != on && ids.contains(id) && ids.contains(on));
    Ok(Read {
        more: page.next.is_some(),
        records: page.records,
        waits,
    })
}

/// The address of the chart at another day or zoom, with the rest of the
/// view's state.
fn at(grid: &Grid, query: &ViewQuery, day: NaiveDate, zoom: Zoom) -> String {
    let moved = ViewQuery {
        at: Some(day.format("%Y-%m-%d").to_string()),
        span: zoom.word().map(String::from),
        ..query.clone()
    };
    format!(
        "{}{}",
        grid.address(),
        moved.to(query.sort.as_deref(), query.filter.as_deref(), None)
    )
}

/// What a record is called: the first column of the view that is not one
/// of the chart's dates and has something to say.
fn title(grid: &Grid, fields: &Fields, record: &Record) -> String {
    grid.columns
        .iter()
        .filter(|f| f.id != fields.start.id && Some(f.id) != fields.end.map(|e| e.id))
        .map(|f| grid.text(f, record.value(f.id)))
        .find(|t| !t.is_empty())
        .unwrap_or_else(|| {
            i18n::t_with(grid.l(), "board.untitled", &[("id", record.id.to_string())])
        })
}

/// The first and the last day of a record.
fn days_of(
    fields: &Fields,
    record: &Record,
    zone: chrono_tz::Tz,
) -> Option<(NaiveDate, NaiveDate)> {
    let begins = day(record.value(fields.start.id), zone)?;
    let ends = fields
        .end
        .and_then(|end| day(record.value(end.id), zone))
        .or_else(|| last_day(record.value(fields.start.id), zone))
        .filter(|e| *e >= begins)
        .unwrap_or(begins);
    Some((begins, ends))
}

/// The planned first and last day of a record (release 1.2).
fn baseline_of(
    fields: &Fields,
    record: &Record,
    zone: chrono_tz::Tz,
) -> Option<(NaiveDate, NaiveDate)> {
    let start = fields.baseline_start?;
    let begins = day(record.value(start.id), zone)?;
    let ends = fields
        .baseline_end
        .and_then(|end| day(record.value(end.id), zone))
        .or_else(|| last_day(record.value(start.id), zone))
        .filter(|e| *e >= begins)
        .unwrap_or(begins);
    Some((begins, ends))
}

/// Whether a record is a milestone (release 1.2).
fn is_milestone(fields: &Fields, record: &Record) -> bool {
    fields
        .milestone
        .is_some_and(|f| matches!(record.value(f.id), Value::Bool(true)))
}

/// The critical path (release 1.2): the records, among those with a
/// dependency, that no day of slack separates from the last end of all.
/// A record's slack is the room before the latest start of what waits for
/// it (each start less its own slack), or before the last end if nothing
/// does. `waits` are (record, the record it waits for). A circle of
/// dependencies counts as nothing waiting.
pub(super) fn critical(
    days: &HashMap<i64, (NaiveDate, NaiveDate)>,
    waits: &[(i64, i64)],
) -> std::collections::HashSet<i64> {
    let Some(last) = days.values().map(|d| d.1).max() else {
        return Default::default();
    };
    let mut after: HashMap<i64, Vec<i64>> = HashMap::new();
    for (id, on) in waits {
        if days.contains_key(id) && days.contains_key(on) {
            after.entry(*on).or_default().push(*id);
        }
    }
    fn slack(
        id: i64,
        days: &HashMap<i64, (NaiveDate, NaiveDate)>,
        after: &HashMap<i64, Vec<i64>>,
        last: NaiveDate,
        known: &mut HashMap<i64, Option<i64>>,
    ) -> i64 {
        match known.get(&id) {
            Some(Some(s)) => return *s,
            // On the way: a circle.
            Some(None) => return (last - days[&id].1).num_days(),
            None => {}
        }
        known.insert(id, None);
        let end = days[&id].1;
        let s = match after.get(&id) {
            None => (last - end).num_days(),
            Some(next) => next
                .iter()
                .map(|n| (days[n].0 - end).num_days() - 1 + slack(*n, days, after, last, known))
                .min()
                .unwrap_or((last - end).num_days()),
        };
        known.insert(id, Some(s));
        s
    }
    let mut known = HashMap::new();
    let linked: std::collections::HashSet<i64> = waits
        .iter()
        .filter(|(id, on)| days.contains_key(id) && days.contains_key(on))
        .flat_map(|(id, on)| [*id, *on])
        .collect();
    linked
        .into_iter()
        .filter(|id| slack(*id, days, &after, last, &mut known) <= 0)
        .collect()
}

/// The share of a record that is done, 0 to 1.
fn done(fields: &Fields, record: &Record) -> Option<f64> {
    let field = fields.progress?;
    match record.value(field.id) {
        // Drawn only: the stored number stays a decimal.
        Value::Number(n) => n.parse::<f64>().ok().map(|p| (p / 100.0).clamp(0.0, 1.0)),
        _ => None,
    }
}

fn color(grid: &Grid, fields: &Fields, record: &Record) -> Option<String> {
    let field = fields.color?;
    match record.value(field.id) {
        Value::Choice(id) => grid
            .inside()
            .catalog
            .choice_options(field.id)
            .iter()
            .find(|o| o.id == *id)
            .and_then(|o| o.color.clone()),
        _ => None,
    }
}

/// A line of the chart: the head of a group, or a record.
enum Line<'r> {
    Group(String),
    Bar(&'r Record),
}

/// A group of rows: where it stands, its name, its records.
type Group<'r> = ((u8, usize, String), String, Vec<&'r Record>);

/// The records in their groups: by the options' order for a choice, by
/// name otherwise, those without a value last; within a group by start.
fn lines<'r>(grid: &Grid, fields: &Fields, records: &'r [Record]) -> Vec<Line<'r>> {
    let Some(field) = fields.group else {
        return records.iter().map(Line::Bar).collect();
    };
    let options = grid.inside().catalog.choice_options(field.id);
    let mut groups: Vec<Group<'r>> = Vec::new();
    for record in records {
        let value = record.value(field.id);
        let label = grid.text(field, value);
        let order = if value.is_null() {
            (1, 0, String::new())
        } else if let Value::Choice(id) = value {
            (
                0,
                options
                    .iter()
                    .position(|o| o.id == *id)
                    .unwrap_or(usize::MAX),
                String::new(),
            )
        } else {
            (0, 0, label.to_lowercase())
        };
        match groups.iter_mut().find(|(_, l, _)| *l == label) {
            Some((_, _, rows)) => rows.push(record),
            None => groups.push((order, label, vec![record])),
        }
    }
    groups.sort_by(|a, b| a.0.cmp(&b.0));
    let none = i18n::t(grid.l(), "gantt.no_group");
    let mut lines = Vec::new();
    for (_, label, rows) in groups {
        lines.push(Line::Group(if label.is_empty() {
            none.clone()
        } else {
            label
        }));
        lines.extend(rows.into_iter().map(Line::Bar));
    }
    lines
}

/// The two bands of the head: months (or years) above, days (or months)
/// below.
fn head(grid: &Grid, period: &Period) -> Markup {
    let l = grid.l();
    let mut upper: Vec<(f64, f64, String)> = Vec::new();
    let mut lower: Vec<(f64, f64, String)> = Vec::new();
    let end = period.last + Days::new(1);
    let mut month = period.first.with_day(1).unwrap_or(period.first);
    while month <= period.last {
        let next = month + Months::new(1);
        let from = period.x(month.max(period.first));
        let to = period.x(next.min(end));
        let name = calendar::month_name(l, month.month());
        match period.zoom {
            Zoom::Month => {
                let short: String = name.chars().take(3).collect();
                lower.push((from, to, short));
                if month.month() == 1 || month == period.first.with_day(1).unwrap_or(month) {
                    let year_end = NaiveDate::from_ymd_opt(month.year() + 1, 1, 1).unwrap_or(end);
                    upper.push((from, period.x(year_end.min(end)), month.year().to_string()));
                }
            }
            _ => upper.push((from, to, format!("{name} {}", month.year()))),
        }
        month = next;
    }
    match period.zoom {
        Zoom::Day => {
            for d in period.first.iter_days().take_while(|d| *d <= period.last) {
                lower.push((period.x(d), period.x(d) + period.px, d.day().to_string()));
            }
        }
        Zoom::Week => {
            for d in period
                .first
                .iter_days()
                .take_while(|d| *d <= period.last)
                .filter(|d| d.weekday() == chrono::Weekday::Mon)
            {
                lower.push((
                    period.x(d),
                    period.x(d) + 7.0 * period.px,
                    d.day().to_string(),
                ));
            }
        }
        Zoom::Month => {}
    }
    html! {
        g.nx-gantt-head {
            @for (from, to, text) in &upper {
                rect.nx-gantt-band x=(from) y="0" width=(to - from) height=(BAND) {}
                text x=(from + 4.0) y=(BAND - 7.0) { (text) }
            }
            @for (from, to, text) in &lower {
                rect.nx-gantt-band x=(from) y=(BAND) width=(to - from) height=(BAND) {}
                text x=(from + 3.0) y=(2.0 * BAND - 7.0) { (text) }
            }
        }
    }
}

fn render(grid: &Grid, query: &ViewQuery, fields: &Fields, period: &Period, read: &Read) -> Markup {
    let l = grid.l();
    let zone = zone(grid.inside());
    let today = Utc::now().with_timezone(&zone).date_naive();
    let state = query.to(query.sort.as_deref(), query.filter.as_deref(), None);
    let movable = grid.may_edit(fields.start) && fields.end.is_none_or(|end| grid.may_edit(end));
    let stretchable =
        movable && (fields.end.is_some() || fields.start.ty == FieldType::Appointment);
    let linkable = fields.may_link(grid);
    let lines = lines(grid, fields, &read.records);
    let top = 2.0 * BAND;
    let height = top + lines.len() as f64 * ROW;
    let width = period.width();
    // Where each record's bar is: (row's middle, left, right).
    let mut places: HashMap<i64, (f64, f64, f64)> = HashMap::new();
    for (at, line) in lines.iter().enumerate() {
        if let Line::Bar(record) = line
            && let Some((begins, ends)) = days_of(fields, record, zone)
        {
            let left = period.x(begins.max(period.first));
            let right = period.x(ends.min(period.last) + Days::new(1));
            places.insert(record.id, (top + at as f64 * ROW + ROW / 2.0, left, right));
        }
    }
    // Release 1.2: the critical path over the records shown.
    let on_path = if fields.critical {
        let days: HashMap<i64, (NaiveDate, NaiveDate)> = read
            .records
            .iter()
            .filter_map(|r| days_of(fields, r, zone).map(|d| (r.id, d)))
            .collect();
        critical(&days, &read.waits)
    } else {
        Default::default()
    };
    let arrow = |from: (f64, f64, f64), to: (f64, f64, f64)| -> String {
        let (y0, _, x0) = from;
        let (y1, x1, _) = to;
        if x1 - x0 >= 16.0 {
            format!("M{x0} {y0} H{} V{y1} H{x1}", x0 + 8.0)
        } else {
            let between = if y1 > y0 {
                y1 - ROW / 2.0
            } else {
                y1 + ROW / 2.0
            };
            format!("M{x0} {y0} h8 V{between} H{} V{y1} H{x1}", x1 - 8.0)
        }
    };
    let add =
        (grid.records.may(Action::Create) && grid.records.may_write(fields.start)).then(|| {
            format!(
                "{}/r/new{}{}{}=",
                grid.address(),
                state,
                if state.is_empty() { "?" } else { "&" },
                control(fields.start)
            )
        });
    let title_text = format!(
        "{} – {}",
        format::date(l, period.first),
        format::date(l, period.last)
    );
    html! {
        div #nx-gantt data-movable[movable] data-linkable[linkable] data-px=(period.px)
          data-move={ (grid.address()) "/gantt/move" (state) }
          data-end={ (grid.address()) "/gantt/end" (state) }
          data-link={ (grid.address()) "/gantt/link" (state) }
          data-gantt={ (grid.address()) "/gantt" (state) }
          data-live={ "/w/" (grid.inside().ws()) "/events?app=" (grid.place.app.internal_name) "&table=" (grid.place.table.internal_name) "&last=" (grid.inside().live_at) }
          data-msg-failed=(i18n::t(l, "view.save_failed"))
          data-msg-unlink=(i18n::t(l, "gantt.unlink")) {
            nav.nx-cal-nav {
                @if let Some(back) = period.step(false) {
                    a href=(at(grid, query, back, period.zoom)) aria-label=(i18n::t(l, "calendar.back")) { "‹" }
                }
                a href=(at(grid, query, today, period.zoom)) { (i18n::t(l, "calendar.today")) }
                @if let Some(ahead) = period.step(true) {
                    a href=(at(grid, query, ahead, period.zoom)) aria-label=(i18n::t(l, "calendar.ahead")) { "›" }
                }
                h2 { (title_text) }
                @for zoom in [Zoom::Day, Zoom::Week, Zoom::Month] {
                    a href=(at(grid, query, period.at, zoom)) aria-current=[(period.zoom == zoom).then_some("page")] { (zoom.name(l)) }
                }
                @if let Some(add) = &add {
                    @let value = if matches!(fields.start.ty, FieldType::Datetime | FieldType::Appointment) { format!("{}T00:00", today.format("%Y-%m-%d")) } else { today.format("%Y-%m-%d").to_string() };
                    @let new = format!("{add}{value}");
                    a.nx-button href=(new) hx-get=(new) hx-target="#nx-panel" hx-push-url="true" { (i18n::t(l, "gantt.add")) }
                }
            }
            @if read.more {
                p.nx-note.nx-cal-more { (i18n::t_with(l, "gantt.more", &[("count", ROWS_MAX.to_string())])) }
            }
            @if lines.is_empty() {
                p.nx-empty { (i18n::t(l, "gantt.empty")) }
            } @else {
                div.nx-gantt-body {
                    div.nx-gantt-labels style={ "padding-top:" (top) "px" } {
                        @for line in &lines {
                            @match line {
                                Line::Group(label) => {
                                    div.nx-gantt-group { (label) }
                                }
                                Line::Bar(record) => {
                                    @let open = format!("{}/r/{}", grid.address(), record.id);
                                    a.nx-gantt-label href=(open) hx-get=(open) hx-target="#nx-panel" hx-push-url="true"
                                      data-id=(record.id) { (title(grid, fields, record)) }
                                }
                            }
                        }
                    }
                    div.nx-gantt-scroll {
                        svg.nx-gantt-chart xmlns="http://www.w3.org/2000/svg" width=(width) height=(height)
                          viewBox={ "0 0 " (width) " " (height) } role="img"
                          aria-label=(i18n::t_with(l, "gantt.label", &[("view", grid.view.name.clone())])) {
                            defs {
                                marker #nx-gantt-arrow viewBox="0 0 8 8" refX="7" refY="4" markerWidth="7" markerHeight="7" orient="auto" {
                                    path d="M0 0 L8 4 L0 8 z" {}
                                }
                            }
                            (head(grid, period))
                            @if period.zoom == Zoom::Day {
                                @for d in period.first.iter_days().take_while(|d| *d <= period.last).filter(|d| d.weekday().number_from_monday() > 5) {
                                    rect.nx-gantt-weekend x=(period.x(d)) y=(top) width=(period.px) height=(height - top) {}
                                }
                            }
                            @for (at, line) in lines.iter().enumerate() {
                                @if let Line::Group(_) = line {
                                    rect.nx-gantt-grouprow x="0" y=(top + at as f64 * ROW) width=(width) height=(ROW) {}
                                }
                            }
                            @if today >= period.first && today <= period.last {
                                line.nx-gantt-today x1=(period.x(today)) y1="0" x2=(period.x(today)) y2=(height) {}
                            }
                            g.nx-gantt-links {
                                @for (id, on) in &read.waits {
                                    @if let (Some(from), Some(to)) = (places.get(on), places.get(id)) {
                                        @let d = arrow(*from, *to);
                                        path.nx-gantt-arrow.nx-gantt-critical[on_path.contains(id) && on_path.contains(on)] d=(d) marker-end="url(#nx-gantt-arrow)"
                                          data-record=(id) data-after=(on) {}
                                        // Wider than the line, to be hit by a click.
                                        @if linkable {
                                            path.nx-gantt-hit d=(d) data-record=(id) data-after=(on) {}
                                        }
                                    }
                                }
                            }
                            // The baselines, under the bars and not moved with them.
                            @if fields.baseline_start.is_some() {
                                g.nx-gantt-baselines {
                                    @for line in &lines {
                                        @if let Line::Bar(record) = line {
                                            @if let (Some((y, _, _)), Some((begins, ends))) = (places.get(&record.id), baseline_of(fields, record, zone)) {
                                                @if ends >= period.first && begins <= period.last {
                                                    @let left = period.x(begins.max(period.first));
                                                    @let right = period.x(ends.min(period.last) + Days::new(1));
                                                    rect.nx-gbar-baseline x=(left) y=(y + 10.0) width=((right - left).max(4.0)) height="4" rx="2" {
                                                        title { (format::date(l, begins)) " – " (format::date(l, ends)) }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            @for line in &lines {
                                @if let Line::Bar(record) = line {
                                    @if let Some((y, left, right)) = places.get(&record.id) && is_milestone(fields, record) {
                                        // A milestone: a diamond on its start, moved like a bar.
                                        g.nx-gbar.nx-gbar-milestone.nx-gantt-critical[on_path.contains(&record.id)] data-id=(record.id) data-rev=(record.rev)
                                          data-color=[color(grid, fields, record)] data-movable[movable] {
                                            title { (title(grid, fields, record)) }
                                            @let _ = right;
                                            polygon.nx-gbar-box points=(format!("{l0},{y} {left},{t} {r0},{y} {left},{b}", l0 = left - 9.0, r0 = left + 9.0, t = y - 9.0, b = y + 9.0)) {}
                                            @if linkable {
                                                circle.nx-gbar-link data-link-handle cx=(left + 16.0) cy=(y) r="4" {}
                                            }
                                        }
                                    } @else if let Some((y, left, right)) = places.get(&record.id) {
                                        @let w = (right - left).max(4.0);
                                        @let name = title(grid, fields, record);
                                        g.nx-gbar.nx-gantt-critical[on_path.contains(&record.id)] data-id=(record.id) data-rev=(record.rev)
                                          data-color=[color(grid, fields, record)] data-movable[movable] {
                                            title { (name) }
                                            rect.nx-gbar-box x=(left) y=(y - 9.0) width=(w) height="18" rx="4" {}
                                            @if let Some(share) = done(fields, record) {
                                                rect.nx-gbar-done x=(left) y=(y - 9.0) width=(w * share) height="18" rx="4" {}
                                            }
                                            @if stretchable {
                                                rect.nx-gbar-end data-stretch x=(left + w - 6.0) y=(y - 9.0) width="6" height="18" {}
                                            }
                                            @if linkable {
                                                circle.nx-gbar-link data-link-handle cx=(left + w + 7.0) cy=(y) r="4" {}
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The chart of a view that is one, for the page and for the fragment.
pub(super) async fn read(
    grid: &mut Grid<'_>,
    tx: &mut sqlx::PgConnection,
    query: &ViewQuery,
) -> Result<Markup, Error> {
    let gantt = grid.def.gantt.clone().unwrap_or_default();
    let fields = Fields::of(grid, &gantt)?;
    let today = Utc::now().with_timezone(&zone(grid.inside())).date_naive();
    let period = Period::of(query, today)?;
    let read = records(grid, tx, query, &fields, &period).await?;
    Ok(render(grid, query, &fields, &period, &read))
}

/// `GET …/v/{view}/gantt` — the chart alone, as it is now: after a change
/// that was refused, and when the page is told that records changed.
pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
    Query(query): Query<ViewQuery>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    grid.records.search(query.q.as_deref().unwrap_or(""));
    if grid.def.gantt.is_none() {
        return respond(
            &Error::new(ErrorKind::NotFound, "view.not_found"),
            &inside.visitor,
        );
    }
    match read(&mut grid, &mut tx, &query).await {
        Ok(body) => fragment(StatusCode::OK, body),
        Err(e) => respond(&e, &inside.visitor),
    }
}

#[derive(Deserialize)]
pub struct Shift {
    record: i64,
    rev: i64,
    /// By how many days, back if negative.
    days: i64,
}

/// The fields of the view's chart, or 404 for a view that is none.
fn chart_fields<'a>(grid: &Grid<'a>) -> Result<Fields<'a>, Error> {
    let gantt = grid
        .def
        .gantt
        .clone()
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "view.not_found"))?;
    Fields::of(grid, &gantt)
}

/// `PATCH …/v/{view}/gantt/move` — a bar moves by some days: its start and
/// its end, through `Records::update`. Answers the chart as it is then.
pub async fn move_bar(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
    Query(query): Query<ViewQuery>,
    axum::Form(sent): axum::Form<Shift>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    grid.records.search(query.q.as_deref().unwrap_or(""));
    let moved = async {
        let fields = chart_fields(&grid)?;
        if sent.days.abs() > 3660 {
            return Err(bad_request());
        }
        if sent.days != 0 {
            let zone = zone(grid.inside());
            let current = grid.records.get(&mut tx, sent.record).await?;
            let mut change = Vec::new();
            for field in std::iter::once(fields.start).chain(fields.end) {
                let value = current.value(field.id);
                if !value.is_null() {
                    change.push((
                        field.internal_name.clone(),
                        shifted(value, sent.days, zone)?,
                    ));
                }
            }
            grid.records
                .update(&mut tx, sent.record, sent.rev, &change)
                .await?;
        }
        let body = read(&mut grid, &mut tx, &query).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(body)
    }
    .await;
    match moved {
        Ok(body) => fragment(StatusCode::OK, body),
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// `PATCH …/v/{view}/gantt/end` — the end of a bar moves by some days, the
/// start stays; an end before the start is refused as in the form.
pub async fn move_end(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
    Query(query): Query<ViewQuery>,
    axum::Form(sent): axum::Form<Shift>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    grid.records.search(query.q.as_deref().unwrap_or(""));
    let moved = async {
        let fields = chart_fields(&grid)?;
        if sent.days.abs() > 3660 {
            return Err(bad_request());
        }
        let zone = zone(grid.inside());
        let current = grid.records.get(&mut tx, sent.record).await?;
        let (field, value) = match (fields.end, current.value(fields.start.id)) {
            (None, Value::Span(start, end)) => {
                let end = match shifted(&Value::Instant(*end), sent.days, zone)? {
                    Value::Instant(t) => t,
                    _ => *end,
                };
                let value = no50kyear_core::value::span(*start, end).map_err(|code| {
                    Error::not_valid(vec![no50kyear_core::FieldError::refused(
                        fields.start.internal_name.clone(),
                        code,
                    )])
                })?;
                (fields.start, value)
            }
            (Some(end), _) => {
                let now = current.value(end.id);
                let base = if now.is_null() {
                    current.value(fields.start.id)
                } else {
                    now
                };
                let value = shifted(base, sent.days, zone)?;
                if day(current.value(fields.start.id), zone)
                    .is_some_and(|b| Some(b) > day(&value, zone))
                {
                    return Err(Error::not_valid(vec![no50kyear_core::FieldError::new(
                        end.internal_name.clone(),
                        "field.ends_before_start",
                    )]));
                }
                (end, value)
            }
            _ => return Err(bad_request()),
        };
        grid.records
            .update(
                &mut tx,
                sent.record,
                sent.rev,
                &[(field.internal_name.clone(), value)],
            )
            .await?;
        let body = read(&mut grid, &mut tx, &query).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(body)
    }
    .await;
    match moved {
        Ok(body) => fragment(StatusCode::OK, body),
        Err(e) => respond(&e, &inside.visitor),
    }
}

#[derive(Deserialize)]
pub struct Wait {
    /// The record that is to wait …
    record: i64,
    rev: i64,
    /// … for this one.
    after: i64,
    /// Present: it waits no more.
    #[serde(default)]
    remove: Option<String>,
}

/// `PATCH …/v/{view}/gantt/link` — a record waits for another one, or no
/// more: the dependency field, through `Records::update` (a link to one
/// record, which replaces what it waited for) or `set_linked` (a list).
pub async fn link(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
    Query(query): Query<ViewQuery>,
    axum::Form(sent): axum::Form<Wait>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    grid.records.search(query.q.as_deref().unwrap_or(""));
    let linked = async {
        let fields = chart_fields(&grid)?;
        let field = fields
            .depends
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "view.not_found"))?;
        let remove = sent.remove.is_some();
        if sent.after == sent.record {
            return Err(Error::not_valid(vec![no50kyear_core::FieldError::new(
                field.internal_name.clone(),
                "gantt.waits_for_itself",
            )]));
        }
        if field.physical_column.is_some() {
            let current = grid.records.get(&mut tx, sent.record).await?;
            let value = match (remove, current.value(field.id)) {
                (false, _) => Value::Link(sent.after),
                (true, Value::Link(on)) if *on == sent.after => Value::Null,
                // Waits for another one: nothing to take away.
                (true, _) => current.value(field.id).clone(),
            };
            grid.records
                .update(
                    &mut tx,
                    sent.record,
                    sent.rev,
                    &[(field.internal_name.clone(), value)],
                )
                .await?;
        } else {
            let mut wanted: Vec<i64> = grid
                .records
                .joins(&mut tx, field, &[sent.record])
                .await?
                .into_iter()
                .map(|(_, on)| on)
                .collect();
            if remove {
                wanted.retain(|on| *on != sent.after);
            } else if !wanted.contains(&sent.after) {
                wanted.push(sent.after);
            }
            grid.records
                .set_linked(&mut tx, field, sent.record, &wanted)
                .await?;
        }
        let body = read(&mut grid, &mut tx, &query).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(body)
    }
    .await;
    match linked {
        Ok(body) => fragment(StatusCode::OK, body),
        Err(e) => respond(&e, &inside.visitor),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, day).unwrap()
    }

    #[test]
    fn the_critical_path_is_the_chain_without_slack() {
        // 1 → 2 → 4 back to back, 1 → 3 with room before 4's start; 5 alone.
        let days = HashMap::from([
            (1, (d(1), d(3))),
            (2, (d(4), d(8))),
            (3, (d(4), d(5))),
            (4, (d(9), d(10))),
            (5, (d(1), d(10))),
        ]);
        let waits = [(2, 1), (3, 1), (4, 2), (4, 3)];
        let mut path: Vec<i64> = critical(&days, &waits).into_iter().collect();
        path.sort_unstable();
        assert_eq!(path, [1, 2, 4]);
        // A gap of a day before 4: nothing is critical but 4.
        let days = HashMap::from([(1, (d(1), d(3))), (2, (d(5), d(10)))]);
        let path: Vec<i64> = critical(&days, &[(2, 1)]).into_iter().collect();
        assert_eq!(path, [2]);
        // A circle ends.
        let days = HashMap::from([(1, (d(1), d(3))), (2, (d(4), d(5)))]);
        assert!(!critical(&days, &[(2, 1), (1, 2)]).is_empty());
    }
}
