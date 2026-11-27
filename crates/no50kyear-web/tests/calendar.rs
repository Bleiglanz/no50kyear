// SPDX-License-Identifier: MIT OR Apache-2.0

//! A view as a calendar through the router, against PostgreSQL (plan 3.3):
//! records on the days from their start to their end, a month or a week,
//! an entry dragged to another day — as the visitor may.
//!
//! The workspace (id 4) is created through the pages by Olga. Alice is
//! editor, Bob viewer; Carol is no member.

mod common;

use axum::http::StatusCode;
use common::*;

const TABLE: &str = "/w/4/a/lab/t/events";
const CALENDAR: &str = "/w/4/a/lab/t/events/v/calendar";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Events").await;
    for field in [
        "name=Name&type=text",
        "name=Start&type=date",
        "name=End&type=date",
        "name=Kind&type=choice",
        "name=At&type=datetime",
    ] {
        let made = olga.post(site, &format!("{TABLE}/fields"), field).await;
        assert_eq!(
            made.status,
            StatusCode::NO_CONTENT,
            "{field}: {}",
            made.body
        );
    }
    let options = olga
        .patch(
            site,
            &format!("{TABLE}/fields/kind"),
            "name=Kind&internal_name=kind&type=choice&o.0.label=Meeting&o.0.color=red&o.1.label=Trip",
        )
        .await;
    assert_eq!(options.status, StatusCode::NO_CONTENT, "{}", options.body);
    no50kyear_ddl::followup::run_pending(&site.t.db, 4)
        .await
        .unwrap();
    site.t
        .owner_sql(
            "INSERT INTO meta.membership \
             SELECT 4, id, CASE email WHEN 'alice@example.org' THEN 'editor' ELSE 'viewer' END \
             FROM meta.usr WHERE email IN ('alice@example.org', 'bob@example.org')",
        )
        .await;
    for record in [
        "f.name=Plan&f.start=2026-11-03&f.kind=Meeting&f.at=2026-11-05T23:30",
        "f.name=Build&f.start=2026-11-10&f.end=2026-11-12&f.kind=Trip",
        "f.name=Ship&f.start=2026-12-01",
        "f.name=Old&f.start=2026-09-15",
    ] {
        let made = olga
            .post(
                site,
                &format!("{TABLE}/records?view=all"),
                &format!("_form=1&back=&{record}"),
            )
            .await;
        assert!(made.status.is_success(), "{record}: {}", made.body);
    }
    olga
}

/// The days that have entries, as `2026-11-03: Plan | 2026-11-10: Build | …`.
fn shape(body: &str) -> String {
    let mut days = Vec::new();
    for day in body.split("<div class=\"nx-cal-day\" data-day=\"").skip(1) {
        let date = &day[..day.find('"').unwrap()];
        let entries: Vec<String> = day
            .split("<a class=\"nx-centry\"")
            .skip(1)
            .map(|entry| {
                let text = &entry[entry.find('>').unwrap() + 1..];
                strip(&text[..text.find("</a>").unwrap()])
            })
            .collect();
        if !entries.is_empty() {
            days.push(format!("{date}: {}", entries.join(", ")));
        }
    }
    days.join(" | ")
}

fn strip(html: &str) -> String {
    let mut text = String::new();
    let mut inside = false;
    for c in html.chars() {
        match c {
            '<' => inside = true,
            '>' => inside = false,
            c if !inside => text.push(c),
            _ => {}
        }
    }
    text.trim().to_string()
}

#[tokio::test]
async fn a_view_is_a_calendar_whose_entries_are_moved_as_the_visitor_may() {
    let site = site().await;
    let mut olga = lab(&site).await;

    // A view becomes a calendar in its settings: by a date or date-time field only.
    let made = olga
        .post(&site, &format!("{TABLE}/views"), "from=all&name=Calendar")
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let settings =
        "name=Calendar&internal_name=calendar&rev=1&c.name.on=1&c.start.on=1&no_filter=1";
    for (wrong, says) in [
        ("calendar_start=name", "A calendar needs a date"),
        (
            "calendar_start=start&calendar_end=at",
            "The end of a calendar entry",
        ),
        (
            "calendar_start=start&calendar_color=name",
            "Colours come from",
        ),
        (
            "calendar_start=start&board_by=kind",
            "either a board or a calendar",
        ),
    ] {
        let refused = olga
            .put(&site, CALENDAR, &format!("{settings}&{wrong}"))
            .await;
        assert_eq!(
            refused.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{wrong}: {}",
            refused.body
        );
        assert!(refused.body.contains(says), "{wrong}: {}", refused.body);
    }
    let saved = olga
        .put(
            &site,
            CALENDAR,
            &format!("{settings}&calendar_start=start&calendar_end=end&calendar_color=kind"),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert_eq!(
        site.t
            .count(
                "SELECT count(*) FROM meta.view WHERE internal_name = 'calendar' AND kind = 'calendar'"
            )
            .await,
        1
    );

    // A month: whole weeks, Monday to Sunday — the first of December is in November's last.
    let month = format!("{CALENDAR}?at=2026-11-15");
    let mut alice = Browser::of(&site, "alice").await;
    let page = alice.get(&site, &month).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert_eq!(
        shape(&page.body),
        "2026-11-03: Plan | 2026-11-10: Build | 2026-11-11: Build | 2026-11-12: Build | 2026-12-01: Ship"
    );
    assert!(
        page.body.contains("<h2>November 2026</h2>"),
        "{}",
        page.body
    );
    assert!(page.body.contains("data-day=\"2026-10-26\""));
    assert!(page.body.contains("data-day=\"2026-12-06\""));
    assert!(!page.body.contains("data-day=\"2026-12-07\""));
    assert!(
        page.body.contains("<div id=\"nx-calendar\" data-movable"),
        "{}",
        page.body
    );
    // Coloured by the option, and a day offers a new record on it.
    assert!(page.body.contains("data-color=\"red\""), "{}", page.body);
    assert!(
        page.body
            .contains("/r/new?at=2026-11-15&amp;f.start=2026-11-20\""),
        "{}",
        page.body
    );
    assert!(page.body.contains("js/calendar."));
    // The address goes back and ahead by a month, and to the week.
    assert!(page.body.contains("?at=2026-10-01\""), "{}", page.body);
    assert!(page.body.contains("?at=2026-12-01\""), "{}", page.body);
    assert!(
        page.body.contains("?at=2026-11-15&amp;span=week\""),
        "{}",
        page.body
    );
    let week = alice
        .get(&site, &format!("{CALENDAR}?at=2026-11-11&span=week"))
        .await;
    assert_eq!(
        shape(&week.body),
        "2026-11-10: Build | 2026-11-11: Build | 2026-11-12: Build"
    );
    assert_eq!(
        alice
            .get(&site, &format!("{CALENDAR}?at=someday"))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );

    // Build, dragged from its second day to the 18th: three days later, all of it.
    let mut alice_htmx = alice.htmx(&site, None).await;
    let moved = alice_htmx
        .patch(
            &site,
            &format!("{CALENDAR}/day?at=2026-11-15"),
            "record=2&rev=1&from=2026-11-11&to=2026-11-18",
        )
        .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    assert_eq!(
        shape(&moved.body),
        "2026-11-03: Plan | 2026-11-17: Build | 2026-11-18: Build | 2026-11-19: Build | 2026-12-01: Ship"
    );
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM ws_4.history WHERE op = 'update' AND rec_id = 2")
            .await,
        1
    );
    assert_eq!(
        shape(
            &alice_htmx
                .get(&site, &format!("{CALENDAR}/calendar?at=2026-11-15"))
                .await
                .body
        ),
        shape(&moved.body)
    );
    // Changed elsewhere meanwhile: not moved.
    let stale = alice_htmx
        .patch(
            &site,
            &format!("{CALENDAR}/day"),
            "record=2&rev=1&from=2026-11-18&to=2026-11-20",
        )
        .await;
    assert_eq!(stale.status, StatusCode::CONFLICT, "{}", stale.body);

    // Bob only reads: he sees the calendar, cannot drag or add, and a move is refused.
    let mut bob = Browser::of(&site, "bob").await;
    let page = bob.get(&site, &month).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("<div id=\"nx-calendar\" data-day"),
        "{}",
        page.body
    );
    assert!(!page.body.contains("nx-cal-add"), "{}", page.body);
    let mut bob_htmx = bob.htmx(&site, None).await;
    let refused = bob_htmx
        .patch(
            &site,
            &format!("{CALENDAR}/day"),
            "record=3&rev=1&from=2026-12-01&to=2026-12-02",
        )
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    assert_eq!(
        shape(&bob.get(&site, &month).await.body),
        shape(&moved.body)
    );
    // Carol is no member.
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(
        carol.get(&site, CALENDAR).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        carol
            .get(&site, &format!("{CALENDAR}/calendar"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // The record's form opens over the calendar, and a grid view has no calendar.
    let form = alice
        .get(&site, &format!("{CALENDAR}/r/1?at=2026-11-15"))
        .await;
    assert!(form.body.contains("id=\"nx-calendar\"") && form.body.contains("id=\"nx-record\""));
    assert_eq!(
        alice
            .get(&site, &format!("{TABLE}/v/all/calendar"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // A calendar on a date-time: the day and time where the visitor is (Olga
    // typed 23:30 in UTC; Alice is an hour ahead, so it is the 6th for her —
    // in the condition of the statement as on the page), and a move keeps
    // the time of day.
    let saved = olga
        .put(
            &site,
            CALENDAR,
            &format!("{}&calendar_start=at", settings.replace("rev=1", "rev=2")),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let page = alice.get(&site, &month).await;
    assert_eq!(shape(&page.body), "2026-11-06: 00:30 Plan");
    assert!(
        page.body.contains("f.at=2026-11-20T00:00\""),
        "{}",
        page.body
    );
    let moved = alice_htmx
        .patch(
            &site,
            &format!("{CALENDAR}/day?at=2026-11-15"),
            "record=1&rev=1&from=2026-11-06&to=2026-11-07",
        )
        .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    assert_eq!(shape(&moved.body), "2026-11-07: 00:30 Plan");

    // Back to a grid: no start field.
    let saved = olga
        .put(&site, CALENDAR, &settings.replace("rev=1", "rev=3"))
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert!(
        alice
            .get(&site, CALENDAR)
            .await
            .body
            .contains("id=\"nx-grid\"")
    );
}

#[tokio::test]
async fn a_calendar_of_appointments_shows_them_on_their_days_moves_them_and_moves_their_end() {
    let site = site().await;
    let mut olga = lab(&site).await;
    olga.post(&site, "/w/4/a/lab/tables", "name=Bookings").await;
    for field in ["name=Name&type=text", "name=Slot&type=appointment"] {
        let made = olga
            .post(&site, "/w/4/a/lab/t/bookings/fields", field)
            .await;
        assert_eq!(
            made.status,
            StatusCode::NO_CONTENT,
            "{field}: {}",
            made.body
        );
    }
    // Times are UTC for these people.
    for record in [
        "f.name=Talk&f.slot=2026-11-03T09%3A00&f.slot.end=2026-11-03T10%3A00",
        "f.name=Trip&f.slot=2026-11-10T08%3A00&f.slot.end=2026-11-12T18%3A00",
        "f.name=Night&f.slot=2026-11-20T22%3A00&f.slot.end=2026-11-21T00%3A00",
    ] {
        let made = olga
            .post(
                &site,
                "/w/4/a/lab/t/bookings/records?view=all",
                &format!("_form=1&back=&{record}"),
            )
            .await;
        assert!(made.status.is_success(), "{record}: {}", made.body);
    }
    let view = "/w/4/a/lab/t/bookings/v/calendar";
    olga.post(
        &site,
        "/w/4/a/lab/t/bookings/views",
        "from=all&name=Calendar",
    )
    .await;
    // An appointment has its own end: no second field for it.
    let settings = "name=Calendar&internal_name=calendar&rev=1&c.name.on=1&no_filter=1";
    let refused = olga
        .put(
            &site,
            view,
            &format!("{settings}&calendar_start=slot&calendar_end=slot"),
        )
        .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );
    let saved = olga
        .put(&site, view, &format!("{settings}&calendar_start=slot"))
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);

    // On every day from start to end; one that ends at midnight not on the next day.
    let mut page = Browser::of(&site, "olga").await;
    let month = page.get(&site, &format!("{view}?at=2026-11-15")).await;
    assert_eq!(
        shape(&month.body),
        "2026-11-03: 09:00 Talk | 2026-11-10: 08:00 Trip | 2026-11-11: Trip | 2026-11-12: Trip | 2026-11-20: 22:00 Night",
        "{}",
        month.body
    );
    // The handle of the end is on the last day only.
    assert_eq!(
        month.body.matches("data-end-handle").count(),
        3,
        "{}",
        month.body
    );
    // A new one from a day starts on it.
    assert!(
        month.body.contains("f.slot=2026-11-20T00:00"),
        "{}",
        month.body
    );

    // Moved: both ends by the same days, times kept.
    let mut as_olga = page.htmx(&site, None).await;
    let moved = as_olga
        .patch(
            &site,
            &format!("{view}/day?at=2026-11-15"),
            "record=1&rev=1&from=2026-11-03&to=2026-11-05",
        )
        .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    assert!(
        shape(&moved.body).starts_with("2026-11-05: 09:00 Talk |"),
        "{}",
        moved.body
    );
    // Its end to two days later: the trip now lasts to the 14th, at the same hour.
    let longer = as_olga
        .patch(
            &site,
            &format!("{view}/end?at=2026-11-15"),
            "record=2&rev=1&to=2026-11-14",
        )
        .await;
    assert_eq!(longer.status, StatusCode::OK, "{}", longer.body);
    assert!(
        shape(&longer.body).contains("2026-11-13: Trip | 2026-11-14: Trip"),
        "{}",
        longer.body
    );
    let grid = page.get(&site, "/w/4/a/lab/t/bookings/v/all").await;
    assert!(
        grid.body.contains("2026-11-10 08:00 – 2026-11-14 18:00"),
        "{}",
        grid.body
    );
    // Before its start: refused, and nothing changed.
    let refused = as_olga
        .patch(
            &site,
            &format!("{view}/end?at=2026-11-15"),
            "record=2&rev=2&to=2026-11-01",
        )
        .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );
    // A reader drags nothing.
    let mut bob = Browser::of(&site, "bob").await;
    let theirs = bob.get(&site, &format!("{view}?at=2026-11-15")).await;
    assert!(!theirs.body.contains("data-end-handle"), "{}", theirs.body);
    let mut as_bob = bob.htmx(&site, None).await;
    let refused = as_bob
        .patch(
            &site,
            &format!("{view}/end?at=2026-11-15"),
            "record=2&rev=2&to=2026-11-20",
        )
        .await;
    assert!(refused.status.is_client_error(), "{}", refused.body);
}
