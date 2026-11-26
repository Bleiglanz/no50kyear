//! Spike S3 — htmx grid. Throwaway code.
//!
//! s3 [port]   serves variant A at /a and variant B at /b
//!
//! Needs database `no50kyear_s3` (see setup.sql).

mod value;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch};
use axum::{Form, Json, Router};
use maud::{DOCTYPE, Markup, PreEscaped, html};
use serde::Deserialize;
use sqlx::postgres::{PgPoolOptions, PgRow};
use sqlx::{PgPool, Postgres, Row, Transaction};
use value::Kind;

/// Aliased: `ORDER BY f_qty` would otherwise mean the output column `f_qty::text`.
const TABLE: &str = "ws_1.t_1 AS t";
const PAGE: usize = 100;

/// Stand-in for the catalog: every identifier in SQL comes from here.
pub struct Col {
    pub name: &'static str,
    pub label: &'static str,
    pub kind: Kind,
    pub required: bool,
}

const COLS: [Col; 7] = [
    Col {
        name: "f_name",
        label: "Name",
        kind: Kind::Text,
        required: true,
    },
    Col {
        name: "f_sku",
        label: "SKU",
        kind: Kind::Text,
        required: false,
    },
    Col {
        name: "f_cat",
        label: "Kategorie",
        kind: Kind::Choice,
        required: false,
    },
    Col {
        name: "f_qty",
        label: "Bestand",
        kind: Kind::Int,
        required: false,
    },
    Col {
        name: "f_price",
        label: "Preis",
        kind: Kind::Dec,
        required: false,
    },
    Col {
        name: "f_date",
        label: "Datum",
        kind: Kind::Date,
        required: false,
    },
    Col {
        name: "f_note",
        label: "Notiz",
        kind: Kind::Text,
        required: false,
    },
];

const SELECT: &str = "t.id, t.rev, t.f_name, t.f_sku, t.f_cat, t.f_qty::text, t.f_price::text, t.f_date::text, t.f_note";

fn col(name: &str) -> Option<(usize, &'static Col)> {
    COLS.iter().enumerate().find(|(_, c)| c.name == name)
}

pub fn choices() -> Vec<String> {
    (1..=20).map(|i| format!("Kategorie {i:02}")).collect()
}

fn q(sql: String) -> sqlx::AssertSqlSafe<String> {
    sqlx::AssertSqlSafe(sql)
}

static DELAY_MS: AtomicU64 = AtomicU64::new(0);

struct Rec {
    id: i64,
    rev: i32,
    vals: Vec<Option<String>>,
}

fn rec(r: &PgRow) -> Rec {
    Rec {
        id: r.get(0),
        rev: r.get(1),
        vals: (0..COLS.len()).map(|i| r.get(i + 2)).collect(),
    }
}

struct AppError(anyhow::Error);
impl<E: Into<anyhow::Error>> From<E> for AppError {
    fn from(e: E) -> Self {
        AppError(e.into())
    }
}
impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        eprintln!("error: {:#}", self.0);
        (StatusCode::INTERNAL_SERVER_ERROR, "internal error").into_response()
    }
}
type Res<T> = Result<T, AppError>;

/// What the request extractor would do: a transaction as no50kyear_app with the
/// session context of the principal (S2 variant, trusted settings).
async fn begin(pool: &PgPool) -> Res<Transaction<'static, Postgres>> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "SELECT set_config('no50kyear.ws', '1', true), set_config('no50kyear.roles', 'editor', true)",
    )
    .execute(&mut *tx)
    .await?;
    Ok(tx)
}

// ---------------------------------------------------------------- paging

#[derive(Deserialize, Default)]
struct ListParams {
    sort: Option<String>,
    cat: Option<String>,
    after: Option<String>,
}

struct Sort {
    idx: Option<usize>, // None: by id
    desc: bool,
}

fn parse_sort(p: &ListParams) -> Sort {
    let s = p.sort.as_deref().unwrap_or("");
    let (desc, name) = match s.strip_prefix('-') {
        Some(n) => (true, n),
        None => (false, s),
    };
    Sort {
        idx: col(name).map(|(i, _)| i),
        desc,
    }
}

enum Cursor {
    Start,
    Value { id: i64, val: String },
    Null { id: i64 },
}

fn parse_cursor(s: Option<&str>) -> Cursor {
    let Some(s) = s else { return Cursor::Start };
    let mut it = s.splitn(3, '~');
    match (it.next(), it.next().and_then(|i| i.parse().ok()), it.next()) {
        (Some("n"), Some(id), _) => Cursor::Null { id },
        (Some("v"), Some(id), Some(val)) => Cursor::Value {
            id,
            val: val.to_string(),
        },
        _ => Cursor::Start,
    }
}

/// Keyset page. Empty values always sort last, in both directions, so that
/// one index (col, id) serves every case: first the rows with a value, in
/// index order or reverse index order, then the rows without, by id.
async fn page(
    tx: &mut Transaction<'static, Postgres>,
    p: &ListParams,
) -> Res<(Vec<Rec>, Option<String>)> {
    let sort = parse_sort(p);
    let cat = p.cat.as_deref().filter(|c| !c.is_empty());
    let want = PAGE + 1;
    let mut rows: Vec<(Rec, bool)> = Vec::new(); // (record, came from the empty-value phase)
    let cursor = parse_cursor(p.after.as_deref());

    // Phase 1: rows that have a value in the sort column (or all rows for id).
    if !matches!(cursor, Cursor::Null { .. }) {
        let (cmp, dir) = if sort.desc {
            ("<", "DESC")
        } else {
            (">", "ASC")
        };
        let mut binds: Vec<String> = Vec::new();
        let mut cond = Vec::new();
        if let Some(i) = sort.idx {
            cond.push(format!("t.{} IS NOT NULL", COLS[i].name));
        }
        if let Some(c) = cat {
            binds.push(c.to_string());
            cond.push(format!("t.f_cat = ${}", binds.len()));
        }
        if let Cursor::Value { id, val } = &cursor {
            // The id travels as text and is cast, so that all binds have one type.
            binds.push(id.to_string());
            let idp = binds.len();
            match sort.idx {
                Some(i) => {
                    binds.push(val.clone());
                    let c = &COLS[i];
                    cond.push(format!(
                        "(t.{}, t.id) {cmp} (${}{}, ${idp}::int8)",
                        c.name,
                        binds.len(),
                        c.kind.cast()
                    ));
                }
                None => cond.push(format!("t.id {cmp} ${idp}::int8")),
            }
        }
        let order = match sort.idx {
            Some(i) => format!("t.{} {dir}, t.id {dir}", COLS[i].name),
            None => format!("t.id {dir}"),
        };
        let filter = if cond.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", cond.join(" AND "))
        };
        let sql = format!("SELECT {SELECT} FROM {TABLE}{filter} ORDER BY {order} LIMIT {want}");
        let mut query = sqlx::query(q(sql));
        for b in binds {
            query = query.bind(b);
        }
        rows.extend(
            query
                .fetch_all(&mut **tx)
                .await?
                .iter()
                .map(|r| (rec(r), false)),
        );
    }

    // Phase 2: rows with an empty sort value, by id.
    if let Some(i) = sort.idx
        && rows.len() < want
    {
        let c = &COLS[i];
        let after_id = match cursor {
            Cursor::Null { id } => id,
            _ => 0,
        };
        let filter = if cat.is_some() {
            " AND t.f_cat = $2"
        } else {
            ""
        };
        let sql = format!(
            "SELECT {SELECT} FROM {TABLE} WHERE t.{} IS NULL AND t.id > $1{filter} ORDER BY t.id LIMIT {}",
            c.name,
            want - rows.len()
        );
        let mut query = sqlx::query(q(sql)).bind(after_id);
        if let Some(c) = cat {
            query = query.bind(c);
        }
        let found = query.fetch_all(&mut **tx).await?;
        rows.extend(found.iter().map(|r| (rec(r), true)));
    }

    let next = if rows.len() > PAGE {
        rows.truncate(PAGE);
        let (last, null_phase) = rows.last().unwrap();
        Some(match (sort.idx, null_phase) {
            (_, true) => format!("n~{}", last.id),
            (Some(i), false) => {
                format!("v~{}~{}", last.id, last.vals[i].clone().unwrap_or_default())
            }
            (None, false) => format!("v~{}~", last.id),
        })
    } else {
        None
    };
    Ok((rows.into_iter().map(|(r, _)| r).collect(), next))
}

// ---------------------------------------------------------------- rendering

fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn list_url(v: &str, sort: &str, cat: &str, after: Option<&str>) -> String {
    let mut u = format!("/{v}?sort={}&cat={}", enc(sort), enc(cat));
    if let Some(a) = after {
        u.push_str(&format!("&after={}", enc(a)));
    }
    u
}

/// How one cell deviates from the plain display.
enum Mark {
    /// Variant A editor, optionally with a validation message.
    Edit { input: String, msg: Option<String> },
    /// Validation message on a display cell (variant B).
    Invalid { msg: String },
    /// Someone else changed the row; `mine` is the rejected input.
    Conflict { mine: String },
}

fn row_html(v: &str, r: &Rec, marks: &HashMap<usize, Mark>) -> Markup {
    html! {
        tr id={"r" (r.id)} data-id=(r.id) data-rev=(r.rev) {
            @for (i, c) in COLS.iter().enumerate() {
                @let val = value::display(c.kind, r.vals[i].as_deref().unwrap_or(""));
                @match marks.get(&i) {
                    Some(Mark::Edit { input, msg }) => {
                        td.editing data-f=(c.name) {
                            input.ed name="value" value=(input) autocomplete="off"
                                list=[(c.kind == Kind::Choice).then_some("choices")]
                                hx-put={"/a/cell/" (r.id) "/" (c.name)} hx-trigger="blur"
                                hx-target="closest tr" hx-swap="outerHTML"
                                hx-vals={"{\"rev\":" (r.rev) "}"};
                            @if let Some(m) = msg { span.msg { (m) } }
                        }
                    }
                    Some(Mark::Invalid { msg }) => {
                        td.err.(c.kind.class()) data-f=(c.name) title=(msg) { (val) }
                    }
                    Some(Mark::Conflict { mine }) => {
                        td.conflict.(c.kind.class()) data-f=(c.name)
                            title={"Changed by someone else. Your input: " (mine)} {
                            (val)
                            @if v == "a" {
                                button.over hx-put={"/a/cell/" (r.id) "/" (c.name)}
                                    hx-target="closest tr" hx-swap="outerHTML"
                                    hx-vals=(serde_json::json!({"rev": r.rev, "value": mine}).to_string()) {
                                    "use mine: " (mine)
                                }
                            }
                        }
                    }
                    None => td.(c.kind.class()) data-f=(c.name) { (val) },
                }
            }
        }
    }
}

fn rows_html(v: &str, p: &ListParams, rows: &[Rec], next: Option<&str>) -> Markup {
    let none = HashMap::new();
    html! {
        @for r in rows { (row_html(v, r, &none)) }
        @if let Some(n) = next {
            tr.more hx-get=(list_url(v, p.sort.as_deref().unwrap_or(""), p.cat.as_deref().unwrap_or(""), Some(n)))
                hx-trigger="intersect once" hx-swap="outerHTML" {
                td colspan=(COLS.len()) { "…" }
            }
        }
    }
}

fn table_html(v: &str, p: &ListParams, rows: &[Rec], next: Option<&str>) -> Markup {
    let cur = p.sort.as_deref().unwrap_or("");
    let cat = p.cat.as_deref().unwrap_or("");
    html! {
        table #grid tabindex="0" data-variant=(v) data-patch="/b/cells"
            data-msg-truncated="Paste was cut at the loaded rows / last column." {
            thead { tr {
                @for c in &COLS {
                    @let (next_sort, arrow) = if cur == c.name {
                        (format!("-{}", c.name), " ▲")
                    } else if cur.strip_prefix('-') == Some(c.name) {
                        (String::new(), " ▼")
                    } else {
                        (c.name.to_string(), "")
                    };
                    th data-f=(c.name) data-kind=(c.kind.class()) {
                        a href=(list_url(v, &next_sort, cat, None)) hx-get=(list_url(v, &next_sort, cat, None))
                            hx-target="#view" hx-swap="outerHTML" hx-push-url="true" { (c.label) (arrow) }
                    }
                }
            } }
            tbody { (rows_html(v, p, rows, next)) }
        }
    }
}

/// Toolbar and table: the unit that sort and filter replace, so the toolbar
/// always carries the current sort.
fn view_html(v: &str, p: &ListParams, rows: &[Rec], next: Option<&str>) -> Markup {
    let cat = p.cat.as_deref().unwrap_or("");
    html! {
        div #view {
            header {
                strong { "Variant " (v.to_uppercase()) }
                select name="cat" hx-get={"/" (v)} hx-target="#view" hx-swap="outerHTML"
                    hx-push-url="true" hx-include="[name=sort]" {
                    option value="" { "Alle Kategorien" }
                    @for c in choices() { option value=(c) selected[c == cat] { (c) } }
                }
                input type="hidden" name="sort" value=(p.sort.as_deref().unwrap_or(""));
                a href="/a" { "A" } " " a href="/b" { "B" }
                span #grid-msg {}
            }
            div.scroller { (table_html(v, p, rows, next)) }
        }
    }
}

fn page_html(v: &str, p: &ListParams, rows: &[Rec], next: Option<&str>) -> Markup {
    let script = if v == "a" {
        "/assets/a.js"
    } else {
        "/assets/b.js"
    };
    html! {
        (DOCTYPE)
        html lang="de" {
            head {
                meta charset="utf-8";
                title { "S3 grid " (v) }
                meta name="htmx-config" content=(PreEscaped(
                    r#"{&quot;defaultSettleDelay&quot;:0,&quot;responseHandling&quot;:[{&quot;code&quot;:&quot;204&quot;,&quot;swap&quot;:false},{&quot;code&quot;:&quot;[23]..&quot;,&quot;swap&quot;:true},{&quot;code&quot;:&quot;409|422&quot;,&quot;swap&quot;:true},{&quot;code&quot;:&quot;...&quot;,&quot;swap&quot;:false,&quot;error&quot;:true}]}"#));
                link rel="stylesheet" href="/assets/grid.css";
                script src="/assets/htmx.min.js" {}
                script type="module" src=(script) {}
            }
            body {
                datalist #choices { @for c in choices() { option value=(c) {} } }
                (view_html(v, p, rows, next))
            }
        }
    }
}

async fn list(
    State(pool): State<PgPool>,
    Path(v): Path<String>,
    Query(p): Query<ListParams>,
    headers: HeaderMap,
) -> Res<Response> {
    if v != "a" && v != "b" {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let mut tx = begin(&pool).await?;
    let (rows, next) = page(&mut tx, &p).await?;
    tx.commit().await?;
    let fragment = headers.contains_key("hx-request");
    Ok(if fragment && p.after.is_some() {
        rows_html(&v, &p, &rows, next.as_deref()).into_response()
    } else if fragment {
        view_html(&v, &p, &rows, next.as_deref()).into_response()
    } else {
        page_html(&v, &p, &rows, next.as_deref()).into_response()
    })
}

// ---------------------------------------------------------------- variant A

async fn fetch(tx: &mut Transaction<'static, Postgres>, id: i64) -> Res<Option<Rec>> {
    Ok(
        sqlx::query(q(format!("SELECT {SELECT} FROM {TABLE} WHERE t.id = $1")))
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?
            .as_ref()
            .map(rec),
    )
}

async fn a_row(State(pool): State<PgPool>, Path(id): Path<i64>) -> Res<Response> {
    let mut tx = begin(&pool).await?;
    let Some(r) = fetch(&mut tx, id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    Ok(row_html("a", &r, &HashMap::new()).into_response())
}

/// The editor is a cell fragment; it replaces the cell.
async fn a_edit(State(pool): State<PgPool>, Path((id, f)): Path<(i64, String)>) -> Res<Response> {
    let Some((i, _)) = col(&f) else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let mut tx = begin(&pool).await?;
    let Some(r) = fetch(&mut tx, id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let input = value::display(COLS[i].kind, r.vals[i].as_deref().unwrap_or(""));
    let marks = HashMap::from([(i, Mark::Edit { input, msg: None })]);
    // Only the one cell is sent back.
    let row = row_html("a", &r, &marks).into_string();
    let start = row.find("<td class=\"editing\"").unwrap_or(0);
    let end = row[start..]
        .find("</td>")
        .map(|e| start + e + 5)
        .unwrap_or(row.len());
    Ok(PreEscaped(row[start..end].to_string()).into_response())
}

#[derive(Deserialize)]
struct CellForm {
    value: String,
    rev: i32,
}

/// Writes one row. Ok(None): the row was changed meanwhile or is not editable.
async fn update(
    tx: &mut Transaction<'static, Postgres>,
    id: i64,
    rev: i32,
    set: &[(usize, Option<String>)],
) -> Res<Option<Rec>> {
    let assigns: Vec<String> = set
        .iter()
        .enumerate()
        .map(|(n, (i, _))| format!("{} = ${}{}", COLS[*i].name, n + 3, COLS[*i].kind.cast()))
        .collect();
    let sql = format!(
        "UPDATE {TABLE} SET {}, rev = t.rev + 1, updated_at = now() WHERE t.id = $1 AND t.rev = $2 RETURNING {SELECT}",
        assigns.join(", ")
    );
    let mut query = sqlx::query(q(sql)).bind(id).bind(rev);
    for (_, v) in set {
        query = query.bind(v.clone());
    }
    Ok(query.fetch_optional(&mut **tx).await?.as_ref().map(rec))
}

async fn a_save(
    State(pool): State<PgPool>,
    Path((id, f)): Path<(i64, String)>,
    Form(form): Form<CellForm>,
) -> Res<Response> {
    let Some((i, c)) = col(&f) else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let mut tx = begin(&pool).await?;
    let parsed = match value::parse(c, &form.value, "de") {
        Ok(p) => p,
        Err(msg) => {
            let Some(r) = fetch(&mut tx, id).await? else {
                return Ok(StatusCode::NOT_FOUND.into_response());
            };
            let marks = HashMap::from([(
                i,
                Mark::Edit {
                    input: form.value,
                    msg: Some(msg.into()),
                },
            )]);
            return Ok(
                (StatusCode::UNPROCESSABLE_ENTITY, row_html("a", &r, &marks)).into_response(),
            );
        }
    };
    // Unchanged value: no write, no new rev.
    let Some(current) = fetch(&mut tx, id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    if current.rev == form.rev && current.vals[i] == parsed {
        return Ok(row_html("a", &current, &HashMap::new()).into_response());
    }
    match update(&mut tx, id, form.rev, &[(i, parsed)]).await? {
        Some(r) => {
            tx.commit().await?;
            Ok(row_html("a", &r, &HashMap::new()).into_response())
        }
        None => {
            let marks = HashMap::from([(i, Mark::Conflict { mine: form.value })]);
            Ok((StatusCode::CONFLICT, row_html("a", &current, &marks)).into_response())
        }
    }
}

// ---------------------------------------------------------------- variant B

#[derive(Deserialize)]
struct Batch {
    rows: Vec<BatchRow>,
    #[serde(default)]
    locale: String,
}

#[derive(Deserialize)]
struct BatchRow {
    id: i64,
    rev: i32,
    set: HashMap<String, String>,
}

/// One batch, one transaction: every cell is validated, every row is written
/// with its rev, and either all rows are written or none.
/// The answer is always the current state of every row of the batch as <tr>.
async fn b_cells(State(pool): State<PgPool>, Json(batch): Json<Batch>) -> Res<Response> {
    let locale = if batch.locale.starts_with("en") {
        "en"
    } else {
        "de"
    };
    let mut marks: HashMap<i64, HashMap<usize, Mark>> = HashMap::new();
    let mut sets: Vec<(i64, i32, Vec<(usize, Option<String>)>, &BatchRow)> = Vec::new();
    let mut cells = 0;
    for row in &batch.rows {
        let mut set = Vec::new();
        for (f, raw) in &row.set {
            let Some((i, c)) = col(f) else {
                return Ok(StatusCode::BAD_REQUEST.into_response());
            };
            cells += 1;
            match value::parse(c, raw, locale) {
                Ok(v) => set.push((i, v)),
                Err(msg) => {
                    marks.entry(row.id).or_default().insert(
                        i,
                        Mark::Invalid {
                            msg: format!("{msg}: {raw}"),
                        },
                    );
                }
            }
        }
        sets.push((row.id, row.rev, set, row));
    }
    let invalid: usize = marks.values().map(HashMap::len).sum();
    let ids: Vec<i64> = batch.rows.iter().map(|r| r.id).collect();

    let mut status = StatusCode::OK;
    let mut msg = String::new();
    let mut written: Vec<Rec> = Vec::new();
    if invalid > 0 {
        status = StatusCode::UNPROCESSABLE_ENTITY;
        msg = format!("{invalid} of {cells} cells are not valid. Nothing was saved.");
    } else {
        let mut tx = begin(&pool).await?;
        let mut conflicts = 0;
        for (id, rev, set, row) in &sets {
            if set.is_empty() {
                continue;
            }
            match update(&mut tx, *id, *rev, set).await? {
                Some(r) => written.push(r),
                None => {
                    conflicts += 1;
                    let m = marks.entry(*id).or_default();
                    for (i, _) in set {
                        let mine = row.set.get(COLS[*i].name).cloned().unwrap_or_default();
                        m.insert(*i, Mark::Conflict { mine });
                    }
                }
            }
        }
        if conflicts > 0 {
            tx.rollback().await?;
            status = StatusCode::CONFLICT;
            msg = format!(
                "{conflicts} of {} rows were changed by someone else. Nothing was saved.",
                sets.len()
            );
        } else {
            tx.commit().await?;
        }
    }
    let rows = if status == StatusCode::OK {
        written
    } else {
        let mut tx = begin(&pool).await?;
        sqlx::query(q(format!(
            "SELECT {SELECT} FROM {TABLE} WHERE t.id = ANY($1)"
        )))
        .bind(&ids)
        .fetch_all(&mut *tx)
        .await?
        .iter()
        .map(rec)
        .collect()
    };
    let none = HashMap::new();
    let body = html! {
        @for r in &rows { (row_html("b", r, marks.get(&r.id).unwrap_or(&none))) }
        span #grid-msg class=[(status != StatusCode::OK).then_some("bad")] { (msg) }
    };
    Ok((status, body).into_response())
}

// ---------------------------------------------------------------- plumbing

async fn asset(Path(name): Path<String>) -> Response {
    let (body, mime): (&'static [u8], _) = match name.as_str() {
        "htmx.min.js" => (include_bytes!("../assets/htmx.min.js"), "text/javascript"),
        "a.js" => (include_bytes!("../assets/a.js"), "text/javascript"),
        "b.js" => (include_bytes!("../assets/b.js"), "text/javascript"),
        "grid.css" => (include_bytes!("../assets/grid.css"), "text/css"),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    ([(header::CONTENT_TYPE, mime)], body).into_response()
}

async fn set_delay(Path(ms): Path<u64>) -> String {
    DELAY_MS.store(ms, Ordering::Relaxed);
    format!("delay {ms} ms\n")
}

/// Added latency per request, for the 0 ms / 50 ms comparison.
async fn delay(req: Request, next: Next) -> Response {
    let ms = DELAY_MS.load(Ordering::Relaxed);
    if ms > 0 && !req.uri().path().starts_with("/assets") && !req.uri().path().starts_with("/_") {
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }
    next.run(req).await
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let port = std::env::args().nth(1).unwrap_or_else(|| "8733".into());
    let host = std::env::var("S3_PG").unwrap_or_else(|_| "127.0.0.1:5440".into());
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(&format!("postgres://no50kyear_app:app@{host}/no50kyear_s3"))
        .await?;
    let app = Router::new()
        .route("/{v}", get(list))
        .route("/a/row/{id}", get(a_row))
        .route("/a/cell/{id}/{f}", get(a_edit).put(a_save))
        .route("/b/cells", patch(b_cells))
        .route("/assets/{name}", get(asset))
        .route("/_delay/{ms}", get(set_delay))
        .layer(middleware::from_fn(delay))
        .with_state(pool);
    let listener = tokio::net::TcpListener::bind(format!("127.0.0.1:{port}")).await?;
    println!("listening on http://127.0.0.1:{port}/a and /b");
    axum::serve(listener, app).await?;
    Ok(())
}
