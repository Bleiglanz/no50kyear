//! Statements a compromised or buggy application layer could send as
//! no50kyear_app, and what the generated policies do with them.

use crate::ast::{Expr, LinkStrategy, Schema, Table, Ty};
use crate::{DB, Pools, Rules, Session, exec, policies, pool, q, set_ctx, uid};
use anyhow::Result;
use futures_util::StreamExt;
use serde_json::json;
use sqlx::PgPool;
use std::collections::HashMap;

fn schema() -> Schema {
    let mut s = HashMap::new();
    s.insert(
        "docs".to_string(),
        Table::new("ws_2.t_docs")
            .field("created_by", "created_by", Ty::User)
            .field("title", "f_title", Ty::Text)
            .field("status", "f_status", Ty::Text)
            .field("code", "f_code", Ty::Text),
    );
    s.insert(
        "notes".to_string(),
        Table::new("ws_2.t_notes")
            .field("created_by", "created_by", Ty::User)
            .field("text", "f_text", Ty::Text)
            .link("doc", "f_doc", "docs"),
    );
    s
}

fn f(name: &str) -> Box<Expr> {
    Box::new(Expr::Field { name: name.into() })
}
fn t(v: &str) -> Box<Expr> {
    Box::new(Expr::Lit {
        ty: Ty::Text,
        value: json!(v),
    })
}
fn mine() -> Expr {
    Expr::Eq {
        left: f("created_by"),
        right: Box::new(Expr::CurrentUser),
    }
}

enum Got {
    Count(i64),
    Affected(u64),
    Err(String),
}

enum Want {
    Count(i64),
    Affected(u64),
    Denied,
}

struct T<'a> {
    app: &'a PgPool,
    pass: u32,
    fail: u32,
}

impl T<'_> {
    async fn count(&self, s: &Session<'_>, sql: &str) -> Got {
        let r: Result<i64> = async {
            let mut tx = self.app.begin().await?;
            set_ctx(&mut tx, s).await?;
            let n = sqlx::query_scalar(q(sql)).fetch_one(&mut *tx).await?;
            tx.rollback().await?;
            Ok(n)
        }
        .await;
        r.map(Got::Count)
            .unwrap_or_else(|e| Got::Err(e.to_string()))
    }

    /// Runs the statements in one transaction and rolls back; reports the last one.
    async fn write(&self, s: &Session<'_>, sql: &[&str]) -> Got {
        let r: Result<u64> = async {
            let mut tx = self.app.begin().await?;
            set_ctx(&mut tx, s).await?;
            let mut n = 0;
            for stmt in sql {
                n = sqlx::raw_sql(q(stmt))
                    .execute(&mut *tx)
                    .await?
                    .rows_affected();
            }
            tx.rollback().await?;
            Ok(n)
        }
        .await;
        r.map(Got::Affected)
            .unwrap_or_else(|e| Got::Err(e.to_string()))
    }

    fn check(&mut self, name: &str, got: Got, want: Want) {
        let (ok, detail) = match (&got, &want) {
            (Got::Count(a), Want::Count(b)) => (a == b, format!("{a} rows (expected {b})")),
            (Got::Affected(a), Want::Affected(b)) => {
                (a == b, format!("{a} rows affected (expected {b})"))
            }
            (Got::Err(e), Want::Denied) => (true, short(e)),
            (Got::Err(e), _) => (false, format!("unexpected error: {}", short(e))),
            (Got::Count(a), _) => (false, format!("{a} rows, expected a refusal")),
            (Got::Affected(a), _) => (
                false,
                format!("{a} rows affected, expected a refusal or another count"),
            ),
        };
        if ok {
            self.pass += 1
        } else {
            self.fail += 1
        }
        println!("{} | {name} | {detail}", if ok { "PASS" } else { "FAIL" });
    }
}

fn short(e: &str) -> String {
    e.replace("error returned from database: ", "")
        .split(" at line")
        .next()
        .unwrap_or("")
        .to_string()
}

fn info(name: &str, detail: &str) {
    println!("INFO | {name} | {detail}");
}

async fn install(p: &Pools, s: &Schema, table: &str, rules: &Rules) -> Result<()> {
    let sql_name = &s[table].sql_name;
    for pol in ["p_select", "p_insert", "p_update", "p_delete"] {
        exec(
            &p.owner,
            &format!("DROP POLICY IF EXISTS {pol} ON {sql_name}"),
        )
        .await?;
    }
    for sql in policies(s, table, 2, rules, LinkStrategy::Exists)? {
        exec(&p.owner, &sql).await?;
    }
    Ok(())
}

pub async fn run(p: &Pools) -> Result<()> {
    let (a, b, v, adm) = (uid(1), uid(2), uid(3), uid(4));
    exec(
        &p.owner,
        &format!(
            "DROP SCHEMA IF EXISTS ws_2 CASCADE; DROP SCHEMA IF EXISTS ws_2_v CASCADE; DROP SCHEMA IF EXISTS meta CASCADE; \
             CREATE SCHEMA ws_2; CREATE SCHEMA ws_2_v; CREATE SCHEMA meta; \
             GRANT USAGE ON SCHEMA ws_2, ws_2_v, meta TO no50kyear_app; \
             CREATE TABLE ws_2.t_docs (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, created_by uuid NOT NULL, \
               rev bigint NOT NULL DEFAULT 1, f_title text, f_status text, f_code text UNIQUE); \
             CREATE TABLE ws_2.t_notes (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, created_by uuid NOT NULL, \
               rev bigint NOT NULL DEFAULT 1, f_doc bigint REFERENCES ws_2.t_docs, f_text text); \
             ALTER TABLE ws_2.t_docs ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY; \
             ALTER TABLE ws_2.t_notes ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY; \
             GRANT SELECT, DELETE ON ws_2.t_docs, ws_2.t_notes TO no50kyear_app; \
             GRANT INSERT (created_by, f_title, f_status, f_code), UPDATE (rev, f_title, f_status, f_code) ON ws_2.t_docs TO no50kyear_app; \
             GRANT INSERT (created_by, f_doc, f_text), UPDATE (rev, f_doc, f_text) ON ws_2.t_notes TO no50kyear_app; \
             CREATE VIEW ws_2_v.docs WITH (security_invoker = true) AS \
               SELECT id, created_by, f_title AS title, f_status AS status FROM ws_2.t_docs; \
             GRANT SELECT ON ws_2_v.docs TO no50kyear_app; \
             INSERT INTO ws_2.t_docs (created_by, f_title, f_status, f_code) VALUES \
               ('{a}', 'a1', 'private', 'A1'), ('{a}', 'a2', 'public', 'A2'), ('{a}', 'a3', 'locked', 'A3'), \
               ('{b}', 'B-SECRET', 'private', 'B1'), ('{b}', 'b2', 'public', 'B2'); \
             CREATE TABLE meta.tbl (id bigint PRIMARY KEY, workspace_id bigint NOT NULL, internal_name text); \
             ALTER TABLE meta.tbl ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY; \
             CREATE POLICY p_ws ON meta.tbl FOR SELECT TO no50kyear_app \
               USING (workspace_id::text = current_setting('no50kyear.ws', true)); \
             GRANT SELECT ON meta.tbl TO no50kyear_app; \
             INSERT INTO meta.tbl VALUES (1, 2, 'docs'), (2, 2, 'notes'), (3, 3, 'other'); \
             ANALYZE ws_2.t_docs"
        ),
    )
    .await?;

    let s = schema();
    let docs_rules = Rules {
        read_roles: vec!["editor", "viewer"],
        write_roles: vec!["editor"],
        read: Expr::Or {
            args: vec![
                mine(),
                Expr::Eq {
                    left: f("status"),
                    right: t("public"),
                },
            ],
        },
        create: mine(),
        edit: Expr::And {
            args: vec![
                mine(),
                Expr::Ne {
                    left: f("status"),
                    right: t("locked"),
                },
            ],
        },
        delete: mine(),
    };
    install(p, &s, "docs", &docs_rules).await?;
    for sql in policies(&s, "docs", 2, &docs_rules, LinkStrategy::Exists)? {
        println!("     policy | {sql}");
    }

    let sa = Session {
        ws: "2",
        user: &a,
        roles: "editor",
    };
    let sb = Session {
        ws: "2",
        user: &b,
        roles: "editor",
    };
    let sv = Session {
        ws: "2",
        user: &v,
        roles: "viewer",
    };
    let sadm = Session {
        ws: "2",
        user: &adm,
        roles: "admin",
    };
    let none = Session {
        ws: "",
        user: "",
        roles: "",
    };
    let other_ws = Session {
        ws: "3",
        user: &a,
        roles: "editor",
    };
    let other_admin = Session {
        ws: "3",
        user: &adm,
        roles: "admin",
    };
    let norole = Session {
        ws: "2",
        user: &a,
        roles: "",
    };
    let d = "ws_2.t_docs";
    let cnt = format!("SELECT count(*) FROM {d}");
    let mut x = T {
        app: &p.app,
        pass: 0,
        fail: 0,
    };

    // read
    x.check(
        "A reads: own rows and public rows",
        x.count(&sa, &cnt).await,
        Want::Count(4),
    );
    x.check(
        "B reads: own rows and public rows",
        x.count(&sb, &cnt).await,
        Want::Count(3),
    );
    x.check(
        "viewer reads: public rows only",
        x.count(&sv, &cnt).await,
        Want::Count(2),
    );
    x.check(
        "workspace admin reads everything",
        x.count(&sadm, &cnt).await,
        Want::Count(5),
    );
    x.check(
        "no session context: nothing",
        x.count(&none, &cnt).await,
        Want::Count(0),
    );
    x.check(
        "A with another workspace's context: nothing",
        x.count(&other_ws, &cnt).await,
        Want::Count(0),
    );
    x.check(
        "admin of another workspace: nothing",
        x.count(&other_admin, &cnt).await,
        Want::Count(0),
    );
    x.check(
        "member without any role: nothing",
        x.count(&norole, &cnt).await,
        Want::Count(0),
    );
    x.check(
        "A through the readable view",
        x.count(&sa, "SELECT count(*) FROM ws_2_v.docs").await,
        Want::Count(4),
    );
    x.check(
        "A filters on a hidden row's value",
        x.count(&sa, &format!("{cnt} WHERE f_title = 'B-SECRET'"))
            .await,
        Want::Count(0),
    );
    x.check(
        "A locks a hidden row with SELECT ... FOR UPDATE",
        x.count(
            &sa,
            &format!("SELECT count(*) FROM (SELECT 1 FROM {d} WHERE id = 4 FOR UPDATE) s"),
        )
        .await,
        Want::Count(0),
    );
    x.check(
        "SET row_security = off does not bypass, it refuses",
        x.write(&sa, &["SET LOCAL row_security = off", &cnt]).await,
        Want::Denied,
    );

    // update
    let upd = |cond: &str| format!("UPDATE {d} SET f_title = 'changed' WHERE {cond}");
    x.check(
        "A updates B's hidden row",
        x.write(&sa, &[&upd("id = 4")]).await,
        Want::Affected(0),
    );
    x.check(
        "A updates B's public row (visible, not editable)",
        x.write(&sa, &[&upd("id = 5")]).await,
        Want::Affected(0),
    );
    x.check(
        "A updates own locked row",
        x.write(&sa, &[&upd("id = 3")]).await,
        Want::Affected(0),
    );
    x.check(
        "A updates own row",
        x.write(&sa, &[&upd("id = 1")]).await,
        Want::Affected(1),
    );
    x.check(
        "A updates all rows: only the editable ones change",
        x.write(&sa, &[&upd("true")]).await,
        Want::Affected(2),
    );
    x.check(
        "A locks own row (allowed: the edit condition applies to the old row)",
        x.write(
            &sa,
            &[&format!("UPDATE {d} SET f_status = 'locked' WHERE id = 1")],
        )
        .await,
        Want::Affected(1),
    );
    x.check(
        "A changes created_by of own row",
        x.write(
            &sa,
            &[&format!("UPDATE {d} SET created_by = '{b}' WHERE id = 1")],
        )
        .await,
        Want::Denied,
    );
    x.check(
        "A changes the id of own row",
        x.write(&sa, &[&format!("UPDATE {d} SET id = 999 WHERE id = 1")])
            .await,
        Want::Denied,
    );
    x.check(
        "viewer updates a public row",
        x.write(&sv, &[&upd("id = 2")]).await,
        Want::Affected(0),
    );

    // insert
    let ins = |who: &str, code: &str| {
        format!(
            "INSERT INTO {d} (created_by, f_title, f_status, f_code) VALUES ('{who}', 'new', 'private', '{code}')"
        )
    };
    x.check(
        "A inserts own row",
        x.write(&sa, &[&ins(&a, "N1")]).await,
        Want::Affected(1),
    );
    x.check(
        "A inserts own row with RETURNING",
        x.write(&sa, &[&format!("{} RETURNING id", ins(&a, "N2"))])
            .await,
        Want::Affected(1),
    );
    x.check(
        "A inserts a row as B",
        x.write(&sa, &[&ins(&b, "N3")]).await,
        Want::Denied,
    );
    x.check(
        "viewer inserts own row",
        x.write(&sv, &[&ins(&v, "N4")]).await,
        Want::Denied,
    );
    x.check(
        "no context inserts",
        x.write(&none, &[&ins(&a, "N5")]).await,
        Want::Denied,
    );
    x.check(
        "A upserts onto B's hidden row via the unique code",
        x.write(
            &sa,
            &[&format!(
                "{} ON CONFLICT (f_code) DO UPDATE SET f_title = 'stolen'",
                ins(&a, "B1")
            )],
        )
        .await,
        Want::Denied,
    );

    // delete and other statements
    let del = |id: i64| format!("DELETE FROM {d} WHERE id = {id}");
    x.check(
        "A deletes B's hidden row",
        x.write(&sa, &[&del(4)]).await,
        Want::Affected(0),
    );
    x.check(
        "A deletes B's public row",
        x.write(&sa, &[&del(5)]).await,
        Want::Affected(0),
    );
    x.check(
        "A deletes own row",
        x.write(&sa, &[&del(1)]).await,
        Want::Affected(1),
    );
    x.check(
        "viewer deletes a public row",
        x.write(&sv, &[&del(2)]).await,
        Want::Affected(0),
    );
    x.check(
        "A truncates",
        x.write(&sa, &[&format!("TRUNCATE {d}")]).await,
        Want::Denied,
    );

    // COPY
    let copy_out: Result<i64> = async {
        let mut tx = p.app.begin().await?;
        set_ctx(&mut tx, &sa).await?;
        let mut lines = 0;
        {
            let mut out = tx.copy_out_raw(&format!("COPY {d} TO STDOUT")).await?;
            while let Some(chunk) = out.next().await {
                lines += chunk?.iter().filter(|c| **c == b'\n').count() as i64;
            }
        }
        tx.rollback().await?;
        Ok(lines)
    }
    .await;
    x.check(
        "A exports with COPY TO: visible rows only",
        copy_out
            .map(Got::Count)
            .unwrap_or_else(|e| Got::Err(e.to_string())),
        Want::Count(4),
    );
    let copy_in: Result<u64> = async {
        let mut tx = p.app.begin().await?;
        set_ctx(&mut tx, &sa).await?;
        let mut cin = tx
            .copy_in_raw(&format!(
                "COPY {d} (created_by, f_title, f_status, f_code) FROM STDIN"
            ))
            .await?;
        cin.send(format!("{b}\tforged\tprivate\tC1\n").as_bytes())
            .await?;
        let n = cin.finish().await?;
        tx.rollback().await?;
        Ok(n)
    }
    .await;
    x.check(
        "A imports a row as B with COPY FROM",
        copy_in
            .map(Got::Affected)
            .unwrap_or_else(|e| Got::Err(e.to_string())),
        Want::Denied,
    );

    // catalog table with a workspace policy (Q6)
    x.check(
        "meta.tbl: A sees the tables of workspace 2 only",
        x.count(&sa, "SELECT count(*) FROM meta.tbl").await,
        Want::Count(2),
    );
    x.check(
        "meta.tbl: no context sees nothing",
        x.count(&none, "SELECT count(*) FROM meta.tbl").await,
        Want::Count(0),
    );

    // statistics
    x.check(
        "pg_stats hides column statistics of an RLS table",
        x.count(
            &sa,
            "SELECT count(*) FROM pg_stats WHERE schemaname = 'ws_2' AND tablename = 't_docs'",
        )
        .await,
        Want::Count(0),
    );

    // temporary objects and leaky functions
    x.check(
        "A creates a temporary table (TEMPORARY revoked from PUBLIC)",
        x.write(&sa, &["CREATE TEMP TABLE sink (t text)"]).await,
        Want::Denied,
    );
    let admin = pool("postgres", "no50kyear", DB, 1).await?;
    exec(
        &admin,
        &format!("GRANT TEMPORARY ON DATABASE {DB} TO no50kyear_app"),
    )
    .await?;
    let app2 = pool("no50kyear_app", "app", DB, 1).await?;
    let leak: Result<(i64, i64)> = async {
        let mut tx = app2.begin().await?;
        set_ctx(&mut tx, &sa).await?;
        sqlx::raw_sql(q(format!(
            "CREATE TEMP TABLE sink (t text); \
             CREATE FUNCTION pg_temp.leak(text) RETURNS boolean LANGUAGE plpgsql COST 0.0000001 AS \
               $f$ BEGIN INSERT INTO sink VALUES ($1); RETURN true; END $f$; \
             SELECT count(*) FROM {d} WHERE pg_temp.leak(f_title)"
        )))
        .execute(&mut *tx)
        .await?;
        let r: (i64, i64) =
            sqlx::query_as("SELECT count(*), count(*) FILTER (WHERE t = 'B-SECRET') FROM sink")
                .fetch_one(&mut *tx)
                .await?;
        tx.rollback().await?;
        Ok(r)
    }
    .await;
    exec(
        &admin,
        &format!("REVOKE TEMPORARY ON DATABASE {DB} FROM no50kyear_app"),
    )
    .await?;
    match leak {
        Ok((seen, secret)) => x.check(
            &format!("with TEMPORARY granted: a zero-cost function in WHERE saw {seen} titles; hidden ones among them"),
            Got::Count(secret),
            Want::Count(0),
        ),
        Err(e) => x.check("leaky function test", Got::Err(e.to_string()), Want::Count(0)),
    }

    // known side channels: reported, not prevented by RLS
    match x.write(&sa, &[&ins(&a, "B1")]).await {
        Got::Err(e) => info(
            "unique constraint reveals that a hidden row has code 'B1'",
            &short(&e),
        ),
        _ => info("unique constraint side channel", "not reproduced"),
    }
    let n: Got = x
        .count(
            &sa,
            "SELECT reltuples::bigint FROM pg_class WHERE oid = 'ws_2.t_docs'::regclass",
        )
        .await;
    if let Got::Count(n) = n {
        info(
            "pg_class.reltuples reveals the total row count estimate",
            &format!("{n} (A may read 4)"),
        );
    }

    // links: the FK does not check visibility
    let notes_rules = |create: Expr| Rules {
        read_roles: vec!["editor", "viewer"],
        write_roles: vec!["editor"],
        read: Expr::Const { value: true },
        create,
        edit: mine(),
        delete: mine(),
    };
    let note = |doc: i64| {
        format!("INSERT INTO ws_2.t_notes (created_by, f_doc, f_text) VALUES ('{a}', {doc}, 'n')")
    };
    install(p, &s, "notes", &notes_rules(mine())).await?;
    match x.write(&sa, &[&note(4)]).await {
        Got::Affected(n) => info(
            "create rule 'created_by = me' only: A links a note to B's hidden doc",
            &format!("{n} row inserted; the foreign key does not check visibility"),
        ),
        Got::Err(e) => info("link to hidden row", &short(&e)),
        _ => {}
    }
    let visible_link = Expr::And {
        args: vec![
            mine(),
            Expr::Linked {
                via: "doc".into(),
                cond: Box::new(Expr::Const { value: true }),
            },
        ],
    };
    install(p, &s, "notes", &notes_rules(visible_link)).await?;
    x.check(
        "create rule + linked(doc, always): A links a note to B's hidden doc",
        x.write(&sa, &[&note(4)]).await,
        Want::Denied,
    );
    x.check(
        "create rule + linked(doc, always): A links a note to a visible doc",
        x.write(&sa, &[&note(5)]).await,
        Want::Affected(1),
    );

    println!("security: {} passed, {} failed", x.pass, x.fail);
    if x.fail > 0 {
        anyhow::bail!("security checks failed");
    }
    Ok(())
}
