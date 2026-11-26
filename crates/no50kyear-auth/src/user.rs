// SPDX-License-Identifier: MIT OR Apache-2.0

//! Creating users and setting passwords.

use crate::{internal, password};
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct NewUser {
    pub email: String,
    pub display_name: String,
    pub password: String,
    pub locale: String,
    pub time_zone: String,
    pub instance_admin: bool,
}

/// Enough to catch typing mistakes; whether the address exists is not ours to know.
fn email_ok(email: &str) -> bool {
    let mut parts = email.split('@');
    let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    email.len() <= 254
        && !local.is_empty()
        && !domain.is_empty()
        && !email.chars().any(|c| c.is_whitespace() || c.is_control())
}

pub(crate) async fn hashed(password: String) -> Result<String, Error> {
    tokio::task::spawn_blocking(move || password::hash(&password))
        .await
        .map_err(Error::internal)
}

/// Creates a person who can log in. `auth` is the pool of `no50kyear_auth`.
pub async fn create_user(auth: &PgPool, new: NewUser) -> Result<Uuid, Error> {
    let email = new.email.trim().to_string();
    let name = new.display_name.trim().to_string();
    let mut fields = Vec::new();
    if !email_ok(&email) {
        fields.push(FieldError::new("email", "auth.email_not_valid"));
    }
    if name.is_empty() || name.chars().count() > 200 {
        fields.push(FieldError::new("display_name", "auth.name_not_valid"));
    }
    if new.locale != "de" && new.locale != "en" {
        fields.push(FieldError::new("locale", "auth.locale_not_valid"));
    }
    if let Err(e) = password::check(&new.password) {
        fields.extend(e.fields);
    }
    if !fields.is_empty() {
        return Err(Error::not_valid(fields));
    }
    let hash = hashed(new.password).await?;

    let mut tx = auth.begin().await.map_err(internal)?;
    let created: Result<Uuid, sqlx::Error> = sqlx::query_scalar(
        "INSERT INTO meta.usr (email, display_name, password_hash, locale, time_zone, is_instance_admin) \
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
    )
    .bind(&email)
    .bind(&name)
    .bind(&hash)
    .bind(&new.locale)
    .bind(&new.time_zone)
    .bind(new.instance_admin)
    .fetch_one(&mut *tx)
    .await;
    let id = match created {
        Ok(id) => id,
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
            return Err(Error::new(ErrorKind::Conflict, "auth.email_taken"));
        }
        // The trigger on usr.time_zone.
        Err(sqlx::Error::Database(e)) if e.is_check_violation() => {
            return Err(Error::not_valid(vec![FieldError::new(
                "time_zone",
                "auth.time_zone_not_valid",
            )]));
        }
        Err(e) => return Err(internal(e)),
    };
    sqlx::query(
        "INSERT INTO meta.audit_log (action, detail) VALUES ('user.created', jsonb_build_object('user', $1::uuid, 'instance_admin', $2::bool))",
    )
    .bind(id)
    .bind(new.instance_admin)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(id)
}

/// Sets a new password and ends every browser session of that person.
/// `not_found` if no person has this address.
pub async fn set_password(auth: &PgPool, email: &str, new_password: &str) -> Result<Uuid, Error> {
    password::check(new_password)?;
    let hash = hashed(new_password.to_string()).await?;
    let mut tx = auth.begin().await.map_err(internal)?;
    let id: Option<Uuid> = sqlx::query_scalar(
        "UPDATE meta.usr SET password_hash = $2 WHERE lower(email) = lower($1) AND kind = 'person' RETURNING id",
    )
    .bind(email.trim())
    .bind(&hash)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let Some(id) = id else {
        return Err(Error::new(ErrorKind::NotFound, "auth.user_not_found"));
    };
    sqlx::query("DELETE FROM meta.session WHERE user_id = $1 AND kind = 'browser'")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    sqlx::query(
        "INSERT INTO meta.audit_log (action, detail) VALUES ('user.password_reset', jsonb_build_object('user', $1::uuid))",
    )
    .bind(id)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::email_ok;

    #[test]
    fn addresses() {
        for good in ["a@b", "anna.schmidt@example.org", "ü@bücher.example"] {
            assert!(email_ok(good), "{good}");
        }
        for bad in ["", "a", "@b", "a@", "a@b@c", "a b@c", "a@b\n"] {
            assert!(!email_ok(bad), "{bad:?}");
        }
        assert!(!email_ok(&format!("{}@example.org", "x".repeat(250))));
    }
}
