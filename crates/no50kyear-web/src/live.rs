// SPDX-License-Identifier: MIT OR Apache-2.0

//! Live updates (plan 3.1). The history trigger announces every change of
//! a record on the channel `no50kyear_records` (migration 11); one listener
//! per process hands them to the [`Hub`], and every open page has a stream
//! (`GET /w/{ws}/events`) that gets those of the table it shows.
//!
//! An event carries ids only — record, what happened, the revision. The
//! page then fetches the row itself, as its visitor: who may read what is
//! decided there, by the same path as every other read.
//!
//! A stream that comes back says what it saw last. The hub keeps the last
//! changes: if nothing was lost they are sent again, otherwise the page is
//! told that it may be out of date. A stream ends by itself after a while,
//! so that a session that ended does not keep one for ever.

use crate::error::respond;
use crate::session::{AppState, SessionTx};
use crate::table::place;
use crate::workspace::Inside;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use sqlx::PgPool;
use sqlx::postgres::PgListener;
use std::collections::VecDeque;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{broadcast, watch};

/// The channel of the history trigger.
pub const CHANNEL: &str = "no50kyear_records";
/// How many changes the hub keeps for streams that come back.
const KEPT: usize = 2048;
/// How long a stream lives; the browser opens the next one by itself.
const LIFETIME: Duration = Duration::from_secs(600);
/// How long the browser waits before it comes back.
const RETRY: Duration = Duration::from_secs(2);

/// What happened to a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Insert,
    Update,
    Delete,
}

impl Op {
    fn name(self) -> &'static str {
        match self {
            Op::Insert => "insert",
            Op::Update => "update",
            Op::Delete => "delete",
        }
    }
}

/// One announcement of the history trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Change {
    pub workspace: i64,
    pub table: i64,
    pub record: i64,
    pub op: Op,
    /// The revision of the record after the change; 0 for a deleted one.
    pub rev: i64,
}

impl Change {
    /// Reads `workspace:table:record:op:rev:seq`, as the trigger writes it.
    pub fn parse(payload: &str) -> Option<Change> {
        let mut parts = payload.split(':');
        let mut number = || parts.next()?.parse::<i64>().ok();
        let (workspace, table, record) = (number()?, number()?, number()?);
        let op = match parts.next()? {
            "insert" => Op::Insert,
            "update" => Op::Update,
            "delete" => Op::Delete,
            _ => return None,
        };
        let rev = parts.next()?.parse().ok()?;
        Some(Change {
            workspace,
            table,
            record,
            op,
            rev,
        })
    }
}

/// Where a stream stands: the hub's run and the number of the last change
/// it was sent. Goes to the browser as the id of an event and comes back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    run: u64,
    number: u64,
}

impl Position {
    fn text(self) -> String {
        format!("{}-{}", self.run, self.number)
    }

    fn parse(text: &str) -> Option<Position> {
        let (run, number) = text.split_once('-')?;
        Some(Position {
            run: run.parse().ok()?,
            number: number.parse().ok()?,
        })
    }
}

#[derive(Clone, Debug)]
enum Told {
    Change(u64, Change),
    /// Announcements were lost (the listener's connection): nobody knows
    /// what changed meanwhile.
    Lost,
}

struct Kept {
    run: u64,
    /// The number the next change gets.
    next: u64,
    recent: VecDeque<(u64, Change)>,
}

/// Hands the changes of records to the streams of this process.
pub struct Hub {
    kept: Mutex<Kept>,
    sender: broadcast::Sender<Told>,
    closed: watch::Sender<bool>,
}

/// What a stream starts with.
pub struct Subscription {
    receiver: broadcast::Receiver<Told>,
    /// Changes the stream missed and gets first.
    missed: VecDeque<(u64, Change)>,
    /// The stream cannot know what it missed.
    stale: bool,
    at: Position,
}

impl Hub {
    pub fn new() -> Arc<Hub> {
        // The run tells a stream that comes back to another process, or to
        // this one after a restart, that its position means nothing here.
        let run = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_nanos() as u64 >> 8);
        Arc::new(Hub {
            kept: Mutex::new(Kept {
                run,
                next: 1,
                recent: VecDeque::new(),
            }),
            sender: broadcast::channel(1024).0,
            closed: watch::channel(false).0,
        })
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A change, to every stream that shows its table.
    pub fn publish(&self, change: Change) {
        let mut kept = self.kept();
        let number = kept.next;
        kept.next += 1;
        if kept.recent.len() == KEPT {
            kept.recent.pop_front();
        }
        kept.recent.push_back((number, change));
        // Sent under the lock: a stream that subscribes sees a change either
        // in what it missed or on its receiver, never in both or in neither.
        let _ = self.sender.send(Told::Change(number, change));
    }

    /// Announcements were lost: every stream is told that it may be out of
    /// date, and so is every stream that comes back.
    pub fn lost(&self) {
        let mut kept = self.kept();
        kept.run += 1;
        kept.next = 1;
        kept.recent.clear();
        let _ = self.sender.send(Told::Lost);
    }

    /// Ends every stream; the server can then stop.
    pub fn close(&self) {
        let _ = self.closed.send(true);
    }

    /// Where the hub stands, as a stream says it when it comes back
    /// (`last=`).
    pub fn position_text(&self) -> String {
        self.position().text()
    }

    fn position(&self) -> Position {
        let kept = self.kept();
        Position {
            run: kept.run,
            number: kept.next - 1,
        }
    }

    /// A receiver, and what a stream that last saw `last` has missed.
    pub fn subscribe(&self, last: Option<Position>) -> Subscription {
        let kept = self.kept();
        let receiver = self.sender.subscribe();
        let at = Position {
            run: kept.run,
            number: kept.next - 1,
        };
        let (missed, stale) = match last {
            None => (VecDeque::new(), false),
            Some(last) if last.run != kept.run || last.number > at.number => {
                (VecDeque::new(), true)
            }
            Some(last) if last.number == at.number => (VecDeque::new(), false),
            Some(last) => {
                let first_kept = kept.recent.front().map_or(kept.next, |(n, _)| *n);
                if first_kept > last.number + 1 {
                    (VecDeque::new(), true)
                } else {
                    let missed = kept
                        .recent
                        .iter()
                        .filter(|(n, _)| *n > last.number)
                        .copied()
                        .collect();
                    (missed, false)
                }
            }
        };
        Subscription {
            receiver,
            missed,
            stale,
            at,
        }
    }
}

/// Starts listening on a connection of its own and hands on what the
/// trigger announces. Returns once `LISTEN` is active; the task runs until
/// it is aborted.
pub async fn listen(
    hub: Arc<Hub>,
    pool: &PgPool,
) -> Result<tokio::task::JoinHandle<()>, sqlx::Error> {
    let mut listener = PgListener::connect_with(pool).await?;
    listener.listen(CHANNEL).await?;
    Ok(tokio::spawn(async move {
        loop {
            match listener.try_recv().await {
                Ok(Some(notification)) => match Change::parse(notification.payload()) {
                    Some(change) => hub.publish(change),
                    None => tracing::warn!(
                        payload = notification.payload(),
                        "unreadable record notification"
                    ),
                },
                // The connection was lost and announcements with it; the
                // listener reconnects on the next call.
                Ok(None) => hub.lost(),
                Err(e) => {
                    tracing::warn!(error = %e, "record listener");
                    hub.lost();
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }))
}

#[derive(Deserialize)]
pub struct Watched {
    app: String,
    /// One table: its events say record, change and revision.
    #[serde(default)]
    table: Option<String>,
    /// Several tables, with commas between them (a page of components,
    /// plan 5.4): each event names its table as well.
    #[serde(default)]
    tables: Option<String>,
    /// Where the page's last stream stood (a stream the browser reopens by
    /// itself says so in the header `Last-Event-ID`).
    last: Option<String>,
}

struct Running {
    subscription: Subscription,
    hub: Arc<Hub>,
    closed: watch::Receiver<bool>,
    workspace: i64,
    /// The tables watched, by id and internal name.
    tables: Vec<(i64, String)>,
    /// Whether events name their table.
    named: bool,
    /// Something is sent at once, so that the answer leaves the server and
    /// the browser knows the stream is open: to a new stream its position,
    /// to one that says where it stood only when to come back.
    greet: Option<bool>,
    ends: tokio::time::Instant,
    /// Counts the stream for the metrics while it is open.
    _counted: crate::metrics::Stream,
}

fn record_event(number: u64, run: u64, change: Change, table: Option<&str>) -> Event {
    let mut data = format!("{}:{}:{}", change.record, change.op.name(), change.rev);
    if let Some(table) = table {
        data.push(':');
        data.push_str(table);
    }
    Event::default()
        .event("record")
        .id(Position { run, number }.text())
        .data(data)
}

impl Running {
    /// The event for a change, if it is of a watched table.
    fn event(&self, number: u64, change: Change) -> Option<Event> {
        if change.workspace != self.workspace {
            return None;
        }
        let (_, name) = self.tables.iter().find(|(id, _)| *id == change.table)?;
        let name = self.named.then_some(name.as_str());
        Some(record_event(number, self.subscription.at.run, change, name))
    }
}

fn stale_event(at: Position) -> Event {
    Event::default().event("refresh").id(at.text()).data("1")
}

async fn next(mut run: Running) -> Option<(Result<Event, Infallible>, Running)> {
    if let Some(new) = run.greet.take() {
        let event = Event::default().event("open").retry(RETRY).data("1");
        let event = if new {
            event.id(run.subscription.at.text())
        } else {
            // No id: the stream keeps the position it came with until an
            // event tells it another.
            event
        };
        return Some((Ok(event), run));
    }
    if run.subscription.stale {
        run.subscription.stale = false;
        return Some((Ok(stale_event(run.subscription.at)), run));
    }
    loop {
        if let Some((number, change)) = run.subscription.missed.pop_front() {
            if let Some(event) = run.event(number, change) {
                return Some((Ok(event), run));
            }
            continue;
        }
        if *run.closed.borrow() {
            return None;
        }
        tokio::select! {
            told = run.subscription.receiver.recv() => match told {
                Ok(Told::Change(number, change)) => {
                    if let Some(event) = run.event(number, change) {
                        return Some((Ok(event), run));
                    }
                }
                // Lost announcements, or more of them than this stream took in time.
                Ok(Told::Lost) | Err(broadcast::error::RecvError::Lagged(_)) => {
                    run.subscription.at = run.hub.position();
                    return Some((Ok(stale_event(run.subscription.at)), run));
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            },
            _ = run.closed.changed() => return None,
            () = tokio::time::sleep_until(run.ends) => return None,
        }
    }
}

/// `GET /w/{ws}/events?app=&table=` — the changes of the records of one
/// table, for the page that shows it. Answers 404 like the table's pages do
/// to who may not open them; the request transaction ends before the
/// stream starts, a stream holds no connection to the database.
pub async fn events(
    State(state): State<AppState>,
    session: SessionTx,
    Path(ws): Path<String>,
    Query(watched): Query<Watched>,
    headers: HeaderMap,
) -> Response {
    let (inside, tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    if let Err(e) = tx.rollback().await {
        return respond(&no50kyear_core::Error::internal(e), &inside.visitor);
    }
    // Every table named must be one the visitor may open, or nothing is streamed.
    let named = watched.tables.is_some();
    let names: Vec<&str> = match (&watched.table, &watched.tables) {
        (_, Some(list)) => list
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .take(50)
            .collect(),
        (Some(one), None) => vec![one.as_str()],
        (None, None) => Vec::new(),
    };
    let mut tables = Vec::new();
    for name in names {
        match place(&inside, &watched.app, name, false) {
            Ok(place) => tables.push((place.table.id, place.table.internal_name.clone())),
            Err(answer) => return *answer,
        }
    }
    if tables.is_empty() {
        return respond(&crate::view::bad_request(), &inside.visitor);
    }
    let last = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .or(watched.last.as_deref())
        .and_then(Position::parse);
    let run = Running {
        greet: Some(last.is_none()),
        subscription: state.live.subscribe(last),
        closed: state.live.closed.subscribe(),
        hub: state.live.clone(),
        workspace: inside.catalog.workspace.id,
        tables,
        named,
        ends: tokio::time::Instant::now() + LIFETIME,
        _counted: crate::metrics::Stream::opened(),
    };
    let mut response = Sse::new(futures_util::stream::unfold(run, next))
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(20)))
        .into_response();
    // A reverse proxy that buffers would hold the events back.
    response.headers_mut().insert(
        "x-accel-buffering",
        axum::http::HeaderValue::from_static("no"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(record: i64) -> Change {
        Change {
            workspace: 4,
            table: 7,
            record,
            op: Op::Update,
            rev: 2,
        }
    }

    #[test]
    fn a_payload_of_the_trigger_is_read_and_anything_else_is_not() {
        assert_eq!(
            Change::parse("4:7:31:delete:0:918"),
            Some(Change {
                workspace: 4,
                table: 7,
                record: 31,
                op: Op::Delete,
                rev: 0
            })
        );
        for odd in [
            "",
            "4:7:31",
            "4:7:31:drop:0:1",
            "x:7:31:insert:1:1",
            "4:7:31:insert",
        ] {
            assert_eq!(Change::parse(odd), None, "{odd}");
        }
    }

    #[test]
    fn a_stream_that_comes_back_gets_what_it_missed_or_is_told_that_it_cannot_know() {
        let hub = Hub::new();
        let start = hub.subscribe(None);
        assert!(!start.stale && start.missed.is_empty());
        hub.publish(change(1));
        hub.publish(change(2));
        // Saw the first: the second is sent again.
        let seen_one = Position {
            run: start.at.run,
            number: 1,
        };
        let back = hub.subscribe(Some(seen_one));
        assert!(!back.stale);
        assert_eq!(back.missed, [(2, change(2))]);
        // Saw everything: nothing.
        let back = hub.subscribe(Some(hub.position()));
        assert!(!back.stale && back.missed.is_empty());
        // More was lost than is kept.
        for n in 0..=KEPT as i64 {
            hub.publish(change(100 + n));
        }
        assert!(hub.subscribe(Some(seen_one)).stale);
        // Announcements were lost, or the stream comes from another process.
        let before = hub.position();
        hub.lost();
        assert!(hub.subscribe(Some(before)).stale);
        let elsewhere = Position {
            run: before.run + 99,
            number: 0,
        };
        assert!(hub.subscribe(Some(elsewhere)).stale);
        assert_eq!(Position::parse(&before.text()), Some(before));
    }
}
