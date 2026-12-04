// SPDX-License-Identifier: MIT OR Apache-2.0

//! Connections. Request traffic uses the pool of `no50kyear_app`; the owner pool
//! is small and meant for migrations, structure changes and maintenance only
//! (ADR 1 §4). The pool of `no50kyear_auth` is the only one that reaches users,
//! sessions and memberships (ADR 2 §1).

use no50kyear_core::config::Database;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{PgPool, Postgres, Transaction};
use std::time::Duration;

#[derive(Clone)]
pub struct Db {
    pub app: PgPool,
    owner: PgPool,
    auth: PgPool,
}

pub fn options(cfg: &Database, role: &str, password: &str) -> PgConnectOptions {
    use no50kyear_core::config::Tls;
    use sqlx::postgres::PgSslMode;
    let options = PgConnectOptions::new()
        .host(&cfg.host)
        .port(cfg.port)
        .database(&cfg.name)
        .username(role)
        .password(password)
        .application_name("no50kyear")
        // ADR 5 §5. "Verify" checks the certificate and that it is for this host.
        .ssl_mode(match cfg.tls {
            Tls::Off => PgSslMode::Disable,
            Tls::Prefer => PgSslMode::Prefer,
            Tls::Verify => PgSslMode::VerifyFull,
        });
    match &cfg.ca_file {
        Some(file) => options.ssl_root_cert(file),
        None => options,
    }
}

impl Db {
    /// Connects as `no50kyear_app` at once, so that a wrong host or password shows
    /// at start. The owner pool connects on first use.
    pub async fn connect(cfg: &Database) -> Result<Db, sqlx::Error> {
        // No JIT for requests (PROGRESS Q158 e): compiling a statement takes
        // longer than most requests and cannot be interrupted, not even by a
        // statement timeout.
        let mut settings = vec![("jit", "off".to_string())];
        if cfg.statement_timeout > 0 {
            settings.push(("statement_timeout", format!("{}s", cfg.statement_timeout)));
        }
        let app_options =
            options(cfg, "no50kyear_app", cfg.app_password.expose()).options(settings);
        let app = PgPoolOptions::new()
            .max_connections(cfg.pool)
            .acquire_timeout(Duration::from_secs(10))
            .connect_with(app_options)
            .await?;
        let owner = PgPoolOptions::new()
            .max_connections(3)
            .acquire_timeout(Duration::from_secs(10))
            .connect_lazy_with(options(cfg, "no50kyear_owner", cfg.owner_password.expose()));
        let auth = PgPoolOptions::new()
            .max_connections(5)
            .acquire_timeout(Duration::from_secs(10))
            .connect_lazy_with(options(cfg, "no50kyear_auth", cfg.auth_password.expose()));
        Ok(Db { app, owner, auth })
    }

    /// For `no50kyear-ddl`, migrations and maintenance jobs. Request handlers and
    /// `no50kyear-query` must not use it: this role bypasses row-level security.
    pub fn owner(&self) -> &PgPool {
        &self.owner
    }

    /// For `no50kyear-auth` only: users, sessions, memberships, role assignments.
    pub fn auth(&self) -> &PgPool {
        &self.auth
    }

    pub async fn close(&self) {
        self.app.close().await;
        self.owner.close().await;
        self.auth.close().await;
    }
}

/// Opens a request transaction: the session token is the only thing the
/// policies get from the application (ADR 2 §1).
pub async fn begin_session(
    pool: &PgPool,
    token: &str,
) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('no50kyear.session', $1, true)")
        .bind(token)
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

pub type Error = sqlx::Error;

/// `server_version_num` and the readable version of the server.
pub async fn server_version(pool: &PgPool) -> Result<(String, String), sqlx::Error> {
    let num: String = sqlx::query_scalar("SHOW server_version_num")
        .fetch_one(pool)
        .await?;
    let name: String = sqlx::query_scalar("SHOW server_version")
        .fetch_one(pool)
        .await?;
    Ok((num, name))
}
