// SPDX-License-Identifier: MIT OR Apache-2.0

//! The expression AST from any JSON, through the Rust evaluator and both
//! forms of the SQL compiler (bound values for pages, inline literals for
//! policies), against the catalog of the frozen vectors. Nothing may panic,
//! and whatever SQL comes out must be one expression: every quote closed, no
//! statement separator or comment outside a quoted literal, parentheses in
//! balance — so no text of the expression can leave its literal.

#![no_main]

use libfuzzer_sys::fuzz_target;
use no50kyear_core::expr::Expr;
use no50kyear_fuzz::{Vectors, check_sql};
use no50kyear_query::{Scope, Session, compile, compile_for_policy};
use std::sync::LazyLock;

static VECTORS: LazyLock<Vectors> = LazyLock::new(Vectors::load);

fuzz_target!(|data: &[u8]| {
    let Ok(expr) = serde_json::from_slice::<Expr>(data) else {
        return;
    };
    let v = &*VECTORS;
    let _ = v.eval(&expr);
    for table in v.catalog.tables() {
        let scope = Scope {
            schema: "ws_900",
            catalog: &v.catalog,
            fields: &|t| t.fields.iter().collect(),
        };
        let session = Session::of(900);
        if let Ok(compiled) = compile(&expr, table, &scope, &session) {
            check_sql(&compiled.sql, &expr, true);
            let placeholders = compiled.sql.matches("CAST($").count();
            assert!(placeholders >= compiled.values.len().min(1), "{}", compiled.sql);
        }
        if let Ok(sql) = compile_for_policy(&expr, table, &scope, &session) {
            check_sql(&sql, &expr, false);
        }
    }
});
