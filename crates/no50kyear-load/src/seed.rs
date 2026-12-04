// SPDX-License-Identifier: MIT OR Apache-2.0

//! The data set: workspaces from the sample, then rows by SQL.

use crate::http::{Browser, escape};
use anyhow::{Context, bail};
use reqwest::Method;
use serde_json::json;
use sqlx::{Connection, PgConnection, Row};
use std::time::Instant;

#[derive(clap::Args)]
pub struct Seed {
    /// A superuser of the instance's database (rows are loaded by SQL).
    #[arg(long)]
    database: String,
    #[arg(long, default_value = "admin@load.test")]
    admin: String,
    #[arg(long, default_value = "load-test-password")]
    password: String,
    /// Workspaces made from the sample; the first is where people work.
    #[arg(long, default_value_t = 500)]
    workspaces: usize,
    /// Rows of the items table of the first workspace.
    #[arg(long, default_value_t = 10_000_000)]
    rows: i64,
    /// Rows of its purchase orders (the board).
    #[arg(long, default_value_t = 20_000)]
    orders: i64,
    /// Fields and rows of a wide table in the same app.
    #[arg(long, default_value_t = 120)]
    wide_fields: usize,
    #[arg(long, default_value_t = 1_000_000)]
    wide_rows: i64,
    /// People who are editors of the first workspace (u1@load.test …).
    #[arg(long, default_value_t = 200)]
    users: i64,
    /// Workspaces to make at once.
    #[arg(long, default_value_t = 4)]
    parallel: usize,
}

/// Words the names of items are made of, so that a search finds some.
pub const WORDS: [&str; 24] = [
    "bolt", "nut", "washer", "screw", "bracket", "hinge", "spring", "valve", "pipe", "flange",
    "gasket", "bearing", "shaft", "gear", "pulley", "belt", "clamp", "rivet", "pin", "anchor",
    "cable", "plug", "socket", "switch",
];

pub async fn run(url: &str, state: &str, seed: Seed) -> anyhow::Result<()> {
    let mut db = PgConnection::connect(&seed.database).await?;
    let mut admin = Browser::new(url, "10.0.0.1")?;
    admin.login(&seed.admin, &seed.password).await?;

    // The organization and its workspaces.
    let started = Instant::now();
    let made = admin
        .form(Method::POST, "/admin/organizations", "name=Load")
        .await?;
    let org: i64 = made
        .redirect
        .strip_prefix("/o/")
        .and_then(|n| n.parse().ok())
        .with_context(|| format!("no organization: {} {}", made.status, made.body))?;
    let mut workspaces: Vec<i64> = Vec::new();
    let mut slowest = 0f64;
    let mut left = seed.workspaces;
    while left > 0 {
        let now = left.min(seed.parallel);
        let mut tasks = Vec::new();
        for _ in 0..now {
            let mut b = admin.clone();
            tasks.push(tokio::spawn(async move {
                let at = Instant::now();
                let made = b
                    .form(Method::POST, &format!("/o/{org}/samples/inventory"), "")
                    .await?;
                let ws: i64 = made
                    .redirect
                    .strip_prefix("/w/")
                    .and_then(|n| n.parse().ok())
                    .with_context(|| format!("no workspace: {} {}", made.status, made.body))?;
                Ok::<_, anyhow::Error>((ws, at.elapsed().as_secs_f64()))
            }));
        }
        for task in tasks {
            let (ws, took) = task.await??;
            slowest = slowest.max(took);
            workspaces.push(ws);
        }
        left -= now;
        if workspaces.len() % 50 < seed.parallel {
            eprintln!("{} workspaces", workspaces.len());
        }
    }
    workspaces.sort_unstable();
    let main = workspaces[0];
    println!(
        "{} workspaces from the sample in {:.1} s (slowest {:.2} s)",
        workspaces.len(),
        started.elapsed().as_secs_f64(),
        slowest
    );

    // The wide table, field by field, as a builder makes it.
    let started = Instant::now();
    let app = format!("/w/{main}/a/inventory");
    let made = admin
        .form(Method::POST, &format!("{app}/tables"), "name=Wide")
        .await?;
    if made.status != 204 {
        bail!("wide table: {} {}", made.status, made.body);
    }
    const TYPES: [&str; 4] = ["text", "number", "date", "bool"];
    for i in 1..=seed.wide_fields {
        let ty = TYPES[i % TYPES.len()];
        let made = admin
            .form(
                Method::POST,
                &format!("{app}/t/wide/fields"),
                &format!("name={}&type={ty}", escape(&format!("Field {i:03}"))),
            )
            .await?;
        if made.status != 204 {
            bail!("field {i}: {} {}", made.status, made.body);
        }
    }
    println!(
        "wide table with {} fields in {:.1} s",
        seed.wide_fields,
        started.elapsed().as_secs_f64()
    );

    // People.
    let added = sqlx::query(
        "INSERT INTO meta.usr (email, display_name, password_hash) \
         SELECT 'u' || g || '@load.test', 'Load user ' || g, \
                (SELECT password_hash FROM meta.usr WHERE lower(email) = lower($1)) \
         FROM generate_series(1, $2) g ON CONFLICT DO NOTHING",
    )
    .bind(&seed.admin)
    .bind(seed.users)
    .execute(&mut db)
    .await?
    .rows_affected();
    sqlx::query(
        "INSERT INTO meta.membership (workspace_id, user_id, base_role) \
         SELECT $1, id, 'editor' FROM meta.usr WHERE email LIKE 'u%@load.test' \
         ON CONFLICT DO NOTHING",
    )
    .bind(main)
    .execute(&mut db)
    .await?;
    println!("{added} people, editors of workspace {main}");

    // Rows.
    let admin_id: String =
        sqlx::query_scalar("SELECT id::text FROM meta.usr WHERE lower(email) = lower($1)")
            .bind(&seed.admin)
            .fetch_one(&mut db)
            .await?;
    let words = WORDS
        .iter()
        .map(|w| format!("'{w}'"))
        .collect::<Vec<_>>()
        .join(",");
    let n_words = WORDS.len();
    let items = Table::of(&mut db, main, "items").await?;
    let categories_table = Table::of(&mut db, main, "categories").await?;
    let categories = ids(&mut db, &categories_table).await?;
    let locations_table = Table::of(&mut db, main, "storage_locations").await?;
    let locations = ids(&mut db, &locations_table).await?;
    let suppliers_table = Table::of(&mut db, main, "suppliers").await?;
    let suppliers = ids(&mut db, &suppliers_table).await?;
    let item_columns = [
        (
            "name",
            format!(
                "initcap((ARRAY[{words}])[1 + (g * 7) % {n_words}]) || ' ' || (ARRAY[{words}])[1 + (g * 13) % {n_words}] || ' ' || g"
            ),
        ),
        ("number", "'L-' || g".to_string()),
        (
            "category",
            format!(
                "(ARRAY[{categories}])[1 + g % {}]",
                categories.split(',').count()
            ),
        ),
        (
            "location",
            format!(
                "(ARRAY[{locations}])[1 + g % {}]",
                locations.split(',').count()
            ),
        ),
        ("stock", "(g * 7919) % 5000".to_string()),
        ("minimum_stock", "(g * 31) % 300".to_string()),
        ("active", "g % 10 <> 0".to_string()),
    ];
    items
        .load(&mut db, &admin_id, &item_columns, seed.rows)
        .await?;

    let orders = Table::of(&mut db, main, "purchase_orders").await?;
    let states: String = sqlx::query_scalar(
        "SELECT string_agg(o.id::text, ',' ORDER BY o.position) FROM meta.choice_option o \
         JOIN meta.field f ON f.id = o.field_id \
         WHERE f.tbl_id = $1 AND f.internal_name = 'state' AND NOT o.archived",
    )
    .bind(orders.id)
    .fetch_one(&mut db)
    .await?;
    let order_columns = [
        ("number", "'PO-L-' || g".to_string()),
        (
            "supplier",
            format!(
                "(ARRAY[{suppliers}])[1 + g % {}]",
                suppliers.split(',').count()
            ),
        ),
        (
            "ordered_on",
            "date '2026-01-01' + (g % 330)::int".to_string(),
        ),
        (
            "delivery_on",
            "date '2026-01-15' + (g % 330)::int".to_string(),
        ),
        (
            "state",
            format!("(ARRAY[{states}])[1 + g % {}]", states.split(',').count()),
        ),
    ];
    orders
        .load(&mut db, &admin_id, &order_columns, seed.orders)
        .await?;

    let wide = Table::of(&mut db, main, "wide").await?;
    let wide_columns: Vec<(String, String)> = wide
        .fields
        .iter()
        .enumerate()
        .map(|(k, (name, _, ty))| {
            let k = k + 1;
            let value = match ty.as_str() {
                "number" => format!("(g * {k}) % 10000"),
                "date" => format!("date '2020-01-01' + ((g * {k}) % 2000)::int"),
                "bool" => format!("(g + {k}) % 2 = 0"),
                _ => format!("'value ' || ((g * {k}) % 100000)"),
            };
            (name.clone(), value)
        })
        .collect();
    let wide_columns: Vec<(&str, String)> = wide_columns
        .iter()
        .map(|(n, v)| (n.as_str(), v.clone()))
        .collect();
    wide.load(&mut db, &admin_id, &wide_columns, seed.wide_rows)
        .await?;

    // The sort keys get an index, as the grid asks an administrator to:
    // built concurrently on the full tables, as follow-ups.
    let started = Instant::now();
    for (table, field) in [
        ("items", "stock"),
        ("items", "minimum_stock"),
        ("items", "name"),
        ("wide", "field_005"),
    ] {
        let row = sqlx::query(
            "SELECT f.name, f.type, f.required, f.unique_values, f.searchable FROM meta.field f \
             JOIN meta.tbl t ON t.id = f.tbl_id \
             WHERE t.workspace_id = $1 AND t.internal_name = $2 AND f.internal_name = $3 AND f.state = 'active'",
        )
        .bind(main)
        .bind(table)
        .bind(field)
        .fetch_one(&mut db)
        .await?;
        let mut form = format!(
            "name={}&internal_name={field}&type={}&indexed=1",
            escape(&row.get::<String, _>(0)),
            row.get::<String, _>(1)
        );
        for (at, name) in [(2, "required"), (3, "unique"), (4, "searchable")] {
            if row.get::<bool, _>(at) {
                form.push_str(&format!("&{name}=1"));
            }
        }
        let saved = admin
            .form(
                Method::PATCH,
                &format!("{app}/t/{table}/fields/{field}"),
                &form,
            )
            .await?;
        if saved.status != 204 {
            bail!("index on {table}.{field}: {} {}", saved.status, saved.body);
        }
    }
    loop {
        let pending: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM meta.structure_followup WHERE workspace_id = $1 AND state = 'pending'",
        )
        .bind(main)
        .fetch_one(&mut db)
        .await?;
        if pending == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    let failed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM meta.structure_followup WHERE workspace_id = $1 AND state = 'failed'",
    )
    .bind(main)
    .fetch_one(&mut db)
    .await?;
    println!(
        "four indexes built in {:.0} s ({failed} follow-ups failed)",
        started.elapsed().as_secs_f64()
    );
    let backlog: i64 =
        sqlx::query_scalar("SELECT count(*) FROM meta.structure_followup WHERE state = 'pending'")
            .fetch_one(&mut db)
            .await?;
    println!("{backlog} follow-ups of other workspaces still pending");

    let state_json = json!({
        "organization": org,
        "workspace": main,
        "workspaces": workspaces.len(),
        "rows": seed.rows,
        "orders": seed.orders,
        "wide_rows": seed.wide_rows,
        "users": seed.users,
        "password": seed.password,
        "admin": seed.admin,
    });
    std::fs::write(state, serde_json::to_vec_pretty(&state_json)?)?;
    println!("state written to {state}");
    Ok(())
}

/// A statement made here from names the catalog gave (the seed is no
/// request: it runs as the superuser on purpose).
fn sql(text: String) -> sqlx::AssertSqlSafe<String> {
    sqlx::AssertSqlSafe(text)
}

/// The ids of a small table, with commas between them.
async fn ids(db: &mut PgConnection, table: &Table) -> anyhow::Result<String> {
    let ids: String = sqlx::query_scalar(sql(format!(
        "SELECT string_agg(id::text, ',' ORDER BY id) FROM {}",
        table.qualified
    )))
    .fetch_one(db)
    .await?;
    Ok(ids)
}

struct Table {
    id: i64,
    qualified: String,
    /// Internal name, physical column, type of each active field with a column.
    fields: Vec<(String, String, String)>,
}

impl Table {
    async fn of(db: &mut PgConnection, ws: i64, name: &str) -> anyhow::Result<Table> {
        let row = sqlx::query(
            "SELECT t.id, w.schema_name || '.' || t.physical_name FROM meta.tbl t \
             JOIN meta.workspace w ON w.id = t.workspace_id \
             WHERE t.workspace_id = $1 AND t.internal_name = $2 AND t.state = 'active'",
        )
        .bind(ws)
        .bind(name)
        .fetch_one(&mut *db)
        .await
        .with_context(|| format!("table {name} of workspace {ws}"))?;
        let id: i64 = row.get(0);
        let fields = sqlx::query(
            "SELECT internal_name, physical_column, type FROM meta.field \
             WHERE tbl_id = $1 AND state = 'active' AND physical_column IS NOT NULL ORDER BY position, id",
        )
        .bind(id)
        .fetch_all(&mut *db)
        .await?
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2)))
        .collect();
        Ok(Table {
            id,
            qualified: row.get(1),
            fields,
        })
    }

    fn column(&self, name: &str) -> anyhow::Result<&str> {
        self.fields
            .iter()
            .find(|(n, _, _)| n == name)
            .map(|(_, c, _)| c.as_str())
            .with_context(|| format!("no field {name} in {}", self.qualified))
    }

    /// `rows` rows by `INSERT … SELECT` from a series: without the history
    /// trigger, with the indexes that back no constraint made again after.
    async fn load(
        &self,
        db: &mut PgConnection,
        by: &str,
        values: &[(&str, String)],
        rows: i64,
    ) -> anyhow::Result<()> {
        let started = Instant::now();
        let oid: i64 = sqlx::query_scalar("SELECT $1::regclass::oid::bigint")
            .bind(&self.qualified)
            .fetch_one(&mut *db)
            .await?;
        let triggers: Vec<String> = sqlx::query_scalar(
            "SELECT tgname FROM pg_trigger WHERE tgrelid = $1::bigint::oid \
             AND tgfoid = 'meta.record_history'::regproc",
        )
        .bind(oid)
        .fetch_all(&mut *db)
        .await?;
        let indexes: Vec<(String, String)> = sqlx::query(
            "SELECT i.indexrelid::regclass::text, pg_get_indexdef(i.indexrelid) FROM pg_index i \
             WHERE i.indrelid = $1::bigint::oid \
             AND NOT EXISTS (SELECT 1 FROM pg_constraint c WHERE c.conindid = i.indexrelid)",
        )
        .bind(oid)
        .fetch_all(&mut *db)
        .await?
        .iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect();
        for t in &triggers {
            sqlx::query(sql(format!(
                "ALTER TABLE {} DISABLE TRIGGER {t}",
                self.qualified
            )))
            .execute(&mut *db)
            .await?;
        }
        for (name, _) in &indexes {
            sqlx::query(sql(format!("DROP INDEX {name}")))
                .execute(&mut *db)
                .await?;
        }
        let columns: Vec<&str> = values
            .iter()
            .map(|(name, _)| self.column(name))
            .collect::<Result<_, _>>()?;
        let expressions: Vec<&str> = values.iter().map(|(_, e)| e.as_str()).collect();
        let statement = format!(
            "INSERT INTO {} (created_by, {}) SELECT '{by}'::uuid, {} FROM generate_series($1::bigint, $2::bigint) g",
            self.qualified,
            columns.join(", "),
            expressions.join(", ")
        );
        const CHUNK: i64 = 500_000;
        let mut from = 1;
        while from <= rows {
            let to = (from + CHUNK - 1).min(rows);
            sqlx::query(sql(statement.clone()))
                .bind(from)
                .bind(to)
                .execute(&mut *db)
                .await
                .with_context(|| statement.clone())?;
            from = to + 1;
            eprintln!("{}: {to} rows", self.qualified);
        }
        let loaded = started.elapsed().as_secs_f64();
        let at = Instant::now();
        sqlx::query("SET maintenance_work_mem = '1GB'")
            .execute(&mut *db)
            .await?;
        for (_, definition) in &indexes {
            sqlx::query(sql(definition.clone()))
                .execute(&mut *db)
                .await?;
        }
        for t in &triggers {
            sqlx::query(sql(format!(
                "ALTER TABLE {} ENABLE TRIGGER {t}",
                self.qualified
            )))
            .execute(&mut *db)
            .await?;
        }
        sqlx::query(sql(format!("VACUUM ANALYZE {}", self.qualified)))
            .execute(&mut *db)
            .await?;
        println!(
            "{}: {rows} rows in {loaded:.0} s, {} indexes in {:.0} s",
            self.qualified,
            indexes.len(),
            at.elapsed().as_secs_f64()
        );
        Ok(())
    }
}
