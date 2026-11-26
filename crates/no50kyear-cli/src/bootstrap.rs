// SPDX-License-Identifier: MIT OR Apache-2.0

//! What `no50kyear init` does (ADR 5 §3): everything from the configuration,
//! safe to run on every start and from several processes at once.
//!
//! 1. Wait up to 60 s for the server; a refused login ends at once.
//! 2. Refuse a server older than PostgreSQL 18 before changing anything.
//! 3. With a superuser: roles, database, extensions, revokes.
//! 4. As `no50kyear_owner`: check what only a superuser can provide and name
//!    every missing statement.
//! 5. Migrations, then the first administrator while there is no user.
//! 6. Check that `no50kyear_app` and `no50kyear_auth` can log in.

use crate::{EXIT_DB_UNREACHABLE, EXIT_DB_VERSION, EXIT_NEEDS_DBA, Failure};
use no50kyear_catalog::Db;
use no50kyear_catalog::migrate::{self, MIGRATIONS};
use no50kyear_core::config::{Config, Database};
use sqlx::{ConnectOptions, Executor, PgConnection, Row};
use std::time::{Duration, Instant};

const ROLES: [(&str, &str); 3] = [
    // The owner runs DDL and maintenance and must see all rows (ADR 1).
    ("no50kyear_owner", "LOGIN BYPASSRLS"),
    ("no50kyear_app", "LOGIN"),
    ("no50kyear_auth", "LOGIN"),
];
const EXTENSIONS: [&str; 2] = ["pg_trgm", "btree_gist"];
/// Serialises the superuser part of processes that start together.
const LOCK: i64 = 0x6e6f_3530_6b5f_6273; // "no50k_bs"
/// How long the server is waited for.
const WAIT: Duration = Duration::from_secs(60);

fn broken(e: sqlx::Error) -> Failure {
    Failure(1, e.to_string())
}

/// The part that needs a superuser, for the administrator who will not hand
/// one to No50kyear. Passwords are placeholders on purpose.
pub fn sql_for_dba(db: &Database) -> String {
    // The database name goes into the text as an identifier.
    let name = format!("\"{}\"", db.name.replace('"', "\"\""));
    let mut s =
        String::from("-- Run as a PostgreSQL superuser, then run `no50kyear init` again.\n");
    for (role, attrs) in ROLES {
        s += &format!("CREATE ROLE {role} {attrs} PASSWORD '<password of {role}>';\n");
    }
    s += &format!("CREATE DATABASE {name} OWNER no50kyear_owner;\n\\connect {name}\n");
    for e in EXTENSIONS {
        s += &format!("CREATE EXTENSION IF NOT EXISTS {e};\n");
    }
    s += &format!(
        "REVOKE TEMPORARY ON DATABASE {name} FROM PUBLIC;\nREVOKE CREATE ON SCHEMA public FROM PUBLIC;\n\
         GRANT CONNECT ON DATABASE {name} TO no50kyear_app, no50kyear_auth;\n"
    );
    s
}

/// Waits until the server accepts connections; a refused login fails at once.
async fn connect(
    db: &Database,
    user: &str,
    password: &str,
    database: &str,
    wait: Duration,
) -> Result<PgConnection, Failure> {
    let options = no50kyear_catalog::db::options(db, user, password).database(database);
    let start = Instant::now();
    let mut said = false;
    loop {
        match options.connect().await {
            Ok(c) => return Ok(c),
            // 57P03: the server is starting up. Everything else it says is an answer.
            Err(sqlx::Error::Database(e)) if e.code().as_deref() != Some("57P03") => {
                return Err(Failure(
                    EXIT_NEEDS_DBA,
                    format!(
                        "connecting as {user} to database {database}: {}",
                        e.message()
                    ),
                ));
            }
            Err(e) if start.elapsed() >= wait => {
                return Err(Failure(
                    EXIT_DB_UNREACHABLE,
                    format!(
                        "no PostgreSQL at {}:{} after {} s: {e}",
                        db.host,
                        db.port,
                        wait.as_secs()
                    ),
                ));
            }
            Err(_) => {
                if !said {
                    println!("waiting for PostgreSQL at {}:{}", db.host, db.port);
                    said = true;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
}

async fn check_version(c: &mut PgConnection) -> Result<(), Failure> {
    let num: String = sqlx::query_scalar("SHOW server_version_num")
        .fetch_one(&mut *c)
        .await
        .map_err(broken)?;
    let name: String = sqlx::query_scalar("SHOW server_version")
        .fetch_one(&mut *c)
        .await
        .map_err(broken)?;
    if num.parse::<u32>().unwrap_or(0) < 180_000 {
        return Err(Failure(
            EXIT_DB_VERSION,
            format!("PostgreSQL {name} found; No50kyear needs PostgreSQL 18 or newer"),
        ));
    }
    Ok(())
}

/// Roles, database, extensions, revokes. Statements that cannot take bind
/// parameters get their literals quoted by the server (`format` with %L, %I).
async fn as_superuser(
    db: &Database,
    user: &str,
    password: &str,
    wait: Duration,
) -> Result<(), Failure> {
    let mut c = connect(db, user, password, "postgres", wait).await?;
    check_version(&mut c).await?;
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(LOCK)
        .execute(&mut c)
        .await
        .map_err(broken)?;
    let passwords = [&db.owner_password, &db.app_password, &db.auth_password];
    for ((role, attrs), role_password) in ROLES.iter().zip(passwords) {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT FROM pg_roles WHERE rolname = $1)")
                .bind(role)
                .fetch_one(&mut c)
                .await
                .map_err(broken)?;
        let verb = if exists { "ALTER" } else { "CREATE" };
        // Also on later runs: a changed secret changes the role's password.
        let statement: String =
            sqlx::query_scalar("SELECT format('%s ROLE %I %s PASSWORD %L', $1, $2, $3, $4)")
                .bind(verb)
                .bind(role)
                .bind(attrs)
                .bind(role_password.expose())
                .fetch_one(&mut c)
                .await
                .map_err(broken)?;
        c.execute(sqlx::AssertSqlSafe(statement))
            .await
            .map_err(broken)?;
        if !exists {
            println!("created role {role}");
        }
    }
    let has_database: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT FROM pg_database WHERE datname = $1)")
            .bind(&db.name)
            .fetch_one(&mut c)
            .await
            .map_err(broken)?;
    if !has_database {
        let statement: String =
            sqlx::query_scalar("SELECT format('CREATE DATABASE %I OWNER no50kyear_owner', $1)")
                .bind(&db.name)
                .fetch_one(&mut c)
                .await
                .map_err(broken)?;
        c.execute(sqlx::AssertSqlSafe(statement))
            .await
            .map_err(broken)?;
        println!("created database {}", db.name);
    }
    let mut d = connect(db, user, password, &db.name, wait).await?;
    for e in EXTENSIONS {
        d.execute(sqlx::AssertSqlSafe(format!(
            "CREATE EXTENSION IF NOT EXISTS {e}"
        )))
        .await
        .map_err(broken)?;
    }
    let statement: String = sqlx::query_scalar(
        "SELECT format('REVOKE TEMPORARY ON DATABASE %1$I FROM PUBLIC; \
                        GRANT CONNECT ON DATABASE %1$I TO no50kyear_app, no50kyear_auth', $1)",
    )
    .bind(&db.name)
    .fetch_one(&mut d)
    .await
    .map_err(broken)?;
    d.execute(sqlx::AssertSqlSafe(statement))
        .await
        .map_err(broken)?;
    d.execute("REVOKE CREATE ON SCHEMA public FROM PUBLIC")
        .await
        .map_err(broken)?;
    sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(LOCK)
        .execute(&mut c)
        .await
        .map_err(broken)?;
    Ok(())
}

/// What the owner cannot do itself must be there: each missing piece as the
/// statement a superuser has to run. Empty: the database is prepared.
pub async fn missing(c: &mut PgConnection) -> Result<Vec<String>, sqlx::Error> {
    let mut missing = Vec::new();
    for e in EXTENSIONS {
        let there: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT FROM pg_extension WHERE extname = $1)")
                .bind(e)
                .fetch_one(&mut *c)
                .await?;
        if !there {
            missing.push(format!("CREATE EXTENSION {e};"));
        }
    }
    let row = sqlx::query(
        "SELECT (SELECT rolbypassrls FROM pg_roles WHERE rolname = 'no50kyear_owner'), \
                has_database_privilege('public', current_database(), 'TEMPORARY'), \
                has_schema_privilege('public', 'public', 'CREATE'), \
                (SELECT count(*) FROM pg_roles WHERE rolname IN ('no50kyear_app', 'no50kyear_auth')), \
                format('%I', current_database())",
    )
    .fetch_one(&mut *c)
    .await?;
    let database: String = row.get(4);
    if !row.get::<Option<bool>, _>(0).unwrap_or(false) {
        missing.push("ALTER ROLE no50kyear_owner BYPASSRLS;".into());
    }
    if row.get::<bool, _>(1) {
        missing.push(format!(
            "REVOKE TEMPORARY ON DATABASE {database} FROM PUBLIC;"
        ));
    }
    if row.get::<bool, _>(2) {
        missing.push("REVOKE CREATE ON SCHEMA public FROM PUBLIC;".into());
    }
    if row.get::<i64, _>(3) != 2 {
        missing.push(
            "-- the roles no50kyear_app and no50kyear_auth (CREATE ROLE … LOGIN PASSWORD …)".into(),
        );
    }
    Ok(missing)
}

async fn as_owner(db: &Database, wait: Duration) -> Result<(), Failure> {
    let mut c = match connect(
        db,
        "no50kyear_owner",
        db.owner_password.expose(),
        &db.name,
        wait,
    )
    .await
    {
        Ok(c) => c,
        Err(Failure(EXIT_NEEDS_DBA, message)) if db.superuser.is_none() => {
            return Err(Failure(
                EXIT_NEEDS_DBA,
                format!(
                    "{message}\nNo superuser is configured (NO50KYEAR_DB_SUPERUSER), so the roles and the database \
                     must exist already. A database administrator has to run:\n\n{}",
                    sql_for_dba(db)
                ),
            ));
        }
        Err(e) => return Err(e),
    };
    check_version(&mut c).await?;
    let missing = missing(&mut c).await.map_err(broken)?;
    if !missing.is_empty() {
        return Err(Failure(
            EXIT_NEEDS_DBA,
            format!(
                "the database is not fully prepared. A superuser has to run:\n{}",
                missing.join("\n")
            ),
        ));
    }
    Ok(())
}

/// The whole bootstrap. Prints what it created; says nothing about what was there.
pub async fn run(config: &Config) -> Result<(), Failure> {
    // `NO50KYEAR_INIT_WAIT`: seconds to wait for the server instead of 60 (tests, impatient scripts).
    let wait = std::env::var("NO50KYEAR_INIT_WAIT")
        .ok()
        .and_then(|s| s.parse().ok())
        .map_or(WAIT, Duration::from_secs);
    run_with(config, wait).await
}

pub async fn run_with(config: &Config, wait: Duration) -> Result<(), Failure> {
    let started = Instant::now();
    let db = crate::database(config)?;
    if let Some((user, password)) = &db.superuser {
        as_superuser(db, user, password.expose(), wait).await?;
    }
    as_owner(db, wait).await?;
    // The two other logins must work before anything is served.
    for (role, password) in [
        ("no50kyear_app", &db.app_password),
        ("no50kyear_auth", &db.auth_password),
    ] {
        connect(db, role, password.expose(), &db.name, wait).await?;
    }

    let pools = Db::connect(db)
        .await
        .map_err(|e| Failure(EXIT_DB_UNREACHABLE, e.to_string()))?;
    // The runner takes its own lock, so processes that start together do not collide.
    let applied = migrate::run(pools.owner(), MIGRATIONS)
        .await
        .map_err(|e| Failure(crate::EXIT_MIGRATIONS, e.to_string()))?;
    if !applied.is_empty() {
        println!("applied migration(s) {applied:?}");
    }
    if let Some((email, password)) = &config.instance.first_admin {
        first_administrator(&pools, config, email, password.expose()).await?;
    }
    pools.close().await;
    println!("init done in {} ms", started.elapsed().as_millis());
    Ok(())
}

/// Creates the first administrator while there is no person at all. Two
/// processes that start together both try; the second finds the address taken.
async fn first_administrator(
    db: &Db,
    config: &Config,
    email: &str,
    password: &str,
) -> Result<(), Failure> {
    let none: bool =
        sqlx::query_scalar("SELECT NOT EXISTS (SELECT FROM meta.usr WHERE kind = 'person')")
            .fetch_one(db.auth())
            .await
            .map_err(broken)?;
    if !none {
        return Ok(());
    }
    let new = no50kyear_auth::NewUser {
        email: email.to_string(),
        display_name: email.split('@').next().unwrap_or(email).to_string(),
        password: password.to_string(),
        locale: config.instance.default_locale.clone(),
        time_zone: "UTC".into(),
        instance_admin: true,
    };
    match no50kyear_auth::create_user(db.auth(), new).await {
        Ok(_) => {
            println!("created the first administrator {email}");
            Ok(())
        }
        Err(e) if e.code == "auth.email_taken" => Ok(()),
        Err(e) => Err(Failure(
            crate::EXIT_CONFIG,
            format!(
                "the first administrator (NO50KYEAR_ADMIN_EMAIL, NO50KYEAR_ADMIN_PASSWORD) cannot be created: {}",
                crate::explain(&e)
            ),
        )),
    }
}
