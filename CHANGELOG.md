# Changelog

What changed for the people who use and run No50kyear. The decisions
behind it are in `docs/PROGRESS.md`; what is built and what is not, in
`parity.csv`.

## 1.3.1 — 2026-12-07

Fixes from an independent review of 1.3:

- `no50kyear setup` stops when its input ends before a question without
  a default (it asked again forever), and a failed `init` leaves no
  configuration file behind, so that setup can run again.
- A calculated column of a view whose field is gone no longer stops the
  view from being saved; it shows nothing. Calculated columns read and
  give only texts, numbers, yes / no, dates, times and moments (a choice
  or a person showed its internal id); times are formatted.
- Two linked records changed in place at once in one form are saved
  apart (each sent the other's values).
- “Add several” reads labels that start with a bracket (“[A] Urgent”)
  as lines again; only text that begins like JSON is taken as JSON.
- Excel downloads (exports and public links) cut a text longer than a
  cell holds (32 767 characters) instead of failing.
- The answer of a server script's `nx.http` that cannot be handed to its
  `then` script is tried again a few times and otherwise named in the
  failed job.
- A calendar or Gantt chart on a page follows `at` and `span` of the
  page's address, as in its own view (it always showed today).

## 1.3.0 — 2026-12-06

- **Public view links as Excel**: a link made to give its records as
  data answers at `/p/{token}/data/records.xlsx` too.
- **Choice options as JSON**: “Add several” takes a JSON list of labels
  or of objects with `label`, `color` and `icon`.
- **More of the REST API**: `offset` paging beside `after`; a view
  through a print layout as one PDF (`…/views/{view}/print/{layout}`);
  the published scripts of a module with their source, and its pages
  with their components; `POST …/scripts/{script}/run` runs a server
  script as the key.
- **Columns by dragging**: administrators make a column wider by its
  head's edge and move it by its head; saved in the view at once.
- **Subtables in the list of tables**: a table whose records are deleted
  with a linked record is listed under that table on the app's page.
- **`no50kyear setup`**: the first installation by questions on every
  platform — configuration file, database, first administrator, and on
  Windows the service.
- **Changing linked records in place**: a linked record shown in a form
  and the rows of a linked grid turn into a small editor saved with their
  own revision.
- **Calculated columns of a view**: up to five per view, made in the
  formula builder, worked out for each row from what the visitor reads.
- **`nx.http` in server scripts**: through the queue like a connection —
  made once after the change is saved, the answer to the script `then`.

## 1.2.0 — 2026-12-06

- **Release files for every platform**: a tag builds the program for
  Linux x86_64 and aarch64 (archive and Debian package), Windows and
  macOS and attaches them, with `SHA256SUMS`, to the GitHub release. All
  of them, and `deploy/release.sh`, are built with S3 support; `doctor`
  shows what a program was built with (`build`).
- **Choice options** get an icon (an emoji before the label) and can be
  added several at once, one per line. The REST schema shows an option's
  colour and icon. Migration 45.
- **Navigation**: the tables of an app are numbered and can be hidden
  from members who do not build; an app can show those members its pages
  only (no list of tables, no app navigation). Hiding is no permission.
- **What a table keeps**: per table, no history of changes, and no file
  fields. Migration 46.
- **A deleted record comes back** from its history as a new record
  (administrators; pages and `POST …/records/{record}/restore`).
- **Synced tables** carry deletions as a setting says: keep, delete here
  what the other system no longer lists, or delete on both sides through
  an action that deletes (migration 47).
- **`nx.connection` in server scripts**, through the queue: the call is
  made after the change is saved, and its answer goes to another server
  script (`then`) in a job of its own.
- **Public view links as data**: a link made with “Also give its records
  as CSV and JSON” answers at `/p/{token}/data/records.csv` and `.json`
  with the same records and fields as its page.
- **REST API**: file upload and download (`/files`), the saved views of
  a table and the records a view shows, a record as a PDF through a print
  layout.
- **Forms**: a section can be shown only where a condition holds; the
  record a link leads to can be shown in the form; items and sections are
  dragged in the designer; a table can have form layouts for roles
  besides the default one.
- **Charts**: area, stacked bars, scatter, gauge, funnel and heat map,
  besides bar, line and pie.
- **Gantt charts**: milestones, planned dates (baselines) and the
  critical path.

## 1.1.1 — 2026-12-06

- **Claude as the language model** of the AI module: with
  `ANTHROPIC_API_KEY` (or `CLAUDE_API_KEY`) in the environment the server
  asks Claude (`claude-opus-5-5` unless `ai.model` says otherwise) through
  Anthropic's Messages API; `ai.provider = "anthropic"` does the same from
  the file. The systemd unit reads `/etc/no50kyear/no50kyear.env` if it is
  there; `doctor` shows the model that is asked.

## 1.1.0 — 2026-12-06

- **Windows service**: `no50kyear service install` registers the program
  as a service (started at boot, restarted after a failure, running as
  `NT SERVICE\no50kyear`); it migrates the database and serves, like the
  systemd unit, and logs to `no50kyear.log` in the data directory.
  `service uninstall` removes it (operator guide, Windows).
- **AI, part 1** (plan 5.9): a language model in `[ai]` (any endpoint of
  the OpenAI chat completions API, also a local one); off in every
  workspace until its administrators switch it on (settings, “AI”), with
  a limit of requests an hour, a test and the log of requests
  (`meta.ai_request`, migration 44); `ai.reasoning_effort` for models
  that think before they answer.
- **AI, part 2**: “Propose tables” on the page of an app — the model
  proposes new tables and fields as data, the engine checks every item,
  the administrator picks, and what is picked is made in one batch.
- **AI, part 3**: a filter from a sentence — the filter builder of a view
  is filled with conditions the visitor reads and applies.
- **AI, part 4**: “Write with AI” in the script editor — the draft is
  written anew from a request with the app's `nx.d.ts`, never published.
- **AI, part 5**: `nx.ai.text(prompt, { system })` and
  `nx.ai.object(prompt, schema)` in page scripts (`POST
  /_nx/w/{ws}/a/{app}/ai`), within the workspace's switch, limit and log.
- **AI, part 6: an MCP server** at `/api/v1/workspace/{ws}/mcp` for API
  keys with the new scope `mcp` — tables and fields, search, get, create,
  update, delete (with `confirm`) as the key's member, every call in the
  security event log.

## 1.0.0 — 2026-12-05

- **References and a compatibility promise** (step 8.8): the REST API
  (`docs/guide/api.md`) and the `nx` of scripts (`docs/guide/scripting.md`)
  are described in full; `docs/versioning.md` says what 1.x keeps stable
  and how something is deprecated. The user guides list the known
  differences to the generic Low Code Database, and `parity.csv` names
  the tests behind every feature. Changed before 1.0 fixes them: creating
  a table or a field through the structure API answers 201; refused
  records of an upsert are counted from 1; an upsert also takes ids as
  `POST …/records` does; a 429 carries `Retry-After`; wrong API keys are
  counted per client; server scripts have `nx.log`, throw `nx.Failure`
  and get 50 records if no limit is said; the editor checks server
  scripts against what the server offers.
- **Upgrades and platforms tested** (step 8.7): every release (0.1.0 to
  0.9.0) is upgraded to this one with a larger data set, and the way back
  is tested both ways — the dump taken before, and the workspace backups
  `migrate` writes, which the old release reads (operator guide, “Going
  back”). The Debian package carries `/usr/share/no50kyear/setup-local.sh`,
  which prepares PostgreSQL 18, the configuration, the database and the
  service in one go; tested on Debian 12 and 13 and Ubuntu 22.04 and 24.04
  without a network. macOS with launchd and Windows are tested on GitHub's
  machines. Fixed: role passwords that `init` generated were not found by
  later runs without the superuser; the launchd unit could not start
  (its log was in a directory the service's user could not write).
- **Connections to other systems** (step 8.1): administrators of a
  workspace make connections to web services (settings, “Connections”) —
  a base address, an authentication (a key in a header, a bearer token,
  user and password) and named actions (method and path, values of the
  input in the path). The credentials are sealed with the new instance
  key and never shown again. Actions are called by automations (“Call a
  connection”, once the change is saved), by page scripts
  (`nx.connection(name).invoke(action, input)`, for the roles the
  connection lets) and from the connection's page, which tries one and
  keeps a log of the latest calls. Backups carry connections without
  credentials.
- **The instance key** (`NO50KYEAR_KEY_FILE`, default `instance.key` in the
  data directory) is made at the first start; `doctor` reports it. Keep a
  copy with the database backups. Migration 37.
- **The REST connector** (step 8.2): connections authenticate with OAuth 2
  client credentials too, have their own time limit (1 to 60 seconds),
  and actions that read a list say where its records are in the answer
  (`data.items`) and how it pages — numbered pages, offset and limit, a
  cursor in the answer, or the `Link` header. Trying such an action on
  the connection's page goes through the list page by page. The log of
  calls keeps the request (method and address) and the beginning of the
  answer. Migration 38.
- **Synced tables** (step 8.3a): a table takes its records from a list a
  connection reads — a key field and, for each field, where its value is
  in a remote record (a JSON Pointer) — on a schedule or when asked
  (“Sync now”). Runs read the list page by page, go on where they
  stopped, import like a file import (same checks and automations) and
  are logged with their counts and the records not taken. The fields a
  sync fills are read only for everyone else. Backups carry syncs; a
  restored one is off. Migration 39.
- **Synced tables both ways** (step 8.3b): a sync can also send — only,
  or both ways — through an action that makes a remote record (whose
  answer gives the key) and one that changes it; each run sends the
  records changed here since both sides last agreed. When both sides
  changed a record, the other system, this table or the newer change
  wins, as chosen. Runs count what they sent and the conflicts. A field
  a sync fills can no longer be renamed, retyped or deleted while the
  sync names it. Deletions are not carried over. Migration 40.
- **Single sign-on** (step 8.4): people sign in through an OpenID Connect
  provider of the instance (`[oidc]`, `NO50KYEAR_OIDC_*`) — a button on
  the sign-in page, the code flow with PKCE, the ID token checked against
  the provider's keys. An account is linked by a verified e-mail address
  the first time and by the provider's subject after that; accounts can
  be made for unknown people (`oidc.create_accounts`). Administrators of
  a workspace say what a group of the provider gives there (members
  page, “Groups of single sign-on”), set again at every sign-in.
  `oidc.password_login = "admins"` keeps passwords for the
  administrators of the instance. Migration 41.
- **Private addresses are refused** for host names (step 8.2): a name in
  `http.allow` that leads to the loopback, a private network or a
  link-local address is no longer called — by `nx.http`, webhooks or
  connections — unless the operator sets `http.allow_private`
  (`NO50KYEAR_HTTP_ALLOW_PRIVATE`). Addresses given by number are reached
  as before.
- **Load tests and tuning** (step 8.5): measured with 500 workspaces, a
  table of 10 million records and 200 people at once; the numbers are in
  the operator guide ("Size and measured numbers"), the tool in
  `scripts/load-test.sh`. A search in a large table finds rare words
  through its indexes (row-level security kept PostgreSQL from them, so
  such a search read the whole table — 20 seconds for 10 million records
  — and under load the pool ran dry). Pages of someone in many workspaces
  are quicker. Two sample installs at once no longer deadlock, and what a
  restore or an installed sample makes is settled before it is shown
  (its index builds no longer wait for each other). Index builds wait as
  long as they need for older transactions instead of failing after
  10 seconds. Requests run without JIT compilation. New settings
  `NO50KYEAR_DB_POOL` (connections, default 10) and
  `NO50KYEAR_DB_STATEMENT_TIMEOUT` (default none). Migrations 42 and 43.
- **Security review and hardening** (step 8.6): the review is
  `docs/security-review.md`, the policy for reporting `SECURITY.md`.
  Fixed:
  - A server script that left a host call waiting could escape its time
    limit and hold a server thread for good.
  - A small crafted workbook could make an import allocate gigabytes.
    Files are now read cell by cell, within 10 million cells and 256 MB
    of text, and a workbook within 1 GB unpacked.
  - A restored or imported bundle kept the size, hash and type its archive
    claimed; a bundle may unpack to at most 1 GB.
  - A date-time with a letter of more than one byte made a filter panic.
  - Wrong passwords for someone else's address, from anywhere, locked that
    person out. They now count per address, with a wider limit for the
    account (50 an hour).
  - Anyone could keep all invitations from being opened.
  - Slow uploads held database connections. An upload now ends after 30 s
    without data or 15 minutes in all.
  - Outbound calls ignore proxies from the environment and refuse `%2F`
    below an allowed address.

  New:
  - Every answer carries `nosniff` and `Referrer-Policy`, and HSTS over
    https. An https `NO50KYEAR_PUBLIC_URL` makes cookies `Secure`.
  - Failed sign-ins, connection credentials and the secrets of webhooks
    and inbound hooks go into the security event log, which
    `no50kyear admin audit` prints.
  - An optional virus scanner for uploads, `NO50KYEAR_FILES_SCAN_COMMAND`.
  - PDF text extraction is limited in what it unpacks.
  - Dependency advisories are checked in CI, calamine is upgraded to 0.39,
    and fuzz targets are in `fuzz/`.
  - JSON imports keep numbers as written (`12.50`, no longer `12.5`).

## 0.9.0 — 2026-12-02

The end of step 7: a new look, free placing on print layouts, a backups
page, the branding of an organization and a fuller home page of a
workspace. Upgrading from 0.8: see the operator guide, “From 0.8 to 0.9”.

- **A new look:** the pages are liquid glass. The top bar, the side
  column, the record panel and messages are frosted panes floating over a
  quiet background of two colour glows; the content sits on a nearly
  solid sheet, so grids and forms read as before. Buttons are raised keys
  that sink when pressed, fields glow when they have the focus, and
  corners round more the larger a thing is. A new action colour, a deep
  teal. Light and dark follow the system; with reduced transparency or
  more contrast the panes are solid, with reduced motion nothing moves.
  An organization's colours tint the glass.
- **Print canvas** (plan 7.7): a text, fields, a picture or the page
  number of a print layout can be placed freely — dragged to a spot of
  its header, body or footer on a canvas drawn at scale with a grid of
  1, 2, 5 or 10 mm, and resized by its corner, or with the numbers typed.
  Placed blocks of the header and footer are printed on every page,
  those of the body on the first page with the flow below them. Lists
  and everything else keep flowing as before; layouts without placed
  blocks print as they did.
- **Backups page** (plan 7.8): the administrators of a workspace see its
  backups under its settings, write one at once, download one, restore
  one as a new workspace or put it in the place of the workspace after a
  confirmation.
- **Branding** (plan 7.8): an organization's administrators give its
  workspaces' pages a colour for the top bar, one for the side column and
  a logo. Migration 36.
- **Workspace home** (plan 7.8): the page of a workspace shows what
  changed lately, each change leading to its record, and the newest files
  of the documents area, as the visitor may see them.

## 0.8.1 — 2026-12-02

- Fixed: mails of one workspace sent by two jobs at the same moment could
  both find room for the last mail of the hour, so `mail.per_hour` was
  passed by one now and then (since 0.5). The count is now taken under a
  lock of the workspace's mails, and a mail being sent counts.

## 0.8.0 — 2026-12-02

App bundles, templates and the data-model graph. The sample's data model
is laid out from left to right; the template gallery offers it as
"Inventory" beside "Tasks". Upgrading from 0.7: see the operator guide,
“From 0.7 to 0.8”.

- **App bundles** (plan 7.5): an app is exported from its page as one
  `.zip` file — its tables, fields, views, forms, print layouts, rules,
  automations, scripts and pages, and if asked its records and their
  files — and imported into another workspace as a new app, attributed
  to whoever imports it. A bundle names nobody. On the command line:
  `no50kyear bundle export` / `import`; `no50kyear restore … --adopt`
  makes a bundle a workspace of its own. A newer bundle of an app goes
  over the app after a comparison of what it adds and changes; nothing is
  taken away and the app keeps its records (`bundle import --into`).
- **Templates** (plan 7.5): a gallery in every workspace with the starter
  templates Inventory and Tasks and the templates of the organization,
  installed as a new app with or without their sample records; an app is
  published as a template of the organization from its page. Migration 35.
- Fixed: a restore (and the installed sample) kept the numbers of choice
  options and people inside conditions — filters and highlighting of
  views, rules, form conditions, automations, components — as they were
  in the backup. Where the instance already had other options, such a
  condition looked at the wrong option or none: the sample's automation
  that acts when an order is received did not run. They are now
  renumbered as everything else is.
- **Data model** (plan 7.6): a graph of an app's tables, fields and
  links on a page of its own, for administrators. Tables are moved by
  dragging and stay where they are put (kept in the table's settings,
  carried by backups and bundles); a link is started by dragging from one
  table onto another; tables, fields and links are made from the page.

## 0.7.0 — 2026-11-30

Custom components and the documents area. The sample's dashboard has a
custom component, and its documents a folder of data sheets. Upgrading
from 0.6: see the operator guide, “From 0.6 to 0.7”.

- **Custom components** (plan 7.3): a script of the kind “Custom
  component” is a JavaScript module with an HTML template, CSS and the
  props it takes, written and published like the other scripts. A page
  shows one as the component “Custom component”, a form layout across a
  section with the record of the form. It runs in a shadow root of its
  own with `nx` as whoever looks at it, or — ticked “Sandboxed”, for code
  from elsewhere — in a frame of its own with no way to the page, the
  session or the network and an `nx` that only reads records, shows a
  message and opens a record. A component that fails shows that in its
  place. Migration 33.
- **Documents** (plan 7.4): every workspace has a documents area —
  folders of files that belong to no record, which editors and
  administrators fill and administrators can limit to some roles; a
  search of names and of the text in text files and PDFs, over those
  folders and the files of the records you read; the records that hold a
  file; links that give one file to anyone for up to 90 days
  (`nx.files.share` / `unshare` for scripts). Migration 34.
- The sample: the dashboard shows the items that run lowest as a custom
  component (“Running low”, a bar of each stock against its minimum); the
  documents have a folder “Data sheets” with the sheet of a hex bolt.
- A restored file whose text was never read has it read after the
  restore.

## 0.6.0 — 2026-11-30

Two more kinds of view: the Gantt chart and the map. The sample has a
time line of its purchase orders and its suppliers on a map. Upgrading
from 0.5: see the operator guide, “From 0.5 to 0.6”.

- A view can be a **Gantt chart** (plan 7.1): a bar per record from its
  start to its end, by days, weeks or months, with progress, groups,
  colours and today marked; bars are dragged to move them and stretched
  at their end, and a dependency is drawn from one bar to another through
  a link of the table to itself, shown as an arrow and taken away by a
  click. Also as a component of a page. Migration 31.
- A view can be a **map** (plan 7.2): a point for every record with a
  place, close ones grouped with their number, a popup with the view's
  columns that opens the record; without map tiles, a table of the
  places. Also as a component of a page. Migration 32.
- The sample: the purchase orders as a time line from order to delivery,
  grouped by supplier; the suppliers with a place and a map.
- `no50kyear restore --adopt`: a new workspace from a backup becomes the
  restoring person's, as when a sample is installed from the pages — no
  placeholders for the people the backup names.

## 0.5.0 — 2026-11-30

Server-side logic: automations that run for every write, whatever its
origin, on a schedule or for other systems; mail and PDFs from them;
webhooks both ways; the structure API; scripts on the server. Upgrading
from 0.4: see the operator guide, “From 0.4 to 0.5”.

- **The sample** keeps each item's stock with its movements by an
  automation (the button “Take one out” only books the movement now),
  mails the administrators when an item falls below its minimum, sends a
  placed purchase order as a PDF, and has a nightly script that proposes
  orders — switched off, it needs server scripts.
- **Automations:** a table can have automations, which run
  when its records are made, changed or deleted and a condition holds.
  They set fields, make or change linked records, delete records, or
  refuse the write with a message. Every save is kept as a version.
  Fields and tables an automation names cannot be renamed or removed
  while it names them. Automations are in backups (migration 22). They
  are put together by pointing on the page “Automations” of a table —
  conditions as tests of fields, values as in the formula builder, with
  every field also as it was before the change — and listed there to
  switch off, order and delete.
- **Automations run** in the write that sets them going: what they do is
  saved with it, and a refusal or an action that fails saves nothing of
  it. They act as whoever writes, under their rules, or — chosen per
  automation — as the workspace's automation user with a role an
  administrator gives it (migration 23); history names it. They set one
  another going at most 3 deep and make at most 200 changes for one
  write (`[automations]` in the configuration). A refusal is shown in
  the reader's language.
- Automations run alike for every way records are written: forms, the
  grid, bulk changes, imports, the REST API and page scripts. An
  administrator can import without them (noted in the audit log). The
  role of “Automation” is given on the members page.
- **Mail as a service:** mails of automations and scripts (from the next
  steps on) go through the job queue, only after the change that sends
  them is saved, and are retried. They come from the installation's
  address with the workspace's sender name and reply-to address (its
  settings, “Mail”); a workspace sends at most `mail.per_hour` (500) an
  hour, more wait. Administration → Mail server sends a test mail.
- **Automations send mails and print:** “send a mail” (to an e-mail
  field, a member in a user field, the members of a role or typed
  addresses, in each member's language, with `{field}` placeholders,
  optionally with the record's PDF) and “print the record into a file
  field” (migration 25). Both happen only once the change is saved.
- **Automations on a schedule:** times as a cron expression in a time
  zone; each time, the automation runs on the records its condition
  finds, as the automation of the workspace (migration 26).
- **Server scripts:** QuickJS is built in for scripts that run on the
  server, off until the operator switches it on (`scripts.server`), with
  limits per run and how many run at once; `doctor` checks it. A script
  of the kind “On the server” runs as the automation action “run a
  script on the server”, on a schedule, or for an inbound webhook, with
  `nx` for records and mail in the same transaction (migration 30).
- **Structure API:** an administrator key with the scope “structure”
  makes and changes modules, tables and fields through the REST API, with
  the same checks as the pages; each change answers with its plan, and
  one that takes something away needs `"confirm": true` (migration 29).
- **Inbound webhooks:** other systems call `/hooks/{workspace}/{app}/{name}`
  with JSON and the hook's secret (bearer or signature); each call makes a
  record of a table or changes the one its key names, with fields taken
  from places in the JSON, as the automation of the workspace, with a log
  of calls (migration 28).
- **Outbound webhooks:** automations call addresses of other systems with
  the record as JSON, signed with HMAC-SHA256, once the change is saved;
  retried for a day, with a delivery log and “call again” (migration 27).
  The list of addresses the server may call is now `http.allow`
  (`NO50KYEAR_HTTP_ALLOW`); the old names still work.
- **Job monitor:** the background jobs of a workspace by state with their
  counts; a job that waits can be taken out of the queue.
- **The runs of an automation** are logged: its editor page shows the
  latest, done, refused or failed, with the message, who wrote and how
  long it took (migration 24). Kept 30 days, refused and failed runs 90.

## 0.4.0 — 2026-11-29

(The number 0.3 is kept for the importer, which comes last. The AI module
the plan has in 0.4 is postponed and not in this release.)

- **The sample app** has a view "Stock" whose rows carry the button
  script "Take one out": it books a stock movement and lowers the item's
  stock, through `nx`, as whoever presses it.

- **Pages:** an app can have pages of components on a grid of twelve
  columns — texts, saved views (as rows, board, calendar, gallery, chart
  or pivot table), metrics, buttons, inputs, containers, tabs and
  accordions — arranged on a canvas by dragging, every move saved. Inputs
  set parameters in the address that filter the views and metrics; each
  component reads as the visitor and follows live updates. Pages can be
  hidden and limited to roles; they are in backups (migration 19).
- **Comments, mentions, notifications, bookmarks:** comments under the
  form of a record, seen by exactly those who may read the record;
  members mentioned are told on a notifications page (with the count in
  the top bar) and by mail if there is a mail server; “☆ Bookmark” keeps
  any page of a workspace as it is filtered, listed on the workspace's
  start page (migration 20).
- **Public links to a view:** an administrator makes a read-only link to
  a saved view — the address is shown once; an end day if wanted; revoked
  at once. Anyone with the address sees the view's records with the fields
  in the record itself, page by page, and nothing else of the workspace:
  the link is a principal of its own whose rows a policy made from the
  view's filter decides. Files only if the link allows them; a limit of
  requests per link; `nx.share.view()` for scripts. Not in backups.
  Database migration 21. The secret of a link and of an invitation is
  left out of the log of requests.
- **Who runs the instance** can be said under the login:
  `server.imprint` / `NO50KYEAR_IMPRINT`, shown as written.

- **A second step when signing in:** on "Your account", an authenticator
  app is set up with a QR code; signing in then asks for its code after
  the password. Ten recovery codes, each good once, for a lost phone; a
  code is never taken twice. `no50kyear admin reset-second-factor` turns
  it off for someone who lost phone and codes. Database migration 15.
- **Where you are signed in:** the account page lists every browser
  signed in with the account (browser, address, last use); one or all
  others can be signed out.
- **New field types:** appointment (a start and an end, optionally "no
  two overlap", also per room or person), duration (`1:30`, `90 min`),
  colour, icon, signature (drawn on a pad in the form), and choice and
  multiple choice from another table (the records a view of it shows,
  matched to the record). The history of a record names linked records
  by their labels. Database migration 16.
- **New kinds of view:** a gallery (cards with a picture), a chart (bars,
  a line or a pie, with the numbers as a table) and a pivot table (two
  fields, with the totals of rows, columns and all). A calendar can be
  made of appointments, and an entry's end dragged to another day.
  Database migration 17.
- **Calculated fields and rollups:** a field can be worked out by a
  formula from its record (put together by pointing, computed by the
  database), or sum up the records of a list of links as the reader sees
  them. Views highlight rows or cells by rules; a record form can show or
  allow changing a field only where a condition holds.
- **Scripts:** administrators write JavaScript for an app — scripts for
  buttons, one that runs when the app is opened, and global functions
  the others import — in an editor that checks them against the app's
  tables and fields as they are typed (CodeMirror with TypeScript, in the
  browser). A draft is seen only by administrators; what runs is the
  newest published version, and older ones can be taken back. Buttons go
  into form layouts and at the start of the rows of a view. Scripts use
  `nx` to read and change records with the rights of whoever presses the
  button, show dialogs and messages, open records, export and print, and
  — through the server, only to the addresses the operator allows
  (`NO50KYEAR_SCRIPTS_HTTP_ALLOW`) — call other servers (`nx.http`). The
  REST API lists records by equal values too (`where`). Database
  migration 18.
- **Content Security Policy:** every page allows only the scripts it
  carries itself (a new nonce for each answer) and what they load; nothing
  else runs in it.
- **Metrics for Prometheus** on an address of their own
  (`NO50KYEAR_METRICS_LISTEN`): requests by route with their duration,
  database pools, jobs, live-update streams.

## 0.2.0 — 2026-11-26

- **Live updates:** a page that shows a table follows what others change.
  A changed row is replaced by itself, new records are announced above
  the grid, and an open record form says when it is out of date. Operators
  with a reverse proxy: see "Starting" in the operator guide (the stream
  `/w/…/events` must not be buffered). Database migration 11.
- **Boards (kanban):** a view can be a board — a column of cards for
  every value of a choice, a person or a link. Cards are dragged between
  columns (the record gets the column's value) and within one; each board
  keeps its own order. Database migration 12.
- **Calendars:** a view can be a calendar — every record on the days from
  its start to its end (a date or date-time field), a month or a week at a
  time, coloured by a choice. Entries are dragged to another day, and a
  day offers a new record on it.
- **Rich text:** a field type written in the record form with buttons for
  headings, lists, quotations, links and emphasis. Whatever arrives — typed,
  pasted, imported or through the REST API — is cleaned to that list when
  it is saved; the grid shows the words, and the search finds them.
- **Location:** a field type for an address, a point (latitude and
  longitude), or both. With a tile source set by the operator
  (`NO50KYEAR_MAP_TILES`), a map in the record form sets the point by a
  click; without one nothing goes out to the internet. A view can ask
  whether a location is set or empty. Database migration 13.
- **The grid as a spreadsheet:** ranges are chosen with Shift and the
  arrow keys, Shift and a click, or the mouse; they are copied and cut as
  tab-separated text and pasted from any spreadsheet as one change (one
  value into a range fills all of it). Ctrl+D fills down, Delete empties,
  Ctrl+Z takes the last change back as long as nobody changed those
  records since. A view can keep up to three columns in place while the
  rest scrolls. A change of many cells is at most 1 000 cells.
- **Print layouts and PDF:** an administrator designs how a record of a
  table is printed — header, body and footer of texts with the record's
  values, fields, pictures from a file field, lists of linked records that
  go on over pages with their heading and totals, columns and page
  numbers — with a preview beside it, and says which roles may print with
  it. A record prints from its form (or is kept as a PDF in one of its
  file fields); every record of a view prints as one PDF by a background
  job. What is printed is what the person printing may read, in their
  language. Database migration 14.
- The sample “Inventory” has a board of purchase orders by state, a
  calendar of their deliveries (a new field “Delivery on”), a purchase
  order layout and a stock list of each storage location.
- The form editor explains itself in a box at its top.

### Upgrading from 0.1

Stop, replace the program, `no50kyear migrate`, start (operator guide,
"Upgrade"). Migrations 11 to 14 add and rewrite nothing that is there:
records, views, form layouts, rules and history stay as they were. A
reverse proxy must not buffer the new stream `/w/…/events`. The program
is about 40 MB larger: it makes PDFs itself, with the fonts it carries
(Noto Sans and Libertinus Serif, SIL Open Font License).

## 0.1.0 — 2026-11-24

The first release: a workspace is built without code and used by several
people, each with their rights.

### Building

- Organizations, workspaces and apps; tables with fields of seventeen
  types (text, long text, number, yes / no, date, time, date and time,
  choice, multiple choice, e-mail, phone, web address, user, link to a
  record, list of linked records, file, several files).
- Links between tables: to one record, lists, many to many; what happens
  to linking records when a record is deleted is a setting of the link.
- Changes of structure are planned, confirmed when they destroy
  something, and logged. A field or table goes to the trash first. The
  type of a field with values changes in the background.
- A form layout per table: tabs, sections, columns.
- Names of tables, fields and views in German and English.
- The sample "Inventory" to install and look around in.

### Working with records

- A grid with editing in the cell, a form in a side panel, optimistic
  locking, history per record and per workspace with putting back an
  earlier value.
- Views: saved, sorted by up to three keys (a choice by the order of
  its options, a person by name, a link by the label of the linked
  record), filtered with a filter builder, grouped, with a footer.
- Search in a table and over the workspace: by words, and from three
  characters on inside words.
- One change for everything a view shows; deleting ticked records or
  everything a view shows; a copy of a record with its lists.
- Files and pictures with thumbnails, in a directory or (own build) an
  S3 bucket.
- Import of CSV, XLSX and JSON with mapping, a check that really runs,
  and append / update / upsert; export of a view in the three formats.
  Large imports and exports run in the background.

### Rights

- Roles Administrator, Editor, Viewer and custom roles of an
  organization; rules per table for read, create, edit and delete with
  conditions on the record; fields and apps limited to roles.
- Enforced by PostgreSQL row-level security: the same in pages, exports,
  file links and the API.
- Invitations by link, or by mail with an SMTP server.

### For other programs

- A REST API for records with keys per workspace and an OpenAPI
  description per key.
- Readable views of every table in the database, and — where the
  operator allows it — a read-only database login per workspace for
  reporting tools.

### Running it

- One program and PostgreSQL 18. `init`, `doctor`, `migrate`, `serve`,
  `worker`, `backup`, `restore`, `admin`.
- A container image and compose file; units for systemd and launchd.
- Backup of a workspace into one archive, nightly and before a
  migration; restore as a new workspace or in the place of one.

### Known limits

See "Not in 0.1" in the guides (`docs/guide/`). The released binaries
are not signed; their checksums are published with them.
