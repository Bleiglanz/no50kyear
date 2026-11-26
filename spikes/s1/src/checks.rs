//! Correctness checks: role / RLS behaviour and atomic rollback.

use crate::bench::{conn_args, pg_bin, sh};
use crate::engine::{Change, FailMode, FieldSpec, Kind, Opts, apply, create_workspace};
use crate::generate::{field, tbl};
use crate::{DB, Pools, pool};
use anyhow::Result;
use sqlx::PgPool;

fn report(name: &str, ok: bool, detail: &str) {
    println!(
        "{} | {name} | {}",
        if ok { "PASS" } else { "FAIL" },
        detail.replace('\n', " ")
    );
}

async fn app_count(app: &PgPool, ws: Option<i64>, sql: &str) -> Result<i64> {
    let mut tx = app.begin().await?;
    if let Some(ws) = ws {
        sqlx::query("SELECT set_config('no50kyear.ws', $1, true)")
            .bind(ws.to_string())
            .execute(&mut *tx)
            .await?;
    }
    let n: i64 = sqlx::query_scalar(crate::q(sql))
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(n)
}

async fn fails(p: &PgPool, sql: &str) -> (bool, String) {
    match sqlx::raw_sql(crate::q(sql)).execute(p).await {
        Ok(_) => (false, "statement succeeded".into()),
        Err(e) => (true, e.to_string()),
    }
}

async fn probe_ws(p: &Pools, name: &str) -> Result<(i64, i64, String)> {
    let ws = create_workspace(&p.owner, name).await?;
    apply(
        &p.owner,
        ws,
        &[Change::CreateTable {
            name: "things".into(),
            fields: vec![
                FieldSpec::new("name", Kind::Text).searchable(),
                FieldSpec::new("n", Kind::Number),
            ],
        }],
        &Opts::default(),
    )
    .await?;
    let (id, table) = tbl(&p.owner, ws, "things").await?;
    let name_col = field(&p.owner, id, "name").await?.1;
    let n_col = field(&p.owner, id, "n").await?.1;
    sqlx::raw_sql(crate::q(&format!(
        "INSERT INTO {table} ({name_col}, {n_col}) SELECT 'thing ' || g, g FROM generate_series(1, 5) g"
    )))
    .execute(&p.owner)
    .await?;
    Ok((ws, id, table))
}

pub async fn probe(p: &Pools) -> Result<()> {
    let (ws, id, table) = probe_ws(p, "probe").await?;
    let count = format!("SELECT count(*) FROM {table}");
    let name_col = field(&p.owner, id, "name").await?.1;

    let n = app_count(&p.app, None, &count).await?;
    report(
        "app, no session context: sees no rows",
        n == 0,
        &format!("{n} rows"),
    );
    let n = app_count(&p.app, Some(ws), &count).await?;
    report(
        "app, own workspace context: sees rows",
        n == 5,
        &format!("{n} rows"),
    );
    let n = app_count(&p.app, Some(ws + 100_000), &count).await?;
    report(
        "app, other workspace context: sees no rows",
        n == 0,
        &format!("{n} rows"),
    );
    let n = app_count(&p.app, None, &count).await?;
    report(
        "set_config(..., true) does not leak to the next transaction",
        n == 0,
        &format!("{n} rows"),
    );
    let n = app_count(
        &p.app,
        None,
        &format!("SELECT count(*) FROM ws_{ws}_v.things"),
    )
    .await?;
    report(
        "app via readable view (security_invoker), no context: no rows",
        n == 0,
        &format!("{n} rows"),
    );
    let n = app_count(
        &p.app,
        Some(ws),
        &format!("SELECT count(*) FROM ws_{ws}_v.things"),
    )
    .await?;
    report(
        "app via readable view, own context: rows",
        n == 5,
        &format!("{n} rows"),
    );

    for (name, sql) in [
        (
            "app cannot insert without context",
            format!("INSERT INTO {table} ({name_col}) VALUES ('x')"),
        ),
        (
            "app cannot disable RLS",
            format!("ALTER TABLE {table} DISABLE ROW LEVEL SECURITY"),
        ),
        (
            "app cannot add a column",
            format!("ALTER TABLE {table} ADD COLUMN evil text"),
        ),
        ("app cannot drop a table", format!("DROP TABLE {table}")),
        (
            "app cannot create a table in a workspace schema",
            format!("CREATE TABLE ws_{ws}.evil (x int)"),
        ),
        (
            "app cannot create a table in public",
            "CREATE TABLE public.evil (x int)".to_string(),
        ),
        (
            "app cannot drop a policy",
            format!("DROP POLICY p_base ON {table}"),
        ),
        (
            "app cannot write the catalog",
            "UPDATE meta.field SET label = 'x'".to_string(),
        ),
        (
            "app cannot become the owner",
            "SET ROLE no50kyear_owner".to_string(),
        ),
    ] {
        let (ok, e) = fails(&p.app, &sql).await;
        report(name, ok, &e);
    }

    // Structural facts that shape the design.
    for (name, sql) in [
        (
            "ALTER TYPE of a column used by the generated search column is refused",
            format!("ALTER TABLE {table} ALTER COLUMN {name_col} TYPE varchar(50)"),
        ),
        (
            "DROP COLUMN of a column used by the generated search column is refused",
            format!("ALTER TABLE {table} DROP COLUMN {name_col}"),
        ),
    ] {
        let (ok, e) = fails(&p.owner, &sql).await;
        report(name, ok, &e);
    }
    {
        let mut tx = p.owner.begin().await?;
        let r = crate::engine::x(
            &mut tx,
            &format!("CREATE INDEX CONCURRENTLY probe_ix ON {table} (id)"),
        )
        .await;
        tx.rollback().await?;
        report(
            "CREATE INDEX CONCURRENTLY inside a transaction is refused",
            r.is_err(),
            &r.err().map(|e| format!("{e:#}")).unwrap_or_default(),
        );
    }
    let n_col = field(&p.owner, id, "n").await?.1;
    let pg18 = sqlx::raw_sql(crate::q(&format!(
        "ALTER TABLE {table} ADD CONSTRAINT nn_probe NOT NULL {n_col} NOT VALID; \
         ALTER TABLE {table} VALIDATE CONSTRAINT nn_probe; \
         ALTER TABLE {table} ALTER COLUMN {n_col} DROP NOT NULL"
    )))
    .execute(&p.owner)
    .await;
    report(
        "PG 18: NOT NULL constraint can be added NOT VALID and validated later",
        pg18.is_ok(),
        &pg18.err().map(|e| e.to_string()).unwrap_or_default(),
    );

    // Owner without BYPASSRLS: FORCE applies to it.
    let admin = pool("postgres", "no50kyear", "postgres", 1).await?;
    sqlx::raw_sql("ALTER ROLE no50kyear_owner NOBYPASSRLS")
        .execute(&admin)
        .await?;
    let o2 = pool("no50kyear_owner", "owner", DB, 1).await?;
    let n: i64 = sqlx::query_scalar(crate::q(&count)).fetch_one(&o2).await?;
    report(
        "owner without BYPASSRLS: FORCE hides all rows",
        n == 0,
        &format!("{n} rows"),
    );
    let dump = format!(
        "{}/pg_dump {} --schema=ws_{ws} -f /dev/null",
        pg_bin(),
        conn_args("no50kyear_owner")
    );
    let (ok, err, _) = sh(&dump, "owner")?;
    report(
        "owner without BYPASSRLS: pg_dump is refused",
        !ok,
        err.trim(),
    );
    sqlx::raw_sql("ALTER ROLE no50kyear_owner BYPASSRLS")
        .execute(&admin)
        .await?;
    let o3 = pool("no50kyear_owner", "owner", DB, 1).await?;
    let n: i64 = sqlx::query_scalar(crate::q(&count)).fetch_one(&o3).await?;
    report(
        "owner with BYPASSRLS: sees all rows",
        n == 5,
        &format!("{n} rows"),
    );
    let (ok, err, _) = sh(&dump, "owner")?;
    report("owner with BYPASSRLS: pg_dump works", ok, err.trim());
    Ok(())
}

async fn fingerprint(owner: &PgPool, ws: i64) -> Result<String> {
    Ok(sqlx::query_scalar(crate::q(&format!(
        "SELECT md5(coalesce(string_agg(x, '|' ORDER BY x), '')) FROM ( \
           SELECT 'c:' || table_schema || '.' || table_name || '.' || column_name || ':' || data_type \
                  || ':' || is_nullable || ':' || coalesce(column_default, '') AS x \
             FROM information_schema.columns WHERE table_schema IN ('ws_{ws}', 'ws_{ws}_v') \
           UNION ALL SELECT 'i:' || indexname || ':' || indexdef FROM pg_indexes WHERE schemaname = 'ws_{ws}' \
           UNION ALL SELECT 'p:' || tablename || ':' || policyname FROM pg_policies WHERE schemaname = 'ws_{ws}' \
           UNION ALL SELECT 'k:' || conname FROM pg_constraint c JOIN pg_namespace n ON n.oid = c.connamespace \
                      WHERE n.nspname = 'ws_{ws}' \
           UNION ALL SELECT 'fn:' || proname FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                      WHERE n.nspname = 'ws_{ws}' \
           UNION ALL SELECT 't:' || to_jsonb(t)::text FROM meta.tbl t WHERE workspace_id = {ws} \
           UNION ALL SELECT 'f:' || to_jsonb(f)::text FROM meta.field f WHERE workspace_id = {ws} \
           UNION ALL SELECT 'm:' || count(*) FROM meta.structure_migration WHERE workspace_id = {ws} \
         ) s"
    )))
    .fetch_one(owner)
    .await?)
}

/// Every non-system physical column has a catalog row and vice versa.
async fn consistent(owner: &PgPool, ws: i64, pending: &[String]) -> Result<i64> {
    Ok(sqlx::query_scalar(crate::q(&format!(
        "SELECT count(*) FROM ( \
           (SELECT t.physical_name, f.physical_column FROM meta.field f JOIN meta.tbl t ON t.id = f.tbl_id \
             WHERE f.workspace_id = {ws} \
            EXCEPT SELECT table_name::text, column_name::text FROM information_schema.columns \
             WHERE table_schema = 'ws_{ws}') \
           UNION ALL \
           (SELECT table_name::text, column_name::text FROM information_schema.columns \
             WHERE table_schema = 'ws_{ws}' AND column_name NOT IN \
               ('id', 'created_at', 'created_by', 'updated_at', 'updated_by', 'rev', 'search') \
               AND column_name <> ALL($1) \
            EXCEPT SELECT t.physical_name, f.physical_column FROM meta.field f JOIN meta.tbl t ON t.id = f.tbl_id \
             WHERE f.workspace_id = {ws}) \
         ) d"
    )))
    .bind(pending)
    .fetch_one(owner)
    .await?)
}

pub async fn atomic(p: &Pools) -> Result<()> {
    let (ws, things, _) = probe_ws(p, "atomic").await?;
    let n_field = field(&p.owner, things, "n").await?.0;
    let name_field = field(&p.owner, things, "name").await?.0;
    let batch = vec![
        Change::AddField {
            tbl: things,
            spec: FieldSpec::new("a", Kind::Text),
        },
        Change::AddField {
            tbl: things,
            spec: FieldSpec::new("b", Kind::Number).default("0").required(),
        },
        Change::CreateTable {
            name: "other".into(),
            fields: vec![
                FieldSpec::new("title", Kind::Text).searchable(),
                FieldSpec::link("thing", things),
            ],
        },
        Change::SetRequiredDirect { field: n_field },
        Change::BeginRetype {
            field: name_field,
            to: Kind::Number,
        },
        Change::TrashField { field: n_field },
        Change::AddIndex { field: n_field },
    ];
    let before = fingerprint(&p.owner, ws).await?;

    let dry = apply(
        &p.owner,
        ws,
        &batch,
        &Opts {
            dry_run: true,
            ..Opts::default()
        },
    )
    .await?;
    let steps = dry.steps.len();
    report(
        "dry run (apply, then ROLLBACK) leaves catalog and schema unchanged",
        fingerprint(&p.owner, ws).await? == before,
        &format!(
            "{steps} DDL steps planned, {} follow-up statements",
            dry.post.iter().map(|p| p.sqls.len()).sum::<usize>()
        ),
    );
    for (s, c) in &dry.steps {
        println!(
            "     plan | {c:?} | {}",
            s.chars().take(110).collect::<String>()
        );
    }

    let mut all_ok = true;
    for k in 0..steps {
        let o = Opts {
            fail_after: Some((k, FailMode::Error)),
            ..Opts::default()
        };
        let failed = apply(&p.owner, ws, &batch, &o).await.is_err();
        let same = fingerprint(&p.owner, ws).await? == before;
        if !(failed && same) {
            all_ok = false;
            report(
                &format!("injected error before step {k}"),
                false,
                &format!("failed={failed} unchanged={same}"),
            );
        }
    }
    report(
        "injected error before each DDL step: catalog and schema unchanged every time",
        all_ok,
        &format!("{steps} injection points"),
    );

    let o = Opts {
        fail_after: Some((steps / 2, FailMode::KillConnection)),
        ..Opts::default()
    };
    let failed = apply(&p.owner, ws, &batch, &o).await.is_err();
    report(
        "backend terminated mid-transaction: catalog and schema unchanged",
        failed && fingerprint(&p.owner, ws).await? == before,
        &format!("killed before step {}", steps / 2),
    );

    // A real DDL error late in the batch: NOT NULL column without default on a non-empty table.
    let mut bad = batch.clone();
    bad.push(Change::AddField {
        tbl: things,
        spec: FieldSpec::new("c", Kind::Text).required(),
    });
    let err = apply(&p.owner, ws, &bad, &Opts::default()).await.err();
    report(
        "real DDL error at the end of the batch: catalog and schema unchanged",
        err.is_some() && fingerprint(&p.owner, ws).await? == before,
        &err.map(|e| format!("{e:#}"))
            .unwrap_or_default()
            .chars()
            .take(140)
            .collect::<String>(),
    );

    // A change addressed at another workspace's field is refused by the catalog lookup.
    let other_ws = create_workspace(&p.owner, "atomic_other").await?;
    let err = apply(
        &p.owner,
        other_ws,
        &[Change::TrashField { field: n_field }],
        &Opts::default(),
    )
    .await
    .err();
    report(
        "change naming a field of another workspace is refused",
        err.is_some(),
        &err.map(|e| e.to_string()).unwrap_or_default(),
    );

    let out = apply(&p.owner, ws, &batch, &Opts::default()).await?;
    let after = fingerprint(&p.owner, ws).await?;
    let diff = consistent(&p.owner, ws, &out.notes).await?;
    report(
        "same batch without failure applies; catalog and physical columns agree",
        after != before && diff == 0 && out.post_errors.is_empty(),
        &format!(
            "{} steps, {} mismatches, tx {:.1} ms, post {:.1} ms, post errors {:?}",
            out.steps.len(),
            diff,
            out.tx_ms,
            out.post_ms,
            out.post_errors
        ),
    );
    let mig: (i64, String) = sqlx::query_as(
        "SELECT jsonb_array_length(statements)::bigint, status FROM meta.structure_migration WHERE id = $1",
    )
    .bind(out.migration_id)
    .fetch_one(&p.owner)
    .await?;
    report(
        "structure_migration row written with statements and snapshots",
        mig.0 as usize == out.steps.len(),
        &format!("{} statements, status {}", mig.0, mig.1),
    );
    Ok(())
}
