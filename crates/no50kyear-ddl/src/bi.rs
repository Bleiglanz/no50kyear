// SPDX-License-Identifier: MIT OR Apache-2.0

//! A read-only login to the database for one workspace, for BI tools and
//! `psql` (`FINAL-project.md` B14, PROGRESS Q9): the role
//! `<database>_ro_<workspace>` — `no50kyear_ro_4` in a database called
//! `no50kyear`. (Roles belong to the whole server, not to one database:
//! the name of the database keeps two installations on one server
//! apart.) It reads the readable views of the
//! workspace (`ws_<n>_v`) and, because those are read with the rights of
//! whoever asks, its tables — **every record and every field, past the
//! permission rules**: the role bypasses row-level security, and field
//! permissions are no business of the database. It can write nothing and
//! reads nothing outside the two schemas of its workspace.
//!
//! Made, given a new password and removed by an administrator of the
//! workspace. The password is made here and shown once; the database gets
//! its SCRAM verifier only, so the clear text is in no statement and no
//! log.
//!
//! The owner role makes the login, which it can only if it may create
//! roles (`CREATEROLE`). The bootstrap does not give it that: whoever
//! runs the installation decides whether the database is reached from
//! outside at all, and says so with one statement
//! (`ALTER ROLE no50kyear_owner CREATEROLE`).

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use hmac::{Hmac, KeyInit, Mac};
use no50kyear_auth::Principal;
use no50kyear_catalog::Db;
use no50kyear_core::error::{Error, ErrorKind};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgConnection;

use crate::structure::{audit, begin, for_apps};

fn internal(e: sqlx::Error) -> Error {
    Error::internal(e)
}

/// The name of the login of a workspace: as it is, and as a statement
/// writes it.
async fn role_name(conn: &mut PgConnection, workspace: i64) -> Result<(String, String), Error> {
    let (name, quoted, length): (String, String, i32) = sqlx::query_as(
        "SELECT r, format('%I', r), octet_length(r) \
         FROM (SELECT current_database() || '_ro_' || $1::text AS r) x",
    )
    .bind(workspace)
    .fetch_one(conn)
    .await
    .map_err(internal)?;
    // PostgreSQL would cut a longer name short, and two could become one.
    if length > 63 {
        return Err(Error::internal(std::io::Error::other(format!(
            "the name of the database is too long for the login {name:?}"
        ))));
    }
    Ok((name, quoted))
}

/// What an administrator is told about the login of a workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Access {
    /// The name of the login.
    pub role: String,
    /// Whether it is there.
    pub exists: bool,
    /// Whether this installation can make one: the owner role may create roles.
    pub possible: bool,
    /// The database and the schema of the readable views, to connect with.
    pub database: String,
    pub schema: String,
}

fn hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes a key of any length");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

/// What PostgreSQL keeps of a password (RFC 5803, SCRAM-SHA-256): the
/// salted password is PBKDF2 with HMAC-SHA-256, one block.
fn scram_verifier(password: &str, salt: &[u8], iterations: u32) -> String {
    let mut block = salt.to_vec();
    block.extend_from_slice(&1u32.to_be_bytes());
    let mut last = hmac(password.as_bytes(), &block);
    let mut salted = last.clone();
    for _ in 1..iterations {
        last = hmac(password.as_bytes(), &last);
        for (s, l) in salted.iter_mut().zip(&last) {
            *s ^= l;
        }
    }
    let stored = Sha256::digest(hmac(&salted, b"Client Key"));
    let server = hmac(&salted, b"Server Key");
    format!(
        "SCRAM-SHA-256${iterations}:{}${}:{}",
        STANDARD.encode(salt),
        STANDARD.encode(stored),
        STANDARD.encode(server)
    )
}

async fn exists(conn: &mut PgConnection, role: &str) -> Result<bool, Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT FROM pg_roles WHERE rolname = $1)")
        .bind(role)
        .fetch_one(conn)
        .await
        .map_err(internal)
}

async fn schema_of(conn: &mut PgConnection, workspace: i64) -> Result<String, Error> {
    sqlx::query_scalar("SELECT schema_name FROM meta.workspace WHERE id = $1")
        .bind(workspace)
        .fetch_one(conn)
        .await
        .map_err(internal)
}

/// What the login may do in the schemas of its workspace: read, also what
/// is made there later (views are made anew with every structure change).
/// `role` is quoted for a statement; `schema` is a name this crate made.
fn grants(role: &str, schema: &str) -> Vec<String> {
    vec![
        format!("GRANT USAGE ON SCHEMA {schema}, {schema}_v TO {role}"),
        format!("GRANT SELECT ON ALL TABLES IN SCHEMA {schema}, {schema}_v TO {role}"),
        format!(
            "ALTER DEFAULT PRIVILEGES IN SCHEMA {schema}, {schema}_v GRANT SELECT ON TABLES TO {role}"
        ),
    ]
}

async fn run(conn: &mut PgConnection, statements: Vec<String>) -> Result<(), Error> {
    for statement in statements {
        sqlx::query(sqlx::AssertSqlSafe(statement))
            .execute(&mut *conn)
            .await
            .map_err(internal)?;
    }
    Ok(())
}

/// What there is to say about the login of a workspace. For its administrators.
pub async fn access(db: &Db, who: &Principal, workspace: i64) -> Result<Access, Error> {
    let (mut tx, actor) = begin(db, who).await?;
    for_apps(&mut tx, &actor, workspace).await?;
    let (role, _) = role_name(&mut tx, workspace).await?;
    let (possible, database): (bool, String) = sqlx::query_as(
        "SELECT (SELECT rolcreaterole OR rolsuper FROM pg_roles WHERE rolname = current_user), \
                current_database()::text",
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    Ok(Access {
        exists: exists(&mut tx, &role).await?,
        schema: format!("{}_v", schema_of(&mut tx, workspace).await?),
        role,
        possible,
        database,
    })
}

/// Makes the login of a workspace, or gives the one there is a new
/// password. Returns the password, which is kept nowhere. For
/// administrators of the workspace; `bi_role.not_possible` if the owner
/// role may not create roles.
pub async fn make(db: &Db, who: &Principal, workspace: i64) -> Result<String, Error> {
    let (mut tx, actor) = begin(db, who).await?;
    let found = for_apps(&mut tx, &actor, workspace).await?;
    let possible: bool = sqlx::query_scalar(
        "SELECT rolcreaterole OR rolsuper FROM pg_roles WHERE rolname = current_user",
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if !possible {
        return Err(Error::new(ErrorKind::Conflict, "bi_role.not_possible"));
    }
    let (name, role) = role_name(&mut tx, workspace).await?;
    let schema = schema_of(&mut tx, workspace).await?;
    let mut random = [0u8; 40];
    rand::fill(&mut random);
    let password = URL_SAFE_NO_PAD.encode(&random[..24]);
    // Letters, digits and the signs of base64: nothing that ends a literal.
    let verifier = scram_verifier(&password, &random[24..], 4096);
    let again = exists(&mut tx, &name).await?;
    let mut statements = vec![if again {
        format!("ALTER ROLE {role} PASSWORD '{verifier}'")
    } else {
        format!(
            "CREATE ROLE {role} LOGIN BYPASSRLS NOINHERIT CONNECTION LIMIT 5 PASSWORD '{verifier}'"
        )
    }];
    // Whatever it is asked to do, it does in a transaction that cannot write.
    statements.push(format!(
        "ALTER ROLE {role} SET default_transaction_read_only = on"
    ));
    statements.extend(grants(&role, &schema));
    run(&mut tx, statements).await?;
    audit(
        &mut tx,
        &actor,
        Some(found.organization_id),
        Some(workspace),
        if again {
            "workspace.database_login_renewed"
        } else {
            "workspace.database_login_made"
        },
        json!({ "role": name }),
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(password)
}

/// Removes the login of a workspace. For administrators of the workspace.
pub async fn remove(db: &Db, who: &Principal, workspace: i64) -> Result<(), Error> {
    let (mut tx, actor) = begin(db, who).await?;
    let found = for_apps(&mut tx, &actor, workspace).await?;
    let (role, _) = role_name(&mut tx, workspace).await?;
    if !dropped(&mut tx, workspace).await? {
        return Ok(());
    }
    audit(
        &mut tx,
        &actor,
        Some(found.organization_id),
        Some(workspace),
        "workspace.database_login_removed",
        json!({ "role": role }),
    )
    .await?;
    tx.commit().await.map_err(internal)
}

/// Drops the login of a workspace with everything it was granted, if
/// there is one; says whether there was. Also for a workspace that goes.
pub(crate) async fn dropped(conn: &mut PgConnection, workspace: i64) -> Result<bool, Error> {
    let (name, role) = role_name(conn, workspace).await?;
    if !exists(conn, &name).await? {
        return Ok(false);
    }
    // Everything it was granted is taken back by the role that granted it
    // (`DROP OWNED BY` would need the rights of the login itself).
    let schema = schema_of(conn, workspace).await?;
    run(
        conn,
        vec![
            format!(
                "ALTER DEFAULT PRIVILEGES IN SCHEMA {schema}, {schema}_v REVOKE SELECT ON TABLES FROM {role}"
            ),
            format!("REVOKE ALL ON ALL TABLES IN SCHEMA {schema}, {schema}_v FROM {role}"),
            format!("REVOKE ALL ON SCHEMA {schema}, {schema}_v FROM {role}"),
            format!("DROP ROLE {role}"),
        ],
    )
    .await?;
    Ok(true)
}

/// Grants the login of a workspace, if there is one, what it reads —
/// after the schemas of the workspace were made anew (a restore that
/// replaces what the workspace holds).
pub(crate) async fn regrant(
    conn: &mut PgConnection,
    workspace: i64,
    schema: &str,
) -> Result<(), Error> {
    let (name, role) = role_name(conn, workspace).await?;
    if exists(conn, &name).await? {
        run(conn, grants(&role, schema)).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_verifier_has_the_form_postgresql_keeps() {
        let verifier = scram_verifier("pencil", b"0123456789abcdef", 4096);
        let (head, keys) = verifier.rsplit_once('$').unwrap();
        assert_eq!(head, "SCRAM-SHA-256$4096:MDEyMzQ1Njc4OWFiY2RlZg==");
        let (stored, server) = keys.split_once(':').unwrap();
        assert_eq!(STANDARD.decode(stored).unwrap().len(), 32);
        assert_eq!(STANDARD.decode(server).unwrap().len(), 32);
        // The same password and salt give the same keys; another password does not.
        assert_eq!(
            verifier,
            scram_verifier("pencil", b"0123456789abcdef", 4096)
        );
        assert_ne!(
            verifier,
            scram_verifier("Pencil", b"0123456789abcdef", 4096)
        );
        assert!(!verifier.contains('\''));
    }
}
