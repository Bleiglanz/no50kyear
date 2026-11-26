# No50kyear implementation plan — step 6: server-side logic (release 0.5)

> Previous: [[implementation-plan-step5]] · Next: [[implementation-plan-step7]] · Release: **0.5**

## Goal

Logic that runs for every write regardless of its origin (UI, REST, import): declarative rules, record automations, optional server-side JavaScript, scheduled jobs, webhooks, mail from logic, and the structure API.

## Work packages

| ID | Package | Size | Depends on |
|---|---|---|---|
| 6.1 | Declarative rules engine | L | 5.3, 2.1 |
| 6.2 | Record automation hooks in the write transaction | M | 6.1 |
| 6.3 | Server JS runtime (cargo feature) | L | spike S4, 5.5 |
| 6.4 | Scheduled automations, inbound and outbound webhooks, job monitor | M | 2.1 |
| 6.5 | Mail from logic, templates, PDF attachments | M | 3.7 |
| 6.6 | Structure API | M | 2.9 |
| 6.7 | Tests, docs, release 0.5 | M | all |

## Task breakdown

**6.1 Rules**
- Rule = trigger (on create / update / delete, optionally "when field X changes") + condition (AST) + ordered actions.
- Actions: set field, create record, update linked records, delete record, send mail, call webhook, generate PDF and attach, enqueue job.
- Builder UI in the table settings; rules are versioned definitions.
- Execution log per rule with outcome and duration.

**6.2 Hooks**
- The record service runs synchronous actions before commit, in the same transaction; failures abort the write with a message.
- Asynchronous actions (mail, webhook, PDF) are enqueued in the same transaction and run after commit.
- Recursion guard and per-transaction action budget.
- Identical behaviour for UI, REST, bulk edit and import (import can disable rules explicitly, logged).

**6.3 Server JS (optional)**
- Start with spike S4.
- `rquickjs` runtime pool; per-invocation limits for CPU time, memory and stack; no filesystem or process access.
- Server `nx`: same shape as the browser module, bound to the services inside the caller's transaction; `nx.tx`; `nx.http` through the allowlisted client; no UI functions.
- Hook points: record automations (as an action type "run script"), scheduled jobs, webhook handlers; global-functions module loaded on both sides.
- Runs with the triggering user's identity by default; "run as automation role" as an explicit setting.
- Instances built without the feature show rules only.

**6.4 Scheduling and webhooks**
- Scheduled automations with cron expression and time zone; run history.
- Inbound webhooks: per-app endpoint with secret and signature check; payload handed to a rule or script.
- Outbound webhooks on record events: signed, retried, delivery log, manual redelivery.
- Job monitor page: queue depth, running, failed, dead; retry and cancel.

**6.5 Mail**
- SMTP configuration test page; sender settings per workspace.
- Templates with field placeholders, both languages; attachments from files or a print layout.
- `nx.mail.send` and the rule action share one service; all mail goes through the queue.
- Inbox features are out of scope (F7).

**6.6 Structure API**
- REST endpoints for workspace, modules (apps), tables and fields: list, get, create, update, delete, through the DDL engine with the same confirmation semantics for destructive changes.
- OpenAPI updated; API keys get a "structure" scope.

**6.7 Quality**
- Tests: a rule fires identically for UI, REST and import writes; a failing synchronous action rolls back the write; a script that loops is stopped without leaving the transaction open.
- Reference app: stock movement updates the item's stock; low-stock rule sends a mail; nightly script creates purchase-order proposals.

## Exit criteria (0.5)

- Automations behave the same for all write paths.
- A purchase order PDF is generated and mailed by a rule.
- With the JS feature enabled, a script inside a transaction cannot exceed its limits or reach outside the allowlist; with the feature disabled, the instance works with rules only.

## Not in this step

Stored JS logic fields (dropped, C4), email inbox (dropped, F7), connectors (step 8).
