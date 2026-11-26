//! Spike S1: catalog change -> DDL, applied together with the catalog rows in
//! one transaction. Throwaway code.

use anyhow::{Result, anyhow, bail};
use serde_json::Value;
use sqlx::{PgConnection, PgPool, Row};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Text,
    Number,
    Bool,
    Date,
    Link,
}

impl Kind {
    pub fn sql(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Number => "numeric",
            Kind::Bool => "boolean",
            Kind::Date => "date",
            Kind::Link => "bigint",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Number => "number",
            Kind::Bool => "bool",
            Kind::Date => "date",
            Kind::Link => "link",
        }
    }
    pub fn parse(s: &str) -> Kind {
        match s {
            "text" => Kind::Text,
            "number" => Kind::Number,
            "bool" => Kind::Bool,
            "date" => Kind::Date,
            _ => Kind::Link,
        }
    }
}

#[derive(Clone, Debug)]
pub struct FieldSpec {
    pub name: String,
    pub kind: Kind,
    pub required: bool,
    pub default_sql: Option<String>,
    pub searchable: bool,
    pub target: Option<i64>,
}

impl FieldSpec {
    pub fn new(name: &str, kind: Kind) -> Self {
        FieldSpec {
            name: name.into(),
            kind,
            required: false,
            default_sql: None,
            searchable: false,
            target: None,
        }
    }
    pub fn link(name: &str, target: i64) -> Self {
        let mut f = Self::new(name, Kind::Link);
        f.target = Some(target);
        f
    }
    pub fn searchable(mut self) -> Self {
        self.searchable = true;
        self
    }
    pub fn required(mut self) -> Self {
        self.required = true;
        self
    }
    pub fn default(mut self, sql: &str) -> Self {
        self.default_sql = Some(sql.into());
        self
    }
}

#[derive(Clone, Debug)]
pub enum Change {
    CreateTable {
        name: String,
        fields: Vec<FieldSpec>,
    },
    AddField {
        tbl: i64,
        spec: FieldSpec,
    },
    SetRequiredDirect {
        field: i64,
    },
    SetRequiredStaged {
        field: i64,
    },
    DropRequired {
        field: i64,
    },
    ChangeTypeDirect {
        field: i64,
        to: Kind,
    },
    /// Expand: new column + sync trigger. The new column name is returned in `Outcome::notes`.
    BeginRetype {
        field: i64,
        to: Kind,
    },
    /// Contract: catalog points at the new column, old column goes to trash.
    FinishRetype {
        field: i64,
        to: Kind,
        new_col: String,
    },
    TrashField {
        field: i64,
    },
    PurgeField {
        field: i64,
    },
    AddIndex {
        field: i64,
    },
    AddUnique {
        field: i64,
    },
    /// Marks a field searchable and rewrites the generated `search` column.
    SetSearchable {
        field: i64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Class {
    Instant,
    Scan,
    Rewrite,
    Destructive,
}

#[derive(Clone, Copy, Debug)]
pub enum FailMode {
    Error,
    KillConnection,
}

#[derive(Clone, Debug)]
pub struct Opts {
    pub lock_timeout_ms: u64,
    pub max_attempts: u32,
    pub backoff_ms: u64,
    pub fail_after: Option<(usize, FailMode)>,
    pub dry_run: bool,
    pub actor: String,
}

impl Default for Opts {
    fn default() -> Self {
        Opts {
            lock_timeout_ms: 2000,
            max_attempts: 20,
            backoff_ms: 250,
            fail_after: None,
            dry_run: false,
            actor: "spike".into(),
        }
    }
}

/// Follow-up work that cannot run inside the transaction.
#[derive(Clone, Debug, Default)]
pub struct PostOp {
    pub sqls: Vec<String>,
    pub on_ok: Vec<String>,
    pub on_fail: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub attempts: u32,
    pub tx_ms: f64,
    pub post_ms: f64,
    pub steps: Vec<(String, Class)>,
    pub post: Vec<PostOp>,
    pub post_errors: Vec<String>,
    /// Ids of created tables / fields, in creation order.
    pub created: Vec<i64>,
    pub notes: Vec<String>,
    pub migration_id: i64,
}

pub async fn x(conn: &mut PgConnection, sql: &str) -> Result<()> {
    sqlx::raw_sql(crate::q(sql))
        .execute(&mut *conn)
        .await
        .map_err(|e| anyhow!(e).context(sql.to_string()))?;
    Ok(())
}

pub fn is_lock_timeout(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<sqlx::Error>()
            .and_then(|e| e.as_database_error())
            .and_then(|d| d.code().map(|c| c == "55P03"))
            .unwrap_or(false)
    })
}

pub fn policy_sql(ws: i64, table: &str) -> String {
    format!(
        "CREATE POLICY p_base ON {table} FOR ALL TO no50kyear_app \
         USING (current_setting('no50kyear.ws', true) = '{ws}') \
         WITH CHECK (current_setting('no50kyear.ws', true) = '{ws}')"
    )
}

pub async fn create_workspace(owner: &PgPool, name: &str) -> Result<i64> {
    let mut tx = owner.begin().await?;
    let ws: i64 = sqlx::query_scalar("INSERT INTO meta.workspace (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(&mut *tx)
        .await?;
    x(
        &mut tx,
        &format!(
            "CREATE SCHEMA ws_{ws}; CREATE SCHEMA ws_{ws}_v; \
             GRANT USAGE ON SCHEMA ws_{ws}, ws_{ws}_v TO no50kyear_app"
        ),
    )
    .await?;
    tx.commit().await?;
    Ok(ws)
}

struct F {
    tbl_id: i64,
    col: String,
    table: String,
    t_phys: String,
}

struct Cx<'a> {
    ws: i64,
    o: &'a Opts,
    out: Outcome,
    touched: BTreeSet<i64>,
    executed: usize,
}

impl Cx<'_> {
    async fn ddl(&mut self, conn: &mut PgConnection, sql: String, class: Class) -> Result<()> {
        if let Some((n, mode)) = self.o.fail_after
            && n == self.executed
        {
            match mode {
                FailMode::Error => bail!("injected failure before step {n}"),
                FailMode::KillConnection => {
                    x(conn, "SELECT pg_terminate_backend(pg_backend_pid())").await?;
                    bail!("connection survived termination");
                }
            }
        }
        x(conn, &sql).await?;
        self.executed += 1;
        self.out.steps.push((sql, class));
        Ok(())
    }

    async fn field(&self, conn: &mut PgConnection, id: i64) -> Result<F> {
        let r = sqlx::query(
            "SELECT f.tbl_id, f.physical_column, t.physical_name \
             FROM meta.field f JOIN meta.tbl t ON t.id = f.tbl_id \
             WHERE f.id = $1 AND f.workspace_id = $2",
        )
        .bind(id)
        .bind(self.ws)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| anyhow!("field {id} not in workspace {}", self.ws))?;
        let t_phys: String = r.get(2);
        Ok(F {
            tbl_id: r.get(0),
            col: r.get(1),
            table: format!("ws_{}.{}", self.ws, t_phys),
            t_phys,
        })
    }

    async fn table(&self, conn: &mut PgConnection, id: i64) -> Result<String> {
        let p: Option<String> = sqlx::query_scalar(
            "SELECT physical_name FROM meta.tbl WHERE id = $1 AND workspace_id = $2",
        )
        .bind(id)
        .bind(self.ws)
        .fetch_optional(&mut *conn)
        .await?;
        p.ok_or_else(|| anyhow!("table {id} not in workspace {}", self.ws))
    }

    /// First touch of an existing table: its readable view is dropped so that
    /// column changes are not blocked by it; it is recreated before commit.
    async fn touch(&mut self, conn: &mut PgConnection, tbl: i64) -> Result<()> {
        if self.touched.insert(tbl) {
            let name: String =
                sqlx::query_scalar("SELECT internal_name FROM meta.tbl WHERE id = $1")
                    .bind(tbl)
                    .fetch_one(&mut *conn)
                    .await?;
            self.ddl(
                conn,
                format!("DROP VIEW IF EXISTS ws_{}_v.\"{name}\"", self.ws),
                Class::Instant,
            )
            .await?;
        }
        Ok(())
    }

    async fn insert_field(
        &mut self,
        conn: &mut PgConnection,
        tbl: i64,
        s: &FieldSpec,
    ) -> Result<(i64, String)> {
        let n: i64 = sqlx::query_scalar("SELECT nextval('meta.phys_seq')")
            .fetch_one(&mut *conn)
            .await?;
        let col = format!("f_{n}");
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO meta.field (workspace_id, tbl_id, internal_name, label, kind, \
             physical_column, required, searchable, default_sql, target_tbl_id, position) \
             VALUES ($1, $2, $3, $3, $4, $5, $6, $7, $8, $9, \
             (SELECT coalesce(max(position), 0) + 1 FROM meta.field WHERE tbl_id = $2)) \
             RETURNING id",
        )
        .bind(self.ws)
        .bind(tbl)
        .bind(&s.name)
        .bind(s.kind.name())
        .bind(&col)
        .bind(s.required)
        .bind(s.searchable)
        .bind(&s.default_sql)
        .bind(s.target)
        .fetch_one(&mut *conn)
        .await?;
        self.out.created.push(id);
        Ok((id, col))
    }

    fn column_def(col: &str, s: &FieldSpec) -> String {
        let mut d = format!("{col} {}", s.kind.sql());
        if let Some(def) = &s.default_sql {
            d.push_str(&format!(" DEFAULT {def}"));
        }
        if s.required {
            d.push_str(" NOT NULL");
        }
        d
    }

    async fn run(&mut self, conn: &mut PgConnection, ch: &Change) -> Result<()> {
        let ws = self.ws;
        match ch {
            Change::CreateTable { name, fields } => {
                let n: i64 = sqlx::query_scalar("SELECT nextval('meta.phys_seq')")
                    .fetch_one(&mut *conn)
                    .await?;
                let phys = format!("t_{n}");
                let table = format!("ws_{ws}.{phys}");
                let tbl: i64 = sqlx::query_scalar(
                    "INSERT INTO meta.tbl (workspace_id, internal_name, label, physical_name) \
                     VALUES ($1, $2, $2, $3) RETURNING id",
                )
                .bind(ws)
                .bind(name)
                .bind(&phys)
                .fetch_one(&mut *conn)
                .await?;
                self.out.created.push(tbl);
                let mut cols = vec![
                    "id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY".to_string(),
                    "created_at timestamptz NOT NULL DEFAULT now()".into(),
                    "created_by uuid".into(),
                    "updated_at timestamptz NOT NULL DEFAULT now()".into(),
                    "updated_by uuid".into(),
                    "rev bigint NOT NULL DEFAULT 1".into(),
                ];
                for s in fields {
                    let (_, col) = self.insert_field(conn, tbl, s).await?;
                    let mut def = Self::column_def(&col, s);
                    if let Some(t) = s.target {
                        let tp = self.table(conn, t).await?;
                        def.push_str(&format!(" REFERENCES ws_{ws}.{tp} (id) ON DELETE SET NULL"));
                    }
                    cols.push(def);
                }
                let expr = search_expr(conn, tbl).await?;
                cols.push(format!(
                    "search tsvector GENERATED ALWAYS AS ({expr}) STORED"
                ));
                self.ddl(
                    conn,
                    format!("CREATE TABLE {table} ({})", cols.join(", ")),
                    Class::Instant,
                )
                .await?;
                self.ddl(
                    conn,
                    format!(
                        "ALTER TABLE {table} ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY"
                    ),
                    Class::Instant,
                )
                .await?;
                self.ddl(conn, policy_sql(ws, &table), Class::Instant)
                    .await?;
                self.ddl(
                    conn,
                    format!("GRANT SELECT, INSERT, UPDATE, DELETE ON {table} TO no50kyear_app"),
                    Class::Instant,
                )
                .await?;
                self.ddl(
                    conn,
                    format!("CREATE INDEX {phys}_search ON {table} USING gin (search)"),
                    Class::Instant,
                )
                .await?;
                self.touched.insert(tbl);
            }
            Change::AddField { tbl, spec } => {
                let phys = self.table(conn, *tbl).await?;
                let table = format!("ws_{ws}.{phys}");
                self.touch(conn, *tbl).await?;
                let (id, col) = self.insert_field(conn, *tbl, spec).await?;
                self.ddl(
                    conn,
                    format!(
                        "ALTER TABLE {table} ADD COLUMN {}",
                        Self::column_def(&col, spec)
                    ),
                    Class::Instant,
                )
                .await?;
                if let Some(t) = spec.target {
                    let tp = self.table(conn, t).await?;
                    self.ddl(
                        conn,
                        format!(
                            "ALTER TABLE {table} ADD CONSTRAINT fk_{col} FOREIGN KEY ({col}) \
                             REFERENCES ws_{ws}.{tp} (id) ON DELETE SET NULL NOT VALID"
                        ),
                        Class::Instant,
                    )
                    .await?;
                    self.out.post.push(PostOp {
                        sqls: vec![
                            format!("ALTER TABLE {table} VALIDATE CONSTRAINT fk_{col}"),
                            format!("CREATE INDEX CONCURRENTLY ix_{phys}_{col} ON {table} ({col})"),
                        ],
                        on_ok: vec![format!(
                            "UPDATE meta.field SET index_state = 'ready' WHERE id = {id}"
                        )],
                        on_fail: vec![
                            format!("DROP INDEX CONCURRENTLY IF EXISTS ws_{ws}.ix_{phys}_{col}"),
                            format!("UPDATE meta.field SET index_state = 'failed' WHERE id = {id}"),
                        ],
                    });
                }
            }
            Change::SetRequiredDirect { field } => {
                let f = self.field(conn, *field).await?;
                self.ddl(
                    conn,
                    format!(
                        "ALTER TABLE {} ALTER COLUMN {} SET NOT NULL",
                        f.table, f.col
                    ),
                    Class::Scan,
                )
                .await?;
                set_field(conn, *field, "required = true").await?;
            }
            Change::SetRequiredStaged { field } => {
                let f = self.field(conn, *field).await?;
                let (t, c) = (&f.table, &f.col);
                self.ddl(
                    conn,
                    format!(
                        "ALTER TABLE {t} ADD CONSTRAINT nn_{c} CHECK ({c} IS NOT NULL) NOT VALID"
                    ),
                    Class::Instant,
                )
                .await?;
                set_field(conn, *field, "required = true").await?;
                self.out.post.push(PostOp {
                    sqls: vec![
                        format!("ALTER TABLE {t} VALIDATE CONSTRAINT nn_{c}"),
                        format!("ALTER TABLE {t} ALTER COLUMN {c} SET NOT NULL"),
                        format!("ALTER TABLE {t} DROP CONSTRAINT nn_{c}"),
                    ],
                    on_ok: vec![],
                    on_fail: vec![
                        format!("ALTER TABLE {t} DROP CONSTRAINT IF EXISTS nn_{c}"),
                        format!("UPDATE meta.field SET required = false WHERE id = {field}"),
                    ],
                });
            }
            Change::DropRequired { field } => {
                let f = self.field(conn, *field).await?;
                self.ddl(
                    conn,
                    format!(
                        "ALTER TABLE {} ALTER COLUMN {} DROP NOT NULL",
                        f.table, f.col
                    ),
                    Class::Instant,
                )
                .await?;
                set_field(conn, *field, "required = false").await?;
            }
            Change::ChangeTypeDirect { field, to } => {
                let f = self.field(conn, *field).await?;
                self.touch(conn, f.tbl_id).await?;
                self.ddl(
                    conn,
                    format!(
                        "ALTER TABLE {} ALTER COLUMN {c} TYPE {ty} USING {c}::{ty}",
                        f.table,
                        c = f.col,
                        ty = to.sql()
                    ),
                    Class::Rewrite,
                )
                .await?;
                set_field(conn, *field, &format!("kind = '{}'", to.name())).await?;
            }
            Change::BeginRetype { field, to } => {
                let f = self.field(conn, *field).await?;
                let n: i64 = sqlx::query_scalar("SELECT nextval('meta.phys_seq')")
                    .fetch_one(&mut *conn)
                    .await?;
                let (t, old, new, ty) = (&f.table, &f.col, format!("f_{n}"), to.sql());
                self.ddl(
                    conn,
                    format!("ALTER TABLE {t} ADD COLUMN {new} {ty}"),
                    Class::Instant,
                )
                .await?;
                self.ddl(
                    conn,
                    format!(
                        "CREATE FUNCTION ws_{ws}.sync_{new}() RETURNS trigger LANGUAGE plpgsql AS \
                         $f$ BEGIN NEW.{new} := NEW.{old}::{ty}; RETURN NEW; END $f$"
                    ),
                    Class::Instant,
                )
                .await?;
                self.ddl(
                    conn,
                    format!(
                        "CREATE TRIGGER sync_{new} BEFORE INSERT OR UPDATE ON {t} \
                         FOR EACH ROW EXECUTE FUNCTION ws_{ws}.sync_{new}()"
                    ),
                    Class::Instant,
                )
                .await?;
                self.out.notes.push(new);
            }
            Change::FinishRetype { field, to, new_col } => {
                let f = self.field(conn, *field).await?;
                self.touch(conn, f.tbl_id).await?;
                let t = &f.table;
                self.ddl(
                    conn,
                    format!("DROP TRIGGER sync_{new_col} ON {t}"),
                    Class::Instant,
                )
                .await?;
                self.ddl(
                    conn,
                    format!("DROP FUNCTION ws_{ws}.sync_{new_col}()"),
                    Class::Instant,
                )
                .await?;
                self.ddl(
                    conn,
                    format!(
                        "ALTER TABLE {t} RENAME COLUMN {} TO _trash_{}",
                        f.col, f.col
                    ),
                    Class::Destructive,
                )
                .await?;
                sqlx::query("UPDATE meta.field SET physical_column = $1, kind = $2 WHERE id = $3")
                    .bind(new_col)
                    .bind(to.name())
                    .bind(field)
                    .execute(&mut *conn)
                    .await?;
            }
            Change::TrashField { field } => {
                let f = self.field(conn, *field).await?;
                self.touch(conn, f.tbl_id).await?;
                let (t, c) = (&f.table, &f.col);
                self.ddl(
                    conn,
                    format!("ALTER TABLE {t} RENAME COLUMN {c} TO _trash_{c}"),
                    Class::Destructive,
                )
                .await?;
                self.ddl(
                    conn,
                    format!(
                        "ALTER TABLE {t} ALTER COLUMN _trash_{c} DROP NOT NULL, \
                         ALTER COLUMN _trash_{c} DROP DEFAULT"
                    ),
                    Class::Instant,
                )
                .await?;
                set_field(
                    conn,
                    *field,
                    &format!("state = 'trash', physical_column = '_trash_{c}'"),
                )
                .await?;
            }
            Change::PurgeField { field } => {
                let f = self.field(conn, *field).await?;
                self.touch(conn, f.tbl_id).await?;
                self.ddl(
                    conn,
                    format!("ALTER TABLE {} DROP COLUMN {}", f.table, f.col),
                    Class::Destructive,
                )
                .await?;
                sqlx::query("DELETE FROM meta.field WHERE id = $1")
                    .bind(field)
                    .execute(&mut *conn)
                    .await?;
            }
            Change::AddIndex { field } => {
                let f = self.field(conn, *field).await?;
                set_field(conn, *field, "index_state = 'pending'").await?;
                let ix = format!("ix_{}_{}", f.t_phys, f.col);
                self.out.post.push(PostOp {
                    sqls: vec![format!(
                        "CREATE INDEX CONCURRENTLY {ix} ON {} ({})",
                        f.table, f.col
                    )],
                    on_ok: vec![format!(
                        "UPDATE meta.field SET index_state = 'ready' WHERE id = {field}"
                    )],
                    on_fail: vec![
                        format!("DROP INDEX CONCURRENTLY IF EXISTS ws_{ws}.{ix}"),
                        format!("UPDATE meta.field SET index_state = 'failed' WHERE id = {field}"),
                    ],
                });
            }
            Change::AddUnique { field } => {
                let f = self.field(conn, *field).await?;
                set_field(conn, *field, "unique_state = 'pending'").await?;
                let ix = format!("uq_{}_{}", f.t_phys, f.col);
                self.out.post.push(PostOp {
                    sqls: vec![
                        format!(
                            "CREATE UNIQUE INDEX CONCURRENTLY {ix} ON {} ({})",
                            f.table, f.col
                        ),
                        format!(
                            "ALTER TABLE {} ADD CONSTRAINT {ix} UNIQUE USING INDEX {ix}",
                            f.table
                        ),
                    ],
                    on_ok: vec![format!(
                        "UPDATE meta.field SET unique_state = 'ready' WHERE id = {field}"
                    )],
                    on_fail: vec![
                        format!("DROP INDEX CONCURRENTLY IF EXISTS ws_{ws}.{ix}"),
                        format!("UPDATE meta.field SET unique_state = 'failed' WHERE id = {field}"),
                    ],
                });
            }
            Change::SetSearchable { field } => {
                let f = self.field(conn, *field).await?;
                set_field(conn, *field, "searchable = true").await?;
                let expr = search_expr(conn, f.tbl_id).await?;
                self.ddl(
                    conn,
                    format!(
                        "ALTER TABLE {} ALTER COLUMN search SET EXPRESSION AS ({expr})",
                        f.table
                    ),
                    Class::Rewrite,
                )
                .await?;
            }
        }
        Ok(())
    }
}

async fn set_field(conn: &mut PgConnection, id: i64, set: &str) -> Result<()> {
    sqlx::query(crate::q(&format!(
        "UPDATE meta.field SET {set} WHERE id = $1"
    )))
    .bind(id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn search_expr(conn: &mut PgConnection, tbl: i64) -> Result<String> {
    let cols: Vec<String> = sqlx::query_scalar(
        "SELECT physical_column FROM meta.field \
         WHERE tbl_id = $1 AND searchable AND state = 'active' ORDER BY position",
    )
    .bind(tbl)
    .fetch_all(&mut *conn)
    .await?;
    let parts: Vec<String> = cols.iter().map(|c| format!("coalesce({c}, '')")).collect();
    let text = if parts.is_empty() {
        "''".to_string()
    } else {
        parts.join(" || ' ' || ")
    };
    Ok(format!("to_tsvector('simple'::regconfig, {text})"))
}

pub async fn create_view(conn: &mut PgConnection, ws: i64, tbl: i64) -> Result<String> {
    let r = sqlx::query("SELECT internal_name, physical_name FROM meta.tbl WHERE id = $1")
        .bind(tbl)
        .fetch_one(&mut *conn)
        .await?;
    let (name, phys): (String, String) = (r.get(0), r.get(1));
    let fields = sqlx::query(
        "SELECT physical_column, internal_name FROM meta.field \
         WHERE tbl_id = $1 AND state = 'active' ORDER BY position",
    )
    .bind(tbl)
    .fetch_all(&mut *conn)
    .await?;
    let mut cols = vec!["id, created_at, created_by, updated_at, updated_by, rev".to_string()];
    for f in fields {
        let (c, n): (String, String) = (f.get(0), f.get(1));
        cols.push(format!("{c} AS \"{n}\""));
    }
    Ok(format!(
        "CREATE VIEW ws_{ws}_v.\"{name}\" WITH (security_invoker = true) AS SELECT {} FROM ws_{ws}.{phys}; \
         GRANT SELECT ON ws_{ws}_v.\"{name}\" TO no50kyear_app",
        cols.join(", ")
    ))
}

async fn snapshot(conn: &mut PgConnection, tables: &[i64]) -> Result<Value> {
    Ok(sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(to_jsonb(t) || jsonb_build_object('fields', \
           (SELECT coalesce(jsonb_agg(to_jsonb(f) ORDER BY f.position), '[]'::jsonb) \
            FROM meta.field f WHERE f.tbl_id = t.id)) ORDER BY t.id), '[]'::jsonb) \
         FROM meta.tbl t WHERE t.id = ANY($1)",
    )
    .bind(tables)
    .fetch_one(&mut *conn)
    .await?)
}

async fn existing_tables(conn: &mut PgConnection, ws: i64, changes: &[Change]) -> Result<Vec<i64>> {
    let mut out = BTreeSet::new();
    for ch in changes {
        let field = match ch {
            Change::CreateTable { .. } => continue,
            Change::AddField { tbl, .. } => {
                out.insert(*tbl);
                continue;
            }
            Change::SetRequiredDirect { field }
            | Change::SetRequiredStaged { field }
            | Change::DropRequired { field }
            | Change::ChangeTypeDirect { field, .. }
            | Change::BeginRetype { field, .. }
            | Change::FinishRetype { field, .. }
            | Change::TrashField { field }
            | Change::PurgeField { field }
            | Change::AddIndex { field }
            | Change::AddUnique { field }
            | Change::SetSearchable { field } => *field,
        };
        let t: Option<i64> =
            sqlx::query_scalar("SELECT tbl_id FROM meta.field WHERE id = $1 AND workspace_id = $2")
                .bind(field)
                .bind(ws)
                .fetch_optional(&mut *conn)
                .await?;
        out.insert(t.ok_or_else(|| anyhow!("field {field} not in workspace {ws}"))?);
    }
    Ok(out.into_iter().collect())
}

async fn try_once(owner: &PgPool, ws: i64, changes: &[Change], o: &Opts) -> Result<Outcome> {
    let mut tx = owner.begin().await?;
    x(
        &mut tx,
        &format!("SET LOCAL lock_timeout = '{}ms'", o.lock_timeout_ms),
    )
    .await?;
    // One structure change per workspace at a time.
    sqlx::query("SELECT id FROM meta.workspace WHERE id = $1 FOR UPDATE")
        .bind(ws)
        .fetch_one(&mut *tx)
        .await?;
    let before_ids = existing_tables(&mut tx, ws, changes).await?;
    let before = snapshot(&mut tx, &before_ids).await?;
    let mut cx = Cx {
        ws,
        o,
        out: Outcome::default(),
        touched: BTreeSet::new(),
        executed: 0,
    };
    for ch in changes {
        cx.run(&mut tx, ch).await?;
    }
    let touched: Vec<i64> = cx.touched.iter().copied().collect();
    for t in &touched {
        let sql = create_view(&mut tx, ws, *t).await?;
        cx.ddl(&mut tx, sql, Class::Instant).await?;
    }
    let mut all: BTreeSet<i64> = before_ids.into_iter().collect();
    all.extend(touched);
    let after = snapshot(&mut tx, &all.into_iter().collect::<Vec<_>>()).await?;
    let steps: Vec<Value> = cx
        .out
        .steps
        .iter()
        .map(|(s, c)| serde_json::json!({"sql": s, "class": format!("{c:?}")}))
        .collect();
    let post: Vec<Value> = cx
        .out
        .post
        .iter()
        .flat_map(|p| p.sqls.iter().cloned().map(Value::from))
        .collect();
    cx.out.migration_id = sqlx::query_scalar(
        "INSERT INTO meta.structure_migration \
         (workspace_id, actor, statements, post_statements, before, after, status) \
         VALUES ($1, $2, $3, $4, $5, $6, 'applied') RETURNING id",
    )
    .bind(ws)
    .bind(&o.actor)
    .bind(Value::from(steps))
    .bind(Value::from(post))
    .bind(before)
    .bind(after)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("SELECT pg_notify('no50kyear_catalog', $1)")
        .bind(ws.to_string())
        .execute(&mut *tx)
        .await?;
    if o.dry_run {
        tx.rollback().await?;
    } else {
        tx.commit().await?;
    }
    Ok(cx.out)
}

pub async fn apply(owner: &PgPool, ws: i64, changes: &[Change], o: &Opts) -> Result<Outcome> {
    let t0 = Instant::now();
    let mut attempts = 0;
    let mut out = loop {
        attempts += 1;
        match try_once(owner, ws, changes, o).await {
            Ok(out) => break out,
            Err(e) if is_lock_timeout(&e) && attempts < o.max_attempts => {
                tokio::time::sleep(Duration::from_millis(o.backoff_ms)).await;
            }
            Err(e) => return Err(e),
        }
    };
    out.attempts = attempts;
    out.tx_ms = t0.elapsed().as_secs_f64() * 1000.0;
    if o.dry_run {
        return Ok(out);
    }
    let p0 = Instant::now();
    let mut conn = owner.acquire().await?;
    for op in &out.post {
        let mut ok = true;
        for s in &op.sqls {
            if let Err(e) = x(&mut conn, s).await {
                ok = false;
                out.post_errors.push(format!("{e:#}"));
                break;
            }
        }
        for s in if ok { &op.on_ok } else { &op.on_fail } {
            x(&mut conn, s).await?;
        }
    }
    if !out.post_errors.is_empty() {
        sqlx::query("UPDATE meta.structure_migration SET status = 'post_failed' WHERE id = $1")
            .bind(out.migration_id)
            .execute(&mut *conn)
            .await?;
    }
    out.post_ms = p0.elapsed().as_secs_f64() * 1000.0;
    Ok(out)
}
