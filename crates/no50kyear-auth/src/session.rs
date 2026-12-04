// SPDX-License-Identifier: MIT OR Apache-2.0

//! Login, logout and the lookup of the session a request carries.

use crate::{internal, password, token};
use governor::clock::{Clock, DefaultClock};
use governor::{DefaultKeyedRateLimiter, Quota, RateLimiter};
use no50kyear_catalog::Db;
use no50kyear_core::error::{Error, ErrorKind};
use sqlx::{PgPool, Postgres, Row, Transaction};
use std::fmt;
use std::net::IpAddr;
use std::num::NonZeroU32;
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct Settings {
    /// A session ends after this long without a request.
    pub idle: Duration,
    /// A session ends this long after the login, whatever happens.
    pub absolute: Duration,
    /// Login attempts for one address in a row, and how long until one more is allowed.
    pub account_burst: u32,
    pub account_refill: Duration,
    /// The same per client address. Generous: behind a proxy all users share one.
    pub client_burst: u32,
    pub client_refill: Duration,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            idle: Duration::from_secs(168 * 3600),
            absolute: Duration::from_secs(30 * 24 * 3600),
            account_burst: 5,
            account_refill: Duration::from_secs(60),
            client_burst: 50,
            client_refill: Duration::from_secs(1),
        }
    }
}

/// Who is asking. Made only from a valid session.
#[derive(Clone)]
pub struct Principal {
    pub user_id: Uuid,
    pub email: String,
    pub display_name: String,
    pub locale: String,
    pub time_zone: String,
    pub instance_admin: bool,
    token: String,
}

impl Principal {
    /// The principal of an API key: no address, never an administrator of
    /// the instance.
    pub(crate) fn of_link(
        user_id: Uuid,
        locale: String,
        time_zone: String,
        token: &str,
    ) -> Principal {
        Principal {
            user_id,
            email: String::new(),
            display_name: String::new(),
            locale,
            time_zone,
            instance_admin: false,
            token: token.to_string(),
        }
    }

    pub(crate) fn of_key(
        user_id: Uuid,
        display_name: String,
        locale: String,
        time_zone: String,
        key: &str,
    ) -> Principal {
        Principal {
            user_id,
            email: String::new(),
            display_name,
            locale,
            time_zone,
            instance_admin: false,
            token: key.to_string(),
        }
    }
}

impl fmt::Debug for Principal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never the token.
        f.debug_struct("Principal")
            .field("user_id", &self.user_id)
            .field("email", &self.email)
            .finish_non_exhaustive()
    }
}

impl Principal {
    /// The CSRF token every unsafe request of this session must carry.
    pub fn csrf(&self) -> String {
        token::csrf(&self.token)
    }

    /// Whether `given` is this session's CSRF token.
    pub fn csrf_matches(&self, given: &str) -> bool {
        token::csrf_matches(&self.token, given)
    }

    /// Opens the request transaction on the pool of `no50kyear_app`. The session
    /// token is the only thing the policies get from the application.
    pub async fn begin(&self, db: &Db) -> Result<Transaction<'static, Postgres>, Error> {
        no50kyear_catalog::db::begin_session(&db.app, &self.token)
            .await
            .map_err(internal)
    }

    /// Makes this session the one the functions `meta.ctx_*` see, until the
    /// transaction on `conn` ends. For services that work on the owner pool
    /// and ask the database who the caller is (the structure service).
    pub async fn bind(&self, conn: &mut sqlx::PgConnection) -> Result<(), Error> {
        sqlx::query("SELECT set_config('no50kyear.session', $1, true)")
            .bind(&self.token)
            .execute(conn)
            .await
            .map_err(internal)?;
        Ok(())
    }

    pub(crate) fn token_hash(&self) -> Vec<u8> {
        token::hash(&self.token)
    }
}

/// A successful login: the token goes into the cookie and nowhere else.
pub struct Login {
    pub token: String,
    pub user_id: Uuid,
}

pub struct Auth {
    db: Db,
    settings: Settings,
    by_account: DefaultKeyedRateLimiter<String>,
    /// Password attempts at one account from all clients together: wide
    /// enough that nobody locks a person out, narrow enough that guessing
    /// from many addresses gets nowhere (PROGRESS Q159 f).
    by_account_wide: DefaultKeyedRateLimiter<String>,
    by_client: DefaultKeyedRateLimiter<IpAddr>,
    /// Requests of each public link (plan 5.7), by its principal.
    pub(crate) by_link: DefaultKeyedRateLimiter<Uuid>,
    /// Verified when no user has the address, so that the answer takes as long.
    dummy_hash: String,
    /// None: no mail server; invitations are links to pass on.
    pub(crate) mailer: Option<crate::mail::Mailer>,
    /// None: no single sign-on (plan 8.4).
    pub(crate) oidc: Option<std::sync::Arc<crate::oidc::Provider>>,
}

/// The limit of password attempts at one account from all clients: 50 at
/// once, then one every 72 seconds (50 an hour).
const ACCOUNT_WIDE_BURST: u32 = 50;
const ACCOUNT_WIDE_REFILL: Duration = Duration::from_secs(72);

fn quota(burst: u32, refill: Duration) -> Quota {
    Quota::with_period(refill.max(Duration::from_millis(1)))
        .expect("a period above zero")
        .allow_burst(NonZeroU32::new(burst.max(1)).expect("above zero"))
}

fn too_many(wait: Duration) -> Error {
    Error::new(ErrorKind::TooManyRequests, "auth.too_many_attempts")
        .param("retry_after", wait.as_secs() + 1)
}

fn seconds(d: Duration) -> f64 {
    d.as_secs_f64()
}

impl Auth {
    pub fn new(db: Db, settings: Settings) -> Auth {
        Auth {
            by_account: RateLimiter::keyed(quota(settings.account_burst, settings.account_refill)),
            by_account_wide: RateLimiter::keyed(quota(ACCOUNT_WIDE_BURST, ACCOUNT_WIDE_REFILL)),
            by_client: RateLimiter::keyed(quota(settings.client_burst, settings.client_refill)),
            by_link: RateLimiter::keyed(quota(
                crate::links::REQUESTS_BURST,
                crate::links::REQUESTS_REFILL,
            )),
            dummy_hash: password::hash(&token::new_token()),
            db,
            settings,
            mailer: None,
            oidc: None,
        }
    }

    /// The same service, sending mail through this server.
    /// The mail server, if one is configured: for the operator's test page.
    pub fn mailer(&self) -> Option<&crate::mail::Mailer> {
        self.mailer.as_ref()
    }

    pub fn with_mailer(mut self, mailer: crate::mail::Mailer) -> Auth {
        self.mailer = Some(mailer);
        self
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub(crate) fn pool(&self) -> &PgPool {
        self.db.auth()
    }

    /// The limit per client address alone: for what anyone may start
    /// without naming an account (a sign-in through the provider).
    pub(crate) fn limit_client(&self, client: Option<IpAddr>) -> Result<(), Error> {
        let now = DefaultClock::default().now();
        if self.by_client.len() > 10_000 {
            self.by_client.retain_recent();
        }
        match client {
            Some(client) => self
                .by_client
                .check_key(&client)
                .map_err(|wait| too_many(wait.wait_time_from(now))),
            None => Ok(()),
        }
    }

    pub(crate) fn limit(&self, account: &str, client: Option<IpAddr>) -> Result<(), Error> {
        let now = DefaultClock::default().now();
        // Keys of limiters that are full again are of no use.
        if self.by_account.len() > 10_000 {
            self.by_account.retain_recent();
        }
        if self.by_client.len() > 10_000 {
            self.by_client.retain_recent();
        }
        if let Some(client) = client
            && let Err(wait) = self.by_client.check_key(&client)
        {
            return Err(too_many(wait.wait_time_from(now)));
        }
        self.by_account
            .check_key(&account.to_string())
            .map_err(|wait| too_many(wait.wait_time_from(now)))
    }

    /// Checks address and password and opens a browser session. Every login
    /// gets a new token; the session the browser had before (`previous`) ends.
    ///
    /// An unknown address, a wrong password and a disabled account give the
    /// same `auth.invalid_credentials`. An account with a second factor
    /// gets no session here (`auth.second_factor_required`): the pages go
    /// through [`Auth::sign_in`], which asks for the code.
    pub async fn login(
        &self,
        email: &str,
        given: &str,
        client: Option<IpAddr>,
        previous: Option<&str>,
    ) -> Result<Login, Error> {
        let device = crate::second_factor::Device {
            address: client,
            user_agent: None,
        };
        match self
            .sign_in(email, given, client, &device, previous)
            .await?
        {
            crate::second_factor::SignIn::Session(login) => Ok(login),
            crate::second_factor::SignIn::Code { .. } => Err(Error::new(
                ErrorKind::Unauthenticated,
                "auth.second_factor_required",
            )),
        }
    }

    /// The person an address and a password belong to, after the limits.
    pub(crate) async fn check_password(
        &self,
        email: &str,
        given: &str,
        client: Option<IpAddr>,
    ) -> Result<Uuid, Error> {
        let email = email.trim();
        let account = email.to_lowercase();
        // Per account and client: someone else's wrong passwords do not
        // lock a person out (only the wide limit below, which takes 50).
        let from = client.map_or_else(|| "-".to_string(), |c| c.to_string());
        self.limit(&format!("{account}|{from}"), client)?;
        if self.by_account_wide.len() > 10_000 {
            self.by_account_wide.retain_recent();
        }
        let now = DefaultClock::default().now();
        self.by_account_wide
            .check_key(&account)
            .map_err(|wait| too_many(wait.wait_time_from(now)))?;

        let found = sqlx::query(
            "SELECT id, password_hash, state FROM meta.usr WHERE lower(email) = lower($1) AND kind = 'person'",
        )
        .bind(email)
        .fetch_optional(self.db.auth())
        .await
        .map_err(internal)?;
        let (user_id, hash, active) = match &found {
            Some(row) => (
                Some(row.get::<Uuid, _>("id")),
                row.get::<Option<String>, _>("password_hash"),
                row.get::<String, _>("state") == "active",
            ),
            None => (None, None, false),
        };
        let stored = hash.unwrap_or_else(|| self.dummy_hash.clone());
        let attempt = given.to_string();
        let matches = given.len() <= password::MAX_BYTES
            && tokio::task::spawn_blocking(move || password::verify(&stored, &attempt))
                .await
                .map_err(Error::internal)?;
        match user_id {
            Some(id) if matches && active => Ok(id),
            _ => {
                tracing::warn!(account = %account, client = ?client, "login refused");
                // In the security event log for an account there is (Q159 e);
                // an address nobody has stays in the server log alone.
                if let Some(id) = user_id {
                    sqlx::query(
                        "INSERT INTO meta.audit_log (actor, action, detail) \
                         VALUES ($1, 'auth.login_failed', jsonb_build_object('client', $2::text))",
                    )
                    .bind(id)
                    .bind(client.map(|c| c.to_string()))
                    .execute(self.db.auth())
                    .await
                    .map_err(internal)?;
                }
                Err(Error::new(
                    ErrorKind::Unauthenticated,
                    "auth.invalid_credentials",
                ))
            }
        }
    }

    /// The person behind a browser session token, or None if the token is
    /// unknown, expired, or its account disabled. Moves the idle timeout
    /// forward, at most once a minute and never past the absolute one.
    pub async fn authenticate(&self, session: &str) -> Result<Option<Principal>, Error> {
        if session.is_empty() || session.len() > 200 {
            return Ok(None);
        }
        let row = sqlx::query(
            "WITH touched AS ( \
               UPDATE meta.session \
               SET last_seen_at = now(), expires_at = least(now() + make_interval(secs => $2), absolute_expires_at) \
               WHERE token_hash = $1 AND kind = 'browser' AND last_seen_at < now() - interval '1 minute' \
                 AND expires_at > now() AND absolute_expires_at > now()) \
             SELECT u.id, u.email, u.display_name, u.locale, u.time_zone, u.is_instance_admin \
             FROM meta.session s JOIN meta.usr u ON u.id = s.user_id AND u.state = 'active' \
             WHERE s.token_hash = $1 AND s.kind = 'browser' \
               AND s.expires_at > now() AND s.absolute_expires_at > now()",
        )
        .bind(token::hash(session))
        .bind(seconds(self.settings.idle))
        .fetch_optional(self.db.auth())
        .await
        .map_err(internal)?;
        Ok(row.map(|r| Principal {
            user_id: r.get("id"),
            email: r.get::<Option<String>, _>("email").unwrap_or_default(),
            display_name: r.get("display_name"),
            locale: r.get("locale"),
            time_zone: r.get("time_zone"),
            instance_admin: r.get("is_instance_admin"),
            token: session.to_string(),
        }))
    }

    /// A session of a few minutes for a person, without a password: for
    /// the commands of the binary that act as an administrator (`restore`).
    /// Whoever can run them has the database anyway; this makes what they
    /// do go through the same checks, and names the person in the logs.
    /// End it with [`Auth::logout`].
    pub async fn act_as(&self, email: &str) -> Result<Principal, Error> {
        let user: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM meta.usr WHERE lower(email) = lower($1) AND kind = 'person' AND state = 'active'",
        )
        .bind(email.trim())
        .fetch_optional(self.db.auth())
        .await
        .map_err(internal)?;
        let Some(user) = user else {
            return Err(Error::new(ErrorKind::NotFound, "auth.no_such_user"));
        };
        let secret = token::new_token();
        sqlx::query(
            "INSERT INTO meta.session (token_hash, user_id, kind, label, expires_at, absolute_expires_at) \
             VALUES ($1, $2, 'browser', 'command line', now() + interval '30 minutes', now() + interval '30 minutes')",
        )
        .bind(token::hash(&secret))
        .bind(user)
        .execute(self.db.auth())
        .await
        .map_err(internal)?;
        self.authenticate(&secret)
            .await?
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "auth.no_such_user"))
    }

    /// A call of an inbound webhook (plan 6.4c): finds the hook by its
    /// address, lets `check` decide whether the call carries its secret,
    /// and opens a session of five minutes in the workspace for its
    /// automation principal, which the call acts as. Gives the hook's id
    /// and the session's token, which [`Auth::end_inbound_session`] ends. None for
    /// an address that is no hook, a hook that is off and a call without
    /// its secret alike: the caller answers the same to each.
    pub async fn inbound_session(
        &self,
        workspace: i64,
        app: &str,
        hook: &str,
        check: impl FnOnce(&str) -> bool,
    ) -> Result<Option<(i64, String)>, Error> {
        let found: Option<(i64, String, bool)> = sqlx::query_as(
            "SELECT h.id, h.secret, h.enabled FROM meta.inbound_hook h JOIN meta.app a ON a.id = h.app_id \
             WHERE h.workspace_id = $1 AND a.workspace_id = $1 AND a.internal_name = $2 AND h.internal_name = $3",
        )
        .bind(workspace)
        .bind(app)
        .bind(hook)
        .fetch_optional(self.db.auth())
        .await
        .map_err(internal)?;
        let Some((id, secret, enabled)) = found else {
            return Ok(None);
        };
        if !enabled || !check(&secret) {
            return Ok(None);
        }
        let principal: Option<Uuid> = sqlx::query_scalar(
            "SELECT user_id FROM meta.automation_principal WHERE workspace_id = $1",
        )
        .bind(workspace)
        .fetch_optional(self.db.auth())
        .await
        .map_err(internal)?;
        let Some(user) = principal else {
            return Err(Error::new(ErrorKind::NotValid, "inbound.no_principal"));
        };
        let token = issue_job_session(self.db.auth(), user, workspace, Duration::from_secs(300))
            .await
            .map_err(internal)?;
        Ok(Some((id, token)))
    }

    /// Ends a session this crate opened for a call ([`Auth::inbound_session`]).
    pub async fn end_inbound_session(&self, token: &str) -> Result<(), Error> {
        revoke(self.db.auth(), token).await.map_err(internal)
    }

    /// The token of a principal, to end its session: only this crate reads it.
    pub async fn end(&self, who: &Principal) -> Result<(), Error> {
        self.logout(&who.token).await
    }

    /// Ends a browser session. Unknown tokens are not an error.
    pub async fn logout(&self, session: &str) -> Result<(), Error> {
        let ended: Option<Uuid> = sqlx::query_scalar(
            "DELETE FROM meta.session WHERE token_hash = $1 AND kind = 'browser' RETURNING user_id",
        )
        .bind(token::hash(session))
        .fetch_optional(self.db.auth())
        .await
        .map_err(internal)?;
        if let Some(user) = ended {
            sqlx::query("INSERT INTO meta.audit_log (actor, action) VALUES ($1, 'auth.logout')")
                .bind(user)
                .execute(self.db.auth())
                .await
                .map_err(internal)?;
        }
        Ok(())
    }
}

/// A short-lived session for a job that runs for `user` in `workspace`
/// (ADR 2 §1). Valid in that workspace only; end it with [`revoke`].
pub async fn issue_job_session(
    auth: &PgPool,
    user: Uuid,
    workspace: i64,
    ttl: Duration,
) -> Result<String, sqlx::Error> {
    let new = token::new_token();
    sqlx::query(
        "INSERT INTO meta.session (token_hash, user_id, kind, workspace_id, expires_at, absolute_expires_at, created_by) \
         VALUES ($1, $2, 'job', $3, now() + make_interval(secs => $4), now() + make_interval(secs => $4), $2)",
    )
    .bind(token::hash(&new))
    .bind(user)
    .bind(workspace)
    .bind(seconds(ttl))
    .execute(auth)
    .await?;
    Ok(new)
}

/// Ends an internal session.
pub async fn revoke(auth: &PgPool, session: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM meta.session WHERE token_hash = $1")
        .bind(token::hash(session))
        .execute(auth)
        .await?;
    Ok(())
}
