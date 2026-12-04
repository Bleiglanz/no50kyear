# Security review (plan 8.6)

The review of release 1.0, done on 2026-12-04 (PROGRESS Q159). It is a review
of the code by its maintainer, with three independent read-only reviews of
parts of it, fuzzing and the existing test suites. **No external review or
penetration test has been done** (PROGRESS E8). An operator who needs one should
commission it; `SECURITY.md` says how to report what it finds.

## What was checked

1. The security baseline of the concept (`docs/plan/FINAL-project.md` §9),
   point by point (below).
2. Dependency advisories: `cargo deny check advisories`, now part of CI.
3. Fuzzing (`fuzz/`): the expression AST through the Rust evaluator and both SQL
   compilers, and the import parser (CSV, JSON, XLSX), 20 minutes a run.
   The import parser ran 12 million inputs without a finding. The expressions
   found finding 5; after its fix, and after a false alarm of the target
   itself was corrected, a last run of 37 million inputs found nothing.
4. Attacks on tenant isolation, public links, file links, the script sandbox,
   uploads, archives, outbound calls and rate limits, by reading the code paths
   end to end. The ones that found something became tests.

The isolation suite (`no50kyear-web/tests/isolation.rs`) already tries every
route and method as a stranger, without a session and without the CSRF token,
and the permission tests of each package cover HTML, fragments, REST, export
and file URLs. Neither changed here, and both pass.

There are no MCP tools to test: the AI module (plan 5.9) is postponed.

## The baseline, point by point

| Baseline (§9) | State |
|---|---|
| Tenant and user context derived on the server only | Holds. The session token goes into `no50kyear.session`, and policies ask `SECURITY DEFINER` functions; API keys and link sessions are principals of their own. A key of one workspace on another's path is a 404. |
| CSRF tokens on all unsafe requests; `SameSite` cookies; session rotation on login | Holds. The CSRF check (HMAC, constant time) covers every page route and the browser API. The REST API and `/hooks` take no cookie. Cookies are `HttpOnly` and `SameSite=Lax`. Every sign-in (password, second step, SSO, invitation) gets a new token and ends the old session. **Fixed:** with `secure_cookies = auto`, the `Secure` flag depended only on `X-Forwarded-Proto`; an https `server.public_url` now sets it too. |
| Output encoding by the template engine; rich text through ammonia; strict CSP | Holds. `PreEscaped` is used only for rich text after `rich::clean` and for the template of a sandboxed component inside its sandbox. The CSP uses a nonce with `'strict-dynamic'`. **Added:** `X-Content-Type-Options: nosniff` and `Referrer-Policy: same-origin` on every answer, and HSTS over https. |
| Upload validation, size limits, content-type sniffing, optional malware-scan hook | **Fixed and added**, see findings 3, 4 and 7. The type is sniffed from the content and downloads are sandboxed. **New:** `files.scan_command`, the optional scan hook. |
| Outbound HTTP: allowlist, private-range blocking, timeouts | Holds: the allow-list compares parsed URLs, and private addresses are refused in the resolver at connect time, so DNS rebinding gets nowhere. There are no redirects; timeouts are 5 s to connect and 15 s (at most 60 s) in all, and answers are capped at 2 MB. **Fixed:** see finding 8. |
| Rate limiting on login, API and public shares | Holds. Sign-ins are limited per account and per client, second-step codes per account and per challenge, public links per link, API calls per key. **Fixed:** see finding 6. |
| Secrets and connector credentials encrypted at rest with a key outside the database | Holds: connection credentials are sealed with the instance key, and the app role cannot read the column. Webhook and inbound secrets are not granted to the app role. Session, link, file-link and API-key tokens are kept only as SHA-256. |
| Security event log | It existed but nothing read it. **Added:** `no50kyear admin audit`, and the events that were missing (finding 9). |
| No secrets in logs; diagnostics redact configuration | Holds. Token paths (`/p/`, `/f/`, `/invite/`) and query strings are left out of the request log. Configuration secrets are redacting types, and `doctor` prints none. Connector logs keep the request line and the beginning of the answer, never a header. |

## Findings

Severity: **high**, one person can take the instance down for everyone or reach
another tenant's data; **medium**, a member can hurt others or the service in a
bounded way; **low**, hardening.

| # | Finding | Severity | State |
|---|---|---|---|
| 1 | **A server script could switch off its own time limit.** The clock stopped while a host call was out. A script that left one waiting (`nx.….catch(); await null; for(;;){}`) then looped without being counted, and a loop that never gives way escaped the wall time as well: one record write or inbound call held a server thread and a database connection for good. | high | Fixed: the clock now runs exactly while the script's future is polled, which is when JavaScript runs, and the interrupt handler also checks the wall deadline. Test `a_call_left_waiting_does_not_stop_the_clock`. |
| 2 | **A 1.4 KB workbook made the server allocate 6 GB.** The import read an XLSX sheet as a dense rectangle, and a cell far from the others gave 100 million cells within the limits. A JSON file was parsed whole before its rows were counted, and a CSV row could have any number of cells. | high | Fixed: a workbook is read cell by cell, and only filled cells count. Its declared unpacked size is capped at 1 GiB, so no zip bomb gets past. All formats are limited to 10 million cells and 256 MiB of text, which also catches one long shared string repeated in every cell. JSON is read as a stream. Parsing runs off the async threads, at most two at a time. Test `what_a_file_costs_does_not_grow_with_where_its_cells_stand`. |
| 3 | **A restored or imported bundle kept the size, hash and type its archive claimed.** A size of 10¹⁵ made the bundle import allocate it at once and abort the process. | high | Fixed: size, hash and type are taken from the content, and buffers sized by a stored size are capped. |
| 4 | **Zip bombs in bundles.** An archive's entries were read into memory up to whatever size they declared. | medium | Fixed: an app's bundle (upload, comparison, import over an app) is refused beyond 1 GiB unpacked. The operator's own `no50kyear restore` keeps no limit. |
| 5 | **A date-time literal with a letter of more than one byte panicked the evaluator and the compilers.** Found by fuzzing; it is reachable through a filter in an address. | medium | Fixed (`is_datetime` asks for ASCII first). Regression cases in `no50kyear-core/tests/expr_vectors.rs`. |
| 6 | **Lockouts.** Anyone could block every invitation, because one bucket served the whole instance and every request counted against it. Wrong passwords for someone else's address from anywhere locked that person out. | medium | Fixed: only a wrong invitation token counts against the shared bucket. Passwords are limited per account and client, plus a wide limit per account (50 an hour) that stops guessing from many addresses. Test `wrong_passwords_from_elsewhere_do_not_lock_a_person_out`. |
| 7 | **Slow uploads held database connections.** A body sent a byte now and then kept its request's transaction open. | medium | Fixed: an upload ends after 30 s without data or 15 minutes in all. Test `an_upload_that_stops_coming_is_ended`. Operators should also set a body timeout at the proxy. |
| 8 | Outbound clients would have used a proxy from the environment, which resolves names past the private-address check. A path below an allowed base could leave it through `%2F` on servers that decode it. | low | Fixed: no proxy from the environment, and `%2F` and `%5C` are refused below a base. |
| 9 | Missing from the event log: failed sign-ins, connection credentials set or removed, webhooks made and their secrets renewed, inbound hooks made and their secrets renewed. | low | Added. A webhook's address is not logged, because it may carry a secret in its path. |
| 10 | PDF text extraction had no limit on what a page unpacks. | low | Fixed: 64 MiB while loading, 16 MiB per page; a page beyond that gives no text. |

## What is left, and why

- **A signed inbound call can be replayed within its 300 s window.** Anyone who
  captures one call (over TLS, so only the sender or a TLS-terminating party)
  can send it again. Inbound hooks that create records should use the
  upsert mode with a key, which makes a replay change nothing.
- **Server scripts can send mail** (`mail.send`) to any address, as the
  automation's "send mail" action can, limited by `mail.per_hour` per workspace.
  Only workspace administrators write server scripts; this is a feature, not a
  way around the rules, and the mail names the workspace.
- **Cookies have no `__Host-` prefix.** A site on a sibling subdomain could set a
  visitor cookie and sign a person in to the attacker's own account (login
  CSRF). Give the instance a host name with no untrusted sibling subdomains.
  Renaming the cookies would sign everyone out once; it waits for a release that
  does that anyway.
- **`style-src 'unsafe-inline'`.** No style text comes from a user: colours are
  checked as `#rrggbb` and rich text has no `style`.
- **Advisories that do not reach the program**, written down in `deny.toml`:
  `rsa` 0.9 (Marvin timing attack; this program only verifies signatures with
  public keys; no fixed version), `quick-xml` 0.38 (only in Typst's CSL reader,
  which print layouts never use), `chrono` and `chrono-tz` (unmaintained, with no
  vulnerability).
- Sessions last up to 30 days, idle up to 7 (`NO50KYEAR_SESSION_*`). That is a
  choice, and configurable.
- No external review or penetration test (PROGRESS E8).
