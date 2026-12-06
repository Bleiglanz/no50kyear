// SPDX-License-Identifier: MIT OR Apache-2.0

//! Configuration: a TOML file, overridden by environment variables (ADR 5).
//!
//! This module parses and validates; reading the file and the environment is
//! handed in through [`Source`], so nothing here does I/O.

use serde::Deserialize;
use std::fmt;
use std::net::SocketAddr;

/// Where values outside the TOML text come from.
pub trait Source {
    fn var(&self, name: &str) -> Option<String>;
    fn read_file(&self, path: &str) -> Result<String, String>;
}

/// A value that must not appear in logs or in `no50kyear doctor`.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// A secret from elsewhere than the configuration (a test harness).
    pub fn new(value: impl Into<String>) -> Secret {
        Secret(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub server: Server,
    /// None: no database configured. Commands that need one say so.
    pub database: Option<Database>,
    pub log: Log,
    pub instance: Instance,
    pub jobs: Jobs,
    pub session: Session,
    /// None: no mail server configured; nothing is sent.
    pub mail: Option<Mail>,
    pub files: Files,
    pub backup: Backup,
    /// None: no tile source; a location is typed, there is no map (plan 3.5:
    /// an installation without internet works as it is).
    pub map: Option<Map>,
    pub scripts: Scripts,
    pub automations: Automations,
    /// None: no single sign-on; people log in with a password (plan 8.4).
    pub oidc: Option<Oidc>,
    /// None: no language model; the AI module is off (plan 5.9).
    pub ai: Option<Ai>,
}

/// The language model of the AI module (plan 5.9, PROGRESS Q164): any
/// endpoint that speaks the OpenAI chat completions API — a hosted one or
/// a local one (Ollama, llama.cpp, vLLM) for installations without
/// internet. The address is the operator's, so it may be private.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ai {
    /// Which API the endpoint speaks.
    pub provider: AiProvider,
    /// The base address. OpenAI: up to and with `/v1`, requests go to
    /// `<base_url>/chat/completions`; Anthropic: `https://api.anthropic.com`
    /// unless set, requests go to `<base_url>/v1/messages`.
    pub base_url: String,
    pub model: String,
    /// Sent as `Authorization: Bearer`; None for an endpoint without one.
    pub api_key: Option<Secret>,
    /// Seconds a request may take.
    pub timeout_s: u32,
    /// The longest answer asked for, in tokens.
    pub max_output_tokens: u32,
    /// Requests of one workspace in an hour; a workspace may set fewer.
    pub per_hour: u32,
    /// How hard the model thinks before it answers. OpenAI:
    /// `reasoning_effort` (`none`, `minimal`, `low`, `medium`, `high`);
    /// Anthropic: `output_config.effort` (`low`, `medium`, `high`, `xhigh`,
    /// `max`). None: not sent, the endpoint decides.
    pub reasoning_effort: Option<String>,
}

/// The API a language model endpoint speaks (PROGRESS Q165).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiProvider {
    /// The OpenAI chat completions API: hosted services and local servers
    /// (Ollama, llama.cpp, vLLM).
    OpenAi,
    /// Anthropic's Messages API (Claude).
    Anthropic,
}

impl AiProvider {
    pub fn name(self) -> &'static str {
        match self {
            AiProvider::OpenAi => "openai",
            AiProvider::Anthropic => "anthropic",
        }
    }
}

/// The model asked when Claude is configured without one.
pub const ANTHROPIC_MODEL: &str = "claude-opus-5-5";

/// The OpenID Connect provider people log in with (plan 8.4, PROGRESS Q157).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Oidc {
    /// The issuer as the provider names itself (`iss`); its discovery
    /// document is `<issuer>/.well-known/openid-configuration`.
    pub issuer: String,
    pub client_id: String,
    /// None: a public client (PKCE only).
    pub client_secret: Option<Secret>,
    /// What the button on the login page names (`Company account`).
    pub name: String,
    /// Scopes asked for besides `openid email profile`.
    pub scopes: Vec<String>,
    /// The claim of the ID token that lists a person's groups; None: groups
    /// are not read and no membership is given by them.
    pub groups_claim: Option<String>,
    /// Whether a person the provider vouches for gets an account here when
    /// none has the address; off: only people with an account log in.
    pub create_accounts: bool,
    /// Whether the address counts only if the provider says it is
    /// verified (`email_verified`); on unless switched off.
    pub require_verified_email: bool,
    /// Who may still log in with a password.
    pub password_login: PasswordLogin,
}

/// Who logs in with a password while single sign-on is configured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordLogin {
    Everyone,
    /// Administrators of the instance only: the break-glass way in.
    Admins,
}

/// How far the automations of one write go (plan 6.2, step6-goal.md Q6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Automations {
    /// How many writes deep a change made by an automation triggers
    /// automations again; one deeper is refused.
    pub depth: u32,
    /// Most actions one write and what it triggers run.
    pub actions: u32,
}

impl Default for Automations {
    fn default() -> Self {
        Automations {
            depth: 3,
            actions: 200,
        }
    }
}

/// What the scripts of apps may reach outside (plan 5.5, `nx.http`), and
/// whether and how scripts run on the server (plan 6.3, step6-goal.md Q2,
/// Q17).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scripts {
    /// The addresses `nx.http` may call, each the beginning of one: scheme,
    /// host, port if not the usual one, and a path below which every address
    /// is allowed (`https://api.example.org/v2/`). Empty: none at all.
    pub http_allow: Vec<String>,
    /// Whether a host name of `http_allow` may lead to a private address
    /// (`http.allow_private`, plan 8.2); off, such a request is refused.
    pub http_private: bool,
    /// Whether scripts run on the server (off unless the operator says so).
    pub server: bool,
    /// How many server scripts run at once in a process.
    pub pool: u32,
    /// Limits of one invocation: JavaScript time and wall time in
    /// milliseconds, memory in MB, stack in KB.
    pub cpu_ms: u32,
    pub wall_ms: u32,
    pub memory_mb: u32,
    pub stack_kb: u32,
}

impl Default for Scripts {
    fn default() -> Self {
        Scripts {
            http_allow: Vec::new(),
            http_private: false,
            server: false,
            pool: 2,
            cpu_ms: 1000,
            wall_ms: 5000,
            memory_mb: 32,
            stack_kb: 512,
        }
    }
}

/// Where the pictures of a map come from (plan 3.5): a tile server the
/// browsers of the users reach — a public one, or one of the organisation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Map {
    /// The address of a tile, with `{z}`, `{x}` and `{y}` in it
    /// (`https://tile.openstreetmap.org/{z}/{x}/{y}.png`).
    pub tiles: String,
    /// What the tile source asks to be shown with its map, as text.
    pub attribution: String,
}

/// Where the backups of workspaces go, and how many of each are kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backup {
    /// None: no nightly backup, and `no50kyear backup` needs `--out`.
    pub dir: Option<String>,
    /// The newest backups of a workspace that the nightly job keeps.
    pub keep: u32,
}

/// Where uploaded files are kept, and how large one may be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Files {
    /// A directory of this machine. None, and no bucket either: there is
    /// no store, and uploads are refused.
    pub dir: Option<String>,
    /// A bucket of an S3-compatible service, instead of a directory.
    pub s3: Option<S3>,
    /// The largest file that is accepted, in bytes.
    pub max_bytes: u64,
    /// A program that checks every upload (FINAL-project §9: the optional
    /// malware-scan hook, PROGRESS Q159 h): the file comes on its standard
    /// input; exit 0 is clean, 1 is refused, anything else is a failure and
    /// refuses the file too. Program and arguments split at spaces.
    pub scan_command: Option<String>,
}

/// A bucket of an S3-compatible object store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S3 {
    pub bucket: String,
    /// The address of the service, for everything that is not AWS itself
    /// (`https://s3.example.org`, `http://minio:9000`). With it, the
    /// bucket is addressed in the path.
    pub endpoint: Option<String>,
    pub region: String,
    pub access_key: String,
    pub secret_key: Secret,
}

/// The SMTP server No50kyear sends through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mail {
    pub host: String,
    pub port: u16,
    pub security: MailSecurity,
    /// User and password, if the server asks for them.
    pub login: Option<(String, Secret)>,
    /// The address mails come from.
    pub from: String,
    /// The most mails one workspace sends in an hour (step6-goal.md Q10);
    /// more wait in the queue.
    pub per_hour: u32,
}

/// How the connection to the mail server is protected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailSecurity {
    /// TLS from the first byte (port 465).
    Tls,
    /// A plain connection that must be upgraded with STARTTLS (port 587).
    StartTls,
    /// No TLS: for a relay on this machine or a private network.
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub listen: SocketAddr,
    pub secure_cookies: SecureCookies,
    /// Reverse proxies whose `X-Forwarded-For` is believed (Q59). Empty: the
    /// address of the connection is the client.
    pub trusted_proxies: Vec<std::net::IpAddr>,
    /// Where No50kyear keeps files of its own (generated role passwords, later
    /// the key file and local blobs). None: nothing is written.
    pub data_dir: Option<String>,
    /// The address people reach this instance at, without a slash at the
    /// end (`https://data.example.org`). Needed for links in mails.
    pub public_url: Option<String>,
    /// Where `GET /metrics` (Prometheus) is served; never the address of
    /// the pages. None: nowhere.
    pub metrics_listen: Option<SocketAddr>,
    /// Who runs this instance and how to reach them, as the operator
    /// writes it: shown under the login (some laws, the German one among
    /// them, want a site to say so). None: nothing is shown.
    pub imprint: Option<String>,
}

/// Longest text of `server.imprint`, in characters.
pub const IMPRINT_MAX: usize = 1000;

/// Whether the session cookie gets the `Secure` attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecureCookies {
    /// When the request arrived over HTTPS according to `X-Forwarded-Proto`.
    Auto,
    Always,
    Never,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// A browser session ends after this many hours without a request.
    pub idle_hours: u32,
    /// A browser session ends this many days after the login, whatever happens.
    pub absolute_days: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Database {
    pub host: String,
    pub port: u16,
    pub name: String,
    pub owner_password: Secret,
    pub app_password: Secret,
    pub auth_password: Secret,
    /// Optional: lets `init` create roles, database and extensions.
    pub superuser: Option<(String, Secret)>,
    /// How the connection to the server is protected (ADR 5 §5).
    pub tls: Tls,
    /// The CA certificate to trust; None: the certificate store of the operating system.
    pub ca_file: Option<String>,
    /// Connections of the pool that serves requests and jobs (`no50kyear_app`).
    pub pool: u32,
    /// Longest a statement of a request or a job may run, in seconds; 0: no
    /// limit. Structure changes and maintenance (the owner) have none.
    pub statement_timeout: u32,
}

/// Connections of the request pool unless the configuration says otherwise
/// (PROGRESS Q158).
pub const POOL_DEFAULT: u32 = 10;
/// Seconds a statement of a request or a job may run (PROGRESS Q158).
pub const STATEMENT_TIMEOUT_DEFAULT: u32 = 0;

/// TLS to the database server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tls {
    /// No TLS: for a server on a private network between containers.
    Off,
    /// TLS if the server offers it, without checking its certificate.
    Prefer,
    /// TLS with a certificate that is valid for the host name; else no connection.
    Verify,
}

/// Whether a database host is this machine: a socket directory, `localhost`
/// or a loopback address. Everything else gets verified TLS by default.
fn is_local(host: &str) -> bool {
    host.starts_with('/')
        || host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    Text,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Log {
    pub level: LogLevel,
    pub format: LogFormat,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instance {
    /// Language for visitors without a profile and without a usable Accept-Language (ADR 8).
    pub default_locale: String,
    /// The first administrator, created by `no50kyear init` while there is no
    /// user at all (ADR 5 §2): address and password.
    pub first_admin: Option<(String, Secret)>,
    /// The file of the instance key that seals secrets kept in the
    /// database (connector credentials, plan 8.1): given, or
    /// `instance.key` in the data directory. None: no key, and nothing
    /// secret can be kept.
    pub key_file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Jobs {
    /// Jobs a process runs at the same time. 0 in `serve` means: no workers
    /// in the web process, `no50kyear worker` runs elsewhere.
    pub workers: u32,
    /// Jobs of one workspace that run at the same time, over all processes.
    pub per_workspace: u32,
}

/// Everything that is wrong with a configuration, not just the first finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    pub problems: Vec<String>,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "the configuration is not valid:")?;
        for p in &self.problems {
            writeln!(f, "  - {p}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ConfigError {}

// ---------------------------------------------------------------- file format

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawFile {
    #[serde(default)]
    server: RawServer,
    #[serde(default)]
    database: RawDatabase,
    #[serde(default)]
    log: RawLog,
    #[serde(default)]
    instance: RawInstance,
    #[serde(default)]
    jobs: RawJobs,
    #[serde(default)]
    session: RawSession,
    #[serde(default)]
    mail: RawMail,
    #[serde(default)]
    files: RawFiles,
    #[serde(default)]
    backup: RawBackup,
    #[serde(default)]
    map: RawMap,
    #[serde(default)]
    scripts: RawScripts,
    #[serde(default)]
    http: RawHttp,
    #[serde(default)]
    automations: RawAutomations,
    #[serde(default)]
    oidc: RawOidc,
    #[serde(default)]
    ai: RawAi,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawAi {
    provider: Option<String>,
    base_url: Option<String>,
    model: Option<String>,
    api_key: Option<String>,
    api_key_file: Option<String>,
    timeout_s: Option<i64>,
    max_output_tokens: Option<i64>,
    per_hour: Option<i64>,
    reasoning_effort: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawOidc {
    issuer: Option<String>,
    client_id: Option<String>,
    client_secret: Option<String>,
    client_secret_file: Option<String>,
    name: Option<String>,
    scopes: Option<Vec<String>>,
    groups_claim: Option<String>,
    create_accounts: Option<bool>,
    require_verified_email: Option<bool>,
    password_login: Option<String>,
}

/// What leaves the server (plan 6.4b, step6-goal.md Q14): one list for
/// `nx.http` and outbound webhooks. `scripts.http_allow` is its old name.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawHttp {
    allow: Option<Vec<String>>,
    allow_private: Option<bool>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawAutomations {
    depth: Option<i64>,
    actions: Option<i64>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawScripts {
    http_allow: Option<Vec<String>>,
    server: Option<bool>,
    pool: Option<i64>,
    cpu_ms: Option<i64>,
    wall_ms: Option<i64>,
    memory_mb: Option<i64>,
    stack_kb: Option<i64>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawMap {
    tiles: Option<String>,
    attribution: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawBackup {
    dir: Option<String>,
    keep: Option<i64>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawFiles {
    dir: Option<String>,
    max_mb: Option<i64>,
    s3_bucket: Option<String>,
    s3_endpoint: Option<String>,
    s3_region: Option<String>,
    s3_access_key: Option<String>,
    s3_secret_key: Option<String>,
    s3_secret_key_file: Option<String>,
    scan_command: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawMail {
    host: Option<String>,
    port: Option<i64>,
    security: Option<String>,
    user: Option<String>,
    password: Option<String>,
    password_file: Option<String>,
    from: Option<String>,
    per_hour: Option<i64>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawServer {
    listen: Option<String>,
    secure_cookies: Option<String>,
    trusted_proxies: Option<Vec<String>>,
    data_dir: Option<String>,
    public_url: Option<String>,
    metrics_listen: Option<String>,
    imprint: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawDatabase {
    host: Option<String>,
    port: Option<i64>,
    name: Option<String>,
    superuser: Option<String>,
    superuser_password: Option<String>,
    superuser_password_file: Option<String>,
    tls: Option<String>,
    ca_file: Option<String>,
    owner_password: Option<String>,
    owner_password_file: Option<String>,
    app_password: Option<String>,
    app_password_file: Option<String>,
    auth_password: Option<String>,
    auth_password_file: Option<String>,
    pool: Option<i64>,
    statement_timeout: Option<i64>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawLog {
    level: Option<String>,
    format: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawInstance {
    default_locale: Option<String>,
    admin_email: Option<String>,
    admin_password: Option<String>,
    admin_password_file: Option<String>,
    key_file: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawJobs {
    workers: Option<i64>,
    per_workspace: Option<i64>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawSession {
    idle_hours: Option<i64>,
    absolute_days: Option<i64>,
}

// ---------------------------------------------------------------- loading

struct Loader<'a> {
    src: &'a dyn Source,
    problems: Vec<String>,
}

impl Loader<'_> {
    /// A small whole number between `min` and 64.
    fn count(&mut self, env: &str, file: Option<i64>, key: &str, default: u32, min: u32) -> u32 {
        self.number(env, file, key, default, min, 64)
    }

    /// A whole number between `min` and `max`.
    fn number(
        &mut self,
        env: &str,
        file: Option<i64>,
        key: &str,
        default: u32,
        min: u32,
        max: u32,
    ) -> u32 {
        let text = self.plain(env, file.map(|n| n.to_string()));
        match text.as_deref().map(str::parse::<u32>) {
            None => default,
            Some(Ok(n)) if (min..=max).contains(&n) => n,
            Some(_) => {
                self.problems.push(format!(
                    "{key} ({env}): \"{}\" is not a number between {min} and {max}",
                    text.as_deref().unwrap_or_default()
                ));
                default
            }
        }
    }

    /// Yes or no: `true` / `false` (also `1`, `yes`, `on` and their
    /// opposites) in the environment, a boolean in the file.
    fn flag(&mut self, env: &str, file: Option<bool>, key: &str, default: bool) -> bool {
        match self.src.var(env) {
            Some(text) => match text.trim().to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" | "on" => true,
                "false" | "0" | "no" | "off" => false,
                "" => file.unwrap_or(default),
                other => {
                    self.problems
                        .push(format!("{key} ({env}): \"{other}\" is not true or false"));
                    default
                }
            },
            None => file.unwrap_or(default),
        }
    }

    /// Environment first, then the file.
    fn plain(&mut self, env: &str, file: Option<String>) -> Option<String> {
        self.src.var(env).filter(|v| !v.is_empty()).or(file)
    }

    /// A secret: `ENV`, `ENV_FILE`, then the file's value or `_file` path.
    /// The environment as a whole wins over the file.
    fn secret(
        &mut self,
        env: &str,
        value: Option<String>,
        path: Option<String>,
        key: &str,
    ) -> Option<Secret> {
        let env_file = format!("{env}_FILE");
        let (ev, ef) = (
            self.src.var(env).filter(|v| !v.is_empty()),
            self.src.var(&env_file).filter(|v| !v.is_empty()),
        );
        let (value, path, origin) = match (ev, ef) {
            (Some(_), Some(_)) => {
                self.problems
                    .push(format!("{env} and {env_file} are both set; use one"));
                return None;
            }
            (Some(v), None) => (Some(v), None, env_file),
            (None, Some(p)) => (None, Some(p), env_file),
            (None, None) => {
                if value.is_some() && path.is_some() {
                    self.problems
                        .push(format!("{key} and {key}_file are both set; use one"));
                    return None;
                }
                (value, path, format!("{key}_file"))
            }
        };
        if let Some(path) = path {
            return match self.src.read_file(&path) {
                Ok(text) => {
                    let text = text.trim_end_matches(['\r', '\n']);
                    if text.is_empty() {
                        self.problems
                            .push(format!("{origin}: the file {path} is empty"));
                        None
                    } else {
                        Some(Secret(text.to_string()))
                    }
                }
                Err(e) => {
                    self.problems
                        .push(format!("{origin}: cannot read {path}: {e}"));
                    None
                }
            };
        }
        value.map(Secret)
    }
}

/// The role passwords No50kyear keeps itself (ADR 5 §2, Q46): a role
/// password that is given nowhere is kept in a file of the data directory.
/// Returns the data directory, for each such role the environment name of
/// its password (`NO50KYEAR_DB_OWNER_PASSWORD`, …), and whether a file that
/// is not there may be made: only with a superuser, who sets the roles'
/// passwords; without one, a file `init` made earlier is used if it is
/// there (PROGRESS Q160 c). None if there is no data directory or nothing
/// is missing. A file that cannot be read as TOML is left to [`load`] to
/// complain about.
pub fn role_passwords_to_generate(
    file: Option<&str>,
    src: &dyn Source,
) -> Option<(String, Vec<&'static str>, bool)> {
    let raw: RawFile = match file {
        None => RawFile::default(),
        Some(text) => toml::from_str(text).ok()?,
    };
    let set = |name: &str| src.var(name).is_some_and(|v| !v.is_empty());
    let data_dir = src
        .var("NO50KYEAR_DATA_DIR")
        .filter(|v| !v.is_empty())
        .or(raw.server.data_dir)?;
    let superuser = set("NO50KYEAR_DB_SUPERUSER") || raw.database.superuser.is_some();
    let d = &raw.database;
    let roles = [
        (
            "NO50KYEAR_DB_OWNER_PASSWORD",
            d.owner_password.is_some() || d.owner_password_file.is_some(),
        ),
        (
            "NO50KYEAR_DB_APP_PASSWORD",
            d.app_password.is_some() || d.app_password_file.is_some(),
        ),
        (
            "NO50KYEAR_DB_AUTH_PASSWORD",
            d.auth_password.is_some() || d.auth_password_file.is_some(),
        ),
    ];
    let missing: Vec<&'static str> = roles
        .into_iter()
        .filter(|(name, in_file)| !in_file && !set(name) && !set(&format!("{name}_FILE")))
        .map(|(name, _)| name)
        .collect();
    (!missing.is_empty()).then_some((data_dir, missing, superuser))
}

/// Builds the configuration from the text of the TOML file, if there is one,
/// and the environment. Reports all problems together.
pub fn load(file: Option<&str>, src: &dyn Source) -> Result<Config, ConfigError> {
    let raw: RawFile = match file {
        None => RawFile::default(),
        Some(text) => toml::from_str(text).map_err(|e| ConfigError {
            // The TOML error names line, column and, for unknown keys, the allowed ones.
            problems: vec![e.to_string().trim_end().to_string()],
        })?,
    };
    let mut l = Loader {
        src,
        problems: Vec::new(),
    };

    let listen_text = l
        .plain("NO50KYEAR_LISTEN", raw.server.listen)
        .unwrap_or_else(|| "127.0.0.1:8080".into());
    let listen = listen_text.parse::<SocketAddr>().map_err(|_| {
        l.problems.push(format!(
            "server.listen (NO50KYEAR_LISTEN): \"{listen_text}\" is not an address like 127.0.0.1:8080 or [::]:8080"
        ));
    });

    let metrics_listen = match l.plain("NO50KYEAR_METRICS_LISTEN", raw.server.metrics_listen) {
        None => None,
        Some(text) if text.trim().is_empty() => None,
        Some(text) => match text.parse::<SocketAddr>() {
            Ok(address) => Some(address),
            Err(_) => {
                l.problems.push(format!(
                    "server.metrics_listen (NO50KYEAR_METRICS_LISTEN): \"{text}\" is not an address like 127.0.0.1:9187"
                ));
                None
            }
        },
    };

    let level_text = l
        .plain("NO50KYEAR_LOG_LEVEL", raw.log.level)
        .unwrap_or_else(|| "info".into());
    let level = match level_text.as_str() {
        "error" => Some(LogLevel::Error),
        "warn" => Some(LogLevel::Warn),
        "info" => Some(LogLevel::Info),
        "debug" => Some(LogLevel::Debug),
        "trace" => Some(LogLevel::Trace),
        other => {
            l.problems.push(format!(
                "log.level (NO50KYEAR_LOG_LEVEL): \"{other}\" is not one of error, warn, info, debug, trace"
            ));
            None
        }
    };
    let format_text = l
        .plain("NO50KYEAR_LOG_FORMAT", raw.log.format)
        .unwrap_or_else(|| "text".into());
    let format = match format_text.as_str() {
        "text" => Some(LogFormat::Text),
        "json" => Some(LogFormat::Json),
        other => {
            l.problems.push(format!(
                "log.format (NO50KYEAR_LOG_FORMAT): \"{other}\" is not one of text, json"
            ));
            None
        }
    };

    let locale = l
        .plain("NO50KYEAR_DEFAULT_LOCALE", raw.instance.default_locale)
        .unwrap_or_else(|| "en".into());
    if locale != "de" && locale != "en" {
        l.problems.push(format!(
            "instance.default_locale (NO50KYEAR_DEFAULT_LOCALE): \"{locale}\" is not one of de, en"
        ));
    }

    let admin_email = l.plain("NO50KYEAR_ADMIN_EMAIL", raw.instance.admin_email);
    let admin_password = l.secret(
        "NO50KYEAR_ADMIN_PASSWORD",
        raw.instance.admin_password,
        raw.instance.admin_password_file,
        "instance.admin_password",
    );
    let first_admin = match (admin_email, admin_password) {
        (Some(email), Some(password)) => Some((email, password)),
        (None, None) => None,
        _ => {
            l.problems.push(
                "instance.admin_email and instance.admin_password (NO50KYEAR_ADMIN_EMAIL, NO50KYEAR_ADMIN_PASSWORD) \
                 must be set together or not at all"
                    .into(),
            );
            None
        }
    };

    // In the environment: addresses separated by commas.
    let proxies_text = match l.src.var("NO50KYEAR_TRUSTED_PROXIES") {
        Some(text) => text
            .split(',')
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect(),
        None => raw.server.trusted_proxies.unwrap_or_default(),
    };
    let mut trusted_proxies = Vec::new();
    for text in proxies_text {
        match text.parse::<std::net::IpAddr>() {
            Ok(address) => trusted_proxies.push(address),
            Err(_) => l.problems.push(format!(
                "server.trusted_proxies (NO50KYEAR_TRUSTED_PROXIES): \"{text}\" is not an IP address"
            )),
        }
    }
    let data_dir = l.plain("NO50KYEAR_DATA_DIR", raw.server.data_dir);
    let public_url = l
        .plain("NO50KYEAR_PUBLIC_URL", raw.server.public_url)
        .map(|url| url.trim_end_matches('/').to_string());
    if let Some(url) = &public_url {
        let rest = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"));
        if !rest.is_some_and(|r| !r.is_empty() && !r.contains(char::is_whitespace)) {
            l.problems.push(format!(
                "server.public_url (NO50KYEAR_PUBLIC_URL): \"{url}\" is not an address like https://data.example.org"
            ));
        }
    }

    let imprint = l
        .plain("NO50KYEAR_IMPRINT", raw.server.imprint)
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty());
    if let Some(text) = &imprint
        && (text.chars().count() > IMPRINT_MAX || text.chars().any(|c| c.is_control() && c != '\n'))
    {
        l.problems.push(format!(
            "server.imprint (NO50KYEAR_IMPRINT): at most {IMPRINT_MAX} characters, without control characters but line breaks"
        ));
    }

    // Files: a directory of their own, or `files` in the data directory.
    let own_dir = l.plain("NO50KYEAR_FILES_DIR", raw.files.dir);
    // Or a bucket: all of its settings or none.
    let s3_bucket = l.plain("NO50KYEAR_S3_BUCKET", raw.files.s3_bucket);
    let s3_endpoint = l.plain("NO50KYEAR_S3_ENDPOINT", raw.files.s3_endpoint);
    let s3_region = l.plain("NO50KYEAR_S3_REGION", raw.files.s3_region);
    let s3_access = l.plain("NO50KYEAR_S3_ACCESS_KEY", raw.files.s3_access_key);
    let s3_secret = l.secret(
        "NO50KYEAR_S3_SECRET_KEY",
        raw.files.s3_secret_key,
        raw.files.s3_secret_key_file,
        "files.s3_secret_key",
    );
    let mut s3 = None;
    if s3_bucket.is_some()
        || s3_endpoint.is_some()
        || s3_region.is_some()
        || s3_access.is_some()
        || s3_secret.is_some()
    {
        let before = l.problems.len();
        if s3_bucket.is_none() {
            l.problems
                .push("files.s3_bucket (NO50KYEAR_S3_BUCKET) is not set".into());
        }
        if s3_access.is_none() || s3_secret.is_none() {
            l.problems.push(
                "files.s3_access_key and files.s3_secret_key (NO50KYEAR_S3_ACCESS_KEY, NO50KYEAR_S3_SECRET_KEY or NO50KYEAR_S3_SECRET_KEY_FILE) must both be set"
                    .into(),
            );
        }
        if s3_endpoint
            .as_deref()
            .is_some_and(|e| !e.starts_with("https://") && !e.starts_with("http://"))
        {
            l.problems.push(
                "files.s3_endpoint (NO50KYEAR_S3_ENDPOINT) must be an address like https://s3.example.org"
                    .into(),
            );
        }
        if own_dir.is_some() {
            l.problems.push(
                "files.dir (NO50KYEAR_FILES_DIR) and a bucket (NO50KYEAR_S3_BUCKET) are both set; files are kept in one place"
                    .into(),
            );
        }
        if l.problems.len() == before
            && let (Some(bucket), Some(access_key), Some(secret_key)) =
                (s3_bucket, s3_access, s3_secret)
        {
            s3 = Some(S3 {
                bucket,
                endpoint: s3_endpoint.map(|e| e.trim_end_matches('/').to_string()),
                region: s3_region.unwrap_or_else(|| "us-east-1".into()),
                access_key,
                secret_key,
            });
        }
    }
    // Without a bucket: a directory of their own, or `files` in the data directory.
    let files_dir = match &s3 {
        Some(_) => None,
        None => own_dir.or_else(|| {
            data_dir
                .as_deref()
                .map(|dir| format!("{}/files", dir.trim_end_matches(['/', '\\'])))
        }),
    };
    let scan_command = l
        .plain("NO50KYEAR_FILES_SCAN_COMMAND", raw.files.scan_command)
        .filter(|c| !c.trim().is_empty());
    let files_max_mb = l.number(
        "NO50KYEAR_FILES_MAX_MB",
        raw.files.max_mb,
        "files.max_mb",
        50,
        1,
        102_400,
    );

    // Backups: a directory of their own, or `backups` in the data directory.
    let backup_dir = l.plain("NO50KYEAR_BACKUP_DIR", raw.backup.dir).or_else(|| {
        data_dir
            .as_deref()
            .map(|dir| format!("{}/backups", dir.trim_end_matches(['/', '\\'])))
    });
    // The instance key: a file of its own, or `instance.key` in the data
    // directory.
    let key_file = l
        .plain("NO50KYEAR_KEY_FILE", raw.instance.key_file)
        .or_else(|| {
            data_dir
                .as_deref()
                .map(|dir| format!("{}/instance.key", dir.trim_end_matches(['/', '\\'])))
        });
    let map_tiles = l.plain("NO50KYEAR_MAP_TILES", raw.map.tiles);
    let map_attribution = l.plain("NO50KYEAR_MAP_ATTRIBUTION", raw.map.attribution);
    let map = match map_tiles {
        None => None,
        Some(tiles)
            if (tiles.starts_with("https://") || tiles.starts_with("http://"))
                && ["{z}", "{x}", "{y}"].iter().all(|p| tiles.contains(p))
                && !tiles
                    .chars()
                    .any(|c| c.is_whitespace() || matches!(c, '"' | '<' | '>')) =>
        {
            Some(Map {
                tiles,
                attribution: map_attribution.unwrap_or_default(),
            })
        }
        Some(tiles) => {
            l.problems.push(format!(
                "map.tiles (NO50KYEAR_MAP_TILES): \"{tiles}\" is not an http(s) address with {{z}}, {{x}} and {{y}} in it"
            ));
            None
        }
    };
    // In the environment: addresses separated by commas. The new name
    // first, then the old one (scripts.http_allow, 0.4).
    let allow_text = match l
        .src
        .var("NO50KYEAR_HTTP_ALLOW")
        .or_else(|| l.src.var("NO50KYEAR_SCRIPTS_HTTP_ALLOW"))
    {
        Some(text) => text
            .split(',')
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect(),
        None => raw
            .http
            .allow
            .or(raw.scripts.http_allow)
            .unwrap_or_default(),
    };
    let mut http_allow = Vec::new();
    for text in allow_text {
        if allowed_address(&text) {
            http_allow.push(text);
        } else {
            l.problems.push(format!(
                "http.allow (NO50KYEAR_HTTP_ALLOW): \"{text}\" is not an http(s) address with a host, \
                 without a user, a query or a fragment"
            ));
        }
    }
    // Host names that lead into private ranges (plan 8.2): refused unless
    // allowed.
    let http_private = match l.src.var("NO50KYEAR_HTTP_ALLOW_PRIVATE") {
        Some(text) => match text.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => true,
            "false" | "0" | "no" | "off" | "" => false,
            other => {
                l.problems.push(format!(
                    "http.allow_private (NO50KYEAR_HTTP_ALLOW_PRIVATE): \"{other}\" is not true or false"
                ));
                false
            }
        },
        None => raw.http.allow_private.unwrap_or(false),
    };
    // Server scripts (plan 6.3): off unless switched on.
    let server = match l.src.var("NO50KYEAR_SCRIPTS_SERVER") {
        Some(text) => match text.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => true,
            "false" | "0" | "no" | "off" | "" => false,
            other => {
                l.problems.push(format!(
                    "scripts.server (NO50KYEAR_SCRIPTS_SERVER): \"{other}\" is not true or false"
                ));
                false
            }
        },
        None => raw.scripts.server.unwrap_or(false),
    };
    let script_pool = l.number(
        "NO50KYEAR_SCRIPTS_POOL",
        raw.scripts.pool,
        "scripts.pool",
        2,
        1,
        64,
    );
    let cpu_ms = l.number(
        "NO50KYEAR_SCRIPTS_CPU_MS",
        raw.scripts.cpu_ms,
        "scripts.cpu_ms",
        1000,
        10,
        60_000,
    );
    let wall_ms = l.number(
        "NO50KYEAR_SCRIPTS_WALL_MS",
        raw.scripts.wall_ms,
        "scripts.wall_ms",
        5000,
        100,
        300_000,
    );
    let memory_mb = l.number(
        "NO50KYEAR_SCRIPTS_MEMORY_MB",
        raw.scripts.memory_mb,
        "scripts.memory_mb",
        32,
        4,
        1024,
    );
    let stack_kb = l.number(
        "NO50KYEAR_SCRIPTS_STACK_KB",
        raw.scripts.stack_kb,
        "scripts.stack_kb",
        512,
        64,
        8192,
    );
    let automations = Automations {
        depth: l.number(
            "NO50KYEAR_AUTOMATIONS_DEPTH",
            raw.automations.depth,
            "automations.depth",
            3,
            1,
            10,
        ),
        actions: l.number(
            "NO50KYEAR_AUTOMATIONS_ACTIONS",
            raw.automations.actions,
            "automations.actions",
            200,
            1,
            10_000,
        ),
    };
    let backup_keep = l.number(
        "NO50KYEAR_BACKUP_KEEP",
        raw.backup.keep,
        "backup.keep",
        7,
        1,
        365,
    );

    // The language model (plan 5.9): an address and a model, or nothing.
    // Claude (Q165): `provider = "anthropic"`, or just the key in the usual
    // variable of its tools (`ANTHROPIC_API_KEY`, also `CLAUDE_API_KEY`),
    // which switches it on with its address and a default model.
    let a = raw.ai;
    let ai_provider = l
        .plain("NO50KYEAR_AI_PROVIDER", a.provider)
        .map(|p| p.trim().to_ascii_lowercase());
    let ai_url = l
        .plain("NO50KYEAR_AI_BASE_URL", a.base_url)
        .map(|u| u.trim().trim_end_matches('/').to_string());
    let ai_model = l
        .plain("NO50KYEAR_AI_MODEL", a.model)
        .map(|m| m.trim().to_string());
    let ai_key = l.secret(
        "NO50KYEAR_AI_API_KEY",
        a.api_key,
        a.api_key_file,
        "ai.api_key",
    );
    let claude_key = ["ANTHROPIC_API_KEY", "CLAUDE_API_KEY"]
        .iter()
        .find_map(|name| {
            l.src
                .var(name)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        })
        .map(Secret);
    let provider = match ai_provider.as_deref() {
        Some("anthropic" | "claude") => Some(AiProvider::Anthropic),
        Some("openai") => Some(AiProvider::OpenAi),
        Some(other) => {
            l.problems.push(format!(
                "ai.provider (NO50KYEAR_AI_PROVIDER): \"{other}\" is neither openai nor anthropic"
            ));
            None
        }
        // A key of Claude and no other endpoint: Claude.
        None if claude_key.is_some() && ai_url.is_none() => Some(AiProvider::Anthropic),
        None => Some(AiProvider::OpenAi),
    };
    let claude = provider == Some(AiProvider::Anthropic);
    let ai_timeout = l.number(
        "NO50KYEAR_AI_TIMEOUT_S",
        a.timeout_s,
        "ai.timeout_s",
        120,
        5,
        600,
    );
    // Claude thinks before it answers, within the same limit.
    let ai_tokens = l.number(
        "NO50KYEAR_AI_MAX_OUTPUT_TOKENS",
        a.max_output_tokens,
        "ai.max_output_tokens",
        if claude { 16_000 } else { 4000 },
        100,
        100_000,
    );
    let ai_per_hour = l.number(
        "NO50KYEAR_AI_PER_HOUR",
        a.per_hour,
        "ai.per_hour",
        100,
        1,
        100_000,
    );
    let ai_effort = l
        .plain("NO50KYEAR_AI_REASONING_EFFORT", a.reasoning_effort)
        .map(|e| e.trim().to_string())
        .filter(|e| !e.is_empty());
    let efforts: &[&str] = if claude {
        &["low", "medium", "high", "xhigh", "max"]
    } else {
        &["none", "minimal", "low", "medium", "high"]
    };
    if let Some(effort) = &ai_effort
        && !efforts.contains(&effort.as_str())
    {
        l.problems.push(format!(
            "ai.reasoning_effort: \"{effort}\" is none of {}",
            efforts.join(", ")
        ));
    }
    let mut ai = None;
    if claude {
        let url = ai_url.unwrap_or_else(|| "https://api.anthropic.com".into());
        let model = ai_model
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| ANTHROPIC_MODEL.into());
        let key = ai_key.or(claude_key);
        if !(url.starts_with("http://") || url.starts_with("https://"))
            || url.contains(char::is_whitespace)
        {
            l.problems.push(
                "ai.base_url (NO50KYEAR_AI_BASE_URL) must be an address, like https://api.anthropic.com".into(),
            );
        } else if key.is_none() {
            l.problems.push(
                "ai.provider is anthropic, but there is no key (ai.api_key, NO50KYEAR_AI_API_KEY or ANTHROPIC_API_KEY)".into(),
            );
        } else {
            ai = Some(Ai {
                provider: AiProvider::Anthropic,
                base_url: url,
                model,
                api_key: key,
                timeout_s: ai_timeout,
                max_output_tokens: ai_tokens,
                per_hour: ai_per_hour,
                reasoning_effort: ai_effort,
            });
        }
    } else if provider.is_some() && (ai_url.is_some() || ai_model.is_some() || ai_key.is_some()) {
        match (ai_url, ai_model) {
            (Some(url), Some(model))
                if (url.starts_with("http://") || url.starts_with("https://"))
                    && !url.contains(char::is_whitespace)
                    && !model.is_empty() =>
            {
                ai = Some(Ai {
                    provider: AiProvider::OpenAi,
                    base_url: url,
                    model,
                    api_key: ai_key,
                    timeout_s: ai_timeout,
                    max_output_tokens: ai_tokens,
                    per_hour: ai_per_hour,
                    reasoning_effort: ai_effort,
                });
            }
            (url, model) => {
                if !url
                    .as_deref()
                    .is_some_and(|u| u.starts_with("http://") || u.starts_with("https://"))
                {
                    l.problems.push(
                        "ai.base_url (NO50KYEAR_AI_BASE_URL) must be the address of an OpenAI-compatible endpoint, like http://127.0.0.1:11434/v1".into(),
                    );
                }
                if model.as_deref().is_none_or(str::is_empty) {
                    l.problems
                        .push("ai.model (NO50KYEAR_AI_MODEL) is not set".into());
                }
            }
        }
    }

    // Single sign-on (plan 8.4): all or nothing, like mail.
    let o = raw.oidc;
    let oidc_issuer = l
        .plain("NO50KYEAR_OIDC_ISSUER", o.issuer)
        .map(|i| i.trim().to_string());
    let oidc_client = l.plain("NO50KYEAR_OIDC_CLIENT_ID", o.client_id);
    let oidc_secret = l.secret(
        "NO50KYEAR_OIDC_CLIENT_SECRET",
        o.client_secret,
        o.client_secret_file,
        "oidc.client_secret",
    );
    let oidc_name = l.plain("NO50KYEAR_OIDC_NAME", o.name);
    let oidc_scopes = match l.src.var("NO50KYEAR_OIDC_SCOPES") {
        Some(list) => list
            .split([',', ' '])
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        None => o.scopes.unwrap_or_default(),
    };
    let groups_claim = l
        .plain("NO50KYEAR_OIDC_GROUPS_CLAIM", o.groups_claim)
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty());
    let create_accounts = l.flag(
        "NO50KYEAR_OIDC_CREATE_ACCOUNTS",
        o.create_accounts,
        "oidc.create_accounts",
        false,
    );
    let require_verified_email = l.flag(
        "NO50KYEAR_OIDC_REQUIRE_VERIFIED_EMAIL",
        o.require_verified_email,
        "oidc.require_verified_email",
        true,
    );
    let password_login = l.plain("NO50KYEAR_OIDC_PASSWORD_LOGIN", o.password_login);
    let mut oidc = None;
    if oidc_issuer.is_some() || oidc_client.is_some() || oidc_secret.is_some() {
        let before = l.problems.len();
        let issuer_ok = oidc_issuer.as_deref().is_some_and(|i| {
            let rest = i
                .strip_prefix("https://")
                .or_else(|| i.strip_prefix("http://"));
            rest.is_some_and(|r| {
                !r.is_empty()
                    && !r.contains(char::is_whitespace)
                    && !r.contains(['?', '#', '@', '\\'])
            })
        });
        if !issuer_ok {
            l.problems.push(
                "oidc.issuer (NO50KYEAR_OIDC_ISSUER) must be the provider's address, like https://login.example.org/realms/staff"
                    .into(),
            );
        }
        if oidc_client.as_deref().is_none_or(|c| c.trim().is_empty()) {
            l.problems
                .push("oidc.client_id (NO50KYEAR_OIDC_CLIENT_ID) is not set".into());
        }
        if public_url.is_none() {
            l.problems.push(
                "server.public_url (NO50KYEAR_PUBLIC_URL) must be set when oidc is: the provider sends people back to it"
                    .into(),
            );
        }
        let scope_ok = |s: &String| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_graphic() && c != '"' && c != '\\')
        };
        if !oidc_scopes.iter().all(scope_ok) {
            l.problems.push(
                "oidc.scopes (NO50KYEAR_OIDC_SCOPES): a scope is a word without spaces or quotes"
                    .into(),
            );
        }
        let password_login = match password_login.as_deref().map(str::trim) {
            None | Some("everyone") => PasswordLogin::Everyone,
            Some("admins") => PasswordLogin::Admins,
            Some(other) => {
                l.problems.push(format!(
                    "oidc.password_login (NO50KYEAR_OIDC_PASSWORD_LOGIN): \"{other}\" is not one of everyone, admins"
                ));
                PasswordLogin::Everyone
            }
        };
        if l.problems.len() == before
            && let (Some(issuer), Some(client_id)) = (oidc_issuer, oidc_client)
        {
            let name = oidc_name
                .map(|n| n.trim().to_string())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| {
                    issuer
                        .split("://")
                        .nth(1)
                        .and_then(|r| r.split(['/', ':']).next())
                        .unwrap_or_default()
                        .to_string()
                });
            oidc = Some(Oidc {
                issuer,
                client_id: client_id.trim().to_string(),
                client_secret: oidc_secret,
                name,
                scopes: oidc_scopes,
                groups_claim,
                create_accounts,
                require_verified_email,
                password_login,
            });
        }
    }

    // Mail: all or nothing.
    let m = raw.mail;
    let mail_host = l.plain("NO50KYEAR_SMTP_HOST", m.host);
    let mail_port = l.plain("NO50KYEAR_SMTP_PORT", m.port.map(|p| p.to_string()));
    let mail_security = l.plain("NO50KYEAR_SMTP_SECURITY", m.security);
    let mail_user = l.plain("NO50KYEAR_SMTP_USER", m.user);
    let mail_password = l.secret(
        "NO50KYEAR_SMTP_PASSWORD",
        m.password,
        m.password_file,
        "mail.password",
    );
    let mail_from = l.plain("NO50KYEAR_SMTP_FROM", m.from);
    let per_hour = l.number(
        "NO50KYEAR_SMTP_PER_HOUR",
        m.per_hour,
        "mail.per_hour",
        500,
        1,
        100_000,
    );
    let mut mail = None;
    if mail_host.is_some()
        || mail_port.is_some()
        || mail_security.is_some()
        || mail_user.is_some()
        || mail_password.is_some()
        || mail_from.is_some()
    {
        let before = l.problems.len();
        if mail_host.is_none() {
            l.problems
                .push("mail.host (NO50KYEAR_SMTP_HOST) is not set".into());
        }
        let from_ok = mail_from.as_deref().is_some_and(|from| {
            let mut parts = from.split('@');
            matches!(
                (parts.next(), parts.next(), parts.next()),
                (Some(name), Some(domain), None)
                    if !name.is_empty() && !domain.is_empty() && !from.contains(char::is_whitespace)
            )
        });
        if !from_ok {
            l.problems.push(
                "mail.from (NO50KYEAR_SMTP_FROM) must be set to the address mails come from, like no-reply@example.org"
                    .into(),
            );
        }
        if public_url.is_none() {
            l.problems.push(
                "server.public_url (NO50KYEAR_PUBLIC_URL) must be set when a mail server is: mails carry links"
                    .into(),
            );
        }
        let security = match mail_security.as_deref() {
            None | Some("starttls") => MailSecurity::StartTls,
            Some("tls") => MailSecurity::Tls,
            Some("off") => MailSecurity::Off,
            Some(other) => {
                l.problems.push(format!(
                    "mail.security (NO50KYEAR_SMTP_SECURITY): \"{other}\" is not one of tls, starttls, off"
                ));
                MailSecurity::StartTls
            }
        };
        let port = match mail_port.as_deref().map(str::parse::<u16>) {
            None => match security {
                MailSecurity::Tls => 465,
                MailSecurity::StartTls => 587,
                MailSecurity::Off => 25,
            },
            Some(Ok(p)) if p > 0 => p,
            Some(_) => {
                l.problems.push(format!(
                    "mail.port (NO50KYEAR_SMTP_PORT): \"{}\" is not a port number between 1 and 65535",
                    mail_port.as_deref().unwrap_or_default()
                ));
                0
            }
        };
        let login = match (mail_user, mail_password) {
            (Some(user), Some(password)) => Some((user, password)),
            (None, None) => None,
            _ => {
                l.problems.push(
                    "mail.user and mail.password (NO50KYEAR_SMTP_USER, NO50KYEAR_SMTP_PASSWORD) \
                     must be set together or not at all"
                        .into(),
                );
                None
            }
        };
        if l.problems.len() == before
            && let (Some(host), Some(from)) = (mail_host, mail_from)
        {
            mail = Some(Mail {
                host,
                port,
                security,
                login,
                from,
                per_hour,
            });
        }
    }

    let workers = l.count(
        "NO50KYEAR_JOBS_WORKERS",
        raw.jobs.workers,
        "jobs.workers",
        4,
        0,
    );
    let per_workspace = l.count(
        "NO50KYEAR_JOBS_PER_WORKSPACE",
        raw.jobs.per_workspace,
        "jobs.per_workspace",
        2,
        1,
    );

    let idle_hours = l.number(
        "NO50KYEAR_SESSION_IDLE_HOURS",
        raw.session.idle_hours,
        "session.idle_hours",
        168,
        1,
        8760,
    );
    let absolute_days = l.number(
        "NO50KYEAR_SESSION_ABSOLUTE_DAYS",
        raw.session.absolute_days,
        "session.absolute_days",
        30,
        1,
        365,
    );
    let secure_text = l
        .plain("NO50KYEAR_SECURE_COOKIES", raw.server.secure_cookies)
        .unwrap_or_else(|| "auto".into());
    let secure_cookies = match secure_text.as_str() {
        "auto" => SecureCookies::Auto,
        "always" => SecureCookies::Always,
        "never" => SecureCookies::Never,
        other => {
            l.problems.push(format!(
                "server.secure_cookies (NO50KYEAR_SECURE_COOKIES): \"{other}\" is not one of auto, always, never"
            ));
            SecureCookies::Auto
        }
    };

    // Database: all or nothing.
    let d = raw.database;
    let host = l.plain("NO50KYEAR_DB_HOST", d.host);
    let port_text = l.plain("NO50KYEAR_DB_PORT", d.port.map(|p| p.to_string()));
    let name = l.plain("NO50KYEAR_DB_NAME", d.name);
    let tls_text = l.plain("NO50KYEAR_DB_TLS", d.tls);
    let ca_file = l.plain("NO50KYEAR_DB_CA_FILE", d.ca_file);
    let pool = l.number(
        "NO50KYEAR_DB_POOL",
        d.pool,
        "database.pool",
        POOL_DEFAULT,
        2,
        1000,
    );
    let statement_timeout = l.number(
        "NO50KYEAR_DB_STATEMENT_TIMEOUT",
        d.statement_timeout,
        "database.statement_timeout",
        STATEMENT_TIMEOUT_DEFAULT,
        0,
        86_400,
    );
    let superuser = l.plain("NO50KYEAR_DB_SUPERUSER", d.superuser);
    let superuser_pw = l.secret(
        "NO50KYEAR_DB_SUPERUSER_PASSWORD",
        d.superuser_password,
        d.superuser_password_file,
        "database.superuser_password",
    );
    let owner = l.secret(
        "NO50KYEAR_DB_OWNER_PASSWORD",
        d.owner_password,
        d.owner_password_file,
        "database.owner_password",
    );
    let app = l.secret(
        "NO50KYEAR_DB_APP_PASSWORD",
        d.app_password,
        d.app_password_file,
        "database.app_password",
    );
    let auth = l.secret(
        "NO50KYEAR_DB_AUTH_PASSWORD",
        d.auth_password,
        d.auth_password_file,
        "database.auth_password",
    );

    let any = host.is_some()
        || tls_text.is_some()
        || ca_file.is_some()
        || port_text.is_some()
        || name.is_some()
        || superuser.is_some()
        || superuser_pw.is_some()
        || owner.is_some()
        || app.is_some()
        || auth.is_some();
    let mut database = None;
    if any {
        let before = l.problems.len();
        if host.is_none() {
            l.problems
                .push("database.host (NO50KYEAR_DB_HOST) is not set".into());
        }
        let port = match port_text.as_deref().map(str::parse::<u16>) {
            None => Some(5432),
            Some(Ok(p)) if p > 0 => Some(p),
            Some(_) => {
                l.problems.push(format!(
                    "database.port (NO50KYEAR_DB_PORT): \"{}\" is not a port number between 1 and 65535",
                    port_text.as_deref().unwrap_or_default()
                ));
                None
            }
        };
        for (value, key, env) in [
            (
                &owner,
                "database.owner_password",
                "NO50KYEAR_DB_OWNER_PASSWORD",
            ),
            (&app, "database.app_password", "NO50KYEAR_DB_APP_PASSWORD"),
            (
                &auth,
                "database.auth_password",
                "NO50KYEAR_DB_AUTH_PASSWORD",
            ),
        ] {
            if value.is_none() {
                l.problems
                    .push(format!("{key} ({env} or {env}_FILE) is not set"));
            }
        }
        let superuser = match (superuser, superuser_pw) {
            (Some(u), Some(p)) => Some((u, p)),
            (None, None) => None,
            _ => {
                l.problems.push(
                    "database.superuser and database.superuser_password (NO50KYEAR_DB_SUPERUSER, NO50KYEAR_DB_SUPERUSER_PASSWORD) \
                     must be set together or not at all"
                        .into(),
                );
                None
            }
        };
        // Default (ADR 5 §5): verified as soon as a CA is named or the server is another machine.
        let tls = match tls_text.as_deref() {
            Some("off") => Some(Tls::Off),
            Some("prefer") => Some(Tls::Prefer),
            Some("verify") => Some(Tls::Verify),
            Some(other) => {
                l.problems.push(format!(
                    "database.tls (NO50KYEAR_DB_TLS): \"{other}\" is not one of off, prefer, verify"
                ));
                None
            }
            None if ca_file.is_some() || host.as_deref().is_some_and(|h| !is_local(h)) => {
                Some(Tls::Verify)
            }
            None => Some(Tls::Prefer),
        };
        if l.problems.len() == before
            && let (Some(host), Some(port), Some(owner), Some(app), Some(auth), Some(tls)) =
                (host, port, owner, app, auth, tls)
        {
            database = Some(Database {
                tls,
                ca_file,
                host,
                port,
                name: name.unwrap_or_else(|| "no50kyear".into()),
                owner_password: owner,
                app_password: app,
                auth_password: auth,
                superuser,
                pool,
                statement_timeout,
            });
        }
    }

    match (listen, level, format) {
        (Ok(listen), Some(level), Some(format)) if l.problems.is_empty() => Ok(Config {
            server: Server {
                listen,
                secure_cookies,
                trusted_proxies,
                data_dir,
                public_url,
                metrics_listen,
                imprint,
            },
            database,
            log: Log { level, format },
            instance: Instance {
                default_locale: locale,
                first_admin,
                key_file,
            },
            jobs: Jobs {
                workers,
                per_workspace,
            },
            session: Session {
                idle_hours,
                absolute_days,
            },
            mail,
            backup: Backup {
                dir: backup_dir,
                keep: backup_keep,
            },
            files: Files {
                dir: files_dir,
                s3,
                max_bytes: u64::from(files_max_mb) * 1024 * 1024,
                scan_command,
            },
            map,
            scripts: Scripts {
                http_allow,
                http_private,
                server,
                pool: script_pool,
                cpu_ms,
                wall_ms,
                memory_mb,
                stack_kb,
            },
            automations,
            oidc,
            ai,
        }),
        _ => Err(ConfigError {
            problems: l.problems,
        }),
    }
}

/// An entry of `scripts.http_allow`: `http(s)://host[:port][/path]`, nothing
/// that could make it mean another host (a user part, a backslash) and no
/// query or fragment.
fn allowed_address(text: &str) -> bool {
    let Some(rest) = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))
    else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or("");
    !host.is_empty()
        && !host.starts_with(':')
        && !text.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(c, '@' | '?' | '#' | '\\' | '"' | '<' | '>')
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Default)]
    struct Fake {
        vars: HashMap<&'static str, &'static str>,
        files: HashMap<&'static str, &'static str>,
    }

    impl Source for Fake {
        fn var(&self, name: &str) -> Option<String> {
            self.vars.get(name).map(|v| v.to_string())
        }
        fn read_file(&self, path: &str) -> Result<String, String> {
            self.files
                .get(path)
                .map(|v| v.to_string())
                .ok_or_else(|| "No such file or directory".to_string())
        }
    }

    fn env(vars: &[(&'static str, &'static str)]) -> Fake {
        Fake {
            vars: vars.iter().copied().collect(),
            files: HashMap::new(),
        }
    }

    const FULL: &str = r#"
        [server]
        listen = "0.0.0.0:9000"
        [database]
        host = "db.internal"
        port = 5433
        name = "no50kyear_prod"
        owner_password = "o"
        app_password = "a"
        auth_password = "u"
        [log]
        level = "debug"
        format = "json"
        [instance]
        default_locale = "de"
    "#;

    fn problems(file: Option<&str>, src: &Fake) -> Vec<String> {
        load(file, src).unwrap_err().problems
    }

    #[test]
    fn defaults_without_file_and_environment() {
        let c = load(None, &Fake::default()).unwrap();
        assert_eq!(c.server.listen.to_string(), "127.0.0.1:8080");
        assert_eq!(
            c.log,
            Log {
                level: LogLevel::Info,
                format: LogFormat::Text
            }
        );
        assert_eq!(c.instance.default_locale, "en");
        assert!(c.database.is_none());
    }

    #[test]
    fn job_settings_have_defaults_overrides_and_limits() {
        let c = load(None, &Fake::default()).unwrap();
        assert_eq!(
            c.jobs,
            Jobs {
                workers: 4,
                per_workspace: 2
            }
        );
        let file = "[jobs]\nworkers = 8\nper_workspace = 3\n";
        let c = load(Some(file), &env(&[("NO50KYEAR_JOBS_WORKERS", "0")])).unwrap();
        assert_eq!(
            c.jobs,
            Jobs {
                workers: 0,
                per_workspace: 3
            }
        );
        let p = problems(
            None,
            &env(&[
                ("NO50KYEAR_JOBS_WORKERS", "many"),
                ("NO50KYEAR_JOBS_PER_WORKSPACE", "0"),
            ]),
        );
        assert_eq!(
            p,
            [
                "jobs.workers (NO50KYEAR_JOBS_WORKERS): \"many\" is not a number between 0 and 64",
                "jobs.per_workspace (NO50KYEAR_JOBS_PER_WORKSPACE): \"0\" is not a number between 1 and 64",
            ]
        );
    }

    #[test]
    fn role_passwords_are_made_only_with_a_superuser_and_kept_in_the_data_directory() {
        let all = vec![
            "NO50KYEAR_DB_OWNER_PASSWORD",
            "NO50KYEAR_DB_APP_PASSWORD",
            "NO50KYEAR_DB_AUTH_PASSWORD",
        ];
        let with =
            |vars: &[(&'static str, &'static str)]| role_passwords_to_generate(None, &env(vars));
        let base = [
            ("NO50KYEAR_DATA_DIR", "/data"),
            ("NO50KYEAR_DB_SUPERUSER", "postgres"),
        ];
        assert_eq!(with(&base), Some(("/data".to_string(), all.clone(), true)));
        // A password that is given, as a value or as a file, is not made.
        let mut given = base.to_vec();
        given.push(("NO50KYEAR_DB_APP_PASSWORD", "mine"));
        given.push(("NO50KYEAR_DB_AUTH_PASSWORD_FILE", "/run/secrets/auth"));
        assert_eq!(
            with(&given),
            Some((
                "/data".to_string(),
                vec!["NO50KYEAR_DB_OWNER_PASSWORD"],
                true
            ))
        );
        // Without a superuser nobody could set them: files made earlier
        // are used, none is made; without a directory there is no place.
        assert_eq!(
            with(&[("NO50KYEAR_DATA_DIR", "/data")]),
            Some(("/data".to_string(), all.clone(), false))
        );
        assert_eq!(with(&[("NO50KYEAR_DB_SUPERUSER", "postgres")]), None);
        assert_eq!(with(&[]), None);
        // The same from the file; all three given there: nothing to make.
        let file = "[server]\ndata_dir = \"/var/lib/no50kyear\"\n[database]\nsuperuser = \"postgres\"\nowner_password = \"x\"\n";
        assert_eq!(
            role_passwords_to_generate(Some(file), &env(&[])),
            Some(("/var/lib/no50kyear".to_string(), all[1..].to_vec(), true))
        );
        let full = format!("{file}app_password_file = \"/a\"\nauth_password = \"y\"\n");
        assert_eq!(role_passwords_to_generate(Some(&full), &env(&[])), None);
        assert_eq!(
            role_passwords_to_generate(Some("not toml ["), &env(&base)),
            None
        );
    }

    #[test]
    fn tls_to_the_database_is_verified_unless_the_server_is_this_machine() {
        let with = |vars: &[(&'static str, &'static str)]| {
            let mut all = vec![
                ("NO50KYEAR_DB_OWNER_PASSWORD", "o"),
                ("NO50KYEAR_DB_APP_PASSWORD", "a"),
                ("NO50KYEAR_DB_AUTH_PASSWORD", "u"),
            ];
            all.extend_from_slice(vars);
            load(None, &env(&all)).map(|c| c.database.unwrap())
        };
        for local in [
            "localhost",
            "127.0.0.1",
            "::1",
            "LOCALHOST",
            "/var/run/postgresql",
        ] {
            assert_eq!(
                with(&[("NO50KYEAR_DB_HOST", local)]).unwrap().tls,
                Tls::Prefer,
                "{local}"
            );
        }
        for remote in ["db.internal", "10.0.0.5", "db", "2001:db8::5"] {
            assert_eq!(
                with(&[("NO50KYEAR_DB_HOST", remote)]).unwrap().tls,
                Tls::Verify,
                "{remote}"
            );
        }
        // A named CA means: verify, also on this machine.
        let d = with(&[
            ("NO50KYEAR_DB_HOST", "localhost"),
            ("NO50KYEAR_DB_CA_FILE", "/etc/no50kyear/ca.pem"),
        ])
        .unwrap();
        assert_eq!(
            (d.tls, d.ca_file.as_deref()),
            (Tls::Verify, Some("/etc/no50kyear/ca.pem"))
        );
        // Said outright, it is what was said.
        assert_eq!(
            with(&[("NO50KYEAR_DB_HOST", "db"), ("NO50KYEAR_DB_TLS", "off")])
                .unwrap()
                .tls,
            Tls::Off
        );
        assert_eq!(
            with(&[
                ("NO50KYEAR_DB_HOST", "localhost"),
                ("NO50KYEAR_DB_TLS", "verify")
            ])
            .unwrap()
            .tls,
            Tls::Verify
        );
        let e = with(&[("NO50KYEAR_DB_HOST", "db"), ("NO50KYEAR_DB_TLS", "maybe")]).unwrap_err();
        assert!(
            e.problems[0].contains("\"maybe\" is not one of off, prefer, verify"),
            "{e}"
        );
    }

    #[test]
    fn first_administrator_proxies_and_data_directory() {
        let c = load(None, &env(&[])).unwrap();
        assert_eq!(c.instance.first_admin, None);
        assert!(c.server.trusted_proxies.is_empty());
        assert_eq!(c.server.data_dir, None);
        assert_eq!(c.instance.key_file, None);

        let file = "[server]\ntrusted_proxies = [\"10.0.0.1\", \"::1\"]\ndata_dir = \"/var/lib/no50kyear\"\n\
                    [instance]\nadmin_email = \"root@example.org\"\nadmin_password = \"from the file\"\n";
        let c = load(Some(file), &env(&[])).unwrap();
        let proxies: Vec<String> = c
            .server
            .trusted_proxies
            .iter()
            .map(|p| p.to_string())
            .collect();
        assert_eq!(proxies, ["10.0.0.1", "::1"]);
        assert_eq!(c.server.data_dir.as_deref(), Some("/var/lib/no50kyear"));
        // The instance key lives in the data directory unless it is given.
        assert_eq!(
            c.instance.key_file.as_deref(),
            Some("/var/lib/no50kyear/instance.key")
        );
        let given = load(
            Some(file),
            &env(&[("NO50KYEAR_KEY_FILE", "/etc/no50kyear/key")]),
        )
        .unwrap();
        assert_eq!(
            given.instance.key_file.as_deref(),
            Some("/etc/no50kyear/key")
        );
        let (email, password) = c.instance.first_admin.unwrap();
        assert_eq!(
            (email.as_str(), password.expose()),
            ("root@example.org", "from the file")
        );
        // The password is a secret: not in the debug output.
        assert_eq!(format!("{password:?}"), "***");

        // The environment wins, with addresses separated by commas.
        let c = load(
            Some(file),
            &env(&[
                ("NO50KYEAR_TRUSTED_PROXIES", "192.168.1.5, 192.168.1.6"),
                ("NO50KYEAR_ADMIN_PASSWORD", "from the environment"),
                ("NO50KYEAR_DATA_DIR", "/data"),
            ]),
        )
        .unwrap();
        assert_eq!(c.server.trusted_proxies.len(), 2);
        assert_eq!(c.server.data_dir.as_deref(), Some("/data"));
        assert_eq!(
            c.instance.first_admin.unwrap().1.expose(),
            "from the environment"
        );

        let found = problems(
            None,
            &env(&[
                ("NO50KYEAR_TRUSTED_PROXIES", "proxy.internal, 10.0.0.300"),
                ("NO50KYEAR_ADMIN_EMAIL", "root@example.org"),
            ]),
        );
        assert_eq!(found.len(), 3, "{found:?}");
        assert!(found[0].contains("NO50KYEAR_ADMIN_EMAIL, NO50KYEAR_ADMIN_PASSWORD"));
        assert!(found[1].contains("\"proxy.internal\" is not an IP address"));
        assert!(found[2].contains("\"10.0.0.300\" is not an IP address"));
    }

    #[test]
    fn session_settings_have_defaults_overrides_and_limits() {
        let c = load(None, &env(&[])).unwrap();
        assert_eq!((c.session.idle_hours, c.session.absolute_days), (168, 30));
        assert_eq!(c.server.secure_cookies, SecureCookies::Auto);
        let file =
            "[session]\nidle_hours = 8\nabsolute_days = 1\n[server]\nsecure_cookies = \"always\"\n";
        let c = load(Some(file), &env(&[("NO50KYEAR_SESSION_IDLE_HOURS", "12")])).unwrap();
        assert_eq!((c.session.idle_hours, c.session.absolute_days), (12, 1));
        assert_eq!(c.server.secure_cookies, SecureCookies::Always);
        let found = problems(
            None,
            &env(&[
                ("NO50KYEAR_SESSION_IDLE_HOURS", "0"),
                ("NO50KYEAR_SESSION_ABSOLUTE_DAYS", "400"),
                ("NO50KYEAR_SECURE_COOKIES", "yes"),
            ]),
        );
        assert_eq!(
            found,
            vec![
                "session.idle_hours (NO50KYEAR_SESSION_IDLE_HOURS): \"0\" is not a number between 1 and 8760",
                "session.absolute_days (NO50KYEAR_SESSION_ABSOLUTE_DAYS): \"400\" is not a number between 1 and 365",
                "server.secure_cookies (NO50KYEAR_SECURE_COOKIES): \"yes\" is not one of auto, always, never",
            ]
        );
    }

    #[test]
    fn file_values_are_read() {
        let c = load(Some(FULL), &Fake::default()).unwrap();
        assert_eq!(c.server.listen.to_string(), "0.0.0.0:9000");
        assert_eq!(
            c.log,
            Log {
                level: LogLevel::Debug,
                format: LogFormat::Json
            }
        );
        assert_eq!(c.instance.default_locale, "de");
        let d = c.database.unwrap();
        assert_eq!(
            (d.host.as_str(), d.port, d.name.as_str()),
            ("db.internal", 5433, "no50kyear_prod")
        );
        assert_eq!(d.app_password.expose(), "a");
        assert!(d.superuser.is_none());
    }

    #[test]
    fn environment_overrides_the_file() {
        let src = env(&[
            ("NO50KYEAR_LISTEN", "[::]:8081"),
            ("NO50KYEAR_DB_HOST", "other"),
            ("NO50KYEAR_DB_APP_PASSWORD", "from-env"),
            ("NO50KYEAR_LOG_FORMAT", "text"),
        ]);
        let c = load(Some(FULL), &src).unwrap();
        assert_eq!(c.server.listen.to_string(), "[::]:8081");
        assert_eq!(c.log.format, LogFormat::Text);
        let d = c.database.unwrap();
        assert_eq!(d.host, "other");
        assert_eq!(d.app_password.expose(), "from-env");
        assert_eq!(d.owner_password.expose(), "o");
    }

    #[test]
    fn an_empty_variable_counts_as_unset() {
        let c = load(Some(FULL), &env(&[("NO50KYEAR_DB_HOST", "")])).unwrap();
        assert_eq!(c.database.unwrap().host, "db.internal");
    }

    #[test]
    fn secrets_from_files_lose_the_trailing_line_end_only() {
        let mut src = env(&[
            ("NO50KYEAR_DB_HOST", "db"),
            ("NO50KYEAR_DB_OWNER_PASSWORD_FILE", "/run/secrets/owner"),
            ("NO50KYEAR_DB_APP_PASSWORD_FILE", "/run/secrets/app"),
            ("NO50KYEAR_DB_AUTH_PASSWORD", "plain"),
        ]);
        src.files.insert("/run/secrets/owner", " two words \r\n");
        src.files.insert("/run/secrets/app", "p'w\"\\ ü\n");
        let d = load(None, &src).unwrap().database.unwrap();
        assert_eq!(d.owner_password.expose(), " two words ");
        assert_eq!(d.app_password.expose(), "p'w\"\\ ü");
        assert_eq!(d.auth_password.expose(), "plain");
        assert_eq!((d.port, d.name.as_str()), (5432, "no50kyear"));
    }

    #[test]
    fn a_secret_file_named_in_the_toml_file() {
        let mut src = Fake::default();
        src.files.insert("/etc/no50kyear/owner.pw", "from-file\n");
        let text = FULL.replace(
            "owner_password = \"o\"",
            "owner_password_file = \"/etc/no50kyear/owner.pw\"",
        );
        let d = load(Some(&text), &src).unwrap().database.unwrap();
        assert_eq!(d.owner_password.expose(), "from-file");
    }

    #[test]
    fn the_environment_wins_over_a_secret_file_of_the_toml_file() {
        let text = FULL.replace(
            "owner_password = \"o\"",
            "owner_password_file = \"/nowhere\"",
        );
        let d = load(Some(&text), &env(&[("NO50KYEAR_DB_OWNER_PASSWORD", "env")]))
            .unwrap()
            .database
            .unwrap();
        assert_eq!(d.owner_password.expose(), "env");
    }

    #[test]
    fn every_problem_is_reported_at_once() {
        let src = env(&[
            ("NO50KYEAR_LISTEN", "localhost"),
            ("NO50KYEAR_LOG_LEVEL", "loud"),
            ("NO50KYEAR_LOG_FORMAT", "xml"),
            ("NO50KYEAR_DEFAULT_LOCALE", "fr"),
            ("NO50KYEAR_DB_PORT", "70000"),
            ("NO50KYEAR_DB_APP_PASSWORD", "a"),
            ("NO50KYEAR_DB_APP_PASSWORD_FILE", "/x"),
            ("NO50KYEAR_DB_AUTH_PASSWORD_FILE", "/missing"),
            ("NO50KYEAR_DB_SUPERUSER", "postgres"),
        ]);
        let p = problems(None, &src);
        let expect = [
            "server.listen (NO50KYEAR_LISTEN): \"localhost\" is not an address like 127.0.0.1:8080 or [::]:8080",
            "log.level (NO50KYEAR_LOG_LEVEL): \"loud\" is not one of error, warn, info, debug, trace",
            "log.format (NO50KYEAR_LOG_FORMAT): \"xml\" is not one of text, json",
            "instance.default_locale (NO50KYEAR_DEFAULT_LOCALE): \"fr\" is not one of de, en",
            "NO50KYEAR_DB_APP_PASSWORD and NO50KYEAR_DB_APP_PASSWORD_FILE are both set; use one",
            "NO50KYEAR_DB_AUTH_PASSWORD_FILE: cannot read /missing: No such file or directory",
            "database.host (NO50KYEAR_DB_HOST) is not set",
            "database.port (NO50KYEAR_DB_PORT): \"70000\" is not a port number between 1 and 65535",
            "database.owner_password (NO50KYEAR_DB_OWNER_PASSWORD or NO50KYEAR_DB_OWNER_PASSWORD_FILE) is not set",
            "database.app_password (NO50KYEAR_DB_APP_PASSWORD or NO50KYEAR_DB_APP_PASSWORD_FILE) is not set",
            "database.auth_password (NO50KYEAR_DB_AUTH_PASSWORD or NO50KYEAR_DB_AUTH_PASSWORD_FILE) is not set",
            "database.superuser and database.superuser_password (NO50KYEAR_DB_SUPERUSER, NO50KYEAR_DB_SUPERUSER_PASSWORD) must be set together or not at all",
        ];
        for e in expect {
            assert!(p.iter().any(|x| x == e), "missing: {e}\nin: {p:#?}");
        }
        assert_eq!(p.len(), expect.len(), "{p:#?}");
    }

    #[test]
    fn an_empty_secret_file_is_a_problem() {
        let mut src = env(&[
            ("NO50KYEAR_DB_HOST", "db"),
            ("NO50KYEAR_DB_OWNER_PASSWORD_FILE", "/empty"),
        ]);
        src.files.insert("/empty", "\n");
        assert!(
            problems(None, &src).contains(
                &"NO50KYEAR_DB_OWNER_PASSWORD_FILE: the file /empty is empty".to_string()
            )
        );
    }

    #[test]
    fn value_and_file_for_one_secret_in_the_toml_file() {
        let text = FULL.replace(
            "app_password = \"a\"",
            "app_password = \"a\"\napp_password_file = \"/x\"",
        );
        assert_eq!(
            problems(Some(&text), &Fake::default()),
            [
                "database.app_password and database.app_password_file are both set; use one",
                "database.app_password (NO50KYEAR_DB_APP_PASSWORD or NO50KYEAR_DB_APP_PASSWORD_FILE) is not set"
            ]
        );
    }

    #[test]
    fn an_unknown_key_names_itself_and_its_line() {
        let p = problems(
            Some("[server]\nlisten = \"127.0.0.1:1\"\nlissten = 1\n"),
            &Fake::default(),
        );
        assert_eq!(p.len(), 1);
        assert!(
            p[0].contains("lissten") && p[0].contains("line 3"),
            "{}",
            p[0]
        );
    }

    #[test]
    fn a_wrong_type_names_the_key() {
        let p = problems(Some("[database]\nport = \"x\"\n"), &Fake::default());
        assert!(p[0].contains("port") && p[0].contains("line 2"), "{}", p[0]);
    }

    #[test]
    fn superuser_pair_is_kept() {
        let src = env(&[
            ("NO50KYEAR_DB_SUPERUSER", "postgres"),
            ("NO50KYEAR_DB_SUPERUSER_PASSWORD", "s"),
        ]);
        let (user, pw) = load(Some(FULL), &src)
            .unwrap()
            .database
            .unwrap()
            .superuser
            .unwrap();
        assert_eq!((user.as_str(), pw.expose()), ("postgres", "s"));
    }

    #[test]
    fn secrets_do_not_show_in_debug_output() {
        let c = load(
            Some(FULL),
            &env(&[("NO50KYEAR_DB_OWNER_PASSWORD", "hunter2")]),
        )
        .unwrap();
        let text = format!("{c:?}");
        assert!(!text.contains("hunter2") && text.contains("***"), "{text}");
    }

    #[test]
    fn the_error_text_lists_the_problems() {
        let text = load(
            None,
            &env(&[("NO50KYEAR_LOG_LEVEL", "loud"), ("NO50KYEAR_LISTEN", "x")]),
        )
        .unwrap_err()
        .to_string();
        assert!(
            text.starts_with("the configuration is not valid:\n  - server.listen"),
            "{text}"
        );
        assert_eq!(text.lines().count(), 3);
    }

    #[test]
    fn a_language_model_is_an_address_and_a_model_or_nothing() {
        assert_eq!(load(None, &Fake::default()).unwrap().ai, None);
        let file = "[ai]\nbase_url = \"http://127.0.0.1:11434/v1/\"\nmodel = \"qwen3:4b\"\n";
        let ai = load(Some(file), &Fake::default()).unwrap().ai.unwrap();
        assert_eq!(ai.base_url, "http://127.0.0.1:11434/v1");
        assert_eq!(
            (ai.model.as_str(), ai.per_hour, ai.timeout_s),
            ("qwen3:4b", 100, 120)
        );
        assert_eq!(ai.api_key, None);
        let keyed = load(
            Some(file),
            &env(&[
                ("NO50KYEAR_AI_API_KEY", "k"),
                ("NO50KYEAR_AI_PER_HOUR", "5"),
            ]),
        )
        .unwrap()
        .ai
        .unwrap();
        assert_eq!(keyed.api_key.as_ref().map(Secret::expose), Some("k"));
        assert_eq!(keyed.per_hour, 5);
        assert_eq!(keyed.reasoning_effort, None);
        let quick = load(
            Some(file),
            &env(&[("NO50KYEAR_AI_REASONING_EFFORT", "none")]),
        )
        .unwrap()
        .ai
        .unwrap();
        assert_eq!(quick.reasoning_effort.as_deref(), Some("none"));
        let text = load(
            Some(&format!("{file}reasoning_effort = \"lots\"\n")),
            &Fake::default(),
        )
        .unwrap_err()
        .to_string();
        assert!(text.contains("ai.reasoning_effort"), "{text}");
        let text = load(Some("[ai]\nbase_url = \"ftp://x\"\n"), &Fake::default())
            .unwrap_err()
            .to_string();
        assert!(
            text.contains("ai.base_url") && text.contains("ai.model"),
            "{text}"
        );
    }

    #[test]
    fn a_key_of_claude_switches_it_on_with_its_address_and_a_model() {
        for name in ["ANTHROPIC_API_KEY", "CLAUDE_API_KEY"] {
            let ai = load(None, &env(&[(name, "sk-ant-x")])).unwrap().ai.unwrap();
            assert_eq!(ai.provider, AiProvider::Anthropic);
            assert_eq!(ai.base_url, "https://api.anthropic.com");
            assert_eq!(ai.model, ANTHROPIC_MODEL);
            assert_eq!(ai.api_key.as_ref().map(Secret::expose), Some("sk-ant-x"));
            assert_eq!(ai.max_output_tokens, 16_000);
        }
        // Model and effort as for any endpoint; Claude's own efforts.
        let ai = load(
            None,
            &env(&[
                ("ANTHROPIC_API_KEY", "k"),
                ("NO50KYEAR_AI_MODEL", "claude-sonnet-5-5"),
                ("NO50KYEAR_AI_REASONING_EFFORT", "low"),
            ]),
        )
        .unwrap()
        .ai
        .unwrap();
        assert_eq!(
            (ai.model.as_str(), ai.reasoning_effort.as_deref()),
            ("claude-sonnet-5-5", Some("low"))
        );
        let text = load(
            None,
            &env(&[
                ("ANTHROPIC_API_KEY", "k"),
                ("NO50KYEAR_AI_REASONING_EFFORT", "none"),
            ]),
        )
        .unwrap_err()
        .to_string();
        assert!(
            text.contains("ai.reasoning_effort") && text.contains("xhigh"),
            "{text}"
        );
        // Another endpoint that is configured stays the one asked.
        let file = "[ai]\nbase_url = \"http://127.0.0.1:11434/v1\"\nmodel = \"qwen3:4b\"\n";
        let ai = load(Some(file), &env(&[("ANTHROPIC_API_KEY", "k")]))
            .unwrap()
            .ai
            .unwrap();
        assert_eq!(ai.provider, AiProvider::OpenAi);
        assert_eq!(ai.api_key, None);
        // Named in the file, with the key there.
        let ai = load(
            Some("[ai]\nprovider = \"anthropic\"\napi_key = \"f\"\n"),
            &Fake::default(),
        )
        .unwrap()
        .ai
        .unwrap();
        assert_eq!(
            (ai.provider, ai.base_url.as_str()),
            (AiProvider::Anthropic, "https://api.anthropic.com")
        );
        let text = load(Some("[ai]\nprovider = \"anthropic\"\n"), &Fake::default())
            .unwrap_err()
            .to_string();
        assert!(text.contains("no key"), "{text}");
        let text = load(Some("[ai]\nprovider = \"gemini\"\n"), &Fake::default())
            .unwrap_err()
            .to_string();
        assert!(text.contains("ai.provider"), "{text}");
    }

    #[test]
    fn single_sign_on_is_all_or_nothing_and_needs_the_public_address() {
        let none = load(None, &Fake::default()).unwrap();
        assert_eq!(none.oidc, None);

        let file = "[server]\npublic_url = \"https://data.example.org\"\n\
                    [oidc]\nissuer = \"https://login.example.org/realms/staff\"\nclient_id = \"no50kyear\"\n\
                    client_secret = \"s3cret\"\ngroups_claim = \"groups\"\nscopes = [\"groups\"]\n";
        let c = load(Some(file), &Fake::default()).unwrap();
        let oidc = c.oidc.unwrap();
        assert_eq!(oidc.issuer, "https://login.example.org/realms/staff");
        assert_eq!(oidc.client_id, "no50kyear");
        assert_eq!(
            oidc.client_secret.as_ref().map(Secret::expose),
            Some("s3cret")
        );
        assert_eq!(oidc.name, "login.example.org");
        assert_eq!(oidc.scopes, ["groups"]);
        assert_eq!(oidc.groups_claim.as_deref(), Some("groups"));
        assert!(!oidc.create_accounts);
        assert!(oidc.require_verified_email);
        assert_eq!(oidc.password_login, PasswordLogin::Everyone);

        let fake = Fake {
            vars: HashMap::from([
                ("NO50KYEAR_PUBLIC_URL", "https://data.example.org"),
                ("NO50KYEAR_OIDC_ISSUER", "https://accounts.example.com"),
                ("NO50KYEAR_OIDC_CLIENT_ID", "abc"),
                ("NO50KYEAR_OIDC_NAME", "Company account"),
                ("NO50KYEAR_OIDC_CREATE_ACCOUNTS", "yes"),
                ("NO50KYEAR_OIDC_PASSWORD_LOGIN", "admins"),
                ("NO50KYEAR_OIDC_REQUIRE_VERIFIED_EMAIL", "false"),
            ]),
            ..Fake::default()
        };
        let oidc = load(None, &fake).unwrap().oidc.unwrap();
        assert_eq!(oidc.name, "Company account");
        assert_eq!(oidc.client_secret, None);
        assert!(oidc.create_accounts);
        assert!(!oidc.require_verified_email);
        assert_eq!(oidc.password_login, PasswordLogin::Admins);

        // Without the public address, without a client, a bad issuer.
        for (vars, expected) in [
            (
                vec![
                    ("NO50KYEAR_OIDC_ISSUER", "https://accounts.example.com"),
                    ("NO50KYEAR_OIDC_CLIENT_ID", "abc"),
                ],
                "server.public_url",
            ),
            (
                vec![
                    ("NO50KYEAR_PUBLIC_URL", "https://data.example.org"),
                    ("NO50KYEAR_OIDC_ISSUER", "https://accounts.example.com"),
                ],
                "oidc.client_id",
            ),
            (
                vec![
                    ("NO50KYEAR_PUBLIC_URL", "https://data.example.org"),
                    ("NO50KYEAR_OIDC_ISSUER", "accounts.example.com"),
                    ("NO50KYEAR_OIDC_CLIENT_ID", "abc"),
                ],
                "oidc.issuer",
            ),
            (
                vec![
                    ("NO50KYEAR_PUBLIC_URL", "https://data.example.org"),
                    ("NO50KYEAR_OIDC_ISSUER", "https://accounts.example.com"),
                    ("NO50KYEAR_OIDC_CLIENT_ID", "abc"),
                    ("NO50KYEAR_OIDC_PASSWORD_LOGIN", "nobody"),
                ],
                "oidc.password_login",
            ),
        ] {
            let fake = Fake {
                vars: vars.into_iter().collect(),
                ..Fake::default()
            };
            let e = load(None, &fake).unwrap_err();
            assert!(
                e.problems.iter().any(|p| p.starts_with(expected)),
                "{expected}: {:?}",
                e.problems
            );
        }
    }

    #[test]
    fn mail_is_all_or_nothing_and_needs_the_public_address() {
        let none = load(None, &Fake::default()).unwrap();
        assert_eq!(none.mail, None);
        assert_eq!(none.server.public_url, None);

        let fake = Fake {
            vars: HashMap::from([
                ("NO50KYEAR_SMTP_HOST", "mail.example.org"),
                ("NO50KYEAR_SMTP_FROM", "no-reply@example.org"),
                ("NO50KYEAR_SMTP_USER", "mailer"),
                ("NO50KYEAR_SMTP_PASSWORD", "secret"),
                ("NO50KYEAR_PUBLIC_URL", "https://data.example.org/"),
            ]),
            ..Fake::default()
        };
        let c = load(None, &fake).unwrap();
        let mail = c.mail.unwrap();
        assert_eq!(
            (
                mail.host.as_str(),
                mail.port,
                mail.security,
                mail.from.as_str()
            ),
            (
                "mail.example.org",
                587,
                MailSecurity::StartTls,
                "no-reply@example.org"
            )
        );
        let (user, password) = mail.login.unwrap();
        assert_eq!((user.as_str(), password.expose()), ("mailer", "secret"));
        assert_eq!(
            c.server.public_url.as_deref(),
            Some("https://data.example.org")
        );

        let file = "[server]\npublic_url = \"http://10.0.0.5:8080\"\n\
                    [mail]\nhost = \"relay\"\nsecurity = \"off\"\nfrom = \"db@example.org\"\n";
        let c = load(Some(file), &Fake::default()).unwrap();
        let mail = c.mail.unwrap();
        assert_eq!(
            (mail.port, mail.security, mail.login),
            (25, MailSecurity::Off, None)
        );

        let fake = Fake {
            vars: HashMap::from([
                ("NO50KYEAR_SMTP_HOST", "mail.example.org"),
                ("NO50KYEAR_SMTP_SECURITY", "ssl"),
                ("NO50KYEAR_SMTP_USER", "mailer"),
                ("NO50KYEAR_PUBLIC_URL", "data.example.org"),
            ]),
            ..Fake::default()
        };
        let found = load(None, &fake).unwrap_err().problems;
        assert_eq!(found.len(), 4, "{found:?}");
        assert!(found.iter().any(|p| p.contains("NO50KYEAR_PUBLIC_URL")));
        assert!(found.iter().any(|p| p.contains("NO50KYEAR_SMTP_FROM")));
        assert!(found.iter().any(|p| p.contains("tls, starttls, off")));
        assert!(found.iter().any(|p| p.contains("set together")));
    }

    #[test]
    fn the_imprint_is_taken_as_written_and_held_to_a_length() {
        assert_eq!(load(None, &Fake::default()).unwrap().server.imprint, None);
        let file = "[server]\nimprint = \"\"\"\n  A demo.\nContact: Jane Doe\n\"\"\"\n";
        let c = load(Some(file), &Fake::default()).unwrap();
        assert_eq!(
            c.server.imprint.as_deref(),
            Some("A demo.\nContact: Jane Doe")
        );
        let long: &'static str = Box::leak("x".repeat(IMPRINT_MAX + 1).into_boxed_str());
        let fake = Fake {
            vars: HashMap::from([("NO50KYEAR_IMPRINT", long)]),
            ..Fake::default()
        };
        let found = load(None, &fake).unwrap_err().problems;
        assert!(
            found.iter().any(|p| p.contains("NO50KYEAR_IMPRINT")),
            "{found:?}"
        );
    }

    #[test]
    fn files_go_to_the_data_directory_unless_they_have_their_own() {
        let none = load(None, &Fake::default()).unwrap();
        assert_eq!(
            (none.files.dir, none.files.max_bytes),
            (None, 50 * 1024 * 1024)
        );
        let c = load(None, &env(&[("NO50KYEAR_DATA_DIR", "/var/lib/no50kyear/")])).unwrap();
        assert_eq!(c.files.dir.as_deref(), Some("/var/lib/no50kyear/files"));
        let c = load(
            Some("[files]\ndir = \"/mnt/blobs\"\nmax_mb = 2\n"),
            &env(&[("NO50KYEAR_DATA_DIR", "/var/lib/no50kyear")]),
        )
        .unwrap();
        assert_eq!(
            (c.files.dir.as_deref(), c.files.max_bytes),
            (Some("/mnt/blobs"), 2 * 1024 * 1024)
        );
        let found = problems(None, &env(&[("NO50KYEAR_FILES_MAX_MB", "0")]));
        assert!(
            found[0].contains("files.max_mb (NO50KYEAR_FILES_MAX_MB)"),
            "{found:?}"
        );
    }

    #[test]
    fn a_bucket_takes_the_place_of_the_directory() {
        let c = load(
            None,
            &env(&[
                ("NO50KYEAR_DATA_DIR", "/var/lib/no50kyear"),
                ("NO50KYEAR_S3_BUCKET", "files"),
                ("NO50KYEAR_S3_ENDPOINT", "http://minio:9000/"),
                ("NO50KYEAR_S3_ACCESS_KEY", "key"),
                ("NO50KYEAR_S3_SECRET_KEY", "secret"),
            ]),
        )
        .unwrap();
        assert_eq!(c.files.dir, None);
        let s3 = c.files.s3.unwrap();
        assert_eq!(
            (
                s3.bucket.as_str(),
                s3.endpoint.as_deref(),
                s3.region.as_str(),
                s3.secret_key.expose()
            ),
            ("files", Some("http://minio:9000"), "us-east-1", "secret")
        );
        let found = problems(
            None,
            &env(&[
                ("NO50KYEAR_S3_ENDPOINT", "minio:9000"),
                ("NO50KYEAR_S3_ACCESS_KEY", "key"),
                ("NO50KYEAR_FILES_DIR", "/mnt/blobs"),
            ]),
        );
        assert_eq!(found.len(), 4, "{found:?}");
    }

    #[test]
    fn backups_go_to_the_data_directory_unless_they_have_their_own() {
        let none = load(None, &Fake::default()).unwrap();
        assert_eq!((none.backup.dir, none.backup.keep), (None, 7));
        assert_eq!(none.map, None);
        let c = load(None, &env(&[("NO50KYEAR_DATA_DIR", "/var/lib/no50kyear")])).unwrap();
        assert_eq!(c.backup.dir.as_deref(), Some("/var/lib/no50kyear/backups"));
        let c = load(
            Some("[backup]\ndir = \"/mnt/backups\"\nkeep = 30\n"),
            &env(&[("NO50KYEAR_DATA_DIR", "/var/lib/no50kyear")]),
        )
        .unwrap();
        assert_eq!(
            (c.backup.dir.as_deref(), c.backup.keep),
            (Some("/mnt/backups"), 30)
        );
        let found = problems(None, &env(&[("NO50KYEAR_BACKUP_KEEP", "0")]));
        assert!(
            found[0].contains("backup.keep (NO50KYEAR_BACKUP_KEEP)"),
            "{found:?}"
        );
    }

    #[test]
    fn a_map_needs_an_address_of_tiles() {
        let file = "[map]\ntiles = \"https://tiles.example.org/{z}/{x}/{y}.png\"\nattribution = \"© Example\"\n";
        let c = load(Some(file), &Fake::default()).unwrap();
        assert_eq!(
            c.map,
            Some(Map {
                tiles: "https://tiles.example.org/{z}/{x}/{y}.png".into(),
                attribution: "© Example".into(),
            })
        );
        let found = problems(
            None,
            &env(&[("NO50KYEAR_MAP_TILES", "tiles.example.org/{z}/{x}")]),
        );
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].starts_with("map.tiles (NO50KYEAR_MAP_TILES)"),
            "{found:?}"
        );
    }

    #[test]
    fn server_scripts_are_off_unless_switched_on_and_their_limits_are_kept() {
        let c = load(None, &Fake::default()).unwrap();
        assert!(!c.scripts.server);
        assert_eq!(
            (
                c.scripts.pool,
                c.scripts.cpu_ms,
                c.scripts.wall_ms,
                c.scripts.memory_mb,
                c.scripts.stack_kb
            ),
            (2, 1000, 5000, 32, 512)
        );
        let c = load(
            Some("[scripts]\nserver = true\npool = 4\ncpu_ms = 500\n"),
            &Fake::default(),
        )
        .unwrap();
        assert!(c.scripts.server);
        assert_eq!((c.scripts.pool, c.scripts.cpu_ms), (4, 500));
        let c = load(None, &env(&[("NO50KYEAR_SCRIPTS_SERVER", "on")])).unwrap();
        assert!(c.scripts.server);
        let found = problems(None, &env(&[("NO50KYEAR_SCRIPTS_SERVER", "maybe")]));
        assert!(found[0].starts_with("scripts.server"), "{found:?}");
        let found = problems(None, &env(&[("NO50KYEAR_SCRIPTS_MEMORY_MB", "2")]));
        assert_eq!(found.len(), 1, "{found:?}");
    }

    #[test]
    fn scripts_may_call_only_addresses_given_in_full() {
        assert!(
            load(None, &Fake::default())
                .unwrap()
                .scripts
                .http_allow
                .is_empty()
        );
        let file =
            "[scripts]\nhttp_allow = [\"https://api.example.org/v2\", \"http://10.0.0.5:8080\"]\n";
        let c = load(Some(file), &Fake::default()).unwrap();
        assert_eq!(
            c.scripts.http_allow,
            vec!["https://api.example.org/v2", "http://10.0.0.5:8080"]
        );
        let c = load(
            None,
            &env(&[(
                "NO50KYEAR_SCRIPTS_HTTP_ALLOW",
                " https://a.example.org , https://b.example.org/x",
            )]),
        )
        .unwrap();
        assert_eq!(c.scripts.http_allow.len(), 2);
        // The new name (6.4b) comes before the old one.
        let c = load(
            Some("[http]\nallow = [\"https://hooks.example.org\"]\n[scripts]\nhttp_allow = [\"https://old.example.org\"]\n"),
            &Fake::default(),
        )
        .unwrap();
        assert_eq!(c.scripts.http_allow, vec!["https://hooks.example.org"]);
        assert!(!c.scripts.http_private);
        let c = load(
            Some("[http]\nallow = [\"http://erp.internal\"]\nallow_private = true\n"),
            &Fake::default(),
        )
        .unwrap();
        assert!(c.scripts.http_private);
        let c = load(None, &env(&[("NO50KYEAR_HTTP_ALLOW_PRIVATE", "yes")])).unwrap();
        assert!(c.scripts.http_private);
        assert!(load(None, &env(&[("NO50KYEAR_HTTP_ALLOW_PRIVATE", "maybe")])).is_err());
        let c = load(
            None,
            &env(&[
                ("NO50KYEAR_HTTP_ALLOW", "https://new.example.org"),
                ("NO50KYEAR_SCRIPTS_HTTP_ALLOW", "https://old.example.org"),
            ]),
        )
        .unwrap();
        assert_eq!(c.scripts.http_allow, vec!["https://new.example.org"]);
        for wrong in [
            "api.example.org",
            "ftp://api.example.org",
            "https://",
            "https://user@api.example.org",
            "https://api.example.org/?key=1",
            "https://api.example.org/#x",
            "https://api.example.org\\@evil.test",
        ] {
            let found = problems(None, &env(&[("NO50KYEAR_SCRIPTS_HTTP_ALLOW", wrong)]));
            assert_eq!(found.len(), 1, "{wrong}: {found:?}");
            assert!(found[0].starts_with("http.allow"), "{found:?}");
        }
    }
}
