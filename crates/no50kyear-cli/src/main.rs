// SPDX-License-Identifier: MIT OR Apache-2.0

//! The `no50kyear` binary.

mod bootstrap;
mod settings;
mod setup;
#[cfg(windows)]
mod winservice;

use anyhow::Context;
use clap::{Parser, Subcommand};
use no50kyear_catalog::migrate::{self, MIGRATIONS};
use no50kyear_catalog::{CatalogCache, Db};
use no50kyear_core::config::{Config, Database, LogFormat, LogLevel, SecureCookies};
use std::path::PathBuf;
use std::process::ExitCode;

/// Exit code for a configuration that cannot be used (ADR 5).
const EXIT_CONFIG: u8 = 2;
/// Exit code when the database is older than PostgreSQL 18 (ADR 5).
const EXIT_DB_VERSION: u8 = 3;
/// Exit code when a database administrator must act: a refused login, or
/// something only a superuser can provide is missing (ADR 5).
const EXIT_NEEDS_DBA: u8 = 4;
/// Exit code when the database cannot be reached or refuses the login.
const EXIT_DB_UNREACHABLE: u8 = 5;
/// Exit code when migrations are pending, or the database does not fit this release.
const EXIT_MIGRATIONS: u8 = 6;

#[derive(Parser)]
#[command(
    name = "no50kyear",
    version,
    about = "No50kyear: a self-hosted relational low-code platform"
)]
struct Cli {
    /// Configuration file. Default: $NO50KYEAR_CONFIG, then /etc/no50kyear/no50kyear.toml if it exists.
    #[arg(long, global = true, value_name = "FILE")]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[cfg(windows)]
#[derive(Subcommand)]
enum ServiceCommand {
    /// Register the service with the configuration given by --config:
    /// started at boot, restarted after a failure
    Install {
        /// The account it runs as; by default the virtual account NT SERVICE\no50kyear
        #[arg(long)]
        account: Option<String>,
    },
    /// Stop the service and remove it (data and database stay)
    Uninstall,
    /// What the service manager starts: migrate, then serve
    #[command(hide = true)]
    Run,
}

#[derive(Subcommand)]
enum BundleCommand {
    /// Write the bundle of an app: its tables, fields, views, forms, print
    /// layouts, rules, automations, scripts and pages
    Export {
        /// The number of the workspace
        workspace: i64,
        /// The internal name of the app
        app: String,
        /// Where the archive is written
        #[arg(long)]
        out: String,
        /// With the records of its tables and their files
        #[arg(long)]
        data: bool,
        /// The address of an administrator of the workspace, in whose name it is done
        #[arg(long = "as")]
        acting: String,
    },
    /// Import the bundle of an app into a workspace, as a new app
    Import {
        /// The archive `no50kyear bundle export` wrote
        file: String,
        /// The number of the workspace
        #[arg(long)]
        workspace: i64,
        /// Another name for the new app
        #[arg(long, conflicts_with = "into")]
        name: Option<String>,
        /// The internal name of an app the bundle is written over: its new
        /// tables and fields are made, its definitions written; nothing is
        /// taken away and no record is loaded
        #[arg(long)]
        into: Option<String>,
        /// The address of an administrator of the workspace, in whose name it is done;
        /// everything in the bundle becomes theirs
        #[arg(long = "as")]
        acting: String,
    },
}

#[derive(Subcommand)]
enum Command {
    /// Run the web server and the job workers
    Serve {
        /// Run `no50kyear init` first: for containers, where one command is all there is
        #[arg(long)]
        init: bool,
    },
    /// Run job workers only
    Worker,
    /// Prepare the database from the configuration: roles, database and
    /// extensions (with a superuser), migrations, the first administrator
    Init {
        /// Print what a database administrator has to run when No50kyear gets no superuser
        #[arg(long)]
        print_sql: bool,
    },
    /// Check the configuration and the installation
    Doctor {
        /// Only ask the running server whether it answers (the health check of the container image)
        #[arg(long)]
        alive: bool,
    },
    /// Apply pending database migrations
    Migrate {
        /// Only report what is pending; exit with 6 if anything is
        #[arg(long)]
        check: bool,
        /// Do not back up the workspaces before migrations are applied
        #[arg(long)]
        no_backup: bool,
    },
    /// Write a backup of a workspace: its structure, records, history and files in one archive
    Backup {
        /// The number of the workspace
        workspace: i64,
        /// Where the archive is written; by default into `backups` in the data directory
        #[arg(long)]
        out: Option<String>,
    },
    /// The bundle of an app: its definitions (and records) as one archive
    #[command(subcommand)]
    Bundle(BundleCommand),
    /// Restore a backup: as a new workspace of an organization, or in the place of a workspace
    Restore {
        /// The archive `no50kyear backup` wrote
        file: String,
        /// The number of the organization a new workspace is made in
        #[arg(long, required_unless_present = "replace", conflicts_with = "replace")]
        organization: Option<i64>,
        /// The number of a workspace whose content is replaced by the backup's.
        /// It keeps its number, name, members and API keys; everything else it
        /// holds is gone afterwards.
        #[arg(long)]
        replace: Option<i64>,
        /// The address of an administrator (of the organization, or of the
        /// workspace that is replaced), in whose name it is done
        #[arg(long = "as")]
        acting: String,
        /// Another name for the new workspace
        #[arg(long, conflicts_with = "replace")]
        name: Option<String>,
        /// Everything the backup attributes to someone becomes the acting
        /// person's, and nobody else is added (as when a sample is installed)
        #[arg(long, conflicts_with = "replace")]
        adopt: bool,
    },
    /// Install by questions: write the configuration, prepare the database, make the first administrator
    Setup,
    /// Run as a Windows service: install, uninstall, or run (what the service manager starts)
    #[cfg(windows)]
    #[command(subcommand)]
    Service(ServiceCommand),
    /// Administrative tasks: users, passwords
    Admin {
        #[command(subcommand)]
        task: AdminTask,
    },
}

#[derive(Subcommand)]
enum AdminTask {
    /// Create a person who can log in
    CreateUser {
        #[arg(long)]
        email: String,
        /// The name shown in the application
        #[arg(long)]
        name: String,
        /// Make the user an administrator of the instance
        #[arg(long)]
        admin: bool,
        /// Language of the user: de or en. Default: the instance default
        #[arg(long)]
        locale: Option<String>,
        #[arg(long, default_value = "UTC")]
        time_zone: String,
        /// Read the password from the first line of standard input instead of generating one
        #[arg(long)]
        password_stdin: bool,
    },
    /// Set a new password for a user and end their sessions
    ResetPassword {
        #[arg(long)]
        email: String,
        /// Read the password from the first line of standard input instead of generating one
        #[arg(long)]
        password_stdin: bool,
    },
    /// Turn off the second step of signing in for a user who lost their
    /// device and their recovery codes, and end their sessions
    ResetSecondFactor {
        #[arg(long)]
        email: String,
    },
    /// Print the security event log (sign-ins, roles, keys, exports,
    /// credentials, …), newest first, one JSON object per line
    Audit {
        /// At most this many entries
        #[arg(long, default_value_t = 100)]
        limit: i64,
        /// Only entries of this workspace (its number)
        #[arg(long)]
        workspace: Option<i64>,
        /// Only actions that start with this, e.g. `auth.` or `member.removed`
        #[arg(long)]
        action: Option<String>,
        /// Only entries from this day on (YYYY-MM-DD, UTC)
        #[arg(long)]
        since: Option<chrono::NaiveDate>,
    },
}

fn init_logging(config: &Config) {
    init_logging_to(config, None);
}

/// The log to stdout, or (a Windows service has no console) appended to
/// a file.
fn init_logging_to(config: &Config, file: Option<std::fs::File>) {
    let level = match config.log.level {
        LogLevel::Error => tracing::Level::ERROR,
        LogLevel::Warn => tracing::Level::WARN,
        LogLevel::Info => tracing::Level::INFO,
        LogLevel::Debug => tracing::Level::DEBUG,
        LogLevel::Trace => tracing::Level::TRACE,
    };
    // Logs go to stdout; under systemd the journal collects them from there.
    let builder = tracing_subscriber::fmt().with_max_level(level);
    match (config.log.format, file) {
        (LogFormat::Json, None) => builder.json().flatten_event(true).init(),
        (LogFormat::Text, None) => builder.init(),
        (LogFormat::Json, Some(file)) => builder
            .with_ansi(false)
            .with_writer(std::sync::Mutex::new(file))
            .json()
            .flatten_event(true)
            .init(),
        (LogFormat::Text, Some(file)) => builder
            .with_ansi(false)
            .with_writer(std::sync::Mutex::new(file))
            .init(),
    }
}

/// A failure with the exit code the documentation names for it.
struct Failure(u8, String);

impl From<anyhow::Error> for Failure {
    fn from(e: anyhow::Error) -> Self {
        Failure(1, format!("{e:#}"))
    }
}

fn database(config: &Config) -> Result<&Database, Failure> {
    config.database.as_ref().ok_or_else(|| {
        Failure(EXIT_CONFIG, "no database is configured: set NO50KYEAR_DB_HOST and the role passwords, or the [database] section".into())
    })
}

async fn connect(cfg: &Database) -> Result<Db, Failure> {
    let db = Db::connect(cfg).await.map_err(|e| {
        Failure(
            EXIT_DB_UNREACHABLE,
            format!(
                "cannot connect to PostgreSQL at {}:{} as no50kyear_app: {e}",
                cfg.host, cfg.port
            ),
        )
    })?;
    let (num, name): (String, String) = sqlx_version(&db).await.map_err(|e| {
        Failure(
            EXIT_DB_UNREACHABLE,
            format!("cannot read the server version: {e}"),
        )
    })?;
    if num.parse::<u32>().unwrap_or(0) < 180_000 {
        return Err(Failure(
            EXIT_DB_VERSION,
            format!("PostgreSQL {name} found; No50kyear needs PostgreSQL 18 or newer"),
        ));
    }
    Ok(db)
}

async fn sqlx_version(db: &Db) -> Result<(String, String), no50kyear_catalog::db::Error> {
    no50kyear_catalog::db::server_version(&db.app).await
}

/// The migration state, read as no50kyear_app.
async fn migration_state(db: &Db) -> Result<migrate::Status, Failure> {
    let mut conn = db
        .app
        .acquire()
        .await
        .map_err(|e| Failure(EXIT_DB_UNREACHABLE, e.to_string()))?;
    migrate::status(&mut conn, MIGRATIONS)
        .await
        .map_err(|e| Failure(EXIT_MIGRATIONS, e.to_string()))
}

/// Connects and makes sure the database fits this release.
async fn ready(config: &Config) -> Result<(Db, migrate::Status), Failure> {
    // The limits of automations, for every write this process makes.
    no50kyear_records::hooks::configure(config.automations);
    // The runtimes of server scripts (plan 6.3), if the operator wants them.
    if config.scripts.server && no50kyear_records::scripts::pool().is_none() {
        let pool = no50kyear_script::server::Pool::new(
            config.scripts.pool as usize,
            no50kyear_script::server::Limits::of(&config.scripts),
        )
        .await
        .map_err(|problem| Failure(EXIT_CONFIG, problem))?;
        no50kyear_records::scripts::configure(std::sync::Arc::new(pool));
    }
    let db = connect(database(config)?).await?;
    let state = migration_state(&db).await?;
    if !state.up_to_date() {
        return Err(Failure(
            EXIT_MIGRATIONS,
            format!(
                "{} database migration(s) pending ({:?}); run `no50kyear migrate` first",
                state.pending.len(),
                state.pending
            ),
        ));
    }
    Ok((db, state))
}

type Stop = tokio::sync::watch::Receiver<bool>;

/// The worker and the scheduler of this process. Their tasks end when `stop` turns true.
/// The store of uploaded files as the configuration names it. The web
/// server and the workers of an instance must see the same one.
fn file_store(config: &Config) -> Result<std::sync::Arc<no50kyear_files::Files>, Failure> {
    let max = config.files.max_bytes;
    let files = match (&config.files.s3, &config.files.dir) {
        (Some(s3), _) => {
            no50kyear_files::Files::s3(s3, max).map_err(|problem| Failure(EXIT_CONFIG, problem))?
        }
        (None, Some(dir)) => no50kyear_files::Files::directory(dir, max)
            .map_err(|problem| Failure(EXIT_CONFIG, problem))?,
        (None, None) => no50kyear_files::Files::none(max),
    };
    Ok(std::sync::Arc::new(
        files.with_scan(config.files.scan_command.as_deref()),
    ))
}

/// The instance key that seals the secrets kept in the database (plan 8.1):
/// read from `instance.key_file`, or made there with the first start if the
/// file is not there yet (readable by this user only). Without a file name
/// there is none, and nothing secret can be kept; a file that holds no key
/// stops the start.
fn instance_key(
    config: &Config,
) -> Result<Option<std::sync::Arc<no50kyear_core::seal::Key>>, Failure> {
    use no50kyear_core::seal::Key;
    let Some(path) = config.instance.key_file.as_deref() else {
        tracing::warn!(
            "no instance key (instance.key_file, or a data directory): connections keep no credentials"
        );
        return Ok(None);
    };
    match std::fs::read_to_string(path) {
        Ok(text) => match Key::from_text(&text) {
            Some(key) => Ok(Some(std::sync::Arc::new(key))),
            None => Err(Failure(
                EXIT_CONFIG,
                format!(
                    "instance.key_file (NO50KYEAR_KEY_FILE): {path} does not hold a key (64 hexadecimal digits)"
                ),
            )),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let key = Key::generate();
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let written = options.open(path).and_then(|mut file| {
                use std::io::Write;
                file.write_all(format!("{}\n", key.to_text()).as_bytes())?;
                file.sync_all()
            });
            match written {
                Ok(()) => {
                    tracing::info!(
                        path,
                        "made the instance key; keep a copy of it with the backups of the database"
                    );
                    Ok(Some(std::sync::Arc::new(key)))
                }
                Err(e) => {
                    tracing::warn!(path, error = %e, "cannot write the instance key: connections keep no credentials");
                    Ok(None)
                }
            }
        }
        Err(e) => Err(Failure(
            EXIT_CONFIG,
            format!("instance.key_file (NO50KYEAR_KEY_FILE): cannot read {path}: {e}"),
        )),
    }
}

async fn start_jobs(
    config: &Config,
    db: &Db,
    files: std::sync::Arc<no50kyear_files::Files>,
    key: Option<std::sync::Arc<no50kyear_core::seal::Key>>,
    stop: Stop,
) -> Result<Vec<tokio::task::JoinHandle<()>>, Failure> {
    no50kyear_jobs::builtin::ensure_schedules(db.owner())
        .await
        .map_err(|e| {
            Failure(
                EXIT_DB_UNREACHABLE,
                format!("cannot connect as no50kyear_owner: {e}"),
            )
        })?;
    no50kyear_ddl::history::ensure_schedule(db.owner())
        .await
        .map_err(|e| {
            Failure(
                EXIT_DB_UNREACHABLE,
                format!("cannot connect as no50kyear_owner: {e}"),
            )
        })?;
    no50kyear_files::ensure_schedule(db).await.map_err(|e| {
        Failure(
            EXIT_DB_UNREACHABLE,
            format!("cannot connect as no50kyear_owner: {e:?}"),
        )
    })?;
    no50kyear_files::backup::ensure_backup_schedule(db)
        .await
        .map_err(|e| {
            Failure(
                EXIT_DB_UNREACHABLE,
                format!("cannot connect as no50kyear_owner: {e:?}"),
            )
        })?;
    // The jobs' own cache of catalogs: each read checks the workspace's
    // structure number on its connection, so it needs no listener.
    let cache = CatalogCache::new();
    // Mails of the queue: the configuration has checked the mail server
    // together with the public address.
    let mailer = match (&config.mail, &config.server.public_url) {
        (Some(mail), Some(public_url)) => Some(std::sync::Arc::new(
            no50kyear_auth::Mailer::new(mail, public_url)
                .map_err(|problem| Failure(EXIT_CONFIG, problem))?,
        )),
        _ => None,
    };
    let per_hour = config.mail.as_ref().map_or(500, |mail| mail.per_hour);
    // Webhooks call only the addresses of `http.allow`.
    let outbound = std::sync::Arc::new(
        no50kyear_script::http::Outbound::with_private(
            &config.scripts.http_allow,
            config.scripts.http_private,
        )
        .map_err(|problem| Failure(EXIT_CONFIG, problem))?,
    );
    let options = no50kyear_jobs::Options {
        concurrency: config.jobs.workers as usize,
        per_workspace: i64::from(config.jobs.per_workspace),
        ..no50kyear_jobs::Options::default()
    };
    let worker = no50kyear_jobs::Worker::new(
        db.clone(),
        no50kyear_jobs::builtin::registry()
            .register(
                no50kyear_ddl::engine::FOLLOWUP_JOB,
                no50kyear_ddl::followup::job,
            )
            .register(
                no50kyear_ddl::history::PARTITIONS_JOB,
                no50kyear_ddl::history::job,
            )
            .register(
                no50kyear_files::THUMBNAIL_JOB,
                no50kyear_files::thumbnail_job(files.clone()),
            )
            .register(
                no50kyear_files::TEXT_JOB,
                no50kyear_files::text_job(files.clone()),
            )
            .register(
                no50kyear_web::import::IMPORT_JOB,
                no50kyear_web::import::job(files.clone(), cache.clone()),
            )
            .register(
                no50kyear_web::view::export::EXPORT_JOB,
                no50kyear_web::view::export::job(files.clone(), cache.clone()),
            )
            .register(
                no50kyear_web::view::print::PRINT_JOB,
                no50kyear_web::view::print::job(files.clone(), cache.clone()),
            )
            .register(
                no50kyear_records::webhooks::DELIVER_JOB,
                no50kyear_web::deliver_job(outbound.clone()),
            )
            .register(
                no50kyear_records::connections::CALL_JOB,
                no50kyear_web::connections::call_job(outbound.clone(), key.clone()),
            )
            .register(
                no50kyear_records::scripts::HTTP_JOB,
                no50kyear_web::connections::http_job(outbound.clone()),
            )
            .register(
                no50kyear_records::scripts::ANSWER_JOB,
                no50kyear_web::connections::answer_job(cache.clone()),
            )
            .register(
                no50kyear_records::sync::RUN_JOB,
                no50kyear_web::sync_job(outbound.clone(), key, cache.clone()),
            )
            .register(
                no50kyear_records::hooks::SCHEDULED_JOB,
                no50kyear_web::scheduled_job(cache.clone()),
            )
            .register(
                no50kyear_records::hooks::AFTER_COMMIT_JOB,
                no50kyear_web::view::print::automation_job(files.clone(), cache.clone()),
            )
            .register(
                no50kyear_jobs::mail::MAIL_JOB,
                no50kyear_jobs::mail::job(mailer, per_hour),
            )
            .register(
                no50kyear_files::CLEANUP_JOB,
                no50kyear_files::cleanup_job(files.clone()),
            )
            .register(
                no50kyear_files::backup::BACKUP_JOB,
                no50kyear_files::backup::backup_job(
                    files,
                    config.backup.dir.as_ref().map(std::path::PathBuf::from),
                    config.backup.keep as usize,
                ),
            ),
        options,
    );
    let worker_stop = stop.clone();
    let every = std::time::Duration::from_secs(30);
    let scheduler = tokio::spawn(no50kyear_jobs::schedule::run(
        db.owner().clone(),
        every,
        stop,
    ));
    let worker = tokio::spawn(async move {
        if let Err(e) = worker.run(worker_stop).await {
            tracing::error!(error = %e, "worker ended");
        }
    });
    Ok(vec![worker, scheduler])
}

async fn serve(config: &Config) -> Result<(), Failure> {
    let (db, state) = ready(config).await?;
    let cache = CatalogCache::new();
    let listener = no50kyear_catalog::cache::listen(cache.clone(), &db.app)
        .await
        .map_err(|e| {
            Failure(
                EXIT_DB_UNREACHABLE,
                format!("cannot listen for catalog changes: {e}"),
            )
        })?;
    let live = no50kyear_web::live::Hub::new();
    let record_listener = no50kyear_web::live::listen(live.clone(), &db.app)
        .await
        .map_err(|e| {
            Failure(
                EXIT_DB_UNREACHABLE,
                format!("cannot listen for record changes: {e}"),
            )
        })?;
    let files = file_store(config)?;
    let key = instance_key(config)?;
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let jobs = if config.jobs.workers > 0 {
        start_jobs(config, &db, files.clone(), key.clone(), stopped).await?
    } else {
        Vec::new()
    };

    let settings = no50kyear_auth::Settings {
        idle: std::time::Duration::from_secs(u64::from(config.session.idle_hours) * 3600),
        absolute: std::time::Duration::from_secs(u64::from(config.session.absolute_days) * 86400),
        ..no50kyear_auth::Settings::default()
    };
    let mut auth = no50kyear_auth::Auth::new(db.clone(), settings);
    // The configuration has checked that the public address is there with the mail server.
    if let (Some(mail), Some(public_url)) = (&config.mail, &config.server.public_url) {
        auth = auth.with_mailer(
            no50kyear_auth::Mailer::new(mail, public_url)
                .map_err(|problem| Failure(EXIT_CONFIG, problem))?,
        );
    }
    // Single sign-on (plan 8.4); the configuration has checked the public address.
    if let (Some(oidc), Some(public_url)) = (&config.oidc, &config.server.public_url) {
        auth = auth.with_oidc(
            no50kyear_auth::Provider::new(
                oidc.clone(),
                public_url,
                &config.instance.default_locale,
            )
            .map_err(|problem| Failure(EXIT_CONFIG, problem))?,
        );
    }
    // What `nx.http` of page scripts may call (`scripts.http_allow`).
    let outbound = no50kyear_script::http::Outbound::with_private(
        &config.scripts.http_allow,
        config.scripts.http_private,
    )
    .map_err(|problem| Failure(EXIT_CONFIG, problem))?;
    // The language model of the AI module (`[ai]`), if there is one.
    let ai = match &config.ai {
        Some(ai) => Some(std::sync::Arc::new(
            no50kyear_script::ai::Provider::new(ai)
                .map_err(|problem| Failure(EXIT_CONFIG, problem))?,
        )),
        None => None,
    };
    let app = no50kyear_web::router(no50kyear_web::AppState {
        db: db.clone(),
        catalog: cache.clone(),
        auth: std::sync::Arc::new(auth),
        default_locale: no50kyear_core::i18n::Locale::from_code(&config.instance.default_locale)
            .unwrap_or(no50kyear_core::i18n::Locale::En),
        // `auto` behind a proxy that does not say `X-Forwarded-Proto`
        // would leave cookies without `Secure` on a public https address
        // (PROGRESS Q159 g): the address the operator gave decides then.
        secure_cookies: match (config.server.secure_cookies, &config.server.public_url) {
            (SecureCookies::Auto, Some(url)) if url.starts_with("https://") => {
                SecureCookies::Always
            }
            (setting, _) => setting,
        },
        trusted_proxies: std::sync::Arc::new(config.server.trusted_proxies.clone()),
        files,
        live: live.clone(),
        map: config.map.clone().map(std::sync::Arc::new),
        imprint: config.server.imprint.as_deref().map(std::sync::Arc::from),
        outbound: std::sync::Arc::new(outbound),
        key,
        ai,
        backups: config
            .backup
            .dir
            .as_ref()
            .map(|dir| std::sync::Arc::new(std::path::PathBuf::from(dir))),
    });
    // The peer address is the key of the login limit per client.
    let service = app.into_make_service_with_connect_info::<std::net::SocketAddr>();
    // The streams of open pages would keep the server from stopping. The
    // signal handlers are installed here, before "listening" is logged: inside
    // the async block they would wait for the server's first poll, and a
    // SIGTERM in between would kill the process (CI run of c5545ca).
    let signalled = shutdown();
    let stop_requested = async move {
        signalled.await;
        live.close();
    };

    // The metrics on an address of their own, if one is configured.
    let metrics = match config.server.metrics_listen {
        Some(address) => {
            let socket = tokio::net::TcpListener::bind(address)
                .await
                .with_context(|| format!("cannot listen for metrics on {address}"))?;
            tracing::info!(listen = %address, "metrics");
            let router = no50kyear_web::metrics::router(db.clone());
            Some(tokio::spawn(async move {
                if let Err(e) = axum::serve(socket, router).await {
                    tracing::error!(error = %e, "the metrics listener stopped");
                }
            }))
        }
        None => None,
    };
    let socket = tokio::net::TcpListener::bind(config.server.listen)
        .await
        .with_context(|| format!("cannot listen on {}", config.server.listen))?;
    tracing::info!(
        listen = %socket.local_addr().map_err(anyhow::Error::from)?,
        version = env!("CARGO_PKG_VERSION"),
        migration = state.applied.last().copied().unwrap_or(0),
        workers = config.jobs.workers,
        "listening"
    );
    axum::serve(socket, service)
        .with_graceful_shutdown(stop_requested)
        .await
        .map_err(anyhow::Error::from)?;
    let _ = stop.send(true);
    for task in jobs {
        let _ = task.await;
    }
    listener.abort();
    record_listener.abort();
    if let Some(metrics) = metrics {
        metrics.abort();
    }
    db.close().await;
    tracing::info!("stopped");
    Ok(())
}

/// `no50kyear worker`: job workers and the scheduler without the web server.
async fn worker(config: &Config) -> Result<(), Failure> {
    if config.jobs.workers == 0 {
        let message =
            "jobs.workers (NO50KYEAR_JOBS_WORKERS) is 0; a worker process needs at least 1";
        return Err(Failure(EXIT_CONFIG, message.into()));
    }
    let stop_requested = shutdown();
    let (db, _) = ready(config).await?;
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let jobs = start_jobs(
        config,
        &db,
        file_store(config)?,
        instance_key(config)?,
        stopped,
    )
    .await?;
    stop_requested.await;
    let _ = stop.send(true);
    for task in jobs {
        let _ = task.await;
    }
    db.close().await;
    tracing::info!("stopped");
    Ok(())
}

async fn run_migrations(config: &Config, check: bool, no_backup: bool) -> Result<(), Failure> {
    let db = connect(database(config)?).await?;
    if check {
        let state = migration_state(&db).await?;
        println!("applied: {:?}", state.applied);
        println!("pending: {:?}", state.pending);
        return if state.up_to_date() {
            Ok(())
        } else {
            Err(Failure(EXIT_MIGRATIONS, "migrations are pending".into()))
        };
    }
    // Before a database that has workspaces is changed: a backup of each, kept
    // apart from the nightly ones. A database that is new has nothing to keep.
    let state = migration_state(&db).await?;
    if !state.pending.is_empty() && !state.applied.is_empty() && !no_backup {
        match &config.backup.dir {
            None => println!(
                "no backup before the migration: no backup directory is configured (backup.dir or server.data_dir)"
            ),
            Some(dir) => {
                let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
                let into = std::path::Path::new(dir).join(format!(
                    "before-migration-{}-{stamp}",
                    state.pending.first().copied().unwrap_or_default()
                ));
                let written = file_store(config)?
                    .backup_all(&db, &into, usize::MAX)
                    .await
                    .map_err(|e| {
                        Failure(
                            EXIT_MIGRATIONS,
                            format!(
                                "the backup before the migration failed, nothing was migrated: {} ({:?}); \
                                 run again with --no-backup to migrate without one",
                                e.code,
                                std::error::Error::source(&e)
                            ),
                        )
                    })?;
                if written > 0 {
                    println!("backed up {written} workspace(s) to {}", into.display());
                }
            }
        }
    }
    let applied = migrate::run(db.owner(), MIGRATIONS)
        .await
        .map_err(|e| Failure(EXIT_MIGRATIONS, e.to_string()))?;
    if applied.is_empty() {
        println!(
            "nothing to do: the database is at migration {}",
            MIGRATIONS.last().map_or(0, |m| m.version)
        );
    } else {
        println!("applied migration(s) {applied:?}");
    }
    Ok(())
}

/// The password for an admin task: from standard input, or generated.
/// Returns it with a flag saying whether it was generated.
fn password_for(from_stdin: bool) -> Result<(String, bool), Failure> {
    if !from_stdin {
        return Ok((no50kyear_auth::password::generate(), true));
    }
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .context("cannot read the password from standard input")?;
    Ok((line.trim_end_matches(['\r', '\n']).to_string(), false))
}

/// A service error in the words of the command line.
fn explain(e: &no50kyear_core::error::Error) -> String {
    let one = |code: &str| -> String {
        match code {
            "auth.email_taken" => "a user with this e-mail address exists already".into(),
            "auth.user_not_found" => "no user has this e-mail address".into(),
            "auth.email_not_valid" => "--email is not an e-mail address".into(),
            "auth.name_not_valid" => "--name must have 1 to 200 characters".into(),
            "auth.locale_not_valid" => "--locale must be de or en".into(),
            "auth.time_zone_not_valid" => {
                "--time-zone is not a time zone the database knows (example: Europe/Berlin)".into()
            }
            "auth.password_too_short" => format!(
                "the password must have at least {} characters",
                no50kyear_auth::password::MIN_CHARS
            ),
            "auth.password_too_long" => format!(
                "the password must have at most {} bytes",
                no50kyear_auth::password::MAX_BYTES
            ),
            other => format!("{other} (see the log of the database)"),
        }
    };
    if e.fields.is_empty() {
        match std::error::Error::source(e) {
            Some(cause) => format!("{}: {cause}", one(e.code)),
            None => one(e.code),
        }
    } else {
        let all: Vec<String> = e.fields.iter().map(|f| one(f.code)).collect();
        all.join("; ")
    }
}

async fn admin(config: &Config, task: AdminTask) -> Result<(), Failure> {
    let (db, _) = ready(config).await?;
    let result = match task {
        AdminTask::CreateUser {
            email,
            name,
            admin,
            locale,
            time_zone,
            password_stdin,
        } => {
            let (password, generated) = password_for(password_stdin)?;
            let new = no50kyear_auth::NewUser {
                email: email.clone(),
                display_name: name,
                password: password.clone(),
                locale: locale.unwrap_or_else(|| config.instance.default_locale.clone()),
                time_zone,
                instance_admin: admin,
            };
            no50kyear_auth::create_user(db.auth(), new).await.map(|id| {
                println!("created user {} ({id})", email.trim());
                if generated {
                    println!("password: {password}");
                    println!("It is shown once. The user should change it after the first login.");
                }
            })
        }
        AdminTask::ResetPassword {
            email,
            password_stdin,
        } => {
            let (password, generated) = password_for(password_stdin)?;
            no50kyear_auth::set_password(db.auth(), &email, &password)
                .await
                .map(|_| {
                    println!(
                        "new password set for {}; their sessions are ended",
                        email.trim()
                    );
                    if generated {
                        println!("password: {password}");
                        println!("It is shown once.");
                    }
                })
        }
        AdminTask::Audit {
            limit,
            workspace,
            action,
            since,
        } => audit_log(&db, limit, workspace, action, since).await,
        AdminTask::ResetSecondFactor { email } => {
            let auth = no50kyear_auth::Auth::new(db.clone(), no50kyear_auth::Settings::default());
            auth.reset_second_factor(&email).await.map(|_| {
                println!(
                    "the second step of signing in is off for {}; their sessions are ended",
                    email.trim()
                );
            })
        }
    };
    db.close().await;
    result.map_err(|e| Failure(1, explain(&e)))
}

/// The entries of `meta.audit_log` as JSON lines, through the auth role
/// (which may read the log; the app role may only append to it).
async fn audit_log(
    db: &no50kyear_catalog::Db,
    limit: i64,
    workspace: Option<i64>,
    action: Option<String>,
    since: Option<chrono::NaiveDate>,
) -> Result<(), no50kyear_core::error::Error> {
    let rows: Vec<serde_json::Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('at', a.at, 'action', a.action, 'actor', a.actor, \
                'actor_email', u.email, 'organization', a.organization_id, \
                'workspace', a.workspace_id, 'detail', a.detail) \
         FROM meta.audit_log a LEFT JOIN meta.usr u ON u.id = a.actor \
         WHERE ($2::bigint IS NULL OR a.workspace_id = $2) \
           AND ($3::text IS NULL OR starts_with(a.action, $3)) \
           AND ($4::date IS NULL OR a.at >= $4::timestamp AT TIME ZONE 'UTC') \
         ORDER BY a.id DESC LIMIT $1",
    )
    .bind(limit.clamp(1, 100_000))
    .bind(workspace)
    .bind(action)
    .bind(since)
    .fetch_all(db.auth())
    .await
    .map_err(no50kyear_core::error::Error::internal)?;
    for row in rows {
        println!("{row}");
    }
    Ok(())
}

/// Resolves when the process is asked to stop. The handlers are installed
/// when this is called, not when the result is first awaited: a signal that
/// arrives right after the "listening" line must not kill the process.
fn shutdown() -> impl std::future::Future<Output = ()> {
    #[cfg(unix)]
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("signal handler");
    #[cfg(unix)]
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
        .expect("signal handler");
    async move {
        #[cfg(unix)]
        tokio::select! { _ = term.recv() => {}, _ = interrupt.recv() => {} }
        #[cfg(windows)]
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = winservice::stop_requested() => {},
        }
        #[cfg(not(any(unix, windows)))]
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// The optional parts compiled into this program, for `doctor`: a release
/// has S3 and server scripts; a build from the sources may lack either.
fn build_features() -> String {
    let mut parts = vec![format!(
        "{} {}-{}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::ARCH,
        std::env::consts::OS
    )];
    parts.push(if no50kyear_files::S3 { "s3" } else { "no s3" }.to_string());
    parts.push(
        if no50kyear_script::SERVER_JS {
            "server scripts"
        } else {
            "no server scripts"
        }
        .to_string(),
    );
    parts.join(", ")
}

/// Configuration, then what can be said about the database. Returns whether everything is in order.
async fn doctor(config: &Config, origin: &str) -> bool {
    println!("configuration: ok ({origin})");
    println!("  build                    {}", build_features());
    println!("  server.listen            {}", config.server.listen);
    println!(
        "  log.level / log.format   {:?} / {:?}",
        config.log.level, config.log.format
    );
    println!(
        "  instance.default_locale  {}",
        config.instance.default_locale
    );
    println!(
        "  jobs.workers / per ws    {} / {}",
        config.jobs.workers, config.jobs.per_workspace
    );
    println!(
        "  session idle / absolute  {} h / {} d",
        config.session.idle_hours, config.session.absolute_days
    );
    // Never the secret key.
    let store = match (&config.files.s3, &config.files.dir) {
        (Some(s3), _) => format!(
            "bucket {} at {} ({})",
            s3.bucket,
            s3.endpoint.as_deref().unwrap_or("AWS"),
            s3.region
        ),
        (None, Some(dir)) => dir.clone(),
        (None, None) => "(no store: uploads are refused)".to_string(),
    };
    println!(
        "  files                    {store}, at most {} MB each",
        config.files.max_bytes / (1024 * 1024)
    );
    println!(
        "  files.scan_command       {}",
        config.files.scan_command.as_deref().unwrap_or("(none)")
    );
    println!(
        "  server.public_url        {}",
        config.server.public_url.as_deref().unwrap_or("(not set)")
    );
    println!(
        "  server.metrics_listen    {}",
        config
            .server
            .metrics_listen
            .map_or_else(|| "(off)".to_string(), |a| format!("{a} (GET /metrics)"))
    );
    println!(
        "  server.imprint           {}",
        match &config.server.imprint {
            Some(text) => format!(
                "set ({} characters), shown under the login",
                text.chars().count()
            ),
            None => "(not set)".to_string(),
        }
    );
    match &config.mail {
        // Never the password.
        Some(mail) => println!(
            "  mail                     {}:{} ({:?}), from {}{}",
            mail.host,
            mail.port,
            mail.security,
            mail.from,
            if mail.login.is_some() {
                ", with a login"
            } else {
                ""
            }
        ),
        None => {
            println!("  mail                     (no server: invitations are links to pass on)")
        }
    }
    println!(
        "  server.secure_cookies    {:?}",
        config.server.secure_cookies
    );
    println!(
        "  server.trusted_proxies   {}",
        if config.server.trusted_proxies.is_empty() {
            "none".to_string()
        } else {
            let all: Vec<String> = config
                .server
                .trusted_proxies
                .iter()
                .map(|p| p.to_string())
                .collect();
            all.join(", ")
        }
    );
    println!(
        "  server.data_dir          {}",
        config.server.data_dir.as_deref().unwrap_or("not set")
    );
    println!(
        "  first administrator      {}",
        config
            .instance
            .first_admin
            .as_ref()
            .map_or("not configured", |(email, _)| email.as_str())
    );
    let Some(d) = &config.database else {
        println!("  database                 not configured");
        println!("database: not checked, none is configured");
        return false;
    };
    println!(
        "  database                 {}:{} / {}",
        d.host, d.port, d.name
    );
    println!(
        "  database.superuser       {}",
        d.superuser
            .as_ref()
            .map_or("not configured", |(u, _)| u.as_str())
    );
    println!("  role passwords           set (not shown)");
    println!(
        "  database.tls             {}{}",
        match d.tls {
            no50kyear_core::config::Tls::Off => "off",
            no50kyear_core::config::Tls::Prefer =>
                "prefer (used if the server offers it, certificate not checked)",
            no50kyear_core::config::Tls::Verify => "verify (certificate and host name checked)",
        },
        d.ca_file
            .as_ref()
            .map_or(String::new(), |f| format!(", CA from {f}"))
    );
    println!(
        "  database.pool            {} connections, statement timeout {}",
        d.pool,
        match d.statement_timeout {
            0 => "none".to_string(),
            n => format!("{n} s"),
        }
    );
    println!(
        "  ai                       {}",
        match &config.ai {
            None => "off".to_string(),
            Some(ai) => format!(
                "{}, model {} at {}, key {}{}",
                ai.provider.name(),
                ai.model,
                ai.base_url,
                if ai.api_key.is_some() {
                    "set (not shown)"
                } else {
                    "none"
                },
                ai.reasoning_effort
                    .as_ref()
                    .map_or(String::new(), |e| format!(", effort {e}"))
            ),
        }
    );
    let db = match connect(d).await {
        Ok(db) => db,
        Err(Failure(_, message)) => {
            println!("database: FAILED: {message}");
            return false;
        }
    };
    println!("database: ok (connected as no50kyear_app, PostgreSQL 18 or newer)");
    let ok = match migration_state(&db).await {
        Ok(state) if state.up_to_date() => {
            println!(
                "migrations: ok (at {})",
                state.applied.last().copied().unwrap_or(0)
            );
            true
        }
        Ok(state) => {
            println!(
                "migrations: {} pending {:?}; run `no50kyear migrate`",
                state.pending.len(),
                state.pending
            );
            false
        }
        Err(Failure(_, message)) => {
            println!("migrations: FAILED: {message}");
            false
        }
    };
    let prepared = installation(&db, config).await;
    db.close().await;
    ok && prepared
}

/// Asks the server of this configuration for `/healthz`. No database, no
/// output: the exit code is the answer (0 alive, 1 not).
async fn alive(config: &Config) -> Result<(), Failure> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut address = config.server.listen;
    // A server that listens on every address is asked on the local one.
    if address.ip().is_unspecified() {
        address.set_ip(if address.is_ipv4() {
            std::net::Ipv4Addr::LOCALHOST.into()
        } else {
            std::net::Ipv6Addr::LOCALHOST.into()
        });
    }
    let asked = async {
        let mut stream = tokio::net::TcpStream::connect(address).await?;
        stream
            .write_all(b"GET /healthz HTTP/1.0\r\nHost: localhost\r\n\r\n")
            .await?;
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).await?;
        Ok::<_, std::io::Error>(answer)
    };
    let answer = tokio::time::timeout(std::time::Duration::from_secs(3), asked).await;
    match answer {
        Ok(Ok(bytes))
            if bytes.starts_with(b"HTTP/1.0 200") || bytes.starts_with(b"HTTP/1.1 200") =>
        {
            Ok(())
        }
        Ok(Ok(_)) => Err(Failure(
            1,
            format!("the server at {address} does not answer /healthz with 200"),
        )),
        Ok(Err(e)) => Err(Failure(1, format!("no server at {address}: {e}"))),
        Err(_) => Err(Failure(
            1,
            format!("the server at {address} did not answer within 3 s"),
        )),
    }
}

/// What `doctor` checks beyond the migrations: that the database is set up
/// the way the permission model needs it (ADR 1, ADR 2 §7), and room on disk.
async fn installation(db: &Db, config: &Config) -> bool {
    let mut ok = true;
    let mut owner = match db.owner().acquire().await {
        Ok(owner) => owner,
        Err(e) => {
            println!("privileges: FAILED: cannot connect as no50kyear_owner: {e}");
            return false;
        }
    };
    // What only a superuser can provide.
    match bootstrap::missing(&mut owner).await {
        Ok(missing) if missing.is_empty() => {
            println!(
                "privileges: ok (extensions, no50kyear_owner bypasses row-level security, PUBLIC revoked)"
            )
        }
        Ok(missing) => {
            ok = false;
            println!("privileges: a superuser has to run:");
            for statement in missing {
                println!("  {statement}");
            }
        }
        Err(e) => {
            ok = false;
            println!("privileges: FAILED: {e}");
        }
    }
    // The roles of request traffic must stay small: injected SQL can do what they can.
    let too_strong: Result<Vec<String>, sqlx::Error> = sqlx::query_scalar(
        "SELECT rolname::text FROM pg_roles WHERE rolname IN ('no50kyear_app', 'no50kyear_auth') \
         AND (rolsuper OR rolbypassrls OR rolcreaterole OR rolcreatedb OR pg_has_role(oid, 'no50kyear_owner', 'MEMBER')) \
         ORDER BY rolname",
    )
    .fetch_all(&mut *owner)
    .await;
    match too_strong {
        Ok(roles) if roles.is_empty() => {
            println!(
                "roles: ok (no50kyear_app and no50kyear_auth are plain logins, not members of no50kyear_owner)"
            )
        }
        Ok(roles) => {
            ok = false;
            println!(
                "roles: {} must be a plain login role: no superuser, BYPASSRLS, CREATEROLE, CREATEDB, not a member of no50kyear_owner",
                roles.join(", ")
            );
        }
        Err(e) => {
            ok = false;
            println!("roles: FAILED: {e}");
        }
    }
    // Every table of the catalog and of every workspace: row-level security enabled and forced.
    let open: Result<Vec<String>, sqlx::Error> = sqlx::query_scalar(
        "SELECT n.nspname || '.' || c.relname FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE c.relkind IN ('r', 'p') AND NOT c.relispartition \
           AND (n.nspname = 'meta' OR n.nspname ~ '^ws_[0-9]+$') \
           AND NOT (c.relrowsecurity AND c.relforcerowsecurity) ORDER BY 1",
    )
    .fetch_all(&mut *owner)
    .await;
    match open {
        Ok(tables) if tables.is_empty() => {
            println!(
                "row-level security: ok (enabled and forced on every table of meta and of the workspaces)"
            )
        }
        Ok(tables) => {
            ok = false;
            println!(
                "row-level security: NOT forced on {} table(s):",
                tables.len()
            );
            for table in tables.iter().take(20) {
                println!("  {table}");
            }
        }
        Err(e) => {
            ok = false;
            println!("row-level security: FAILED: {e}");
        }
    }
    let failed: Result<i64, sqlx::Error> =
        sqlx::query_scalar("SELECT count(*) FROM meta.structure_followup WHERE state = 'failed'")
            .fetch_one(&mut *owner)
            .await;
    match failed {
        Ok(0) => println!("structure follow-ups: ok (none failed)"),
        Ok(n) => {
            // Not a broken installation: an administrator of the workspace has to look at them.
            println!("structure follow-ups: {n} failed; see \"Structure changes\" in the workspace")
        }
        Err(e) => {
            ok = false;
            println!("structure follow-ups: FAILED: {e}");
        }
    }
    // Room where No50kyear writes: its data directory, or where it runs.
    let place = config.server.data_dir.clone().unwrap_or_else(|| ".".into());
    match fs4::available_space(&place) {
        Ok(bytes) => {
            let free = bytes / (1024 * 1024);
            if free < 1024 {
                ok = false;
                println!("disk space: only {free} MiB free in {place}");
            } else {
                println!("disk space: ok ({} GiB free in {place})", free / 1024);
            }
        }
        Err(e) => {
            ok = false;
            println!("disk space: FAILED: {place}: {e}");
        }
    }
    // The store of uploaded files: written to, read from and cleaned up once.
    if config.files.s3.is_none() && config.files.dir.is_none() {
        println!("files: no store configured; uploads are refused");
    } else {
        let checked = match file_store(config) {
            Ok(files) => files.check().await,
            Err(Failure(_, problem)) => Err(problem),
        };
        match checked {
            Ok(()) => println!("files: ok"),
            Err(problem) => {
                ok = false;
                println!("files: FAILED: {problem}");
            }
        }
    }
    // The instance key (plan 8.1): read, or to be made with the first start.
    match config.instance.key_file.as_deref() {
        None => println!(
            "instance key: none (no instance.key_file and no data directory); connections keep no credentials"
        ),
        Some(path) => match std::fs::read_to_string(path) {
            Ok(text) if no50kyear_core::seal::Key::from_text(&text).is_some() => {
                println!("instance key: ok ({path}; keep a copy with the backups of the database)")
            }
            Ok(_) => {
                ok = false;
                println!(
                    "instance key: FAILED: {path} does not hold a key (64 hexadecimal digits)"
                );
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                println!("instance key: not there yet; the server makes {path} when it starts")
            }
            Err(e) => {
                ok = false;
                println!("instance key: FAILED: cannot read {path}: {e}");
            }
        },
    }
    // Server scripts (plan 6.3): a runtime made and a script run, if on.
    let scripts = &config.scripts;
    if scripts.server {
        match server_scripts_check(scripts).await {
            Ok(()) => println!(
                "server scripts: ok ({} at once; {} ms of JavaScript, {} ms in all, {} MB, {} KB of stack each)",
                scripts.pool, scripts.cpu_ms, scripts.wall_ms, scripts.memory_mb, scripts.stack_kb
            ),
            Err(problem) => {
                ok = false;
                println!("server scripts: FAILED: {problem}");
            }
        }
    } else {
        println!("server scripts: off (scripts.server)");
    }
    ok
}

/// Runs `return 1 + 1` in a runtime with the configured limits.
async fn server_scripts_check(scripts: &no50kyear_core::config::Scripts) -> Result<(), String> {
    use no50kyear_script::server::{Host, Limits, Outcome, Pool, Refused};
    struct Nothing;
    impl Host for Nothing {
        async fn call(
            &mut self,
            op: &str,
            _: serde_json::Value,
        ) -> Result<serde_json::Value, Refused> {
            Err(Refused {
                code: "script.unknown".into(),
                message: format!("no {op}"),
            })
        }
    }
    let pool = Pool::new(1, Limits::of(scripts)).await?;
    match pool.invoke("", "return 1 + 1;", &mut Nothing).await {
        Outcome::Done(value) if value == serde_json::json!(2) => Ok(()),
        other => Err(format!("a script of one line ended so: {other:?}")),
    }
}

/// Writes the backup of a workspace and says where it is.
async fn backup(config: &Config, workspace: i64, out: Option<String>) -> Result<(), Failure> {
    let (db, _) = ready(config).await?;
    let files = file_store(config)?;
    let path = match (out, &config.backup.dir) {
        (Some(out), _) => std::path::PathBuf::from(out),
        (None, Some(dir)) => {
            no50kyear_files::backup::backup_path(std::path::Path::new(dir), workspace)
        }
        (None, None) => {
            return Err(Failure(
                EXIT_CONFIG,
                "say where the backup goes with --out FILE, or set backup.dir (NO50KYEAR_BACKUP_DIR) or server.data_dir (NO50KYEAR_DATA_DIR)".into(),
            ));
        }
    };
    let written = files.backup(&db, workspace, &path).await.map_err(|e| {
        let code = if e.kind == no50kyear_core::ErrorKind::NotFound {
            EXIT_CONFIG
        } else {
            1
        };
        Failure(
            code,
            format!(
                "backup of workspace {workspace} failed: {} ({:?})",
                e.code,
                std::error::Error::source(&e)
            ),
        )
    })?;
    db.close().await;
    println!(
        "backup of workspace {workspace} written to {}: {} bytes, {} of {} files",
        path.display(),
        written.bytes,
        written.files,
        written.documents
    );
    Ok(())
}

/// Where a restore puts the backup.
enum Target {
    /// A new workspace of this organization, under this name if one is
    /// given; adopted by whoever restores it if the flag says so.
    New(i64, Option<String>, bool),
    /// In the place of what this workspace holds.
    Replace(i64),
}

/// Restores a backup, in the name of an administrator.
async fn restore(config: &Config, file: &str, target: Target, acting: &str) -> Result<(), Failure> {
    let (db, _) = ready(config).await?;
    let files = file_store(config)?;
    let auth = no50kyear_auth::Auth::new(db.clone(), no50kyear_auth::Settings::default());
    let told = |e: no50kyear_core::Error| {
        Failure(
            if e.kind == no50kyear_core::ErrorKind::Internal {
                1
            } else {
                EXIT_CONFIG
            },
            format!(
                "restore failed: {} ({:?})",
                e.code,
                std::error::Error::source(&e)
            ),
        )
    };
    let who = auth.act_as(acting).await.map_err(|_| {
        Failure(
            EXIT_CONFIG,
            format!("--as {acting}: there is no active user with this address"),
        )
    })?;
    let path = std::path::Path::new(file);
    let done = match &target {
        Target::New(organization, name, false) => {
            files
                .restore(&db, &who, path, *organization, name.as_deref())
                .await
        }
        Target::New(organization, name, true) => match std::fs::File::open(path) {
            Ok(file) => {
                files
                    .restore_from(&db, &who, file, *organization, name.as_deref(), true)
                    .await
            }
            Err(_) => Err(no50kyear_core::Error::new(
                no50kyear_core::ErrorKind::NotFound,
                "restore.no_such_file",
            )),
        },
        Target::Replace(workspace) => files.restore_over(&db, &who, path, *workspace).await,
    };
    // The session of the command ends with it, whatever happened.
    let _ = auth.end(&who).await;
    let restored = done.map_err(told)?;
    db.close().await;
    println!(
        "restored {} workspace {}: {} tables, {} records, {} history entries, {} files",
        match target {
            Target::New(..) => "as",
            Target::Replace(_) => "over",
        },
        restored.loaded.workspace,
        restored.loaded.tables,
        restored.loaded.records,
        restored.loaded.history,
        restored.files
    );
    for note in &restored.notes {
        println!("  not carried over: {note}");
    }
    Ok(())
}

async fn bundle(config: &Config, command: BundleCommand) -> Result<(), Failure> {
    let (db, _) = ready(config).await?;
    let files = file_store(config)?;
    let auth = no50kyear_auth::Auth::new(db.clone(), no50kyear_auth::Settings::default());
    let told = |e: no50kyear_core::Error| {
        Failure(
            if e.kind == no50kyear_core::ErrorKind::Internal {
                1
            } else {
                EXIT_CONFIG
            },
            format!(
                "bundle failed: {} {:?} ({:?})",
                e.code,
                e.params,
                std::error::Error::source(&e)
            ),
        )
    };
    let acting = match &command {
        BundleCommand::Export { acting, .. } | BundleCommand::Import { acting, .. } => {
            acting.clone()
        }
    };
    let who = auth.act_as(&acting).await.map_err(|_| {
        Failure(
            EXIT_CONFIG,
            format!("--as {acting}: there is no active user with this address"),
        )
    })?;
    let done = match command {
        BundleCommand::Export {
            workspace,
            app,
            out,
            data,
            ..
        } => files
            .export_app(&db, &who, workspace, &app, data)
            .await
            .and_then(|bytes| {
                std::fs::write(&out, &bytes).map_err(no50kyear_core::Error::internal)?;
                Ok(format!("wrote the bundle of app {app} to {out} ({} bytes)", bytes.len()))
            }),
        BundleCommand::Import {
            file,
            workspace,
            into: Some(app),
            ..
        } => match std::fs::File::open(&file) {
            Ok(content) => no50kyear_ddl::restore::import_over(&db, &who, content, workspace, &app)
                .await
                .map(|compared| {
                    let mut said = format!("imported over app {app} of workspace {workspace}:");
                    for item in compared.items.iter().filter(|i| {
                        i.status != no50kyear_ddl::bundle::Status::Same
                    }) {
                        said.push_str(&format!(
                            "\n  {} {}{} {}",
                            item.kind.as_str(),
                            item.table.as_deref().map(|t| format!("{t}.")).unwrap_or_default(),
                            item.name,
                            item.status.as_str()
                        ));
                    }
                    said
                }),
            Err(_) => Err(no50kyear_core::Error::new(
                no50kyear_core::ErrorKind::NotFound,
                "restore.no_such_file",
            )),
        },
        BundleCommand::Import {
            file,
            workspace,
            name,
            ..
        } => match std::fs::File::open(&file) {
            Ok(content) => files
                .import_app(&db, &who, content, workspace, name.as_deref(), true)
                .await
                .map(|(restored, app)| {
                    let mut said = format!(
                        "imported as app {app} of workspace {workspace}: {} tables, {} records, {} files",
                        restored.loaded.tables, restored.loaded.records, restored.files
                    );
                    for note in &restored.notes {
                        said.push_str(&format!("\n  not carried over: {note}"));
                    }
                    said
                }),
            Err(_) => Err(no50kyear_core::Error::new(
                no50kyear_core::ErrorKind::NotFound,
                "restore.no_such_file",
            )),
        },
    };
    let _ = auth.end(&who).await;
    let said = done.map_err(told)?;
    db.close().await;
    println!("{said}");
    Ok(())
}

/// `no50kyear service …` (Windows, PROGRESS Q163).
#[cfg(windows)]
fn service(
    config: &Config,
    file: Option<&std::path::Path>,
    command: ServiceCommand,
) -> Result<(), Failure> {
    match command {
        ServiceCommand::Install { account } => {
            let Some(file) = file else {
                return Err(Failure(
                    EXIT_CONFIG,
                    "give the configuration file with --config: the service reads its settings from it".into(),
                ));
            };
            let said = winservice::install(file, account.as_deref()).map_err(|e| Failure(1, e))?;
            println!("{said}");
            Ok(())
        }
        ServiceCommand::Uninstall => {
            let said = winservice::uninstall().map_err(|e| Failure(1, e))?;
            println!("{said}");
            Ok(())
        }
        ServiceCommand::Run => {
            // No console: the log goes to no50kyear.log in the data directory.
            let log = config.server.data_dir.as_ref().and_then(|dir| {
                std::fs::create_dir_all(dir).ok()?;
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(std::path::Path::new(dir).join("no50kyear.log"))
                    .ok()
            });
            init_logging_to(config, log);
            let config = config.clone();
            let work = Box::pin(async move {
                // As the systemd unit: migrate, then serve.
                let done = match run_migrations(&config, false, false).await {
                    Ok(()) => serve(&config).await,
                    Err(e) => Err(e),
                };
                match done {
                    Ok(()) => 0,
                    Err(Failure(code, message)) => {
                        tracing::error!(%message, "the service stops");
                        code.max(1)
                    }
                }
            });
            match winservice::run(work).map_err(|e| Failure(1, e))? {
                0 => Ok(()),
                code => Err(Failure(
                    code,
                    "the service stopped with an error; see no50kyear.log in the data directory"
                        .into(),
                )),
            }
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    // Before there is a configuration: setup writes it.
    if matches!(cli.command, Command::Setup) {
        return match setup::run(cli.config.as_deref()).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(Failure(code, message)) => {
                eprint!("{message}");
                ExitCode::from(code)
            }
        };
    }
    let (config, origin) = match settings::load(cli.config.as_deref()) {
        Ok(found) => found,
        Err(e) => {
            eprint!("{e:#}");
            return ExitCode::from(EXIT_CONFIG);
        }
    };
    let result = match cli.command {
        Command::Doctor { alive: true } => alive(&config).await,
        Command::Doctor { alive: false } => {
            if doctor(&config, &origin).await {
                Ok(())
            } else {
                Err(Failure(1, "doctor found problems".into()))
            }
        }
        Command::Migrate { check, no_backup } => run_migrations(&config, check, no_backup).await,
        Command::Backup { workspace, out } => backup(&config, workspace, out).await,
        Command::Bundle(command) => bundle(&config, command).await,
        Command::Restore {
            file,
            organization,
            replace,
            acting,
            name,
            adopt,
        } => {
            let target = match (replace, organization) {
                (Some(workspace), _) => Target::Replace(workspace),
                (None, Some(organization)) => Target::New(organization, name, adopt),
                // clap asks for one of the two.
                (None, None) => Target::New(0, name, adopt),
            };
            restore(&config, &file, target, &acting).await
        }
        Command::Init { print_sql: true } => match database(&config) {
            Ok(db) => {
                print!("{}", bootstrap::sql_for_dba(db));
                Ok(())
            }
            Err(e) => Err(e),
        },
        Command::Init { print_sql: false } => bootstrap::run(&config).await,
        Command::Serve { init } => {
            // The bootstrap prints plain lines; the log starts after it.
            let prepared = if init {
                bootstrap::run(&config).await
            } else {
                Ok(())
            };
            match prepared {
                Ok(()) => {
                    init_logging(&config);
                    serve(&config).await
                }
                Err(e) => Err(e),
            }
        }
        Command::Worker => {
            init_logging(&config);
            worker(&config).await
        }
        Command::Admin { task } => admin(&config, task).await,
        #[cfg(windows)]
        Command::Service(command) => service(&config, cli.config.as_deref(), command),
        Command::Setup => Ok(()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure(code, message)) => {
            eprintln!("error: {message}");
            ExitCode::from(code)
        }
    }
}
