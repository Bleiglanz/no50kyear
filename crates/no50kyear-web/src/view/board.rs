// SPDX-License-Identifier: MIT OR Apache-2.0

//! A view as a board (kanban, plan 3.2): a column of cards for every value
//! of one field. The columns are the groups of the view's records by that
//! field — counted and summed by the same statement as the groups of a
//! grid — and a column's cards are its records in the order of the board
//! (`Records::placed`).
//!
//! A card that is dragged is one request (`PATCH …/v/{view}/move`): the
//! record gets the value of its new column through `Records::update`, as
//! any other change of a record, and its place among the cards through
//! `Records::place`. The answer is the board as it is then; a move that is
//! refused changes nothing, and the page shows the board again as it was.
//! The script (`assets/js/board.js`) holds no data: it says which card went
//! where.

use super::*;
use no50kyear_core::catalog::{Aggregate, Board};
use no50kyear_query::GroupRow;
use serde::Deserialize;

/// How many cards of a column a board shows.
const CARDS_MAX: u64 = 100;

struct Lane {
    /// No value: the records that have none.
    value: Value,
    count: i64,
    sum: Option<Value>,
    cards: Vec<Record>,
}

/// The field whose values are the columns, and the one that is summed up.
fn fields<'a>(grid: &Grid<'a>, board: &Board) -> Result<(&'a Field, Option<&'a Field>), Error> {
    let readable = grid.records.readable();
    let find = |name: &str| readable.iter().copied().find(|f| f.internal_name == name);
    // A field that is gone, or that this visitor may not read: no board for them.
    let by = find(&board.by).ok_or_else(|| Error::new(ErrorKind::NotFound, "view.not_found"))?;
    Ok((by, board.sum.as_deref().and_then(find)))
}

async fn lanes(
    grid: &mut Grid<'_>,
    tx: &mut sqlx::PgConnection,
    query: &ViewQuery,
    by: &Field,
    sum: Option<&Field>,
) -> Result<Vec<Lane>, Error> {
    let filter = query.request(&grid.def)?.filter;
    let wanted: Vec<(String, Aggregate)> = sum
        .map(|f| (f.internal_name.clone(), Aggregate::Sum))
        .into_iter()
        .collect();
    let found: Vec<GroupRow> = grid
        .records
        .groups(
            tx,
            filter.as_ref(),
            std::slice::from_ref(&by.internal_name),
            &wanted,
        )
        .await?
        .into_iter()
        .filter(|g| !g.total)
        .collect();
    grid.name_group_links(tx, &[by], &found).await?;
    // The columns: every option of a choice, also one no record has (a
    // card can be put there); for people and linked records those in use.
    let mut values: Vec<Value> = if by.ty == FieldType::Choice {
        grid.options(by)
            .iter()
            .filter(|o| !o.archived || found.iter().any(|g| g.keys[0] == Value::Choice(o.id)))
            .map(|o| Value::Choice(o.id))
            .collect()
    } else {
        found
            .iter()
            .map(|g| g.keys[0].clone())
            .filter(|v| !v.is_null())
            .collect()
    };
    if !by.required || found.iter().any(|g| g.keys[0].is_null()) {
        values.insert(0, Value::Null);
    }
    let mut lanes = Vec::with_capacity(values.len());
    for value in values {
        let group = found.iter().find(|g| g.keys[0] == value);
        let cards = match group {
            None => Vec::new(),
            Some(_) => {
                let column = group_condition(&[by], std::slice::from_ref(&value), filter.clone());
                grid.records
                    .placed(tx, &grid.view.internal_name, Some(&column), CARDS_MAX)
                    .await?
            }
        };
        lanes.push(Lane {
            value,
            count: group.map_or(0, |g| g.count),
            sum: group.and_then(|g| g.aggregates.first().cloned()),
            cards,
        });
    }
    let shown: Vec<&Record> = lanes.iter().flat_map(|lane| &lane.cards).collect();
    grid.name_links(tx, &shown).await?;
    Ok(lanes)
}

fn card(grid: &Grid, by: &Field, record: &Record) -> Markup {
    let l = grid.l();
    let open = format!("{}/r/{}", grid.address(), record.id);
    let mut shown = grid.columns.iter().filter(|f| f.id != by.id);
    let title = shown.next();
    html! {
        article.nx-kcard #{ "k" (record.id) } data-id=(record.id) data-rev=(record.rev) {
            // Not dragged as a link: the card is what is dragged.
            a.nx-kcard-title draggable="false" href=(open) hx-get=(open) hx-target="#nx-panel" hx-push-url="true" {
                @match title.map(|f| grid.text(f, record.value(f.id))).filter(|t| !t.is_empty()) {
                    Some(text) => (text),
                    None => (i18n::t_with(l, "board.untitled", &[("id", record.id.to_string())])),
                }
            }
            @for field in shown.take(4) {
                @let value = record.value(field.id);
                @if !value.is_null() {
                    div.nx-kcard-line data-f=(field.internal_name) {
                        span.nx-kcard-label { (field.name) ": " }
                        (grid.display(field, value))
                    }
                }
            }
        }
    }
}

fn render(
    grid: &Grid,
    query: &ViewQuery,
    by: &Field,
    sum: Option<&Field>,
    lanes: &[Lane],
) -> Markup {
    let l = grid.l();
    let state = query.to(query.sort.as_deref(), query.filter.as_deref(), None);
    // Who may not change the field cannot move a card to another column.
    let movable = grid.may_edit(by);
    html! {
        div #nx-board data-movable[movable]
          data-move={ (grid.address()) "/move" (state) }
          data-board={ (grid.address()) "/board" (state) }
          data-live={ "/w/" (grid.inside().ws()) "/events?app=" (grid.place.app.internal_name) "&table=" (grid.place.table.internal_name) "&last=" (grid.inside().live_at) }
          data-msg-failed=(i18n::t(l, "view.save_failed")) {
            @for lane in lanes {
                section.nx-lane data-key=(group_key(std::slice::from_ref(&lane.value))) {
                    header.nx-lane-head {
                        h2 {
                            @if lane.value.is_null() { (i18n::t(l, "view.group_empty")) } @else { (grid.display(by, &lane.value)) }
                        }
                        span.nx-lane-count { (i18n::t_with(l, "view.group_count", &[("count", lane.count.to_string())])) }
                        @if let (Some(field), Some(total)) = (sum, &lane.sum) {
                            @if !total.is_null() {
                                span.nx-lane-sum data-f=(field.internal_name) { (field.name) ": " (grid.text(field, total)) }
                            }
                        }
                    }
                    div.nx-lane-cards {
                        @for record in &lane.cards { (card(grid, by, record)) }
                    }
                    @if lane.count > lane.cards.len() as i64 {
                        p.nx-note.nx-lane-more {
                            (i18n::t_with(l, "board.more", &[("count", (lane.count - lane.cards.len() as i64).to_string())]))
                        }
                    }
                }
            }
        }
    }
}

/// The board of a view that is one, for the page and for the fragment.
pub(super) async fn read(
    grid: &mut Grid<'_>,
    tx: &mut sqlx::PgConnection,
    query: &ViewQuery,
) -> Result<Markup, Error> {
    let board = grid.def.board.clone().unwrap_or_default();
    let (by, sum) = fields(grid, &board)?;
    let lanes = lanes(grid, tx, query, by, sum).await?;
    Ok(render(grid, query, by, sum, &lanes))
}

/// `GET …/v/{view}/board` — the board alone, as it is now: after a move
/// that was refused, and when the page is told that records changed.
pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
    Query(query): Query<ViewQuery>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    grid.records.search(query.q.as_deref().unwrap_or(""));
    if grid.def.board.is_none() {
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
pub struct Move {
    record: i64,
    rev: i64,
    /// The column the card was put into, as the board named it (`data-key`).
    to: String,
    /// The card it was put behind; none: in front of all.
    after: Option<String>,
}

/// `PATCH …/v/{view}/move` — a card goes to a column and a place in it.
/// All or nothing; answers the board as it is then.
pub async fn move_card(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, view)): ViewPath,
    Query(query): Query<ViewQuery>,
    axum::Form(sent): axum::Form<Move>,
) -> Response {
    grid!(state, session, ws, app, table, view => inside, tx, grid);
    grid.records.search(query.q.as_deref().unwrap_or(""));
    let moved = async {
        let board = grid
            .def
            .board
            .clone()
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "view.not_found"))?;
        let (by, _) = fields(&grid, &board)?;
        let values = group_values(&[by], &sent.to)?;
        let current = grid.records.get(&mut tx, sent.record).await?;
        if current.value(by.id) != &values[0] {
            let change = [(by.internal_name.clone(), values[0].clone())];
            grid.records
                .update(&mut tx, sent.record, sent.rev, &change)
                .await?;
        }
        let after = match sent.after.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(id) => Some(id.parse::<i64>().map_err(|_| bad_request())?),
        };
        let filter = query.request(&grid.def)?.filter;
        let column = group_condition(&[by], &values, filter);
        grid.records
            .place(
                &mut tx,
                &grid.view.internal_name,
                sent.record,
                Some(&column),
                after,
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
