// SPDX-License-Identifier: MIT OR Apache-2.0

//! The principals of read-only public links (plan 5.7, PROGRESS Q128).
//!
//! A link acts as a user of its own, of kind `public_link`, that is no
//! member of any workspace and has one session of kind `public_link` in
//! the link's workspace: its token is the secret in the link's address,
//! stored as its SHA-256 only. What it may read is the business of the DDL
//! engine (`no50kyear_ddl::engine::share`), which makes the link's row and
//! policy after the principal is made here, and takes them away before it
//! is ended here.

use crate::members::{audit, managed};
use crate::session::{Auth, Principal};
use crate::{internal, token};
use chrono::{DateTime, Utc};
use governor::clock::{Clock, DefaultClock};
use no50kyear_core::error::{Error, ErrorKind};
use serde_json::json;
use sqlx::Row;
use std::net::IpAddr;
use std::time::Duration;
use uuid::Uuid;

/// Requests one link answers in a row, and how long until one more.
pub const REQUESTS_BURST: u32 = 60;
pub const REQUESTS_REFILL: Duration = Duration::from_secs(1);

impl Auth {
    /// Makes the principal of a public link of a workspace and its token,
    /// valid until `expires_at` (None: until it is ended). The token is
    /// not stored and cannot be shown again. For those who manage the
    /// workspace.
    pub async fn create_link_principal(
        &self,
        who: &Principal,
        workspace: i64,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<(Uuid, String), Error> {
        let mut tx = self.pool().begin().await.map_err(internal)?;
        managed(&mut tx, who, workspace).await?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO meta.usr (kind, display_name, locale, time_zone) VALUES ('public_link', 'Public link', $1, $2) \
             RETURNING id",
        )
        .bind(if who.locale == "de" { "de" } else { "en" })
        .bind(&who.time_zone)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        let secret = token::new_token();
        sqlx::query(
            "INSERT INTO meta.session (token_hash, user_id, kind, workspace_id, label, expires_at, created_by) \
             VALUES ($1, $2, 'public_link', $3, 'public link', coalesce($4, 'infinity'), $5)",
        )
        .bind(token::hash(&secret))
        .bind(id)
        .bind(workspace)
        .bind(expires_at)
        .bind(who.user_id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        Ok((id, secret))
    }

    /// Ends the principal of a public link: its token is gone, the
    /// principal stays, disabled. For those who manage the workspace.
    pub async fn end_link_principal(
        &self,
        who: &Principal,
        workspace: i64,
        link_user: Uuid,
    ) -> Result<(), Error> {
        let mut tx = self.pool().begin().await.map_err(internal)?;
        let standing = managed(&mut tx, who, workspace).await?;
        let ended = sqlx::query(
            "DELETE FROM meta.session s USING meta.usr u \
             WHERE s.user_id = u.id AND u.kind = 'public_link' AND s.kind = 'public_link' \
               AND s.workspace_id = $1 AND s.user_id = $2",
        )
        .bind(workspace)
        .bind(link_user)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        sqlx::query(
            "UPDATE meta.usr SET state = 'disabled' WHERE id = $1 AND kind = 'public_link'",
        )
        .bind(link_user)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        if ended.rows_affected() > 0 {
            audit(
                &mut tx,
                who.user_id,
                standing.organization,
                Some(workspace),
                "public_link.ended",
                json!({ "principal": link_user.to_string() }),
            )
            .await?;
        }
        tx.commit().await.map_err(internal)
    }

    /// Who a link's token is: its principal and its workspace. None for
    /// anything that is no valid token of a link. Wrong tokens count against
    /// the limit of the client like wrong API keys; each link answers only
    /// so many requests in a row (`link.busy`).
    pub async fn authenticate_link(
        &self,
        secret: &str,
        client: Option<IpAddr>,
    ) -> Result<Option<(Principal, i64)>, Error> {
        if secret.is_empty()
            || secret.len() > 200
            || !secret
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            self.limit("public-link", client)?;
            return Ok(None);
        }
        let row = sqlx::query(
            "SELECT u.id, u.locale, u.time_zone, s.workspace_id \
             FROM meta.session s JOIN meta.usr u ON u.id = s.user_id AND u.state = 'active' AND u.kind = 'public_link' \
             WHERE s.token_hash = $1 AND s.kind = 'public_link' AND s.workspace_id IS NOT NULL \
               AND s.expires_at > now() AND s.absolute_expires_at > now()",
        )
        .bind(token::hash(secret))
        .fetch_optional(self.pool())
        .await
        .map_err(internal)?;
        let Some(row) = row else {
            self.limit("public-link", client)?;
            return Ok(None);
        };
        let id: Uuid = row.get("id");
        if let Err(wait) = self.by_link.check_key(&id) {
            let now = DefaultClock::default().now();
            return Err(Error::new(ErrorKind::TooManyRequests, "link.busy")
                .param("retry_after", wait.wait_time_from(now).as_secs() + 1));
        }
        Ok(Some((
            Principal::of_link(id, row.get("locale"), row.get("time_zone"), secret),
            row.get("workspace_id"),
        )))
    }
}
