// SPDX-License-Identifier: MIT OR Apache-2.0

//! A second factor for logging in (plan 5.8): a TOTP code from an app
//! (RFC 6238: SHA-1, six digits, 30 seconds), and recovery codes for when
//! the device is gone. And the person's own sessions: which there are,
//! and ending them.
//!
//! With a second factor, a login is two steps: the password opens a
//! *challenge* (a token in a cookie for five minutes, five attempts, no
//! session), the code turns it into a session. A code is accepted once:
//! the time step it belongs to is kept, and a code of that step or an
//! earlier one is refused.

use crate::session::{Auth, Login, Principal};
use crate::{internal, password, token};
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use sha2::{Digest, Sha256};
use sqlx::Row;
use std::net::IpAddr;
use totp_rs::{Builder, Totp};
use uuid::Uuid;

/// How long the step between password and code may take.
const CHALLENGE_MINUTES: i32 = 5;
/// Wrong codes before a challenge is gone and the password is asked again.
const CHALLENGE_ATTEMPTS: i32 = 5;
/// Recovery codes made at a time.
pub const RECOVERY_CODES: usize = 10;
/// Bytes of a TOTP secret (160 bits, as RFC 4226 recommends).
const SECRET_BYTES: usize = 20;
/// The name an authenticator app shows above the code.
const ISSUER: &str = "No50kyear";
/// What a session keeps of the browser's name.
const USER_AGENT_MAX: usize = 300;

/// Where a login comes from: kept with the session, shown to its owner.
#[derive(Debug, Clone, Default)]
pub struct Device {
    pub address: Option<IpAddr>,
    pub user_agent: Option<String>,
}

/// What a password opens.
pub enum SignIn {
    /// A session: the account has no second factor.
    Session(Login),
    /// The account asks for a code: this token goes into a cookie, and
    /// [`Auth::complete_sign_in`] takes it with the code.
    Code { challenge: String },
}

/// The second factor of an account, as its owner sees it.
pub enum SecondFactor {
    Off,
    /// Made and not yet confirmed: the app is to be set up with it.
    Enrolling(Enrolment),
    /// In use, with this many unused recovery codes.
    On {
        recovery_codes_left: i64,
    },
}

/// What an authenticator app is set up with.
pub struct Enrolment {
    /// The secret as the app takes it typed (base32).
    pub secret: String,
    /// The same as a QR code: a PNG, base64.
    pub qr_png_base64: String,
}

/// A browser session of the caller, for the list on the account page.
pub struct SessionInfo {
    /// Names the session in an address; not its token, and no way to it.
    pub id: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub last_seen_at: chrono::DateTime<chrono::Utc>,
    pub user_agent: Option<String>,
    pub address: Option<String>,
    /// The session of this request.
    pub current: bool,
}

fn totp(secret: &[u8], account: &str) -> Result<Totp, Error> {
    Builder::new()
        .with_secret(secret.to_vec())
        .with_account_name(account)
        .with_issuer(Some(ISSUER))
        .build()
        .map_err(|e| Error::internal(std::io::Error::other(format!("totp: {e:?}"))))
}

fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The step a code belongs to, if it is one of the secret around `time`
/// (one step before and after: clocks differ).
fn step_of(secret: &[u8], code: &str, time: u64) -> Option<u64> {
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    totp(secret, "x").ok()?.check(&code, time)
}

/// A recovery code as it is compared: letters and digits, lower case.
fn normalised(code: &str) -> String {
    code.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn code_hash(code: &str) -> Vec<u8> {
    Sha256::digest(normalised(code).as_bytes()).to_vec()
}

/// Ten codes of ten characters (`abcde-fghij`), from an alphabet without
/// letters that look alike.
fn new_recovery_codes() -> Vec<String> {
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    (0..RECOVERY_CODES)
        .map(|_| {
            let mut bytes = [0u8; 10];
            rand::fill(&mut bytes);
            let chars: String = bytes
                .iter()
                .map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char)
                .collect();
            format!("{}-{}", &chars[..5], &chars[5..])
        })
        .collect()
}

fn shortened(user_agent: Option<&str>) -> Option<String> {
    user_agent
        .map(|ua| {
            ua.chars()
                .filter(|c| !c.is_control())
                .take(USER_AGENT_MAX)
                .collect::<String>()
        })
        .filter(|ua| !ua.is_empty())
}

fn code_wrong() -> Error {
    Error::not_valid(vec![FieldError::new("code", "auth.code_wrong")])
}

impl Auth {
    /// Checks address and password. Without a second factor that is a
    /// session; with one, a challenge that waits for the code.
    pub async fn sign_in(
        &self,
        email: &str,
        given: &str,
        client: Option<IpAddr>,
        device: &Device,
        previous: Option<&str>,
    ) -> Result<SignIn, Error> {
        let user_id = self.check_password(email, given, client).await?;
        if !self.may_use_password(user_id).await? {
            return Err(Error::new(ErrorKind::Forbidden, "auth.password_login_off"));
        }
        let second: Option<bool> = sqlx::query_scalar(
            "SELECT confirmed_at IS NOT NULL FROM meta.second_factor WHERE user_id = $1",
        )
        .bind(user_id)
        .fetch_optional(self.pool())
        .await
        .map_err(internal)?;
        if second == Some(true) {
            let challenge = token::new_token();
            sqlx::query(
                "INSERT INTO meta.login_challenge (token_hash, user_id, expires_at) \
                 VALUES ($1, $2, now() + make_interval(mins => $3))",
            )
            .bind(token::hash(&challenge))
            .bind(user_id)
            .bind(CHALLENGE_MINUTES)
            .execute(self.pool())
            .await
            .map_err(internal)?;
            // Old challenges of anyone go with every new one.
            sqlx::query("DELETE FROM meta.login_challenge WHERE expires_at < now()")
                .execute(self.pool())
                .await
                .map_err(internal)?;
            return Ok(SignIn::Code { challenge });
        }
        let login = self.open_session(user_id, device, previous).await?;
        Ok(SignIn::Session(login))
    }

    /// The second step: the code (or a recovery code) for a challenge.
    /// A challenge that is unknown, too old or used up is `auth.challenge_gone`:
    /// the password is asked again.
    pub async fn complete_sign_in(
        &self,
        challenge: &str,
        code: &str,
        client: Option<IpAddr>,
        device: &Device,
        previous: Option<&str>,
    ) -> Result<Login, Error> {
        let gone = || Error::new(ErrorKind::Unauthenticated, "auth.challenge_gone");
        if challenge.is_empty() || challenge.len() > 200 {
            return Err(gone());
        }
        let hash = token::hash(challenge);
        // Every attempt counts before it is checked.
        let row = sqlx::query(
            "UPDATE meta.login_challenge SET attempts = attempts + 1 \
             WHERE token_hash = $1 AND expires_at > now() AND attempts < $2 \
             RETURNING user_id",
        )
        .bind(&hash)
        .bind(CHALLENGE_ATTEMPTS)
        .fetch_optional(self.pool())
        .await
        .map_err(internal)?;
        let Some(row) = row else {
            return Err(gone());
        };
        let user_id: Uuid = row.get("user_id");
        self.limit(&format!("code:{user_id}"), client)?;
        if !self.take_code(user_id, code).await? {
            tracing::warn!(actor = %user_id, client = ?client, "second factor refused");
            return Err(code_wrong());
        }
        sqlx::query("DELETE FROM meta.login_challenge WHERE token_hash = $1")
            .bind(&hash)
            .execute(self.pool())
            .await
            .map_err(internal)?;
        self.open_session(user_id, device, previous).await
    }

    /// Whether `code` is a TOTP code of a step not used before, or an
    /// unused recovery code of the account; either is used up by it.
    async fn take_code(&self, user_id: Uuid, code: &str) -> Result<bool, Error> {
        let factor = sqlx::query(
            "SELECT secret, last_step FROM meta.second_factor WHERE user_id = $1 AND confirmed_at IS NOT NULL",
        )
        .bind(user_id)
        .fetch_optional(self.pool())
        .await
        .map_err(internal)?;
        let Some(factor) = factor else {
            return Ok(false);
        };
        let secret: Vec<u8> = factor.get("secret");
        if let Some(step) = step_of(&secret, code, now_seconds()) {
            // Only a later step than the last one; taken in one statement,
            // so that two requests with the same code cannot both succeed.
            let taken = sqlx::query(
                "UPDATE meta.second_factor SET last_step = $2 WHERE user_id = $1 AND last_step < $2",
            )
            .bind(user_id)
            .bind(step as i64)
            .execute(self.pool())
            .await
            .map_err(internal)?;
            return Ok(taken.rows_affected() == 1);
        }
        if normalised(code).len() != 10 {
            return Ok(false);
        }
        let used = sqlx::query(
            "UPDATE meta.recovery_code SET used_at = now() \
             WHERE user_id = $1 AND code_hash = $2 AND used_at IS NULL",
        )
        .bind(user_id)
        .bind(code_hash(code))
        .execute(self.pool())
        .await
        .map_err(internal)?;
        if used.rows_affected() == 1 {
            self.audit(user_id, "auth.recovery_code_used").await?;
            return Ok(true);
        }
        Ok(false)
    }

    /// The second factor of the caller.
    pub async fn second_factor(&self, who: &Principal) -> Result<SecondFactor, Error> {
        let row = sqlx::query(
            "SELECT secret, confirmed_at IS NOT NULL AS confirmed, \
                    (SELECT count(*) FROM meta.recovery_code r WHERE r.user_id = f.user_id AND r.used_at IS NULL) AS left \
             FROM meta.second_factor f WHERE user_id = $1",
        )
        .bind(who.user_id)
        .fetch_optional(self.pool())
        .await
        .map_err(internal)?;
        Ok(match row {
            None => SecondFactor::Off,
            Some(row) if row.get::<bool, _>("confirmed") => SecondFactor::On {
                recovery_codes_left: row.get("left"),
            },
            Some(row) => {
                SecondFactor::Enrolling(enrolment(&row.get::<Vec<u8>, _>("secret"), &who.email)?)
            }
        })
    }

    /// Makes a new secret for the caller to set their app up with. It is
    /// not in use until [`Auth::confirm_second_factor`].
    pub async fn start_second_factor(&self, who: &Principal) -> Result<Enrolment, Error> {
        let mut secret = [0u8; SECRET_BYTES];
        rand::fill(&mut secret);
        let made = sqlx::query(
            "INSERT INTO meta.second_factor (user_id, secret) VALUES ($1, $2) \
             ON CONFLICT (user_id) DO UPDATE SET secret = EXCLUDED.secret, created_at = now(), last_step = 0 \
             WHERE meta.second_factor.confirmed_at IS NULL",
        )
        .bind(who.user_id)
        .bind(&secret[..])
        .execute(self.pool())
        .await
        .map_err(internal)?;
        if made.rows_affected() == 0 {
            return Err(Error::new(ErrorKind::Conflict, "auth.second_factor_on"));
        }
        enrolment(&secret, &who.email)
    }

    /// Puts the second factor in use with a first code from the app, and
    /// gives the recovery codes — the only time they are shown. Every
    /// other browser session of the account ends: they were opened
    /// without it.
    pub async fn confirm_second_factor(
        &self,
        who: &Principal,
        code: &str,
    ) -> Result<Vec<String>, Error> {
        self.limit(&format!("code:{}", who.user_id), None)?;
        let secret: Option<Vec<u8>> = sqlx::query_scalar(
            "SELECT secret FROM meta.second_factor WHERE user_id = $1 AND confirmed_at IS NULL",
        )
        .bind(who.user_id)
        .fetch_optional(self.pool())
        .await
        .map_err(internal)?;
        let Some(secret) = secret else {
            return Err(Error::new(
                ErrorKind::Conflict,
                "auth.second_factor_not_started",
            ));
        };
        let Some(step) = step_of(&secret, code, now_seconds()) else {
            return Err(code_wrong());
        };
        let codes = new_recovery_codes();
        let mut tx = self.pool().begin().await.map_err(internal)?;
        sqlx::query(
            "UPDATE meta.second_factor SET confirmed_at = now(), last_step = $2 WHERE user_id = $1",
        )
        .bind(who.user_id)
        .bind(step as i64)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        replace_recovery_codes(&mut tx, who.user_id, &codes).await?;
        sqlx::query(
            "DELETE FROM meta.session WHERE user_id = $1 AND kind = 'browser' AND token_hash <> $2",
        )
        .bind(who.user_id)
        .bind(who.token_hash())
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        audit_in(&mut tx, who.user_id, "auth.second_factor_on").await?;
        tx.commit().await.map_err(internal)?;
        Ok(codes)
    }

    /// New recovery codes in place of the old ones, for a current code.
    pub async fn renew_recovery_codes(
        &self,
        who: &Principal,
        code: &str,
    ) -> Result<Vec<String>, Error> {
        self.limit(&format!("code:{}", who.user_id), None)?;
        if !self.take_totp(who.user_id, code).await? {
            return Err(code_wrong());
        }
        let codes = new_recovery_codes();
        let mut tx = self.pool().begin().await.map_err(internal)?;
        replace_recovery_codes(&mut tx, who.user_id, &codes).await?;
        audit_in(&mut tx, who.user_id, "auth.recovery_codes_renewed").await?;
        tx.commit().await.map_err(internal)?;
        Ok(codes)
    }

    /// A TOTP code alone (no recovery code), used up as at login.
    async fn take_totp(&self, user_id: Uuid, code: &str) -> Result<bool, Error> {
        if normalised(code).len() == 10 {
            return Ok(false);
        }
        self.take_code(user_id, code).await
    }

    /// Drops an enrolment that was not confirmed: it protects nothing yet.
    pub async fn cancel_second_factor(&self, who: &Principal) -> Result<(), Error> {
        sqlx::query("DELETE FROM meta.second_factor WHERE user_id = $1 AND confirmed_at IS NULL")
            .bind(who.user_id)
            .execute(self.pool())
            .await
            .map_err(internal)?;
        Ok(())
    }

    /// Turns the caller's second factor off (or drops an enrolment), with
    /// the password as proof.
    pub async fn remove_second_factor(&self, who: &Principal, current: &str) -> Result<(), Error> {
        if !self.password_matches(who, current).await? {
            return Err(Error::not_valid(vec![FieldError::new(
                "current_password",
                "auth.current_password_wrong",
            )]));
        }
        let mut tx = self.pool().begin().await.map_err(internal)?;
        drop_second_factor(&mut tx, who.user_id).await?;
        audit_in(&mut tx, who.user_id, "auth.second_factor_off").await?;
        tx.commit().await.map_err(internal)
    }

    /// Turns off the second factor of an account whose owner lost both
    /// device and recovery codes: for `no50kyear admin`, whose user has the
    /// database anyway. Every session of the account ends.
    pub async fn reset_second_factor(&self, email: &str) -> Result<(), Error> {
        let user: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM meta.usr WHERE lower(email) = lower($1) AND kind = 'person'",
        )
        .bind(email.trim())
        .fetch_optional(self.pool())
        .await
        .map_err(internal)?;
        let Some(user) = user else {
            return Err(Error::new(ErrorKind::NotFound, "auth.no_such_user"));
        };
        let mut tx = self.pool().begin().await.map_err(internal)?;
        drop_second_factor(&mut tx, user).await?;
        sqlx::query("DELETE FROM meta.session WHERE user_id = $1 AND kind = 'browser'")
            .bind(user)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        sqlx::query(
            "INSERT INTO meta.audit_log (actor, action, detail) \
             VALUES (NULL, 'auth.second_factor_reset', jsonb_build_object('user', $1::text))",
        )
        .bind(user)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        tx.commit().await.map_err(internal)
    }

    /// The caller's browser sessions, the newest first.
    pub async fn sessions(&self, who: &Principal) -> Result<Vec<SessionInfo>, Error> {
        let rows = sqlx::query(
            "SELECT encode(substring(sha256(token_hash) from 1 for 12), 'hex') AS id, \
                    created_at, last_seen_at, user_agent, host(address) AS address, token_hash = $2 AS current \
             FROM meta.session \
             WHERE user_id = $1 AND kind = 'browser' AND label IS NULL \
               AND expires_at > now() AND absolute_expires_at > now() \
             ORDER BY last_seen_at DESC",
        )
        .bind(who.user_id)
        .bind(who.token_hash())
        .fetch_all(self.pool())
        .await
        .map_err(internal)?;
        Ok(rows
            .into_iter()
            .map(|r| SessionInfo {
                id: r.get("id"),
                created_at: r.get("created_at"),
                last_seen_at: r.get("last_seen_at"),
                user_agent: r.get("user_agent"),
                address: r.get("address"),
                current: r.get("current"),
            })
            .collect())
    }

    /// Ends one of the caller's sessions, by the id the list gave. Ending
    /// the one of this request is a logout.
    pub async fn end_session(&self, who: &Principal, id: &str) -> Result<(), Error> {
        let ended = sqlx::query(
            "DELETE FROM meta.session \
             WHERE user_id = $1 AND kind = 'browser' AND encode(substring(sha256(token_hash) from 1 for 12), 'hex') = $2",
        )
        .bind(who.user_id)
        .bind(id)
        .execute(self.pool())
        .await
        .map_err(internal)?;
        if ended.rows_affected() == 0 {
            return Err(Error::new(ErrorKind::NotFound, "auth.session_not_found"));
        }
        self.audit(who.user_id, "auth.session_ended").await
    }

    /// Ends every browser session of the caller but this one.
    pub async fn end_other_sessions(&self, who: &Principal) -> Result<u64, Error> {
        let ended = sqlx::query(
            "DELETE FROM meta.session WHERE user_id = $1 AND kind = 'browser' AND token_hash <> $2",
        )
        .bind(who.user_id)
        .bind(who.token_hash())
        .execute(self.pool())
        .await
        .map_err(internal)?;
        self.audit(who.user_id, "auth.sessions_ended").await?;
        Ok(ended.rows_affected())
    }

    /// A new browser session for a person whose login is complete.
    pub(crate) async fn open_session(
        &self,
        user_id: Uuid,
        device: &Device,
        previous: Option<&str>,
    ) -> Result<Login, Error> {
        let new = token::new_token();
        let mut tx = self.pool().begin().await.map_err(internal)?;
        if let Some(previous) = previous {
            sqlx::query("DELETE FROM meta.session WHERE token_hash = $1 AND kind = 'browser'")
                .bind(token::hash(previous))
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
        }
        sqlx::query(
            "INSERT INTO meta.session (token_hash, user_id, kind, expires_at, absolute_expires_at, created_by, user_agent, address) \
             VALUES ($1, $2, 'browser', now() + make_interval(secs => least($3, $4)), now() + make_interval(secs => $4), $2, $5, $6::inet)",
        )
        .bind(token::hash(&new))
        .bind(user_id)
        .bind(self.settings().idle.as_secs_f64())
        .bind(self.settings().absolute.as_secs_f64())
        .bind(shortened(device.user_agent.as_deref()))
        .bind(device.address.map(|a| a.to_string()))
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        sqlx::query("UPDATE meta.usr SET last_login_at = now() WHERE id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        audit_in(&mut tx, user_id, "auth.login").await?;
        tx.commit().await.map_err(internal)?;
        Ok(Login {
            token: new,
            user_id,
        })
    }

    /// Whether `current` is the caller's password. Wrong attempts count
    /// against the login limit of the account.
    pub(crate) async fn password_matches(
        &self,
        who: &Principal,
        current: &str,
    ) -> Result<bool, Error> {
        self.limit(&who.email.to_lowercase(), None)?;
        let stored: Option<String> = sqlx::query_scalar(
            "SELECT password_hash FROM meta.usr WHERE id = $1 AND kind = 'person' AND state = 'active'",
        )
        .bind(who.user_id)
        .fetch_optional(self.pool())
        .await
        .map_err(internal)?
        .flatten();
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
            tracing::warn!(actor = %who.user_id, "password check refused");
        }
        Ok(matches)
    }

    async fn audit(&self, user_id: Uuid, action: &str) -> Result<(), Error> {
        sqlx::query("INSERT INTO meta.audit_log (actor, action) VALUES ($1, $2)")
            .bind(user_id)
            .bind(action)
            .execute(self.pool())
            .await
            .map_err(internal)?;
        Ok(())
    }
}

fn enrolment(secret: &[u8], email: &str) -> Result<Enrolment, Error> {
    let totp = totp(secret, email)?;
    Ok(Enrolment {
        secret: totp_rs::Secret::from(secret.to_vec()).to_base32(),
        qr_png_base64: totp
            .to_qr_base64()
            .map_err(|e| Error::internal(std::io::Error::other(format!("qr: {e:?}"))))?,
    })
}

async fn replace_recovery_codes(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: Uuid,
    codes: &[String],
) -> Result<(), Error> {
    sqlx::query("DELETE FROM meta.recovery_code WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut **tx)
        .await
        .map_err(internal)?;
    let hashes: Vec<Vec<u8>> = codes.iter().map(|c| code_hash(c)).collect();
    sqlx::query(
        "INSERT INTO meta.recovery_code (user_id, code_hash) SELECT $1, unnest($2::bytea[])",
    )
    .bind(user_id)
    .bind(&hashes)
    .execute(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(())
}

async fn drop_second_factor(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: Uuid,
) -> Result<(), Error> {
    for sql in [
        "DELETE FROM meta.second_factor WHERE user_id = $1",
        "DELETE FROM meta.recovery_code WHERE user_id = $1",
        "DELETE FROM meta.login_challenge WHERE user_id = $1",
    ] {
        sqlx::query(sql)
            .bind(user_id)
            .execute(&mut **tx)
            .await
            .map_err(internal)?;
    }
    Ok(())
}

async fn audit_in(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: Uuid,
    action: &str,
) -> Result<(), Error> {
    sqlx::query("INSERT INTO meta.audit_log (actor, action) VALUES ($1, $2)")
        .bind(user_id)
        .bind(action)
        .execute(&mut **tx)
        .await
        .map_err(internal)?;
    Ok(())
}

/// A code of `secret` for the time `time`: for tests that play the app.
pub fn code_at(secret_base32: &str, time: u64) -> Option<String> {
    let secret = totp_rs::Secret::try_from_base32(secret_base32).ok()?;
    Some(totp(secret.as_ref(), "x").ok()?.generate(time).to_string())
}

/// The current code of `secret`.
pub fn code_now(secret_base32: &str) -> Option<String> {
    code_at(secret_base32, now_seconds())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_belongs_to_its_step_and_the_neighbours() {
        let secret = [7u8; 20];
        let b32 = totp_rs::Secret::from(secret.to_vec()).to_base32();
        let t = 1_800_000_000;
        let code = code_at(&b32, t).unwrap();
        assert_eq!(code.len(), 6);
        assert_eq!(step_of(&secret, &code, t), Some(t / 30));
        // Thirty seconds later or earlier it is still taken; a minute is too long.
        assert_eq!(step_of(&secret, &code, t + 30), Some(t / 30));
        assert_eq!(step_of(&secret, &code, t - 30), Some(t / 30));
        assert_eq!(step_of(&secret, &code, t + 90), None);
        assert_eq!(step_of(&secret, &format!(" {code} "), t), Some(t / 30));
        for bad in ["", "12345", "1234567", "abcdef"] {
            assert_eq!(step_of(&secret, bad, t), None, "{bad}");
        }
    }

    #[test]
    fn the_rfc_6238_vector_holds() {
        // RFC 6238 appendix B, SHA-1, T = 59: 94287082 (eight digits); six: 287082.
        let b32 = totp_rs::Secret::from(b"12345678901234567890".to_vec()).to_base32();
        assert_eq!(code_at(&b32, 59).unwrap(), "287082");
    }

    #[test]
    fn recovery_codes_are_ten_different_and_compared_loosely() {
        let codes = new_recovery_codes();
        assert_eq!(codes.len(), 10);
        let mut unique = codes.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), 10);
        for code in &codes {
            assert_eq!(code.len(), 11);
            assert_eq!(normalised(code).len(), 10);
            assert_eq!(
                code_hash(code),
                code_hash(&code.to_uppercase().replace('-', " "))
            );
        }
    }
}
