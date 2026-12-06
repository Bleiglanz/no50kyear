// SPDX-License-Identifier: MIT OR Apache-2.0

//! Who belongs to a workspace: members with their base role, the custom
//! roles of the organization and who holds them, and invitations by link
//! (package 2.5).
//!
//! All of it lives in tables only `no50kyear_auth` can write (ADR 2 §1), so
//! nothing here is decided by row-level security: every function first asks
//! who the caller is and whether they manage the workspace or the
//! organization. A caller who is no member learns nothing — the workspace
//! "does not exist" for them.
//!
//! An invitation is a random token whose SHA-256 is stored; the link with
//! the token is shown once to whoever invited. It is accepted by the
//! account with the invited address, or by making that account.

use crate::internal;
use crate::session::{Auth, Login, Principal};
use crate::token;
use crate::user::{NewUser, create_user};
use chrono::{DateTime, Utc};
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use no50kyear_core::i18n::{self, Locale};
use serde_json::json;
use sqlx::{PgConnection, Row};
use std::net::IpAddr;
use uuid::Uuid;

/// Days an invitation can be accepted.
pub const INVITATION_DAYS: i32 = 14;
/// Most custom roles an organization can have.
pub const ROLES_MAX: i64 = 200;

const BASE_ROLES: [&str; 4] = ["admin", "editor", "viewer", "none"];

/// A custom role of an organization. Rules name it as `r<id>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Role {
    pub id: i64,
    pub name: String,
}

/// A member of a workspace as its administrators see them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub user_id: Uuid,
    pub display_name: String,
    /// None for service principals.
    pub email: Option<String>,
    pub base_role: String,
    /// Ids of the custom roles held in this workspace.
    pub roles: Vec<i64>,
    pub disabled: bool,
    /// Given by a group of single sign-on (plan 8.4), not by hand.
    pub by_group: bool,
}

/// An invitation that has not been accepted.
#[derive(Debug, Clone, PartialEq)]
pub struct Invitation {
    pub id: i64,
    pub email: String,
    pub base_role: String,
    pub roles: Vec<i64>,
    pub invited_by: String,
    pub expires_at: DateTime<Utc>,
    pub expired: bool,
}

/// What became of the mail of an invitation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mailed {
    /// No mail server is configured: the link has to be passed on.
    NoServer,
    Sent,
    /// The server refused or did not answer; the invitation stands, the
    /// link has to be passed on.
    Failed,
}

/// What someone who opens an invitation link is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invited {
    pub workspace_id: i64,
    pub workspace: String,
    pub email: String,
    /// Whether an account with that address exists already.
    pub has_account: bool,
}

/// How an invitation is accepted.
pub enum Accept<'a> {
    /// By the account that is logged in; its address must be the invited one.
    As(&'a Principal),
    /// By making the account: the invited address with this name and password.
    New {
        display_name: String,
        password: String,
        locale: String,
        time_zone: String,
    },
}

fn forbidden() -> Error {
    Error::new(ErrorKind::Forbidden, "structure.forbidden")
}

fn no_workspace() -> Error {
    Error::new(ErrorKind::NotFound, "workspace.not_found")
}

fn no_invitation() -> Error {
    Error::new(ErrorKind::NotFound, "invitation.not_found")
}

fn one(field: &'static str, code: FieldError) -> Error {
    let _ = field;
    Error::not_valid(vec![code])
}

/// What the caller is to a workspace.
pub(crate) struct Standing {
    pub(crate) organization: i64,
    /// Administrator of the workspace, of its organization or of the instance.
    manages: bool,
}

async fn standing(
    conn: &mut PgConnection,
    who: &Principal,
    workspace: i64,
) -> Result<Standing, Error> {
    let row = sqlx::query(
        "SELECT w.organization_id, u.is_instance_admin, \
                coalesce((SELECT m.base_role FROM meta.membership m WHERE m.workspace_id = w.id AND m.user_id = u.id), '') AS base_role, \
                coalesce((SELECT o.is_org_admin FROM meta.organization_member o \
                          WHERE o.organization_id = w.organization_id AND o.user_id = u.id), false) AS org_admin \
         FROM meta.workspace w, meta.usr u WHERE w.id = $1 AND u.id = $2 AND u.state = 'active'",
    )
    .bind(workspace)
    .bind(who.user_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(internal)?;
    let Some(row) = row else {
        return Err(no_workspace());
    };
    let base_role: String = row.get("base_role");
    let above: bool = row.get::<bool, _>("is_instance_admin") || row.get::<bool, _>("org_admin");
    // Someone who is neither a member nor above the workspace finds nothing.
    if matches!(base_role.as_str(), "" | "none") && !above {
        return Err(no_workspace());
    }
    Ok(Standing {
        organization: row.get("organization_id"),
        manages: above || base_role == "admin",
    })
}

pub(crate) async fn managed(
    conn: &mut PgConnection,
    who: &Principal,
    workspace: i64,
) -> Result<Standing, Error> {
    let standing = standing(conn, who, workspace).await?;
    if standing.manages {
        Ok(standing)
    } else {
        Err(forbidden())
    }
}

/// Whether the caller administers the organization (or the instance).
async fn manages_organization(
    conn: &mut PgConnection,
    who: &Principal,
    organization: i64,
) -> Result<(), Error> {
    let row = sqlx::query(
        "SELECT u.is_instance_admin OR coalesce((SELECT o.is_org_admin FROM meta.organization_member o \
                 WHERE o.organization_id = g.id AND o.user_id = u.id), false) AS manages, \
                EXISTS (SELECT FROM meta.membership m JOIN meta.workspace w ON w.id = m.workspace_id \
                        WHERE w.organization_id = g.id AND m.user_id = u.id AND m.base_role <> 'none') AS member \
         FROM meta.organization g, meta.usr u WHERE g.id = $1 AND u.id = $2 AND u.state = 'active'",
    )
    .bind(organization)
    .bind(who.user_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(internal)?;
    match row {
        Some(row) if row.get::<bool, _>("manages") => Ok(()),
        Some(row) if row.get::<bool, _>("member") => Err(forbidden()),
        _ => Err(Error::new(ErrorKind::NotFound, "organization.not_found")),
    }
}

pub(crate) async fn audit(
    conn: &mut PgConnection,
    actor: Uuid,
    organization: i64,
    workspace: Option<i64>,
    action: &str,
    detail: serde_json::Value,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO meta.audit_log (actor, organization_id, workspace_id, action, detail) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(actor)
    .bind(organization)
    .bind(workspace)
    .bind(action)
    .bind(detail)
    .execute(conn)
    .await
    .map_err(internal)?;
    Ok(())
}

fn checked_role_name(name: &str) -> Result<String, Error> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 100 || name.chars().any(char::is_control) {
        return Err(one("name", FieldError::new("name", "role.name_not_valid")));
    }
    Ok(name.to_string())
}

/// Base role and custom roles as given, checked: the base role is one of
/// the four, the custom roles belong to the organization.
pub(crate) async fn checked_roles(
    conn: &mut PgConnection,
    organization: i64,
    base_role: &str,
    roles: &[i64],
) -> Result<Vec<i64>, Error> {
    if !BASE_ROLES.contains(&base_role) {
        return Err(one(
            "base_role",
            FieldError::new("base_role", "member.role_not_valid"),
        ));
    }
    let mut roles = roles.to_vec();
    roles.sort_unstable();
    roles.dedup();
    let known: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM meta.role WHERE organization_id = $1 AND id = ANY ($2)",
    )
    .bind(organization)
    .bind(&roles)
    .fetch_one(conn)
    .await
    .map_err(internal)?;
    if known as usize != roles.len() {
        return Err(one(
            "roles",
            FieldError::new("roles", "member.role_not_valid"),
        ));
    }
    Ok(roles)
}

/// Writes membership and custom roles of a user in a workspace. A
/// membership written here is one by hand: a group of single sign-on
/// leaves it alone from now on (`by_group`, plan 8.4).
pub(crate) async fn write_membership(
    conn: &mut PgConnection,
    workspace: i64,
    user: Uuid,
    base_role: &str,
    roles: &[i64],
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO meta.membership (workspace_id, user_id, base_role) VALUES ($1, $2, $3) \
         ON CONFLICT (workspace_id, user_id) DO UPDATE SET base_role = EXCLUDED.base_role, by_group = false",
    )
    .bind(workspace)
    .bind(user)
    .bind(base_role)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    sqlx::query(
        "DELETE FROM meta.role_assignment WHERE workspace_id = $1 AND user_id = $2 AND NOT (role_id = ANY ($3))",
    )
    .bind(workspace)
    .bind(user)
    .bind(roles)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    sqlx::query(
        "INSERT INTO meta.role_assignment (workspace_id, user_id, role_id) \
         SELECT $1, $2, r FROM unnest($3::bigint[]) r ON CONFLICT DO NOTHING",
    )
    .bind(workspace)
    .bind(user)
    .bind(roles)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    Ok(())
}

/// A workspace keeps an administrator of its own: someone must be able to
/// change who the others are.
async fn keeps_an_admin(conn: &mut PgConnection, workspace: i64) -> Result<(), Error> {
    let admins: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM meta.membership m JOIN meta.usr u ON u.id = m.user_id \
         WHERE m.workspace_id = $1 AND m.base_role = 'admin' AND u.state = 'active' AND u.kind <> 'system'",
    )
    .bind(workspace)
    .fetch_one(conn)
    .await
    .map_err(internal)?;
    if admins == 0 {
        Err(Error::new(ErrorKind::Conflict, "member.last_admin"))
    } else {
        Ok(())
    }
}

impl Auth {
    /// The custom roles of the organization a workspace belongs to, by
    /// name. For members of the workspace.
    pub async fn roles(&self, who: &Principal, workspace: i64) -> Result<Vec<Role>, Error> {
        let mut conn = self.pool().acquire().await.map_err(internal)?;
        let standing = standing(&mut conn, who, workspace).await?;
        organization_roles(&mut conn, standing.organization).await
    }

    /// The custom roles of an organization, for its administrators.
    pub async fn organization_roles(
        &self,
        who: &Principal,
        organization: i64,
    ) -> Result<Vec<Role>, Error> {
        let mut conn = self.pool().acquire().await.map_err(internal)?;
        manages_organization(&mut conn, who, organization).await?;
        organization_roles(&mut conn, organization).await
    }

    /// A new custom role of an organization. For its administrators.
    pub async fn create_role(
        &self,
        who: &Principal,
        organization: i64,
        name: &str,
    ) -> Result<Role, Error> {
        let name = checked_role_name(name)?;
        let mut tx = self.pool().begin().await.map_err(internal)?;
        manages_organization(&mut tx, who, organization).await?;
        let existing: i64 =
            sqlx::query_scalar("SELECT count(*) FROM meta.role WHERE organization_id = $1")
                .bind(organization)
                .fetch_one(&mut *tx)
                .await
                .map_err(internal)?;
        if existing >= ROLES_MAX {
            return Err(Error::new(ErrorKind::Conflict, "role.too_many"));
        }
        let id: Option<i64> = sqlx::query_scalar(
            "INSERT INTO meta.role (organization_id, name) VALUES ($1, $2) \
             ON CONFLICT (organization_id, name) DO NOTHING RETURNING id",
        )
        .bind(organization)
        .bind(&name)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        let Some(id) = id else {
            return Err(one("name", FieldError::new("name", "role.name_taken")));
        };
        audit(
            &mut tx,
            who.user_id,
            organization,
            None,
            "role.created",
            json!({ "role": id, "name": name }),
        )
        .await?;
        tx.commit().await.map_err(internal)?;
        Ok(Role { id, name })
    }

    /// Another name for a custom role.
    pub async fn rename_role(
        &self,
        who: &Principal,
        organization: i64,
        role: i64,
        name: &str,
    ) -> Result<(), Error> {
        let name = checked_role_name(name)?;
        let mut tx = self.pool().begin().await.map_err(internal)?;
        manages_organization(&mut tx, who, organization).await?;
        let taken: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM meta.role WHERE organization_id = $1 AND name = $2 AND id <> $3)",
        )
        .bind(organization)
        .bind(&name)
        .bind(role)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        if taken {
            return Err(one("name", FieldError::new("name", "role.name_taken")));
        }
        let done =
            sqlx::query("UPDATE meta.role SET name = $3 WHERE organization_id = $1 AND id = $2")
                .bind(organization)
                .bind(role)
                .bind(&name)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
        if done.rows_affected() == 0 {
            return Err(Error::new(ErrorKind::NotFound, "role.not_found"));
        }
        tx.commit().await.map_err(internal)
    }

    /// Deletes a custom role; whoever held it holds it no more. Rules,
    /// fields and apps that named it keep its token, which from then on
    /// matches nobody: nothing opens by the deletion. (This role of the
    /// database cannot read rules, so it cannot refuse a role that is named.)
    pub async fn delete_role(
        &self,
        who: &Principal,
        organization: i64,
        role: i64,
    ) -> Result<(), Error> {
        let mut tx = self.pool().begin().await.map_err(internal)?;
        manages_organization(&mut tx, who, organization).await?;
        let done = sqlx::query("DELETE FROM meta.role WHERE organization_id = $1 AND id = $2")
            .bind(organization)
            .bind(role)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        if done.rows_affected() == 0 {
            return Err(Error::new(ErrorKind::NotFound, "role.not_found"));
        }
        audit(
            &mut tx,
            who.user_id,
            organization,
            None,
            "role.deleted",
            json!({ "role": role }),
        )
        .await?;
        tx.commit().await.map_err(internal)
    }

    /// The members of a workspace with their roles, by name. For its
    /// administrators.
    pub async fn members(&self, who: &Principal, workspace: i64) -> Result<Vec<Member>, Error> {
        let mut conn = self.pool().acquire().await.map_err(internal)?;
        managed(&mut conn, who, workspace).await?;
        let rows = sqlx::query(
            "SELECT u.id, u.display_name, u.email, (u.state = 'disabled') AS disabled, m.base_role, m.by_group, \
                    coalesce((SELECT array_agg(a.role_id ORDER BY a.role_id) FROM meta.role_assignment a \
                              WHERE a.workspace_id = m.workspace_id AND a.user_id = u.id), '{}') AS roles \
             FROM meta.membership m JOIN meta.usr u ON u.id = m.user_id \
             WHERE m.workspace_id = $1 AND u.kind = 'person' ORDER BY lower(u.display_name), u.id",
        )
        .bind(workspace)
        .fetch_all(&mut *conn)
        .await
        .map_err(internal)?;
        Ok(rows
            .iter()
            .map(|r| Member {
                user_id: r.get("id"),
                display_name: r.get("display_name"),
                email: r.get("email"),
                base_role: r.get("base_role"),
                roles: r.get("roles"),
                disabled: r.get("disabled"),
                by_group: r.get("by_group"),
            })
            .collect())
    }

    /// The role the automations of a workspace act with when they run as
    /// automation (plan 6.2): its base role and custom roles; None if it
    /// was never given one. For its administrators.
    pub async fn automation_role(
        &self,
        who: &Principal,
        workspace: i64,
    ) -> Result<Option<(String, Vec<i64>)>, Error> {
        let mut conn = self.pool().acquire().await.map_err(internal)?;
        managed(&mut conn, who, workspace).await?;
        let row = sqlx::query(
            "SELECT m.base_role, coalesce((SELECT array_agg(a.role_id ORDER BY a.role_id) FROM meta.role_assignment a \
                              WHERE a.workspace_id = m.workspace_id AND a.user_id = m.user_id), '{}') AS roles \
             FROM meta.automation_principal p \
             JOIN meta.membership m ON m.workspace_id = p.workspace_id AND m.user_id = p.user_id \
             WHERE p.workspace_id = $1",
        )
        .bind(workspace)
        .fetch_optional(&mut *conn)
        .await
        .map_err(internal)?;
        Ok(row.map(|r| (r.get("base_role"), r.get("roles"))))
    }

    /// Gives the automations of a workspace the role they act with when
    /// they run as automation: the base role and custom roles of the
    /// workspace's automation principal, a user of kind `system` that is
    /// made the first time (migration 23). It is no person: it does not
    /// count as an administrator who keeps the workspace managed, and
    /// is not among the members on their page.
    pub async fn set_automation_role(
        &self,
        who: &Principal,
        workspace: i64,
        base_role: &str,
        roles: &[i64],
    ) -> Result<(), Error> {
        let mut tx = self.pool().begin().await.map_err(internal)?;
        let standing = managed(&mut tx, who, workspace).await?;
        let roles = checked_roles(&mut tx, standing.organization, base_role, roles).await?;
        let known: Option<Uuid> = sqlx::query_scalar(
            "SELECT user_id FROM meta.automation_principal WHERE workspace_id = $1 FOR UPDATE",
        )
        .bind(workspace)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        let principal = match known {
            Some(principal) => principal,
            None => {
                let made: Uuid = sqlx::query_scalar(
                    "INSERT INTO meta.usr (kind, display_name, locale, time_zone) VALUES ('system', 'Automation', $1, $2) \
                     RETURNING id",
                )
                .bind(if who.locale == "de" { "de" } else { "en" })
                .bind(&who.time_zone)
                .fetch_one(&mut *tx)
                .await
                .map_err(internal)?;
                sqlx::query(
                    "INSERT INTO meta.automation_principal (workspace_id, user_id) VALUES ($1, $2)",
                )
                .bind(workspace)
                .bind(made)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
                made
            }
        };
        write_membership(&mut tx, workspace, principal, base_role, &roles).await?;
        audit(
            &mut tx,
            who.user_id,
            standing.organization,
            Some(workspace),
            "automation.role",
            json!({ "role": base_role, "roles": roles }),
        )
        .await?;
        tx.commit().await.map_err(internal)
    }

    /// Changes the base role and the custom roles of a member.
    /// `member.last_admin` if the workspace would be left without an
    /// administrator of its own.
    pub async fn set_member(
        &self,
        who: &Principal,
        workspace: i64,
        user: Uuid,
        base_role: &str,
        roles: &[i64],
    ) -> Result<(), Error> {
        let mut tx = self.pool().begin().await.map_err(internal)?;
        let standing = managed(&mut tx, who, workspace).await?;
        let roles = checked_roles(&mut tx, standing.organization, base_role, roles).await?;
        let member: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM meta.membership WHERE workspace_id = $1 AND user_id = $2 FOR UPDATE)",
        )
        .bind(workspace)
        .bind(user)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        if !member {
            return Err(Error::new(ErrorKind::NotFound, "member.not_found"));
        }
        // Changed by hand: groups leave it alone from now on (`write_membership`).
        write_membership(&mut tx, workspace, user, base_role, &roles).await?;
        keeps_an_admin(&mut tx, workspace).await?;
        audit(
            &mut tx,
            who.user_id,
            standing.organization,
            Some(workspace),
            "member.changed",
            json!({ "user": user.to_string(), "role": base_role, "roles": roles }),
        )
        .await?;
        tx.commit().await.map_err(internal)
    }

    /// Takes a member out of a workspace. Their sessions go on; they just
    /// find the workspace no more.
    pub async fn remove_member(
        &self,
        who: &Principal,
        workspace: i64,
        user: Uuid,
    ) -> Result<(), Error> {
        let mut tx = self.pool().begin().await.map_err(internal)?;
        let standing = managed(&mut tx, who, workspace).await?;
        let done =
            sqlx::query("DELETE FROM meta.membership WHERE workspace_id = $1 AND user_id = $2")
                .bind(workspace)
                .bind(user)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
        if done.rows_affected() == 0 {
            return Err(Error::new(ErrorKind::NotFound, "member.not_found"));
        }
        keeps_an_admin(&mut tx, workspace).await?;
        audit(
            &mut tx,
            who.user_id,
            standing.organization,
            Some(workspace),
            "member.removed",
            json!({ "user": user.to_string() }),
        )
        .await?;
        tx.commit().await.map_err(internal)
    }

    /// Invites an address to a workspace with a base role and custom roles.
    /// Returns the token of the link, which is not stored and cannot be
    /// shown again; an earlier invitation of the same address is replaced.
    pub async fn invite(
        &self,
        who: &Principal,
        workspace: i64,
        email: &str,
        base_role: &str,
        roles: &[i64],
    ) -> Result<String, Error> {
        let email = email.trim().to_string();
        if !no50kyear_core::value::is_email(&email) {
            return Err(one(
                "email",
                FieldError::new("email", "auth.email_not_valid"),
            ));
        }
        let mut tx = self.pool().begin().await.map_err(internal)?;
        let standing = managed(&mut tx, who, workspace).await?;
        let roles = checked_roles(&mut tx, standing.organization, base_role, roles).await?;
        let member: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM meta.membership m JOIN meta.usr u ON u.id = m.user_id \
                            WHERE m.workspace_id = $1 AND lower(u.email) = lower($2))",
        )
        .bind(workspace)
        .bind(&email)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        if member {
            return Err(one("email", FieldError::new("email", "member.already")));
        }
        sqlx::query(
            "DELETE FROM meta.invitation WHERE workspace_id = $1 AND lower(email) = lower($2) AND accepted_at IS NULL",
        )
        .bind(workspace)
        .bind(&email)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        let secret = token::new_token();
        sqlx::query(
            "INSERT INTO meta.invitation (workspace_id, email, base_role, role_ids, token_hash, invited_by, expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6, now() + make_interval(days => $7))",
        )
        .bind(workspace)
        .bind(&email)
        .bind(base_role)
        .bind(&roles)
        .bind(token::hash(&secret))
        .bind(who.user_id)
        .bind(INVITATION_DAYS)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        audit(
            &mut tx,
            who.user_id,
            standing.organization,
            Some(workspace),
            "member.invited",
            json!({ "email": email, "role": base_role, "roles": roles }),
        )
        .await?;
        tx.commit().await.map_err(internal)?;
        Ok(secret)
    }

    /// [`Auth::invite`], and the link sent to the address if a mail server
    /// is configured. The mail is in the main language of the workspace:
    /// whoever is invited may have no account and so no language yet.
    pub async fn invite_by_mail(
        &self,
        who: &Principal,
        workspace: i64,
        email: &str,
        base_role: &str,
        roles: &[i64],
    ) -> Result<(String, Mailed), Error> {
        let secret = self.invite(who, workspace, email, base_role, roles).await?;
        let Some(mailer) = &self.mailer else {
            return Ok((secret, Mailed::NoServer));
        };
        let row = sqlx::query(
            "SELECT name, coalesce(settings->>'main_locale', 'en') AS locale FROM meta.workspace WHERE id = $1",
        )
        .bind(workspace)
        .fetch_one(self.pool())
        .await
        .map_err(internal)?;
        let name: String = row.get("name");
        let l = Locale::from_code(row.get::<String, _>("locale").as_str()).unwrap_or(Locale::En);
        let subject = i18n::t_with(l, "mail.invitation.subject", &[("workspace", name.clone())]);
        let text = i18n::t_with(
            l,
            "mail.invitation.text",
            &[
                ("workspace", name),
                ("inviter", who.display_name.clone()),
                ("link", mailer.link(&format!("/invite/{secret}"))),
                ("days", INVITATION_DAYS.to_string()),
            ],
        );
        match mailer.send(email.trim(), &subject, &text).await {
            Ok(()) => Ok((secret, Mailed::Sent)),
            Err(problem) => {
                // What the server said, never the link.
                tracing::warn!(workspace, %problem, "an invitation could not be mailed");
                Ok((secret, Mailed::Failed))
            }
        }
    }

    /// Tells the members a comment mentions by mail, if a mail server is
    /// configured: who mentioned them, in which workspace and table, and the
    /// link to the record — nothing of the record or of the comment, which
    /// they may not be allowed to read. Each in their own language. A mail
    /// that cannot be sent is written to the log and forgotten.
    pub async fn mail_mention(
        &self,
        who: &Principal,
        workspace: i64,
        table: &str,
        told: &[uuid::Uuid],
        path: &str,
    ) {
        let Some(mailer) = &self.mailer else { return };
        if told.is_empty() {
            return;
        }
        let found = sqlx::query(
            "SELECT u.email, u.locale, w.name FROM meta.usr u \
             JOIN meta.membership m ON m.user_id = u.id AND m.workspace_id = $1 AND m.base_role <> 'none' \
             JOIN meta.workspace w ON w.id = m.workspace_id \
             WHERE u.id = ANY ($2) AND u.state = 'active' AND u.kind = 'person'",
        )
        .bind(workspace)
        .bind(told)
        .fetch_all(self.pool())
        .await;
        let rows = match found {
            Ok(rows) => rows,
            Err(e) => {
                tracing::warn!(workspace, error = %e, "mentions could not be mailed");
                return;
            }
        };
        for row in rows {
            let email: String = row.get("email");
            let l =
                Locale::from_code(row.get::<String, _>("locale").as_str()).unwrap_or(Locale::En);
            let name: String = row.get("name");
            let subject = i18n::t_with(
                l,
                "mail.mention.subject",
                &[
                    ("who", who.display_name.clone()),
                    ("workspace", name.clone()),
                ],
            );
            let text = i18n::t_with(
                l,
                "mail.mention.text",
                &[
                    ("who", who.display_name.clone()),
                    ("workspace", name),
                    ("table", table.to_string()),
                    ("link", mailer.link(path)),
                ],
            );
            if let Err(problem) = mailer.send(&email, &subject, &text).await {
                tracing::warn!(workspace, %problem, "a mention could not be mailed");
            }
        }
    }

    /// The invitations of a workspace that have not been accepted, newest
    /// first. For its administrators.
    pub async fn invitations(
        &self,
        who: &Principal,
        workspace: i64,
    ) -> Result<Vec<Invitation>, Error> {
        let mut conn = self.pool().acquire().await.map_err(internal)?;
        managed(&mut conn, who, workspace).await?;
        let rows = sqlx::query(
            "SELECT i.id, i.email, i.base_role, i.role_ids, i.expires_at, i.expires_at <= now() AS expired, \
                    u.display_name AS invited_by \
             FROM meta.invitation i JOIN meta.usr u ON u.id = i.invited_by \
             WHERE i.workspace_id = $1 AND i.accepted_at IS NULL ORDER BY i.created_at DESC, i.id DESC",
        )
        .bind(workspace)
        .fetch_all(&mut *conn)
        .await
        .map_err(internal)?;
        Ok(rows
            .iter()
            .map(|r| Invitation {
                id: r.get("id"),
                email: r.get("email"),
                base_role: r.get("base_role"),
                roles: r.get("role_ids"),
                invited_by: r.get("invited_by"),
                expires_at: r.get("expires_at"),
                expired: r.get("expired"),
            })
            .collect())
    }

    /// Takes an invitation back.
    pub async fn revoke_invitation(
        &self,
        who: &Principal,
        workspace: i64,
        invitation: i64,
    ) -> Result<(), Error> {
        let mut tx = self.pool().begin().await.map_err(internal)?;
        let standing = managed(&mut tx, who, workspace).await?;
        let done = sqlx::query(
            "DELETE FROM meta.invitation WHERE workspace_id = $1 AND id = $2 AND accepted_at IS NULL",
        )
        .bind(workspace)
        .bind(invitation)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        if done.rows_affected() == 0 {
            return Err(no_invitation());
        }
        audit(
            &mut tx,
            who.user_id,
            standing.organization,
            Some(workspace),
            "member.invitation_revoked",
            json!({ "invitation": invitation }),
        )
        .await?;
        tx.commit().await.map_err(internal)
    }

    /// What the link of an invitation leads to; `invitation.not_found` for
    /// a token that is unknown, used or too old. Asking is limited like
    /// logging in: a token is a secret someone could try to guess.
    pub async fn invited(&self, secret: &str, client: Option<IpAddr>) -> Result<Invited, Error> {
        // The client is limited at once; only a token that leads nowhere
        // counts against the limit of all invitations, so nobody can keep
        // the real ones from being opened (PROGRESS Q159 f).
        self.limit_client(client)?;
        let row = sqlx::query(
            "SELECT i.workspace_id, w.name, i.email, \
                    EXISTS (SELECT FROM meta.usr u WHERE lower(u.email) = lower(i.email)) AS has_account \
             FROM meta.invitation i JOIN meta.workspace w ON w.id = i.workspace_id \
             WHERE i.token_hash = $1 AND i.accepted_at IS NULL AND i.expires_at > now() AND w.state = 'active'",
        )
        .bind(token::hash(secret))
        .fetch_optional(self.pool())
        .await
        .map_err(internal)?;
        let Some(row) = row else {
            self.limit("invitation", client)?;
            return Err(no_invitation());
        };
        Ok(Invited {
            workspace_id: row.get("workspace_id"),
            workspace: row.get("name"),
            email: row.get("email"),
            has_account: row.get("has_account"),
        })
    }

    /// Accepts an invitation: the account becomes a member with the roles
    /// of the invitation. Returns the workspace, and the login of an
    /// account that was made for it.
    pub async fn accept(
        &self,
        secret: &str,
        how: Accept<'_>,
        client: Option<IpAddr>,
    ) -> Result<(i64, Option<Login>), Error> {
        let invited = self.invited(secret, client).await?;
        let (user, made) = match how {
            Accept::As(who) => {
                if who.email.to_lowercase() != invited.email.to_lowercase() {
                    return Err(Error::new(ErrorKind::Forbidden, "invitation.other_account"));
                }
                (who.user_id, None)
            }
            Accept::New {
                display_name,
                password,
                locale,
                time_zone,
            } => {
                if invited.has_account {
                    return Err(Error::new(ErrorKind::Conflict, "invitation.has_account"));
                }
                let id = create_user(
                    self.pool(),
                    NewUser {
                        email: invited.email.clone(),
                        display_name,
                        password: password.clone(),
                        locale,
                        time_zone,
                        instance_admin: false,
                    },
                )
                .await?;
                (id, Some(password))
            }
        };
        let mut tx = self.pool().begin().await.map_err(internal)?;
        // Only one request gets it: whoever marks it as accepted.
        let row = sqlx::query(
            "UPDATE meta.invitation i SET accepted_at = now() \
             FROM meta.workspace w WHERE w.id = i.workspace_id AND i.token_hash = $1 \
               AND i.accepted_at IS NULL AND i.expires_at > now() \
             RETURNING i.workspace_id, w.organization_id, i.base_role, i.role_ids",
        )
        .bind(token::hash(secret))
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        let Some(row) = row else {
            return Err(no_invitation());
        };
        let workspace: i64 = row.get("workspace_id");
        let organization: i64 = row.get("organization_id");
        let base_role: String = row.get("base_role");
        // Roles that were deleted since are left out.
        let roles: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM meta.role WHERE organization_id = $1 AND id = ANY ($2) ORDER BY id",
        )
        .bind(organization)
        .bind(row.get::<Vec<i64>, _>("role_ids"))
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
        write_membership(&mut tx, workspace, user, &base_role, &roles).await?;
        audit(
            &mut tx,
            user,
            organization,
            Some(workspace),
            "member.joined",
            json!({ "role": base_role, "roles": roles }),
        )
        .await?;
        tx.commit().await.map_err(internal)?;
        let login = match made {
            Some(password) => Some(self.login(&invited.email, &password, client, None).await?),
            None => None,
        };
        Ok((workspace, login))
    }
}

async fn organization_roles(
    conn: &mut PgConnection,
    organization: i64,
) -> Result<Vec<Role>, Error> {
    let rows = sqlx::query(
        "SELECT id, name FROM meta.role WHERE organization_id = $1 ORDER BY lower(name), id",
    )
    .bind(organization)
    .fetch_all(conn)
    .await
    .map_err(internal)?;
    Ok(rows
        .iter()
        .map(|r| Role {
            id: r.get("id"),
            name: r.get("name"),
        })
        .collect())
}

// ---------------------------------------------------------------- API keys

/// A key of a workspace as its administrators see it. The key itself is
/// shown once, when it is made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiKey {
    /// The id of the principal the key acts as.
    pub id: Uuid,
    pub name: String,
    /// `admin`, `editor` or `viewer`.
    pub base_role: String,
    pub created_at: DateTime<Utc>,
    /// None: never used.
    pub last_used_at: Option<DateTime<Utc>>,
    /// What it may do beyond its role: `structure` (plan 6.6).
    pub scopes: Vec<String>,
}

/// The scopes a key can have.
pub const SCOPES: [&str; 2] = ["structure", "mcp"];

/// The longest name of a key, in characters.
const KEY_NAME_MAX: usize = 100;

impl Auth {
    /// Makes a key for a workspace: a principal of its own that is a
    /// member with `base_role` and has one token that does not expire and
    /// is valid in this workspace only (ADR 6). Returns the key, which is
    /// not stored and cannot be shown again. For those who manage the
    /// workspace.
    pub async fn create_api_key(
        &self,
        who: &Principal,
        workspace: i64,
        name: &str,
        base_role: &str,
    ) -> Result<(ApiKey, String), Error> {
        self.create_api_key_with(who, workspace, name, base_role, &[])
            .await
    }

    /// [`Auth::create_api_key`] with scopes (plan 6.6): `structure` only
    /// for a key of an administrator.
    pub async fn create_api_key_with(
        &self,
        who: &Principal,
        workspace: i64,
        name: &str,
        base_role: &str,
        scopes: &[String],
    ) -> Result<(ApiKey, String), Error> {
        if scopes
            .iter()
            .any(|s| !SCOPES.contains(&s.as_str()) || (s == "structure" && base_role != "admin"))
        {
            return Err(one(
                "scopes",
                FieldError::new("scopes", "api_key.scope_not_valid"),
            ));
        }
        let name = name.trim().to_string();
        if name.is_empty()
            || name.chars().count() > KEY_NAME_MAX
            || name.chars().any(char::is_control)
        {
            return Err(one(
                "name",
                FieldError::new("name", "structure.name_not_valid"),
            ));
        }
        if !matches!(base_role, "admin" | "editor" | "viewer") {
            return Err(one(
                "base_role",
                FieldError::new("base_role", "member.role_not_valid"),
            ));
        }
        let mut tx = self.pool().begin().await.map_err(internal)?;
        let standing = managed(&mut tx, who, workspace).await?;
        let row = sqlx::query(
            "INSERT INTO meta.usr (kind, display_name, time_zone) VALUES ('api_key', $1, 'UTC') \
             RETURNING id, created_at",
        )
        .bind(&name)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        let id: Uuid = row.get("id");
        sqlx::query(
            "INSERT INTO meta.membership (workspace_id, user_id, base_role) VALUES ($1, $2, $3)",
        )
        .bind(workspace)
        .bind(id)
        .bind(base_role)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        let secret = token::new_token();
        sqlx::query(
            "INSERT INTO meta.session (token_hash, user_id, kind, workspace_id, label, expires_at, created_by, scopes) \
             VALUES ($1, $2, 'api_key', $3, $4, 'infinity', $5, $6)",
        )
        .bind(token::hash(&secret))
        .bind(id)
        .bind(workspace)
        .bind(&name)
        .bind(who.user_id)
        .bind(scopes)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        audit(
            &mut tx,
            who.user_id,
            standing.organization,
            Some(workspace),
            "api_key.created",
            json!({ "key": id.to_string(), "name": name, "role": base_role, "scopes": scopes }),
        )
        .await?;
        tx.commit().await.map_err(internal)?;
        Ok((
            ApiKey {
                id,
                name,
                base_role: base_role.to_string(),
                created_at: row.get("created_at"),
                last_used_at: None,
                scopes: scopes.to_vec(),
            },
            secret,
        ))
    }

    /// The keys of a workspace, newest first. For those who manage it.
    pub async fn api_keys(&self, who: &Principal, workspace: i64) -> Result<Vec<ApiKey>, Error> {
        let mut conn = self.pool().acquire().await.map_err(internal)?;
        managed(&mut conn, who, workspace).await?;
        let rows = sqlx::query(
            "SELECT u.id, u.display_name, m.base_role, s.created_at, s.scopes, \
                    CASE WHEN s.last_seen_at > s.created_at THEN s.last_seen_at END AS last_used_at \
             FROM meta.session s JOIN meta.usr u ON u.id = s.user_id AND u.kind = 'api_key' AND u.state = 'active' \
             JOIN meta.membership m ON m.workspace_id = s.workspace_id AND m.user_id = u.id \
             WHERE s.kind = 'api_key' AND s.workspace_id = $1 ORDER BY s.created_at DESC, u.id",
        )
        .bind(workspace)
        .fetch_all(&mut *conn)
        .await
        .map_err(internal)?;
        Ok(rows
            .iter()
            .map(|row| ApiKey {
                id: row.get("id"),
                name: row.get("display_name"),
                base_role: row.get("base_role"),
                created_at: row.get("created_at"),
                last_used_at: row.get("last_used_at"),
                scopes: row.get("scopes"),
            })
            .collect())
    }

    /// Ends a key: its token is gone at once, its principal stays for the
    /// records it made, disabled and no member any more.
    pub async fn revoke_api_key(
        &self,
        who: &Principal,
        workspace: i64,
        key: Uuid,
    ) -> Result<(), Error> {
        let mut tx = self.pool().begin().await.map_err(internal)?;
        let standing = managed(&mut tx, who, workspace).await?;
        let ended = sqlx::query(
            "DELETE FROM meta.session s USING meta.usr u \
             WHERE s.user_id = u.id AND u.kind = 'api_key' AND s.kind = 'api_key' \
               AND s.workspace_id = $1 AND s.user_id = $2",
        )
        .bind(workspace)
        .bind(key)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        if ended.rows_affected() == 0 {
            return Err(Error::new(ErrorKind::NotFound, "api_key.not_found"));
        }
        sqlx::query("DELETE FROM meta.role_assignment WHERE workspace_id = $1 AND user_id = $2")
            .bind(workspace)
            .bind(key)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        sqlx::query("DELETE FROM meta.membership WHERE workspace_id = $1 AND user_id = $2")
            .bind(workspace)
            .bind(key)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        sqlx::query("UPDATE meta.usr SET state = 'disabled' WHERE id = $1 AND kind = 'api_key'")
            .bind(key)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        audit(
            &mut tx,
            who.user_id,
            standing.organization,
            Some(workspace),
            "api_key.revoked",
            json!({ "key": key.to_string() }),
        )
        .await?;
        tx.commit().await.map_err(internal)
    }

    /// Who a key is: its principal and the one workspace it is valid in.
    /// None for anything that is no key of an active principal — a
    /// browser session is not a key. Asking is limited per client like a
    /// login: a key is a secret someone could try to guess.
    pub async fn authenticate_key(
        &self,
        key: &str,
        client: Option<IpAddr>,
    ) -> Result<Option<(Principal, i64)>, Error> {
        Ok(self
            .authenticate_key_with_scopes(key, client)
            .await?
            .map(|(principal, workspace, _)| (principal, workspace)))
    }

    /// [`Auth::authenticate_key`] with the scopes of the key.
    pub async fn authenticate_key_with_scopes(
        &self,
        key: &str,
        client: Option<IpAddr>,
    ) -> Result<Option<(Principal, i64, Vec<String>)>, Error> {
        if key.is_empty() || key.len() > 200 {
            return Ok(None);
        }
        let row = sqlx::query(
            "WITH touched AS ( \
               UPDATE meta.session SET last_seen_at = now() \
               WHERE token_hash = $1 AND kind = 'api_key' AND last_seen_at < now() - interval '1 minute') \
             SELECT u.id, u.display_name, u.locale, u.time_zone, s.workspace_id, s.scopes \
             FROM meta.session s JOIN meta.usr u ON u.id = s.user_id AND u.state = 'active' \
             WHERE s.token_hash = $1 AND s.kind = 'api_key' AND s.workspace_id IS NOT NULL \
               AND s.expires_at > now() AND s.absolute_expires_at > now()",
        )
        .bind(token::hash(key))
        .fetch_optional(self.pool())
        .await
        .map_err(internal)?;
        let Some(row) = row else {
            // Only wrong keys count against the limit.
            self.limit("api-key", client)?;
            return Ok(None);
        };
        Ok(Some((
            Principal::of_key(
                row.get("id"),
                row.get("display_name"),
                row.get("locale"),
                row.get("time_zone"),
                key,
            ),
            row.get("workspace_id"),
            row.get("scopes"),
        )))
    }
}
