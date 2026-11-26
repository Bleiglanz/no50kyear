//! Design package D1. Throwaway code.
//!
//! d1 setup | vectors [random-count] [broken] | session | recursion

mod ast;
mod recursion;
mod session;
mod vectors;

use anyhow::{Result, bail};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

pub const DB: &str = "no50kyear_d1";
/// The 10 M-row table of S2, reused for the session measurements.
pub const S2_DB: &str = "no50kyear_s2";

pub fn q(sql: impl AsRef<str>) -> sqlx::AssertSqlSafe<String> {
    sqlx::AssertSqlSafe(sql.as_ref().to_string())
}

pub async fn pool(user: &str, pass: &str, db: &str, n: u32) -> Result<PgPool> {
    let host = std::env::var("D1_PG").unwrap_or_else(|_| "127.0.0.1:5440".into());
    Ok(PgPoolOptions::new()
        .max_connections(n)
        .connect(&format!("postgres://{user}:{pass}@{host}/{db}"))
        .await?)
}

pub struct Pools {
    pub owner: PgPool,
    pub app: PgPool,
}

pub async fn pools(db: &str) -> Result<Pools> {
    Ok(Pools {
        owner: pool("no50kyear_owner", "owner", db, 4).await?,
        app: pool("no50kyear_app", "app", db, 4).await?,
    })
}

pub fn uid(n: u64) -> String {
    format!("00000000-0000-4000-8000-{n:012x}")
}

pub async fn exec(p: &PgPool, sql: &str) -> Result<u64> {
    Ok(sqlx::raw_sql(q(sql))
        .execute(p)
        .await
        .map_err(|e| anyhow::anyhow!("{e}: {sql}"))?
        .rows_affected())
}

async fn setup() -> Result<()> {
    let admin = pool("postgres", "no50kyear", "postgres", 1).await?;
    for sql in [
        format!("DROP DATABASE IF EXISTS {DB} WITH (FORCE)"),
        format!("CREATE DATABASE {DB} OWNER no50kyear_owner"),
        format!("REVOKE TEMPORARY ON DATABASE {DB} FROM PUBLIC"),
    ] {
        exec(&admin, &sql).await?;
    }
    exec(
        &pool("postgres", "no50kyear", DB, 1).await?,
        "REVOKE CREATE ON SCHEMA public FROM PUBLIC",
    )
    .await?;
    println!("setup done: database {DB}");
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("setup") => setup().await,
        Some("vectors") => {
            let n = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(5000);
            vectors::run(
                &pools(DB).await?,
                n,
                args.get(2).is_some_and(|a| a == "broken"),
            )
            .await
        }
        Some("session") => session::run().await,
        Some("recursion") => recursion::run(&pools(DB).await?).await,
        _ => bail!("usage: see the top of main.rs"),
    }
}
