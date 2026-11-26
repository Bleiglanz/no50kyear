//! Conformance: hand-written vectors and random cases through the Rust
//! evaluator, the JS evaluator and PostgreSQL (both link strategies).

use crate::ast::{
    Compiler, Ctx, Eval, Expr, FieldType, LinkStrategy, Record, Schema, Table, Ty, Types, Unit,
};
use crate::{Pools, exec, q, uid};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::Row;
use std::collections::HashMap;

pub const SPEC: &str = "../../docs/spec/expression-ast-v1.vectors.json";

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

/// The vectors file: the field types the cases rely on, then the cases.
#[derive(Serialize, Deserialize)]
struct File {
    v: u32,
    types: Types,
    table: String,
    cases: Vec<Case>,
}

pub fn schema() -> Schema {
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
            .field("t", "t", Ty::Time)
            .field("ts", "ts", Ty::Datetime)
            .field("o", "o", Ty::User)
            .field("c", "c", Ty::Choice)
            .field("mc", "mc", Ty::Multi)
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
    s.insert(
        "chd".to_string(),
        Table::new("v.chd")
            .field("s", "s", Ty::Text)
            .field("n", "n", Ty::Number)
            .link("r", "r", "rec"),
    );
    s
}

pub fn types(schema: &Schema) -> Types {
    schema
        .iter()
        .map(|(k, t)| {
            let fields = t
                .fields
                .iter()
                .map(|(n, f)| {
                    (
                        n.clone(),
                        FieldType {
                            ty: f.ty,
                            target: f.target.clone(),
                        },
                    )
                })
                .collect();
            (k.clone(), fields)
        })
        .collect()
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

const TEXTS: [&str; 16] = [
    "open",
    "done",
    "o'brien",
    "a\\b",
    "x'); DROP TABLE rec;--",
    "Zürich",
    "ZÜRICH",
    "%_",
    "Open",
    "50%",
    "a_b",
    "Straße",
    "STRASSE",
    "İstanbul",
    "ΟΔΟΣ",
    "οδος",
];
const NEEDLES: [&str; 16] = [
    "o", "O", "%", "_", "\\", "'", "ü", "Ü", "Σ", "σ", "ς", "i", "İ", "ss", "ß", "en",
];
const NUMS: [&str; 12] = [
    "-1",
    "0",
    "-0",
    "0.5",
    "1",
    "1.0",
    "2",
    "10",
    "1000000",
    "0.1",
    "12345678901234567890.123456789",
    "12345678901234567890.123456788",
];
const DATES: [&str; 10] = [
    "2026-11-19",
    "2026-11-20",
    "2026-11-21",
    "2026-11-22",
    "2026-11-23",
    "2026-12-31",
    "2027-01-01",
    "2024-02-29",
    "2026-01-31",
    "2026-03-31",
];
const TIMES: [&str; 4] = ["00:00:00", "08:30:00", "12:00:00", "23:59:59"];
const INSTANTS: [&str; 8] = [
    "2026-11-20T22:30:00Z",
    "2026-11-20T23:30:00Z",
    "2026-03-29T00:30:00Z",
    "2026-03-29T01:30:00Z",
    "2026-10-25T00:59:59Z",
    "2026-12-31T23:00:00Z",
    "2024-02-29T12:00:00Z",
    "2026-11-21T11:00:00Z",
];
const ZONES: [&str; 5] = [
    "Europe/Berlin",
    "UTC",
    "America/New_York",
    "Asia/Kolkata",
    "Pacific/Auckland",
];
const ROLES: [&str; 4] = ["admin", "editor", "viewer", "r7"];
const UNITS: [Unit; 5] = [
    Unit::Day,
    Unit::Week,
    Unit::Month,
    Unit::Quarter,
    Unit::Year,
];

#[derive(Clone, Copy, PartialEq)]
enum On {
    Rec,
    Tgt,
    Chd,
}

fn field(name: &str) -> Box<Expr> {
    Box::new(Expr::Field { name: name.into() })
}

fn raw(r: &mut Rng, ty: Ty) -> Value {
    match ty {
        Ty::Text => json!(r.pick(&TEXTS)),
        Ty::Number => json!(r.pick(&NUMS)),
        Ty::Bool => json!(r.chance(50)),
        Ty::Date => json!(r.pick(&DATES)),
        Ty::Time => json!(r.pick(&TIMES)),
        Ty::Datetime => json!(r.pick(&INSTANTS)),
        Ty::User => json!(uid(1 + r.n(3) as u64)),
        Ty::Choice => json!(1 + r.n(5)),
        Ty::Link => json!(1 + r.n(3)),
        Ty::Multi => {
            let v: Vec<usize> = (1..=5).filter(|_| r.chance(40)).collect();
            if v.is_empty() { Value::Null } else { json!(v) }
        }
    }
}

fn lit(r: &mut Rng, ty: Ty) -> Expr {
    Expr::Lit {
        ty,
        value: raw(r, ty),
    }
}

fn fields_of(on: On, ty: Ty) -> &'static [&'static str] {
    match (on, ty) {
        (On::Rec, Ty::Text) => &["a", "s"],
        (On::Rec, Ty::Number) => &["n", "m"],
        (On::Rec, Ty::Bool) => &["b"],
        (On::Rec, Ty::Date) => &["d", "e"],
        (On::Rec, Ty::Time) => &["t"],
        (On::Rec, Ty::Datetime) => &["ts"],
        (On::Rec, Ty::User) => &["o"],
        (On::Rec, Ty::Choice) => &["c"],
        (On::Rec, Ty::Multi) => &["mc"],
        (On::Rec, Ty::Link) => &["p"],
        (On::Tgt, Ty::Text) | (On::Chd, Ty::Text) => &["s"],
        (On::Tgt, Ty::Number) | (On::Chd, Ty::Number) => &["n"],
        (On::Tgt, Ty::Date) => &["d"],
        (On::Tgt, Ty::User) => &["o"],
        _ => &[],
    }
}

fn types_on(on: On) -> Vec<Ty> {
    match on {
        On::Rec => vec![
            Ty::Text,
            Ty::Text,
            Ty::Number,
            Ty::Bool,
            Ty::Date,
            Ty::Date,
            Ty::Time,
            Ty::Datetime,
            Ty::User,
            Ty::Choice,
            Ty::Multi,
            Ty::Link,
        ],
        On::Tgt => vec![Ty::Text, Ty::Number, Ty::Date, Ty::User],
        On::Chd => vec![Ty::Text, Ty::Number],
    }
}

/// A value of the given type: field, literal or a function of one.
fn value(r: &mut Rng, on: On, ty: Ty, depth: usize) -> Box<Expr> {
    let fs = fields_of(on, ty);
    Box::new(match ty {
        Ty::User if r.chance(50) => Expr::CurrentUser,
        Ty::Date if depth > 0 && r.chance(45) => match r.n(4) {
            0 => Expr::Today {
                offset_days: r.n(80) as i64 - 20,
            },
            1 => Expr::DateAdd {
                arg: value(r, on, Ty::Date, depth - 1),
                n: r.n(30) as i64 - 14,
                unit: *r.pick(&UNITS),
            },
            2 => Expr::DateStart {
                arg: value(r, on, Ty::Date, depth - 1),
                unit: *r.pick(&UNITS[1..]),
            },
            _ if on == On::Rec => Expr::DateOf {
                arg: value(r, on, Ty::Datetime, 0),
            },
            _ => Expr::Today { offset_days: 0 },
        },
        Ty::Datetime if r.chance(30) => Expr::Now {
            offset_minutes: r.n(6000) as i64 - 3000,
        },
        _ if !fs.is_empty() && r.chance(if depth > 0 { 30 } else { 60 }) => *field(r.pick(fs)),
        Ty::Multi => *field("mc"),
        _ => lit(r, ty),
    })
}

fn atom(r: &mut Rng, on: On) -> Expr {
    let ty = *r.pick(&types_on(on));
    let f = field(r.pick(fields_of(on, ty)));
    if ty == Ty::Multi {
        let list = (0..r.n(4)).map(|_| lit(r, Ty::Choice)).collect();
        return match r.n(5) {
            0 => Expr::IsEmpty { arg: f },
            1 | 2 => Expr::HasAny { value: f, list },
            _ => Expr::HasAll { value: f, list },
        };
    }
    let ci = ty == Ty::Text && r.chance(50);
    match r.n(14) {
        0 => Expr::IsEmpty { arg: f },
        1 => Expr::HasRole {
            roles: (0..1 + r.n(2))
                .map(|_| r.pick(&ROLES).to_string())
                .collect(),
        },
        2 | 3 if ty != Ty::Bool => Expr::In {
            value: f,
            list: (0..r.n(4)).map(|_| lit(r, ty)).collect(),
            ci,
        },
        4..=6 if matches!(ty, Ty::Number | Ty::Date | Ty::Time | Ty::Datetime) => {
            let (left, right) = (value(r, on, ty, 2), value(r, on, ty, 2));
            match r.n(4) {
                0 => Expr::Lt { left, right },
                1 => Expr::Le { left, right },
                2 => Expr::Gt { left, right },
                _ => Expr::Ge { left, right },
            }
        }
        4..=7 if ty == Ty::Text => {
            let needle = if r.chance(60) {
                *r.pick(&NEEDLES)
            } else {
                *r.pick(&TEXTS)
            };
            let right = Box::new(Expr::Lit {
                ty: Ty::Text,
                value: json!(needle),
            });
            match r.n(3) {
                0 => Expr::Contains { left: f, right, ci },
                1 => Expr::StartsWith { left: f, right, ci },
                _ => Expr::EndsWith { left: f, right, ci },
            }
        }
        8 | 9 => Expr::Ne {
            left: f,
            right: value(r, on, ty, 2),
            ci,
        },
        _ => Expr::Eq {
            left: value(r, on, ty, 2),
            right: value(r, on, ty, 2),
            ci,
        },
    }
}

fn expr(r: &mut Rng, depth: usize, on: On) -> Expr {
    if depth == 0 {
        return atom(r, on);
    }
    match r.n(100) {
        0..=21 => Expr::And {
            args: (0..1 + r.n(3)).map(|_| expr(r, depth - 1, on)).collect(),
        },
        22..=43 => Expr::Or {
            args: (0..1 + r.n(3)).map(|_| expr(r, depth - 1, on)).collect(),
        },
        44..=57 => Expr::Not {
            arg: Box::new(expr(r, depth - 1, on)),
        },
        58..=68 if on == On::Rec => Expr::Linked {
            via: "p".into(),
            cond: Box::new(expr(r, depth - 1, On::Tgt)),
        },
        69..=79 if on == On::Rec => Expr::AnyLinking {
            table: "chd".into(),
            via: "r".into(),
            cond: Box::new(expr(r, depth - 1, On::Chd)),
        },
        _ => atom(r, on),
    }
}

fn record(r: &mut Rng, on: On) -> Record {
    let mut fields = HashMap::new();
    for ty in [
        Ty::Text,
        Ty::Number,
        Ty::Bool,
        Ty::Date,
        Ty::Time,
        Ty::Datetime,
        Ty::User,
        Ty::Choice,
        Ty::Multi,
    ] {
        for f in fields_of(on, ty) {
            fields.insert(
                f.to_string(),
                if r.chance(25) {
                    Value::Null
                } else {
                    raw(r, ty)
                },
            );
        }
    }
    let (mut linked, mut linking) = (HashMap::new(), HashMap::new());
    if on == On::Rec {
        let target = if r.chance(20) {
            None
        } else {
            Some(Box::new(record(r, On::Tgt)))
        };
        fields.insert(
            "p".into(),
            if target.is_some() {
                raw(r, Ty::Link)
            } else {
                Value::Null
            },
        );
        linked.insert("p".to_string(), target);
        let children: Vec<Record> = (0..r.n(4)).map(|_| record(r, On::Chd)).collect();
        if !children.is_empty() {
            linking.insert("chd.r".to_string(), children);
        }
    }
    Record {
        fields,
        linked,
        linking,
    }
}

fn random_cases(n: u64) -> Vec<Case> {
    let mut r = Rng(0x2545F4914F6CDD1D);
    (0..n)
        .map(|i| Case {
            name: format!("random {i}"),
            expr: expr(&mut r, 3, On::Rec),
            record: record(&mut r, On::Rec),
            ctx: Ctx {
                user: uid(1 + r.n(3) as u64),
                roles: (0..r.n(3)).map(|_| r.pick(&ROLES).to_string()).collect(),
                today: r.pick(&DATES).to_string(),
                now: r.pick(&INSTANTS).to_string(),
                tz: r.pick(&ZONES).to_string(),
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
        Some(Value::Array(a)) => Some(format!(
            "{{{}}}",
            a.iter().map(Value::to_string).collect::<Vec<_>>().join(",")
        )),
        Some(other) => Some(other.to_string()),
    }
}

pub async fn run(p: &Pools, random: u64, broken: bool) -> Result<()> {
    let file: File = serde_json::from_str(&std::fs::read_to_string(SPEC)?)?;
    let schema = schema();
    let types = types(&schema);
    if serde_json::to_value(&file.types)? != serde_json::to_value(&types)? {
        bail!("the types in the vectors file differ from the test schema");
    }
    let n_hand = file.cases.len();
    let mut cases = file.cases;
    cases.extend(random_cases(random));

    // 1. Rust
    let rust: Vec<bool> = cases
        .iter()
        .map(|c| {
            Eval {
                types: &types,
                ctx: &c.ctx,
            }
            .eval(&c.expr, &c.record, "rec")
            .map_err(|e| anyhow::anyhow!("{}: {e}", c.name))
        })
        .collect::<Result<_>>()?;

    // 2. JS
    let dir = std::env::temp_dir().join("d1");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("cases.json");
    std::fs::write(
        &path,
        serde_json::to_vec(&json!({ "types": types, "table": "rec", "cases": cases }))?,
    )?;
    let out = std::process::Command::new("node")
        .arg("ast.mjs")
        .arg(&path)
        .output()?;
    if !out.status.success() {
        bail!("node failed: {}", String::from_utf8_lossy(&out.stderr));
    }
    let js: Vec<bool> = serde_json::from_slice(&out.stdout)?;

    // 3. PostgreSQL: every case in its own transaction, rolled back.
    exec(
        &p.owner,
        "DROP SCHEMA IF EXISTS v CASCADE; CREATE SCHEMA v; \
         CREATE TABLE v.tgt (id bigint PRIMARY KEY, s text, n numeric, o uuid, d date); \
         CREATE TABLE v.rec (id bigint PRIMARY KEY, a text, s text, n numeric, m numeric, b boolean, \
                             d date, e date, t time, ts timestamptz, o uuid, c int4, mc int4[], p bigint); \
         CREATE TABLE v.chd (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, r bigint, s text, n numeric); \
         INSERT INTO v.rec (id) VALUES (2); \
         INSERT INTO v.chd (r, s, n) VALUES (NULL, 'open', 1), (2, 'open', 1), (NULL, NULL, NULL)",
    )
    .await?;
    let strategies = [LinkStrategy::Exists, LinkStrategy::Array];
    let mut sql: Vec<Vec<bool>> = vec![vec![]; strategies.len()];
    let mut conn = p.owner.acquire().await?;
    for (i, c) in cases.iter().enumerate() {
        let mut tx = sqlx::Connection::begin(&mut *conn).await?;
        let f = |k: &str| text(c.record.fields.get(k));
        if let Some(Some(t)) = c.record.linked.get("p") {
            sqlx::query("INSERT INTO v.tgt VALUES ($1::int8, $2, $3::numeric, $4::uuid, $5::date)")
                .bind(f("p"))
                .bind(text(t.fields.get("s")))
                .bind(text(t.fields.get("n")))
                .bind(text(t.fields.get("o")))
                .bind(text(t.fields.get("d")))
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query(
            "INSERT INTO v.rec VALUES (1, $1, $2, $3::numeric, $4::numeric, $5::boolean, $6::date, $7::date, \
                                       $8::time, $9::timestamptz, $10::uuid, $11::int4, $12::int4[], $13::int8)",
        )
        .bind(f("a"))
        .bind(f("s"))
        .bind(f("n"))
        .bind(f("m"))
        .bind(f("b"))
        .bind(f("d"))
        .bind(f("e"))
        .bind(f("t"))
        .bind(f("ts"))
        .bind(f("o"))
        .bind(f("c"))
        .bind(f("mc"))
        .bind(f("p"))
        .execute(&mut *tx)
        .await?;
        for child in c
            .record
            .linking
            .get("chd.r")
            .map(Vec::as_slice)
            .unwrap_or(&[])
        {
            sqlx::query("INSERT INTO v.chd (r, s, n) VALUES (1, $1, $2::numeric)")
                .bind(text(child.fields.get("s")))
                .bind(text(child.fields.get("n")))
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query(
            "SELECT set_config('no50kyear.user_id', $1, true), set_config('no50kyear.roles', $2, true), \
                    set_config('no50kyear.today', $3, true), set_config('no50kyear.now', $4, true), \
                    set_config('no50kyear.tz', $5, true)",
        )
        .bind(&c.ctx.user)
        .bind(c.ctx.roles.join(","))
        .bind(&c.ctx.today)
        .bind(&c.ctx.now)
        .bind(&c.ctx.tz)
        .execute(&mut *tx)
        .await?;
        for (k, strategy) in strategies.iter().enumerate() {
            let pred = Compiler {
                schema: &schema,
                strategy: *strategy,
                broken,
            }
            .predicate(&c.expr, "rec")
            .map_err(|e| anyhow::anyhow!("{}: {e}", c.name))?;
            // A savepoint per query, so that a failing statement of the broken
            // compiler counts as a disagreement and the case goes on.
            let mut sp = sqlx::Connection::begin(&mut *tx).await?;
            let got = sqlx::raw_sql(q(format!(
                "SELECT coalesce(({pred}), false) FROM v.rec WHERE id = 1"
            )))
            .fetch_one(&mut *sp)
            .await;
            match got {
                Ok(row) => sql[k].push(row.get::<bool, _>(0)),
                Err(_) if broken => sql[k].push(!rust[i]),
                Err(e) => bail!("{}: {e}\n{pred}", c.name),
            }
            sp.rollback().await?;
        }
        tx.rollback().await?;
    }

    // compare
    let (mut bad, mut wrong_expect) = (0, 0);
    let mut ops: HashMap<String, usize> = HashMap::new();
    for (i, c) in cases.iter().enumerate() {
        count_ops(&serde_json::to_value(&c.expr)?, &mut ops);
        let got = [rust[i], js[i], sql[0][i], sql[1][i]];
        let agree = got.iter().all(|g| *g == got[0]);
        let expected = c.expect.is_none_or(|e| e == got[0]);
        if !agree || !expected {
            bad += usize::from(!agree);
            wrong_expect += usize::from(agree && !expected);
            if bad + wrong_expect <= 8 {
                println!(
                    "MISMATCH {}: expect {:?} rust {} js {} sql exists/array {} {}\n  expr {}\n  record {}\n  ctx {}",
                    c.name,
                    c.expect,
                    got[0],
                    got[1],
                    got[2],
                    got[3],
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
    let mut ops: Vec<_> = ops.into_iter().collect();
    ops.sort();
    println!(
        "nodes used: {}",
        ops.iter()
            .map(|(k, n)| format!("{k} {n}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    println!("evaluator disagreements (Rust / JS / SQL x2): {bad}");
    println!("hand-written vectors with a wrong expectation: {wrong_expect}");
    if broken {
        println!(
            "broken compiler: {}",
            if bad > 0 { "noticed" } else { "NOT noticed" }
        );
        return if bad > 0 {
            Ok(())
        } else {
            bail!("the suite did not notice the broken compiler")
        };
    }
    if bad + wrong_expect > 0 {
        bail!("conformance failed");
    }
    Ok(())
}

fn count_ops(v: &Value, ops: &mut HashMap<String, usize>) {
    match v {
        Value::Object(m) => {
            if let Some(Value::String(op)) = m.get("op") {
                *ops.entry(op.clone()).or_default() += 1;
            }
            m.values().for_each(|x| count_ops(x, ops));
        }
        Value::Array(a) => a.iter().for_each(|x| count_ops(x, ops)),
        _ => {}
    }
}
