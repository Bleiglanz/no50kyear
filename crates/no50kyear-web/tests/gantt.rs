// SPDX-License-Identifier: MIT OR Apache-2.0

//! A view as a Gantt chart through the router, against PostgreSQL (plan
//! 7.1): its settings, the bars from start to end in groups, the arrows of
//! dependencies through a link of the table to itself (a list of many to
//! many, or a link to one record), a bar moved and its end moved, a
//! dependency drawn and taken away — as the visitor may.
//!
//! The workspace (id 4) is created through the pages by Olga. Alice is
//! editor, Bob viewer; Carol is no member.

mod common;

use axum::http::StatusCode;
use common::*;
use no50kyear_catalog::testing::scalar_text;

const TABLE: &str = "/w/4/a/lab/t/tasks";
const GANTT: &str = "/w/4/a/lab/t/tasks/v/gantt";
const SETTINGS: &str = "name=Gantt&internal_name=gantt&c.name.on=1&no_filter=1";

async fn lab(site: &Site) -> Browser {
    with_administrators(site).await;
    let mut olga = Browser::of(site, "olga").await;
    let mut olga = olga.htmx(site, None).await;
    olga.post(site, "/o/1/workspaces", "name=Lab&main_locale=en")
        .await;
    olga.post(site, "/w/4/apps", "name=Lab").await;
    olga.post(site, "/w/4/a/lab/tables", "name=Tasks").await;
    for field in [
        "name=Name&type=text",
        "name=Start&type=date",
        "name=End&type=date",
        "name=Done&type=number",
        "name=Team&type=choice",
        "name=At&type=datetime",
        "name=After&type=link_many&target=tasks&many_to_many=1&reverse_name=Before",
        "name=Prev&type=link_one&target=tasks&reverse_name=Next",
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
            &format!("{TABLE}/fields/team"),
            "name=Team&internal_name=team&type=choice&o.0.label=Alpha&o.0.color=red&o.1.label=Beta",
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
        "f.name=Plan&f.start=2026-11-02&f.end=2026-11-06&f.done=50&f.team=Alpha",
        "f.name=Build&f.start=2026-11-09&f.end=2026-11-20&f.team=Beta",
        "f.name=Ship&f.start=2026-11-23",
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
    let made = olga
        .post(site, &format!("{TABLE}/views"), "from=all&name=Gantt")
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    olga
}

/// Start and end of a task as stored.
async fn dates(site: &Site, name: &str) -> String {
    scalar_text(
        &site.t,
        &format!(
            "SELECT start::text || ' ' || coalesce(\"end\"::text, '-') FROM ws_4_v.tasks WHERE name = '{name}'"
        ),
    )
    .await
}

/// The arrows of a chart, as `waiting<-awaited` pairs of record ids.
fn arrows(body: &str) -> Vec<String> {
    body.split("class=\"nx-gantt-arrow\"")
        .skip(1)
        .map(|arrow| {
            let attr = |name: &str| {
                let from = arrow.find(&format!("{name}=\"")).unwrap() + name.len() + 2;
                arrow[from..from + arrow[from..].find('"').unwrap()].to_string()
            };
            format!("{}<-{}", attr("data-record"), attr("data-after"))
        })
        .collect()
}

/// The rows of the chart's labels: group heads in brackets.
fn rows(body: &str) -> String {
    let labels = &body[body.find("nx-gantt-labels").unwrap()..];
    let labels = &labels[..labels.find("nx-gantt-scroll").unwrap()];
    let mut out = Vec::new();
    for part in labels.split("<div class=\"nx-gantt-group\">").skip(1) {
        out.push(format!("[{}]", &part[..part.find('<').unwrap()]));
        for label in part.split("class=\"nx-gantt-label\"").skip(1) {
            let text = &label[label.find('>').unwrap() + 1..];
            out.push(text[..text.find('<').unwrap()].to_string());
        }
    }
    out.join(" ")
}

#[tokio::test]
async fn a_view_is_a_gantt_chart_whose_bars_and_dependencies_change_as_the_visitor_may() {
    let site = site().await;
    let mut olga = lab(&site).await;

    // Its settings take only fields that fit.
    for (wrong, says) in [
        ("gantt_start=name", "A Gantt chart begins with a date"),
        ("gantt_start=start&gantt_end=at", "The end is another field"),
        (
            "gantt_start=start&gantt_progress=name",
            "Progress comes from a number",
        ),
        (
            "gantt_start=start&gantt_depends=name",
            "Dependencies come from a link",
        ),
        ("gantt_start=start&gantt_group=start", "Rows are grouped by"),
        ("gantt_start=start&gantt_color=name", "Colours come from"),
        (
            "gantt_start=start&calendar_start=start",
            "a Gantt chart or a map",
        ),
    ] {
        let refused = olga
            .put(&site, GANTT, &format!("{SETTINGS}&rev=1&{wrong}"))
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
            GANTT,
            &format!(
                "{SETTINGS}&rev=1&gantt_start=start&gantt_end=end&gantt_progress=done\
                 &gantt_depends=after&gantt_group=team&gantt_color=team"
            ),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert_eq!(
        site.t
            .count(
                "SELECT count(*) FROM meta.view WHERE internal_name = 'gantt' AND kind = 'gantt'"
            )
            .await,
        1
    );

    // Six weeks of days from the week before: rows in the options' order,
    // those without a team last; colour and progress on the bars.
    let days = format!("{GANTT}?at=2026-11-10&span=day");
    let mut alice = Browser::of(&site, "alice").await;
    let page = alice.get(&site, &days).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert_eq!(rows(&page.body), "[Alpha] Plan [Beta] Build [(none)] Ship");
    assert!(
        page.body
            .contains("<div id=\"nx-gantt\" data-movable data-linkable data-px=\"28\""),
        "{}",
        page.body
    );
    assert!(page.body.contains("data-color=\"red\""), "{}", page.body);
    assert!(
        page.body.contains("class=\"nx-gbar-done\""),
        "{}",
        page.body
    );
    assert!(page.body.contains("js/gantt."));
    // Plan's bar: the first of its five days is the 2nd, a week and a day
    // after the first day shown (Monday the 2nd's week before: the 2nd is
    // day 7); 28 pixels a day.
    assert!(
        page.body.contains("class=\"nx-gbar-box\" x=\"196\" y=\""),
        "{}",
        page.body
    );
    assert!(page.body.contains("width=\"140\""), "{}", page.body);
    // Back and ahead by four weeks; the other zoom levels.
    assert!(
        page.body.contains("?at=2026-10-13&amp;span=day\""),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("?at=2026-12-08&amp;span=day\""),
        "{}",
        page.body
    );
    assert!(page.body.contains("?at=2026-11-10\""), "{}", page.body);
    assert!(
        page.body.contains("?at=2026-11-10&amp;span=month\""),
        "{}",
        page.body
    );
    for zoom in ["", "&span=month", "&span=week"] {
        let other = alice
            .get(&site, &format!("{GANTT}?at=2026-11-10{zoom}"))
            .await;
        assert_eq!(other.status, StatusCode::OK, "{zoom}");
        assert_eq!(rows(&other.body), "[Alpha] Plan [Beta] Build [(none)] Ship");
    }
    assert_eq!(
        alice.get(&site, &format!("{GANTT}?span=year")).await.status,
        StatusCode::BAD_REQUEST
    );

    // Build moved by two days: start and end, one change with its revision.
    let mut alice_htmx = alice.htmx(&site, None).await;
    let moved = alice_htmx
        .patch(
            &site,
            &format!("{GANTT}/gantt/move?at=2026-11-10&span=day"),
            "record=2&rev=1&days=2",
        )
        .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    assert!(
        moved.body.starts_with("<div id=\"nx-gantt\""),
        "{}",
        moved.body
    );
    assert_eq!(dates(&site, "Build").await, "2026-11-11 2026-11-22");
    let stale = alice_htmx
        .patch(
            &site,
            &format!("{GANTT}/gantt/move"),
            "record=2&rev=1&days=1",
        )
        .await;
    assert_eq!(stale.status, StatusCode::CONFLICT, "{}", stale.body);

    // Plan's end: a day later; not before its start.
    let longer = alice_htmx
        .patch(
            &site,
            &format!("{GANTT}/gantt/end"),
            "record=1&rev=1&days=1",
        )
        .await;
    assert_eq!(longer.status, StatusCode::OK, "{}", longer.body);
    assert_eq!(dates(&site, "Plan").await, "2026-11-02 2026-11-07");
    let refused = alice_htmx
        .patch(
            &site,
            &format!("{GANTT}/gantt/end"),
            "record=1&rev=2&days=-10",
        )
        .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );
    // Ship has no end: its end becomes one, after its start.
    let ship = alice_htmx
        .patch(
            &site,
            &format!("{GANTT}/gantt/end"),
            "record=3&rev=1&days=2",
        )
        .await;
    assert_eq!(ship.status, StatusCode::OK, "{}", ship.body);
    assert_eq!(dates(&site, "Ship").await, "2026-11-23 2026-11-25");

    // Build waits for Plan, Ship for Build: two arrows. Not for itself.
    for (record, after) in [(2, 1), (3, 2)] {
        let linked = alice_htmx
            .patch(
                &site,
                &format!("{GANTT}/gantt/link?at=2026-11-10&span=day"),
                &format!("record={record}&rev=0&after={after}"),
            )
            .await;
        assert_eq!(linked.status, StatusCode::OK, "{}", linked.body);
    }
    let page = alice.get(&site, &days).await;
    assert_eq!(arrows(&page.body), ["2<-1", "3<-2"]);
    let itself = alice_htmx
        .patch(
            &site,
            &format!("{GANTT}/gantt/link"),
            "record=2&rev=0&after=2",
        )
        .await;
    assert_eq!(
        itself.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        itself.body
    );
    assert!(
        itself.body.contains("cannot wait for itself"),
        "{}",
        itself.body
    );
    // Taken away again.
    let unlinked = alice_htmx
        .patch(
            &site,
            &format!("{GANTT}/gantt/link?at=2026-11-10&span=day"),
            "record=3&rev=0&after=2&remove=1",
        )
        .await;
    assert_eq!(unlinked.status, StatusCode::OK, "{}", unlinked.body);
    assert_eq!(arrows(&unlinked.body), ["2<-1"]);

    // Bob only reads: the chart and its arrows, nothing to drag or draw,
    // and every change refused.
    let mut bob = Browser::of(&site, "bob").await;
    let page = bob.get(&site, &days).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("<div id=\"nx-gantt\" data-px"),
        "{}",
        page.body
    );
    assert!(!page.body.contains("data-link-handle"), "{}", page.body);
    assert_eq!(arrows(&page.body), ["2<-1"]);
    let mut bob_htmx = bob.htmx(&site, None).await;
    for (path, body) in [
        ("move", "record=3&rev=2&days=1"),
        ("end", "record=3&rev=2&days=1"),
        ("link", "record=3&rev=2&after=1"),
    ] {
        let refused = bob_htmx
            .patch(&site, &format!("{GANTT}/gantt/{path}"), body)
            .await;
        assert_eq!(
            refused.status,
            StatusCode::FORBIDDEN,
            "{path}: {}",
            refused.body
        );
    }
    // Carol is no member.
    let mut carol = Browser::of(&site, "carol").await;
    for path in [GANTT.to_string(), format!("{GANTT}/gantt")] {
        assert_eq!(carol.get(&site, &path).await.status, StatusCode::NOT_FOUND);
    }
    // A grid view has no chart.
    assert_eq!(
        alice
            .get(&site, &format!("{TABLE}/v/all/gantt"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // On a page, as the view's component: the same chart.
    let made = olga.post(&site, "/w/4/a/lab/pages", "name=Plan").await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let canvas = olga
        .post(&site, "/w/4/a/lab/pages/plan/components", "kind=view")
        .await;
    assert_eq!(canvas.status, StatusCode::OK, "{}", canvas.body);
    let component = site
        .t
        .count("SELECT max(id) FROM meta.component WHERE kind = 'view'")
        .await;
    let saved = olga
        .put(
            &site,
            &format!("/w/4/a/lab/pages/plan/c/{component}"),
            "rev=1&width=12&source=tasks/gantt&rows=10",
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let shown = alice
        .get(&site, &format!("/w/4/a/lab/pages/plan/c/{component}"))
        .await;
    assert_eq!(shown.status, StatusCode::OK, "{}", shown.body);
    // Around today, whatever day that is.
    assert!(
        shown.body.contains("<div id=\"nx-gantt\""),
        "{}",
        shown.body
    );

    // Dependencies through a link to one record: drawing replaces what it
    // waited for.
    let saved = olga
        .put(
            &site,
            GANTT,
            &format!("{SETTINGS}&rev=2&gantt_start=start&gantt_end=end&gantt_depends=prev"),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    for after in [1, 2] {
        let rev = scalar_text(
            &site.t,
            "SELECT rev::text FROM ws_4_v.tasks WHERE name = 'Ship'",
        )
        .await;
        let linked = alice_htmx
            .patch(
                &site,
                &format!("{GANTT}/gantt/link?at=2026-11-10&span=day"),
                &format!("record=3&rev={rev}&after={after}"),
            )
            .await;
        assert_eq!(linked.status, StatusCode::OK, "{}", linked.body);
        assert_eq!(arrows(&linked.body), [format!("3<-{after}")]);
    }
}

/// A Gantt chart on a page of the app is the view component with the
/// saved view as its source: the fragment is the chart, read as the member
/// (parity audit of 8.8, PROGRESS Q162 d).
#[tokio::test]
async fn a_gantt_chart_is_shown_on_a_page_through_the_view_component() {
    let site = site().await;
    let mut olga = lab(&site).await;
    let saved = olga
        .put(
            &site,
            GANTT,
            &format!("{SETTINGS}&rev=1&gantt_start=start&gantt_end=end&gantt_depends=after"),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let page = "/w/4/a/lab/pages/plan";
    let made = olga.post(&site, "/w/4/a/lab/pages", "name=Plan").await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let canvas = olga
        .post(&site, &format!("{page}/components"), "kind=view")
        .await;
    assert_eq!(canvas.status, StatusCode::OK, "{}", canvas.body);
    let id = site
        .t
        .count("SELECT max(id) FROM meta.component WHERE kind = 'view'")
        .await;
    let set = olga
        .put(
            &site,
            &format!("{page}/c/{id}"),
            "rev=1&width=12&source=tasks/gantt&rows=10",
        )
        .await;
    assert_eq!(set.status, StatusCode::NO_CONTENT, "{}", set.body);
    let mut alice = Browser::of(&site, "alice").await;
    let shown = alice
        .get(&site, &format!("{page}/c/{id}?at=2026-11-10&span=day"))
        .await;
    assert_eq!(shown.status, StatusCode::OK, "{}", shown.body);
    assert!(shown.body.contains("id=\"nx-gantt\""), "{}", shown.body);
    assert!(shown.body.contains("Build"), "{}", shown.body);
}

/// Release 1.2 (PROGRESS Q166 (12)): milestones as diamonds, the planned
/// dates as a thin bar under the bar, and the chain of dependencies that
/// has no day of slack marked as the critical path.
#[tokio::test]
async fn a_gantt_chart_shows_milestones_baselines_and_the_critical_path() {
    let site = site().await;
    let mut olga = lab(&site).await;
    for field in ["name=Milestone&type=bool", "name=Planned&type=date"] {
        let made = olga.post(&site, &format!("{TABLE}/fields"), field).await;
        assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    }
    let made = olga
        .post(
            &site,
            &format!("{TABLE}/records?view=all"),
            "_form=1&back=&f.name=Launch&f.start=2026-11-24&f.milestone=1&f.planned=2026-11-20",
        )
        .await;
    assert!(made.status.is_success(), "{}", made.body);

    // What does not fit is refused.
    for (wrong, says) in [
        (
            "gantt_milestone=name",
            "Milestones come from a yes / no field",
        ),
        (
            "gantt_baseline_end=planned",
            "a planned end needs a planned start",
        ),
        ("gantt_baseline_start=at", "fields of the start's type"),
        ("gantt_critical=1", "needs the field of dependencies"),
    ] {
        let refused = olga
            .put(
                &site,
                GANTT,
                &format!("{SETTINGS}&rev=1&gantt_start=start&{wrong}"),
            )
            .await;
        assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY, "{wrong}");
        assert!(refused.body.contains(says), "{wrong}: {}", refused.body);
    }
    let saved = olga
        .put(
            &site,
            GANTT,
            &format!(
                "{SETTINGS}&rev=1&gantt_start=start&gantt_end=end&gantt_depends=after\
                 &gantt_milestone=milestone&gantt_baseline_start=planned&gantt_critical=1"
            ),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);

    // Plan to the 8th, Build to the 22nd: each starts the day after the one before.
    for (record, days) in [(1, 2), (2, 2)] {
        let longer = olga
            .patch(
                &site,
                &format!("{GANTT}/gantt/end"),
                &format!("record={record}&rev=1&days={days}"),
            )
            .await;
        assert_eq!(longer.status, StatusCode::OK, "{}", longer.body);
    }
    let mut page = Browser::of(&site, "bob").await;
    let at = format!("{GANTT}?at=2026-11-10");
    let chart = page.get(&site, &at).await;
    assert_eq!(chart.status, StatusCode::OK, "{}", chart.body);
    assert!(!chart.body.contains("nx-gantt-critical"), "{}", chart.body);
    // The milestone is a diamond, its planned day a line below.
    assert!(
        chart
            .body
            .contains("class=\"nx-gbar nx-gbar-milestone\" data-id=\"4\""),
        "{}",
        chart.body
    );
    assert!(chart.body.contains("<polygon class=\"nx-gbar-box\""));
    assert_eq!(chart.body.matches("class=\"nx-gbar-baseline\"").count(), 1);

    // Plan → Build → Ship → Launch, back to back: all of it is critical.
    for (record, after) in [(2, 1), (3, 2), (4, 3)] {
        let linked = olga
            .patch(
                &site,
                &format!("{GANTT}/gantt/link"),
                &format!("record={record}&rev=0&after={after}"),
            )
            .await;
        assert_eq!(linked.status, StatusCode::OK, "{}", linked.body);
    }
    let chart = page.get(&site, &at).await;
    for id in 1..=4 {
        assert!(
            chart
                .body
                .contains(&format!("nx-gantt-critical\" data-id=\"{id}\"")),
            "{id}: {}",
            chart.body
        );
    }
    assert_eq!(
        chart
            .body
            .matches("class=\"nx-gantt-arrow nx-gantt-critical\"")
            .count(),
        3
    );
    // A day of room before Build: Plan is off the path.
    let shorter = olga
        .patch(
            &site,
            &format!("{GANTT}/gantt/end"),
            "record=1&rev=2&days=-1",
        )
        .await;
    assert_eq!(shorter.status, StatusCode::OK, "{}", shorter.body);
    let chart = page.get(&site, &at).await;
    assert!(
        !chart.body.contains("nx-gantt-critical\" data-id=\"1\""),
        "{}",
        chart.body
    );
    assert!(chart.body.contains("nx-gantt-critical\" data-id=\"2\""));
}
