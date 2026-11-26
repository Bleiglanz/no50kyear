//! Conformance: hand-written vectors and random cases through the Rust
//! evaluator, the JS evaluator and PostgreSQL (three link strategies).

use crate::ast::{Compiler, Ctx, Expr, LinkStrategy, Record, Schema, Table, Ty, eval};
use crate::{Pools, exec, q, uid};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::Row;
use std::collections::HashMap;

#[derive(Clone, Serialize, Deserialize)]
struct Case {
    #[serde(default)]
    name: String,
    expr: Expr,
    record: Record,
    ctx: Ctx,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expect: Option<bool>,
}

fn schema() -> Schema {
    let mut s = HashMap::new();
    s.insert(
        "rec".to_string(),
        Table::new("v.rec")
            .field("a", "a", Ty::Text)
            .field("s", "s", Ty::Text)
            .field("n", "n", Ty::Number)
            .field("m", "m", Ty::Number)
            .field("b", "b", Ty::Bool)
            .field("d", "d", Ty::Date)
            .field("e", "e", Ty::Date)
            .field("o", "o", Ty::User)
            .link("p", "p", "tgt"),
    );
    s.insert(
        "tgt".to_string(),
        Table::new("v.tgt")
            .field("s", "s", Ty::Text)
            .field("n", "n", Ty::Number)
            .field("o", "o", Ty::User)
            .field("d", "d", Ty::Date),
    );
    s
}

// ---------------------------------------------------------------- random cases

struct Rng(u64);
impl Rng {
    fn n(&mut self, max: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % max as u64) as usize
    }
    fn pick<'a, T>(&mut self, v: &'a [T]) -> &'a T {
        &v[self.n(v.len())]
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.n(100) < percent
    }
}

const TEXTS: [&str; 8] = [
    "open",
    "done",
    "o'brien",
    "a\\b",
    "x'); DROP TABLE rec;--",
    "Zürich",
    "%_",
    "Open",
];
const NUMS: [f64; 7] = [-1.0, 0.0, 0.5, 1.0, 2.0, 10.0, 1000000.0];
const DATES: [&str; 6] = [
    "2026-11-19",
    "2026-11-20",
    "2026-11-21",
    "2026-12-31",
    "2027-01-01",
    "2024-02-29",
];
const ROLES: [&str; 4] = ["admin", "editor", "viewer", "r7"];

fn field(name: &str) -> Box<Expr> {
    Box::new(Expr::Field { name: name.into() })
}

fn lit(r: &mut Rng, ty: Ty) -> Expr {
    let value = match ty {
        Ty::Text => json!(r.pick(&TEXTS)),
        Ty::Number => json!(r.pick(&NUMS)),
        Ty::Bool => json!(r.chance(50)),
        Ty::Date => json!(r.pick(&DATES)),
        Ty::User => json!(uid(1 + r.n(3) as u64)),
    };
    Expr::Lit { ty, value }
}

fn fields_of(target: bool, ty: Ty) -> &'static [&'static str] {
    match (target, ty) {
        (false, Ty::Text) => &["a", "s"],
        (false, Ty::Number) => &["n", "m"],
        (false, Ty::Bool) => &["b"],
        (false, Ty::Date) => &["d", "e"],
        (false, Ty::User) => &["o"],
        (true, Ty::Text) => &["s"],
        (true, Ty::Number) => &["n"],
        (true, Ty::Bool) => &[],
        (true, Ty::Date) => &["d"],
        (true, Ty::User) => &["o"],
    }
}

fn atom(r: &mut Rng, target: bool) -> Expr {
    let tys = if target {
        vec![Ty::Text, Ty::Number, Ty::Date, Ty::User]
    } else {
        vec![Ty::Text, Ty::Number, Ty::Bool, Ty::Date, Ty::User]
    };
    let ty = *r.pick(&tys);
    let f = field(r.pick(fields_of(target, ty)));
    let other = |r: &mut Rng| -> Box<Expr> {
        Box::new(match ty {
            Ty::User if r.chance(60) => Expr::CurrentUser,
            Ty::Date if r.chance(40) => Expr::Today {
                offset_days: r.n(80) as i64 - 20,
            },
            _ if r.chance(25) => *field(r.pick(fields_of(target, ty))),
            _ => lit(r, ty),
        })
    };
    match r.n(10) {
        0 => Expr::IsEmpty { arg: f },
        1 => Expr::HasRole {
            roles: (0..1 + r.n(2))
                .map(|_| r.pick(&ROLES).to_string())
                .collect(),
        },
        2 | 3 if matches!(ty, Ty::Text | Ty::Number) => Expr::In {
            value: f,
            list: (0..r.n(4)).map(|_| lit(r, ty)).collect(),
        },
        4 | 5 if matches!(ty, Ty::Number | Ty::Date) => {
            let right = other(r);
            match r.n(4) {
                0 => Expr::Lt { left: f, right },
                1 => Expr::Le { left: f, right },
                2 => Expr::Gt { left: f, right },
                _ => Expr::Ge { left: f, right },
            }
        }
        6 => Expr::Ne {
            left: f,
            right: other(r),
        },
        _ => Expr::Eq {
            left: f,
            right: other(r),
        },
    }
}

fn expr(r: &mut Rng, depth: usize, target: bool) -> Expr {
    if depth == 0 {
        return atom(r, target);
    }
    match r.n(100) {
        0..=24 => Expr::And {
            args: (0..1 + r.n(3))
                .map(|_| expr(r, depth - 1, target))
                .collect(),
        },
        25..=49 => Expr::Or {
            args: (0..1 + r.n(3))
                .map(|_| expr(r, depth - 1, target))
                .collect(),
        },
        50..=64 => Expr::Not {
            arg: Box::new(expr(r, depth - 1, target)),
        },
        65..=79 if !target => Expr::Linked {
            via: "p".into(),
            cond: Box::new(expr(r, depth - 1, true)),
        },
        _ => atom(r, target),
    }
}

fn record(r: &mut Rng, target: bool) -> Record {
    let mut fields = HashMap::new();
    for ty in [Ty::Text, Ty::Number, Ty::Bool, Ty::Date, Ty::User] {
        for f in fields_of(target, ty) {
            let v = if r.chance(25) {
                Value::Null
            } else {
                match lit(r, ty) {
                    Expr::Lit { value, .. } => value,
                    _ => unreachable!(),
                }
            };
            fields.insert(f.to_string(), v);
        }
    }
    let mut linked = HashMap::new();
    if !target {
        linked.insert(
            "p".to_string(),
            if r.chance(20) {
                None
            } else {
                Some(Box::new(record(r, true)))
            },
        );
    }
    Record { fields, linked }
}

fn random_cases(n: u64) -> Vec<Case> {
    let mut r = Rng(0x2545F4914F6CDD1D);
    (0..n)
        .map(|i| Case {
            name: format!("random {i}"),
            expr: expr(&mut r, 3, false),
            record: record(&mut r, false),
            ctx: Ctx {
                user: uid(1 + r.n(3) as u64),
                roles: (0..r.n(3)).map(|_| r.pick(&ROLES).to_string()).collect(),
                today: r.pick(&DATES).to_string(),
            },
            expect: None,
        })
        .collect()
}

// ---------------------------------------------------------------- run

fn text(v: Option<&Value>) -> Option<String> {
    match v {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(other) => Some(other.to_string()),
    }
}

pub async fn run(p: &Pools, random: u64) -> Result<()> {
    let hand: Vec<Case> = serde_json::from_str(&std::fs::read_to_string("vectors.json")?)?;
    let n_hand = hand.len();
    let mut cases = hand;
    cases.extend(random_cases(random));

    // 1. Rust
    let rust: Vec<bool> = cases
        .iter()
        .map(|c| eval(&c.expr, &c.record, &c.ctx))
        .collect::<Result<_>>()?;

    // 2. JS
    let dir = std::env::temp_dir().join("s2");
    std::fs::create_dir_all(&dir)?;
    let file = dir.join("cases.json");
    std::fs::write(&file, serde_json::to_vec(&cases)?)?;
    let out = std::process::Command::new("node")
        .arg("ast.mjs")
        .arg(&file)
        .output()?;
    if !out.status.success() {
        bail!("node failed: {}", String::from_utf8_lossy(&out.stderr));
    }
    let js: Vec<bool> = serde_json::from_slice(&out.stdout)?;

    // 3. PostgreSQL
    exec(
        &p.owner,
        "DROP SCHEMA IF EXISTS v CASCADE; CREATE SCHEMA v; \
         CREATE TABLE v.tgt (id bigint PRIMARY KEY, s text, n numeric, o uuid, d date); \
         CREATE TABLE v.rec (id bigint PRIMARY KEY, a text, s text, n numeric, m numeric, b boolean, \
                             d date, e date, o uuid, p bigint REFERENCES v.tgt)",
    )
    .await?;
    let mut tx = p.owner.begin().await?;
    for (i, c) in cases.iter().enumerate() {
        let i = i as i64;
        let link = c.record.linked.get("p").and_then(|l| l.as_ref());
        if let Some(t) = link {
            sqlx::query("INSERT INTO v.tgt VALUES ($1, $2, $3::numeric, $4::uuid, $5::date)")
                .bind(i)
                .bind(text(t.fields.get("s")))
                .bind(text(t.fields.get("n")))
                .bind(text(t.fields.get("o")))
                .bind(text(t.fields.get("d")))
                .execute(&mut *tx)
                .await?;
        }
        let f = |k: &str| text(c.record.fields.get(k));
        sqlx::query(
            "INSERT INTO v.rec VALUES ($1, $2, $3, $4::numeric, $5::numeric, $6::boolean, \
                                       $7::date, $8::date, $9::uuid, $10)",
        )
        .bind(i)
        .bind(f("a"))
        .bind(f("s"))
        .bind(f("n"))
        .bind(f("m"))
        .bind(f("b"))
        .bind(f("d"))
        .bind(f("e"))
        .bind(f("o"))
        .bind(link.map(|_| i))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    let schema = schema();
    let strategies = [LinkStrategy::Exists, LinkStrategy::In, LinkStrategy::Array];
    let mut sql: Vec<Vec<bool>> = vec![vec![]; 3];
    let mut conn = p.owner.acquire().await?;
    for (i, c) in cases.iter().enumerate() {
        let mut tx = sqlx::Connection::begin(&mut *conn).await?;
        sqlx::query(
            "SELECT set_config('no50kyear.user_id', $1, true), set_config('no50kyear.roles', $2, true), \
                    set_config('no50kyear.today', $3, true)",
        )
        .bind(&c.ctx.user)
        .bind(c.ctx.roles.join(","))
        .bind(&c.ctx.today)
        .execute(&mut *tx)
        .await?;
        for (k, strategy) in strategies.iter().enumerate() {
            let pred = Compiler {
                schema: &schema,
                strategy: *strategy,
            }
            .predicate(&c.expr, "rec")?;
            let row = sqlx::raw_sql(q(format!(
                "SELECT coalesce(({pred}), false) FROM v.rec WHERE id = {i}"
            )))
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| anyhow::anyhow!("{e}\n{pred}"))?;
            sql[k].push(row.get::<bool, _>(0));
        }
        tx.commit().await?;
    }

    // compare
    let mut bad = 0;
    let mut wrong_expect = 0;
    for (i, c) in cases.iter().enumerate() {
        let got = [rust[i], js[i], sql[0][i], sql[1][i], sql[2][i]];
        let agree = got.iter().all(|g| *g == got[0]);
        let expected = c.expect.is_none_or(|e| e == got[0]);
        if !agree || !expected {
            bad += usize::from(!agree);
            wrong_expect += usize::from(agree && !expected);
            if bad + wrong_expect <= 8 {
                println!(
                    "MISMATCH {}: expect {:?} rust {} js {} sql exists/in/array {} {} {}\n  expr {}\n  record {}\n  ctx {}",
                    c.name,
                    c.expect,
                    got[0],
                    got[1],
                    got[2],
                    got[3],
                    got[4],
                    serde_json::to_string(&c.expr)?,
                    serde_json::to_string(&c.record)?,
                    serde_json::to_string(&c.ctx)?
                );
            }
        }
    }
    let trues = rust.iter().filter(|b| **b).count();
    println!(
        "vectors: {n_hand} hand-written + {random} random = {} cases; {} evaluate to true, {} to false",
        cases.len(),
        trues,
        cases.len() - trues
    );
    println!("evaluator disagreements (Rust / JS / SQL x3): {bad}");
    println!("hand-written vectors with a wrong expectation: {wrong_expect}");
    if bad + wrong_expect > 0 {
        bail!("conformance failed");
    }
    Ok(())
}
