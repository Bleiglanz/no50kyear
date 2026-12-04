// SPDX-License-Identifier: MIT OR Apache-2.0

//! People at work, and the bulk jobs.

use crate::http::{Browser, all_between, between, escape, unescape_attribute};
use crate::report::Samples;
use crate::seed::WORDS;
use anyhow::{Context, bail};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::Method;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, Semaphore};

#[derive(clap::Args)]
pub struct Run {
    /// People working at the same time.
    #[arg(long, default_value_t = 200)]
    users: usize,
    /// How long they work, after all have logged in.
    #[arg(long, default_value_t = 120)]
    seconds: u64,
    /// Pause after each request of a person, in milliseconds, at random
    /// between none and twice this (0: as fast as the server answers).
    #[arg(long, default_value_t = 0)]
    think_ms: u64,
    /// Without the stream of live updates per person.
    #[arg(long)]
    no_streams: bool,
    /// Only these kinds of request (comma-separated), else the whole mix.
    #[arg(long)]
    only: Option<String>,
}

#[derive(clap::Args)]
pub struct Bulk {
    /// A superuser of the instance's database (to read the jobs' times).
    #[arg(long)]
    database: String,
    /// Records of the import (a CSV file).
    #[arg(long, default_value_t = 100_000)]
    import_rows: usize,
}

#[derive(clap::Args)]
pub struct Rule {
    /// Takes the conditions away (editors and viewers read, editors write).
    #[arg(long)]
    off: bool,
}

struct State {
    workspace: i64,
    workspaces: i64,
    rows: i64,
    users: i64,
    password: String,
    admin: String,
}

fn state(path: &str) -> anyhow::Result<State> {
    let json: Value = serde_json::from_slice(&std::fs::read(path)?)?;
    let n = |k: &str| json[k].as_i64().with_context(|| format!("{k} in {path}"));
    let s = |k: &str| {
        json[k]
            .as_str()
            .map(String::from)
            .with_context(|| format!("{k} in {path}"))
    };
    Ok(State {
        workspace: n("workspace")?,
        workspaces: n("workspaces")?,
        rows: n("rows")?,
        users: n("users")?,
        password: s("password")?,
        admin: s("admin")?,
    })
}

/// The requests of the mix and how often each comes.
const MIX: [(&str, u32); 9] = [
    ("open", 10),
    ("more", 25),
    ("filter", 15),
    ("search", 10),
    ("sort", 10),
    ("record", 10),
    ("edit", 10),
    ("move", 5),
    ("wide", 5),
];

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

fn condition(expr: Value) -> String {
    URL_SAFE_NO_PAD.encode(expr.to_string())
}

fn number_below(field: &str, value: u64) -> String {
    condition(json!({"op": "lt", "left": {"op": "field", "name": field},
        "right": {"op": "lit", "type": "number", "value": value.to_string()}}))
}

/// Edits sent and not yet seen on the streams: record → when.
type Sent = Arc<Mutex<HashMap<i64, Instant>>>;

pub async fn run(url: &str, path: &str, run: Run) -> anyhow::Result<()> {
    let st = Arc::new(state(path)?);
    let samples = Arc::new(Samples::default());
    let sent: Sent = Arc::default();
    let stop = Arc::new(AtomicBool::new(false));
    let only: Option<Vec<String>> = run
        .only
        .as_ref()
        .map(|o| o.split(',').map(String::from).collect());
    let mix: Vec<(&'static str, u32)> = MIX
        .iter()
        .filter(|(k, _)| only.as_ref().is_none_or(|o| o.iter().any(|x| x == k)))
        .copied()
        .collect();
    if mix.is_empty() {
        bail!("--only names nothing of the mix");
    }

    // Everyone logs in first, a few at a time, as the morning starts.
    let logins = Arc::new(Semaphore::new(16));
    let mut people = Vec::new();
    for i in 0..run.users {
        let (st, samples, logins) = (st.clone(), samples.clone(), logins.clone());
        let url = url.to_string();
        people.push(tokio::spawn(async move {
            let _turn = logins.acquire().await?;
            let n = (i as i64 % st.users) + 1;
            let from = format!("10.1.{}.{}", i / 250, i % 250 + 1);
            let mut b = Browser::new(&url, &from)?;
            let at = Instant::now();
            b.login(&format!("u{n}@load.test"), &st.password).await?;
            samples.ok("login", at.elapsed());
            Ok::<_, anyhow::Error>(b)
        }));
    }
    let mut browsers = Vec::new();
    for p in people {
        browsers.push(p.await??);
    }
    eprintln!("{} people logged in", browsers.len());

    let ws = st.workspace;
    let seed = 0x9E37_79B9_7F4A_7C15
        ^ std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
    let mut streams = Vec::new();
    if !run.no_streams {
        for b in &browsers {
            let (b, samples, sent, stop) = (b.clone(), samples.clone(), sent.clone(), stop.clone());
            streams.push(tokio::spawn(async move {
                let path = format!("/w/{ws}/events?app=inventory&table=items");
                let mut response = match b.stream(&path).await {
                    Ok(r) => r,
                    Err(e) => {
                        samples.failed("stream", e.to_string());
                        return;
                    }
                };
                let mut rest = String::new();
                while !stop.load(Ordering::Relaxed) {
                    let chunk =
                        tokio::time::timeout(Duration::from_millis(500), response.chunk()).await;
                    let bytes = match chunk {
                        Err(_) => continue,
                        Ok(Ok(Some(bytes))) => bytes,
                        Ok(Ok(None)) => break,
                        Ok(Err(e)) => {
                            samples.failed("stream", e.to_string());
                            break;
                        }
                    };
                    rest.push_str(&String::from_utf8_lossy(&bytes));
                    while let Some(end) = rest.find("\n\n") {
                        let event: String = rest.drain(..end + 2).collect();
                        if !event.contains("event: record") {
                            continue;
                        }
                        let Some(data) = between(&event, "data: ", "\n") else {
                            continue;
                        };
                        let Some(id) = data.split(':').next().and_then(|i| i.parse::<i64>().ok())
                        else {
                            continue;
                        };
                        if let Some(at) = sent.lock().await.get(&id) {
                            samples.ok("stream", at.elapsed());
                        }
                    }
                }
            }));
        }
        // Give the streams a moment to open.
        tokio::time::sleep(Duration::from_secs(2)).await;
    }

    let started = Instant::now();
    let until = started + Duration::from_secs(run.seconds);
    let mut workers = Vec::new();
    for (i, b) in browsers.into_iter().enumerate() {
        let (st, samples, sent, mix) = (st.clone(), samples.clone(), sent.clone(), mix.clone());
        let think = run.think_ms;
        workers.push(tokio::spawn(async move {
            let mut person = Person {
                b,
                st,
                // Seeded by the clock: the same edits again would change
                // nothing, write no history and reach no stream.
                rng: Rng(seed ^ ((i as u64 + 1) * 0x1000_0001)),
                more: None,
                pages: 0,
                samples,
                sent,
            };
            let total: u32 = mix.iter().map(|(_, w)| w).sum();
            while Instant::now() < until {
                let mut pick = person.rng.below(total as u64) as u32;
                let what = mix
                    .iter()
                    .find(|(_, w)| {
                        if pick < *w {
                            true
                        } else {
                            pick -= w;
                            false
                        }
                    })
                    .map(|(k, _)| *k)
                    .unwrap_or("open");
                person.act(what).await;
                if think > 0 {
                    let pause = person.rng.below(2 * think);
                    tokio::time::sleep(Duration::from_millis(pause)).await;
                }
            }
        }));
    }
    for w in workers {
        let _ = w.await;
    }
    let seconds = started.elapsed().as_secs_f64();
    // Edits of the last moment reach the streams a little later.
    tokio::time::sleep(Duration::from_secs(2)).await;
    stop.store(true, Ordering::Relaxed);
    for s in streams {
        let _ = s.await;
    }
    println!(
        "\n{} people, think time {} ms, streams {}, {} s\n",
        run.users,
        run.think_ms,
        if run.no_streams { "off" } else { "on" },
        run.seconds
    );
    samples.print(seconds);
    Ok(())
}

struct Person {
    b: Browser,
    st: Arc<State>,
    rng: Rng,
    /// The address of the next page of the grid as the last answer gave it.
    more: Option<String>,
    pages: u32,
    samples: Arc<Samples>,
    sent: Sent,
}

impl Person {
    fn base(&self) -> String {
        format!("/w/{}/a/inventory/t", self.st.workspace)
    }

    fn record(&mut self) -> i64 {
        // The rows the seed made start behind the few of the sample.
        self.rng.below(self.st.rows as u64) as i64 + 5
    }

    /// One request, timed; an answer other than `ok` counts as an error.
    async fn timed(
        &mut self,
        what: &'static str,
        method: Method,
        path: &str,
        body: Option<(&str, String)>,
        ok: u16,
    ) -> Option<String> {
        let at = Instant::now();
        let answer = match body {
            None => self.b.send(method, path, None).await,
            Some((kind, text)) => {
                self.b
                    .send(method, path, Some((kind, text.into_bytes())))
                    .await
            }
        };
        match answer {
            Ok(a) if a.status == ok => {
                self.samples.ok(what, at.elapsed());
                Some(a.body)
            }
            Ok(a) => {
                let excerpt: String = a.body.chars().take(300).collect();
                self.samples
                    .failed(what, format!("{path}: {} {excerpt}", a.status));
                None
            }
            Err(e) => {
                self.samples.failed(what, format!("{path}: {e:#}"));
                None
            }
        }
    }

    fn keep_more(&mut self, body: &str) {
        self.more = between(body, "class=\"nx-more\" hx-get=\"", "\"").map(unescape_attribute);
    }

    async fn act(&mut self, what: &'static str) {
        let base = self.base();
        match what {
            "open" => {
                if let Some(body) = self
                    .timed(
                        "open",
                        Method::GET,
                        &format!("{base}/items/v/all"),
                        None,
                        200,
                    )
                    .await
                {
                    self.keep_more(&body);
                    self.pages = 0;
                }
            }
            "more" => {
                let next = match self.more.clone() {
                    Some(next) if self.pages < 20 => next,
                    _ => return Box::pin(self.act("open")).await,
                };
                if let Some(body) = self.timed("more", Method::GET, &next, None, 200).await {
                    self.keep_more(&body);
                    self.pages += 1;
                }
            }
            "filter" => {
                let below = 1 + self.rng.below(5000);
                let path = format!("{base}/items/v/all?filter={}", number_below("stock", below));
                if let Some(body) = self.timed("filter", Method::GET, &path, None, 200).await {
                    self.keep_more(&body);
                    self.pages = 0;
                }
            }
            "search" => {
                let word = WORDS[self.rng.below(WORDS.len() as u64) as usize];
                let n = self.rng.below(self.st.rows as u64);
                // Half the searches name a word, half a word and a number.
                let q = if n.is_multiple_of(2) {
                    word.to_string()
                } else {
                    format!("{word} {n}")
                };
                let path = format!("{base}/items/v/all?q={}", escape(&q));
                if let Some(body) = self.timed("search", Method::GET, &path, None, 200).await {
                    self.keep_more(&body);
                    self.pages = 0;
                }
            }
            "sort" => {
                let key = ["-stock", "name", "-minimum_stock"][self.rng.below(3) as usize];
                let path = format!("{base}/items/v/all?sort={key}");
                if let Some(body) = self.timed("sort", Method::GET, &path, None, 200).await {
                    self.keep_more(&body);
                    self.pages = 0;
                }
            }
            "record" => {
                let id = self.record();
                let path = format!("{base}/items/v/all/r/{id}");
                self.timed("record", Method::GET, &path, None, 200).await;
            }
            "edit" => {
                let id = self.record();
                let row = format!("{base}/items/v/all/row/{id}");
                let Some(body) = self.timed("row", Method::GET, &row, None, 200).await else {
                    return;
                };
                let Some(rev) = between(&body, "data-rev=\"", "\"") else {
                    self.samples.failed("edit", format!("{row}: no revision"));
                    return;
                };
                let stock = self.rng.below(5000);
                let json = format!(
                    "{{\"rows\":[{{\"id\":{id},\"rev\":{rev},\"set\":{{\"stock\":\"{stock}\"}}}}]}}"
                );
                self.sent.lock().await.insert(id, Instant::now());
                let path = format!("{base}/items/records?view=all");
                self.timed(
                    "edit",
                    Method::PATCH,
                    &path,
                    Some(("application/json", json)),
                    200,
                )
                .await;
            }
            "move" => {
                let board = format!("{base}/purchase_orders/v/by_state");
                let Some(body) = self.timed("board", Method::GET, &board, None, 200).await else {
                    return;
                };
                let lanes: Vec<String> = all_between(&body, "data-key=\"", "\"")
                    .into_iter()
                    .map(|k| k.replace("&quot;", "\"").replace("&amp;", "&"))
                    .collect();
                let cards: Vec<(String, String)> =
                    all_between(&body, "class=\"nx-kcard\" id=\"k", ">")
                        .into_iter()
                        .filter_map(|a| {
                            let id = a.split('"').next()?.to_string();
                            let rev = between(a, "data-rev=\"", "\"")?.to_string();
                            Some((id, rev))
                        })
                        .collect();
                if lanes.is_empty() || cards.is_empty() {
                    self.samples
                        .failed("move", format!("{board}: no lanes or cards"));
                    return;
                }
                let (id, rev) = cards[self.rng.below(cards.len() as u64) as usize].clone();
                let to = &lanes[self.rng.below(lanes.len() as u64) as usize];
                let form = format!("record={id}&rev={rev}&to={}&after=", escape(to));
                let path = format!("{board}/move");
                self.timed(
                    "move",
                    Method::PATCH,
                    &path,
                    Some(("application/x-www-form-urlencoded", form)),
                    200,
                )
                .await;
            }
            "wide" => {
                let n = self.rng.below(1000);
                let path = if n.is_multiple_of(2) {
                    format!("{base}/wide/v/all")
                } else {
                    format!("{base}/wide/v/all?sort=-field_005")
                };
                self.timed("wide", Method::GET, &path, None, 200).await;
            }
            _ => {}
        }
    }
}

/// Waits for a job and gives how long it took from its start.
async fn job(db: &mut PgConnection, id: i64) -> anyhow::Result<(String, f64, Option<Value>)> {
    loop {
        let row: (String, Option<f64>, Option<String>, Option<sqlx::types::Json<Value>>) =
            sqlx::query_as(
                "SELECT state, extract(epoch FROM finished_at - created_at)::float8, last_error, result \
                 FROM meta.job WHERE id = $1",
            )
            .bind(id)
            .fetch_one(&mut *db)
            .await?;
        match row.0.as_str() {
            "done" | "failed" | "dead" => {
                if let Some(error) = row.2 {
                    eprintln!("job {id}: {error}");
                }
                return Ok((row.0, row.1.unwrap_or(0.0), row.3.map(|j| j.0)));
            }
            _ => tokio::time::sleep(Duration::from_millis(250)).await,
        }
    }
}

fn job_of(redirect: &str) -> anyhow::Result<i64> {
    redirect
        .rsplit('/')
        .next()
        .and_then(|n| n.parse().ok())
        .with_context(|| format!("no job in {redirect:?}"))
}

pub async fn bulk(url: &str, path: &str, bulk: Bulk) -> anyhow::Result<()> {
    let st = state(path)?;
    let mut db = PgConnection::connect(&bulk.database).await?;
    let mut b = Browser::new(url, "10.0.0.2")?;
    b.login(&st.admin, &st.password).await?;
    let ws = st.workspace;
    let base = format!("/w/{ws}/a/inventory/t");

    // Export: the items with little stock, as CSV and as XLSX.
    for (format, below) in [("csv", 200), ("xlsx", 100)] {
        let at = Instant::now();
        let started = b
            .form(
                Method::POST,
                &format!(
                    "{base}/items/v/all/export?format={format}&filter={}",
                    number_below("stock", below)
                ),
                "",
            )
            .await?;
        let id = job_of(&started.redirect)
            .with_context(|| format!("{} {}", started.status, started.body))?;
        let (state, took, result) = job(&mut db, id).await?;
        println!(
            "export {format}: {state}, {} records, job {took:.1} s, {:.1} s in all",
            result
                .as_ref()
                .map_or(Value::Null, |r| r["records"].clone()),
            at.elapsed().as_secs_f64()
        );
    }

    // Import: a CSV file appended to the items.
    let mut csv = String::from("Name,Number,Stock,Minimum stock,Active\n");
    for i in 0..bulk.import_rows {
        let word = WORDS[i % WORDS.len()];
        csv.push_str(&format!(
            "Imported {word} {i},I-{i},{},{},yes\n",
            i % 900,
            i % 50
        ));
    }
    let at = Instant::now();
    let uploaded = b
        .send(
            Method::POST,
            &format!("/w/{ws}/files?name=load-import.csv"),
            Some(("application/octet-stream", csv.into_bytes())),
        )
        .await?;
    let doc = between(&uploaded.body, "data-doc=\"", "\"")
        .with_context(|| format!("upload: {} {}", uploaded.status, uploaded.body))?
        .to_string();
    let upload_took = at.elapsed().as_secs_f64();
    let before: Option<i64> =
        sqlx::query_scalar("SELECT max(id) FROM meta.job WHERE kind = 'records.import'")
            .fetch_one(&mut db)
            .await?;
    let plan = format!(
        "doc={doc}&map.0=name&map.1=number&map.2=stock&map.3=minimum_stock&map.4=active&mode=append&style=en&skip=1"
    );
    let applied = b
        .form(Method::POST, &format!("{base}/items/import"), &plan)
        .await?;
    let id: Option<i64> = sqlx::query_scalar(
        "SELECT max(id) FROM meta.job WHERE kind = 'records.import' AND id > coalesce($1, 0)",
    )
    .bind(before)
    .fetch_one(&mut db)
    .await?;
    let Some(id) = id else {
        let excerpt: String = applied.body.chars().take(500).collect();
        bail!("the import made no job: {} {excerpt}", applied.status);
    };
    let (state, took, result) = job(&mut db, id).await?;
    println!(
        "import of {} rows: upload {upload_took:.1} s, job {state} in {took:.1} s, {:.1} s in all; {}",
        bulk.import_rows,
        at.elapsed().as_secs_f64(),
        result.unwrap_or(Value::Null)
    );

    // A batch of PDFs: the purchase orders of the first days.
    let first_days = condition(
        json!({"op": "lt", "left": {"op": "field", "name": "ordered_on"},
        "right": {"op": "lit", "type": "date", "value": "2026-01-09"}}),
    );
    let at = Instant::now();
    let started = b
        .form(
            Method::POST,
            &format!("{base}/purchase_orders/v/all/print/purchase_order?filter={first_days}"),
            "",
        )
        .await?;
    let id = job_of(&started.redirect)
        .with_context(|| format!("{} {}", started.status, started.body))?;
    let (state, took, result) = job(&mut db, id).await?;
    println!(
        "batch PDF: {state}, job {took:.1} s, {:.1} s in all; {}",
        at.elapsed().as_secs_f64(),
        result.unwrap_or(Value::Null)
    );
    Ok(())
}

pub async fn rule(url: &str, path: &str, rule: Rule) -> anyhow::Result<()> {
    let st = state(path)?;
    let mut b = Browser::new(url, "10.0.0.3")?;
    b.login(&st.admin, &st.password).await?;
    let roles = "roles.read.editor=1&roles.read.viewer=1&roles.create.editor=1\
                 &roles.edit.editor=1&roles.delete.editor=1";
    let form = if rule.off {
        roles.to_string()
    } else {
        let active = condition(
            json!({"op": "eq", "left": {"op": "field", "name": "active"},
            "right": {"op": "lit", "type": "bool", "value": true}}),
        );
        let kept = condition(
            json!({"op": "gt", "left": {"op": "field", "name": "minimum_stock"},
            "right": {"op": "lit", "type": "number", "value": "0"}}),
        );
        format!("{roles}&cond.read={active}&cond.edit={kept}")
    };
    let at = Instant::now();
    let saved = b
        .form(
            Method::PUT,
            &format!("/w/{}/a/inventory/t/items/rules", st.workspace),
            &form,
        )
        .await?;
    if saved.status != 204 {
        bail!("rules: {} {}", saved.status, saved.body);
    }
    println!(
        "rules {} in {:.0} ms",
        if rule.off {
            "without conditions"
        } else {
            "with conditions"
        },
        at.elapsed().as_secs_f64() * 1000.0
    );
    Ok(())
}

pub async fn tour(url: &str, path: &str) -> anyhow::Result<()> {
    let st = state(path)?;
    let mut b = Browser::new(url, "10.0.0.4")?;
    b.login(&st.admin, &st.password).await?;
    for round in ["cold", "warm"] {
        let samples = Samples::default();
        let started = Instant::now();
        // The workspaces of the seed have consecutive numbers.
        for ws in st.workspace..st.workspace + st.workspaces {
            let at = Instant::now();
            let page = b.get(&format!("/w/{ws}/a/inventory/t/items/v/all")).await?;
            if page.status == 200 {
                samples.ok("items", at.elapsed());
            } else {
                samples.failed("items", format!("{ws}: {}", page.status));
            }
        }
        println!("\n{round}: {} workspaces", st.workspaces);
        samples.print(started.elapsed().as_secs_f64());
    }
    Ok(())
}
