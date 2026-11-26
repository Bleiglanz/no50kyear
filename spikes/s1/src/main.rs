//! Spike S1 — catalog and DDL round trip. Throwaway code.
//!
//! s1 setup | probe | atomic | gen-big [rows] | gen-many [ws] [tables]
//!    | gen-history <months> | bench-ddl | bench-catalog | bench-dump | stats

mod bench;
mod checks;
mod engine;
mod generate;

use anyhow::{Result, bail};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

pub const DB: &str = "no50kyear_s1";

/// All SQL in this spike is assembled from catalog values and constants.
pub fn q(sql: impl AsRef<str>) -> sqlx::AssertSqlSafe<String> {
    sqlx::AssertSqlSafe(sql.as_ref().to_string())
}

pub fn host() -> String {
    std::env::var("S1_PG").unwrap_or_else(|_| "127.0.0.1:5440".into())
}

pub fn url(user: &str, pass: &str, db: &str) -> String {
    format!("postgres://{user}:{pass}@{}/{db}", host())
}

pub struct Pools {
    pub owner: PgPool,
    pub app: PgPool,
}

pub async fn pool(user: &str, pass: &str, db: &str, n: u32) -> Result<PgPool> {
    Ok(PgPoolOptions::new()
        .max_connections(n)
        .connect(&url(user, pass, db))
        .await?)
}

pub async fn pools() -> Result<Pools> {
    Ok(Pools {
        owner: pool("no50kyear_owner", "owner", DB, 12).await?,
        app: pool("no50kyear_app", "app", DB, 16).await?,
    })
}

const META: &str = r#"
CREATE SCHEMA meta;
CREATE SEQUENCE meta.phys_seq;
CREATE TABLE meta.workspace (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  name text NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now());
CREATE TABLE meta.tbl (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id bigint NOT NULL REFERENCES meta.workspace ON DELETE CASCADE,
  internal_name text NOT NULL,
  label text NOT NULL,
  physical_name text NOT NULL,
  UNIQUE (workspace_id, internal_name),
  UNIQUE (workspace_id, physical_name));
CREATE TABLE meta.field (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id bigint NOT NULL REFERENCES meta.workspace ON DELETE CASCADE,
  tbl_id bigint NOT NULL REFERENCES meta.tbl ON DELETE CASCADE,
  internal_name text NOT NULL,
  label text NOT NULL,
  kind text NOT NULL,
  physical_column text NOT NULL,
  state text NOT NULL DEFAULT 'active',
  required boolean NOT NULL DEFAULT false,
  searchable boolean NOT NULL DEFAULT false,
  default_sql text,
  target_tbl_id bigint REFERENCES meta.tbl,
  unique_state text,
  index_state text,
  position int NOT NULL,
  UNIQUE (tbl_id, physical_column));
CREATE UNIQUE INDEX field_name ON meta.field (tbl_id, internal_name) WHERE state = 'active';
CREATE INDEX field_ws ON meta.field (workspace_id);
CREATE TABLE meta.structure_migration (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  workspace_id bigint NOT NULL,
  at timestamptz NOT NULL DEFAULT now(),
  actor text NOT NULL,
  statements jsonb NOT NULL,
  post_statements jsonb NOT NULL,
  before jsonb NOT NULL,
  after jsonb NOT NULL,
  status text NOT NULL);
GRANT USAGE ON SCHEMA meta TO no50kyear_app;
GRANT SELECT ON ALL TABLES IN SCHEMA meta TO no50kyear_app;
"#;

async fn setup() -> Result<()> {
    let admin = pool("postgres", "no50kyear", "postgres", 1).await?;
    for sql in [
        format!("DROP DATABASE IF EXISTS {DB} WITH (FORCE)"),
        "DO $$ BEGIN \
           IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'no50kyear_owner') THEN \
             CREATE ROLE no50kyear_owner LOGIN PASSWORD 'owner' BYPASSRLS; END IF; \
           IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'no50kyear_app') THEN \
             CREATE ROLE no50kyear_app LOGIN PASSWORD 'app'; END IF; END $$"
            .to_string(),
        "ALTER ROLE no50kyear_owner BYPASSRLS".to_string(),
        format!("CREATE DATABASE {DB} OWNER no50kyear_owner"),
    ] {
        sqlx::raw_sql(crate::q(&sql)).execute(&admin).await?;
    }
    let admin_db = pool("postgres", "no50kyear", DB, 1).await?;
    sqlx::raw_sql("CREATE EXTENSION pg_trgm; CREATE EXTENSION btree_gist; REVOKE CREATE ON SCHEMA public FROM PUBLIC")
        .execute(&admin_db)
        .await?;
    let owner = pool("no50kyear_owner", "owner", DB, 1).await?;
    sqlx::raw_sql(crate::q(META)).execute(&owner).await?;
    println!("setup done: database {DB}, roles no50kyear_owner / no50kyear_app, schema meta");
    Ok(())
}

async fn stats() -> Result<()> {
    let p = pools().await?;
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT 'pg_class rows', count(*) FROM pg_class \
         UNION ALL SELECT 'pg_attribute rows', count(*) FROM pg_attribute \
         UNION ALL SELECT 'schemas', count(*) FROM pg_namespace WHERE nspname ~ '^ws_[0-9]+$' \
         UNION ALL SELECT 'meta.tbl', count(*) FROM meta.tbl \
         UNION ALL SELECT 'meta.field', count(*) FROM meta.field \
         UNION ALL SELECT 'database size MB', pg_database_size(current_database()) / 1048576 \
         UNION ALL SELECT 'pg_class size MB', pg_total_relation_size('pg_class') / 1048576 \
         UNION ALL SELECT 'pg_attribute size MB', pg_total_relation_size('pg_attribute') / 1048576",
    )
    .fetch_all(&p.owner)
    .await?;
    for (k, v) in rows {
        println!("{k}: {v}");
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let num = |i: usize, d: i64| args.get(i).and_then(|s| s.parse().ok()).unwrap_or(d);
    match args.first().map(String::as_str) {
        Some("setup") => setup().await,
        Some("probe") => checks::probe(&pools().await?).await,
        Some("atomic") => checks::atomic(&pools().await?).await,
        Some("gen-big") => generate::big(&pools().await?, num(1, 10_000_000)).await,
        Some("gen-many") => generate::many(&pools().await?, num(1, 500), num(2, 30)).await,
        Some("gen-history") => generate::history(&pools().await?, num(1, 12)).await,
        Some("bench-ddl") => bench::ddl(&pools().await?).await,
        Some("bench-catalog") => bench::catalog(&pools().await?).await,
        Some("bench-dump") => bench::dump(&pools().await?).await,
        Some("stats") => stats().await,
        _ => bail!("usage: see the top of main.rs"),
    }
}
