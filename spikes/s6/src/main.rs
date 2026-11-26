//! Spike S6a — container bootstrap from the environment. Throwaway code.
//!
//! s6 run          bootstrap if needed, then serve (the container entry point)
//! s6 bootstrap    bootstrap only
//! s6 print-sql    the statements a database administrator has to run by hand
//! s6 serve        serve only; refuses if the database is not prepared
//! s6 healthcheck  GET /healthz on the local listener; exit code 0 or 1

mod bootstrap;

use anyhow::{Context, Result, bail};
use axum::Router;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::process::ExitCode;

/// Everything the browser loads comes out of the binary.
#[derive(rust_embed::RustEmbed)]
#[folder = "assets/"]
struct Assets;

pub struct Config {
    pub host: String,
    pub port: u16,
    pub db: String,
    pub superuser: Option<(String, String)>,
    pub owner_pw: String,
    pub app_pw: String,
    pub auth_pw: String,
    pub admin: Option<(String, String)>,
    pub listen: String,
}

/// NO50KYEAR_X, or the content of the file named by NO50KYEAR_X_FILE (container secrets).
fn var(name: &str) -> Result<Option<String>> {
    let file = std::env::var(format!("{name}_FILE"))
        .ok()
        .filter(|s| !s.is_empty());
    let direct = std::env::var(name).ok().filter(|s| !s.is_empty());
    match (direct, file) {
        (Some(_), Some(_)) => bail!("{name} and {name}_FILE are both set; use one"),
        (Some(v), None) => Ok(Some(v)),
        (None, Some(path)) => {
            let v = std::fs::read_to_string(&path)
                .with_context(|| format!("{name}_FILE: cannot read {path}"))?;
            let v = v.trim_end_matches(['\r', '\n']).to_string();
            if v.is_empty() {
                bail!("{name}_FILE: {path} is empty");
            }
            Ok(Some(v))
        }
        (None, None) => Ok(None),
    }
}

fn need(name: &str) -> Result<String> {
    var(name)?.with_context(|| format!("{name} (or {name}_FILE) is not set"))
}

impl Config {
    pub fn from_env() -> Result<Config> {
        let pair = |user: &str, pw: &str, what: &str| -> Result<Option<(String, String)>> {
            match (var(user)?, var(pw)?) {
                (Some(u), Some(p)) => Ok(Some((u, p))),
                (None, None) => Ok(None),
                _ => bail!("{what}: set both {user} and {pw} (or {pw}_FILE), or neither"),
            }
        };
        let port = var("NO50KYEAR_DB_PORT")?.unwrap_or_else(|| "5432".into());
        Ok(Config {
            host: need("NO50KYEAR_DB_HOST")?,
            port: port
                .parse()
                .with_context(|| format!("NO50KYEAR_DB_PORT: {port} is not a port number"))?,
            db: var("NO50KYEAR_DB_NAME")?.unwrap_or_else(|| "no50kyear".into()),
            superuser: pair(
                "NO50KYEAR_DB_SUPERUSER",
                "NO50KYEAR_DB_SUPERUSER_PASSWORD",
                "database superuser",
            )?,
            owner_pw: need("NO50KYEAR_DB_OWNER_PASSWORD")?,
            app_pw: need("NO50KYEAR_DB_APP_PASSWORD")?,
            auth_pw: need("NO50KYEAR_DB_AUTH_PASSWORD")?,
            admin: pair(
                "NO50KYEAR_ADMIN_EMAIL",
                "NO50KYEAR_ADMIN_PASSWORD",
                "first administrator",
            )?,
            listen: var("NO50KYEAR_LISTEN")?.unwrap_or_else(|| "0.0.0.0:8080".into()),
        })
    }

    pub fn options(&self, user: &str, pw: &str, db: &str) -> PgConnectOptions {
        PgConnectOptions::new()
            .host(&self.host)
            .port(self.port)
            .username(user)
            .password(pw)
            .database(db)
    }

    pub async fn pool(
        &self,
        user: &str,
        pw: &str,
        db: &str,
        n: u32,
    ) -> Result<PgPool, sqlx::Error> {
        PgPoolOptions::new()
            .max_connections(n)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect_with(self.options(user, pw, db))
            .await
    }
}

/// Exit codes the container documentation names.
pub const EXIT_CONFIG: u8 = 2;
pub const EXIT_DB_VERSION: u8 = 3;
pub const EXIT_NEEDS_DBA: u8 = 4;
pub const EXIT_DB_UNREACHABLE: u8 = 5;

pub struct Fatal(pub u8, pub String);

async fn health(State(app): State<PgPool>) -> Response {
    match sqlx::query("SELECT 1 FROM meta.install")
        .execute(&app)
        .await
    {
        Ok(_) => "ok\n".into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, format!("database: {e}\n")).into_response(),
    }
}

async fn index(State(app): State<PgPool>) -> Response {
    let users: i64 = sqlx::query_scalar("SELECT meta.user_count()")
        .fetch_one(&app)
        .await
        .unwrap_or(-1);
    Html(format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>No50kyear S6</title>\
         <link rel=\"stylesheet\" href=\"/assets/app.css\"><script src=\"/assets/htmx.min.js\"></script></head>\
         <body><h1>No50kyear container spike</h1><p id=\"users\">users: {users}</p>\
         <p><button hx-get=\"/healthz\" hx-target=\"#out\">check</button> <span id=\"out\"></span></p></body></html>"
    ))
    .into_response()
}

async fn asset(Path(name): Path<String>) -> Response {
    let mime = match name.rsplit('.').next() {
        Some("js") => "text/javascript",
        Some("css") => "text/css",
        _ => "application/octet-stream",
    };
    match Assets::get(&name) {
        Some(f) => ([(header::CONTENT_TYPE, mime)], f.data.into_owned()).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn serve(cfg: &Config) -> Result<(), Fatal> {
    let app = cfg
        .pool("no50kyear_app", &cfg.app_pw, &cfg.db, 5)
        .await
        .map_err(|e| {
            Fatal(
                EXIT_DB_UNREACHABLE,
                format!("cannot connect as no50kyear_app: {e}"),
            )
        })?;
    sqlx::query("SELECT 1 FROM meta.install")
        .execute(&app)
        .await
        .map_err(|e| {
            Fatal(
                EXIT_NEEDS_DBA,
                format!("the database is not prepared ({e}); run `bootstrap` or `print-sql` first"),
            )
        })?;
    let router = Router::new()
        .route("/", get(index))
        .route("/healthz", get(health))
        .route("/assets/{name}", get(asset))
        .with_state(app);
    let listener = tokio::net::TcpListener::bind(&cfg.listen)
        .await
        .map_err(|e| Fatal(EXIT_CONFIG, format!("NO50KYEAR_LISTEN {}: {e}", cfg.listen)))?;
    println!("listening on {}", cfg.listen);
    let stop = async {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("signal");
        tokio::select! { _ = term.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
        println!("stopping");
    };
    axum::serve(listener, router)
        .with_graceful_shutdown(stop)
        .await
        .map_err(|e| Fatal(1, e.to_string()))
}

/// For the image's HEALTHCHECK: a scratch image has no curl.
async fn healthcheck() -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listen = var("NO50KYEAR_LISTEN")?.unwrap_or_else(|| "0.0.0.0:8080".into());
    let port = listen.rsplit(':').next().unwrap_or("8080");
    let mut s = tokio::net::TcpStream::connect(format!("127.0.0.1:{port}")).await?;
    s.write_all(b"GET /healthz HTTP/1.0\r\nHost: localhost\r\n\r\n")
        .await?;
    let mut buf = String::new();
    s.read_to_string(&mut buf).await?;
    if !buf.starts_with("HTTP/1.0 200") && !buf.starts_with("HTTP/1.1 200") {
        bail!("{}", buf.lines().next().unwrap_or("no answer"));
    }
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    let cmd = std::env::args().nth(1).unwrap_or_default();
    if cmd == "healthcheck" {
        return match healthcheck().await {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("unhealthy: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let cfg = match Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("configuration error: {e:#}");
            return ExitCode::from(EXIT_CONFIG);
        }
    };
    let result = match cmd.as_str() {
        "run" => match bootstrap::run(&cfg).await {
            Ok(()) => serve(&cfg).await,
            Err(e) => Err(e),
        },
        "bootstrap" => bootstrap::run(&cfg).await,
        "print-sql" => {
            print!("{}", bootstrap::sql_for_dba(&cfg));
            Ok(())
        }
        "serve" => serve(&cfg).await,
        _ => Err(Fatal(
            EXIT_CONFIG,
            "usage: s6 run | bootstrap | print-sql | serve | healthcheck".into(),
        )),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(Fatal(code, msg)) => {
            eprintln!("error: {msg}");
            ExitCode::from(code)
        }
    }
}
