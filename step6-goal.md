# Step 6 as one goal — server-side logic, release 0.5

Written 2026-11-29, after release 0.4.0. The aim: once the questions below
are answered, step 6 (spike S4 and packages 6.1–6.7) runs from start to
release in small increments, without anyone being asked anything on the way.

How to answer: write your choice after **Answer:** (a letter, "as
recommended", or your own words). **A question left unanswered is taken as
recommended**; the recommended option is always (a). Questions marked
**(must)** have no safe default and stop the work until they are answered.

The plan is `docs/plan/implementation-plan-step6.md`; where this file and
the plan differ, the answers here are a plan amendment, which goes into
`docs/PROGRESS.md` ("Plan amendments") before the work starts.

---

## How the work runs

The increments, in order. Each is one commit (or a few) with the package
id. Each is done only when its tests pass, fmt, clippy and the licence check
are clean, the isolation suite knows its routes, and the guides, parity and
changelog say what it changed.

1. **S4** — QuickJS host spike in `spikes/s4` (throwaway code plus
   `RESULT.md` with numbers): one script reads and writes records through
   the record service inside one transaction, with CPU, memory and stack
   limits; what a timeout in the middle of a transaction does; how async
   calls are bridged.
2. **6.1a** — rules as definitions: migration, `meta.automation` (trigger,
   AST condition, ordered actions), versions, in backups, catalog cache.
3. **6.1b** — the rule builder in the table settings (point and click,
   like the filter builder), enable / disable.
4. **6.2a** — hooks in the write transaction: `Records` runs the
   synchronous actions (set field, create / update / delete record, update
   linked records) before commit; a refused action aborts the write with
   its message; recursion guard and action budget.
5. **6.2b** — the same behaviour for every write path: pages, grid batch,
   bulk edit, REST, import (with "rules off", logged), scripts (`nx`).
   Tests that one rule fires the same way on each path.
6. **6.1c** — the execution log per rule (outcome, duration), its page,
   cleanup.
7. **6.5a** — mail as a service on the queue: the SMTP test page, sender
   settings per workspace, templates with placeholders in both languages.
8. **6.5b** — the actions "send mail" and "generate PDF and attach" (print
   layouts), and the mail with the PDF attached.
9. **6.4a** — scheduled automations (cron and time zone, run history),
   and the job monitor page (queue, running, failed, dead; retry, cancel).
10. **6.4b** — outbound webhooks on record events: signed, retried,
    delivery log, redelivery.
11. **6.4c** — inbound webhooks: an endpoint per app with a secret and a
    signature check, the payload handed to a rule.
12. **6.6** — the structure API (workspace, apps, tables, fields) through
    the DDL engine, with confirmation for destructive changes; OpenAPI; a
    "structure" scope on keys.
13. **6.3a** — the server JS runtime behind a cargo feature: pool,
    limits, no filesystem or process.
14. **6.3b** — the server `nx` bound to the services in the caller's
    transaction; "run script" as an action, in scheduled automations and
    webhook handlers; the global-functions module on both sides.
15. **6.7** — the reference app (a stock movement updates the item's stock
    through a rule; a low-stock rule mails; a nightly script makes
    purchase-order proposals), the exit-criteria tests, the upgrade from
    0.1.0 and 0.4.0, the container test, release files, version 0.5.0,
    changelog, guides.

The work stops only for the reasons in question 22.

---

## A. Order and scope

**Q1 — Order of the packages.** The plan says 6.1 → 6.7 in number order.
- (a) **Recommended:** as listed above: S4 first (so that 6.2 is built with
  the JS hooks in mind), then rules and hooks, then mail before webhooks
  (mail and PDFs are what the exit criterion asks for), then the structure
  API, then the JS runtime last (it is optional and the largest risk).
- (b) The plan's order: 6.1, 6.2, 6.3, 6.4, 6.5, 6.6, 6.7.

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

**Q2 — The server JS runtime (6.3) in the released binaries.** The plan
makes it a cargo feature; "instances built without the feature show rules
only".
- (a) **Recommended:** the feature is built into the released binaries and
  switched on per instance by the operator (`scripts.server = true`), off
  by default. One binary, one test matrix.
- (b) Released binaries without it; whoever wants it builds with
  `--features js`.
- (c) Built in and on by default.

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

**Q3 — If S4 shows that QuickJS cannot hold its limits inside a
transaction** (for example a timeout that leaves the connection in an
unknown state):
- (a) **Recommended:** 6.3 is built without in-transaction scripts:
  scripts run only in scheduled automations and webhook handlers, each
  with a transaction of its own that it opens through `nx.tx`; a record
  hook cannot "run script". Recorded as a plan amendment; the work goes on.
- (b) Stop and ask.

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

---

## B. Rules and hooks (6.1, 6.2)

**Q4 — Where rules run.**
- (a) **Recommended:** in the record service (`Records`), in Rust, inside
  the caller's transaction — every write path goes through `Records`
  already. No PostgreSQL triggers for rules.
- (b) As PostgreSQL triggers made by the engine.

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

**Q5 — As whom a rule acts.** The plan: "runs with the triggering user's
identity by default; run as automation role as an explicit setting".
- (a) **Recommended:** as the person whose write triggered it, under their
  rules, by default. An administrator can set "run as automation" on a
  rule: it then acts as a principal of the workspace of its own (a
  `meta.usr` of kind `system`, a member with a role the administrator
  chooses — viewer, editor, administrator or a custom role), logged with
  each run. Scheduled automations and inbound webhooks have no person
  behind them and always run as that principal.
- (b) Always as the triggering person; scheduled automations and inbound
  webhooks as the administrator who made them.

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

**Q6 — Rules that trigger rules, and limits.**
- (a) **Recommended:** a change made by a rule triggers rules again, up to
  a depth of 3; deeper is refused and rolls the write back with a message
  naming the chain. At most 200 actions per transaction. Both numbers in
  the operator configuration.
- (b) Changes made by rules never trigger rules.

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

**Q7 — Turning rules off for an import.**
- (a) **Recommended:** a box "without rules" on the import page, for
  administrators only, written into the audit log with the import's job.
- (b) Imports always run the rules.

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

**Q8 — Versions of a rule.**
- (a) **Recommended:** every save is a version kept with who and when
  (like published scripts); no drafts; a rule can be switched off without
  being deleted; the execution log names the version that ran.
- (b) No versions, only the current rule.

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

**Q9 — How long the execution log is kept.**
- (a) **Recommended:** 30 days, cleaned by the nightly maintenance job;
  failures 90 days.
- (b) Another period: ___

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

---

## C. Mail and PDFs (6.5)

**Q10 — Sender settings per workspace.** SMTP is configured per instance.
- (a) **Recommended:** per workspace only the sender's name and a reply-to
  address; the envelope and `From` address stay the instance's (no
  workspace can send as any domain it likes). At most 500 mails per
  workspace per hour, in the operator configuration.
- (b) A full sender address per workspace, if the operator allows it.

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

**Q11 — Placeholders in mail templates.**
- (a) **Recommended:** the `{field}` placeholders the print layouts have
  already (the field's text as the recipient's language shows it), in the
  subject and the body, both languages; the body is plain text with an
  optional HTML part cleaned by the rich-text allow-list. No conditions or
  loops in templates — no template language.
- (b) Something else: ___

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

**Q12 — To whom a rule can send mail.**
- (a) **Recommended:** to an address in a field of the record (e-mail
  field), to a user field's member, to members of a role, or to fixed
  addresses typed by the administrator. Mails go through the job queue
  and are retried; nothing is sent before the write commits.
- (b) Only to members of the workspace.

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

**Q13 — Testing mail without a mail server.**
- (a) **Recommended:** a small SMTP sink written in the test harness (no
  new dependency) receives what the tests send; the browser tests use the
  same sink.
- (b) A mail-catcher container (podman) for the tests.

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

---

## D. Schedules and webhooks (6.4)

**Q14 — Which addresses outbound webhooks may call.**
- (a) **Recommended:** the same allow-list as `nx.http`
  (`scripts.http_allow`, renamed to `http.allow`; the old name keeps
  working), nothing by default; no redirects. One list for everything that
  leaves the server.
- (b) A separate list for webhooks.

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

**Q15 — What an outbound webhook sends.**
- (a) **Recommended:** a JSON body with the event, the table, the record id
  and revision, and the record's fields as the rule's identity reads them
  (the same shape as the REST API), signed with HMAC-SHA256 under a
  secret per webhook (header `X-No50kyear-Signature`); retried with
  backoff for 24 hours; a delivery log with redelivery.
- (b) Ids only; the receiver reads the record through the REST API.

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

**Q16 — What an inbound webhook can do.**
- (a) **Recommended:** an endpoint `/hooks/<workspace>/<app>/<name>` with a
  secret (signature or bearer token), a body of up to 1 MB, handed to one
  rule of the app: create or update a record of one table, its fields
  mapped from places in the JSON chosen in the builder (no expressions); or,
  with the JS runtime on, to a script. Rate-limited per endpoint.
- (b) Only scripts handle inbound webhooks (needs the JS runtime).

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

---

## E. Server JavaScript (6.3)

**Q17 — Limits per invocation.**
- (a) **Recommended:** 1 s of CPU, 5 s of wall time, 32 MB of memory,
  512 KB of stack, all in the operator configuration; a script over a
  limit is stopped, its transaction rolled back, the write refused with a
  message, and the run logged.
- (b) Other numbers: ___

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

**Q18 — `nx.http` in server scripts.** A request to another server must
not hold a database connection while it waits.
- (a) **Recommended:** not inside a record hook (which runs in the write
  transaction); allowed in scheduled automations and webhook handlers,
  between transactions, to the allow-listed addresses only.
- (b) Never from server scripts.

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

---

## F. Structure API (6.6)

**Q19 — Confirming destructive changes through the API.**
- (a) **Recommended:** a change answers with its plan (instant / rewrite /
  destructive). A destructive one is applied only when the request says
  `"confirm": true`; without it the answer is 409 with the plan. Keys need
  the new scope "structure" and the administrator role.
- (b) Two calls: plan, then apply with the plan's id.

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

---

## G. Reference app and release (6.7)

**Q20 — The button script of 0.4 and the rule of 0.5.** In 0.4 the button
"Take one out" books the movement and lowers the stock itself. In 0.5 a
rule will update the stock for every movement.
- (a) **Recommended:** the button then only books the movement and the rule
  changes the stock, so that a movement made in the grid, by import or
  through the API counts as well; the bundle is made anew.
- (b) Keep both and let the rule skip movements made by the button.

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

**Q21 — The low-stock mail and the nightly proposals of the sample.**
- (a) **Recommended:** the low-stock rule mails the administrators of the
  workspace (no address in the sample); the nightly proposals script exists
  only where the JS runtime is on, and the sample says so.
- (b) Something else: ___

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

---

## H. Working rules for the run

**Q22 — When the work stops.**
- (a) **Recommended:** only when (1) a dependency outside FINAL-project
  §4.2 is needed (rquickjs is on the list; nothing else is expected), (2)
  the plan contradicts itself or an ADR in a way these answers do not
  settle, (3) a security question comes up that is not covered here (it is
  written to `docs/PROGRESS.md` "Open questions" first), (4) a failing test
  cannot be fixed after three honest attempts, or (5) something must be
  deployed or published beyond pushing commits. Everything else is decided,
  recorded in PROGRESS as a question "to confirm or overrule", and the work
  goes on.
- (b) Also stop after each package for a look.

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

**Q23 — Disk.** `target/` grows to about 65 GB in a session of this size.
- (a) **Recommended:** run `cargo clean` without asking whenever `target/`
  is above 60 GB between two increments, and report it at the end.
- (b) Ask each time (this stops the work).

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).

**Q24 (must) — Deployment.** Nothing of 0.4 is deployed; the VM runs
0.2.0.
- (a) Deploy 0.4.0 to the VM now, with the imprint text in its
  configuration (`vm-deployment` runbook, step 0), before step 6 starts.
- (b) Deploy nothing until 0.5.
- (c) Deploy each release (0.4.0 now, 0.5.0 at the end of step 6) without
  asking again.

**Answer:** (a) — 0.4.0 deployed on 2026-11-29 with the imprint; later releases are asked again.

**Q25 (must) — Release tags.** The tags of 0.1 and 0.2 were never
published; `v0.4.0` exists locally only.
- (a) Push `v0.4.0` now and each release tag after this one.
- (b) Keep tags local; the changelog describes the releases.

**Answer:** (a) — `v0.4.0` pushed on 2026-11-29; later release tags are pushed too.

**Q26 — The AI module (5.9).** Postponed by plan amendment 6.
- (a) **Recommended:** stays postponed; step 6 does not touch it.
- (b) Place it after step 6 / after step 7 / elsewhere: ___

**Answer:** As recommended (left blank by the owner; taken on 2026-11-29).
