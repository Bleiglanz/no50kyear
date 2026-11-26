# ADR 3 — Expression AST v1

Status: **accepted and frozen** by the maintainer on 2026-11-21. Node set v0 tested in spike S2 (`spikes/s2/RESULT.md`), extended to v1 in design package D1 (`spikes/d1/RESULT.md`). Frozen artefacts: `docs/spec/expression-ast-v1.schema.json` and `docs/spec/expression-ast-v1.vectors.json`.

## Context

Filters, visibility and editability conditions, conditional formatting, permission conditions and simple formulas are stored as JSON and evaluated in three places: compiled to SQL, in Rust, and in a small JS evaluator for instant form behaviour. There is no text syntax.

## Decisions

### 1. JSON shape

Every node is an object with an `op` string and no keys other than those listed. Stored definitions are wrapped as `{"v": 1, "expr": …}`. The JSON schema is the normative shape.

Conditions:

| `op` | Other keys | Meaning |
|---|---|---|
| `and`, `or` | `args: [cond]` | empty `and` is true, empty `or` is false |
| `not` | `arg: cond` | |
| `eq`, `ne` | `left`, `right`: value; `ci` | equality; see section 2 |
| `lt`, `le`, `gt`, `ge` | `left`, `right`: value | ordering |
| `in` | `value`: value, `list: [lit]`; `ci` | equals one of the literals |
| `contains`, `starts_with`, `ends_with` | `left`: text value, `right`: text literal; `ci` | text tests |
| `has_any`, `has_all` | `value`: multi-choice field, `list: [choice lit]` | shares one option / holds every option |
| `is_empty` | `arg`: value | |
| `has_role` | `roles: [token]` | the user holds one of the roles in this workspace |
| `linked` | `via`: link-one field, `where`: cond on the target | the linked record exists, is visible and satisfies `where` |
| `any_linking` | `table`, `via`: link-one field of that table, `where`: cond on that table | at least one visible record linking here satisfies `where` |
| `const` | `value`: bool | always / never |

Values:

| `op` | Other keys | Type |
|---|---|---|
| `field` | `name`: internal name | the field's type |
| `lit` | `type`, `value` | see section 3 |
| `current_user` | | user |
| `today` | `offset_days` (default 0) | date |
| `now` | `offset_minutes` (default 0) | datetime |
| `date_add` | `arg`: date, `n`: integer, `unit`: day / week / month / quarter / year | date |
| `date_start` | `arg`: date, `unit`: week / month / quarter / year | date |
| `date_of` | `arg`: datetime | date in the user's time zone |

`ci` is an optional boolean, default false, allowed on text operands only.

### 2. Semantics: two-valued

There is no "unknown".

- `eq`: true if both operands are empty or both are equal. `ne` is its negation, so "is not X" is true for an empty field.
- `lt`, `le`, `gt`, `ge`, `in`, `contains`, `starts_with`, `ends_with`, `has_any`: false if the tested operand is empty.
- `has_any` with an empty list is false. `has_all` with an empty list is true, also for an empty field; with a non-empty list it is false for an empty field.
- `linked`: false if the link is empty or the target is not visible to the current user. `any_linking`: false if no visible record links here.
- A value function of an empty argument is empty (`date_add`, `date_start`, `date_of`).
- `not` is plain negation of the above.

### 3. Types

| Type | Literal `value` | Operators |
|---|---|---|
| `text` | non-empty string | `eq`, `ne`, `in`, text tests, `ci` |
| `number` | decimal as a string: `-?digits(.digits)?`, at most 40 characters | equality, ordering, `in` |
| `bool` | JSON boolean | `eq`, `ne` |
| `date` | `YYYY-MM-DD` | equality, ordering, `in`, date functions |
| `time` | `HH:MM:SS` | equality, ordering, `in` |
| `datetime` | `YYYY-MM-DDTHH:MM:SSZ`, UTC, second precision | equality, ordering, `in`, `date_of` |
| `user` | uuid | `eq`, `ne`, `in` |
| `choice` | integer id of the option | `eq`, `ne`, `in` |
| `link` | integer id of the record | `eq`, `ne`, `in`, `linked` |
| `multi` | no literal; fields only | `has_any`, `has_all`, `is_empty` |

- Both sides of a comparison have the same type. `in`, `has_any` and `has_all` take literals only; text tests take a literal on the right.
- **Numbers are exact.** They travel as decimal strings in expressions and in the records handed to the Rust and JS evaluators, and are compared digit by digit. `12.5` equals `12.50`; `-0` equals `0`. No evaluator converts a number to a double.
- **Text comparison is exact and case-sensitive** unless `ci` is set. With `ci`, both sides are lower-cased with the full Unicode mapping without language rules: `lower(x COLLATE "pg_unicode_fast")` in PostgreSQL 18, `str::to_lowercase` in Rust, `toLowerCase()` in JS. "Straße" and "STRASSE" stay different.
- `%`, `_` and `\` in a text test are ordinary characters; the compiler escapes them for `LIKE`.
- Text and multi-choice fields never store an empty value; the record service turns "" and an empty set into empty.
- Month, quarter and year steps of `date_add` keep the day and clamp it to the end of the month (31 January + 1 month = 28 or 29 February). Weeks start on Monday.
- `today`, `now` and the time zone come from the session context, never from a clock inside an evaluator.
- `current_user` is never empty.
- Evaluators are typed: they need the field types of the tables involved. The vectors file carries them in `types`.

### 4. Hops

- `linked` and `any_linking` are one hop. Their `where` is evaluated on the other table and may refer to that table's fields and to the session, not to the outer record, and may not contain another `linked` or `any_linking`.
- Rows of the other table count only if the current user may read them.
- Link-many fields and n:m relations are reached through `any_linking` on the table that holds the link-one field (for n:m, the junction table). A direct two-hop form is not part of v1.

### 5. SQL compilation rules (binding for `no50kyear-query` and the policy compiler)

- Negation is pushed to the leaves; negated leaves add the `IS NULL` arm. Positive leaves stay in their plain, indexable form.
- Columns of the outer table are always qualified with the table name or alias. D1 found the reason: in `EXISTS (SELECT 1 FROM child c WHERE c.fk = id …)` an unqualified `id` is the child's.
- `any_linking` compiles to a correlated `EXISTS`. `linked` compiles to `col = ANY (ARRAY(subquery))` as decided in ADR 2. Measured in D1 on 10 M rows: `EXISTS` 7 ms whatever the condition; the array form 0.8 ms for a selective condition and 1 050 ms for one that matches 2 M rows.
- In the array form of a negated hop the subquery excludes NULL keys.
- Session lookups are wrapped in scalar subqueries (ADR 2).

### 6. Evaluators

- The SQL compiler and the Rust evaluator are authoritative. The JS evaluator drives form behaviour only; the server re-checks on save.
- No evaluator has a function the others lack. An evaluator rejects an unknown `op` or a type error instead of guessing. Unknown keys are refused by schema validation when a definition is saved.

### 7. Conformance

- `expression-ast-v1.vectors.json`: `{v, types, table, cases: [{name, expr, record, ctx, expect}]}`. 155 hand-written cases. It moves into `no50kyear-core` with package 2.4 and is run by all three evaluators in CI.
- A differential test generates random expressions and records and requires Rust, JS and PostgreSQL to agree. D1: 30 000 random cases over every node, 0 disagreements; a compiler with the `LIKE` escaping removed was noticed.
- Hostile text (quotes, backslashes, `%`, `_`, SQL fragments, non-ASCII case pairs) stays in the random pool.
- Every hand-written and random expression validates against the JSON schema; the schema refuses the malformed expressions tried.

### 8. Versioning

- Adding a node or an optional key is compatible and does not change `v`. Changing the meaning of an existing node requires a new `v` and a catalog migration that rewrites stored definitions.
- Structure changes revalidate every stored expression that names the changed field.

## Not in v1, designed to fit

Formulas (package 5.3) use the same node set and add value nodes; adding them is compatible under section 8. Intended shape, not frozen and not tested:

- Arithmetic `add`, `sub`, `mul`, `div`, `neg`, `round {arg, digits}` on numbers; an empty operand gives an empty result; division by zero gives empty.
- `concat {args}` on text; empty parts are skipped.
- `if {cond, then, else}` and `coalesce {args}`.
- Formulas are evaluated in SQL (generated columns) and in Rust. The JS evaluator does not get decimal arithmetic; forms show formula results from the server.

Also left out: comparing a field with a field of the linked record, hops deeper than one, text ordering (`lt` on text), fuzzy and full-text search (a view option, not a condition), geographic distance (3.x, PostGIS only).

## Consequences

- SQL habits do not apply: `ne` matches empty fields. The filter builder shows it as "is not", which is what it does.
- Because ordering on text is excluded, "sort by" is separate from the AST and uses the database collation.
- The record JSON handed to the JS evaluator carries numbers as strings.
- `ci` comparisons need expression indexes on `lower(col COLLATE "pg_unicode_fast")` to be fast; text tests need trigram indexes. Index policy is decided in 2.4.
- `no50kyear-query` needs the user's time zone in the session context (`date_of`, `today`).
