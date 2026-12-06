// SPDX-License-Identifier: MIT OR Apache-2.0

//! The language model of the AI module (plan 5.9, PROGRESS Q164): one
//! client for the endpoint the operator configured (`[ai]`), speaking the
//! OpenAI chat completions API — which hosted services and local servers
//! (Ollama, llama.cpp, vLLM) all offer — or Anthropic's Messages API for
//! Claude (Q165). Its address is the operator's, so
//! the client is its own and may reach a private address; it is used for
//! nothing else. No redirects, no proxy from the environment, a time
//! limit, an answer of at most 2 MB.
//!
//! The model never touches the database: what it answers is text, which
//! the callers check (a change plan through the DDL engine, a filter
//! through the expression compiler, a script as a draft) before anything
//! of it is used.

use std::time::{Duration, Instant};

use no50kyear_core::config::{Ai, AiProvider};
use serde_json::{Value as Json, json};

/// The version of Anthropic's API the requests are written for.
const ANTHROPIC_VERSION: &str = "2026-10-21";

/// Claude models whose refusals the API can hand to another model in the
/// same call (`fallbacks`); on Anthropic's own address only.
const WITH_FALLBACKS: [&str; 5] = [
    "claude-opus-5-5",
    "claude-opus-5",
    "claude-sonnet-5-5",
    "claude-fable-5-1",
    "claude-fable-5-2",
];

/// The most an answer of the endpoint may be.
const ANSWER_MAX: usize = 2 * 1024 * 1024;

/// One message of a conversation.
#[derive(Debug, Clone)]
pub struct Message {
    /// `system`, `user` or `assistant`.
    pub role: &'static str,
    pub content: String,
}

impl Message {
    pub fn system(text: impl Into<String>) -> Self {
        Message {
            role: "system",
            content: text.into(),
        }
    }

    pub fn user(text: impl Into<String>) -> Self {
        Message {
            role: "user",
            content: text.into(),
        }
    }
}

/// What the model answered.
#[derive(Debug, Clone)]
pub struct Answer {
    pub text: String,
    pub tokens_in: Option<i64>,
    pub tokens_out: Option<i64>,
    pub duration: Duration,
}

/// Why there is no answer; the text is for the log and the administrator,
/// never shown with anything secret in it.
#[derive(Debug, Clone)]
pub struct Failed {
    pub reason: String,
    pub duration: Duration,
}

/// The configured endpoint.
pub struct Provider {
    client: reqwest::Client,
    kind: AiProvider,
    url: String,
    model: String,
    key: Option<String>,
    max_tokens: u32,
    effort: Option<String>,
    /// Requests of one workspace in an hour.
    pub per_hour: u32,
}

impl std::fmt::Debug for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Provider")
            .field("url", &self.url)
            .field("model", &self.model)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl Provider {
    pub fn new(config: &Ai) -> Result<Provider, String> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(Duration::from_secs(u64::from(config.timeout_s)))
            .connect_timeout(Duration::from_secs(10))
            .user_agent(concat!("no50kyear/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| format!("the HTTP client for the language model: {e}"))?;
        Ok(Provider {
            client,
            kind: config.provider,
            url: match config.provider {
                AiProvider::OpenAi => format!("{}/chat/completions", config.base_url),
                AiProvider::Anthropic => format!("{}/v1/messages", config.base_url),
            },
            model: config.model.clone(),
            key: config.api_key.as_ref().map(|k| k.expose().to_string()),
            max_tokens: config.max_output_tokens,
            effort: config.reasoning_effort.clone(),
            per_hour: config.per_hour,
        })
    }

    /// The model's name, for the log.
    pub fn model(&self) -> &str {
        &self.model
    }

    /// Asks the model. With `json`, it is asked to answer one JSON object
    /// (`response_format`), and the answer is cut to that object.
    pub async fn chat(&self, messages: &[Message], json: bool) -> Result<Answer, Failed> {
        let started = Instant::now();
        let failed = |reason: String| Failed {
            reason,
            duration: started.elapsed(),
        };
        let request = match self.kind {
            AiProvider::OpenAi => self.openai_request(messages, json),
            AiProvider::Anthropic => self.anthropic_request(messages),
        };
        let mut response = request.send().await.map_err(|e| {
            failed(if e.is_timeout() {
                "the language model did not answer in time".into()
            } else {
                format!("the language model cannot be reached: {}", without_url(&e))
            })
        })?;
        let status = response.status();
        let mut bytes = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if bytes.len() + chunk.len() > ANSWER_MAX {
                        return Err(failed(
                            "the answer of the language model is too long".into(),
                        ));
                    }
                    bytes.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(e) => return Err(failed(format!("the answer broke off: {}", without_url(&e)))),
            }
        }
        let text = String::from_utf8_lossy(&bytes);
        if !status.is_success() {
            let said: String = text.chars().take(300).collect();
            return Err(failed(format!(
                "the language model answered {status}: {said}"
            )));
        }
        let read: Json = serde_json::from_str(&text)
            .map_err(|_| failed("the language model answered something that is not JSON".into()))?;
        let (content, tokens_in, tokens_out) = match self.kind {
            AiProvider::OpenAi => (
                read.pointer("/choices/0/message/content")
                    .and_then(Json::as_str)
                    .ok_or_else(|| {
                        failed("the answer of the language model has no message".into())
                    })?
                    .to_string(),
                read.pointer("/usage/prompt_tokens").and_then(Json::as_i64),
                read.pointer("/usage/completion_tokens")
                    .and_then(Json::as_i64),
            ),
            AiProvider::Anthropic => (
                anthropic_text(&read).map_err(failed)?,
                read.pointer("/usage/input_tokens").and_then(Json::as_i64),
                read.pointer("/usage/output_tokens").and_then(Json::as_i64),
            ),
        };
        let mut content = without_thinking(&content);
        if json {
            content = json_object(&content).ok_or_else(|| {
                failed("the language model did not answer with a JSON object".into())
            })?;
        }
        Ok(Answer {
            text: content,
            tokens_in,
            tokens_out,
            duration: started.elapsed(),
        })
    }

    /// A request of the OpenAI chat completions API.
    fn openai_request(&self, messages: &[Message], json: bool) -> reqwest::RequestBuilder {
        let mut body = json!({
            "model": self.model,
            "messages": messages
                .iter()
                .map(|m| json!({"role": m.role, "content": m.content}))
                .collect::<Vec<_>>(),
            "max_tokens": self.max_tokens,
            "temperature": 0.2,
            "stream": false,
        });
        if let Some(effort) = &self.effort {
            body["reasoning_effort"] = json!(effort);
        }
        if json {
            body["response_format"] = json!({"type": "json_object"});
        }
        let mut request = self
            .client
            .post(&self.url)
            .header("content-type", "application/json")
            .body(body.to_string());
        if let Some(key) = &self.key {
            request = request.bearer_auth(key);
        }
        request
    }

    /// A request of Anthropic's Messages API: the system messages as
    /// `system`, the effort as `output_config.effort` (Claude always thinks
    /// first; no sampling settings, which the API refuses). A JSON answer is
    /// asked for by the prompts and cut out of the text like any other.
    fn anthropic_request(&self, messages: &[Message]) -> reqwest::RequestBuilder {
        let system: Vec<&str> = messages
            .iter()
            .filter(|m| m.role == "system")
            .map(|m| m.content.as_str())
            .collect();
        let mut body = json!({
            "model": self.model,
            "max_tokens": self.max_tokens,
            "messages": messages
                .iter()
                .filter(|m| m.role != "system")
                .map(|m| json!({"role": m.role, "content": m.content}))
                .collect::<Vec<_>>(),
        });
        if !system.is_empty() {
            body["system"] = json!(system.join("\n\n"));
        }
        if let Some(effort) = &self.effort {
            body["output_config"] = json!({ "effort": effort });
        }
        let mut request = self
            .client
            .post(&self.url)
            .header("content-type", "application/json")
            .header("anthropic-version", ANTHROPIC_VERSION);
        // A refusal is answered by another model in the same call.
        if self.url.starts_with("https://api.anthropic.com/")
            && WITH_FALLBACKS.contains(&self.model.as_str())
        {
            body["fallbacks"] = json!("default");
            request = request.header("anthropic-beta", "server-side-fallback-2026-07-01");
        }
        if let Some(key) = &self.key {
            request = request.header("x-api-key", key);
        }
        request.body(body.to_string())
    }
}

/// The text of an answer of the Messages API: its text blocks, or why
/// there is none.
fn anthropic_text(read: &Json) -> Result<String, String> {
    match read.get("stop_reason").and_then(Json::as_str) {
        Some("refusal") => return Err("the language model declined to answer".into()),
        Some("max_tokens") => {
            return Err("the answer was cut off: raise ai.max_output_tokens".into());
        }
        _ => {}
    }
    let text: String = read
        .get("content")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .filter(|block| block.get("type").and_then(Json::as_str) == Some("text"))
        .filter_map(|block| block.get("text").and_then(Json::as_str))
        .collect();
    if text.trim().is_empty() {
        Err("the answer of the language model has no text".into())
    } else {
        Ok(text)
    }
}

/// An error of the client without the address (it may carry a key in a
/// query, and is the operator's business anyway).
fn without_url(e: &reqwest::Error) -> String {
    let mut text = e.to_string();
    if let Some(url) = e.url() {
        text = text.replace(url.as_str(), "the endpoint");
    }
    text
}

/// Models that think aloud (`<think>…</think>`) put it before the answer.
pub fn without_thinking(text: &str) -> String {
    let mut text = text.trim();
    if let Some(rest) = text.strip_prefix("<think>")
        && let Some(end) = rest.find("</think>")
    {
        text = rest[end + "</think>".len()..].trim();
    }
    text.to_string()
}

/// The JSON object in an answer: the whole of it, or the first `{` to the
/// last `}` (a model may wrap it in a code fence or a sentence).
pub fn json_object(text: &str) -> Option<String> {
    let text = text.trim();
    if serde_json::from_str::<serde_json::Map<String, Json>>(text).is_ok() {
        return Some(text.to_string());
    }
    let (from, to) = (text.find('{')?, text.rfind('}')?);
    let inner = text.get(from..=to)?;
    serde_json::from_str::<serde_json::Map<String, Json>>(inner)
        .ok()
        .map(|_| inner.to_string())
}

/// The code in an answer: the first fenced block (```js … ```), or the
/// whole answer if it has none.
pub fn code_block(text: &str) -> String {
    let text = text.trim();
    if let Some(start) = text.find("```") {
        let rest = &text[start + 3..];
        // The language after the fence, up to the end of its line.
        let body = rest.find('\n').map_or("", |at| &rest[at + 1..]);
        let end = body.find("```").unwrap_or(body.len());
        return body[..end].trim_end().to_string() + "\n";
    }
    text.to_string() + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_object_is_found_in_what_a_model_says_around_it() {
        assert_eq!(json_object("{\"a\":1}").as_deref(), Some("{\"a\":1}"));
        assert_eq!(
            json_object("Here:\n```json\n{\"a\": {\"b\": 2}}\n```").as_deref(),
            Some("{\"a\": {\"b\": 2}}")
        );
        assert_eq!(json_object("no object"), None);
        assert_eq!(json_object("[1, 2]"), None);
        assert_eq!(
            without_thinking("<think>hm, tables</think>\n{\"x\":1}"),
            "{\"x\":1}"
        );
        assert_eq!(without_thinking("  plain "), "plain");
    }

    #[test]
    fn the_code_is_taken_out_of_its_fence() {
        assert_eq!(
            code_block("Here it is:\n```js\nnx.toast('hi');\n```\nDone."),
            "nx.toast('hi');\n"
        );
        assert_eq!(code_block("nx.toast('hi');"), "nx.toast('hi');\n");
        assert_eq!(code_block("```\na();\nb();"), "a();\nb();\n");
    }
}
