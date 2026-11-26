// SPDX-License-Identifier: MIT OR Apache-2.0

//! A view as a board through the router, against PostgreSQL (plan 3.2):
//! columns from the values of a field, cards in an order that is kept,
//! a card moved to another column and to a place in it — as the visitor may.
//!
//! The workspace (id 4) is created through the pages by Olga. Alice is
//! editor, Bob viewer; Carol is no member.

mod common;

use axum::http::StatusCode;
use common::*;

const TABLE: &str = "/w/4/a/lab/t/tasks";
const BOARD: &str = "/w/4/a/lab/t/tasks/v/board";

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
        "name=State&type=choice",
        "name=Hours&type=number",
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
            &format!("{TABLE}/fields/state"),
            "name=State&internal_name=state&type=choice&o.0.label=Open&o.1.label=Doing&o.2.label=Done",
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
    for (name, state, hours) in [
        ("Plan", "Open", "2"),
        ("Build", "Open", "5"),
        ("Test", "Open", "3"),
        ("Ship", "Doing", "1"),
    ] {
        let made = olga
            .post(
                site,
                &format!("{TABLE}/records?view=all"),
                &format!("_form=1&back=&f.name={name}&f.state={state}&f.hours={hours}"),
            )
            .await;
        assert!(made.status.is_success(), "{name}: {}", made.body);
    }
    olga
}

/// The cards of each column, as `Open: Plan, Build | Doing: Ship | …`.
fn shape(body: &str) -> String {
    let mut lanes = Vec::new();
    for lane in body.split("<section class=\"nx-lane\"").skip(1) {
        let head = lane.split("<h2>").nth(1).unwrap();
        let name = strip(&head[..head.find("</h2>").unwrap()]);
        let cards: Vec<String> = lane
            .split("<a class=\"nx-kcard-title\"")
            .skip(1)
            .map(|card| {
                let text = &card[card.find('>').unwrap() + 1..];
                text[..text.find("</a>").unwrap()].to_string()
            })
            .collect();
        lanes.push(
            format!("{name}: {}", cards.join(", "))
                .trim_end()
                .to_string(),
        );
    }
    lanes.join(" | ")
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

/// The key of a column, as the board names it.
fn key(body: &str, lane: &str) -> String {
    for part in body.split("<section class=\"nx-lane\" data-key=\"").skip(1) {
        let key = &part[..part.find('"').unwrap()];
        let head = part.split("<h2>").nth(1).unwrap();
        if strip(&head[..head.find("</h2>").unwrap()]) == lane {
            return key.to_string();
        }
    }
    panic!("no column {lane}: {body}");
}

#[tokio::test]
async fn a_view_is_a_board_whose_cards_are_moved_as_the_visitor_may() {
    let site = site().await;
    let mut olga = lab(&site).await;

    // A view becomes a board in its settings: by a field with few named values only.
    let made = olga
        .post(&site, &format!("{TABLE}/views"), "from=all&name=Board")
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    let settings =
        "name=Board&internal_name=board&rev=1&c.name.on=1&c.state.on=1&c.hours.on=1&no_filter=1";
    let refused = olga
        .put(&site, BOARD, &format!("{settings}&board_by=name"))
        .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );
    assert!(
        refused.body.contains("A board needs a field"),
        "{}",
        refused.body
    );
    let saved = olga
        .put(
            &site,
            BOARD,
            &format!("{settings}&board_by=state&board_sum=hours"),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert_eq!(
        site.t
            .count(
                "SELECT count(*) FROM meta.view WHERE internal_name = 'board' AND kind = 'kanban'"
            )
            .await,
        1
    );

    // The board: a column for every option, also the empty one, and for the records without one.
    let mut alice = Browser::of(&site, "alice").await;
    let page = alice.get(&site, BOARD).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert_eq!(
        shape(&page.body),
        "(empty): | Open: Plan, Build, Test | Doing: Ship | Done:"
    );
    assert!(
        page.body.contains("<div id=\"nx-board\" data-movable"),
        "{}",
        page.body
    );
    assert!(
        page.body
            .contains("<span class=\"nx-lane-sum\" data-f=\"hours\">Hours: 10</span>"),
        "{}",
        page.body
    );
    assert!(page.body.contains("js/board.") && page.body.contains("vendor/sortable.min.js"));

    // Test goes in front of Plan; Plan goes to Doing, behind Ship.
    let mut alice_htmx = alice.htmx(&site, None).await;
    let open = key(&page.body, "Open");
    let doing = key(&page.body, "Doing");
    let moved = alice_htmx
        .patch(
            &site,
            &format!("{BOARD}/move"),
            &format!("record=3&rev=1&to={open}&after="),
        )
        .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    assert_eq!(
        shape(&moved.body),
        "(empty): | Open: Test, Plan, Build | Doing: Ship | Done:"
    );
    let moved = alice_htmx
        .patch(
            &site,
            &format!("{BOARD}/move"),
            &format!("record=1&rev=1&to={doing}&after=4"),
        )
        .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    assert_eq!(
        shape(&moved.body),
        "(empty): | Open: Test, Build | Doing: Ship, Plan | Done:"
    );
    // Between two cards; the order is kept, and a move within a column is no change of the record.
    let moved = alice_htmx
        .patch(
            &site,
            &format!("{BOARD}/move"),
            &format!("record=2&rev=1&to={doing}&after=4"),
        )
        .await;
    assert_eq!(
        shape(&moved.body),
        "(empty): | Open: Test | Doing: Ship, Build, Plan | Done:"
    );
    assert_eq!(
        site.t
            .count("SELECT count(*) FROM ws_4.history WHERE op = 'update'")
            .await,
        2,
        "two cards changed their column"
    );
    assert_eq!(
        shape(&alice.get(&site, BOARD).await.body),
        shape(&moved.body)
    );
    assert_eq!(
        shape(&alice_htmx.get(&site, &format!("{BOARD}/board")).await.body),
        shape(&moved.body)
    );

    // A card that was changed elsewhere meanwhile is not moved to another column.
    let stale = alice_htmx
        .patch(
            &site,
            &format!("{BOARD}/move"),
            &format!("record=1&rev=1&to={open}&after="),
        )
        .await;
    assert_eq!(stale.status, StatusCode::CONFLICT, "{}", stale.body);

    // Bob only reads: he sees the board, cannot drag, and a move is refused.
    let mut bob = Browser::of(&site, "bob").await;
    let page = bob.get(&site, BOARD).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("<div id=\"nx-board\" data-move"),
        "{}",
        page.body
    );
    let mut bob_htmx = bob.htmx(&site, None).await;
    for to in [&open, &doing] {
        let refused = bob_htmx
            .patch(
                &site,
                &format!("{BOARD}/move"),
                &format!("record=4&rev=1&to={to}&after="),
            )
            .await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    }
    assert_eq!(shape(&bob.get(&site, BOARD).await.body), shape(&moved.body));
    // Carol is no member.
    let mut carol = Browser::of(&site, "carol").await;
    assert_eq!(carol.get(&site, BOARD).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        carol.get(&site, &format!("{BOARD}/board")).await.status,
        StatusCode::NOT_FOUND
    );

    // The record's form opens over the board, and a grid view has no board.
    let form = alice.get(&site, &format!("{BOARD}/r/1")).await;
    assert!(form.body.contains("id=\"nx-board\"") && form.body.contains("id=\"nx-record\""));
    assert_eq!(
        alice
            .get(&site, &format!("{TABLE}/v/all/board"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    // The order belongs to the view: a second board of the table has its own
    // (nothing was moved there: by id), and it stays with a view that is renamed.
    let made = olga
        .post(&site, &format!("{TABLE}/views"), "from=board&name=Board+2")
        .await;
    assert_eq!(made.status, StatusCode::NO_CONTENT, "{}", made.body);
    assert_eq!(
        shape(&alice.get(&site, &format!("{TABLE}/v/board_2")).await.body),
        "(empty): | Open: Test | Doing: Plan, Build, Ship | Done:"
    );
    let renamed = settings
        .replace("rev=1", "rev=2")
        .replace("internal_name=board", "internal_name=kanban");
    let saved = olga
        .put(
            &site,
            BOARD,
            &format!("{renamed}&board_by=state&board_sum=hours"),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let kanban = format!("{TABLE}/v/kanban");
    assert_eq!(
        shape(&alice.get(&site, &kanban).await.body),
        "(empty): | Open: Test | Doing: Ship, Build, Plan | Done:"
    );
    // Back to a grid: no field to make columns of.
    let saved = olga
        .put(
            &site,
            &kanban,
            &format!("{}&board_by=", renamed.replace("rev=2", "rev=3")),
        )
        .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    assert!(
        alice
            .get(&site, &kanban)
            .await
            .body
            .contains("id=\"nx-grid\"")
    );
}
