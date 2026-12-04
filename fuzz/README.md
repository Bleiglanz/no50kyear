<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
# Fuzzing

Fuzz targets of plan 8.6 (PROGRESS Q159 a), run with
[cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) and libFuzzer. This
directory is its own Cargo workspace: nothing here is part of a build of
the program, and the nightly toolchain is needed only here.

| Target | What it reads | What it must hold |
|---|---|---|
| `expr_compile` | any JSON as an expression of the AST, against the catalog of the frozen vectors | the Rust evaluator and both SQL compilers (bound values; inline literals for policies) never panic, and whatever SQL comes out is one expression: every quote closed, no `;`, comment or dollar quote outside a literal, parentheses in balance |
| `import_parse` | any bytes as an uploaded CSV, JSON or XLSX file | the import parser never panics and keeps its limits of rows, columns, cells and text |

```sh
cargo install cargo-fuzz
cd fuzz
cargo +nightly fuzz run -O expr_compile -- -max_total_time=1200 -rss_limit_mb=2048 -max_len=4096
cargo +nightly fuzz run -O import_parse -- -max_total_time=1200 -rss_limit_mb=2048 -max_len=65536
```

The seed corpus of `expr_compile` is the expressions of
`docs/spec/expression-ast-v1.vectors.json` (one file each; the script in
PROGRESS Q159 a writes them), that of `import_parse` a small CSV, JSON and
XLSX file whose first byte chooses the reader. Corpora and findings
(`corpus/`, `artifacts/`) are not kept in the repository; a finding becomes
a test where the code is.
