//! Data generators: one big table, many small workspaces, history partitions.

use crate::Pools;
use crate::engine::{Change, FieldSpec, Kind, Opts, apply, create_workspace, x};
use anyhow::Result;
use sqlx::{PgPool, Row};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Instant;
use tokio::sync::Mutex;

pub async fn ws_by_name(pool: &PgPool, name: &str) -> Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT id FROM meta.workspace WHERE name = $1 ORDER BY id LIMIT 1")
            .bind(name)
            .fetch_one(pool)
            .await?,
    )
}

/// (tbl id, qualified physical table name)
pub async fn tbl(pool: &PgPool, ws: i64, name: &str) -> Result<(i64, String)> {
    let r = sqlx::query(
        "SELECT id, physical_name FROM meta.tbl WHERE workspace_id = $1 AND internal_name = $2",
    )
    .bind(ws)
    .bind(name)
    .fetch_one(pool)
    .await?;
    Ok((r.get(0), format!("ws_{ws}.{}", r.get::<String, _>(1))))
}

/// (field id, physical column)
pub async fn field(pool: &PgPool, tbl: i64, name: &str) -> Result<(i64, String)> {
    let r = sqlx::query(
        "SELECT id, physical_column FROM meta.field \
         WHERE tbl_id = $1 AND internal_name = $2 AND state = 'active'",
    )
    .bind(tbl)
    .bind(name)
    .fetch_one(pool)
    .await?;
    Ok((r.get(0), r.get(1)))
}

pub async fn big(p: &Pools, rows: i64) -> Result<()> {
    let o = Opts::default();
    let ws = create_workspace(&p.owner, "big").await?;
    let out = apply(
        &p.owner,
        ws,
        &[Change::CreateTable {
            name: "cat".into(),
            fields: vec![FieldSpec::new("name", Kind::Text).searchable()],
        }],
        &o,
    )
    .await?;
    let cat = out.created[0];
    apply(
        &p.owner,
        ws,
        &[Change::CreateTable {
            name: "items".into(),
            fields: vec![
                FieldSpec::new("name", Kind::Text).searchable(),
                FieldSpec::new("qty", Kind::Number),
                FieldSpec::new("day", Kind::Date),
                FieldSpec::new("flag", Kind::Bool),
                FieldSpec::new("code", Kind::Text),
                FieldSpec::new("code2", Kind::Text),
                FieldSpec::link("cat", cat),
            ],
        }],
        &o,
    )
    .await?;
    let (cat_id, cat_t) = tbl(&p.owner, ws, "cat").await?;
    let (items_id, items_t) = tbl(&p.owner, ws, "items").await?;
    let c_name = field(&p.owner, cat_id, "name").await?.1;
    sqlx::raw_sql(crate::q(&format!(
        "INSERT INTO {cat_t} ({c_name}) SELECT 'category ' || g FROM generate_series(1, 1000) g"
    )))
    .execute(&p.owner)
    .await?;
    let mut cols = vec![];
    for n in ["name", "qty", "day", "flag", "code", "code2", "cat"] {
        cols.push(field(&p.owner, items_id, n).await?.1);
    }
    let t0 = Instant::now();
    let chunk = 500_000;
    let next = Arc::new(AtomicI64::new(1));
    let mut tasks = vec![];
    for _ in 0..4 {
        let (pool, next, items_t, cols) = (
            p.owner.clone(),
            next.clone(),
            items_t.clone(),
            cols.join(", "),
        );
        tasks.push(tokio::spawn(async move {
            loop {
                let a = next.fetch_add(chunk, Ordering::SeqCst);
                if a > rows {
                    break;
                }
                let b = (a + chunk - 1).min(rows);
                sqlx::raw_sql(crate::q(&format!(
                    "INSERT INTO {items_t} ({cols}) \
                     SELECT 'item ' || md5(g::text), (g % 1000)::numeric / 10, \
                            date '2020-01-01' + (g % 2000)::int, g % 2 = 0, \
                            (g % 100000)::text, (g % 100000)::text, 1 + g % 1000 \
                     FROM generate_series({a}::bigint, {b}::bigint) g"
                )))
                .execute(&pool)
                .await?;
            }
            anyhow::Ok(())
        }));
    }
    for t in tasks {
        t.await??;
    }
    let load = t0.elapsed().as_secs_f64();
    let t1 = Instant::now();
    sqlx::raw_sql(crate::q(&format!("VACUUM (ANALYZE) {items_t}")))
        .execute(&p.owner)
        .await?;
    let size: (i64, i64) = sqlx::query_as(crate::q(&format!(
        "SELECT pg_table_size('{items_t}') / 1048576, pg_indexes_size('{items_t}') / 1048576"
    )))
    .fetch_one(&p.owner)
    .await?;
    println!(
        "gen-big: ws_{ws}, {rows} rows loaded in {load:.1} s (4 parallel inserts, indexes in place), \
         vacuum analyze {:.1} s, table {} MB, indexes {} MB",
        t1.elapsed().as_secs_f64(),
        size.0,
        size.1
    );
    Ok(())
}

fn small_fields() -> Vec<FieldSpec> {
    vec![
        FieldSpec::new("name", Kind::Text).searchable(),
        FieldSpec::new("note", Kind::Text),
        FieldSpec::new("ref", Kind::Text),
        FieldSpec::new("amount", Kind::Number),
        FieldSpec::new("count", Kind::Number),
        FieldSpec::new("day", Kind::Date),
        FieldSpec::new("done", Kind::Bool),
        FieldSpec::new("extra", Kind::Text),
    ]
}

pub async fn many(p: &Pools, n_ws: i64, n_tables: i64) -> Result<()> {
    let t0 = Instant::now();
    let next = Arc::new(AtomicI64::new(0));
    let times = Arc::new(Mutex::new(Vec::<f64>::new()));
    let mut tasks = vec![];
    for _ in 0..6 {
        let (owner, next, times) = (p.owner.clone(), next.clone(), times.clone());
        tasks.push(tokio::spawn(async move {
            let o = Opts::default();
            loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                if i >= n_ws {
                    break;
                }
                let ws = create_workspace(&owner, &format!("many_{i}")).await?;
                let mut local = vec![];
                for t in 0..n_tables {
                    let s = Instant::now();
                    apply(
                        &owner,
                        ws,
                        &[Change::CreateTable {
                            name: format!("table_{t}"),
                            fields: small_fields(),
                        }],
                        &o,
                    )
                    .await?;
                    local.push(s.elapsed().as_secs_f64() * 1000.0);
                }
                times.lock().await.extend(local);
            }
            anyhow::Ok(())
        }));
    }
    for t in tasks {
        t.await??;
    }
    let mut v = times.lock().await.clone();
    v.sort_by(|a, b| a.total_cmp(b));
    println!(
        "gen-many: {n_ws} workspaces x {n_tables} tables in {:.1} s (6 parallel); \
         create table through the engine: p50 {:.1} ms, p99 {:.1} ms, max {:.1} ms",
        t0.elapsed().as_secs_f64(),
        v[v.len() / 2],
        v[v.len() * 99 / 100],
        v[v.len() - 1]
    );
    // One sample workspace gets data for the dump / restore measurements.
    let ws = ws_by_name(&p.owner, "many_0").await?;
    for t in 0..n_tables {
        let (id, table) = tbl(&p.owner, ws, &format!("table_{t}")).await?;
        let name = field(&p.owner, id, "name").await?.1;
        let amount = field(&p.owner, id, "amount").await?.1;
        sqlx::raw_sql(crate::q(&format!(
            "INSERT INTO {table} ({name}, {amount}) \
             SELECT 'row ' || g, g FROM generate_series(1, 1000) g"
        )))
        .execute(&p.owner)
        .await?;
    }
    println!("gen-many: sample workspace ws_{ws} filled with 1000 rows per table");
    Ok(())
}

/// One partitioned history table per workspace with `months` monthly partitions (Q10).
pub async fn history(p: &Pools, months: i64) -> Result<()> {
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM meta.workspace ORDER BY id")
        .fetch_all(&p.owner)
        .await?;
    let t0 = Instant::now();
    let ids = Arc::new(ids);
    let next = Arc::new(AtomicI64::new(0));
    let mut tasks = vec![];
    for _ in 0..6 {
        let (owner, ids, next) = (p.owner.clone(), ids.clone(), next.clone());
        tasks.push(tokio::spawn(async move {
            let mut conn = owner.acquire().await?;
            loop {
                let i = next.fetch_add(1, Ordering::SeqCst) as usize;
                let Some(ws) = ids.get(i) else { break };
                let mut sql = format!(
                    "CREATE TABLE IF NOT EXISTS ws_{ws}.history (\
                       seq bigint GENERATED ALWAYS AS IDENTITY, tbl bigint NOT NULL, \
                       rec_id bigint NOT NULL, op \"char\" NOT NULL, \
                       at timestamptz NOT NULL DEFAULT now(), by uuid, diff jsonb, \
                       PRIMARY KEY (seq, at)) PARTITION BY RANGE (at);"
                );
                for m in 0..months {
                    sql.push_str(&format!(
                        "CREATE TABLE IF NOT EXISTS ws_{ws}.history_m{m} PARTITION OF ws_{ws}.history \
                         FOR VALUES FROM (date '2026-01-01' + interval '{m} month') \
                         TO (date '2026-01-01' + interval '{} month');",
                        m + 1
                    ));
                }
                x(&mut conn, &sql).await?;
            }
            anyhow::Ok(())
        }));
    }
    for t in tasks {
        t.await??;
    }
    println!(
        "gen-history: {} workspaces x {months} monthly partitions in {:.1} s",
        ids.len(),
        t0.elapsed().as_secs_f64()
    );
    Ok(())
}
