// SPDX-License-Identifier: MIT OR Apache-2.0

//! A site with the sample data and a browser that keeps cookies, for the
//! tests that go through the router.

#![allow(dead_code)]

use axum::Router;
use axum::body::Body;
use axum::http::header::{CONTENT_TYPE, COOKIE, SET_COOKIE};
use axum::http::{Method, Request, StatusCode};
use no50kyear_auth::{Auth, Settings, set_password};
use no50kyear_catalog::testing::TestDb;
use no50kyear_core::config::SecureCookies;
use no50kyear_core::i18n::Locale;
use no50kyear_web::{AppState, router};
use std::collections::BTreeMap;
use std::sync::Arc;
use tower::ServiceExt;

pub const PASSWORD: &str = "correct horse battery";
/// The largest file the test site takes.
pub const FILE_MAX: u64 = 64 * 1024;

pub struct Site {
    pub t: TestDb,
    pub app: Router,
    /// The store of the site, for tests that play the worker.
    pub files: Arc<no50kyear_files::Files>,
    /// The hub of live updates; a test that wants them starts the listener.
    pub live: Arc<no50kyear_web::live::Hub>,
}

/// The sample data, with a password for Alice, Bob, Carol and Dave.
pub async fn site_with(settings: Settings, secure: SecureCookies) -> Site {
    site_storing(settings, secure, FILE_MAX).await
}

/// The same, with a store that takes files of up to `file_max` bytes.
#[allow(dead_code)]
pub async fn site_storing(settings: Settings, secure: SecureCookies, file_max: u64) -> Site {
    let t = TestDb::migrated().await.with_inventory().await;
    for who in ["alice", "bob", "carol", "dave"] {
        set_password(t.db.auth(), &format!("{who}@example.org"), PASSWORD)
            .await
            .unwrap();
    }
    let files = Arc::new(no50kyear_files::Files::memory(file_max));
    let live = no50kyear_web::live::Hub::new();
    let state = AppState {
        db: t.db.clone(),
        auth: Arc::new(Auth::new(t.db.clone(), settings)),
        catalog: no50kyear_catalog::CatalogCache::new(),
        default_locale: Locale::En,
        secure_cookies: secure,
        trusted_proxies: Arc::new(Vec::new()),
        files: files.clone(),
        live: live.clone(),
        map: None,
        imprint: None,
        outbound: Arc::new(no50kyear_script::http::Outbound::none()),
        backups: None,
        key: Some(test_key()),
        ai: None,
    };
    Site {
        app: router(state),
        t,
        files,
        live,
    }
}

/// The same site, sending its mail to an SMTP server without TLS on this
/// machine. A port nobody listens on is a mail server that is down.
pub async fn site_mailing(port: u16) -> Site {
    let site = site().await;
    let mail = no50kyear_core::config::Mail {
        host: "127.0.0.1".into(),
        port,
        security: no50kyear_core::config::MailSecurity::Off,
        login: None,
        from: "no-reply@example.org".into(),
        per_hour: 500,
    };
    let mailer = no50kyear_auth::Mailer::new(&mail, "https://data.example.org").unwrap();
    let state = AppState {
        db: site.t.db.clone(),
        auth: Arc::new(
            Auth::new(
                site.t.db.clone(),
                Settings {
                    account_burst: 1000,
                    client_burst: 1000,
                    ..Settings::default()
                },
            )
            .with_mailer(mailer),
        ),
        catalog: no50kyear_catalog::CatalogCache::new(),
        default_locale: Locale::En,
        secure_cookies: SecureCookies::Auto,
        trusted_proxies: Arc::new(Vec::new()),
        files: site.files.clone(),
        live: site.live.clone(),
        map: None,
        imprint: None,
        outbound: Arc::new(no50kyear_script::http::Outbound::none()),
        backups: None,
        key: Some(test_key()),
        ai: None,
    };
    Site {
        app: router(state),
        t: site.t,
        files: site.files,
        live: site.live,
    }
}

/// The sample site, with its state changed as `change` says.
#[allow(dead_code)]
pub async fn site_changed(change: impl FnOnce(&mut AppState)) -> Site {
    let site = site().await;
    let mut state = AppState {
        db: site.t.db.clone(),
        auth: Arc::new(Auth::new(
            site.t.db.clone(),
            Settings {
                account_burst: 1000,
                client_burst: 1000,
                ..Settings::default()
            },
        )),
        catalog: no50kyear_catalog::CatalogCache::new(),
        default_locale: Locale::En,
        secure_cookies: SecureCookies::Auto,
        trusted_proxies: Arc::new(Vec::new()),
        files: site.files.clone(),
        live: site.live.clone(),
        map: None,
        imprint: None,
        outbound: Arc::new(no50kyear_script::http::Outbound::none()),
        backups: None,
        key: Some(test_key()),
        ai: None,
    };
    change(&mut state);
    Site {
        app: router(state),
        t: site.t,
        files: site.files,
        live: site.live,
    }
}

/// The sample site, with a tile source for maps.
pub async fn site_with_map(map: no50kyear_core::config::Map) -> Site {
    let site = site().await;
    let state = AppState {
        db: site.t.db.clone(),
        auth: Arc::new(Auth::new(
            site.t.db.clone(),
            Settings {
                account_burst: 1000,
                client_burst: 1000,
                ..Settings::default()
            },
        )),
        catalog: no50kyear_catalog::CatalogCache::new(),
        default_locale: Locale::En,
        secure_cookies: SecureCookies::Auto,
        trusted_proxies: Arc::new(Vec::new()),
        files: site.files.clone(),
        live: site.live.clone(),
        map: Some(Arc::new(map)),
        imprint: None,
        outbound: Arc::new(no50kyear_script::http::Outbound::none()),
        backups: None,
        key: Some(test_key()),
        ai: None,
    };
    Site {
        app: router(state),
        t: site.t,
        files: site.files,
        live: site.live,
    }
}

/// The sample site, whose page scripts may call these addresses.
#[allow(dead_code)]
pub async fn site_with_outbound(allow: &[String]) -> Site {
    let site = site().await;
    let state = AppState {
        db: site.t.db.clone(),
        auth: Arc::new(Auth::new(
            site.t.db.clone(),
            Settings {
                account_burst: 1000,
                client_burst: 1000,
                ..Settings::default()
            },
        )),
        catalog: no50kyear_catalog::CatalogCache::new(),
        default_locale: Locale::En,
        secure_cookies: SecureCookies::Auto,
        trusted_proxies: Arc::new(Vec::new()),
        files: site.files.clone(),
        live: site.live.clone(),
        map: None,
        imprint: None,
        outbound: Arc::new(no50kyear_script::http::Outbound::new(allow).unwrap()),
        backups: None,
        key: Some(test_key()),
        ai: None,
    };
    Site {
        app: router(state),
        t: site.t,
        files: site.files,
        live: site.live,
    }
}

/// Adds Root, an instance administrator, and Olga, administrator of
/// organization 1. Neither is a member of a workspace.
pub async fn with_administrators(site: &Site) {
    for (name, instance_admin) in [("root", true), ("olga", false)] {
        no50kyear_auth::create_user(
            site.t.db.auth(),
            no50kyear_auth::NewUser {
                email: format!("{name}@example.org"),
                display_name: name.to_string(),
                password: PASSWORD.to_string(),
                locale: "en".into(),
                time_zone: "UTC".into(),
                instance_admin,
            },
        )
        .await
        .unwrap();
    }
    site.t
        .owner_sql(
            "INSERT INTO meta.organization_member \
             SELECT 1, id, true FROM meta.usr WHERE email = 'olga@example.org'",
        )
        .await;
}

pub async fn site() -> Site {
    let relaxed = Settings {
        account_burst: 1000,
        client_burst: 1000,
        ..Settings::default()
    };
    site_with(relaxed, SecureCookies::Auto).await
}

pub struct Answer {
    pub status: StatusCode,
    pub headers: axum::http::HeaderMap,
    pub body: String,
    /// The body as it came, for answers that are no text (a PDF).
    #[allow(dead_code)]
    pub bytes: Vec<u8>,
}

impl Answer {
    pub fn header(&self, name: impl axum::http::header::AsHeaderName) -> &str {
        self.headers
            .get(name)
            .map_or("", |v| v.to_str().unwrap_or(""))
    }

    pub fn cookies_set(&self) -> Vec<String> {
        self.headers
            .get_all(SET_COOKIE)
            .iter()
            .map(|v| v.to_str().unwrap().to_string())
            .collect()
    }

    /// The CSRF token the page tells htmx to send.
    pub fn csrf_header(&self) -> String {
        let marker = "x-csrf-token&quot;:&quot;";
        let start = self.body.find(marker).expect("a page with hx-headers") + marker.len();
        self.body[start..].split('&').next().unwrap().to_string()
    }

    /// The CSRF token in the first form of the page.
    pub fn csrf(&self) -> String {
        let marker = "name=\"_csrf\" value=\"";
        let start = self.body.find(marker).expect("a form with a CSRF field") + marker.len();
        self.body[start..].split('"').next().unwrap().to_string()
    }
}

/// A browser: keeps cookies, sends extra headers.
#[derive(Default, Clone)]
pub struct Browser {
    pub cookies: BTreeMap<String, String>,
    pub headers: Vec<(&'static str, String)>,
}

impl Browser {
    /// The cookies as a request header, for a request a test sends itself.
    pub fn cookie_header(&self) -> String {
        let pairs: Vec<String> = self
            .cookies
            .iter()
            .map(|(n, v)| format!("{n}={v}"))
            .collect();
        pairs.join("; ")
    }

    pub fn with(mut self, name: &'static str, value: &str) -> Browser {
        self.headers.push((name, value.to_string()));
        self
    }

    pub async fn send(
        &mut self,
        site: &Site,
        method: Method,
        path: &str,
        form: Option<&str>,
    ) -> Answer {
        self.send_raw(site, method, path, form, true).await
    }

    pub async fn send_raw(
        &mut self,
        site: &Site,
        method: Method,
        path: &str,
        form: Option<&str>,
        as_form: bool,
    ) -> Answer {
        self.send_body(
            site,
            method,
            path,
            form.map(|f| f.as_bytes().to_vec()),
            as_form,
        )
        .await
    }

    /// A request whose body is any bytes (a file that is no text).
    pub async fn send_body(
        &mut self,
        site: &Site,
        method: Method,
        path: &str,
        form: Option<Vec<u8>>,
        as_form: bool,
    ) -> Answer {
        let mut request = Request::builder().method(method).uri(path);
        if !self.cookies.is_empty() {
            let line: Vec<String> = self
                .cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect();
            request = request.header(COOKIE, line.join("; "));
        }
        for (name, value) in &self.headers {
            request = request.header(*name, value);
        }
        let body = match form {
            Some(form) => {
                if as_form {
                    request = request.header(CONTENT_TYPE, "application/x-www-form-urlencoded");
                }
                Body::from(form)
            }
            None => Body::empty(),
        };
        let response = site
            .app
            .clone()
            .oneshot(request.body(body).unwrap())
            .await
            .unwrap();
        let (parts, body) = response.into_parts();
        for value in parts.headers.get_all(SET_COOKIE) {
            let text = value.to_str().unwrap();
            let (pair, attributes) = text.split_once(';').unwrap();
            let (name, value) = pair.split_once('=').unwrap();
            if attributes.contains("Max-Age=0") {
                self.cookies.remove(name);
            } else {
                self.cookies.insert(name.to_string(), value.to_string());
            }
        }
        let bytes = axum::body::to_bytes(body, 64 << 20).await.unwrap();
        Answer {
            status: parts.status,
            headers: parts.headers,
            body: String::from_utf8_lossy(&bytes).into_owned(),
            bytes: bytes.to_vec(),
        }
    }

    pub async fn get(&mut self, site: &Site, path: &str) -> Answer {
        self.send(site, Method::GET, path, None).await
    }

    pub async fn post(&mut self, site: &Site, path: &str, form: &str) -> Answer {
        self.send(site, Method::POST, path, Some(form)).await
    }

    /// The same browser sending requests the way htmx does: marked as such,
    /// with the CSRF token of the session in a header, and optionally with the
    /// id of the element it will swap.
    pub async fn htmx(&mut self, site: &Site, target: Option<&str>) -> Browser {
        let token = self.get(site, "/account").await.csrf_header();
        let mut like_htmx = self
            .clone()
            .with("hx-request", "true")
            .with("x-csrf-token", &token);
        if let Some(target) = target {
            like_htmx = like_htmx.with("hx-target", target);
        }
        like_htmx
    }

    /// Sends a JSON body, as the grid script does.
    pub async fn json(&mut self, site: &Site, method: Method, path: &str, body: &str) -> Answer {
        let mut sender = self.clone().with("content-type", "application/json");
        let answer = sender.send_raw(site, method, path, Some(body), false).await;
        self.cookies = sender.cookies;
        answer
    }

    pub async fn patch(&mut self, site: &Site, path: &str, form: &str) -> Answer {
        self.send(site, Method::PATCH, path, Some(form)).await
    }

    #[allow(dead_code)]
    pub async fn put(&mut self, site: &Site, path: &str, form: &str) -> Answer {
        self.send(site, Method::PUT, path, Some(form)).await
    }

    pub async fn delete(&mut self, site: &Site, path: &str) -> Answer {
        self.send(site, Method::DELETE, path, None).await
    }

    /// A browser in which this person of the sample data is logged in.
    pub async fn of(site: &Site, who: &str) -> Browser {
        let mut browser = Browser::default();
        let answer = browser
            .login(site, &format!("{who}@example.org"), PASSWORD)
            .await;
        assert_eq!(answer.status, StatusCode::SEE_OTHER, "{who} logs in");
        browser
    }

    /// Opens the login page and submits the form.
    pub async fn login(&mut self, site: &Site, email: &str, password: &str) -> Answer {
        let page = self.get(site, "/login").await;
        assert_eq!(page.status, StatusCode::OK);
        let form = format!(
            "_csrf={}&email={email}&password={password}&next=",
            page.csrf()
        );
        self.post(site, "/login", &form).await
    }
}

pub async fn sessions(site: &Site) -> i64 {
    site.t.count("SELECT count(*) FROM meta.session WHERE kind = 'browser' AND label IS NULL AND created_by IS NOT NULL").await
}

/// A mail server for the tests (step6-goal.md Q13): it takes every mail
/// and keeps it as it came, headers and body.
pub struct Sink {
    pub port: u16,
    pub mails: Arc<std::sync::Mutex<Vec<String>>>,
}

impl Sink {
    pub fn mails(&self) -> Vec<String> {
        self.mails.lock().unwrap().clone()
    }
}

/// Starts a [`Sink`] on a free port of this machine.
pub async fn smtp_sink() -> Sink {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let mails = Arc::new(std::sync::Mutex::new(Vec::new()));
    let kept = mails.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let kept = kept.clone();
            tokio::spawn(async move {
                let _ = smtp_session(socket, kept).await;
            });
        }
    });
    Sink { port, mails }
}

/// One conversation: just enough SMTP for a client that sends.
async fn smtp_session(
    socket: tokio::net::TcpStream,
    kept: Arc<std::sync::Mutex<Vec<String>>>,
) -> std::io::Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let (read, mut write) = socket.into_split();
    let mut read = BufReader::new(read);
    write.write_all(b"220 sink ESMTP\r\n").await?;
    let mut line = String::new();
    loop {
        line.clear();
        if read.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let command = line.trim_end().to_ascii_uppercase();
        let answer: &[u8] = if command.starts_with("EHLO") {
            b"250-sink\r\n250 8BITMIME\r\n"
        } else if command.starts_with("DATA") {
            write.write_all(b"354 go on\r\n").await?;
            let mut message = String::new();
            loop {
                line.clear();
                if read.read_line(&mut line).await? == 0 {
                    return Ok(());
                }
                if line == ".\r\n" || line == ".\n" {
                    break;
                }
                // A line that began with a dot has one more on the wire.
                message.push_str(line.strip_prefix('.').unwrap_or(&line));
            }
            kept.lock().unwrap().push(message);
            b"250 kept\r\n"
        } else if command.starts_with("QUIT") {
            write.write_all(b"221 bye\r\n").await?;
            return Ok(());
        } else if ["HELO", "MAIL", "RCPT", "RSET", "NOOP"]
            .iter()
            .any(|c| command.starts_with(c))
        {
            b"250 ok\r\n"
        } else {
            b"502 not here\r\n"
        };
        write.write_all(answer).await?;
    }
}

/// The instance key of every test site: one key, so that what one site
/// seals the job handlers of a test open.
pub fn test_key() -> Arc<no50kyear_core::seal::Key> {
    static KEY: std::sync::OnceLock<Arc<no50kyear_core::seal::Key>> = std::sync::OnceLock::new();
    KEY.get_or_init(|| Arc::new(no50kyear_core::seal::Key::generate()))
        .clone()
}

/// A language model for tests (plan 5.9): an OpenAI-compatible endpoint
/// on a free port that answers the contents of `answers` one after the
/// other (an answer `"!500"` is a server error) and keeps every request.
#[allow(dead_code)]
pub struct Model {
    pub url: String,
    pub answers: Arc<std::sync::Mutex<std::collections::VecDeque<String>>>,
    pub asked: Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
}

#[allow(dead_code)]
impl Model {
    pub fn answer(&self, text: &str) {
        self.answers.lock().unwrap().push_back(text.to_string());
    }

    /// The requests the model got, as JSON.
    pub fn asked(&self) -> Vec<serde_json::Value> {
        self.asked.lock().unwrap().clone()
    }
}

#[allow(dead_code)]
pub async fn fake_model() -> Model {
    use axum::routing::post;
    let answers = Arc::new(std::sync::Mutex::new(
        std::collections::VecDeque::<String>::new(),
    ));
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (a, k) = (answers.clone(), asked.clone());
    let (a2, k2) = (answers.clone(), asked.clone());
    let app = axum::Router::new().route(
        "/v1/chat/completions",
        post(move |body: String| {
            let (a, k) = (a.clone(), k.clone());
            async move {
                k.lock()
                    .unwrap()
                    .push(serde_json::from_str::<serde_json::Value>(&body).unwrap());
                let next = a.lock().unwrap().pop_front().unwrap_or_else(|| "OK".into());
                if next == "!500" {
                    return (
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                        "broken".to_string(),
                    );
                }
                let answer = serde_json::json!({
                    "choices": [{"message": {"role": "assistant", "content": next}}],
                    "usage": {"prompt_tokens": 12, "completion_tokens": 3},
                });
                (axum::http::StatusCode::OK, answer.to_string())
            }
        }),
    );
    // Anthropic's Messages API (Q165): the same queue, its shape; "!refuse"
    // is a refusal.
    let app = app.route(
        "/v1/messages",
        post(move |headers: axum::http::HeaderMap, body: String| {
            let (a, k) = (a2.clone(), k2.clone());
            async move {
                let mut read = serde_json::from_str::<serde_json::Value>(&body).unwrap();
                read["_headers"] = serde_json::json!({
                    "anthropic-version": headers.get("anthropic-version").and_then(|v| v.to_str().ok()),
                    "x-api-key": headers.get("x-api-key").and_then(|v| v.to_str().ok()),
                    "authorization": headers.get("authorization").and_then(|v| v.to_str().ok()),
                });
                k.lock().unwrap().push(read);
                let next = a.lock().unwrap().pop_front().unwrap_or_else(|| "OK".into());
                let answer = if next == "!refuse" {
                    serde_json::json!({"type": "message", "content": [], "stop_reason": "refusal",
                                       "usage": {"input_tokens": 12, "output_tokens": 0}})
                } else {
                    serde_json::json!({"type": "message", "stop_reason": "end_turn",
                                       "content": [{"type": "thinking", "thinking": ""},
                                                   {"type": "text", "text": next}],
                                       "usage": {"input_tokens": 12, "output_tokens": 3}})
                };
                (axum::http::StatusCode::OK, answer.to_string())
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Model {
        url,
        answers,
        asked,
    }
}

/// The sample site with a language model at `url` (plan 5.9).
#[allow(dead_code)]
pub async fn site_with_ai(url: &str, per_hour: u32) -> Site {
    site_with_model(url, "test-model", 10, per_hour).await
}

/// The sample site with the language model `model` at `url`.
#[allow(dead_code)]
pub async fn site_with_model(url: &str, model: &str, timeout_s: u32, per_hour: u32) -> Site {
    site_with_language_model(no50kyear_core::config::Ai {
        provider: no50kyear_core::config::AiProvider::OpenAi,
        base_url: url.to_string(),
        model: model.into(),
        api_key: None,
        timeout_s,
        max_output_tokens: 8000,
        reasoning_effort: std::env::var("NO50KYEAR_TEST_AI_REASONING_EFFORT").ok(),
        per_hour,
    })
    .await
}

/// The sample site with the language model `[ai]` describes.
#[allow(dead_code)]
pub async fn site_with_language_model(ai: no50kyear_core::config::Ai) -> Site {
    let site = site().await;
    let provider = no50kyear_script::ai::Provider::new(&ai).unwrap();
    let state = AppState {
        db: site.t.db.clone(),
        auth: Arc::new(Auth::new(
            site.t.db.clone(),
            Settings {
                account_burst: 1000,
                client_burst: 1000,
                ..Settings::default()
            },
        )),
        catalog: no50kyear_catalog::CatalogCache::new(),
        default_locale: Locale::En,
        secure_cookies: SecureCookies::Auto,
        trusted_proxies: Arc::new(Vec::new()),
        files: site.files.clone(),
        live: site.live.clone(),
        map: None,
        imprint: None,
        outbound: Arc::new(no50kyear_script::http::Outbound::none()),
        backups: None,
        key: Some(test_key()),
        ai: Some(Arc::new(provider)),
    };
    Site {
        app: router(state),
        t: site.t,
        files: site.files,
        live: site.live,
    }
}
