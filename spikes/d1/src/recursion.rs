//! Policy recursion (Q33): which rule sets PostgreSQL refuses, and a check
//! on the rules that predicts it.

use crate::ast::{Compiler, Expr, LinkStrategy, Schema, Table, Ty, references};
use crate::{Pools, exec, q, uid};
use anyhow::{Result, bail};
use std::collections::HashMap;

pub struct Rules {
    pub read: Expr,
    pub edit: Expr,
}

/// PostgreSQL refuses a statement as soon as a table shows up again while its
/// own policies are being expanded, whichever policy led there. Expanding a
/// policy of table T reads the tables that condition refers to, and every such
/// access applies the *read* policy of the table read.
///
/// So: starting at T with the references of all its conditions, then following
/// read conditions only, no table of the current path may be reached again.
pub fn policy_cycles(rules: &HashMap<String, Rules>, schema: &Schema) -> Vec<Vec<String>> {
    let refs = |t: &str, e: &Expr| {
        let mut out = vec![];
        references(e, t, schema, &mut out);
        out
    };
    let read: HashMap<&str, Vec<String>> = rules
        .iter()
        .map(|(t, r)| (t.as_str(), refs(t, &r.read)))
        .collect();
    fn walk<'a>(
        t: &'a str,
        read: &'a HashMap<&str, Vec<String>>,
        path: &mut Vec<&'a str>,
        found: &mut Vec<Vec<String>>,
    ) {
        if let Some(i) = path.iter().position(|p| *p == t) {
            let mut cycle: Vec<String> = path[i..].iter().map(|s| s.to_string()).collect();
            cycle.push(t.to_string());
            found.push(cycle);
            return;
        }
        path.push(t);
        for next in read.get(t).into_iter().flatten() {
            walk(next, read, path, found);
        }
        path.pop();
    }
    let mut found = vec![];
    let mut tables: Vec<&String> = rules.keys().collect();
    tables.sort();
    for t in tables {
        let r = &rules[t];
        let mut first = refs(t, &r.read);
        first.extend(refs(t, &r.edit));
        let mut path = vec![t.as_str()];
        for next in &first {
            walk(next, &read, &mut path, &mut found);
        }
    }
    // One entry per cycle, whatever table the walk started from.
    let mut seen = std::collections::HashSet::new();
    found.retain(|c| {
        let mut key: Vec<&String> = c[..c.len() - 1].iter().collect();
        key.sort();
        seen.insert(format!("{key:?}"))
    });
    found
}

fn schema() -> Schema {
    let mut s = HashMap::new();
    s.insert(
        "a".to_string(),
        Table::new("r.a")
            .field("owner", "owner", Ty::User)
            .link("b", "b_id", "b")
            .link("parent", "parent", "a"),
    );
    s.insert(
        "b".to_string(),
        Table::new("r.b")
            .field("owner", "owner", Ty::User)
            .link("a", "a_id", "a")
            .link("c", "c_id", "c"),
    );
    s.insert(
        "c".to_string(),
        Table::new("r.c").field("owner", "owner", Ty::User),
    );
    s
}

fn mine() -> Expr {
    Expr::Eq {
        left: Box::new(Expr::Field {
            name: "owner".into(),
        }),
        right: Box::new(Expr::CurrentUser),
        ci: false,
    }
}
fn linked(via: &str, cond: Expr) -> Expr {
    Expr::Linked {
        via: via.into(),
        cond: Box::new(cond),
    }
}
fn linking(table: &str, via: &str, cond: Expr) -> Expr {
    Expr::AnyLinking {
        table: table.into(),
        via: via.into(),
        cond: Box::new(cond),
    }
}
fn always() -> Expr {
    Expr::Const { value: true }
}

pub async fn run(p: &Pools) -> Result<()> {
    let schema = schema();
    let me = uid(1);
    exec(
        &p.owner,
        &format!(
            "DROP SCHEMA IF EXISTS r CASCADE; CREATE SCHEMA r; GRANT USAGE ON SCHEMA r TO no50kyear_app; \
             CREATE TABLE r.c (id bigint PRIMARY KEY, owner uuid); \
             CREATE TABLE r.a (id bigint PRIMARY KEY, owner uuid, b_id bigint, parent bigint); \
             CREATE TABLE r.b (id bigint PRIMARY KEY, owner uuid, a_id bigint, c_id bigint); \
             INSERT INTO r.c VALUES (1, '{me}'); \
             INSERT INTO r.a VALUES (1, '{me}', 1, NULL), (2, '{me}', 1, 1); \
             INSERT INTO r.b VALUES (1, '{me}', 1, 1); \
             ALTER TABLE r.a ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY; \
             ALTER TABLE r.b ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY; \
             ALTER TABLE r.c ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY; \
             GRANT SELECT, UPDATE ON r.a, r.b, r.c TO no50kyear_app"
        ),
    )
    .await?;

    type Set = Vec<(&'static str, Expr, Expr)>; // table, read, edit
    let scenarios: Vec<(&str, Set)> = vec![
        (
            "a reads through b; b by owner",
            vec![
                ("a", linked("b", mine()), mine()),
                ("b", mine(), mine()),
                ("c", mine(), mine()),
            ],
        ),
        (
            "chain a → b → c",
            vec![
                ("a", linked("b", always()), mine()),
                ("b", linked("c", mine()), mine()),
                ("c", mine(), mine()),
            ],
        ),
        (
            "a and b read through each other",
            vec![
                ("a", linked("b", always()), mine()),
                ("b", linked("a", always()), mine()),
                ("c", mine(), mine()),
            ],
        ),
        (
            "a reads through its own parent",
            vec![
                ("a", linked("parent", mine()), mine()),
                ("b", mine(), mine()),
                ("c", mine(), mine()),
            ],
        ),
        (
            "parent visible if a child is; child visible if the parent is",
            vec![
                ("a", linking("b", "a", always()), mine()),
                ("b", linked("a", always()), mine()),
                ("c", mine(), mine()),
            ],
        ),
        (
            "a → b → c → a through three tables",
            vec![
                ("a", linked("b", always()), mine()),
                ("b", linked("c", always()), mine()),
                ("c", linking("a", "b", always()), mine()), // not a real link to c; only the reference matters here
            ],
        ),
        (
            "self reference only in the edit rule",
            vec![
                ("a", mine(), linked("parent", mine())),
                ("b", mine(), mine()),
                ("c", mine(), mine()),
            ],
        ),
        (
            "edit of a reads b, read of b reads a",
            vec![
                ("a", mine(), linked("b", always())),
                ("b", linked("a", always()), mine()),
                ("c", mine(), mine()),
            ],
        ),
        (
            "edit of c reads b; b and a read through each other",
            vec![
                ("a", linked("b", always()), mine()),
                ("b", linked("a", always()), mine()),
                ("c", mine(), linking("b", "c", always())),
            ],
        ),
        (
            "edit rules of a and b refer to each other",
            vec![
                ("a", mine(), linked("b", always())),
                ("b", mine(), linked("a", always())),
                ("c", mine(), mine()),
            ],
        ),
    ];

    println!(
        "| Rule set | Check | PostgreSQL, SELECT on every table | PostgreSQL, UPDATE on every table |"
    );
    println!("|---|---|---|---|");
    let mut wrong = 0;
    for (name, set) in scenarios {
        let rules: HashMap<String, Rules> = set
            .iter()
            .map(|(t, r, e)| {
                (
                    t.to_string(),
                    Rules {
                        read: r.clone(),
                        edit: e.clone(),
                    },
                )
            })
            .collect();
        let cycles = policy_cycles(&rules, &schema);
        let c = Compiler {
            schema: &schema,
            strategy: LinkStrategy::Array,
            broken: false,
        };
        let mut installed = true;
        for (t, r) in &rules {
            exec(
                &p.owner,
                &format!("DROP POLICY IF EXISTS p_r ON r.{t}; DROP POLICY IF EXISTS p_u ON r.{t}"),
            )
            .await?;
            // The three-table loop uses a reference the compiler refuses; install it by hand.
            let read = c
                .predicate(&r.read, t)
                .unwrap_or_else(|_| "id = ANY (ARRAY(SELECT x.b_id FROM r.a x))".into());
            let edit = c.predicate(&r.edit, t)?;
            let made = exec(
                &p.owner,
                &format!(
                    "CREATE POLICY p_r ON r.{t} FOR SELECT TO no50kyear_app USING ({read}); \
                     CREATE POLICY p_u ON r.{t} FOR UPDATE TO no50kyear_app USING ({edit})"
                ),
            )
            .await;
            installed &= made.is_ok();
        }
        let mut outcome = vec![];
        for sql in [
            "SELECT count(*) FROM r.a; SELECT count(*) FROM r.b; SELECT count(*) FROM r.c",
            "UPDATE r.a SET parent = parent; UPDATE r.b SET c_id = c_id; UPDATE r.c SET owner = owner",
        ] {
            let mut tx = p.app.begin().await?;
            sqlx::query("SELECT set_config('no50kyear.user_id', $1, true)")
                .bind(&me)
                .execute(&mut *tx)
                .await?;
            outcome.push(match sqlx::raw_sql(q(sql)).execute(&mut *tx).await {
                Ok(_) => "runs".to_string(),
                Err(e) if e.to_string().contains("infinite recursion") => {
                    "infinite recursion".to_string()
                }
                Err(e) => format!("error: {e}"),
            });
        }
        let pg_refuses = outcome.iter().any(|o| o != "runs");
        if pg_refuses == cycles.is_empty() || !installed {
            wrong += 1;
        }
        let verdict = if cycles.is_empty() {
            "accepted".to_string()
        } else {
            format!(
                "refused: {}",
                cycles
                    .iter()
                    .map(|c| c.join(" → "))
                    .collect::<Vec<_>>()
                    .join("; ")
            )
        };
        println!("| {name} | {verdict} | {} | {} |", outcome[0], outcome[1]);
    }
    println!("\nrule sets where the check and PostgreSQL disagree: {wrong}");
    if wrong > 0 {
        bail!("the cycle check does not predict PostgreSQL");
    }
    Ok(())
}
