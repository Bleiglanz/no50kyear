// SPDX-License-Identifier: MIT OR Apache-2.0

//! The AI module of a workspace (plan 5.9, PROGRESS Q164): whether a
//! request to the language model may be made, and its entry in the log.
//!
//! A request goes in three steps, like a call of a connection: [`allowed`]
//! in the caller's transaction (the instance has a model, the workspace
//! has switched the module on, its hour is not used up), then the call
//! with no transaction held (a model may take a minute), then [`logged`]
//! in a new transaction as the caller. What the model answers is never
//! used as it is: each purpose checks it through the services that check
//! a person's input (the engine, the expression compiler, drafts).

use no50kyear_core::catalog::WorkspaceCatalog;
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_script::ai::{Answer, Failed, Provider};
use sqlx::PgConnection;

use crate::internal;

/// What a request is for; the column `purpose` of `meta.ai_request`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// The test on the settings page.
    Test,
    /// Tables and fields proposed from a description.
    Structure,
    /// A filter from a sentence.
    Filter,
    /// A script drafted in the editor.
    Script,
    /// `nx.ai` in a page script.
    Nx,
}

impl Purpose {
    pub fn as_str(self) -> &'static str {
        match self {
            Purpose::Test => "test",
            Purpose::Structure => "structure",
            Purpose::Filter => "filter",
            Purpose::Script => "script",
            Purpose::Nx => "nx",
        }
    }
}

/// Leave to make one request.
#[derive(Debug, Clone, Copy)]
pub struct Ticket {
    pub workspace: i64,
    pub purpose: Purpose,
}

/// The most a prompt of a person may be, in characters.
pub const PROMPT_MAX: usize = 4000;

/// Whether a request of `purpose` may be made in the workspace of
/// `catalog`, by the caller of `conn`.
pub async fn allowed(
    conn: &mut PgConnection,
    catalog: &WorkspaceCatalog,
    provider: Option<&Provider>,
    purpose: Purpose,
) -> Result<Ticket, Error> {
    let Some(provider) = provider else {
        return Err(Error::new(ErrorKind::Forbidden, "ai.not_configured"));
    };
    let settings = &catalog.workspace.settings.ai;
    if !settings.on {
        return Err(Error::new(ErrorKind::Forbidden, "ai.off"));
    }
    let workspace = catalog.workspace.id;
    let used: Option<i64> = sqlx::query_scalar("SELECT meta.ai_count($1)")
        .bind(workspace)
        .fetch_one(&mut *conn)
        .await
        .map_err(internal)?;
    let Some(used) = used else {
        return Err(Error::new(ErrorKind::NotFound, "workspace.not_found"));
    };
    let limit = settings
        .per_hour
        .map_or(provider.per_hour, |own| own.min(provider.per_hour));
    if used >= i64::from(limit) {
        return Err(Error::new(ErrorKind::TooManyRequests, "ai.too_many")
            .param("limit", limit)
            .param("retry_after", 600));
    }
    Ok(Ticket { workspace, purpose })
}

/// Writes the request into the log of its workspace: the person's prompt
/// and the beginning of the answer, or why there is none.
pub async fn logged(
    conn: &mut PgConnection,
    ticket: Ticket,
    model: &str,
    prompt: &str,
    outcome: &Result<Answer, Failed>,
) -> Result<(), Error> {
    let cut = |text: &str| text.chars().take(2000).collect::<String>();
    let (state, answer, error, tokens_in, tokens_out, duration) = match outcome {
        Ok(a) => (
            "done",
            Some(cut(&a.text)),
            None,
            a.tokens_in,
            a.tokens_out,
            a.duration,
        ),
        Err(f) => ("failed", None, Some(cut(&f.reason)), None, None, f.duration),
    };
    sqlx::query(
        "INSERT INTO meta.ai_request (workspace_id, purpose, model, state, prompt, answer, error, \
         tokens_in, tokens_out, duration_ms, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, meta.ctx_user())",
    )
    .bind(ticket.workspace)
    .bind(ticket.purpose.as_str())
    .bind(model)
    .bind(state)
    .bind(cut(prompt))
    .bind(answer)
    .bind(error)
    .bind(tokens_in.and_then(|n| i32::try_from(n).ok()))
    .bind(tokens_out.and_then(|n| i32::try_from(n).ok()))
    .bind(i32::try_from(duration.as_millis()).unwrap_or(i32::MAX))
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    sqlx::query("SELECT meta.ai_trim($1)")
        .bind(ticket.workspace)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    Ok(())
}

/// One entry of the log, as its page shows it.
#[derive(Debug, Clone)]
pub struct Entry {
    pub id: i64,
    pub purpose: String,
    pub model: String,
    pub state: String,
    pub prompt: String,
    pub answer: Option<String>,
    pub error: Option<String>,
    pub tokens_in: Option<i32>,
    pub tokens_out: Option<i32>,
    pub duration_ms: i32,
    pub by: Option<String>,
    pub at: chrono::DateTime<chrono::Utc>,
}

/// A row of the log as read.
type Row = (
    i64,
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<i32>,
    Option<i32>,
    i32,
    Option<String>,
    chrono::DateTime<chrono::Utc>,
);

/// The newest entries of the log; only administrators of the workspace
/// read them (row-level security), anyone else gets none.
pub async fn latest(
    conn: &mut PgConnection,
    workspace: i64,
    limit: i64,
) -> Result<Vec<Entry>, Error> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT r.id, r.purpose, r.model, r.state, r.prompt, r.answer, r.error, r.tokens_in, \
         r.tokens_out, r.duration_ms, u.email, r.created_at \
         FROM meta.ai_request r LEFT JOIN meta.member_addresses($1) u ON u.user_id = r.created_by \
         WHERE r.workspace_id = $1 ORDER BY r.id DESC LIMIT $2",
    )
    .bind(workspace)
    .bind(limit)
    .fetch_all(&mut *conn)
    .await
    .map_err(internal)?;
    Ok(rows
        .into_iter()
        .map(|r| Entry {
            id: r.0,
            purpose: r.1,
            model: r.2,
            state: r.3,
            prompt: r.4,
            answer: r.5,
            error: r.6,
            tokens_in: r.7,
            tokens_out: r.8,
            duration_ms: r.9,
            by: r.10,
            at: r.11,
        })
        .collect())
}
