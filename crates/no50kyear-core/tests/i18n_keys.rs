// SPDX-License-Identifier: MIT OR Apache-2.0

//! The check of ADR 8 §1, run by CI with the tests: both catalogues have the
//! same keys with the same placeholders, every key written in code exists,
//! and every key in the catalogues is used.
//!
//! A key is "written in code" as the literal second argument of `t(…)` or
//! `t_with(…)`, or as the literal code of `Error::new(…)` /
//! `FieldError::new(…)`, whose text has the key `error.<code>`, or as the
//! argument of `refusal(…)`.

use no50kyear_core::i18n::{Locale, catalogue};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// (what is called, prefix of the key, which argument is the key)
const CALLS: [(&str, &str, usize); 5] = [
    ("t(", "", 1),
    ("t_with(", "", 1),
    ("Error::new(", "error.", 1),
    ("FieldError::new(", "error.", 1),
    // Codes of `no50kyear_core::value`, which travel as plain strings.
    ("refusal(", "error.", 0),
];

#[derive(Debug, Default, PartialEq)]
struct Found {
    keys: BTreeSet<String>,
    /// Calls whose key is not a literal: the check cannot see them.
    hidden: Vec<String>,
}

/// The arguments of a call, cut at the commas of the outer level. `rest`
/// starts after the opening parenthesis.
fn arguments(rest: &str) -> Vec<String> {
    let mut args = vec![String::new()];
    let (mut depth, mut in_string, mut escaped) = (0usize, false, false);
    for c in rest.chars() {
        if in_string {
            args.last_mut().unwrap().push(c);
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' if depth == 0 => break,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                args.push(String::new());
                continue;
            }
            _ => {}
        }
        args.last_mut().unwrap().push(c);
    }
    args.into_iter().map(|a| a.trim().to_string()).collect()
}

fn scan(source: &str, origin: &str, into: &mut Found) {
    // Comments describe calls; they are not calls.
    let code: String = source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    for (call, prefix, index) in CALLS {
        for (at, _) in code.match_indices(call) {
            let before = &code[..at];
            let part_of_a_longer_name = before
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_');
            if part_of_a_longer_name || before.trim_end().ends_with("fn") {
                continue;
            }
            let args = arguments(&code[at + call.len()..]);
            let key = args.get(index).map(String::as_str).unwrap_or("");
            match key
                .strip_prefix('"')
                .and_then(|k| k.strip_suffix('"'))
                .filter(|k| !k.contains(['"', '\\']))
            {
                Some(literal) => {
                    into.keys.insert(format!("{prefix}{literal}"));
                }
                None => into
                    .hidden
                    .push(format!("{origin}: {call}{})", args.join(", "))),
            }
        }
    }
}

fn rust_files(dir: &Path, into: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            rust_files(&path, into);
        } else if path.extension().is_some_and(|e| e == "rs") {
            into.push(path);
        }
    }
}

/// Everything under `crates/*/src`, except the module that defines the lookup.
fn scan_the_workspace() -> Found {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/");
    let mut files = Vec::new();
    for entry in std::fs::read_dir(crates).expect("crates/") {
        let src = entry.expect("directory entry").path().join("src");
        if src.is_dir() {
            rust_files(&src, &mut files);
        }
    }
    files.sort();
    assert!(files.len() > 20, "the sources were not found");
    let mut found = Found::default();
    for file in files {
        if file.ends_with("no50kyear-core/src/i18n.rs") {
            continue;
        }
        let origin = file.strip_prefix(crates).unwrap().display().to_string();
        let source = std::fs::read_to_string(&file).expect("a source file");
        scan(&source, &origin, &mut found);
    }
    found
}

#[test]
fn both_catalogues_have_the_same_keys_and_placeholders() {
    let differences = catalogue(Locale::En).differences(catalogue(Locale::De));
    assert!(
        differences.is_empty(),
        "en.toml against de.toml:\n{}",
        differences.join("\n")
    );
}

#[test]
fn every_key_in_code_exists_and_every_key_in_the_catalogues_is_used() {
    let found = scan_the_workspace();
    assert!(
        found.hidden.is_empty(),
        "a key that is not a literal cannot be checked; use i18n::message for computed keys:\n{}",
        found.hidden.join("\n")
    );
    let known: BTreeSet<String> = catalogue(Locale::En).keys().map(String::from).collect();
    let missing: Vec<&String> = found.keys.difference(&known).collect();
    assert!(
        missing.is_empty(),
        "used in code, not in assets/i18n/en.toml: {missing:?}"
    );
    let unused: Vec<&String> = known.difference(&found.keys).collect();
    assert!(
        unused.is_empty(),
        "in assets/i18n/en.toml, not used in code: {unused:?}"
    );
    assert!(found.keys.contains("login.title") && found.keys.contains("error.auth.csrf"));
}

#[test]
fn the_scan_finds_literal_keys_and_reports_computed_ones() {
    let source = r#"
        // t(locale, "comment.only") is described here
        fn t(locale: Locale, key: &str) -> String { t_with(locale, key, &[]) }
        let a = i18n::t(visitor.locale, "login.title");
        let b = i18n::t_with(
            pick(a, b),
            "grid.rows",
            &[("count", f(1, 2))],
        );
        let c = get(x, "not.a.key") + format(y, "nor.this");
        let d = Error::new(ErrorKind::Conflict, "record.conflict").param("a", 1);
        let e = FieldError::new("email", "auth.email_not_valid");
        let f = Error::new(kind, code);
        let g = t(locale, &key);
        let h = t(locale, "a, b (c");
    "#;
    let mut found = Found::default();
    scan(source, "sample.rs", &mut found);
    let keys: Vec<&str> = found.keys.iter().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "a, b (c",
            "error.auth.email_not_valid",
            "error.record.conflict",
            "grid.rows",
            "login.title"
        ]
    );
    assert_eq!(
        found.hidden,
        [
            "sample.rs: t(locale, &key)",
            "sample.rs: t_with(locale, key, &[])",
            "sample.rs: Error::new(kind, code)",
        ]
    );
}
