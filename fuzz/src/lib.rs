// SPDX-License-Identifier: MIT OR Apache-2.0

//! What the fuzz targets share: the catalog of the frozen expression
//! vectors (`docs/spec/expression-ast-v1.vectors.json`, the same tables and
//! fields as `no50kyear-query/tests/expr_vectors.rs`) and the check that a
//! piece of SQL is one expression.

use no50kyear_core::catalog::{
    App, Field, FieldSettings, FieldState, FieldType, Link, OnDelete, Parts, Relation,
    RelationKind, RelationSide, Table, TableSettings, TableState, Workspace, WorkspaceCatalog,
    WorkspaceSettings, WorkspaceState,
};
use no50kyear_core::expr::{Ctx, Eval, Expr, Record, Types};
use serde_json::Value as Json;

const VECTORS: &str = include_str!("../../docs/spec/expression-ast-v1.vectors.json");

pub struct Vectors {
    pub catalog: WorkspaceCatalog,
    pub types: Types,
    pub ctx: Ctx,
    pub record: Record,
}

impl Vectors {
    pub fn load() -> Vectors {
        let all: Json = serde_json::from_str(VECTORS).unwrap();
        let case = &all["cases"][0];
        Vectors {
            catalog: catalog(&all["types"]),
            types: serde_json::from_value(all["types"].clone()).unwrap(),
            ctx: serde_json::from_value(case["ctx"].clone()).unwrap(),
            record: serde_json::from_value(case["record"].clone()).unwrap(),
        }
    }

    /// The Rust evaluator on the first vector's record; refusing is fine.
    pub fn eval(&self, expr: &Expr) -> Option<bool> {
        let eval = Eval {
            types: &self.types,
            ctx: &self.ctx,
        };
        eval.eval(expr, &self.record, "rec").ok()
    }

    /// Every expression of the vectors as JSON: the seed corpus.
    pub fn seeds() -> Vec<String> {
        let all: Json = serde_json::from_str(VECTORS).unwrap();
        all["cases"]
            .as_array()
            .unwrap()
            .iter()
            .map(|case| case["expr"].to_string())
            .collect()
    }
}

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

/// Panics unless `sql` is one expression: string constants (`'…'` with
/// `''`, `E'…'` with backslash escapes) and quoted names closed, no `;`,
/// `--` or `/*` and no dollar quote outside them, parentheses balanced; a
/// placeholder (`$1`) only where values are `bound` (never in a policy).
pub fn check_sql(sql: &str, expr: &Expr, bound: bool) {
    let bytes = sql.as_bytes();
    let mut i = 0;
    let mut depth: i64 = 0;
    let fail = |why: &str| panic!("{why}\nSQL: {sql}\nexpression: {expr:?}");
    while i < bytes.len() {
        let c = bytes[i];
        match c {
            b'\'' => {
                // `E'…'` if the letter before stands alone.
                let escaped = i > 0
                    && (bytes[i - 1] == b'E' || bytes[i - 1] == b'e')
                    && (i < 2 || !bytes[i - 2].is_ascii_alphanumeric() && bytes[i - 2] != b'_');
                i += 1;
                loop {
                    match bytes.get(i) {
                        None => fail("a string constant is not closed"),
                        Some(b'\\') if escaped => i += 2,
                        Some(b'\'') if bytes.get(i + 1) == Some(&b'\'') => i += 2,
                        Some(b'\'') => break,
                        Some(_) => i += 1,
                    }
                }
            }
            b'"' => {
                i += 1;
                loop {
                    match bytes.get(i) {
                        None => fail("a quoted name is not closed"),
                        Some(b'"') if bytes.get(i + 1) == Some(&b'"') => i += 2,
                        Some(b'"') => break,
                        Some(_) => i += 1,
                    }
                }
            }
            b';' => fail("a statement separator outside a literal"),
            b'-' if bytes.get(i + 1) == Some(&b'-') => fail("a comment outside a literal"),
            b'/' if bytes.get(i + 1) == Some(&b'*') => fail("a comment outside a literal"),
            b'$' if !bound || !bytes.get(i + 1).is_some_and(u8::is_ascii_digit) => {
                fail("a dollar quote, or a placeholder in a policy, outside a literal")
            }
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth < 0 {
                    fail("a parenthesis closes what was not opened");
                }
            }
            _ => {}
        }
        i += 1;
    }
    if depth != 0 {
        fail("parentheses out of balance");
    }
}
