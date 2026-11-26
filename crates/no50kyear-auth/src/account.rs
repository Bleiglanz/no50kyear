// SPDX-License-Identifier: MIT OR Apache-2.0

//! What a person changes about their own account (`/account`, ADR 7): name,
//! language, time zone and password.

use crate::session::{Auth, Principal};
use crate::{internal, password, user};
use no50kyear_core::error::{Error, FieldError};
use sqlx::Row;

#[derive(Debug, Clone)]
pub struct ProfileChange {
    pub display_name: String,
    pub locale: String,
    pub time_zone: String,
}

impl Auth {
    /// Changes the caller's own name, language and time zone.
    pub async fn update_profile(
        &self,
        who: &Principal,
        change: ProfileChange,
    ) -> Result<(), Error> {
        let name = change.display_name.trim().to_string();
        let mut fields = Vec::new();
        if name.is_empty() || name.chars().count() > 200 {
            fields.push(FieldError::new("display_name", "auth.name_not_valid"));
        }
        if change.locale != "de" && change.locale != "en" {
            fields.push(FieldError::new("locale", "auth.locale_not_valid"));
        }
        if !fields.is_empty() {
            return Err(Error::not_valid(fields));
        }
        let done = sqlx::query(
            "UPDATE meta.usr SET display_name = $2, locale = $3, time_zone = $4 WHERE id = $1 AND kind = 'person'",
        )
        .bind(who.user_id)
        .bind(&name)
        .bind(&change.locale)
        .bind(change.time_zone.trim())
        .execute(self.pool())
        .await;
        match done {
            Ok(_) => Ok(()),
            // The trigger on usr.time_zone.
            Err(sqlx::Error::Database(e)) if e.is_check_violation() => {
                Err(Error::not_valid(vec![FieldError::new(
                    "time_zone",
                    "auth.time_zone_not_valid",
                )]))
            }
            Err(e) => Err(internal(e)),
        }
    }

    /// Sets a new password for the caller, who proves to be the owner of the
    /// account with the current one. The caller's session stays; every other
    /// browser session of the account ends. Wrong attempts count against the
    /// login limit of the account.
    pub async fn change_password(
        &self,
        who: &Principal,
        current: &str,
        new_password: &str,
    ) -> Result<(), Error> {
        self.limit(&who.email.to_lowercase(), None)?;
        let row = sqlx::query("SELECT password_hash FROM meta.usr WHERE id = $1 AND kind = 'person' AND state = 'active'")
            .bind(who.user_id)
            .fetch_optional(self.pool())
            .await
            .map_err(internal)?;
        let stored: Option<String> = row.and_then(|r| r.get("password_hash"));
        let attempt = current.to_string();
        let matches = match stored {
            Some(stored) if current.len() <= password::MAX_BYTES => {
                tokio::task::spawn_blocking(move || password::verify(&stored, &attempt))
                    .await
                    .map_err(Error::internal)?
            }
            _ => false,
        };
        if !matches {
            tracing::warn!(actor = %who.user_id, "password change refused");
            return Err(Error::not_valid(vec![FieldError::new(
                "current_password",
                "auth.current_password_wrong",
            )]));
        }
        password::check(new_password)?;
        let hash = user::hashed(new_password.to_string()).await?;

        let mut tx = self.pool().begin().await.map_err(internal)?;
        sqlx::query("UPDATE meta.usr SET password_hash = $2 WHERE id = $1")
            .bind(who.user_id)
            .bind(&hash)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        sqlx::query(
            "DELETE FROM meta.session WHERE user_id = $1 AND kind = 'browser' AND token_hash <> $2",
        )
        .bind(who.user_id)
        .bind(who.token_hash())
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        sqlx::query(
            "INSERT INTO meta.audit_log (actor, action) VALUES ($1, 'user.password_changed')",
        )
        .bind(who.user_id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        tx.commit().await.map_err(internal)
    }
}
