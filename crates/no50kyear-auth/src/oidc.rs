// SPDX-License-Identifier: MIT OR Apache-2.0

//! Single sign-on by OpenID Connect (plan 8.4, PROGRESS Q157).
//!
//! One provider per instance (`[oidc]` in the configuration). A login is
//! the authorization code flow with PKCE: [`Auth::start_sso`] keeps state,
//! nonce and verifier in `meta.oidc_login` under the hash of a token that
//! goes into a cookie of the browser, and sends the browser to the
//! provider; [`Auth::finish_sso`] takes the code back (only together with
//! that cookie and the same state), exchanges it, verifies the ID token
//! (signature by the provider's keys, issuer, audience, time, nonce) and
//! finds the account:
//!
//! 1. by the subject the provider gave, if it was linked before;
//! 2. else by the address, if the provider says it is verified — the
//!    account is linked to the subject then, unless it is linked to
//!    another subject of the same provider already (an address the
//!    provider gave to someone else does not open the old account);
//! 3. else, with `oidc.create_accounts`, a new account without password.
//!
//! The session is opened as by a password ([`Auth::open_session`]); the
//! second factor of the account is not asked: the provider has its own.
//! With `oidc.groups_claim`, the groups of the ID token give memberships
//! as the administrators of each workspace set them (`meta.sso_group`).
//!
//! The calls to the provider are made with a client of this module: its
//! addresses come from the operator's configuration and the provider's
//! discovery document, never from a visitor, so `http.allow` does not
//! apply to them.

use crate::session::{Auth, Login, Principal};
use crate::{internal, token};
use no50kyear_core::config::{Oidc, PasswordLogin};
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use openidconnect::core::{
    CoreAuthenticationFlow, CoreClient, CoreJwsSigningAlgorithm, CoreProviderMetadata,
    CoreUserInfoClaims,
};
use openidconnect::{
    AuthorizationCode, ClientId, ClientSecret, CsrfToken, HttpRequest, HttpResponse, IssuerUrl,
    Nonce, OAuth2TokenResponse, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, Scope,
    TokenResponse,
};
use serde_json::json;
use sqlx::{PgConnection, Row};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use uuid::Uuid;

/// How long a login may stay with the provider.
const LOGIN_MINUTES: i32 = 10;
/// How long the discovery document and the keys are kept.
const DISCOVERY_FOR: Duration = Duration::from_secs(3600);
/// The time limit of one call to the provider.
const TIMEOUT: Duration = Duration::from_secs(15);
/// The largest answer of the provider that is read.
const MAX_BYTES: usize = 1024 * 1024;
/// Groups of one person that are looked at.
const MAX_GROUPS: usize = 1000;
/// Where the provider sends the browser back to.
pub const CALLBACK_PATH: &str = "/login/sso/back";

/// The provider of the instance and what is known of it.
pub struct Provider {
    config: Oidc,
    redirect: RedirectUrl,
    http: reqwest::Client,
    default_locale: String,
    /// The discovery document with the keys, and when it was read.
    discovered: Mutex<Option<(Instant, CoreProviderMetadata)>>,
}

/// A failed call to the provider.
#[derive(Debug)]
pub struct HttpFailed(String);

impl std::fmt::Display for HttpFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for HttpFailed {}

/// The calls of [`Provider`], as the library makes them.
struct Calls<'p>(&'p Provider);

impl<'c> openidconnect::AsyncHttpClient<'c> for Calls<'_> {
    type Error = HttpFailed;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<HttpResponse, HttpFailed>> + Send + 'c>,
    >;

    fn call(&'c self, request: HttpRequest) -> Self::Future {
        Box::pin(self.0.send(request))
    }
}

/// Where the provider is to send people to.
pub fn redirect_address(public_url: &str) -> String {
    format!("{}{CALLBACK_PATH}", public_url.trim_end_matches('/'))
}

fn failed() -> Error {
    Error::new(ErrorKind::Busy, "auth.sso_failed")
}

fn gone() -> Error {
    Error::new(ErrorKind::Unauthenticated, "auth.sso_gone")
}

impl Provider {
    /// The provider of `[oidc]`; `public_url` is the instance's address.
    pub fn new(config: Oidc, public_url: &str, default_locale: &str) -> Result<Provider, String> {
        let redirect = RedirectUrl::new(redirect_address(public_url))
            .map_err(|e| format!("oidc: the address to come back to: {e}"))?;
        // TLS as everywhere: rustls with ring.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(TIMEOUT)
            .user_agent(concat!("no50kyear/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| format!("oidc: the HTTP client: {e}"))?;
        Ok(Provider {
            config,
            redirect,
            http,
            default_locale: default_locale.to_string(),
            discovered: Mutex::new(None),
        })
    }

    /// What the button on the login page says.
    pub fn name(&self) -> &str {
        &self.config.name
    }

    /// Whether groups give memberships.
    pub fn reads_groups(&self) -> bool {
        self.config.groups_claim.is_some()
    }

    pub fn password_login(&self) -> PasswordLogin {
        self.config.password_login
    }

    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, HttpFailed> {
        let (parts, body) = request.into_parts();
        let fail = |e: reqwest::Error| HttpFailed(e.to_string());
        let mut response = self
            .http
            .request(parts.method, parts.uri.to_string())
            .headers(parts.headers)
            .body(body)
            .send()
            .await
            .map_err(fail)?;
        let status = response.status();
        let headers = response.headers().clone();
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(fail)? {
            if body.len() + chunk.len() > MAX_BYTES {
                return Err(HttpFailed("the answer is too large".into()));
            }
            body.extend_from_slice(&chunk);
        }
        let mut answer = HttpResponse::new(body);
        *answer.status_mut() = status;
        *answer.headers_mut() = headers;
        Ok(answer)
    }

    /// The discovery document with the provider's keys; read again after
    /// an hour, or at once after a token did not verify (`fresh`).
    async fn metadata(&self, fresh: bool) -> Result<CoreProviderMetadata, Error> {
        let mut known = self.discovered.lock().await;
        if !fresh
            && let Some((at, metadata)) = known.as_ref()
            && at.elapsed() < DISCOVERY_FOR
        {
            return Ok(metadata.clone());
        }
        let issuer = IssuerUrl::new(self.config.issuer.clone()).map_err(|e| {
            tracing::warn!(error = %e, "oidc: the issuer is no address");
            failed()
        })?;
        let http = Calls(self);
        let metadata = CoreProviderMetadata::discover_async(issuer, &http)
            .await
            .map_err(|e| {
                tracing::warn!(error = %e, "oidc: discovery failed");
                failed()
            })?;
        *known = Some((Instant::now(), metadata.clone()));
        Ok(metadata)
    }

    fn client(
        &self,
        metadata: CoreProviderMetadata,
    ) -> openidconnect::core::CoreClient<
        openidconnect::EndpointSet,
        openidconnect::EndpointNotSet,
        openidconnect::EndpointNotSet,
        openidconnect::EndpointNotSet,
        openidconnect::EndpointMaybeSet,
        openidconnect::EndpointMaybeSet,
    > {
        CoreClient::from_provider_metadata(
            metadata,
            ClientId::new(self.config.client_id.clone()),
            self.config
                .client_secret
                .as_ref()
                .map(|s| ClientSecret::new(s.expose().to_string())),
        )
        .set_redirect_uri(self.redirect.clone())
    }
}

/// What the provider says of the person, after the ID token verified.
#[derive(Debug, Clone)]
pub struct Vouched {
    pub subject: String,
    pub email: Option<String>,
    pub email_verified: bool,
    pub name: Option<String>,
    pub locale: Option<String>,
    /// None: groups are not read (no `oidc.groups_claim`).
    pub groups: Option<Vec<String>>,
}

/// The groups in the claims of a verified ID token: a list of texts, or
/// one text.
fn groups_of(id_token: &str, claim: &str) -> Vec<String> {
    use base64::Engine;
    let payload = id_token.split('.').nth(1).unwrap_or_default();
    let Ok(bytes) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload) else {
        return Vec::new();
    };
    let Ok(claims) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return Vec::new();
    };
    let mut groups: Vec<String> = match &claims[claim] {
        serde_json::Value::Array(all) => all
            .iter()
            .filter_map(|g| g.as_str())
            .map(str::to_string)
            .collect(),
        serde_json::Value::String(one) => vec![one.clone()],
        _ => Vec::new(),
    };
    groups.truncate(MAX_GROUPS);
    groups
}

/// A base role and how much it gives: of several groups the strongest counts.
fn strength(base_role: &str) -> u8 {
    match base_role {
        "admin" => 3,
        "editor" => 2,
        "viewer" => 1,
        _ => 0,
    }
}

impl Auth {
    /// The provider, if single sign-on is configured.
    pub fn oidc(&self) -> Option<&Provider> {
        self.oidc.as_deref()
    }

    /// The same service with single sign-on.
    pub fn with_oidc(mut self, provider: Provider) -> Auth {
        self.oidc = Some(std::sync::Arc::new(provider));
        self
    }

    /// Whether this account may log in with a password: always, unless
    /// single sign-on keeps that for administrators of the instance.
    pub(crate) async fn may_use_password(&self, user_id: Uuid) -> Result<bool, Error> {
        if self
            .oidc()
            .is_none_or(|p| p.password_login() == PasswordLogin::Everyone)
        {
            return Ok(true);
        }
        let admin: Option<bool> =
            sqlx::query_scalar("SELECT is_instance_admin FROM meta.usr WHERE id = $1")
                .bind(user_id)
                .fetch_optional(self.pool())
                .await
                .map_err(internal)?;
        Ok(admin == Some(true))
    }

    /// Starts a login through the provider. Gives the token for the cookie
    /// of this browser and the address to send it to.
    pub async fn start_sso(
        &self,
        next: &str,
        client: Option<std::net::IpAddr>,
    ) -> Result<(String, String), Error> {
        let provider = self
            .oidc()
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "auth.sso_off"))?;
        // Every start writes a row: as many as a client may try passwords.
        self.limit_client(client)?;
        let client = provider.client(provider.metadata(false).await?);
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let mut request = client
            .authorize_url(
                CoreAuthenticationFlow::AuthorizationCode,
                CsrfToken::new_random,
                Nonce::new_random,
            )
            .add_scope(Scope::new("email".into()))
            .add_scope(Scope::new("profile".into()))
            .set_pkce_challenge(challenge);
        for scope in &provider.config.scopes {
            request = request.add_scope(Scope::new(scope.clone()));
        }
        let (address, state, nonce) = request.url();
        let cookie = token::new_token();
        sqlx::query(
            "INSERT INTO meta.oidc_login (token_hash, state, nonce, verifier, next, expires_at) \
             VALUES ($1, $2, $3, $4, $5, now() + make_interval(mins => $6))",
        )
        .bind(token::hash(&cookie))
        .bind(state.secret())
        .bind(nonce.secret())
        .bind(verifier.secret())
        .bind(next)
        .bind(LOGIN_MINUTES)
        .execute(self.pool())
        .await
        .map_err(internal)?;
        sqlx::query("DELETE FROM meta.oidc_login WHERE expires_at < now()")
            .execute(self.pool())
            .await
            .map_err(internal)?;
        Ok((cookie, address.to_string()))
    }

    /// The way back from the provider: `cookie` is the token of
    /// [`Auth::start_sso`], `state` and `code` what the provider sent
    /// along. Gives the session and where to go.
    pub async fn finish_sso(
        &self,
        cookie: &str,
        state: &str,
        code: &str,
        device: &crate::Device,
        previous: Option<&str>,
    ) -> Result<(Login, String), Error> {
        let provider = self
            .oidc()
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "auth.sso_off"))?;
        if cookie.is_empty() || cookie.len() > 200 {
            return Err(gone());
        }
        // Used once, whatever happens next.
        let row = sqlx::query(
            "DELETE FROM meta.oidc_login WHERE token_hash = $1 AND expires_at > now() \
             RETURNING state, nonce, verifier, next",
        )
        .bind(token::hash(cookie))
        .fetch_optional(self.pool())
        .await
        .map_err(internal)?;
        let Some(row) = row else {
            return Err(gone());
        };
        let expected: String = row.get("state");
        if !token::same(&expected, state) || code.is_empty() {
            tracing::warn!("oidc: a way back with another state");
            return Err(gone());
        }
        let next: String = row.get("next");
        let vouched = self
            .exchange(
                provider,
                code,
                Nonce::new(row.get("nonce")),
                PkceCodeVerifier::new(row.get("verifier")),
            )
            .await?;
        let user_id = self.account_of(provider, &vouched).await?;
        if let Some(groups) = &vouched.groups {
            self.memberships_by_group(user_id, groups).await?;
        }
        let login = self.open_session(user_id, device, previous).await?;
        Ok((login, next))
    }

    /// The code for tokens; the ID token verified.
    async fn exchange(
        &self,
        provider: &Provider,
        code: &str,
        nonce: Nonce,
        verifier: PkceCodeVerifier,
    ) -> Result<Vouched, Error> {
        let http = Calls(provider);
        let client = provider.client(provider.metadata(false).await?);
        let tokens = client
            .exchange_code(AuthorizationCode::new(code.to_string()))
            .map_err(|e| {
                tracing::warn!(error = %e, "oidc: the provider has no token endpoint");
                failed()
            })?
            .set_pkce_verifier(verifier)
            .request_async(&http)
            .await
            .map_err(|e| {
                tracing::warn!(error = %e, "oidc: the code was not taken");
                Error::new(ErrorKind::Unauthenticated, "auth.sso_refused")
            })?;
        let Some(id_token) = tokens.id_token() else {
            tracing::warn!("oidc: no ID token in the answer");
            return Err(failed());
        };
        let algorithms = [
            CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
            CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha384,
            CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha512,
            CoreJwsSigningAlgorithm::RsaSsaPssSha256,
            CoreJwsSigningAlgorithm::RsaSsaPssSha384,
            CoreJwsSigningAlgorithm::RsaSsaPssSha512,
            CoreJwsSigningAlgorithm::EcdsaP256Sha256,
            CoreJwsSigningAlgorithm::EcdsaP384Sha384,
            CoreJwsSigningAlgorithm::EdDsa,
        ];
        let verified = {
            let verifier = client
                .id_token_verifier()
                .set_allowed_algs(algorithms.clone());
            id_token.claims(&verifier, &nonce).cloned()
        };
        let claims = match verified {
            Ok(claims) => claims,
            Err(first) => {
                // The provider may have new keys.
                let client = provider.client(provider.metadata(true).await?);
                let verifier = client.id_token_verifier().set_allowed_algs(algorithms);
                id_token.claims(&verifier, &nonce).cloned().map_err(|e| {
                    tracing::warn!(error = %e, before = %first, "oidc: the ID token did not verify");
                    failed()
                })?
            }
        };
        let mut vouched = Vouched {
            subject: claims.subject().as_str().to_string(),
            email: claims.email().map(|e| e.as_str().to_string()),
            email_verified: claims.email_verified() == Some(true),
            name: claims
                .name()
                .and_then(|n| n.get(None))
                .map(|n| n.as_str().to_string()),
            locale: claims.locale().map(|l| l.as_str().to_string()),
            groups: provider
                .config
                .groups_claim
                .as_deref()
                .map(|claim| groups_of(&id_token.to_string(), claim)),
        };
        // Some providers name the address only at the user info endpoint.
        if vouched.email.is_none()
            && let Ok(request) = client.user_info(
                tokens.access_token().clone(),
                Some(claims.subject().clone()),
            )
        {
            let info: Result<CoreUserInfoClaims, _> = request.request_async(&http).await;
            match info {
                Ok(info) => {
                    vouched.email = info.email().map(|e| e.as_str().to_string());
                    vouched.email_verified = info.email_verified() == Some(true);
                }
                Err(e) => tracing::info!(error = %e, "oidc: no user info"),
            }
        }
        Ok(vouched)
    }

    /// The account the provider vouched for: linked, found by a verified
    /// address and linked, or made.
    async fn account_of(&self, provider: &Provider, vouched: &Vouched) -> Result<Uuid, Error> {
        let issuer = provider.config.issuer.as_str();
        let no_account = || Error::new(ErrorKind::Forbidden, "auth.sso_no_account");
        let mut tx = self.pool().begin().await.map_err(internal)?;
        let linked: Option<(Uuid, bool)> = sqlx::query_as(
            "SELECT u.id, u.state = 'active' AND u.kind = 'person' FROM meta.usr_identity i \
             JOIN meta.usr u ON u.id = i.user_id WHERE i.issuer = $1 AND i.subject = $2",
        )
        .bind(issuer)
        .bind(&vouched.subject)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        let user_id = match linked {
            Some((user_id, true)) => user_id,
            Some((user_id, false)) => {
                tracing::warn!(actor = %user_id, "oidc: the account is disabled");
                return Err(no_account());
            }
            None => {
                let Some(email) = vouched.email.as_deref().map(str::trim) else {
                    tracing::warn!("oidc: the provider names no address");
                    return Err(no_account());
                };
                if provider.config.require_verified_email && !vouched.email_verified {
                    return Err(Error::new(
                        ErrorKind::Forbidden,
                        "auth.sso_email_not_verified",
                    ));
                }
                let found: Option<(Uuid, bool, bool)> = sqlx::query_as(
                    "SELECT id, state = 'active', \
                            EXISTS (SELECT FROM meta.usr_identity i WHERE i.user_id = u.id AND i.issuer = $2) \
                     FROM meta.usr u WHERE lower(email) = lower($1) AND kind = 'person' FOR UPDATE",
                )
                .bind(email)
                .bind(issuer)
                .fetch_optional(&mut *tx)
                .await
                .map_err(internal)?;
                let user_id = match found {
                    Some((_, _, true)) => {
                        return Err(Error::new(
                            ErrorKind::Forbidden,
                            "auth.sso_linked_elsewhere",
                        ));
                    }
                    Some((_, false, _)) => return Err(no_account()),
                    Some((user_id, true, false)) => user_id,
                    None if provider.config.create_accounts => {
                        self.made_account(&mut tx, provider, vouched, email).await?
                    }
                    None => return Err(no_account()),
                };
                sqlx::query(
                    "INSERT INTO meta.usr_identity (issuer, subject, user_id, email) VALUES ($1, $2, $3, $4)",
                )
                .bind(issuer)
                .bind(&vouched.subject)
                .bind(user_id)
                .bind(email)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
                sqlx::query(
                    "INSERT INTO meta.audit_log (actor, action, detail) VALUES ($1, 'auth.sso_linked', $2)",
                )
                .bind(user_id)
                .bind(json!({ "issuer": issuer }))
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
                user_id
            }
        };
        sqlx::query(
            "UPDATE meta.usr_identity SET last_login_at = now(), email = coalesce($3, email) \
             WHERE issuer = $1 AND subject = $2",
        )
        .bind(issuer)
        .bind(&vouched.subject)
        .bind(vouched.email.as_deref())
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        Ok(user_id)
    }

    /// A new account for a person the provider vouched for: no password,
    /// the name and language the provider gave.
    async fn made_account(
        &self,
        tx: &mut PgConnection,
        provider: &Provider,
        vouched: &Vouched,
        email: &str,
    ) -> Result<Uuid, Error> {
        let fits = email.len() <= 254
            && email.split('@').count() == 2
            && !email.chars().any(|c| c.is_whitespace() || c.is_control());
        if !fits {
            return Err(Error::not_valid(vec![FieldError::new(
                "email",
                "auth.email_not_valid",
            )]));
        }
        let name = vouched
            .name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .unwrap_or(email)
            .chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect::<String>();
        let locale = match vouched.locale.as_deref().map(|l| l.get(..2).unwrap_or(l)) {
            Some("de") => "de",
            Some("en") => "en",
            _ => provider.default_locale.as_str(),
        };
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO meta.usr (email, display_name, locale) VALUES ($1, $2, $3) RETURNING id",
        )
        .bind(email)
        .bind(&name)
        .bind(locale)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        sqlx::query(
            "INSERT INTO meta.audit_log (action, detail) VALUES ('user.created', jsonb_build_object('user', $1::uuid, 'by', 'sso'))",
        )
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        Ok(id)
    }

    /// Memberships as the groups give them (`meta.sso_group`): in each
    /// workspace a group of the person is named in, the strongest base
    /// role and all custom roles of those groups. A membership made by
    /// hand is left as it is; one a group gave and no group gives any
    /// more ends — unless it is the last administrator of the workspace.
    pub(crate) async fn memberships_by_group(
        &self,
        user_id: Uuid,
        groups: &[String],
    ) -> Result<(), Error> {
        let mut tx = self.pool().begin().await.map_err(internal)?;
        let given = sqlx::query(
            "SELECT g.workspace_id, w.organization_id, g.base_role, \
                    ARRAY(SELECT r.id FROM meta.role r WHERE r.id = ANY (g.roles) AND r.organization_id = w.organization_id) AS roles \
             FROM meta.sso_group g JOIN meta.workspace w ON w.id = g.workspace_id \
             WHERE g.group_name = ANY ($1) ORDER BY g.workspace_id",
        )
        .bind(groups)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
        let mut wanted: BTreeMap<i64, (i64, String, BTreeSet<i64>)> = BTreeMap::new();
        for row in &given {
            let workspace: i64 = row.get("workspace_id");
            let base_role: String = row.get("base_role");
            let roles: Vec<i64> = row.get("roles");
            let entry = wanted.entry(workspace).or_insert_with(|| {
                (
                    row.get("organization_id"),
                    "none".to_string(),
                    BTreeSet::new(),
                )
            });
            if strength(&base_role) > strength(&entry.1) {
                entry.1 = base_role;
            }
            entry.2.extend(roles);
        }
        let held: Vec<(i64, bool, String)> = sqlx::query_as(
            "SELECT workspace_id, by_group, base_role FROM meta.membership WHERE user_id = $1 FOR UPDATE",
        )
        .bind(user_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
        for (workspace, (organization, base_role, roles)) in &wanted {
            let now = held.iter().find(|(w, _, _)| w == workspace);
            if matches!(now, Some((_, false, _))) {
                continue;
            }
            let roles: Vec<i64> = roles.iter().copied().collect();
            crate::members::write_membership(&mut tx, *workspace, user_id, base_role, &roles)
                .await?;
            sqlx::query(
                "UPDATE meta.membership SET by_group = true WHERE workspace_id = $1 AND user_id = $2",
            )
            .bind(workspace)
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
            let changed = now.is_none_or(|(_, _, before)| before != base_role);
            if changed {
                crate::members::audit(
                    &mut tx,
                    user_id,
                    *organization,
                    Some(*workspace),
                    "member.by_group",
                    json!({ "user": user_id.to_string(), "role": base_role, "roles": roles }),
                )
                .await?;
            }
        }
        for (workspace, by_group, base_role) in &held {
            if !by_group || wanted.contains_key(workspace) {
                continue;
            }
            // The last administrator stays.
            let others: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM meta.membership m JOIN meta.usr u ON u.id = m.user_id \
                 WHERE m.workspace_id = $1 AND m.user_id <> $2 AND m.base_role = 'admin' \
                   AND u.state = 'active' AND u.kind <> 'system'",
            )
            .bind(workspace)
            .bind(user_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
            if base_role == "admin" && others == 0 {
                tracing::warn!(workspace, actor = %user_id, "oidc: the last administrator keeps the membership a group gave");
                continue;
            }
            sqlx::query("DELETE FROM meta.membership WHERE workspace_id = $1 AND user_id = $2")
                .bind(workspace)
                .bind(user_id)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
            let organization: i64 =
                sqlx::query_scalar("SELECT organization_id FROM meta.workspace WHERE id = $1")
                    .bind(workspace)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(internal)?;
            crate::members::audit(
                &mut tx,
                user_id,
                organization,
                Some(*workspace),
                "member.removed_by_group",
                json!({ "user": user_id.to_string() }),
            )
            .await?;
        }
        tx.commit().await.map_err(internal)
    }
}

/// A group of the provider and what it gives in a workspace.
#[derive(Debug, Clone)]
pub struct SsoGroup {
    pub id: i64,
    pub group: String,
    pub base_role: String,
    pub roles: Vec<i64>,
}

fn checked_group(name: &str) -> Result<String, Error> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 200 || name.chars().any(char::is_control) {
        return Err(Error::not_valid(vec![FieldError::new(
            "group",
            "member.group_not_valid",
        )]));
    }
    Ok(name.to_string())
}

impl Auth {
    /// The groups that give memberships in a workspace. For its administrators.
    pub async fn sso_groups(
        &self,
        who: &Principal,
        workspace: i64,
    ) -> Result<Vec<SsoGroup>, Error> {
        let mut tx = self.pool().begin().await.map_err(internal)?;
        crate::members::managed(&mut tx, who, workspace).await?;
        let rows: Vec<(i64, String, String, Vec<i64>)> = sqlx::query_as(
            "SELECT id, group_name, base_role, roles FROM meta.sso_group WHERE workspace_id = $1 ORDER BY lower(group_name), id",
        )
        .bind(workspace)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
        Ok(rows
            .into_iter()
            .map(|(id, group, base_role, roles)| SsoGroup {
                id,
                group,
                base_role,
                roles,
            })
            .collect())
    }

    /// Says what a group gives in a workspace; a group named before gets
    /// the new roles. They are given at the next login of each person.
    pub async fn set_sso_group(
        &self,
        who: &Principal,
        workspace: i64,
        group: &str,
        base_role: &str,
        roles: &[i64],
    ) -> Result<(), Error> {
        let group = checked_group(group)?;
        let mut tx = self.pool().begin().await.map_err(internal)?;
        let standing = crate::members::managed(&mut tx, who, workspace).await?;
        let roles =
            crate::members::checked_roles(&mut tx, standing.organization, base_role, roles).await?;
        sqlx::query(
            "INSERT INTO meta.sso_group (workspace_id, group_name, base_role, roles) VALUES ($1, $2, $3, $4) \
             ON CONFLICT (workspace_id, group_name) DO UPDATE SET base_role = EXCLUDED.base_role, roles = EXCLUDED.roles",
        )
        .bind(workspace)
        .bind(&group)
        .bind(base_role)
        .bind(&roles)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        crate::members::audit(
            &mut tx,
            who.user_id,
            standing.organization,
            Some(workspace),
            "sso_group.set",
            json!({ "group": group, "role": base_role, "roles": roles }),
        )
        .await?;
        tx.commit().await.map_err(internal)
    }

    /// Takes a group away. Who has a membership by it keeps it until their
    /// next login through the provider.
    pub async fn delete_sso_group(
        &self,
        who: &Principal,
        workspace: i64,
        id: i64,
    ) -> Result<(), Error> {
        let mut tx = self.pool().begin().await.map_err(internal)?;
        let standing = crate::members::managed(&mut tx, who, workspace).await?;
        let gone: Option<String> = sqlx::query_scalar(
            "DELETE FROM meta.sso_group WHERE workspace_id = $1 AND id = $2 RETURNING group_name",
        )
        .bind(workspace)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        let Some(group) = gone else {
            return Err(Error::new(ErrorKind::NotFound, "member.group_not_found"));
        };
        crate::members::audit(
            &mut tx,
            who.user_id,
            standing.organization,
            Some(workspace),
            "sso_group.removed",
            json!({ "group": group }),
        )
        .await?;
        tx.commit().await.map_err(internal)
    }
}

#[cfg(test)]
mod tests {
    use super::{groups_of, redirect_address, strength};
    use base64::Engine;

    #[test]
    fn groups_are_read_from_the_claims_of_the_token() {
        let token = |claims: serde_json::Value| {
            format!(
                "e30.{}.sig",
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string())
            )
        };
        assert_eq!(
            groups_of(
                &token(serde_json::json!({"groups": ["staff", 3, "it"]})),
                "groups"
            ),
            ["staff", "it"]
        );
        assert_eq!(
            groups_of(&token(serde_json::json!({"role": "staff"})), "role"),
            ["staff"]
        );
        assert!(groups_of(&token(serde_json::json!({})), "groups").is_empty());
        assert!(groups_of("not a token", "groups").is_empty());
        assert!(strength("admin") > strength("editor") && strength("viewer") > strength("none"));
        assert_eq!(
            redirect_address("https://data.example.org/"),
            "https://data.example.org/login/sso/back"
        );
    }
}
