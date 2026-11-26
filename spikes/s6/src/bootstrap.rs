//! What `no50kyear init` does in a container: everything from the environment,
//! safe to run on every start and from several containers at once.

use crate::{Config, EXIT_DB_UNREACHABLE, EXIT_DB_VERSION, EXIT_NEEDS_DBA, Fatal};
use argon2::Argon2;
use argon2::password_hash::PasswordHasher;
use sqlx::{Connection, Executor, PgConnection, Row};
use std::time::{Duration, Instant};

const ROLES: [(&str, &str); 3] = [
    // The owner runs DDL and maintenance and must see all rows (ADR 1).
    ("no50kyear_owner", "LOGIN BYPASSRLS"),
    ("no50kyear_app", "LOGIN"),
    ("no50kyear_auth", "LOGIN"),
];
const EXTENSIONS: [&str; 2] = ["pg_trgm", "btree_gist"];
/// Any constant; serialises the bootstrap of containers that start together.
const LOCK: i64 = 0x6e6f35306b;

fn q(sql: String) -> sqlx::AssertSqlSafe<String> {
    sqlx::AssertSqlSafe(sql)
}

fn fatal(code: u8) -> impl Fn(sqlx::Error) -> Fatal {
    move |e| Fatal(code, e.to_string())
}

/// The part that needs a superuser, for the administrator who will not hand
/// one to the container. Passwords are placeholders on purpose.
pub fn sql_for_dba(cfg: &Config) -> String {
    let db = &cfg.db;
    let mut s = String::from("-- Run as a PostgreSQL superuser, then start the container again.\n");
    for (role, attrs) in ROLES {
        s += &format!("CREATE ROLE {role} {attrs} PASSWORD '<password of {role}>';\n");
    }
    s += &format!("CREATE DATABASE {db} OWNER no50kyear_owner;\n\\connect {db}\n");
    for e in EXTENSIONS {
        s += &format!("CREATE EXTENSION IF NOT EXISTS {e};\n");
    }
    s += &format!(
        "REVOKE TEMPORARY ON DATABASE {db} FROM PUBLIC;\nREVOKE CREATE ON SCHEMA public FROM PUBLIC;\n\
         GRANT CONNECT ON DATABASE {db} TO no50kyear_app, no50kyear_auth;\n"
    );
    s
}

/// Waits until the server accepts connections; a wrong password fails at once.
async fn connect(cfg: &Config, user: &str, pw: &str, db: &str) -> Result<PgConnection, Fatal> {
    let start = Instant::now();
    let mut said = false;
    loop {
        match PgConnection::connect_with(&cfg.options(user, pw, db)).await {
            Ok(c) => return Ok(c),
            Err(sqlx::Error::Database(e)) if e.code().as_deref() != Some("57P03") => {
                // 57P03: the server is starting up. Everything else is an answer.
                return Err(Fatal(
                    EXIT_NEEDS_DBA,
                    format!("connecting as {user} to database {db}: {e}"),
                ));
            }
            Err(e) if start.elapsed() > Duration::from_secs(60) => {
                return Err(Fatal(
                    EXIT_DB_UNREACHABLE,
                    format!("no PostgreSQL at {}:{} after 60 s: {e}", cfg.host, cfg.port),
                ));
            }
            Err(_) => {
                if !said {
                    println!("waiting for PostgreSQL at {}:{}", cfg.host, cfg.port);
                    said = true;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
}

async fn check_version(c: &mut PgConnection) -> Result<(), Fatal> {
    let num: String = sqlx::query_scalar("SHOW server_version_num")
        .fetch_one(&mut *c)
        .await
        .map_err(fatal(1))?;
    let name: String = sqlx::query_scalar("SHOW server_version")
        .fetch_one(&mut *c)
        .await
        .map_err(fatal(1))?;
    if num.parse::<u32>().unwrap_or(0) < 180000 {
        return Err(Fatal(
            EXIT_DB_VERSION,
            format!("PostgreSQL {name} found; No50kyear needs PostgreSQL 18 or newer"),
        ));
    }
    Ok(())
}

/// Roles, database, extensions, revokes. Statements that cannot take bind
/// parameters get their literals quoted by the server (format %L / %I).
async fn as_superuser(cfg: &Config, user: &str, pw: &str) -> Result<(), Fatal> {
    let mut c = connect(cfg, user, pw, "postgres").await?;
    check_version(&mut c).await?;
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(LOCK)
        .execute(&mut c)
        .await
        .map_err(fatal(1))?;
    for ((role, attrs), pw) in ROLES.iter().zip([&cfg.owner_pw, &cfg.app_pw, &cfg.auth_pw]) {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT FROM pg_roles WHERE rolname = $1)")
                .bind(role)
                .fetch_one(&mut c)
                .await
                .map_err(fatal(1))?;
        let verb = if exists { "ALTER" } else { "CREATE" };
        // Also on later starts: a changed secret changes the role's password.
        let stmt: String =
            sqlx::query_scalar("SELECT format('%s ROLE %I %s PASSWORD %L', $1, $2, $3, $4)")
                .bind(verb)
                .bind(role)
                .bind(attrs)
                .bind(pw)
                .fetch_one(&mut c)
                .await
                .map_err(fatal(1))?;
        c.execute(q(stmt)).await.map_err(fatal(1))?;
        if !exists {
            println!("created role {role}");
        }
    }
    let has_db: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT FROM pg_database WHERE datname = $1)")
            .bind(&cfg.db)
            .fetch_one(&mut c)
            .await
            .map_err(fatal(1))?;
    if !has_db {
        let stmt: String =
            sqlx::query_scalar("SELECT format('CREATE DATABASE %I OWNER no50kyear_owner', $1)")
                .bind(&cfg.db)
                .fetch_one(&mut c)
                .await
                .map_err(fatal(1))?;
        c.execute(q(stmt)).await.map_err(fatal(1))?;
        println!("created database {}", cfg.db);
    }
    let mut d = connect(cfg, user, pw, &cfg.db).await?;
    for e in EXTENSIONS {
        d.execute(q(format!("CREATE EXTENSION IF NOT EXISTS {e}")))
            .await
            .map_err(fatal(1))?;
    }
    let stmt: String = sqlx::query_scalar(
        "SELECT format('REVOKE TEMPORARY ON DATABASE %1$I FROM PUBLIC; \
                        GRANT CONNECT ON DATABASE %1$I TO no50kyear_app, no50kyear_auth', $1)",
    )
    .bind(&cfg.db)
    .fetch_one(&mut d)
    .await
    .map_err(fatal(1))?;
    d.execute(q(stmt)).await.map_err(fatal(1))?;
    d.execute("REVOKE CREATE ON SCHEMA public FROM PUBLIC")
        .await
        .map_err(fatal(1))?;
    sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(LOCK)
        .execute(&mut c)
        .await
        .map_err(fatal(1))?;
    Ok(())
}

/// Stand-in for the migrations: catalog objects, owned by no50kyear_owner.
const SCHEMA: &str = "
CREATE SCHEMA IF NOT EXISTS meta;
CREATE TABLE IF NOT EXISTS meta.install (version int PRIMARY KEY, installed_at timestamptz NOT NULL DEFAULT now());
CREATE TABLE IF NOT EXISTS meta.usr (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), email text NOT NULL UNIQUE,
                                     password_hash text NOT NULL, is_admin boolean NOT NULL DEFAULT false);
CREATE OR REPLACE FUNCTION meta.user_count() RETURNS bigint LANGUAGE sql STABLE SECURITY DEFINER
  SET search_path = pg_catalog, pg_temp AS 'SELECT count(*) FROM meta.usr';
REVOKE ALL ON SCHEMA meta FROM PUBLIC;
GRANT USAGE ON SCHEMA meta TO no50kyear_app, no50kyear_auth;
GRANT SELECT ON meta.install TO no50kyear_app, no50kyear_auth;
GRANT SELECT, INSERT, UPDATE, DELETE ON meta.usr TO no50kyear_auth;
REVOKE ALL ON FUNCTION meta.user_count() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION meta.user_count() TO no50kyear_app;
INSERT INTO meta.install (version) VALUES (1) ON CONFLICT DO NOTHING;
";

async fn as_owner(cfg: &Config) -> Result<(), Fatal> {
    let mut c = match connect(cfg, "no50kyear_owner", &cfg.owner_pw, &cfg.db).await {
        Ok(c) => c,
        Err(Fatal(EXIT_NEEDS_DBA, msg)) if cfg.superuser.is_none() => {
            return Err(Fatal(
                EXIT_NEEDS_DBA,
                format!(
                    "{msg}\nNo superuser is configured (NO50KYEAR_DB_SUPERUSER), so the roles and the database must \
                     exist already. A database administrator has to run:\n\n{}",
                    sql_for_dba(cfg)
                ),
            ));
        }
        Err(e) => return Err(e),
    };
    check_version(&mut c).await?;
    // What the owner cannot do itself must be there; say exactly what is missing.
    let mut missing = vec![];
    for e in EXTENSIONS {
        let ok: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT FROM pg_extension WHERE extname = $1)")
                .bind(e)
                .fetch_one(&mut c)
                .await
                .map_err(fatal(1))?;
        if !ok {
            missing.push(format!("CREATE EXTENSION {e};"));
        }
    }
    let row = sqlx::query(
        "SELECT (SELECT rolbypassrls FROM pg_roles WHERE rolname = 'no50kyear_owner'), \
                has_database_privilege('public', current_database(), 'TEMPORARY'), \
                (SELECT count(*) FROM pg_roles WHERE rolname IN ('no50kyear_app', 'no50kyear_auth'))",
    )
    .fetch_one(&mut c)
    .await
    .map_err(fatal(1))?;
    if !row.get::<bool, _>(0) {
        missing.push("ALTER ROLE no50kyear_owner BYPASSRLS;".into());
    }
    if row.get::<bool, _>(1) {
        missing.push(format!(
            "REVOKE TEMPORARY ON DATABASE {} FROM PUBLIC;",
            cfg.db
        ));
    }
    if row.get::<i64, _>(2) != 2 {
        missing.push("-- roles no50kyear_app and no50kyear_auth".into());
    }
    if !missing.is_empty() {
        return Err(Fatal(
            EXIT_NEEDS_DBA,
            format!(
                "the database is not fully prepared. A superuser has to run:\n{}",
                missing.join("\n")
            ),
        ));
    }

    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(LOCK)
        .execute(&mut c)
        .await
        .map_err(fatal(1))?;
    c.execute(SCHEMA).await.map_err(fatal(1))?;
    if let Some((email, pw)) = &cfg.admin {
        let none: bool = sqlx::query_scalar("SELECT NOT EXISTS (SELECT FROM meta.usr)")
            .fetch_one(&mut c)
            .await
            .map_err(fatal(1))?;
        if none {
            let hash = Argon2::default()
                .hash_password(pw.as_bytes())
                .map_err(|e| Fatal(1, e.to_string()))?
                .to_string();
            sqlx::query(
                "INSERT INTO meta.usr (email, password_hash, is_admin) VALUES ($1, $2, true)",
            )
            .bind(email)
            .bind(hash)
            .execute(&mut c)
            .await
            .map_err(fatal(1))?;
            println!("created the first administrator {email}");
        }
    }
    sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(LOCK)
        .execute(&mut c)
        .await
        .map_err(fatal(1))?;
    Ok(())
}

pub async fn run(cfg: &Config) -> Result<(), Fatal> {
    let t = Instant::now();
    if let Some((user, pw)) = &cfg.superuser {
        as_superuser(cfg, user, pw).await?;
    }
    as_owner(cfg).await?;
    // The two other logins must work before the server starts.
    for (role, pw) in [("no50kyear_app", &cfg.app_pw), ("no50kyear_auth", &cfg.auth_pw)] {
        connect(cfg, role, pw, &cfg.db).await?;
    }
    println!("bootstrap done in {} ms", t.elapsed().as_millis());
    Ok(())
}
