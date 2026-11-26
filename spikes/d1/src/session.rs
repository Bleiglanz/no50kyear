//! Session validation inside the database (decision Q36): design check,
//! security checks and cost against the trusted-settings policies of S2.
//! Runs on the 10 M-row table of S2 (database no50kyear_s2, ws_1.t_tasks).

use crate::{S2_DB, exec, pool, q, uid};
use anyhow::{Result, bail};
use sqlx::{PgPool, Row};
use std::time::Instant;

const T: &str = "ws_1.t_tasks";
const ME: u64 = 0x249; // owns about 1 000 of the 10 M rows

/// Catalog side. `no50kyear_app` may execute the three functions and nothing else.
const DDL: &str = r#"
DROP SCHEMA IF EXISTS meta_d1 CASCADE;
CREATE SCHEMA meta_d1;
CREATE TABLE meta_d1.usr (id uuid PRIMARY KEY, tz text NOT NULL);
CREATE TABLE meta_d1.session (token_hash bytea PRIMARY KEY, user_id uuid NOT NULL REFERENCES meta_d1.usr,
                              expires_at timestamptz NOT NULL);
CREATE TABLE meta_d1.membership (ws bigint, user_id uuid REFERENCES meta_d1.usr, roles text[] NOT NULL,
                                 PRIMARY KEY (ws, user_id));

CREATE FUNCTION meta_d1.ctx_user() RETURNS uuid
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  SELECT s.user_id FROM meta_d1.session s
  WHERE s.token_hash = sha256(convert_to(current_setting('no50kyear.session', true), 'UTF8')) AND s.expires_at > now()
$$;
CREATE FUNCTION meta_d1.ctx_roles(ws bigint) RETURNS text[]
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  SELECT m.roles FROM meta_d1.session s JOIN meta_d1.membership m ON m.user_id = s.user_id AND m.ws = $1
  WHERE s.token_hash = sha256(convert_to(current_setting('no50kyear.session', true), 'UTF8')) AND s.expires_at > now()
$$;
CREATE FUNCTION meta_d1.ctx_today() RETURNS date
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  SELECT (now() AT TIME ZONE u.tz)::date FROM meta_d1.session s JOIN meta_d1.usr u ON u.id = s.user_id
  WHERE s.token_hash = sha256(convert_to(current_setting('no50kyear.session', true), 'UTF8')) AND s.expires_at > now()
$$;
-- The same lookup in PL/pgSQL, to compare the call overhead.
CREATE FUNCTION meta_d1.ctx_user_pl() RETURNS uuid
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
BEGIN
  RETURN (SELECT s.user_id FROM meta_d1.session s
          WHERE s.token_hash = sha256(convert_to(current_setting('no50kyear.session', true), 'UTF8')) AND s.expires_at > now());
END $$;
CREATE FUNCTION meta_d1.ctx_roles_pl(ws bigint) RETURNS text[]
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
BEGIN
  RETURN (SELECT m.roles FROM meta_d1.session s JOIN meta_d1.membership m ON m.user_id = s.user_id AND m.ws = $1
          WHERE s.token_hash = sha256(convert_to(current_setting('no50kyear.session', true), 'UTF8')) AND s.expires_at > now());
END $$;

REVOKE ALL ON SCHEMA meta_d1 FROM PUBLIC;
REVOKE ALL ON ALL FUNCTIONS IN SCHEMA meta_d1 FROM PUBLIC;
GRANT USAGE ON SCHEMA meta_d1 TO no50kyear_app, no50kyear_auth;
GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA meta_d1 TO no50kyear_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA meta_d1 TO no50kyear_auth;
"#;

fn policy(variant: &str) -> String {
    let cond = match variant {
        // S2: the server sets workspace, roles and user; the policy trusts them.
        "trusted" => "(SELECT current_setting('no50kyear.ws', true)) = '1' AND ( \
              (SELECT coalesce(string_to_array(current_setting('no50kyear.roles', true), ',') && ARRAY['admin'], false)) \
              OR ((SELECT coalesce(string_to_array(current_setting('no50kyear.roles', true), ',') && ARRAY['editor','viewer'], false)) \
                  AND created_by = (SELECT nullif(current_setting('no50kyear.user_id', true), '')::uuid)))"
            .to_string(),
        // The server sets only the token; the workspace is part of the policy text.
        "validated" | "validated_pl" => {
            let pl = if variant == "validated_pl" { "_pl" } else { "" };
            format!(
                "(SELECT coalesce(meta_d1.ctx_roles{pl}(1) && ARRAY['admin'], false)) \
                 OR ((SELECT coalesce(meta_d1.ctx_roles{pl}(1) && ARRAY['editor','viewer'], false)) \
                     AND created_by = (SELECT meta_d1.ctx_user{pl}()))"
            )
        }
        _ => unreachable!(),
    };
    format!(
        "DO $$ DECLARE p record; BEGIN FOR p IN SELECT polname FROM pg_policy WHERE polrelid = '{T}'::regclass LOOP \
           EXECUTE format('DROP POLICY %I ON {T}', p.polname); END LOOP; END $$; \
         CREATE POLICY p_all ON {T} FOR ALL TO no50kyear_app USING ({cond}) WITH CHECK ({cond})"
    )
}

struct Sess<'a> {
    token: Option<&'a str>,
    /// What an attacker could set by hand.
    forged: &'a [(&'a str, &'a str)],
}

async fn count(app: &PgPool, s: &Sess<'_>, sql: &str) -> Result<i64> {
    let mut tx = app.begin().await?;
    if let Some(t) = s.token {
        sqlx::query("SELECT set_config('no50kyear.session', $1, true)")
            .bind(t)
            .execute(&mut *tx)
            .await?;
    }
    for (k, v) in s.forged {
        sqlx::query("SELECT set_config($1, $2, true)")
            .bind(k)
            .bind(v)
            .execute(&mut *tx)
            .await?;
    }
    let n: i64 = sqlx::raw_sql(q(sql)).fetch_one(&mut *tx).await?.get(0);
    Ok(n)
}

async fn denied(app: &PgPool, sql: &str) -> Result<bool> {
    let mut tx = app.begin().await?;
    sqlx::query("SELECT set_config('no50kyear.session', 'tok-me', true)")
        .execute(&mut *tx)
        .await?;
    Ok(sqlx::raw_sql(q(sql)).execute(&mut *tx).await.is_err())
}

async fn security(owner: &PgPool, app: &PgPool) -> Result<usize> {
    exec(owner, &policy("validated")).await?;
    let mine = format!("SELECT count(*) FROM {T} WHERE created_by = '{}'", uid(ME));
    let other = format!(
        "SELECT count(*) FROM {T} WHERE created_by = '{}'",
        uid(ME + 1)
    );
    let own: i64 = sqlx::raw_sql(q(&mine)).fetch_one(owner).await?.get(0);
    let forged: &[(&str, &str)] = &[
        ("no50kyear.user_id", &uid(ME + 1)),
        ("no50kyear.roles", "admin"),
        ("no50kyear.ws", "1"),
    ];
    let (mut n, mut failed) = (0, 0);
    let mut check = |name: &str, ok: bool| {
        n += 1;
        failed += usize::from(!ok);
        println!("{} {name}", if ok { "ok  " } else { "FAIL" });
    };

    let s = |token| Sess { token, forged: &[] };
    check(
        "valid token: own rows visible",
        count(app, &s(Some("tok-me")), &mine).await? == own && own > 0,
    );
    check(
        "valid token: other user's rows hidden",
        count(app, &s(Some("tok-me")), &other).await? == 0,
    );
    check(
        "admin token: other rows visible",
        count(app, &s(Some("tok-admin")), &other).await? > 0,
    );
    check("no token: nothing", count(app, &s(None), &mine).await? == 0);
    check(
        "unknown token: nothing",
        count(app, &s(Some("guess")), &mine).await? == 0,
    );
    check(
        "empty token: nothing",
        count(app, &s(Some("")), &mine).await? == 0,
    );
    check(
        "expired token: nothing",
        count(app, &s(Some("tok-old")), &mine).await? == 0,
    );
    check(
        "token of a user of another workspace: nothing",
        count(app, &s(Some("tok-ws2")), &mine).await? == 0,
    );
    check(
        "no token, forged user / roles / ws settings: nothing",
        count(
            app,
            &Sess {
                token: None,
                forged,
            },
            &other,
        )
        .await?
            == 0,
    );
    check(
        "valid token, forged admin role and user id: still only own rows",
        count(
            app,
            &Sess {
                token: Some("tok-me"),
                forged,
            },
            &other,
        )
        .await?
            == 0
            && count(
                app,
                &Sess {
                    token: Some("tok-me"),
                    forged,
                },
                &mine,
            )
            .await?
                == own,
    );
    let hash: String = sqlx::query("SELECT encode(sha256(convert_to('tok-admin', 'UTF8')), 'hex')")
        .fetch_one(owner)
        .await?
        .get(0);
    check(
        "the token hash is not accepted as a token",
        count(app, &s(Some(&hash)), &other).await? == 0,
    );

    for (name, sql) in [
        ("read sessions", "SELECT * FROM meta_d1.session".to_string()),
        (
            "create a session for another user",
            format!("INSERT INTO meta_d1.session VALUES (sha256('x'), '{}', now() + interval '1 day')", uid(1)),
        ),
        ("extend an expired session", "UPDATE meta_d1.session SET expires_at = now() + interval '1 day'".into()),
        ("grant itself a role", "UPDATE meta_d1.membership SET roles = '{admin}'".into()),
        ("add a membership", format!("INSERT INTO meta_d1.membership VALUES (1, '{}', '{{admin}}')", uid(ME + 2))),
        ("read users", "SELECT * FROM meta_d1.usr".into()),
        (
            "replace the context function",
            "CREATE OR REPLACE FUNCTION meta_d1.ctx_user() RETURNS uuid LANGUAGE sql AS 'SELECT NULL::uuid'".into(),
        ),
        ("create a function in the schema", "CREATE FUNCTION meta_d1.x() RETURNS int LANGUAGE sql AS 'SELECT 1'".into()),
        ("drop the function", "DROP FUNCTION meta_d1.ctx_user()".into()),
        ("change the function's search path", "ALTER FUNCTION meta_d1.ctx_user() SET search_path = public".into()),
        ("shadow a table with a temporary one", "CREATE TEMP TABLE session (token_hash bytea, user_id uuid)".into()),
        ("become the owner", "SET ROLE no50kyear_owner".into()),
        ("become the auth role", "SET ROLE no50kyear_auth".into()),
        ("switch row security off", format!("SET LOCAL row_security = off; SELECT count(*) FROM {T}")),
        ("drop the policy", format!("DROP POLICY p_all ON {T}")),
    ] {
        check(&format!("app role cannot {name}"), denied(app, &sql).await?);
    }

    // The auth role can do what login needs, and no more than its tables.
    let auth = pool("no50kyear_auth", "auth", S2_DB, 1).await?;
    check(
        "auth role can create and remove a session",
        exec(&auth, &format!("INSERT INTO meta_d1.session VALUES (sha256('tmp'), '{}', now() + interval '1 hour')", uid(ME)))
            .await
            .is_ok()
            && count(app, &s(Some("x")), "SELECT 1::bigint").await? == 1
            && exec(&auth, "DELETE FROM meta_d1.session WHERE token_hash = sha256('tmp')").await? == 1,
    );
    check(
        "auth role cannot read user tables",
        exec(&auth, &format!("SELECT count(*) FROM {T}"))
            .await
            .is_err(),
    );
    println!("session security checks: {} of {n} pass", n - failed);
    Ok(failed)
}

// ---------------------------------------------------------------- cost

enum Ctx {
    Trusted,
    Token,
}

/// Median and 95th percentile of one request: BEGIN, set the context, one statement, COMMIT.
async fn request(app: &PgPool, ctx: &Ctx, sql: &str, n: usize) -> Result<(f64, f64)> {
    let mut conn = app.acquire().await?;
    let mut t = Vec::with_capacity(n);
    let me = uid(ME);
    for i in 0..n + 50 {
        let t0 = Instant::now();
        let mut tx = sqlx::Connection::begin(&mut *conn).await?;
        match ctx {
            Ctx::Trusted => sqlx::query(
                "SELECT set_config('no50kyear.ws', '1', true), set_config('no50kyear.user_id', $1, true), \
                        set_config('no50kyear.roles', 'editor', true)",
            )
            .bind(&me)
            .execute(&mut *tx)
            .await?,
            Ctx::Token => {
                sqlx::query("SELECT set_config('no50kyear.session', 'tok-me', true)")
                    .execute(&mut *tx)
                    .await?
            }
        };
        sqlx::query(q(sql)).fetch_all(&mut *tx).await?;
        tx.commit().await?;
        if i >= 50 {
            t.push(t0.elapsed().as_secs_f64() * 1e6);
        }
    }
    t.sort_by(f64::total_cmp);
    Ok((t[t.len() / 2], t[t.len() * 95 / 100]))
}

async fn cost(owner: &PgPool, app: &PgPool) -> Result<()> {
    let me = uid(ME);
    let statements = [
        ("no table (SELECT 1)", "SELECT 1".to_string()),
        (
            "one row by id",
            format!("SELECT f_title FROM {T} WHERE id = 4711"),
        ),
        (
            "page of own rows (condition repeated)",
            format!("SELECT id, f_title FROM {T} WHERE created_by = '{me}' ORDER BY id LIMIT 50"),
        ),
        (
            "update one own row",
            format!(
                "UPDATE {T} SET rev = rev + 1 WHERE id = (SELECT min(id) FROM {T} WHERE created_by = '{me}')"
            ),
        ),
        (
            "count own rows (about 1 000)",
            format!("SELECT count(*) FROM {T} WHERE created_by = '{me}'"),
        ),
    ];
    println!(
        "\n| Statement | trusted settings | validated, SQL functions | validated, PL/pgSQL functions |"
    );
    println!("|---|---|---|---|");
    let mut rows: Vec<Vec<String>> = statements
        .iter()
        .map(|(n, _)| vec![n.to_string()])
        .collect();
    for (variant, ctx) in [
        ("trusted", Ctx::Trusted),
        ("validated", Ctx::Token),
        ("validated_pl", Ctx::Token),
    ] {
        exec(owner, &policy(variant)).await?;
        for (i, (_, sql)) in statements.iter().enumerate() {
            let (med, p95) = request(app, &ctx, sql, 2000).await?;
            rows[i].push(format!("{med:.0} µs (p95 {p95:.0})"));
        }
    }
    for r in rows {
        println!("| {} |", r.join(" | "));
    }

    // The bare lookup, and proof that a statement evaluates each lookup once.
    exec(owner, &policy("validated")).await?;
    let mut tx = app.begin().await?;
    sqlx::query("SELECT set_config('no50kyear.session', 'tok-me', true)")
        .execute(&mut *tx)
        .await?;
    for f in [
        "ctx_user()",
        "ctx_roles(1)",
        "ctx_user_pl()",
        "ctx_roles_pl(1)",
    ] {
        let t0 = Instant::now();
        sqlx::raw_sql(q(format!(
            "SELECT count(meta_d1.{f}) FROM generate_series(1, 20000)"
        )))
        .execute(&mut *tx)
        .await?;
        println!(
            "call of meta_d1.{f}: {:.1} µs",
            t0.elapsed().as_secs_f64() * 1e6 / 20000.0
        );
    }
    let plan: Vec<String> = sqlx::raw_sql(q(format!(
        "EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF, BUFFERS OFF) SELECT count(*) FROM {T} WHERE created_by = '{me}'"
    )))
    .fetch_all(&mut *tx)
    .await?
    .iter()
    .map(|r| r.get::<String, _>(0))
    .collect();
    println!(
        "\nplan of the count under the validated policy:\n```\n{}\n```",
        plan.join("\n")
    );
    Ok(())
}

/// any_linking: correlated EXISTS against the uncorrelated array form.
async fn reverse_hop(owner: &PgPool) -> Result<()> {
    println!("\n| Projects page, filter on their tasks | EXISTS | = ANY (ARRAY(…)) |");
    println!("|---|---|---|");
    for (name, cond) in [
        (
            "task created by one user (about 1 000 of 10 M tasks)",
            format!("c.created_by = '{}'", uid(ME)),
        ),
        (
            "task with status 'open' (about 2 M tasks)",
            "c.f_status = 'open'".to_string(),
        ),
        (
            "task with a title no task has",
            "c.f_status = 'nonexistent'".to_string(),
        ),
    ] {
        let forms = [
            format!("EXISTS (SELECT 1 FROM {T} c WHERE c.f_project = p.id AND {cond})"),
            format!(
                "p.id = ANY (ARRAY(SELECT c.f_project FROM {T} c WHERE c.f_project IS NOT NULL AND {cond}))"
            ),
        ];
        let mut cells = vec![];
        for f in forms {
            let sql =
                format!("SELECT p.id FROM ws_1.t_projects p WHERE {f} ORDER BY p.id LIMIT 50");
            let mut best = f64::MAX;
            for _ in 0..3 {
                let t0 = Instant::now();
                sqlx::raw_sql(q(&sql)).fetch_all(owner).await?;
                best = best.min(t0.elapsed().as_secs_f64() * 1e3);
            }
            cells.push(format!("{best:.1} ms"));
        }
        println!("| {name} | {} |", cells.join(" | "));
    }
    Ok(())
}

pub async fn run() -> Result<()> {
    let admin = pool("postgres", "no50kyear", "postgres", 1).await?;
    exec(
        &admin,
        "DO $$ BEGIN IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'no50kyear_auth') THEN \
           CREATE ROLE no50kyear_auth LOGIN PASSWORD 'auth'; END IF; END $$",
    )
    .await?;
    let owner = pool("no50kyear_owner", "owner", S2_DB, 2).await?;
    let app = pool("no50kyear_app", "app", S2_DB, 2).await?;
    exec(&owner, DDL).await?;
    exec(&owner, &format!("GRANT SELECT, UPDATE ON {T} TO no50kyear_app")).await?;
    let (me, adm, ws2) = (uid(ME), uid(1), uid(ME + 5));
    exec(
        &owner,
        &format!(
            "INSERT INTO meta_d1.usr VALUES ('{me}', 'Europe/Berlin'), ('{adm}', 'UTC'), ('{ws2}', 'UTC'); \
             INSERT INTO meta_d1.membership VALUES (1, '{me}', '{{editor}}'), (1, '{adm}', '{{admin}}'), (2, '{ws2}', '{{admin}}'); \
             INSERT INTO meta_d1.session VALUES \
               (sha256('tok-me'), '{me}', now() + interval '1 day'), \
               (sha256('tok-admin'), '{adm}', now() + interval '1 day'), \
               (sha256('tok-ws2'), '{ws2}', now() + interval '1 day'), \
               (sha256('tok-old'), '{me}', now() - interval '1 minute'); \
             INSERT INTO meta_d1.session SELECT sha256(convert_to('filler-' || g, 'UTF8')), '{me}', now() + interval '1 day' \
               FROM generate_series(1, 100000) g; \
             ANALYZE meta_d1.session, meta_d1.membership, meta_d1.usr"
        ),
    )
    .await?;
    let failed = security(&owner, &app).await?;
    cost(&owner, &app).await?;
    reverse_hop(&owner).await?;
    if failed > 0 {
        bail!("{failed} security checks failed");
    }
    Ok(())
}
