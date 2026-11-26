// SPDX-License-Identifier: MIT OR Apache-2.0

//! The Rust evaluator of the expression AST against the frozen conformance
//! vectors (`docs/spec/expression-ast-v1.vectors.json`, ADR 3 §7). The SQL
//! compiler runs the same file in `no50kyear-query`.

use no50kyear_core::expr::{Ctx, Eval, Expr, Record, Types};
use serde::Deserialize;

#[derive(Deserialize)]
struct Case {
    name: String,
    expr: serde_json::Value,
    record: Record,
    ctx: Ctx,
    expect: bool,
}

#[derive(Deserialize)]
struct Vectors {
    v: u32,
    types: Types,
    table: String,
    cases: Vec<Case>,
}

#[test]
fn every_vector_evaluates_to_what_it_expects() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/spec/expression-ast-v1.vectors.json"
    );
    let vectors: Vectors = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(vectors.v, 1);
    assert!(vectors.cases.len() >= 155, "{}", vectors.cases.len());
    for case in &vectors.cases {
        // Written and read again an expression is the same: nothing is lost on the way.
        let expr: Expr = serde_json::from_value(case.expr.clone())
            .unwrap_or_else(|e| panic!("{}: {e}", case.name));
        let again: Expr = serde_json::from_value(serde_json::to_value(&expr).unwrap()).unwrap();
        assert_eq!(again, expr, "{}", case.name);
        let eval = Eval {
            types: &vectors.types,
            ctx: &case.ctx,
        };
        let got = eval
            .eval(&expr, &case.record, &vectors.table)
            .unwrap_or_else(|e| panic!("{}: {e}", case.name));
        assert_eq!(got, case.expect, "{}", case.name);
    }
}

#[test]
fn what_is_not_well_formed_is_refused_not_guessed() {
    let types: Types = serde_json::from_str(
        r#"{"rec": {"a": {"type": "text"}, "n": {"type": "number"}, "mc": {"type": "multi"}}}"#,
    )
    .unwrap();
    let ctx: Ctx = serde_json::from_str(
        r#"{"user": "00000000-0000-4000-8000-000000000001", "roles": [], "today": "2026-11-20",
            "now": "2026-11-20T10:00:00Z", "tz": "UTC"}"#,
    )
    .unwrap();
    let record: Record = serde_json::from_str(r#"{"fields": {"a": "x", "n": "1"}}"#).unwrap();
    let eval = Eval {
        types: &types,
        ctx: &ctx,
    };
    for bad in [
        // An unknown field, two types compared, an order of text, a value where a condition belongs.
        r#"{"op": "is_empty", "arg": {"op": "field", "name": "nope"}}"#,
        r#"{"op": "eq", "left": {"op": "field", "name": "a"}, "right": {"op": "field", "name": "n"}}"#,
        r#"{"op": "lt", "left": {"op": "field", "name": "a"}, "right": {"op": "lit", "type": "text", "value": "b"}}"#,
        r#"{"op": "field", "name": "a"}"#,
        r#"{"op": "eq", "left": {"op": "field", "name": "mc"}, "right": {"op": "field", "name": "mc"}}"#,
        r#"{"op": "contains", "left": {"op": "field", "name": "a"}, "right": {"op": "field", "name": "a"}}"#,
    ] {
        let expr: Expr = serde_json::from_str(bad).unwrap();
        assert!(eval.eval(&expr, &record, "rec").is_err(), "{bad}");
    }
    // An unknown node or key is no expression at all.
    for bad in [
        r#"{"op": "regex", "left": {"op": "field", "name": "a"}}"#,
        r#"{"op": "const"}"#,
        r#"{"op": "const", "value": true, "why": "because"}"#,
        r#"{"op": "is_empty", "arg": {"op": "field", "name": "a", "table": "x"}}"#,
    ] {
        assert!(serde_json::from_str::<Expr>(bad).is_err(), "{bad}");
    }
}
