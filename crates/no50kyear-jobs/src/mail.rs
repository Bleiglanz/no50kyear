// SPDX-License-Identifier: MIT OR Apache-2.0

//! Mail as a service on the queue (plan 6.5a, step6-goal.md Q10, Q12): a
//! mail is put in the queue in the transaction of what sends it, so that
//! nothing goes out before that commits, and the job `mail.send` sends it
//! and is retried if the server cannot be reached.
//!
//! * The address mails come from is always the instance's; a workspace has
//!   a sender name and a reply-to address of its own (its settings).
//! * At most `mail.per_hour` mails of one workspace are sent in an hour;
//!   the others wait and are tried again later.
//! * The payload holds the finished mail (recipient and text): it is gone
//!   with the job when finished jobs are purged.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use no50kyear_auth::mail::{Attachment, Mailer, Outgoing};
use serde_json::{Value, json};
use sqlx::PgConnection;

use crate::{Context, Failure, Job, NewJob, Outcome};

/// The kind of the job that sends one mail.
pub const MAIL_JOB: &str = "mail.send";

/// How often a mail is tried before it is given up: with the pauses of the
/// queue (up to an hour), about a day.
const ATTEMPTS: i32 = 30;

/// Puts a mail to one recipient of workspace `workspace` in the queue, in
/// the caller's transaction. A sender name and reply-to address the mail
/// has not are the workspace's (its settings). Gives the job's number.
pub async fn enqueue(
    conn: &mut PgConnection,
    workspace: i64,
    mail: &Outgoing,
) -> Result<i64, sqlx::Error> {
    let (name, reply_to): (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT nullif(trim(settings ->> 'mail_sender_name'), ''), nullif(trim(settings ->> 'mail_reply_to'), '') \
         FROM meta.workspace WHERE id = $1",
    )
    .bind(workspace)
    .fetch_optional(&mut *conn)
    .await?
    .unwrap_or_default();
    let payload = json!({
        "to": mail.to,
        "subject": mail.subject,
        "text": mail.text,
        "html": mail.html,
        "sender_name": mail.sender_name.clone().or(name),
        "reply_to": mail.reply_to.clone().or(reply_to),
        "attachments": mail.attachments.iter().map(|a| json!({
            "name": a.name,
            "content_type": a.content_type,
            "data": STANDARD.encode(&a.bytes),
        })).collect::<Vec<_>>(),
    });
    crate::enqueue(
        conn,
        &NewJob::new(Some(workspace), MAIL_JOB, payload).attempts(ATTEMPTS),
    )
    .await
}

fn text(payload: &Value, name: &str) -> Option<String> {
    payload[name].as_str().map(String::from)
}

/// The handler of [`MAIL_JOB`]: without a mail server every mail fails at
/// once (the operator sees why on the job page).
pub fn job(
    mailer: Option<Arc<Mailer>>,
    per_hour: u32,
) -> impl Fn(Job, Context) -> Pin<Box<dyn Future<Output = Outcome> + Send>> + Send + Sync + 'static
{
    move |job, ctx| {
        let mailer = mailer.clone();
        Box::pin(async move { send(mailer.as_deref(), per_hour, job, ctx).await })
    }
}

/// Whether one more mail of the workspace may go out now; if so, the job
/// is marked as sending. Mails of one workspace can be sent by several
/// jobs at once: the count and the mark are made under a lock of the
/// workspace's mails, and a running job with the mark counts as sent — or
/// two jobs would both find room for one.
pub async fn may_send(
    db: &no50kyear_catalog::Db,
    workspace: i64,
    job: i64,
    per_hour: u32,
) -> Result<bool, sqlx::Error> {
    let mut tx = db.owner().begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('no50kyear.mail.send'), $1::int4)")
        .bind(i32::try_from(workspace).unwrap_or(i32::MAX))
        .execute(&mut *tx)
        .await?;
    let sent: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM meta.job WHERE workspace_id = $1 AND kind = $2 AND id <> $3 \
           AND ((state = 'done' AND finished_at > now() - interval '1 hour') \
             OR (state = 'running' AND result ? 'sending'))",
    )
    .bind(workspace)
    .bind(MAIL_JOB)
    .bind(job)
    .fetch_one(&mut *tx)
    .await?;
    if sent >= i64::from(per_hour) {
        return Ok(false);
    }
    sqlx::query("UPDATE meta.job SET result = '{\"sending\": true}' WHERE id = $1")
        .bind(job)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(true)
}

async fn send(mailer: Option<&Mailer>, per_hour: u32, job: Job, ctx: Context) -> Outcome {
    let Some(mailer) = mailer else {
        return Err(Failure::permanent("no mail server is configured"));
    };
    let Some(workspace) = job.workspace_id else {
        return Err(Failure::permanent("a mail belongs to a workspace"));
    };
    if !may_send(&ctx.db, workspace, job.id, per_hour)
        .await
        .map_err(Failure::retry)?
    {
        return Err(Failure::retry(format!(
            "the workspace has sent {per_hour} mails in the last hour (mail.per_hour); this one waits"
        )));
    }
    let p = &job.payload;
    let (Some(to), Some(subject), Some(body)) =
        (text(p, "to"), text(p, "subject"), text(p, "text"))
    else {
        return Err(Failure::permanent("the payload is not a mail"));
    };
    let mail = Outgoing {
        to,
        subject,
        text: body,
        html: text(p, "html"),
        sender_name: text(p, "sender_name"),
        reply_to: text(p, "reply_to"),
        attachments: p["attachments"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|a| {
                Some(Attachment {
                    name: text(a, "name")?,
                    content_type: text(a, "content_type")?,
                    bytes: STANDARD.decode(a["data"].as_str()?).ok()?,
                })
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| Failure::permanent("an attachment of the payload is not one"))?,
    };
    match mailer.send_mail(&mail).await {
        Ok(()) => Ok(()),
        // An address that is no address stays one.
        Err(problem) if problem.starts_with("recipient:") || problem.starts_with("reply-to:") => {
            Err(Failure::permanent(problem))
        }
        Err(problem) => Err(Failure::retry(problem)),
    }
}
