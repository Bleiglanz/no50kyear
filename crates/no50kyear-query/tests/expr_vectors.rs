// SPDX-License-Identifier: MIT OR Apache-2.0

//! The SQL compiler of the expression AST against the frozen conformance
//! vectors (`docs/spec/expression-ast-v1.vectors.json`, ADR 3 §7): every
//! case is written into real tables, compiled, and decided by PostgreSQL.
//! The Rust evaluator runs the same file in `no50kyear-core`.
//!
//! The tables are those of the vectors (`rec`, the target `tgt` of its link
//! `p`, and `chd`, whose link `r` points at `rec`), under the physical
//! names a catalog gives them. Beside the record of a case there are
//! always a second record and children that do not belong to it.

use no50kyear_catalog::testing::TestDb;
use no50kyear_core::catalog::{
    App, Field, FieldSettings, FieldState, FieldType, Link, OnDelete, Parts, Relation,
    RelationKind, RelationSide, Table, TableSettings, TableState, Workspace, WorkspaceCatalog,
    WorkspaceSettings, WorkspaceState,
};
use no50kyear_core::expr::{Expr, Record};
use no50kyear_query::{Scope, Session, compile, compile_for_policy};
use serde_json::Value as Json;
use sqlx::Row;
use std::collections::BTreeMap;

fn field(id: i64, table: i64, name: &str, ty: FieldType, link: Option<Link>) -> Field {
    Field {
        id,
        tbl_id: table,
        name: name.into(),
        internal_name: name.into(),
        physical_column: Some(format!("f_{id}")),
        ty,
        position: id as i32,
        state: FieldState::Active,
        required: false,
        unique_values: false,
        indexed: false,
        searchable: false,
        default_value: None,
        settings: FieldSettings::default(),
        readable_roles: None,
        writable_roles: None,
        link,
        replaces_field_id: None,
    }
}

fn column_type(ty: FieldType) -> &'static str {
    match ty {
        FieldType::Number => "numeric",
        FieldType::Bool => "boolean",
        FieldType::Date => "date",
        FieldType::Time => "time",
        FieldType::Datetime => "timestamptz",
        FieldType::Choice => "integer",
        FieldType::MultiChoice => "integer[]",
        FieldType::User => "uuid",
        FieldType::LinkOne => "bigint",
        FieldType::Appointment => "tstzrange",
        _ => "text",
    }
}

/// The catalog of the vectors' three tables, from their `types`.
fn catalog(types: &Json) -> WorkspaceCatalog {
    let tables = ["rec", "tgt", "chd"];
    let id_of = |name: &str| tables.iter().position(|t| *t == name).unwrap() as i64 + 1;
    let mut parts = Parts {
        apps: vec![App {
            id: 1,
            name: "Vectors".into(),
            internal_name: "vectors".into(),
            icon: None,
            color: None,
            position: 1,
            hidden: false,
            access_roles: None,
            nav_hidden: false,
        }],
        ..Parts::default()
    };
    let mut next = 0;
    for name in tables {
        parts.tables.push(Table {
            id: id_of(name),
            app_id: 1,
            name: name.into(),
            internal_name: name.into(),
            physical_name: format!("t_{}", id_of(name)),
            icon: None,
            position: id_of(name) as i32,
            state: TableState::Active,
            display_field_id: None,
            settings: TableSettings::default(),
            fields: Vec::new(),
        });
        for (field_name, def) in types[name].as_object().unwrap() {
            next += 1;
            let (ty, link) = match def["type"].as_str().unwrap() {
                "text" => (FieldType::Text, None),
                "number" => (FieldType::Number, None),
                "bool" => (FieldType::Bool, None),
                "date" => (FieldType::Date, None),
                "time" => (FieldType::Time, None),
                "datetime" => (FieldType::Datetime, None),
                "choice" => (FieldType::Choice, None),
                "multi" => (FieldType::MultiChoice, None),
                "user" => (FieldType::User, None),
                "span" => (FieldType::Appointment, None),
                "link" => {
                    parts.relations.push(Relation {
                        id: next,
                        kind: RelationKind::One,
                        on_delete: OnDelete::Restrict,
                        junction_name: None,
                    });
                    (
                        FieldType::LinkOne,
                        Some(Link {
                            relation_id: next,
                            side: RelationSide::A,
                            target_tbl_id: id_of(def["target"].as_str().unwrap()),
                        }),
                    )
                }
                other => panic!("type {other}"),
            };
            parts
                .fields
                .push(field(next, id_of(name), field_name, ty, link));
        }
    }
    let workspace = Workspace {
        id: 900,
        organization_id: 1,
        name: "Vectors".into(),
        internal_name: "vectors".into(),
        schema_name: "ws_900".into(),
        state: WorkspaceState::Active,
        structure_rev: 1,
        settings: WorkspaceSettings::default(),
    };
    WorkspaceCatalog::build(workspace, parts).unwrap()
}

fn vectors() -> Json {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/spec/expression-ast-v1.vectors.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// Every field of a table: the caller of these tests may read all of them.
fn all(table: &'static Table) -> Vec<&'static Field> {
    table.fields.iter().collect()
}

fn none(_: &'static Table) -> Vec<&'static Field> {
    Vec::new()
}

/// A value of a vector's record as the text PostgreSQL reads for its column.
fn text(v: Option<&Json>) -> Option<String> {
    match v? {
        Json::Null => None,
        Json::String(s) => Some(s.clone()),
        // An appointment: a range of instants, the end not part of it.
        Json::Object(ends) => Some(format!(
            "[\"{}\",\"{}\")",
            ends["start"].as_str().unwrap(),
            ends["end"].as_str().unwrap()
        )),
        Json::Array(all) => Some(format!(
            "{{{}}}",
            all.iter()
                .map(Json::to_string)
                .collect::<Vec<_>>()
                .join(",")
        )),
        other => Some(other.to_string()),
    }
}

/// Writes one record of a table with a given id (None: the next one).
/// `also` sets fields the record does not carry itself.
async fn insert(
    conn: &mut sqlx::PgConnection,
    table: &Table,
    id: Option<i64>,
    record: &Record,
    also: &[(&str, String)],
) {
    let mut columns = Vec::new();
    let mut values = Vec::new();
    let mut bound: Vec<Option<String>> = Vec::new();
    if let Some(id) = id {
        columns.push("id".to_string());
        values.push(id.to_string());
    }
    for f in &table.fields {
        let given = also
            .iter()
            .find(|(name, _)| *name == f.internal_name)
            .map(|(_, v)| Some(v.clone()))
            .unwrap_or_else(|| text(record.fields.get(&f.internal_name)));
        columns.push(f.physical_column.clone().unwrap());
        bound.push(given);
        values.push(format!("CAST(${} AS {})", bound.len(), column_type(f.ty)));
    }
    let sql = format!(
        "INSERT INTO ws_900.{} ({}) VALUES ({})",
        table.physical_name,
        columns.join(", "),
        values.join(", ")
    );
    let mut query = sqlx::query(sqlx::AssertSqlSafe(sql.clone()));
    for value in bound {
        query = query.bind(value);
    }
    query
        .execute(&mut *conn)
        .await
        .unwrap_or_else(|e| panic!("{e}\n{sql}"));
}

#[tokio::test]
async fn every_vector_is_decided_by_postgresql_as_it_expects() {
    let vectors = vectors();
    // The catalog lives as long as the test; the scope wants that said.
    let catalog: &'static WorkspaceCatalog = Box::leak(Box::new(catalog(&vectors["types"])));
    let (rec, tgt, chd) = (
        catalog.table("rec").unwrap(),
        catalog.table("tgt").unwrap(),
        catalog.table("chd").unwrap(),
    );
    let scope = Scope {
        schema: "ws_900",
        catalog,
        fields: &all,
    };

    let t = TestDb::migrated().await;
    let mut ddl = String::from("CREATE SCHEMA ws_900;");
    for table in [tgt, rec, chd] {
        let columns: Vec<String> = table
            .fields
            .iter()
            .map(|f| {
                format!(
                    "{} {}",
                    f.physical_column.as_deref().unwrap(),
                    column_type(f.ty)
                )
            })
            .collect();
        ddl.push_str(&format!(
            "CREATE TABLE ws_900.{} (id bigint GENERATED BY DEFAULT AS IDENTITY (START 1000) PRIMARY KEY, {});",
            table.physical_name,
            columns.join(", ")
        ));
    }
    t.owner_sql(&ddl).await;
    let mut conn = t.db.owner().acquire().await.unwrap();

    let empty = Record::default();
    let decoy: Record =
        serde_json::from_value(serde_json::json!({"fields": {"s": "open", "n": "1"}})).unwrap();
    let (mut run, mut by_op) = (0, BTreeMap::<String, u32>::new());
    for case in vectors["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let expr: Expr = serde_json::from_value(case["expr"].clone()).unwrap();
        let record: Record = serde_json::from_value(case["record"].clone()).unwrap();
        let ctx = &case["ctx"];
        let mut tx = sqlx::Connection::begin(&mut *conn).await.unwrap();

        // The record of the case is number 1. Around it: a record 2 without
        // values, and children of record 2, of no record, and without values.
        if let Some(Some(target)) = record.linked.get("p") {
            let id: i64 = text(record.fields.get("p")).unwrap().parse().unwrap();
            insert(&mut tx, tgt, Some(id), target, &[]).await;
        }
        insert(&mut tx, rec, Some(1), &record, &[]).await;
        insert(&mut tx, rec, Some(2), &empty, &[]).await;
        for child in record.linking.get("chd.r").map_or(&[][..], Vec::as_slice) {
            insert(&mut tx, chd, None, child, &[("r", "1".into())]).await;
        }
        insert(&mut tx, chd, None, &decoy, &[("r", "2".into())]).await;
        insert(&mut tx, chd, None, &decoy, &[]).await;
        insert(&mut tx, chd, None, &empty, &[]).await;

        // What the session would know, as the case gives it.
        let roles: Vec<String> = ctx["roles"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| format!("'{}'", r.as_str().unwrap()))
            .collect();
        let session = Session {
            user: format!("'{}'::uuid", ctx["user"].as_str().unwrap()),
            roles: format!("ARRAY[{}]::text[]", roles.join(", ")),
            today: format!("DATE '{}'", ctx["today"].as_str().unwrap()),
            now: format!("TIMESTAMPTZ '{}'", ctx["now"].as_str().unwrap()),
            zone: format!("'{}'", ctx["tz"].as_str().unwrap()),
        };
        let compiled =
            compile(&expr, rec, &scope, &session).unwrap_or_else(|e| panic!("{name}: {e}"));
        let sql = format!(
            "SELECT coalesce(({}), false) FROM ws_900.{} WHERE id = 1",
            compiled.sql, rec.physical_name
        );
        let mut query = sqlx::query(sqlx::AssertSqlSafe(sql.clone()));
        for value in &compiled.values {
            query = query.bind(value);
        }
        let got: bool = query
            .fetch_one(&mut *tx)
            .await
            .unwrap_or_else(|e| panic!("{name}: {e}\n{sql}"))
            .get(0);
        assert_eq!(got, case["expect"].as_bool().unwrap(), "{name}\n{sql}");
        tx.rollback().await.unwrap();
        run += 1;
        *by_op
            .entry(case["expr"]["op"].as_str().unwrap().to_string())
            .or_default() += 1;
    }
    assert!(run >= 155, "{run}");
    assert!(by_op.len() >= 15, "{by_op:?}");
    eprintln!("{run} vectors decided by PostgreSQL: {by_op:?}");
}

#[test]
fn what_is_not_well_formed_is_refused_and_nothing_of_an_expression_becomes_sql() {
    let catalog: &'static WorkspaceCatalog = Box::leak(Box::new(catalog(&vectors()["types"])));
    let rec = catalog.table("rec").unwrap();
    let session = Session::of(900);
    let build = |json: &str, fields: &'static dyn Fn(&'static Table) -> Vec<&'static Field>| {
        let expr: Expr = serde_json::from_str(json).unwrap();
        compile(
            &expr,
            rec,
            &Scope {
                schema: "ws_900",
                catalog,
                fields,
            },
            &session,
        )
    };
    for bad in [
        r#"{"op": "is_empty", "arg": {"op": "field", "name": "nope"}}"#,
        r#"{"op": "eq", "left": {"op": "field", "name": "a"}, "right": {"op": "field", "name": "n"}}"#,
        r#"{"op": "lt", "left": {"op": "field", "name": "a"}, "right": {"op": "lit", "type": "text", "value": "b"}}"#,
        r#"{"op": "eq", "left": {"op": "field", "name": "n"}, "right": {"op": "lit", "type": "number", "value": "1; DROP TABLE x"}}"#,
        r#"{"op": "eq", "left": {"op": "field", "name": "d"}, "right": {"op": "lit", "type": "date", "value": "2026-02-30"}}"#,
        r#"{"op": "has_role", "roles": ["admin', 'x"]}"#,
        r#"{"op": "linked", "via": "a", "where": {"op": "const", "value": true}}"#,
        r#"{"op": "linked", "via": "p", "where": {"op": "linked", "via": "p", "where": {"op": "const", "value": true}}}"#,
        r#"{"op": "any_linking", "table": "tgt", "via": "s", "where": {"op": "const", "value": true}}"#,
        r#"{"op": "any_linking", "table": "nowhere", "via": "r", "where": {"op": "const", "value": true}}"#,
        r#"{"op": "field", "name": "a"}"#,
    ] {
        assert!(build(bad, &all).is_err(), "{bad}");
    }
    // A field the caller may not read is no field, in the table and behind a link.
    let fine = r#"{"op": "linked", "via": "p", "where": {"op": "is_empty", "arg": {"op": "field", "name": "s"}}}"#;
    assert!(build(fine, &all).is_ok());
    assert!(build(fine, &none).is_err());

    // Text is bound, never written into the statement; names are the catalog's.
    let hostile = r#"{"op": "contains", "left": {"op": "field", "name": "a"},
                     "right": {"op": "lit", "type": "text", "value": "'; DROP TABLE t_1; --%_\\"}, "ci": true}"#;
    let compiled = build(hostile, &all).unwrap();
    assert!(!compiled.sql.contains("DROP"), "{}", compiled.sql);
    assert_eq!(compiled.values, ["%'; DROP TABLE t\\_1; --\\%\\_\\\\%"]);
    assert!(compiled.sql.starts_with("lower(t_1.f_"), "{}", compiled.sql);
    // The session of a request is read through the functions of `meta`.
    let mine = build(
        r#"{"op": "and", "args": [
            {"op": "eq", "left": {"op": "field", "name": "o"}, "right": {"op": "current_user"}},
            {"op": "has_role", "roles": ["editor", "r12"]},
            {"op": "le", "left": {"op": "field", "name": "d"}, "right": {"op": "today", "offset_days": -7}}]}"#,
        &all,
    )
    .unwrap();
    assert!(
        mine.sql.contains("(SELECT meta.ctx_user())"),
        "{}",
        mine.sql
    );
    assert!(
        mine.sql
            .contains("(SELECT meta.ctx_roles(900)) && ARRAY['editor', 'r12']::text[]")
    );
    assert!(mine.sql.contains("((SELECT meta.ctx_today()) + -7)"));
    assert!(mine.values.is_empty());
}

/// A small generator of text nobody would type on purpose.
struct Hostile(u64);

impl Hostile {
    fn next(&mut self) -> u64 {
        // xorshift: the same strings on every run.
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn text(&mut self) -> String {
        const PARTS: [&str; 24] = [
            "'",
            "''",
            "\\",
            "\\'",
            "\"",
            "%",
            "_",
            ";",
            "--",
            "/*",
            "*/",
            "$1",
            "$$",
            "E'",
            "\n",
            "\t",
            " OR true",
            "); DROP TABLE t_1; --",
            "\u{e9}",
            "\u{df}",
            "\u{1f600}",
            "x",
            "0",
            " ",
        ];
        let length = 1 + (self.next() % 9) as usize;
        (0..length)
            .map(|_| PARTS[(self.next() % PARTS.len() as u64) as usize])
            .collect()
    }
}

#[tokio::test]
async fn a_condition_written_into_a_policy_means_the_same_as_the_bound_one() {
    let vectors = vectors();
    let catalog: &'static WorkspaceCatalog = Box::leak(Box::new(catalog(&vectors["types"])));
    let rec = catalog.table("rec").unwrap();
    let scope = Scope {
        schema: "ws_900",
        catalog,
        fields: &all,
    };
    let t = TestDb::migrated().await;
    let a = rec
        .fields
        .iter()
        .find(|f| f.internal_name == "a")
        .unwrap()
        .physical_column
        .clone()
        .unwrap();
    t.owner_sql(&format!(
        "CREATE SCHEMA ws_900; CREATE TABLE ws_900.t_1 (id bigint PRIMARY KEY, {a} text)"
    ))
    .await;
    let mut conn = t.db.owner().acquire().await.unwrap();
    // Both settings of the server: the text of a policy must not depend on it.
    for conforming in ["on", "off"] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "SET standard_conforming_strings = {conforming}"
        )))
        .execute(&mut *conn)
        .await
        .unwrap();
        let mut hostile = Hostile(0x9e37_79b9_7f4a_7c15);
        for round in 0..300 {
            let text = hostile.text();
            sqlx::query("TRUNCATE ws_900.t_1")
                .execute(&mut *conn)
                .await
                .unwrap();
            // Three rows: the text itself, the text inside other text, something else.
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "INSERT INTO ws_900.t_1 (id, {a}) VALUES (1, $1), (2, 'a' || $1 || 'b'), (3, 'other')"
            )))
            .bind(&text)
            .execute(&mut *conn)
            .await
            .unwrap();
            for (op, expected) in [("eq", "1"), ("contains", "1,2"), ("ne", "2,3")] {
                let expr: Expr = serde_json::from_value(serde_json::json!({
                    "op": op,
                    "left": {"op": "field", "name": "a"},
                    "right": {"op": "lit", "type": "text", "value": text},
                }))
                .unwrap();
                let session = Session::of(900);
                let inline = compile_for_policy(&expr, rec, &scope, &session).unwrap();
                let bound = compile(&expr, rec, &scope, &session).unwrap();
                // As a policy would hold it: the condition as text, nothing bound.
                let found: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                    "SELECT coalesce(string_agg(id::text, ',' ORDER BY id), '') FROM ws_900.t_1 WHERE {inline}"
                )))
                .fetch_one(&mut *conn)
                .await
                .unwrap_or_else(|e| panic!("round {round} {op} {text:?}: {e}\n{inline}"));
                assert_eq!(found, expected, "round {round} {op} {text:?}\n{inline}");
                let mut query = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(format!(
                    "SELECT coalesce(string_agg(id::text, ',' ORDER BY id), '') FROM ws_900.t_1 WHERE {}",
                    bound.sql
                )));
                for value in &bound.values {
                    query = query.bind(value);
                }
                assert_eq!(
                    query.fetch_one(&mut *conn).await.unwrap(),
                    expected,
                    "{text:?}"
                );
            }
        }
    }
    // The table is still there, with its three rows.
    assert_eq!(t.count("SELECT count(*) FROM ws_900.t_1").await, 3);
    // A literal with a NUL is no literal, in either form.
    let nul: Expr = serde_json::from_value(serde_json::json!({
        "op": "eq", "left": {"op": "field", "name": "a"},
        "right": {"op": "lit", "type": "text", "value": "a\u{0}b"},
    }))
    .unwrap();
    assert!(compile_for_policy(&nul, rec, &scope, &Session::of(900)).is_err());
}
