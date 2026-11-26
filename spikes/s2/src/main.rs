//! Spike S2 — expression AST to RLS. Throwaway code.
//!
//! s2 setup | vectors [random-count] | security | gen [rows] | bench

mod ast;
mod bench;
mod security;
mod vectors;

use anyhow::{Result, bail};
use ast::{Compiler, Expr, LinkStrategy, Schema};
use sqlx::postgres::PgPoolOptions;
use sqlx::{PgConnection, PgPool};

pub const DB: &str = "no50kyear_s2";

/// All SQL in this spike is assembled from the spike's own schema and from
/// literals that went through the compiler's quoting.
pub fn q(sql: impl AsRef<str>) -> sqlx::AssertSqlSafe<String> {
    sqlx::AssertSqlSafe(sql.as_ref().to_string())
}

pub fn host() -> String {
    std::env::var("S2_PG").unwrap_or_else(|_| "127.0.0.1:5440".into())
}

pub async fn pool(user: &str, pass: &str, db: &str, n: u32) -> Result<PgPool> {
    Ok(PgPoolOptions::new()
        .max_connections(n)
        .connect(&format!("postgres://{user}:{pass}@{}/{db}", host()))
        .await?)
}

pub struct Pools {
    pub owner: PgPool,
    pub app: PgPool,
}

pub async fn pools() -> Result<Pools> {
    Ok(Pools {
        owner: pool("no50kyear_owner", "owner", DB, 8).await?,
        app: pool("no50kyear_app", "app", DB, 8).await?,
    })
}

pub fn uid(n: u64) -> String {
    format!("00000000-0000-4000-8000-{n:012x}")
}

pub struct Session<'a> {
    pub ws: &'a str,
    pub user: &'a str,
    pub roles: &'a str,
}

pub const TODAY: &str = "2026-11-20";

/// What the request extractor would do at the start of every transaction.
pub async fn set_ctx(conn: &mut PgConnection, s: &Session<'_>) -> Result<()> {
    sqlx::query(
        "SELECT set_config('no50kyear.ws', $1, true), set_config('no50kyear.user_id', $2, true), \
                set_config('no50kyear.roles', $3, true), set_config('no50kyear.today', $4, true)",
    )
    .bind(s.ws)
    .bind(s.user)
    .bind(s.roles)
    .bind(TODAY)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub struct Rules {
    pub read_roles: Vec<&'static str>,
    pub write_roles: Vec<&'static str>,
    pub read: Expr,
    pub create: Expr,
    pub edit: Expr,
    pub delete: Expr,
}

fn roles(r: &[&str]) -> Expr {
    Expr::HasRole {
        roles: r.iter().map(|s| s.to_string()).collect(),
    }
}

/// The four policies of one table. Every policy starts with the workspace
/// check; workspace admins pass without the condition.
pub fn policies(
    schema: &Schema,
    table: &str,
    ws: i64,
    r: &Rules,
    strategy: LinkStrategy,
) -> Result<Vec<String>> {
    let c = Compiler { schema, strategy };
    let t = &schema[table].sql_name;
    let ws_ok = format!(
        "{} = '{ws}'",
        ast::once("current_setting('no50kyear.ws', true)")
    );
    let admin = c.predicate(&roles(&["admin"]), table)?;
    let guard = |role_list: &[&str], cond: &Expr| -> Result<String> {
        Ok(format!(
            "{ws_ok} AND ({admin} OR ({} AND {}))",
            c.predicate(&roles(role_list), table)?,
            c.predicate(cond, table)?
        ))
    };
    let read = guard(&r.read_roles, &r.read)?;
    Ok(vec![
        format!("CREATE POLICY p_select ON {t} FOR SELECT TO no50kyear_app USING ({read})"),
        format!(
            "CREATE POLICY p_insert ON {t} FOR INSERT TO no50kyear_app WITH CHECK ({})",
            guard(&r.write_roles, &r.create)?
        ),
        // USING: which existing rows may be edited. WITH CHECK: the new row must
        // still be readable by a writer; the edit condition is not re-applied.
        format!(
            "CREATE POLICY p_update ON {t} FOR UPDATE TO no50kyear_app USING ({}) WITH CHECK ({})",
            guard(&r.write_roles, &r.edit)?,
            guard(&r.write_roles, &r.read)?
        ),
        format!(
            "CREATE POLICY p_delete ON {t} FOR DELETE TO no50kyear_app USING ({})",
            guard(&r.write_roles, &r.delete)?
        ),
    ])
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
        "DO $$ BEGIN \
           IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'no50kyear_owner') THEN \
             CREATE ROLE no50kyear_owner LOGIN PASSWORD 'owner' BYPASSRLS; END IF; \
           IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'no50kyear_app') THEN \
             CREATE ROLE no50kyear_app LOGIN PASSWORD 'app'; END IF; END $$"
            .to_string(),
        format!("CREATE DATABASE {DB} OWNER no50kyear_owner"),
        // Finding of this spike: PUBLIC may create temporary objects by default.
        format!("REVOKE TEMPORARY ON DATABASE {DB} FROM PUBLIC"),
    ] {
        exec(&admin, &sql).await?;
    }
    let admin_db = pool("postgres", "no50kyear", DB, 1).await?;
    exec(&admin_db, "REVOKE CREATE ON SCHEMA public FROM PUBLIC").await?;
    println!("setup done: database {DB}");
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let num = |i: usize, d: u64| args.get(i).and_then(|s| s.parse().ok()).unwrap_or(d);
    match args.first().map(String::as_str) {
        Some("setup") => setup().await,
        Some("vectors") => vectors::run(&pools().await?, num(1, 5000)).await,
        Some("security") => security::run(&pools().await?).await,
        Some("gen") => bench::generate(&pools().await?, num(1, 10_000_000)).await,
        Some("bench") => bench::run(&pools().await?).await,
        _ => bail!("usage: see the top of main.rs"),
    }
}
