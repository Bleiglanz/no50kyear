# ADR 10 — Licensing

Status: **accepted by the maintainer on 2026-11-21**, 2026-11-21.

## Context

No50kyear is dual-licensed MIT / Apache-2.0 (decision log). It ships as one binary with every dependency and browser library linked or embedded, so the licences of all of them apply to what users receive.

## Decisions

### 1. Own code

- `MIT OR Apache-2.0`, set once in the workspace manifest and inherited by every crate. `LICENSE-MIT` and `LICENSE-APACHE` are in the repository root.
- Every source file written for No50kyear (Rust, JS, CSS, SQL migrations) starts with `SPDX-License-Identifier: MIT OR Apache-2.0` in a comment. CI checks it. No per-file copyright lines; the copyright holder, Anton Rechenauer, is named in `LICENSE-MIT`.
- Contributions are accepted under the same terms (stated in `CONTRIBUTING.md` when the repository becomes public). No contributor agreement.
- Documentation and the reference app carry the same licence.

### 2. Rust dependencies

CI runs `cargo-deny` with this allow-list (`deny.toml`):

`MIT`, `Apache-2.0`, `Apache-2.0 WITH LLVM-exception`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Zlib`, `Unicode-3.0`.

- Checked on 2026-11-21 against the 189 crates the spikes pull in (axum, tokio, sqlx, maud, rust-embed, argon2, chrono-tz and their trees): every one is covered by the list, in most cases through an `OR` expression.
- Not allowed: GPL, AGPL, LGPL (the binary is statically linked), SSPL, and licences with field-of-use limits.
- MPL-2.0, `Unlicense`, `CC0-1.0`, `BSL-1.0`, `0BSD`, `OpenSSL` and font licences are not on the list. A dependency that needs one of them is a decision for the maintainer, recorded here with the crate name; the list is not widened in passing.
- Exception, 2026-11-24: `webpki-root-certs` (`CDLA-Permissive-2.0`, a permissive licence for data: the list of root certificates). It is in the tree only with the cargo feature `s3` of `no50kyear-files` (off by default), through `object_store` → `reqwest` → `rustls-platform-verifier`; allowed for this crate alone in `deny.toml`, the list itself is unchanged. Taken by the maintainer, to be confirmed by the owner (PROGRESS Q112).
- Exception, 2026-11-25, decided by the owner: `cssparser` and `dtoa-short` (`MPL-2.0`), the CSS parser that `ammonia` 4 uses (rich text, plan 3.4; `ammonia` is named by the plan). MPL-2.0 is a copyleft per file: it asks that changes to those files be published, not the program that uses them; No50kyear uses them unchanged. Allowed for these two crates alone in `deny.toml`.
- Crates must come from crates.io; git dependencies are refused.

### 3. Browser libraries and other embedded files

- Vendored into `assets/vendor/`, each with its licence file next to it and a line in `assets/vendor/THIRD-PARTY.md`: name, version, licence, source URL, SHA-256 of the file.
- First entry: htmx 2.0.11, `0BSD` (accepted here; it asks for nothing).
- Fonts embedded for PDF output (package 3.x) need an open font licence (OFL-1.1 or Apache-2.0) and are listed the same way.

### 4. Notices in the product

`no50kyear licenses` prints the licence texts and notices of everything in the binary; the same text is reachable from the "About" page. It is generated at build time from the dependency metadata and `THIRD-PARTY.md`.

## Open

- The tool that generates the notices file (`cargo-about` is the usual one; it is not on the approved tool list yet).
- TLS libraries: `ring` and `aws-lc-rs` carry `ISC`-style and OpenSSL-derived terms; to be checked when TLS to the database is added (ADR 5).
