// SPDX-License-Identifier: MIT OR Apache-2.0

//! A browser as far as the server can tell: cookies, the CSRF token, htmx.

use anyhow::{Context, bail};
use reqwest::Method;
use std::collections::BTreeMap;
use std::time::Duration;

pub struct Answer {
    pub status: u16,
    pub redirect: String,
    pub body: String,
}

#[derive(Clone)]
pub struct Browser {
    http: reqwest::Client,
    base: String,
    cookies: BTreeMap<String, String>,
    csrf: String,
    from: String,
}

impl Browser {
    /// A browser at `base`, coming from the address `from`.
    pub fn new(base: &str, from: &str) -> anyhow::Result<Browser> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(600))
            .pool_max_idle_per_host(4)
            .build()?;
        Ok(Browser {
            http,
            base: base.trim_end_matches('/').to_string(),
            cookies: BTreeMap::new(),
            csrf: String::new(),
            from: from.to_string(),
        })
    }

    fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.base))
            .header("x-forwarded-for", &self.from);
        if !self.cookies.is_empty() {
            let line: Vec<String> = self
                .cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect();
            request = request.header("cookie", line.join("; "));
        }
        if !self.csrf.is_empty() {
            request = request
                .header("hx-request", "true")
                .header("x-csrf-token", &self.csrf);
        }
        request
    }

    fn keep_cookies(&mut self, response: &reqwest::Response) {
        for value in response.headers().get_all("set-cookie") {
            let Ok(text) = value.to_str() else { continue };
            let (pair, attributes) = text.split_once(';').unwrap_or((text, ""));
            if let Some((name, value)) = pair.split_once('=') {
                if attributes.contains("Max-Age=0") {
                    self.cookies.remove(name);
                } else {
                    self.cookies.insert(name.to_string(), value.to_string());
                }
            }
        }
    }

    pub async fn send(
        &mut self,
        method: Method,
        path: &str,
        body: Option<(&str, Vec<u8>)>,
    ) -> anyhow::Result<Answer> {
        let mut request = self.request(method, path);
        if let Some((kind, bytes)) = body {
            request = request.header("content-type", kind).body(bytes);
        }
        let response = request.send().await.with_context(|| path.to_string())?;
        self.keep_cookies(&response);
        let status = response.status().as_u16();
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string()
        };
        let redirect = match header("hx-redirect") {
            r if r.is_empty() => header("location"),
            r => r,
        };
        let body = response.text().await?;
        Ok(Answer {
            status,
            redirect,
            body,
        })
    }

    pub async fn get(&mut self, path: &str) -> anyhow::Result<Answer> {
        self.send(Method::GET, path, None).await
    }

    pub async fn form(&mut self, method: Method, path: &str, form: &str) -> anyhow::Result<Answer> {
        let body = form.as_bytes().to_vec();
        self.send(
            method,
            path,
            Some(("application/x-www-form-urlencoded", body)),
        )
        .await
    }

    /// Opens the login page, sends the form, then reads the token htmx sends.
    pub async fn login(&mut self, email: &str, password: &str) -> anyhow::Result<()> {
        self.csrf.clear();
        let page = self.get("/login").await?;
        let token = between(&page.body, "name=\"_csrf\" value=\"", "\"")
            .context("the login page has no CSRF field")?;
        let form = format!(
            "_csrf={token}&email={}&password={}&next=",
            escape(email),
            escape(password)
        );
        let done = self.form(Method::POST, "/login", &form).await?;
        if done.status != 303 {
            bail!("login of {email}: {} {}", done.status, done.body);
        }
        let account = self.get("/account").await?;
        self.csrf = between(&account.body, "x-csrf-token&quot;:&quot;", "&quot;")
            .context("the account page has no CSRF header")?
            .to_string();
        Ok(())
    }

    /// The stream of live updates; the caller reads it with `chunk`.
    pub async fn stream(&self, path: &str) -> anyhow::Result<reqwest::Response> {
        let response = self
            .request(Method::GET, path)
            .header("accept", "text/event-stream")
            .timeout(Duration::from_secs(3600))
            .send()
            .await?;
        if response.status() != 200 {
            bail!("stream {path}: {}", response.status());
        }
        Ok(response)
    }
}

/// The text between `start` and the next `end`.
pub fn between<'t>(text: &'t str, start: &str, end: &str) -> Option<&'t str> {
    let at = text.find(start)? + start.len();
    let len = text[at..].find(end)?;
    Some(&text[at..at + len])
}

/// Every text between `start` and the next `end`.
pub fn all_between<'t>(text: &'t str, start: &str, end: &str) -> Vec<&'t str> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(start) {
        rest = &rest[at + start.len()..];
        match rest.find(end) {
            Some(len) => {
                found.push(&rest[..len]);
                rest = &rest[len..];
            }
            None => break,
        }
    }
    found
}

/// A value for a form or query string.
pub fn escape(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// An address the page wrote into an attribute.
pub fn unescape_attribute(text: &str) -> String {
    text.replace("&amp;", "&")
}
