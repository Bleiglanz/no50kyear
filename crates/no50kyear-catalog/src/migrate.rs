// SPDX-License-Identifier: MIT OR Apache-2.0

//! Migrations of the `meta` schema. The SQL files are embedded; each is
//! applied once, in its own transaction, as `no50kyear_owner`, and recorded with
//! its checksum in `meta.schema_migration`.

use sqlx::{Connection, Executor, PgConnection, PgPool, Row};
use std::fmt;

pub struct Migration {
    pub version: i32,
    pub name: &'static str,
    pub sql: &'static str,
}

/// Every migration of this release, in order.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "meta_v1",
        sql: include_str!("../../../migrations/0001_meta_v1.sql"),
    },
    Migration {
        version: 2,
        name: "jobs",
        sql: include_str!("../../../migrations/0002_jobs.sql"),
    },
    Migration {
        version: 3,
        name: "history",
        sql: include_str!("../../../migrations/0003_history.sql"),
    },
    Migration {
        version: 4,
        name: "history_ignore",
        sql: include_str!("../../../migrations/0004_history_ignore.sql"),
    },
    Migration {
        version: 5,
        name: "definitions",
        sql: include_str!("../../../migrations/0005_definitions.sql"),
    },
    Migration {
        version: 6,
        name: "document_thumbnail",
        sql: include_str!("../../../migrations/0006_document_thumbnail.sql"),
    },
    Migration {
        version: 7,
        name: "search_text",
        sql: include_str!("../../../migrations/0007_search_text.sql"),
    },
    Migration {
        version: 8,
        name: "import_rows",
        sql: include_str!("../../../migrations/0008_import_rows.sql"),
    },
    Migration {
        version: 9,
        name: "column_constraints",
        sql: include_str!("../../../migrations/0009_column_constraints.sql"),
    },
    Migration {
        version: 10,
        name: "linking_count",
        sql: include_str!("../../../migrations/0010_linking_count.sql"),
    },
    Migration {
        version: 11,
        name: "record_events",
        sql: include_str!("../../../migrations/0011_record_events.sql"),
    },
    Migration {
        version: 12,
        name: "card_position",
        sql: include_str!("../../../migrations/0012_card_position.sql"),
    },
    Migration {
        version: 13,
        name: "location",
        sql: include_str!("../../../migrations/0013_location.sql"),
    },
    Migration {
        version: 14,
        name: "print_layout",
        sql: include_str!("../../../migrations/0014_print_layout.sql"),
    },
    Migration {
        version: 15,
        name: "account_security",
        sql: include_str!("../../../migrations/0015_account_security.sql"),
    },
    Migration {
        version: 16,
        name: "field_types",
        sql: include_str!("../../../migrations/0016_field_types.sql"),
    },
    Migration {
        version: 17,
        name: "view_kinds",
        sql: include_str!("../../../migrations/0017_view_kinds.sql"),
    },
    Migration {
        version: 18,
        name: "scripts",
        sql: include_str!("../../../migrations/0018_scripts.sql"),
    },
    Migration {
        version: 19,
        name: "pages",
        sql: include_str!("../../../migrations/0019_pages.sql"),
    },
    Migration {
        version: 20,
        name: "collaboration",
        sql: include_str!("../../../migrations/0020_collaboration.sql"),
    },
    Migration {
        version: 21,
        name: "public_links",
        sql: include_str!("../../../migrations/0021_public_links.sql"),
    },
    Migration {
        version: 22,
        name: "automations",
        sql: include_str!("../../../migrations/0022_automations.sql"),
    },
    Migration {
        version: 23,
        name: "automation_principal",
        sql: include_str!("../../../migrations/0023_automation_principal.sql"),
    },
    Migration {
        version: 24,
        name: "automation_runs",
        sql: include_str!("../../../migrations/0024_automation_runs.sql"),
    },
    Migration {
        version: 25,
        name: "member_addresses",
        sql: include_str!("../../../migrations/0025_member_addresses.sql"),
    },
    Migration {
        version: 26,
        name: "scheduled_automations",
        sql: include_str!("../../../migrations/0026_scheduled_automations.sql"),
    },
    Migration {
        version: 27,
        name: "webhooks",
        sql: include_str!("../../../migrations/0027_webhooks.sql"),
    },
    Migration {
        version: 28,
        name: "inbound_hooks",
        sql: include_str!("../../../migrations/0028_inbound_hooks.sql"),
    },
    Migration {
        version: 29,
        name: "key_scopes",
        sql: include_str!("../../../migrations/0029_key_scopes.sql"),
    },
    Migration {
        version: 30,
        name: "server_scripts",
        sql: include_str!("../../../migrations/0030_server_scripts.sql"),
    },
    Migration {
        version: 31,
        name: "gantt_view",
        sql: include_str!("../../../migrations/0031_gantt_view.sql"),
    },
    Migration {
        version: 32,
        name: "map_view",
        sql: include_str!("../../../migrations/0032_map_view.sql"),
    },
    Migration {
        version: 33,
        name: "custom_components",
        sql: include_str!("../../../migrations/0033_custom_components.sql"),
    },
    Migration {
        version: 34,
        name: "documents_area",
        sql: include_str!("../../../migrations/0034_documents_area.sql"),
    },
    Migration {
        version: 35,
        name: "templates",
        sql: include_str!("../../../migrations/0035_templates.sql"),
    },
    Migration {
        version: 36,
        name: "branding",
        sql: include_str!("../../../migrations/0036_branding.sql"),
    },
    Migration {
        version: 37,
        name: "connections",
        sql: include_str!("../../../migrations/0037_connections.sql"),
    },
    Migration {
        version: 38,
        name: "connection_log",
        sql: include_str!("../../../migrations/0038_connection_log.sql"),
    },
    Migration {
        version: 39,
        name: "synced_tables",
        sql: include_str!("../../../migrations/0039_synced_tables.sql"),
    },
    Migration {
        version: 40,
        name: "sync_both_ways",
        sql: include_str!("../../../migrations/0040_sync_both_ways.sql"),
    },
    Migration {
        version: 41,
        name: "single_sign_on",
        sql: include_str!("../../../migrations/0041_single_sign_on.sql"),
    },
    Migration {
        version: 42,
        name: "search_ids",
        sql: include_str!("../../../migrations/0042_search_ids.sql"),
    },
    Migration {
        version: 43,
        name: "ctx_memberships",
        sql: include_str!("../../../migrations/0043_ctx_memberships.sql"),
    },
    Migration {
        version: 44,
        name: "ai",
        sql: include_str!("../../../migrations/0044_ai.sql"),
    },
    Migration {
        version: 45,
        name: "option_icon",
        sql: include_str!("../../../migrations/0045_option_icon.sql"),
    },
    Migration {
        version: 46,
        name: "navigation_and_switches",
        sql: include_str!("../../../migrations/0046_navigation_and_switches.sql"),
    },
    Migration {
        version: 47,
        name: "sync_deletions",
        sql: include_str!("../../../migrations/0047_sync_deletions.sql"),
    },
];

/// Serialises migration runs of processes that start together.
const LOCK: i64 = 0x6e6f35306b5f6d67; // "no50k_mg"

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// Versions recorded in the database.
    pub applied: Vec<i32>,
    /// Versions this release has and the database lacks.
    pub pending: Vec<i32>,
}

impl Status {
    pub fn up_to_date(&self) -> bool {
        self.pending.is_empty()
    }
}

#[derive(Debug)]
pub enum MigrateError {
    /// The database was migrated by a newer release.
    Newer {
        database: i32,
        known: i32,
    },
    /// An applied migration is not the one this release contains.
    Changed {
        version: i32,
    },
    /// The database skipped a version this release has.
    Gap {
        missing: i32,
        applied: i32,
    },
    Failed {
        version: i32,
        name: &'static str,
        source: sqlx::Error,
    },
    Database(sqlx::Error),
}

impl fmt::Display for MigrateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MigrateError::Newer { database, known } => write!(
                f,
                "the database is at migration {database}, this release knows only up to {known}; use the newer release"
            ),
            MigrateError::Changed { version } => write!(
                f,
                "migration {version} in the database differs from the one in this release (checksum mismatch)"
            ),
            MigrateError::Gap { missing, applied } => {
                write!(
                    f,
                    "migration {missing} is missing in the database although {applied} is applied"
                )
            }
            MigrateError::Failed {
                version,
                name,
                source,
            } => write!(f, "migration {version} ({name}) failed: {source}"),
            MigrateError::Database(e) => write!(f, "database error: {e}"),
        }
    }
}

impl std::error::Error for MigrateError {}

impl From<sqlx::Error> for MigrateError {
    fn from(e: sqlx::Error) -> Self {
        MigrateError::Database(e)
    }
}

/// Compares the database with a set of migrations. Works for every role that
/// may read `meta.schema_migration`, and on a database without the schema.
pub async fn status(conn: &mut PgConnection, set: &[Migration]) -> Result<Status, MigrateError> {
    let known = set.last().map_or(0, |m| m.version);
    let exists: bool =
        sqlx::query_scalar("SELECT to_regclass('meta.schema_migration') IS NOT NULL")
            .fetch_one(&mut *conn)
            .await?;
    let mut applied = Vec::new();
    if exists {
        // The checksum is compared in the database, which also computed it.
        let rows = sqlx::query(
            "SELECT m.version, m.checksum = sha256(convert_to(k.sql, 'UTF8')) AS same \
             FROM meta.schema_migration m LEFT JOIN unnest($1::int4[], $2::text[]) AS k(version, sql) USING (version) \
             ORDER BY m.version",
        )
        .bind(set.iter().map(|m| m.version).collect::<Vec<_>>())
        .bind(set.iter().map(|m| m.sql.to_string()).collect::<Vec<_>>())
        .fetch_all(&mut *conn)
        .await?;
        for row in rows {
            let version: i32 = row.get("version");
            match row.get::<Option<bool>, _>("same") {
                None => {
                    return Err(MigrateError::Newer {
                        database: version,
                        known,
                    });
                }
                Some(false) => return Err(MigrateError::Changed { version }),
                Some(true) => applied.push(version),
            }
        }
    }
    let last = applied.last().copied().unwrap_or(0);
    let pending: Vec<i32> = set
        .iter()
        .map(|m| m.version)
        .filter(|v| !applied.contains(v))
        .collect();
    if let Some(missing) = pending.iter().find(|v| **v < last) {
        return Err(MigrateError::Gap {
            missing: *missing,
            applied: last,
        });
    }
    Ok(Status { applied, pending })
}

/// Applies what is pending and returns the versions it applied. Safe to call
/// from several processes at once: one applies, the others find nothing to do.
pub async fn run(owner: &PgPool, set: &[Migration]) -> Result<Vec<i32>, MigrateError> {
    let mut conn = owner.acquire().await?;
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(LOCK)
        .execute(&mut *conn)
        .await?;
    let result = apply(&mut conn, set).await;
    // Also after a failure, so that the connection goes back to the pool clean.
    let unlocked = sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(LOCK)
        .execute(&mut *conn)
        .await;
    let done = result?;
    unlocked?;
    Ok(done)
}

async fn apply(conn: &mut PgConnection, set: &[Migration]) -> Result<Vec<i32>, MigrateError> {
    let pending = status(conn, set).await?.pending;
    let mut done = Vec::new();
    for m in set.iter().filter(|m| pending.contains(&m.version)) {
        let failed = |source| MigrateError::Failed {
            version: m.version,
            name: m.name,
            source,
        };
        let mut tx = conn.begin().await?;
        tx.execute(sqlx::raw_sql(sqlx::AssertSqlSafe(m.sql)))
            .await
            .map_err(failed)?;
        sqlx::query(
            "INSERT INTO meta.schema_migration (version, name, checksum) VALUES ($1, $2, sha256(convert_to($3, 'UTF8')))",
        )
        .bind(m.version)
        .bind(m.name)
        .bind(m.sql)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        tracing::info!(version = m.version, name = m.name, "migration applied");
        done.push(m.version);
    }
    Ok(done)
}
