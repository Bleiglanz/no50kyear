// SPDX-License-Identifier: MIT OR Apache-2.0

//! Database harness for tests: a fresh database per test, cloned from a
//! template that has the migrations applied.
//!
//! Needs `DATABASE_URL` pointing to a PostgreSQL 18 superuser (see CLAUDE.md).
//! The three roles are created if the server does not have them; their
//! passwords come from `NO50KYEAR_TEST_OWNER_PASSWORD`, `…_APP_…`, `…_AUTH_…`
//! (defaults: `owner`, `app`, `auth`, as in the development container).

use crate::db::Db;
use crate::migrate::{self, MIGRATIONS};
use no50kyear_core::config::{self, Database, Source};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{ConnectOptions, Connection, Executor, PgConnection};
use std::collections::HashMap;
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

const LOCK: i64 = 0x6e6f35306b5f7465; // "no50k_te"

pub struct TestDb {
    pub name: String,
    pub cfg: Database,
    pub db: Db,
    admin: PgConnectOptions,
}

struct Env(HashMap<&'static str, String>);

impl Source for Env {
    fn var(&self, name: &str) -> Option<String> {
        self.0.get(name).cloned()
    }
    fn read_file(&self, _path: &str) -> Result<String, String> {
        Err("no files in tests".into())
    }
}

fn admin_options() -> PgConnectOptions {
    let url = std::env::var("DATABASE_URL").expect(
        "DATABASE_URL must point to a PostgreSQL 18 superuser; tests run against a real database",
    );
    PgConnectOptions::from_str(&url).expect("DATABASE_URL is not a PostgreSQL URL")
}

fn password(role: &str) -> String {
    std::env::var(format!("NO50KYEAR_TEST_{}_PASSWORD", role.to_uppercase()))
        .unwrap_or_else(|_| role.to_string())
}

fn config_for(admin: &PgConnectOptions, database: &str) -> Database {
    let env = Env(HashMap::from([
        ("NO50KYEAR_DB_HOST", admin.get_host().to_string()),
        ("NO50KYEAR_DB_PORT", admin.get_port().to_string()),
        ("NO50KYEAR_DB_NAME", database.to_string()),
        ("NO50KYEAR_DB_OWNER_PASSWORD", password("owner")),
        ("NO50KYEAR_DB_APP_PASSWORD", password("app")),
        ("NO50KYEAR_DB_AUTH_PASSWORD", password("auth")),
    ]));
    config::load(None, &env)
        .expect("test configuration")
        .database
        .expect("database section")
}

async fn exec(conn: &mut PgConnection, sql: String) {
    conn.execute(sqlx::raw_sql(sqlx::AssertSqlSafe(sql.clone())))
        .await
        .unwrap_or_else(|e| panic!("{e}: {sql}"));
}

async fn create_database(conn: &mut PgConnection, name: &str, template: Option<&str>) {
    let from = template
        .map(|t| format!(" TEMPLATE {t}"))
        .unwrap_or_default();
    exec(
        conn,
        format!("CREATE DATABASE {name} OWNER no50kyear_owner{from}"),
    )
    .await;
    exec(
        conn,
        format!("REVOKE TEMPORARY ON DATABASE {name} FROM PUBLIC"),
    )
    .await;
}

impl TestDb {
    /// A database with roles and privileges as `no50kyear init` leaves them, and no schema.
    pub async fn empty() -> TestDb {
        Self::create(false).await
    }

    /// A database with all migrations applied.
    pub async fn migrated() -> TestDb {
        Self::create(true).await
    }

    async fn create(migrated: bool) -> TestDb {
        let admin = admin_options();
        let mut conn = admin
            .connect()
            .await
            .expect("cannot connect with DATABASE_URL");
        let epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_secs();
        let name = format!("no50kyear_t_{epoch}_{}", uuid::Uuid::now_v7().simple());

        sqlx::query("SELECT pg_advisory_lock($1)")
            .bind(LOCK)
            .execute(&mut conn)
            .await
            .expect("lock");
        for (role, attrs) in [
            ("owner", "LOGIN BYPASSRLS"),
            ("app", "LOGIN"),
            ("auth", "LOGIN"),
        ] {
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS (SELECT FROM pg_roles WHERE rolname = $1)")
                    .bind(format!("no50kyear_{role}"))
                    .fetch_one(&mut conn)
                    .await
                    .expect("pg_roles");
            if !exists {
                let stmt: String = sqlx::query_scalar(
                    "SELECT format('CREATE ROLE %I %s PASSWORD %L', $1, $2, $3)",
                )
                .bind(format!("no50kyear_{role}"))
                .bind(attrs)
                .bind(password(role))
                .fetch_one(&mut conn)
                .await
                .expect("format");
                exec(&mut conn, stmt).await;
            }
        }
        sweep(&mut conn, epoch).await;
        let template = if migrated {
            Some(template(&admin, &mut conn).await)
        } else {
            None
        };
        create_database(&mut conn, &name, template.as_deref()).await;
        sqlx::query("SELECT pg_advisory_unlock($1)")
            .bind(LOCK)
            .execute(&mut conn)
            .await
            .expect("unlock");
        conn.close().await.ok();

        let cfg = config_for(&admin, &name);
        let db = Db::connect(&cfg)
            .await
            .expect("cannot connect as no50kyear_app; check NO50KYEAR_TEST_APP_PASSWORD");
        TestDb {
            name,
            cfg,
            db,
            admin,
        }
    }

    /// `NO50KYEAR_*` variables that make the binary use this database.
    pub fn env(&self) -> Vec<(&'static str, String)> {
        vec![
            ("NO50KYEAR_DB_HOST", self.cfg.host.clone()),
            ("NO50KYEAR_DB_PORT", self.cfg.port.to_string()),
            ("NO50KYEAR_DB_NAME", self.cfg.name.clone()),
            (
                "NO50KYEAR_DB_OWNER_PASSWORD",
                self.cfg.owner_password.expose().to_string(),
            ),
            (
                "NO50KYEAR_DB_APP_PASSWORD",
                self.cfg.app_password.expose().to_string(),
            ),
            (
                "NO50KYEAR_DB_AUTH_PASSWORD",
                self.cfg.auth_password.expose().to_string(),
            ),
        ]
    }

    /// Runs SQL as the superuser of `DATABASE_URL` in this test database:
    /// for what no role of the application may do (changing statistics, …).
    pub async fn superuser_sql(&self, sql: &str) {
        let mut conn = self
            .admin
            .clone()
            .database(&self.name)
            .connect()
            .await
            .expect("cannot connect with DATABASE_URL");
        conn.execute(sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string())))
            .await
            .unwrap_or_else(|e| panic!("{e}: {sql}"));
    }

    /// Runs SQL as `no50kyear_owner` (several statements allowed).
    pub async fn owner_sql(&self, sql: &str) {
        self.db
            .owner()
            .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string())))
            .await
            .unwrap_or_else(|e| panic!("{e}: {sql}"));
    }

    /// A count read as `no50kyear_owner`.
    pub async fn count(&self, sql: &str) -> i64 {
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_string()))
            .fetch_one(self.db.owner())
            .await
            .unwrap_or_else(|e| panic!("{e}: {sql}"))
    }

    /// Loads the sample catalog [`INVENTORY`].
    pub async fn with_inventory(self) -> TestDb {
        self.owner_sql(INVENTORY).await;
        self
    }
}

/// One text value read as `no50kyear_owner`.
pub async fn scalar_text(t: &TestDb, sql: &str) -> String {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_string()))
        .fetch_one(t.db.owner())
        .await
        .unwrap_or_else(|e| panic!("{e}: {sql}"))
}

/// The template for this set of migrations; built once per server.
async fn template(admin: &PgConnectOptions, conn: &mut PgConnection) -> String {
    // What a superuser does for an installation (ADR 5 §3), then the migrations.
    // The name of the template follows both, so a change of either builds a new one.
    const PREPARE: &str = "CREATE EXTENSION IF NOT EXISTS pg_trgm; CREATE EXTENSION IF NOT EXISTS btree_gist; \
                           REVOKE CREATE ON SCHEMA public FROM PUBLIC";
    let all: String = std::iter::once(PREPARE)
        .chain(MIGRATIONS.iter().map(|m| m.sql))
        .collect();
    let hash: String =
        sqlx::query_scalar("SELECT left(encode(sha256(convert_to($1, 'UTF8')), 'hex'), 12)")
            .bind(all)
            .fetch_one(&mut *conn)
            .await
            .expect("hash");
    let name = format!("no50kyear_tpl_{hash}");
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT FROM pg_database WHERE datname = $1)")
            .bind(&name)
            .fetch_one(&mut *conn)
            .await
            .expect("pg_database");
    if !exists {
        // Built under another name and renamed when complete, so a half-built template is never used.
        let building = format!("{name}_building");
        exec(
            conn,
            format!("DROP DATABASE IF EXISTS {building} WITH (FORCE)"),
        )
        .await;
        create_database(conn, &building, None).await;
        let mut inside = admin
            .clone()
            .database(&building)
            .connect()
            .await
            .expect("cannot connect to the new template");
        inside
            .execute(sqlx::raw_sql(PREPARE))
            .await
            .expect("extensions pg_trgm and btree_gist must be installable");
        inside.close().await.expect("close");
        let cfg = config_for(admin, &building);
        let owner = PgPoolOptions::new()
            .max_connections(1)
            .connect_with(crate::db::options(
                &cfg,
                "no50kyear_owner",
                cfg.owner_password.expose(),
            ))
            .await
            .expect("cannot connect as no50kyear_owner; check NO50KYEAR_TEST_OWNER_PASSWORD");
        migrate::run(&owner, MIGRATIONS).await.expect("migrations");
        owner.close().await;
        exec(conn, format!("ALTER DATABASE {building} RENAME TO {name}")).await;
    }
    name
}

/// Drops test databases that a crashed run left behind more than an hour ago.
async fn sweep(conn: &mut PgConnection, now: u64) {
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT datname FROM pg_database WHERE datname LIKE 'no50kyear\\_t\\_%'",
    )
    .fetch_all(&mut *conn)
    .await
    .expect("list");
    for name in names {
        let created = name.split('_').nth(2).and_then(|s| s.parse::<u64>().ok());
        if created.is_some_and(|c| c + 3600 < now) {
            let _ = conn
                .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
                    "DROP DATABASE IF EXISTS {name} WITH (FORCE)"
                ))))
                .await;
        }
    }
    // The read-only logins tests made for workspaces of databases that are gone
    // (`<database>_ro_<workspace>`, `no50kyear-ddl::bi`).
    let logins: Vec<String> = sqlx::query_scalar(
        "SELECT format('%I', r.rolname) FROM pg_roles r \
         WHERE r.rolname ~ '^no50kyear_t_[0-9]+_[0-9a-f]+_ro_[0-9]+$' \
           AND NOT EXISTS (SELECT FROM pg_database d WHERE r.rolname LIKE d.datname || '\\_ro\\_%')",
    )
    .fetch_all(&mut *conn)
    .await
    .expect("list of logins");
    for login in logins {
        let _ = conn
            .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
                "DROP ROLE IF EXISTS {login}"
            ))))
            .await;
    }
}

impl Drop for TestDb {
    fn drop(&mut self) {
        let (admin, name) = (self.admin.clone(), self.name.clone());
        // Drop cannot await; a short-lived runtime on its own thread does the cleanup.
        let _ = std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            runtime.block_on(async {
                if let Ok(mut conn) = admin.connect().await {
                    let _ = conn
                        .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
                            "DROP DATABASE IF EXISTS {name} WITH (FORCE)"
                        ))))
                        .await;
                }
            });
        })
        .join();
    }
}

/// Users of the sample data and the tokens of their sessions.
pub mod who {
    /// Admin of workspace 1, editor of workspace 2.
    pub const ALICE: &str = "tok-alice";
    /// Viewer of workspace 1 with the custom role `r1`.
    pub const BOB: &str = "tok-bob";
    /// Admin of workspace 3, which belongs to another organization.
    pub const CAROL: &str = "tok-carol";
    /// Disabled user, admin of workspace 1 on paper.
    pub const DAVE: &str = "tok-dave";
    /// API key bound to workspace 1, editor.
    pub const KEY: &str = "tok-key";
    /// Alice's session, idle-expired.
    pub const EXPIRED: &str = "tok-idle";
}

/// Two organizations, three workspaces, part of the Inventory app in workspace 1:
/// items (name, stock, status, category → categories, suppliers ↔ suppliers).
pub const INVENTORY: &str = r#"
INSERT INTO meta.organization (name) VALUES ('Acme'), ('Other');
INSERT INTO meta.usr (id, kind, email, display_name, time_zone, state) VALUES
  ('00000000-0000-7000-8000-00000000000a', 'person', 'alice@example.org', 'Alice', 'Europe/Berlin', 'active'),
  ('00000000-0000-7000-8000-00000000000b', 'person', 'bob@example.org',   'Bob',   'UTC', 'active'),
  ('00000000-0000-7000-8000-00000000000c', 'person', 'carol@example.org', 'Carol', 'America/New_York', 'active'),
  ('00000000-0000-7000-8000-00000000000d', 'person', 'dave@example.org',  'Dave',  'UTC', 'disabled'),
  ('00000000-0000-7000-8000-0000000000e1', 'api_key', NULL, 'Import key', 'UTC', 'active');
INSERT INTO meta.workspace (organization_id, name, internal_name, schema_name, settings) VALUES
  (1, 'Inventory', 'inventory', 'ws_1', '{"v": 1, "main_locale": "de"}'),
  (1, 'Sandbox', 'sandbox', 'ws_2', '{"v": 1}'),
  (2, 'Other', 'other', 'ws_3', '{"v": 1}');
INSERT INTO meta.role (organization_id, name) VALUES (1, 'Warehouse');
INSERT INTO meta.membership VALUES
  (1, '00000000-0000-7000-8000-00000000000a', 'admin'), (2, '00000000-0000-7000-8000-00000000000a', 'editor'),
  (1, '00000000-0000-7000-8000-00000000000b', 'viewer'), (3, '00000000-0000-7000-8000-00000000000c', 'admin'),
  (1, '00000000-0000-7000-8000-00000000000d', 'admin'), (1, '00000000-0000-7000-8000-0000000000e1', 'editor');
INSERT INTO meta.role_assignment VALUES (1, '00000000-0000-7000-8000-00000000000b', 1);
INSERT INTO meta.session (token_hash, user_id, kind, workspace_id, expires_at) VALUES
  (sha256('tok-alice'), '00000000-0000-7000-8000-00000000000a', 'browser', NULL, now() + interval '1 hour'),
  (sha256('tok-bob'),   '00000000-0000-7000-8000-00000000000b', 'browser', NULL, now() + interval '1 hour'),
  (sha256('tok-carol'), '00000000-0000-7000-8000-00000000000c', 'browser', NULL, now() + interval '1 hour'),
  (sha256('tok-dave'),  '00000000-0000-7000-8000-00000000000d', 'browser', NULL, now() + interval '1 hour'),
  (sha256('tok-key'),   '00000000-0000-7000-8000-0000000000e1', 'api_key', 1,    'infinity'),
  (sha256('tok-idle'),  '00000000-0000-7000-8000-00000000000a', 'browser', NULL, now() - interval '1 minute');

INSERT INTO meta.app (workspace_id, name, internal_name, position) VALUES (1, 'Lager', 'inventory', 1), (3, 'Other app', 'other', 1);
INSERT INTO meta.tbl (workspace_id, app_id, name, internal_name, physical_name, position) VALUES
  (1, 1, 'Artikel', 'items', 't_1', 1), (1, 1, 'Kategorien', 'categories', 't_2', 2),
  (1, 1, 'Lieferanten', 'suppliers', 't_3', 3), (3, 2, 'Things', 'things', 't_1', 1);
INSERT INTO meta.relation (workspace_id, kind, on_delete, junction_name) VALUES
  (1, 'one', 'restrict', NULL), (1, 'many_to_many', 'cascade', 't_9');
INSERT INTO meta.field (workspace_id, tbl_id, name, internal_name, physical_column, type, position, required, searchable,
                        relation_id, relation_side, target_tbl_id) VALUES
  (1, 1, 'Name', 'name', 'f_10', 'text', 1, true, true, NULL, NULL, NULL),
  (1, 1, 'Bestand', 'stock', 'f_11', 'number', 2, false, false, NULL, NULL, NULL),
  (1, 1, 'Status', 'status', 'f_12', 'choice', 3, false, false, NULL, NULL, NULL),
  (1, 1, 'Kategorie', 'category', 'f_13', 'link_one', 4, false, false, 1, 'a', 2),
  (1, 2, 'Artikel', 'items', NULL, 'link_many', 2, false, false, 1, 'b', 1),
  (1, 2, 'Name', 'name', 'f_20', 'text', 1, true, true, NULL, NULL, NULL),
  (1, 1, 'Lieferanten', 'suppliers', NULL, 'link_many', 5, false, false, 2, 'a', 3),
  (1, 3, 'Artikel', 'items', NULL, 'link_many', 2, false, false, 2, 'b', 1),
  (1, 3, 'Name', 'name', 'f_30', 'text', 1, true, true, NULL, NULL, NULL),
  (3, 4, 'Name', 'name', 'f_10', 'text', 1, false, false, NULL, NULL, NULL);
UPDATE meta.tbl SET display_field_id = 1 WHERE id = 1;
INSERT INTO meta.choice_option (workspace_id, field_id, label, color, position) VALUES
  (1, 3, 'aktiv', '#2a9d8f', 1), (1, 3, 'gesperrt', '#e76f51', 2), (1, 3, 'ausgelaufen', NULL, 3);
INSERT INTO meta.translation VALUES (1, 'choice_option', 1, 'en', 'active'), (1, 'tbl', 1, 'en', 'Items');
INSERT INTO meta.permission_rule (workspace_id, tbl_id, action, roles, condition) VALUES
  (1, 1, 'read', '{editor,viewer,r1}',
   '{"v": 1, "expr": {"op": "ne", "left": {"op": "field", "name": "status"}, "right": {"op": "lit", "type": "choice", "value": 2}}}'),
  (1, 1, 'edit', '{editor}', NULL);
INSERT INTO meta.view (workspace_id, tbl_id, name, internal_name, is_default, def) VALUES
  (1, 1, 'Alle', 'all', true, '{"v": 1, "columns": ["name", "stock", "status"]}'),
  (3, 4, 'All', 'all', true, '{"v": 1, "columns": ["name"]}');
"#;
