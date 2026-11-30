// SPDX-License-Identifier: MIT OR Apache-2.0

//! A view as a calendar (plan 3.3): the records on the days from their
//! start to their end, a month or a week at a time. Where the calendar
//! stands is in the address (`at`, `span`); what it shows is read through
//! `Records::page` with the view's filter and a condition on the days, so
//! the rules of the table decide as everywhere.
//!
//! An entry that is dragged to another day is one request (`PATCH
//! …/v/{view}/day`): the start — and the end with it — moves by as many
//! days, through `Records::update` with the record's revision. The answer
//! is the calendar as it is then. The handle at the end of an entry with an
//! end is dragged to the day it is to end on (`PATCH …/v/{view}/end`, plan
//! 5.2). An appointment field (plan 5.1) is start and end in one. The script (`assets/js/calendar.js`)
//! holds no data: it says which entry went from which day to which.

use super::*;
use chrono::{Datelike, Days, Months, NaiveDate, TimeZone, Utc};
use no50kyear_core::catalog::Calendar;
use no50kyear_core::format;

/// The most records a month or a week shows.
const ENTRIES_MAX: u32 = 500;

#[derive(Clone, Copy, PartialEq)]
enum Span {
    Month,
    Week,
}

/// What the calendar shows: the day it stands at, and the days of its grid
/// (whole weeks, Monday to Sunday).
struct Period {
    span: Span,
    at: NaiveDate,
    first: NaiveDate,
    last: NaiveDate,
}

impl Period {
    fn of(query: &ViewQuery, today: NaiveDate) -> Result<Period, Error> {
        let span = match query.span.as_deref() {
            None | Some("" | "month") => Span::Month,
            Some("week") => Span::Week,
            Some(_) => return Err(bad_request()),
        };
        let at = match query.at.as_deref().filter(|a| !a.is_empty()) {
            None => today,
            Some(text) => NaiveDate::parse_from_str(text, "%Y-%m-%d").map_err(|_| bad_request())?,
        };
        let monday = |d: NaiveDate| d - Days::new(u64::from(d.weekday().num_days_from_monday()));
        let (first, last) = match span {
            Span::Week => (monday(at), monday(at) + Days::new(6)),
            Span::Month => {
                let one = at.with_day(1).ok_or_else(bad_request)?;
                let end = one + Months::new(1) - Days::new(1);
                (monday(one), monday(end) + Days::new(6))
            }
        };
        Ok(Period {
            span,
            at,
            first,
            last,
        })
    }

    /// The same span one step back or ahead.
    fn step(&self, ahead: bool) -> Option<NaiveDate> {
        match (self.span, ahead) {
            (Span::Week, true) => self.at.checked_add_days(Days::new(7)),
            (Span::Week, false) => self.at.checked_sub_days(Days::new(7)),
            (Span::Month, true) => self.at.with_day(1)?.checked_add_months(Months::new(1)),
            (Span::Month, false) => self.at.with_day(1)?.checked_sub_months(Months::new(1)),
        }
    }

    fn days(&self) -> impl Iterator<Item = NaiveDate> + '_ {
        self.first.iter_days().take_while(|d| *d <= self.last)
    }
}

pub(super) fn month_name(l: Locale, month: u32) -> String {
    match month {
        1 => i18n::t(l, "calendar.january"),
        2 => i18n::t(l, "calendar.february"),
        3 => i18n::t(l, "calendar.march"),
        4 => i18n::t(l, "calendar.april"),
        5 => i18n::t(l, "calendar.may"),
        6 => i18n::t(l, "calendar.june"),
        7 => i18n::t(l, "calendar.july"),
        8 => i18n::t(l, "calendar.august"),
        9 => i18n::t(l, "calendar.september"),
        10 => i18n::t(l, "calendar.october"),
        11 => i18n::t(l, "calendar.november"),
        _ => i18n::t(l, "calendar.december"),
    }
}

/// Short names of the days of the week, Monday first.
fn weekdays(l: Locale) -> [String; 7] {
    [
        i18n::t(l, "calendar.mon"),
        i18n::t(l, "calendar.tue"),
        i18n::t(l, "calendar.wed"),
        i18n::t(l, "calendar.thu"),
        i18n::t(l, "calendar.fri"),
        i18n::t(l, "calendar.sat"),
        i18n::t(l, "calendar.sun"),
    ]
}

/// The fields of the calendar as this visitor reads them.
pub(super) struct Fields<'a> {
    pub(super) start: &'a Field,
    pub(super) end: Option<&'a Field>,
    pub(super) color: Option<&'a Field>,
}

fn fields<'a>(grid: &Grid<'a>, calendar: &Calendar) -> Result<Fields<'a>, Error> {
    let readable = grid.records.readable();
    let find = |name: &str| readable.iter().copied().find(|f| f.internal_name == name);
    // A field that is gone, or that this visitor may not read: no calendar for them.
    let start =
        find(&calendar.start).ok_or_else(|| Error::new(ErrorKind::NotFound, "view.not_found"))?;
    Ok(Fields {
        start,
        end: calendar.end.as_deref().and_then(find),
        color: calendar.color.as_deref().and_then(find),
    })
}

/// The day of a value of the start or end field, in the visitor's time
/// zone; of an appointment, the day it starts on.
pub(super) fn day(value: &Value, zone: chrono_tz::Tz) -> Option<NaiveDate> {
    match value {
        Value::Date(d) => Some(*d),
        Value::Instant(t) | Value::Span(t, _) => Some(t.with_timezone(&zone).date_naive()),
        _ => None,
    }
}

/// The last day an appointment is on: its end is not part of it, so one
/// that ends at midnight ends the day before.
pub(super) fn last_day(value: &Value, zone: chrono_tz::Tz) -> Option<NaiveDate> {
    match value {
        Value::Span(_, end) => Some(
            (*end - chrono::Duration::microseconds(1))
                .with_timezone(&zone)
                .date_naive(),
        ),
        _ => None,
    }
}

/// A field as a date in an expression: a date-time is the day it is on
/// where the visitor is.
fn as_date(field: &Field) -> serde_json::Value {
    let value = serde_json::json!({ "op": "field", "name": field.internal_name });
    match field.ty {
        FieldType::Datetime => serde_json::json!({ "op": "date_of", "arg": value }),
        FieldType::Appointment => {
            serde_json::json!({ "op": "date_of", "arg": { "op": "start_of", "arg": value } })
        }
        _ => value,
    }
}

/// The records that are on one of the days from `first` to `last`, and
/// what the view's filter asks.
pub(super) fn within(
    fields: &Fields,
    first: NaiveDate,
    last: NaiveDate,
    filter: Option<serde_json::Value>,
) -> serde_json::Value {
    let date = |d: NaiveDate| serde_json::json!({ "op": "lit", "type": "date", "value": d.format("%Y-%m-%d").to_string() });
    let start = as_date(fields.start);
    let begins_before_the_end =
        serde_json::json!({ "op": "le", "left": start, "right": date(last) });
    let begins_in = serde_json::json!({ "op": "ge", "left": start, "right": date(first) });
    let lasts_into = match fields.end {
        // Its own end: on or after the first day (one that ends at its
        // midnight is fetched and not shown there).
        None if fields.start.ty == FieldType::Appointment => serde_json::json!({
            "op": "ge",
            "left": { "op": "date_of", "arg": { "op": "end_of", "arg": { "op": "field", "name": fields.start.internal_name } } },
            "right": date(first),
        }),
        None => begins_in,
        // Without an end it is a record of one day.
        Some(end) => serde_json::json!({ "op": "or", "args": [
            { "op": "ge", "left": as_date(end), "right": date(first) },
            { "op": "and", "args": [{ "op": "is_empty", "arg": { "op": "field", "name": end.internal_name } }, begins_in] },
        ]}),
    };
    let mut args = vec![begins_before_the_end, lasts_into];
    args.extend(filter);
    serde_json::json!({ "op": "and", "args": args })
}

struct Read {
    records: Vec<Record>,
    /// More records are in the period than are shown.
    more: bool,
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
        filter: Some(within(fields, period.first, period.last, filter)),
        limit: ENTRIES_MAX,
        ..PageRequest::default()
    };
    let page = grid.records.page(tx, &request).await?;
    let shown: Vec<&Record> = page.records.iter().collect();
    grid.name_links(tx, &shown).await?;
    Ok(Read {
        more: page.next.is_some(),
        records: page.records,
    })
}

/// The address of the calendar at another day or span, with the rest of
/// the view's state.
fn at(grid: &Grid, query: &ViewQuery, day: NaiveDate, span: Span) -> String {
    let moved = ViewQuery {
        at: Some(day.format("%Y-%m-%d").to_string()),
        span: (span == Span::Week).then(|| "week".to_string()),
        ..query.clone()
    };
    format!(
        "{}{}",
        grid.address(),
        moved.to(query.sort.as_deref(), query.filter.as_deref(), None)
    )
}

fn entry(
    grid: &Grid,
    fields: &Fields,
    record: &Record,
    on: NaiveDate,
    movable: bool,
    last: bool,
) -> Markup {
    let l = grid.l();
    let zone = zone(grid.inside());
    let open = format!("{}/r/{}", grid.address(), record.id);
    let title = grid
        .columns
        .iter()
        .filter(|f| f.id != fields.start.id && Some(f.id) != fields.end.map(|e| e.id))
        .map(|f| grid.text(f, record.value(f.id)))
        .find(|t| !t.is_empty())
        .unwrap_or_else(|| i18n::t_with(l, "board.untitled", &[("id", record.id.to_string())]));
    // The time of a date-time, on the day it begins.
    let time = match record.value(fields.start.id) {
        Value::Instant(t) | Value::Span(t, _) if t.with_timezone(&zone).date_naive() == on => {
            Some(format::time(t.with_timezone(&zone).time()))
        }
        _ => None,
    };
    let color = fields.color.and_then(|field| match record.value(field.id) {
        Value::Choice(id) => grid
            .inside()
            .catalog
            .choice_options(field.id)
            .iter()
            .find(|o| o.id == *id)
            .and_then(|o| o.color.clone()),
        _ => None,
    });
    html! {
        a.nx-centry href=(open) hx-get=(open) hx-target="#nx-panel" hx-push-url="true"
          draggable="false" data-id=(record.id) data-rev=(record.rev) data-color=[color]
          data-movable[movable] {
            @if let Some(time) = time { span.nx-centry-time { (time) } " " }
            (title)
            // On its last day, an entry with an end can be made longer or shorter.
            @if movable && last && (fields.end.is_some() || fields.start.ty == FieldType::Appointment) {
                span.nx-centry-end data-end-handle role="presentation" title=(i18n::t(l, "calendar.drag_end")) {}
            }
        }
    }
}

fn render(grid: &Grid, query: &ViewQuery, fields: &Fields, period: &Period, read: &Read) -> Markup {
    let l = grid.l();
    let zone = zone(grid.inside());
    let today = Utc::now().with_timezone(&zone).date_naive();
    let state = query.to(query.sort.as_deref(), query.filter.as_deref(), None);
    // Who may change the start (and the end) can drag an entry to another day.
    let movable = grid.may_edit(fields.start) && fields.end.is_none_or(|end| grid.may_edit(end));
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
    let title = match period.span {
        Span::Month => format!("{} {}", month_name(l, period.at.month()), period.at.year()),
        Span::Week => format!(
            "{} – {}",
            format::date(l, period.first),
            format::date(l, period.last)
        ),
    };
    // The last day of a record: of its end, or of its start.
    let ends_on = |record: &Record| -> NaiveDate {
        let begins = day(record.value(fields.start.id), zone).unwrap_or(NaiveDate::MIN);
        fields
            .end
            .and_then(|end| day(record.value(end.id), zone))
            .or_else(|| last_day(record.value(fields.start.id), zone))
            .filter(|e| *e >= begins)
            .unwrap_or(begins)
    };
    // Which days a record is on: from its start to its end, within the period.
    let on = |record: &Record, d: NaiveDate| -> bool {
        let Some(begins) = day(record.value(fields.start.id), zone) else {
            return false;
        };
        begins <= d && d <= ends_on(record)
    };
    let names = weekdays(l);
    html! {
        div #nx-calendar data-movable[movable]
          data-day={ (grid.address()) "/day" (state) }
          data-end={ (grid.address()) "/end" (state) }
          data-calendar={ (grid.address()) "/calendar" (state) }
          data-live={ "/w/" (grid.inside().ws()) "/events?app=" (grid.place.app.internal_name) "&table=" (grid.place.table.internal_name) "&last=" (grid.inside().live_at) }
          data-msg-failed=(i18n::t(l, "view.save_failed")) {
            nav.nx-cal-nav {
                @if let Some(back) = period.step(false) {
                    a href=(at(grid, query, back, period.span)) aria-label=(i18n::t(l, "calendar.back")) { "‹" }
                }
                a href=(at(grid, query, today, period.span)) { (i18n::t(l, "calendar.today")) }
                @if let Some(ahead) = period.step(true) {
                    a href=(at(grid, query, ahead, period.span)) aria-label=(i18n::t(l, "calendar.ahead")) { "›" }
                }
                h2 { (title) }
                a href=(at(grid, query, period.at, Span::Month)) aria-current=[(period.span == Span::Month).then_some("page")] { (i18n::t(l, "calendar.month")) }
                a href=(at(grid, query, period.at, Span::Week)) aria-current=[(period.span == Span::Week).then_some("page")] { (i18n::t(l, "calendar.week")) }
            }
            @if read.more {
                p.nx-note.nx-cal-more { (i18n::t_with(l, "calendar.more", &[("count", ENTRIES_MAX.to_string())])) }
            }
            div.nx-cal-grid data-span=(if period.span == Span::Week { "week" } else { "month" }) {
                @for name in &names {
                    div.nx-cal-weekday { (name) }
                }
                @for d in period.days() {
                    @let key = d.format("%Y-%m-%d").to_string();
                    div.nx-cal-day data-day=(key)
                      data-outside[period.span == Span::Month && d.month() != period.at.month()]
                      data-today[d == today] {
                        div.nx-cal-head {
                            span.nx-cal-date { (d.day()) }
                            @if let Some(add) = &add {
                                @let value = if matches!(fields.start.ty, FieldType::Datetime | FieldType::Appointment) { format!("{key}T00:00") } else { key.clone() };
                                @let new = format!("{add}{value}");
                                a.nx-cal-add href=(new) hx-get=(new) hx-target="#nx-panel" hx-push-url="true"
                                  aria-label=(i18n::t_with(l, "calendar.add", &[("date", format::date(l, d))])) { "+" }
                            }
                        }
                        div.nx-cal-entries {
                            @for record in read.records.iter().filter(|r| on(r, d)) {
                                (entry(grid, fields, record, d, movable, ends_on(record) == d))
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The calendar of a view that is one, for the page and for the fragment.
pub(super) async fn read(
    grid: &mut Grid<'_>,
    tx: &mut sqlx::PgConnection,
    query: &ViewQuery,
) -> Result<Markup, Error> {
    let calendar = grid.def.calendar.clone().unwrap_or_default();
    let fields = fields(grid, &calendar)?;
    let today = Utc::now().with_timezone(&zone(grid.inside())).date_naive();
    let period = Period::of(query, today)?;
    let read = records(grid, tx, query, &fields, &period).await?;
    Ok(render(grid, query, &fields, &period, &read))
}

/// `GET …/v/{view}/calendar` — the calendar alone, as it is now: after a
/// move that was refused, and when the page is told that records changed.
pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
    Query(query): Query<ViewQuery>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    grid.records.search(query.q.as_deref().unwrap_or(""));
    if grid.def.calendar.is_none() {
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
    /// The day the entry was dragged from (`YYYY-MM-DD`): for a record of
    /// several days, which of them.
    from: String,
    /// The day it was dropped on.
    to: String,
}

/// A value of the start or end field moved by a number of days; a
/// date-time keeps its time of day where the visitor is.
pub(super) fn shifted(value: &Value, days: i64, zone: chrono_tz::Tz) -> Result<Value, Error> {
    let by = chrono::Duration::days(days);
    Ok(match value {
        Value::Date(d) => Value::Date(d.checked_add_signed(by).ok_or_else(bad_request)?),
        Value::Instant(t) => {
            let local = t.with_timezone(&zone).naive_local() + by;
            // A time that the change of the clocks skips: an hour later.
            let at = zone
                .from_local_datetime(&local)
                .earliest()
                .or_else(|| {
                    zone.from_local_datetime(&(local + chrono::Duration::hours(1)))
                        .earliest()
                })
                .ok_or_else(bad_request)?;
            Value::Instant(at.with_timezone(&Utc))
        }
        Value::Span(start, end) => Value::Span(
            match shifted(&Value::Instant(*start), days, zone)? {
                Value::Instant(t) => t,
                _ => *start,
            },
            match shifted(&Value::Instant(*end), days, zone)? {
                Value::Instant(t) => t,
                _ => *end,
            },
        ),
        other => other.clone(),
    })
}

#[derive(Deserialize)]
pub struct NewEnd {
    record: i64,
    rev: i64,
    /// The day the entry is to end on (`YYYY-MM-DD`).
    to: String,
}

/// `PATCH …/v/{view}/end` — the end of an entry goes to another day, its
/// time of day kept; the start stays. An end before the start is refused
/// as it would be in the form. Answers the calendar as it is then.
pub async fn move_end(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
    Query(query): Query<ViewQuery>,
    axum::Form(sent): axum::Form<NewEnd>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    grid.records.search(query.q.as_deref().unwrap_or(""));
    let moved = async {
        let calendar = grid
            .def
            .calendar
            .clone()
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "view.not_found"))?;
        let fields = fields(&grid, &calendar)?;
        let to =
            NaiveDate::parse_from_str(sent.to.trim(), "%Y-%m-%d").map_err(|_| bad_request())?;
        let zone = zone(grid.inside());
        let current = grid.records.get(&mut tx, sent.record).await?;
        let (field, value) = match (fields.end, current.value(fields.start.id)) {
            // An appointment: from its last day to the new one.
            (None, Value::Span(start, end)) => {
                let last = last_day(&Value::Span(*start, *end), zone).ok_or_else(bad_request)?;
                let days = (to - last).num_days();
                let end = match shifted(&Value::Instant(*end), days, zone)? {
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
                let from = day(now, zone)
                    .or_else(|| day(current.value(fields.start.id), zone))
                    .ok_or_else(bad_request)?;
                let base = if now.is_null() {
                    current.value(fields.start.id)
                } else {
                    now
                };
                let value = shifted(base, (to - from).num_days(), zone)?;
                let begins = day(current.value(fields.start.id), zone);
                if begins.is_some_and(|b| Some(b) > day(&value, zone)) {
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

/// `PATCH …/v/{view}/day` — an entry goes from one day to another: its
/// start and its end move by as many days. Answers the calendar as it is then.
pub async fn move_entry(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
    Query(query): Query<ViewQuery>,
    axum::Form(sent): axum::Form<Shift>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    grid.records.search(query.q.as_deref().unwrap_or(""));
    let moved = async {
        let calendar = grid
            .def
            .calendar
            .clone()
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "view.not_found"))?;
        let fields = fields(&grid, &calendar)?;
        let date = |text: &str| {
            NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d").map_err(|_| bad_request())
        };
        let days = (date(&sent.to)? - date(&sent.from)?).num_days();
        if days != 0 {
            let zone = zone(grid.inside());
            let current = grid.records.get(&mut tx, sent.record).await?;
            let mut change = Vec::new();
            for field in std::iter::once(fields.start).chain(fields.end) {
                let value = current.value(field.id);
                if !value.is_null() {
                    change.push((field.internal_name.clone(), shifted(value, days, zone)?));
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
