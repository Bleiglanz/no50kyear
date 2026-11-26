//! Policy cost on a 10 M-row table.

use crate::ast::{Compiler, Expr, LinkStrategy, Schema, Table, Ty, simplify};
use crate::{Pools, Session, exec, q, set_ctx, uid};
use anyhow::Result;
use serde_json::json;
use sqlx::PgPool;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

const T: &str = "ws_1.t_tasks";
const UID_SQL: &str = "('00000000-0000-4000-8000-' || lpad(to_hex(%), 12, '0'))::uuid";

fn uid_sql(expr: &str) -> String {
    UID_SQL.replace('%', expr)
}

fn schema() -> Schema {
    let mut s = HashMap::new();
    s.insert(
        "tasks".to_string(),
        Table::new(T)
            .field("created_by", "created_by", Ty::User)
            .field("title", "f_title", Ty::Text)
            .field("status", "f_status", Ty::Text)
            .field("due", "f_due", Ty::Date)
            .field("amount", "f_amount", Ty::Number)
            .link("project", "f_project", "projects"),
    );
    s.insert(
        "projects".to_string(),
        Table::new("ws_1.t_projects")
            .field("owner", "f_owner", Ty::User)
            .field("status", "f_status", Ty::Text),
    );
    s
}

pub async fn generate(p: &Pools, rows: u64) -> Result<()> {
    let t0 = Instant::now();
    exec(
        &p.owner,
        &format!(
            "DROP SCHEMA IF EXISTS ws_1 CASCADE; CREATE SCHEMA ws_1; GRANT USAGE ON SCHEMA ws_1 TO no50kyear_app; \
             CREATE TABLE ws_1.t_projects (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, created_by uuid, \
               f_owner uuid, f_status text); \
             CREATE TABLE {T} (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, \
               created_at timestamptz NOT NULL DEFAULT now(), created_by uuid, \
               updated_at timestamptz NOT NULL DEFAULT now(), updated_by uuid, rev bigint NOT NULL DEFAULT 1, \
               f_title text, f_status text, f_project bigint, f_due date, f_amount numeric); \
             INSERT INTO ws_1.t_projects (f_owner, f_status) \
               SELECT {}, 'active' FROM generate_series(1, 100000) g",
            uid_sql("(g % 10000)")
        ),
    )
    .await?;
    let chunk = 500_000;
    let next = Arc::new(AtomicU64::new(1));
    let mut tasks = vec![];
    for _ in 0..4 {
        let (pool, next) = (p.owner.clone(), next.clone());
        tasks.push(tokio::spawn(async move {
            loop {
                let a = next.fetch_add(chunk, Ordering::SeqCst);
                if a > rows {
                    break;
                }
                let b = (a + chunk - 1).min(rows);
                exec(
                    &pool,
                    &format!(
                        "INSERT INTO {T} (created_by, f_title, f_status, f_project, f_due, f_amount) \
                         SELECT {}, 'task ' || g, (ARRAY['open','done','blocked','archived','review'])[1 + g % 5], \
                                1 + g % 100000, date '2026-01-01' + (g % 700)::int, (g % 10000)::numeric / 100 \
                         FROM generate_series({a}::bigint, {b}::bigint) g",
                        uid_sql("((g * 7919) % 10000)")
                    ),
                )
                .await?;
            }
            anyhow::Ok(())
        }));
    }
    for t in tasks {
        t.await??;
    }
    exec(
        &p.owner,
        &format!(
            "ALTER TABLE {T} ADD FOREIGN KEY (f_project) REFERENCES ws_1.t_projects (id); \
             ALTER TABLE {T} ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY; \
             ALTER TABLE ws_1.t_projects ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY; \
             CREATE POLICY p_select ON ws_1.t_projects FOR SELECT TO no50kyear_app \
               USING ({} = '1'); \
             GRANT SELECT ON {T}, ws_1.t_projects TO no50kyear_app",
            crate::ast::once("current_setting('no50kyear.ws', true)")
        ),
    )
    .await?;
    exec(&p.owner, &format!("VACUUM (ANALYZE) {T}")).await?;
    exec(&p.owner, "VACUUM (ANALYZE) ws_1.t_projects").await?;
    let size: (i64, i64) = sqlx::query_as(q(format!(
        "SELECT pg_table_size('{T}') / 1048576, pg_indexes_size('{T}') / 1048576"
    )))
    .fetch_one(&p.owner)
    .await?;
    println!(
        "gen: {rows} tasks, 100000 projects, 10000 users in {:.0} s; table {} MB, indexes {} MB",
        t0.elapsed().as_secs_f64(),
        size.0,
        size.1
    );
    Ok(())
}

struct Case {
    name: &'static str,
    /// None: no row-level security at all (owner role).
    cond: Option<Expr>,
    strategy: LinkStrategy,
    /// Repeat the role-resolved condition in the query's WHERE clause.
    hint: bool,
    /// The condition depends on who asks, so the no-match user is measured too.
    per_user: bool,
}

fn f(name: &str) -> Box<Expr> {
    Box::new(Expr::Field { name: name.into() })
}
fn text(v: &str) -> Expr {
    Expr::Lit {
        ty: Ty::Text,
        value: json!(v),
    }
}
fn has(r: &[&str]) -> Expr {
    Expr::HasRole {
        roles: r.iter().map(|s| s.to_string()).collect(),
    }
}

fn cases() -> Vec<Case> {
    let mine = || Expr::Eq {
        left: f("created_by"),
        right: Box::new(Expr::CurrentUser),
    };
    let my_project = || Expr::Linked {
        via: "project".into(),
        cond: Box::new(Expr::Eq {
            left: f("owner"),
            right: Box::new(Expr::CurrentUser),
        }),
    };
    let combo = || Expr::Or {
        args: vec![
            has(&["manager"]),
            mine(),
            Expr::And {
                args: vec![
                    my_project(),
                    Expr::Ne {
                        left: f("status"),
                        right: Box::new(text("archived")),
                    },
                ],
            },
        ],
    };
    let c = |name, cond, strategy, hint, per_user| Case {
        name,
        cond,
        strategy,
        hint,
        per_user,
    };
    use LinkStrategy::*;
    vec![
        c("no RLS (owner role, reference)", None, Exists, false, false),
        c(
            "workspace check only",
            Some(Expr::Const { value: true }),
            Exists,
            false,
            false,
        ),
        c("owner: created_by = me", Some(mine()), Exists, false, true),
        c(
            "role list, user has the role",
            Some(has(&["editor", "manager"])),
            Exists,
            false,
            false,
        ),
        c(
            "role list, user lacks the role",
            Some(has(&["manager"])),
            Exists,
            false,
            false,
        ),
        c(
            "field value: status in (open, review)",
            Some(Expr::In {
                value: f("status"),
                list: vec![text("open"), text("review")],
            }),
            Exists,
            false,
            false,
        ),
        c(
            "relation: project owner = me, EXISTS",
            Some(my_project()),
            Exists,
            false,
            true,
        ),
        c(
            "relation, IN (subquery)",
            Some(my_project()),
            In,
            false,
            true,
        ),
        c(
            "relation, = ANY (ARRAY(subquery))",
            Some(my_project()),
            Array,
            false,
            true,
        ),
        c("combination, EXISTS", Some(combo()), Exists, false, true),
        c("combination, ARRAY", Some(combo()), Array, false, true),
        c(
            "combination, ARRAY + condition repeated in the query",
            Some(combo()),
            Array,
            true,
            true,
        ),
    ]
}

/// Median of up to 5 runs in ms; a single run if it takes longer than 2 s.
async fn time(pool: &PgPool, s: Option<&Session<'_>>, sql: &str) -> Result<f64> {
    let mut v = vec![];
    for _ in 0..5 {
        let mut tx = pool.begin().await?;
        sqlx::raw_sql("SET LOCAL statement_timeout = '180s'")
            .execute(&mut *tx)
            .await?;
        if let Some(s) = s {
            set_ctx(&mut tx, s).await?;
        }
        let t = Instant::now();
        sqlx::raw_sql(q(sql)).fetch_all(&mut *tx).await?;
        v.push(t.elapsed().as_secs_f64() * 1000.0);
        tx.rollback().await?;
        if v[0] > 2000.0 {
            break;
        }
    }
    v.sort_by(|a, b| a.total_cmp(b));
    Ok(v[v.len() / 2])
}

async fn explain(pool: &PgPool, s: Option<&Session<'_>>, sql: &str) -> Result<String> {
    let mut tx = pool.begin().await?;
    if let Some(s) = s {
        set_ctx(&mut tx, s).await?;
    }
    let rows: Vec<String> = sqlx::query_scalar(q(format!(
        "EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, TIMING OFF) {sql}"
    )))
    .fetch_all(&mut *tx)
    .await?;
    tx.rollback().await?;
    Ok(rows.join("\n"))
}

fn ms(v: f64) -> String {
    if v >= 1000.0 {
        format!("{:.1} s", v / 1000.0)
    } else if v >= 10.0 {
        format!("{v:.0} ms")
    } else {
        format!("{v:.1} ms")
    }
}

async fn phase(p: &Pools, label: &str, plans: &mut String) -> Result<()> {
    let schema = schema();
    let (u, z) = (uid(42), uid(999_999));
    let user = Session {
        ws: "1",
        user: &u,
        roles: "editor",
    };
    let nomatch = Session {
        ws: "1",
        user: &z,
        roles: "editor",
    };
    println!("\n### {label}\n");
    println!(
        "| Read rule | Rows visible | Page (first) | Page (middle) | count(*) | Grouped aggregate | No-match user: page | No-match user: count |"
    );
    println!("|---|---|---|---|---|---|---|---|");
    for c in cases() {
        eprintln!("-> {label}: {}", c.name);
        exec(&p.owner, &format!("DROP POLICY IF EXISTS p_select ON {T}")).await?;
        let mut extra = String::new();
        let (pool, s, sz) = match &c.cond {
            None => (&p.owner, None, None),
            Some(cond) => {
                let comp = Compiler {
                    schema: &schema,
                    strategy: c.strategy,
                };
                let pred = comp.predicate(cond, "tasks")?;
                exec(
                    &p.owner,
                    &format!(
                        "CREATE POLICY p_select ON {T} FOR SELECT TO no50kyear_app \
                         USING ({} = '1' AND ({pred}))",
                        crate::ast::once("current_setting('no50kyear.ws', true)")
                    ),
                )
                .await?;
                if c.hint {
                    let reduced = simplify(cond, &["editor".to_string()]);
                    extra = format!(" AND ({})", comp.predicate(&reduced, "tasks")?);
                }
                (&p.app, Some(&user), Some(&nomatch))
            }
        };
        let page = |from: i64| {
            format!(
                "SELECT id, f_title, f_status, f_amount FROM {T} WHERE id > {from}{extra} ORDER BY id LIMIT 50"
            )
        };
        let count = format!("SELECT count(*) FROM {T} WHERE true{extra}");
        let group = format!(
            "SELECT f_status, count(*), sum(f_amount) FROM {T} WHERE true{extra} GROUP BY f_status"
        );
        let visible: i64 = {
            let mut tx = pool.begin().await?;
            if let Some(s) = s {
                set_ctx(&mut tx, s).await?;
            }
            let n = sqlx::query_scalar(q(&count)).fetch_one(&mut *tx).await?;
            tx.rollback().await?;
            n
        };
        let (a, b, cn, g) = (
            time(pool, s, &page(0)).await?,
            time(pool, s, &page(5_000_000)).await?,
            time(pool, s, &count).await?,
            time(pool, s, &group).await?,
        );
        let (za, zc) = if c.per_user {
            (
                ms(time(pool, sz, &page(0)).await?),
                ms(time(pool, sz, &count).await?),
            )
        } else {
            ("–".to_string(), "–".to_string())
        };
        println!(
            "| {} | {visible} | {} | {} | {} | {} | {za} | {zc} |",
            c.name,
            ms(a),
            ms(b),
            ms(cn),
            ms(g)
        );
        writeln!(
            plans,
            "==== {label} / {} / first page\n{}\n",
            c.name,
            explain(pool, s, &page(0)).await?
        )?;
        if c.per_user {
            writeln!(
                plans,
                "==== {label} / {} / first page, no-match user\n{}\n",
                c.name,
                explain(pool, sz, &page(0)).await?
            )?;
        }
    }
    Ok(())
}

pub async fn run(p: &Pools) -> Result<()> {
    let mut plans = String::new();
    for ix in [
        "ix_tasks_created_by",
        "ix_tasks_status",
        "ix_tasks_project",
        "ix_projects_owner",
    ] {
        exec(&p.owner, &format!("DROP INDEX IF EXISTS ws_1.{ix}")).await?;
    }
    phase(p, "Without supporting indexes", &mut plans).await?;
    let t = Instant::now();
    exec(
        &p.owner,
        &format!("CREATE INDEX ix_tasks_created_by ON {T} (created_by, id)"),
    )
    .await?;
    exec(
        &p.owner,
        &format!("CREATE INDEX ix_tasks_status ON {T} (f_status, id)"),
    )
    .await?;
    exec(
        &p.owner,
        &format!("CREATE INDEX ix_tasks_project ON {T} (f_project, id)"),
    )
    .await?;
    exec(
        &p.owner,
        "CREATE INDEX ix_projects_owner ON ws_1.t_projects (f_owner)",
    )
    .await?;
    exec(&p.owner, &format!("ANALYZE {T}")).await?;
    eprintln!("indexes built in {:.0} s", t.elapsed().as_secs_f64());
    phase(
        p,
        "With supporting indexes: (created_by, id), (status, id), (project, id), projects (owner)",
        &mut plans,
    )
    .await?;
    std::fs::create_dir_all("out")?;
    std::fs::write("out/plans.txt", plans)?;
    Ok(())
}
