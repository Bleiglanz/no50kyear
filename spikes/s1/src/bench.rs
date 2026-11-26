//! Measurements: DDL on the 10 M-row table under load, catalog load, dump / restore.

use crate::engine::{Change, FieldSpec, Kind, Opts, apply, create_workspace, policy_sql, x};
use crate::generate::{field, tbl, ws_by_name};
use crate::{DB, Pools, host};
use anyhow::{Result, bail};
use futures_util::StreamExt;
use sqlx::{PgPool, Row};
use std::collections::HashMap;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub fn pg_bin() -> String {
    std::env::var("PG_BIN").unwrap_or_else(|_| "/usr/lib/postgresql/18/bin".into())
}

pub fn conn_args(user: &str) -> String {
    let h = host();
    let (h, p) = h.split_once(':').unwrap_or((&h, "5432"));
    format!("-h {h} -p {p} -U {user} -d {DB}")
}

/// Runs a shell pipeline; returns (success, stderr, seconds).
pub fn sh(cmd: &str, pass: &str) -> Result<(bool, String, f64)> {
    let t = Instant::now();
    let out = Command::new("bash")
        .args(["-o", "pipefail", "-c", cmd])
        .env("PGPASSWORD", pass)
        .output()?;
    Ok((
        out.status.success(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        t.elapsed().as_secs_f64(),
    ))
}

// ---------------------------------------------------------------- load

#[derive(Clone, Copy)]
struct Sample {
    write: bool,
    start: f64,
    dur: f64,
}

struct Load {
    t0: Instant,
    stop: Arc<AtomicBool>,
    samples: Arc<Mutex<Vec<Sample>>>,
    errors: Arc<Mutex<Vec<String>>>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

struct Rng(u64);
impl Rng {
    fn next(&mut self, max: i64) -> i64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % max as u64) as i64 + 1
    }
}

impl Load {
    fn now(&self) -> f64 {
        self.t0.elapsed().as_secs_f64()
    }

    fn start(
        app: &PgPool,
        ws: i64,
        read: String,
        update: String,
        insert: String,
        max_id: i64,
    ) -> Load {
        let mut l = Load {
            t0: Instant::now(),
            stop: Arc::new(AtomicBool::new(false)),
            samples: Arc::default(),
            errors: Arc::default(),
            tasks: vec![],
        };
        for i in 0..6u64 {
            let write = i >= 4;
            let (app, stop, samples, errors, t0) = (
                app.clone(),
                l.stop.clone(),
                l.samples.clone(),
                l.errors.clone(),
                l.t0,
            );
            let (read, update, insert) = (read.clone(), update.clone(), insert.clone());
            l.tasks.push(tokio::spawn(async move {
                let mut rng = Rng(0x9E3779B97F4A7C15 ^ (i + 1) * 7919);
                let mut n = 0u64;
                while !stop.load(Ordering::Relaxed) {
                    n += 1;
                    let id = rng.next(max_id);
                    let start = t0.elapsed().as_secs_f64();
                    let s = Instant::now();
                    let r: Result<(), sqlx::Error> = async {
                        let mut tx = app.begin().await?;
                        sqlx::query("SELECT set_config('no50kyear.ws', $1, true)")
                            .bind(ws.to_string())
                            .execute(&mut *tx)
                            .await?;
                        if !write {
                            sqlx::query(crate::q(&read))
                                .bind(id)
                                .fetch_all(&mut *tx)
                                .await?;
                        } else if n % 10 == 0 {
                            sqlx::query(crate::q(&insert)).execute(&mut *tx).await?;
                        } else {
                            sqlx::query(crate::q(&update))
                                .bind(id)
                                .execute(&mut *tx)
                                .await?;
                        }
                        tx.commit().await
                    }
                    .await;
                    let dur = s.elapsed().as_secs_f64() * 1000.0;
                    samples.lock().unwrap().push(Sample { write, start, dur });
                    if let Err(e) = r {
                        errors.lock().unwrap().push(format!(
                            "{:.1}s {}: {e}",
                            start,
                            if write { "write" } else { "read" }
                        ));
                    }
                    tokio::time::sleep(Duration::from_millis(if write { 5 } else { 2 })).await;
                }
            }));
        }
        l
    }

    /// (count, p50, p99, max) in ms for operations overlapping [a, b].
    fn window(&self, a: f64, b: f64, write: bool) -> (usize, f64, f64, f64) {
        let s = self.samples.lock().unwrap();
        let mut v: Vec<f64> = s
            .iter()
            .filter(|x| x.write == write && x.start < b && x.start + x.dur / 1000.0 > a)
            .map(|x| x.dur)
            .collect();
        if v.is_empty() {
            return (0, 0.0, 0.0, 0.0);
        }
        v.sort_by(|a, b| a.total_cmp(b));
        (
            v.len(),
            v[v.len() / 2],
            v[(v.len() * 99 / 100).min(v.len() - 1)],
            v[v.len() - 1],
        )
    }
}

struct Mark {
    name: String,
    a: f64,
    b: f64,
    note: String,
}

async fn pause() {
    tokio::time::sleep(Duration::from_millis(1500)).await;
}

async fn op(
    load: &Load,
    marks: &mut Vec<Mark>,
    name: &str,
    owner: &PgPool,
    ws: i64,
    ch: Vec<Change>,
    o: &Opts,
) -> Result<Vec<String>> {
    eprintln!("-> {name}");
    let a = load.now();
    let out = apply(owner, ws, &ch, o).await?;
    let b = load.now();
    let mut note = format!(
        "tx {:.0} ms, follow-up {:.0} ms, attempts {}",
        out.tx_ms, out.post_ms, out.attempts
    );
    if !out.post_errors.is_empty() {
        note.push_str(&format!(
            "; follow-up failed: {}",
            out.post_errors[0].chars().take(90).collect::<String>()
        ));
    }
    marks.push(Mark {
        name: name.into(),
        a,
        b,
        note,
    });
    pause().await;
    Ok(out.notes)
}

async fn raw(
    load: &Load,
    marks: &mut Vec<Mark>,
    name: &str,
    owner: &PgPool,
    sql: &str,
) -> Result<()> {
    eprintln!("-> {name}");
    let a = load.now();
    sqlx::raw_sql(crate::q(sql)).execute(owner).await?;
    let b = load.now();
    marks.push(Mark {
        name: name.into(),
        a,
        b,
        note: "raw SQL".into(),
    });
    pause().await;
    Ok(())
}

async fn lock_demo(
    load: &Load,
    marks: &mut Vec<Mark>,
    p: &Pools,
    ws: i64,
    items: i64,
    table: &str,
    timeout_ms: u64,
    col: &str,
) -> Result<()> {
    let name = if timeout_ms == 0 {
        "ADD COLUMN behind a 4 s open transaction, no lock_timeout".to_string()
    } else {
        format!("ADD COLUMN behind a 4 s open transaction, lock_timeout {timeout_ms} ms + retry")
    };
    eprintln!("-> {name}");
    let (app, table) = (p.app.clone(), table.to_string());
    let holder = tokio::spawn(async move {
        let mut tx = app.begin().await?;
        sqlx::query("SELECT set_config('no50kyear.ws', $1, true)")
            .bind(ws.to_string())
            .execute(&mut *tx)
            .await?;
        sqlx::raw_sql(crate::q(&format!("SELECT id FROM {table} LIMIT 1")))
            .execute(&mut *tx)
            .await?;
        tokio::time::sleep(Duration::from_secs(4)).await;
        tx.commit().await?;
        anyhow::Ok(())
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let o = Opts {
        lock_timeout_ms: timeout_ms,
        max_attempts: 100,
        backoff_ms: 200,
        ..Opts::default()
    };
    let a = load.now();
    let out = apply(
        &p.owner,
        ws,
        &[Change::AddField {
            tbl: items,
            spec: FieldSpec::new(col, Kind::Text),
        }],
        &o,
    )
    .await?;
    let b = load.now();
    holder.await??;
    marks.push(Mark {
        name,
        a,
        b,
        note: format!("attempts {}", out.attempts),
    });
    pause().await;
    Ok(())
}

pub async fn ddl(p: &Pools) -> Result<()> {
    let ws = ws_by_name(&p.owner, "big").await?;
    let (items, table) = tbl(&p.owner, ws, "items").await?;
    let (cat, cat_table) = tbl(&p.owner, ws, "cat").await?;
    let _ = cat;
    let f = |n: &'static str| field(&p.owner, items, n);
    let (name_f, name_c) = f("name").await?;
    let (qty_f, qty_c) = f("qty").await?;
    let (flag_f, flag_c) = f("flag").await?;
    let (code_f, code_c) = f("code").await?;
    let (code2_f, _) = f("code2").await?;
    let (_, cat_c) = f("cat").await?;
    let max_id: i64 = sqlx::query_scalar(crate::q(&format!("SELECT max(id) FROM {table}")))
        .fetch_one(&p.owner)
        .await?;
    let o = Opts::default();

    let load = Load::start(
        &p.app,
        ws,
        format!(
            "SELECT id, rev, {name_c}, {qty_c} FROM {table} WHERE id > $1 ORDER BY id LIMIT 50"
        ),
        format!(
            "UPDATE {table} SET {qty_c} = {qty_c} + 1, rev = rev + 1, updated_at = now() WHERE id = $1"
        ),
        format!(
            "INSERT INTO {table} ({name_c}, {qty_c}, {flag_c}) VALUES ('new ' || gen_random_uuid(), 1, true)"
        ),
        max_id,
    );
    let mut marks: Vec<Mark> = vec![];
    let m = &mut marks;

    tokio::time::sleep(Duration::from_secs(6)).await;
    m.push(Mark {
        name: "baseline (no DDL), 5 s".into(),
        a: load.now() - 5.0,
        b: load.now(),
        note: String::new(),
    });

    op(
        &load,
        m,
        "ADD COLUMN nullable",
        &p.owner,
        ws,
        vec![Change::AddField {
            tbl: items,
            spec: FieldSpec::new("n1", Kind::Text),
        }],
        &o,
    )
    .await?;
    op(
        &load,
        m,
        "ADD COLUMN with constant default",
        &p.owner,
        ws,
        vec![Change::AddField {
            tbl: items,
            spec: FieldSpec::new("n2", Kind::Number).default("0"),
        }],
        &o,
    )
    .await?;
    op(
        &load,
        m,
        "ADD COLUMN NOT NULL with constant default",
        &p.owner,
        ws,
        vec![Change::AddField {
            tbl: items,
            spec: FieldSpec::new("n3", Kind::Bool).default("false").required(),
        }],
        &o,
    )
    .await?;
    op(
        &load,
        m,
        "required: SET NOT NULL directly",
        &p.owner,
        ws,
        vec![Change::SetRequiredDirect { field: flag_f }],
        &o,
    )
    .await?;
    apply(&p.owner, ws, &[Change::DropRequired { field: flag_f }], &o).await?;
    op(
        &load,
        m,
        "required: CHECK NOT VALID, VALIDATE, SET NOT NULL",
        &p.owner,
        ws,
        vec![Change::SetRequiredStaged { field: flag_f }],
        &o,
    )
    .await?;
    op(
        &load,
        m,
        "index: CREATE INDEX CONCURRENTLY (numeric)",
        &p.owner,
        ws,
        vec![Change::AddIndex { field: qty_f }],
        &o,
    )
    .await?;
    op(
        &load,
        m,
        "unique: CREATE UNIQUE INDEX CONCURRENTLY + attach (text)",
        &p.owner,
        ws,
        vec![Change::AddUnique { field: name_f }],
        &o,
    )
    .await?;
    op(
        &load,
        m,
        "unique on duplicate data: fails, invalid index removed",
        &p.owner,
        ws,
        vec![Change::AddUnique { field: code_f }],
        &o,
    )
    .await?;
    let invalid: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_index WHERE NOT indisvalid")
        .fetch_one(&p.owner)
        .await?;
    let state: Option<String> =
        sqlx::query_scalar("SELECT unique_state FROM meta.field WHERE id = $1")
            .bind(code_f)
            .fetch_one(&p.owner)
            .await?;
    m.last_mut().unwrap().note.push_str(&format!(
        "; invalid indexes left: {invalid}; catalog unique_state: {state:?}"
    ));

    let fk: String = sqlx::query_scalar(crate::q(&format!(
        "SELECT conname FROM pg_constraint WHERE conrelid = '{table}'::regclass AND contype = 'f'"
    )))
    .fetch_one(&p.owner)
    .await?;
    sqlx::raw_sql(crate::q(&format!(
        "ALTER TABLE {table} DROP CONSTRAINT {fk}"
    )))
    .execute(&p.owner)
    .await?;
    let fk_sql = format!(
        "ALTER TABLE {table} ADD CONSTRAINT fk_bench FOREIGN KEY ({cat_c}) REFERENCES {cat_table} (id) ON DELETE SET NULL"
    );
    raw(
        &load,
        m,
        "link: ADD FOREIGN KEY directly",
        &p.owner,
        &fk_sql,
    )
    .await?;
    sqlx::raw_sql(crate::q(&format!(
        "ALTER TABLE {table} DROP CONSTRAINT fk_bench"
    )))
    .execute(&p.owner)
    .await?;
    raw(
        &load,
        m,
        "link: ADD FOREIGN KEY NOT VALID",
        &p.owner,
        &format!("{fk_sql} NOT VALID"),
    )
    .await?;
    raw(
        &load,
        m,
        "link: VALIDATE CONSTRAINT",
        &p.owner,
        &format!("ALTER TABLE {table} VALIDATE CONSTRAINT fk_bench"),
    )
    .await?;
    raw(
        &load,
        m,
        "link: CREATE INDEX CONCURRENTLY on the FK column",
        &p.owner,
        &format!("CREATE INDEX CONCURRENTLY ix_bench_fk ON {table} ({cat_c})"),
    )
    .await?;

    lock_demo(&load, m, p, ws, items, &table, 0, "l1").await?;
    lock_demo(&load, m, p, ws, items, &table, 500, "l2").await?;

    let (n1_f, _) = f("n1").await?;
    op(
        &load,
        m,
        "search: SET EXPRESSION on the generated tsvector (rewrite)",
        &p.owner,
        ws,
        vec![Change::SetSearchable { field: n1_f }],
        &o,
    )
    .await?;

    // Type change, expand / migrate / contract.
    let notes = op(
        &load,
        m,
        "type change text->numeric, expand (new column + sync trigger)",
        &p.owner,
        ws,
        vec![Change::BeginRetype {
            field: code_f,
            to: Kind::Number,
        }],
        &o,
    )
    .await?;
    let new_col = notes[0].clone();
    eprintln!("-> backfill");
    let a = load.now();
    let top: i64 = sqlx::query_scalar(crate::q(&format!("SELECT max(id) FROM {table}")))
        .fetch_one(&p.owner)
        .await?;
    let step = 20_000;
    let mut from = 1;
    let mut batches = 0;
    let mut worst = 0f64;
    while from <= top {
        let s = Instant::now();
        sqlx::raw_sql(crate::q(&format!(
            "UPDATE {table} SET {new_col} = {code_c}::numeric \
             WHERE id >= {from} AND id < {} AND {new_col} IS NULL AND {code_c} IS NOT NULL",
            from + step
        )))
        .execute(&p.owner)
        .await?;
        worst = worst.max(s.elapsed().as_secs_f64() * 1000.0);
        from += step;
        batches += 1;
    }
    let b = load.now();
    let mismatch: i64 = sqlx::query_scalar(crate::q(&format!(
        "SELECT count(*) FROM {table} WHERE {new_col} IS DISTINCT FROM {code_c}::numeric"
    )))
    .fetch_one(&p.owner)
    .await?;
    m.push(Mark {
        name: "type change, migrate (backfill in 20 k-row batches)".into(),
        a,
        b,
        note: format!(
            "{batches} batches, slowest {worst:.0} ms, mismatching rows afterwards: {mismatch}"
        ),
    });
    pause().await;
    op(
        &load,
        m,
        "type change, contract (catalog swap, old column to trash)",
        &p.owner,
        ws,
        vec![Change::FinishRetype {
            field: code_f,
            to: Kind::Number,
            new_col,
        }],
        &o,
    )
    .await?;

    op(
        &load,
        m,
        "type change text->numeric directly: ALTER COLUMN TYPE (rewrite)",
        &p.owner,
        ws,
        vec![Change::ChangeTypeDirect {
            field: code2_f,
            to: Kind::Number,
        }],
        &o,
    )
    .await?;

    let (n2_f, _) = f("n2").await?;
    op(
        &load,
        m,
        "trash column (rename, drop NOT NULL / default)",
        &p.owner,
        ws,
        vec![Change::TrashField { field: n2_f }],
        &o,
    )
    .await?;
    op(
        &load,
        m,
        "purge column (DROP COLUMN)",
        &p.owner,
        ws,
        vec![Change::PurgeField { field: n2_f }],
        &o,
    )
    .await?;

    load.stop.store(true, Ordering::Relaxed);
    for t in load.tasks.iter() {
        while !t.is_finished() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    println!(
        "| Operation | Duration | Reads: n / p50 / p99 / max ms | Writes: n / p50 / p99 / max ms | Notes |"
    );
    println!("|---|---|---|---|---|");
    for k in &marks {
        let r = load.window(k.a, k.b, false);
        let w = load.window(k.a, k.b, true);
        let d = k.b - k.a;
        let dur = if d < 1.0 {
            format!("{:.0} ms", d * 1000.0)
        } else {
            format!("{d:.1} s")
        };
        println!(
            "| {} | {dur} | {} / {:.1} / {:.1} / {:.0} | {} / {:.1} / {:.1} / {:.0} | {} |",
            k.name, r.0, r.1, r.2, r.3, w.0, w.1, w.2, w.3, k.note
        );
    }
    let errs = load.errors.lock().unwrap();
    println!(
        "\nload: {} operations, {} errors",
        load.samples.lock().unwrap().len(),
        errs.len()
    );
    for e in errs.iter().take(5) {
        println!("  error: {e}");
    }
    let size: (i64, i64) = sqlx::query_as(crate::q(&format!(
        "SELECT pg_table_size('{table}') / 1048576, pg_indexes_size('{table}') / 1048576"
    )))
    .fetch_one(&p.owner)
    .await?;
    println!("after the run: table {} MB, indexes {} MB", size.0, size.1);
    Ok(())
}

// ---------------------------------------------------------------- catalog

#[allow(dead_code)]
struct Fld {
    id: i64,
    name: String,
    kind: String,
    col: String,
    required: bool,
}

#[allow(dead_code)]
struct Tb {
    id: i64,
    name: String,
    phys: String,
    fields: Vec<Fld>,
}

fn rss_kb() -> i64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1).and_then(|v| v.parse().ok()))
        })
        .unwrap_or(0)
}

async fn load_catalog(pool: &PgPool, ws: Option<i64>) -> Result<HashMap<i64, Vec<Tb>>> {
    let tw = if ws.is_some() {
        "WHERE workspace_id = $1"
    } else {
        "WHERE $1::bigint IS NULL"
    };
    let tables = sqlx::query(crate::q(&format!(
        "SELECT id, workspace_id, internal_name, physical_name FROM meta.tbl {tw}"
    )))
    .bind(ws)
    .fetch_all(pool)
    .await?;
    let fields = sqlx::query(crate::q(&format!("SELECT id, tbl_id, internal_name, kind, physical_column, required FROM meta.field {tw} ORDER BY tbl_id, position"))).bind(ws).fetch_all(pool).await?;
    let mut by_tbl: HashMap<i64, Vec<Fld>> = HashMap::new();
    for f in fields {
        by_tbl.entry(f.get(1)).or_default().push(Fld {
            id: f.get(0),
            name: f.get(2),
            kind: f.get(3),
            col: f.get(4),
            required: f.get(5),
        });
    }
    let mut out: HashMap<i64, Vec<Tb>> = HashMap::new();
    for t in tables {
        let id: i64 = t.get(0);
        out.entry(t.get(1)).or_default().push(Tb {
            id,
            name: t.get(2),
            phys: t.get(3),
            fields: by_tbl.remove(&id).unwrap_or_default(),
        });
    }
    Ok(out)
}

pub async fn catalog(p: &Pools) -> Result<()> {
    load_catalog(&p.app, Some(1)).await?; // warm the connection
    let r0 = rss_kb();
    let mut best = f64::MAX;
    let mut cat = HashMap::new();
    for _ in 0..3 {
        let t = Instant::now();
        cat = load_catalog(&p.app, None).await?;
        best = best.min(t.elapsed().as_secs_f64() * 1000.0);
    }
    let (nt, nf) = cat
        .values()
        .flatten()
        .fold((0, 0), |a, t| (a.0 + 1, a.1 + t.fields.len()));
    println!(
        "full catalog load: {} workspaces, {nt} tables, {nf} fields in {best:.0} ms (best of 3); RSS +{} MB",
        cat.len(),
        (rss_kb() - r0) / 1024
    );
    let ids: Vec<i64> = cat.keys().copied().take(50).collect();
    let mut v = vec![];
    for ws in ids {
        let t = Instant::now();
        load_catalog(&p.app, Some(ws)).await?;
        v.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    v.sort_by(|a, b| a.total_cmp(b));
    println!(
        "lazy load of one workspace (2 queries): p50 {:.2} ms, max {:.2} ms over {} workspaces",
        v[v.len() / 2],
        v[v.len() - 1],
        v.len()
    );
    Ok(())
}

// ---------------------------------------------------------------- dump / restore

async fn counts(owner: &PgPool, ws: i64) -> Result<Vec<(String, i64)>> {
    let tables: Vec<(String, String)> = sqlx::query_as("SELECT internal_name, physical_name FROM meta.tbl WHERE workspace_id = $1 ORDER BY internal_name").bind(ws).fetch_all(owner).await?;
    let mut out = vec![];
    for (name, phys) in tables {
        let n: i64 = sqlx::query_scalar(crate::q(&format!("SELECT count(*) FROM ws_{ws}.{phys}")))
            .fetch_one(owner)
            .await?;
        out.push((name, n));
    }
    Ok(out)
}

/// After a renamed pg_dump restore: copy the catalog rows and regenerate the policies.
async fn adopt(owner: &PgPool, old: i64, new: i64) -> Result<()> {
    let mut tx = owner.begin().await?;
    sqlx::query(
        "WITH nt AS (INSERT INTO meta.tbl (workspace_id, internal_name, label, physical_name) \
                     SELECT $2, internal_name, label, physical_name FROM meta.tbl WHERE workspace_id = $1 \
                     RETURNING id, physical_name), \
              map AS (SELECT o.id AS old_id, nt.id AS new_id FROM meta.tbl o JOIN nt USING (physical_name) \
                      WHERE o.workspace_id = $1) \
         INSERT INTO meta.field (workspace_id, tbl_id, internal_name, label, kind, physical_column, state, \
                                 required, searchable, default_sql, target_tbl_id, unique_state, index_state, position) \
         SELECT $2, m.new_id, f.internal_name, f.label, f.kind, f.physical_column, f.state, f.required, \
                f.searchable, f.default_sql, mt.new_id, f.unique_state, f.index_state, f.position \
         FROM meta.field f JOIN map m ON m.old_id = f.tbl_id LEFT JOIN map mt ON mt.old_id = f.target_tbl_id \
         WHERE f.workspace_id = $1",
    )
    .bind(old)
    .bind(new)
    .execute(&mut *tx)
    .await?;
    let tables: Vec<String> =
        sqlx::query_scalar("SELECT physical_name FROM meta.tbl WHERE workspace_id = $1")
            .bind(new)
            .fetch_all(&mut *tx)
            .await?;
    for t in tables {
        let table = format!("ws_{new}.{t}");
        x(
            &mut tx,
            &format!("DROP POLICY p_base ON {table}; {}", policy_sql(new, &table)),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Restore-as-new without pg_dump: structure from the catalog through the
/// engine, data by binary COPY from table to table.
async fn clone_native(owner: &PgPool, src: i64) -> Result<(i64, f64, f64)> {
    let t0 = Instant::now();
    let new = create_workspace(owner, &format!("clone_of_{src}")).await?;
    let tables = sqlx::query(
        "SELECT t.id, t.internal_name, t.physical_name FROM meta.tbl t WHERE workspace_id = $1 \
         ORDER BY (SELECT count(*) FROM meta.field f WHERE f.tbl_id = t.id AND f.target_tbl_id IS NOT NULL), t.id",
    )
    .bind(src)
    .fetch_all(owner)
    .await?;
    let mut map: HashMap<i64, i64> = HashMap::new();
    let mut jobs = vec![];
    for t in &tables {
        let (id, name, phys): (i64, String, String) = (t.get(0), t.get(1), t.get(2));
        let fields = sqlx::query(
            "SELECT internal_name, kind, physical_column, required, searchable, default_sql, target_tbl_id \
             FROM meta.field WHERE tbl_id = $1 AND state = 'active' ORDER BY position",
        )
        .bind(id)
        .fetch_all(owner)
        .await?;
        let mut specs = vec![];
        let mut src_cols = vec![];
        for f in &fields {
            let target: Option<i64> = f.get(6);
            specs.push(FieldSpec {
                name: f.get(0),
                kind: Kind::parse(f.get::<String, _>(1).as_str()),
                required: f.get(3),
                searchable: f.get(4),
                default_sql: f.get(5),
                target: match target {
                    Some(t) => {
                        Some(*map.get(&t).ok_or_else(|| {
                            anyhow::anyhow!("link cycle not handled in the spike")
                        })?)
                    }
                    None => None,
                },
            });
            src_cols.push(f.get::<String, _>(2));
        }
        let out = apply(
            owner,
            new,
            &[Change::CreateTable {
                name: name.clone(),
                fields: specs,
            }],
            &Opts::default(),
        )
        .await?;
        let new_tbl = out.created[0];
        map.insert(id, new_tbl);
        let dst_phys: String =
            sqlx::query_scalar("SELECT physical_name FROM meta.tbl WHERE id = $1")
                .bind(new_tbl)
                .fetch_one(owner)
                .await?;
        let dst_cols: Vec<String> = sqlx::query_scalar(
            "SELECT physical_column FROM meta.field WHERE tbl_id = $1 ORDER BY position",
        )
        .bind(new_tbl)
        .fetch_all(owner)
        .await?;
        let sys = "id, created_at, created_by, updated_at, updated_by, rev";
        let list = |c: &[String]| {
            if c.is_empty() {
                sys.to_string()
            } else {
                format!("{sys}, {}", c.join(", "))
            }
        };
        jobs.push((
            format!("ws_{src}.{phys}"),
            list(&src_cols),
            format!("ws_{new}.{dst_phys}"),
            list(&dst_cols),
        ));
    }
    let structure = t0.elapsed().as_secs_f64();
    let t1 = Instant::now();
    let mut a = owner.acquire().await?;
    let mut b = owner.acquire().await?;
    for (src_t, src_c, dst_t, dst_c) in jobs {
        {
            let mut out = a
                .copy_out_raw(&format!("COPY {src_t} ({src_c}) TO STDOUT (FORMAT binary)"))
                .await?;
            let mut cin = b
                .copy_in_raw(&format!(
                    "COPY {dst_t} ({dst_c}) FROM STDIN (FORMAT binary)"
                ))
                .await?;
            while let Some(chunk) = out.next().await {
                cin.send(chunk?).await?;
            }
            cin.finish().await?;
        }
        x(&mut b, &format!("SELECT setval(pg_get_serial_sequence('{dst_t}', 'id'), coalesce((SELECT max(id) FROM {dst_t}), 1))")).await?;
    }
    Ok((new, structure, t1.elapsed().as_secs_f64()))
}

pub async fn dump(p: &Pools) -> Result<()> {
    let dir = std::env::var("S1_TMP").unwrap_or_else(|_| {
        std::env::temp_dir()
            .join("s1")
            .to_string_lossy()
            .into_owned()
    });
    std::fs::create_dir_all(&dir)?;
    let (bin, args) = (pg_bin(), conn_args("no50kyear_owner"));
    let which: Vec<String> = std::env::args().skip(2).collect();
    for name in ["many_0", "big"] {
        if !which.is_empty() && !which.iter().any(|w| w == name) {
            continue;
        }
        let ws = ws_by_name(&p.owner, name).await?;
        let before = counts(&p.owner, ws).await?;
        let rows: i64 = before.iter().map(|c| c.1).sum();
        println!(
            "workspace {name} (ws_{ws}): {} tables, {rows} rows",
            before.len()
        );

        let file = format!("{dir}/ws_{ws}.dump");
        let (ok, err, secs) = sh(
            &format!("{bin}/pg_dump {args} -Fc --schema=ws_{ws} --schema=ws_{ws}_v -f {file}"),
            "owner",
        )?;
        if !ok {
            bail!("pg_dump failed: {err}");
        }
        println!(
            "  pg_dump -Fc --schema: {secs:.2} s, {:.1} MB",
            std::fs::metadata(&file)?.len() as f64 / 1048576.0
        );
        std::fs::remove_file(&file)?;

        let new: i64 =
            sqlx::query_scalar("INSERT INTO meta.workspace (name) VALUES ($1) RETURNING id")
                .bind(format!("restore_of_{ws}"))
                .fetch_one(&p.owner)
                .await?;
        let rewrite = format!(
            "perl -pe 'if ($in) {{ $in = 0 if /^\\\\\\.$/ }} else {{ s/\\bws_{ws}(?![0-9])/ws_{new}/g; $in = 1 if /^COPY .* FROM stdin;$/ }}'"
        );
        let (ok, err, secs) = sh(
            &format!(
                "{bin}/pg_dump {args} -Fp --schema=ws_{ws} --schema=ws_{ws}_v | {rewrite} | {bin}/psql {args} -q -v ON_ERROR_STOP=1 >/dev/null"
            ),
            "owner",
        )?;
        if !ok {
            bail!("restore pipeline failed: {err}");
        }
        let t = Instant::now();
        adopt(&p.owner, ws, new).await?;
        let same = counts(&p.owner, new).await? == before;
        println!(
            "  restore as new via pg_dump | rename | psql: {secs:.2} s, catalog copy + policy regeneration {:.0} ms, row counts equal: {same} (ws_{new})",
            t.elapsed().as_secs_f64() * 1000.0
        );

        let (clone, structure, data) = clone_native(&p.owner, ws).await?;
        let same = counts(&p.owner, clone).await? == before;
        println!(
            "  restore as new natively (engine + binary COPY): structure {structure:.2} s, data {data:.2} s, row counts equal: {same} (ws_{clone})"
        );
    }
    Ok(())
}
