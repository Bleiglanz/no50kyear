# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## State of the repository

No50kyear is a self-hostable relational low-code platform covering the generic Low Code Database 4 feature set, in early construction. Step 0 (spikes, ADRs 1–10, frozen expression AST v1 and `meta` catalog v1) is finished; step 1 is under way. `docs/PROGRESS.md` has the current state and the open questions; read it first.

What exists in code:

- `no50kyear-core`: service error type, configuration, typed catalog (`catalog`), the value of a field in its three forms (`value`), versioned JSON documents (`document`), message catalogues (`i18n`, texts in `assets/i18n/en.toml` and `de.toml`), number and date formatting and parsing per language (`format`). No I/O.
- `no50kyear-catalog`: pools (`Db`: app pool, small owner pool, small auth pool), migration runner, catalog loader, per-workspace cache with `LISTEN` eviction, and the test harness (`testing`, behind the cargo feature of that name).
- `no50kyear-auth`: users and passwords (argon2id), `Auth` (login with rate limit, `authenticate`, logout, own profile and password), session and CSRF tokens, sessions for jobs; `members`: custom roles of an organization, the members of a workspace, invitations by link, sent by `mail` if a mail server is configured (the message is written there by hand — lettre's builder brings a licence ADR 10 does not allow). The only crate that uses `Db::auth()`; nothing in it is decided by row-level security, every function checks the caller itself.
- `no50kyear-jobs`: the job queue on `meta.job` — `enqueue` in the caller's transaction, `Worker` (claim with `SKIP LOCKED`, wake by `NOTIFY`, retry with backoff, dead / failed, unknown kinds failed after 24 hours, per-workspace limit, takeover after a lease), `schedule` (cron entries with time zones), two built-in maintenance jobs. A handler that works on records calls `Context::begin()` and gets a transaction as the job's user.
- `no50kyear-files`: the store of uploaded files (`Files`: a directory, or with the cargo feature `s3` — off by default — a bucket, through `object_store`; thumbnails by the job `file.thumbnail`, the nightly `files.cleanup`) — `upload` reads a body as it comes, hashes it, finds out what it is and writes the row of `meta.document` on the caller's transaction; `find` is the permission check of every download; `read` gives the content.
- `no50kyear-ddl`: `structure` — organizations, workspaces (with their schemas and history table) and apps. Works on the owner pool and asks the database who the caller is (`Principal::bind`, then `meta.ctx_*`) before every write. `engine` — the DDL engine for tables, scalar fields and choice fields with their options: a `Change` is planned (`plan`: run and rolled back) or applied (`apply`: catalog rows and DDL in one transaction, structure log, follow-ups, cache announcement); destructive changes need confirmation. `followup` runs what must not run in that transaction (index builds, validation, search refresh), as the job `structure.followups`. `history` makes next month's history partitions (job `history.partitions`).
- `no50kyear-query`: the statements for records of user tables (sea-query): identifiers from the catalog, values bound.
- `no50kyear-records`: the record service — `Records::open(conn, catalog, table)`, then `get`, `page` (keyset), `create`, `update` with revision, `delete`, all on the caller's request transaction, each write in a savepoint; `history` (the entries of a record, restoring an earlier value). `export` (a view as CSV / JSON / XLSX) and `import` (a file, a plan, a run that can be a dry run) work through the same `page`, `create` and `update` as the pages: neither has SQL or checks of its own. Beyond 20 000 rows or records both are done by a job (handlers in `no50kyear-web::import` and `view::export`).
- `no50kyear-web`: `router(state)` with `/healthz`, embedded assets under hashed URLs, request id and log span, session and CSRF middleware in front of every route, `/login`, `/logout`, `/account`, and the shell (`page.rs`) with the pages for the start, `/admin`, `/o/{org}`, `/w/{ws}`, `/w/{ws}/a/{app}`, tables and their fields in builder mode (`table.rs`), the permission rules of a table (`table/rules.rs`; their conditions are made in the filter builder, which leads back with the condition in the address), members, roles and invitations (`members.rs`), the structure log, and the table view (`view.rs` with the grid script `assets/js/grid.js`; `assets/js/files.js` is the upload control of a file field in the record form): saved views as tabs, keyset paging, order by up to three keys, groups, a footer, the quick filter and the filter builder (`view/builder.rs`), the settings of a view (`view/settings.rs`), cell editing through the batch endpoint, and the record form in the panel (saved as a whole with its revision). What a view shows is its saved definition (`ViewDef`) with what the query string says instead; nothing unsaved lives anywhere else. A handler builds a `Page` and calls `page::render`, which answers the full page, the content fragment or the panel alone; after a change it calls `page::go`, and for a refused form `page::form_again`. Handlers take `Current` (the principal) or `SessionTx` (principal plus request transaction); both send a visitor without a session to the login. Errors become responses in `error::respond`.
- `no50kyear-api`: the REST API under `/api/v1/workspace/{ws}` (records, schema, upsert, changes, CSV import, an OpenAPI document per key). A caller is an API key (`Authorization: Bearer`), never a cookie; every handler takes `Caller` (the key's principal, a transaction as it, the catalog) and calls the same services as the pages. Mounted by `no50kyear-web::router`, outside its session and CSRF middleware. `browser_router` is the exception: some of the same handlers under `/_nx/w/{ws}/…` for page scripts (and `nx.http`), with the browser session as the caller (`BrowserCaller`), mounted inside that middleware.
- `no50kyear-cli`: the `no50kyear` binary. `serve` (web server plus job workers; `--init` prepares the database first), `worker`, `init` (the bootstrap of ADR 5 from the configuration: roles, database, extensions, migrations, first administrator; `--print-sql`), `doctor` (configuration, database, migrations, privileges, forced row-level security, disk; `--alive` is the container health check), `migrate` and `admin create-user` / `reset-password` work; `backup` (a workspace into one archive: catalog rows, rows by `COPY`, history, files) and `restore` (the archive as a new workspace, built through the engine as a named administrator, `--as`) work; `restore --replace WORKSPACE` puts the archive in the place of what a workspace holds, which keeps its number, members and keys (one transaction).
- `deploy/`: container image, compose file, systemd and launchd units, and two test scripts (`test.sh`: the image with PostgreSQL 18 in podman; `test-tls.sh`: verified TLS to the database).
- `no50kyear-pdf`: a print layout (`no50kyear_core::print::PrintDef`) and the data of one record (`print::Data`, all text) as a PDF through Typst, in the process, with the fonts of `assets/fonts`; `join` puts PDFs one after the other (lopdf). The data is read by `Records::print_data` as the caller; pages and the job `records.print` are `no50kyear-web::view::print`, the designer `table/prints.rs`.
- `no50kyear-script`: the browser scripts of an app (plan 5.5) — modules (`globals`, `on_open`, `button`), drafts, published versions, on the caller's transaction (migration 18), `declarations`, the generated `nx.d.ts`, and `http`, the allow-list and the call of `nx.http` (reqwest); the QuickJS host comes in step 6. `migrations/0001_meta_v1.sql` is the frozen catalog; later files only add to it (14: `meta.print_layout`; 11: the history trigger announces what it writes, for live updates; 2: job indexes, 3: record history, 4: the history trigger leaves out columns of running type changes, 5: `meta.announce_definitions`, which a saved view calls so that caches drop the catalog; 7: the column `search_text` for the user tables there are — the engine's `search_function` and that migration must write the same trigger function; 13: the type `meta.location`; 16: the field types of 5.1 in the CHECK of `meta.field.type`; 17: the view kinds `chart` and `pivot`; 18: `meta.js_module`, `meta.js_draft`, `meta.js_version`; 19: `meta.page`, `meta.component`; 20: `meta.notification`, `meta.bookmark` and `ws_<n>.comment` with its policies per table). A migration must run again without harm on a database that has its objects (the upgrade test does that). They are embedded and applied by `no50kyear migrate`; a new file must be added to `MIGRATIONS` in `no50kyear-catalog/src/migrate.rs`. `spikes/` holds throwaway code with result notes; nothing in the workspace depends on it.

Things that are easy to get wrong:

- `CatalogCache::get` takes the caller's connection on purpose: it reads `structure_rev` there, which is both the staleness check and — under row-level security — the membership check. Never hand out a cached catalog without it.
- The owner pool (`Db::owner()`) bypasses row-level security. Only `no50kyear-ddl`, migrations and maintenance jobs may use it.
- A session token is a secret: only its SHA-256 is stored, `Principal` never prints it, and it must not reach a log line or a page. The CSRF token is derived from it (`Principal::csrf`).
- Every unsafe method needs the CSRF token (header `X-CSRF-Token`, which the page layout makes htmx send, or form field `_csrf`). A new form needs the hidden field — except an `hx-delete` form: htmx 2 sends the fields of a DELETE in the address, so such a form has none (the header carries the token), and anything secret (a password) goes in a POST.
- A login is `Auth::sign_in`: without a second factor it opens the session, with one it gives a challenge (cookie `no50kyear_challenge`, `meta.login_challenge`, five minutes, five attempts) that `complete_sign_in` turns into a session with a code. `Auth::login` stays for callers that cannot ask for a code and refuses accounts with a second factor (`auth.second_factor_required`) — a new way to open a browser session must go through `sign_in` / `open_session`, never insert into `meta.session` itself. A TOTP code is taken once (`meta.second_factor.last_step`).
- Metrics (`no50kyear-web::metrics`) are labelled by route pattern, never by path or name, and served only on `server.metrics_listen`, never on the address of the pages.
- A message key in code is a literal second argument of `i18n::t` / `i18n::t_with`; an error code is a literal in `Error::new` / `FieldError::new` and needs the text `error.<code>` in both catalogues. `no50kyear-core/tests/i18n_keys.rs` reads the sources and fails on a missing, unused or computed key (computed keys go through `i18n::message`).
- Numbers, dates and times shown to a user are formatted only by `no50kyear_core::format`.
- Reads inside a workspace go through the request transaction (`SessionTx`), so row-level security decides and a non-member gets 404; changes of structure go to `no50kyear-ddl`, which checks the right itself. Never read catalog rows for a page through the owner pool.
- htmx attributes are inherited: an element with `hx-get` inside a form or panel that has `hx-target` sends its answer there unless it names its own target (`hx-target="this"`). The router tests do not see this; the browser tests do — run them after a change to markup that htmx acts on.
- htmx swaps every answer except 204 (`HTMX_CONFIG` in `page.rs`); an error must say where it goes (`error::respond` retargets to `#nx-messages`), a refused form answers with the form itself.
- Statements for user tables are written in `no50kyear-ddl::engine` only, from physical names it made itself (`ws_<n>`, `t_<n>`, `f_<n>`) and internal names the catalog checked; a default value is the only user input that reaches SQL text, through `default_literal`. A new kind of statement there needs the same care.
- Never `SET NOT NULL`, `ALTER COLUMN TYPE`, a foreign key or an index build directly on a table that may have rows (ADR 1 §6): they are follow-ups.
- A type change on a table with rows runs beside the field (PROGRESS Q90): a second catalog row in the state `pending`, a sync trigger, a backfill and the follow-up `contract`, which is not SQL but a call of `engine::contract`. Until then two rows of `meta.field` share an internal name; code that reads `meta.field` directly must leave `pending` out (`Table::field` and `active_fields` do). A conversion must give NULL instead of an error and must not depend on session settings (`conversion` in the engine).
- An error code passed through a helper is invisible to the key check; write `Error::new(kind, "literal")` / `FieldError::new(field, "literal")` where the code is chosen.
- The grid script holds no data and no text for people: values and revisions are read from the table, answers are `<tr>` that replace rows, messages come from the server (ADR 4 §3, ADR 8 §5). Every cell write goes through `PATCH …/records` — a paste, fill or deletion of a range is one batch there, at most 1 000 cells. Its range is two corners (record id + field), painted again after every swap: code that replaces grid rows outside htmx must send `nx:row-replaced` on `document`, as `live.js` does.
- The filter of a view is an AST expression (`no50kyear-core::expr::Expr`), compiled by `no50kyear-query::expr::compile` with its values bound; evaluator and compiler are held to the frozen vectors by `no50kyear-core/tests/expr_vectors.rs` and `no50kyear-query/tests/expr_vectors.rs`. A change to either must keep all vectors green; a new node needs vectors. `no50kyear-query::Filter` is only the one-test form the simple filter form shows; it is compiled through the same path.
- An exact number is a decimal string from the browser to the column and back (`Value::Number`); never an `f64`.
- A code of `no50kyear_core::value` is written as `refusal("field.…")` so that the key check sees it.
- A choice column holds the id of an option, a multiple-choice column an ascending `integer[]`, a user column a `uuid`, a file column the id of its document (`meta.document`), a column for several files a `bigint[]` of them in their order (ADR 11). A choice column has a foreign key into `meta.choice_option` and a user column into `meta.usr`, and e-mail, phone and web-address columns a CHECK of their form (`f_<n>_ref`, `f_<n>_ck`, made by `engine::column_constraint`; migration 9 writes the same for older tables and both must stay alike); arrays and file columns have none (PROGRESS Q89, Q98). The constraints exist only while the column is in use — a trashed column has none — and must never be stricter than `no50kyear_core::value`. `Records` checks what is written (`offered`); a new write path for records must go through it. The text of such a value needs the names behind the ids: use `Value::read` / `Value::show` with a `Reading` (in the web layer `Grid::read` / `Grid::text` / `Grid::display`), not `from_text` / `to_text`, which know only ids.
- A relation is one row of `meta.relation` and two fields (PROGRESS Q91): side a of a link to one record has the `bigint` column with the foreign key `f_<n>_fk`, side b (`link_many`) has no column; many to many has a junction table `t_<n>` (`a_id`, `b_id`) with its own policies and two `link_many` fields. Code that walks the fields of a table must expect `physical_column` to be `None`. Labels of linked records are read as the caller (`Records::names`), never through the owner pool.
- A record goes only through `Records::delete`, which deletes the records that link to it by a cascading relation itself, as the caller, and refuses if the caller could not delete all of them (`meta.linking_count` tells it how many there are past the rules). A `DELETE` on a user table anywhere else would let the foreign key take records along without asking their rules.
- An option's label is its text form everywhere, several joined by `; `: a label has no `;`, does not start with `#`, and is unique in its field per language.
- Record history is written by the trigger `meta.record_history` only (migration 3) and read under a policy per table on `ws_<n>.history`; an update that changes no field column writes no entry, so bookkeeping updates must not touch `f_<n>` columns.
- Search goes through `Records::search`, never through the columns `search` (words) and `search_text` (the text, trigram index, for finding inside words) directly: they have the content of every searchable field, and a caller who may not read one of them must not find by it (PROGRESS Q101 c).
- A page has two catalogs (`Inside::catalog`, `Inside::plain`): the first names tables, fields and views in the visitor's language and is what pages print; the second is as loaded. A form that edits a name must prefill it from `plain`, or a translation is saved as the main name. The REST API uses the catalog as loaded (`CatalogCache::get`), pages `get_in`.
- A form layout (`meta.form_layout`, `FormDef`) says where the controls of a record form stand and nothing about who may read or write: `view::arrange` places controls the form made for this visitor, and leaves out what was not made.
- A new route or a new method on a route must be added to `ROUTES` in `no50kyear-web/tests/isolation.rs`; the suite fails otherwise, and then tries the route as a stranger, without a session and without the CSRF token.
- Binary tests run against the shared test server, whose three roles have fixed passwords: a test must never let `no50kyear init` run with other role passwords there (it would `ALTER ROLE` under every other test).
- A job that works for a visitor (`records.import`, `records.export` in `no50kyear-web`) does everything on `Context::begin()` — the visitor's permissions, no owner pool — and keeps what it did where a second run finds it (`meta.import_row.state`, `meta.job.result`). Its page is for whoever started it (`created_by = meta.ctx_user()`).
- The read-only database login of a workspace (`no50kyear-ddl::bi`, role `<database>_ro_<workspace>`) reads everything in the two schemas of its workspace and bypasses row-level security on purpose. It must never get a privilege outside those schemas; whatever makes the schemas of a workspace anew must call `bi::regrant`, whatever removes a workspace `bi::dropped`. It exists only where the operator gave the owner role `CREATEROLE`.
- Live updates (`no50kyear-web::live`, `assets/js/live.js`): the history trigger announces a change on `no50kyear_records` (migration 11 — the function `meta.record_history` is defined there now), one listener per web process feeds the `Hub`, and `GET /w/{ws}/events` streams the changes of one table to a tab. An event carries ids only (record, what happened, revision): what a visitor may see is decided when the page fetches the row (`…/v/{view}/row/{record}`), never in the event. The stream ends its request transaction before it starts — a stream must never hold a database connection — and ends itself after ten minutes, so the browser comes back through the session check. A test or a page loop that GETs every route must leave the stream out: reading it does not end.
- A view is a board (kanban) if its definition has `board` (`ViewDef::kind`; the column `meta.view.kind` follows on every save). Where a card stands is kept per view (PROGRESS Q20) in the system column `pos` of the record's table (jsonb: internal name of the view → number; migration 12 and `engine` must make the same column and grant). `Records::placed` and `Records::place` are the only readers and writers; a view that gets another internal name takes its places along (`rename_places`). Setting `pos` is a change for the rules (the update policy decides) but writes no history and no revision — so nothing is announced to other pages for a move within a column. `pos` is in backups, by view name. Scripts under `assets/js` are served under addresses with their own hash and cannot import each other: they talk through events on `document` (`nx:board-stale`).
- A view is a calendar if its definition has `calendar` (start field, optional end and colour; not together with `board`). Where it stands is `at` / `span` in the address, kept by `ViewQuery::to`. It reads through `Records::page` with a condition on the days built as an AST (`date_of` for a date-time, so the statement and the page agree on the visitor's time zone); a drag moves start and end through `Records::update`. `live.js` sends `nx:board-stale` for a board and a calendar alike.
- A view is a gallery, a chart or a pivot table if its definition has `gallery`, `chart` or `pivot` (one kind per view; `view::gallery`, `view::chart`, `view::pivot`). Charts are SVG drawn in `view::chart` with no script; a chart and a pivot read only through `Records::groups`, so the rules and the filter decide as for a grid. A calendar on an appointment field selects by `start_of` / `end_of`, nodes of the AST (vectors in `docs/spec`).
- A calculated field has `settings.formula` (an AST value of formula nodes) and a `GENERATED ALWAYS AS … STORED` column compiled by `no50kyear_query::expr::compile_formula`, which takes only what `of_the_row` allows; nothing writes it (`Records::may_write`). A rollup has `settings.rollup` and an empty column; its value is `rollup_sql` from `WorkspaceCatalog::rollup`, in the select list (`Target::catalog`) and in the filter compiler — a statement for records must be given the catalog, or rollups read as empty. Decimal arithmetic in Rust is `no50kyear_core::decimal`, never `f64`.
- Form conditions (`FormItem::Field::visible_if` / `editable_if`) are decided on save by `held_to_layout` in `view.rs`; `assets/js/conditions.js` only helps while typing.
- Rich text (`FieldType::RichText`) is HTML in a `text` column, cleaned by `no50kyear_core::rich::clean` (ammonia, an allow-list) whenever it is read into a `Value`; `Value::check` refuses HTML that is not clean. Wherever it is shown as HTML it goes through `rich::clean` again inside `maud::PreEscaped` — never print a stored value unescaped otherwise. As text (cells, titles) it is `rich::plain`. The search reads it through `no50kyear_query::search_text`, which the engine's search function uses as well.
- A location (`FieldType::Location`, PROGRESS Q117) is one column of the composite type `meta.location` (address, lat, lon). For a row value `x IS NOT NULL` is false as soon as one part is missing: ask `NOT (x IS NULL)` (the required constraint `engine::has_value` and the negated "is empty" do). No value is SQL NULL, never a row of three NULLs. Statements read it as `to_jsonb(col)::text` and write `ROW($1, $2, $3)::meta.location`; restore stages it with its type. The map exists only with a tile source in the configuration (`[map]`); `assets/js/location.js` loads the vendored Leaflet then.
- The field types of 5.1 (PROGRESS Q122): a duration is an `interval` of whole seconds, read as `extract(epoch …)::bigint` (never its text, which depends on `IntervalStyle`); an appointment is a `tstzrange` `[start, end)` read as JSON of its two ends and written as `tstzrange($1, $2, '[)')`, and "no overlap" is the exclusion constraint `f_<n>_ex` (a follow-up; `settle_settings` in the engine makes and drops it, and the field it is counted within keeps its name and type). A signature is held like a file (`FieldType::holds_document`): a new place that treats file fields must ask `holds_document(s)`, and SQL that lists file types must name `signature` too. A choice from a table (`is_dynamic_choice`) names its source by internal names in `meta.field.settings` (`FieldSettings::source`), has no foreign key, and is offered and checked only through `Records::offered_records` / `on_offer`, as the caller — never read the source table another way for it.
- Every answer has a Content Security Policy (`no50kyear-web::csp`): a script runs only with the nonce of its answer (`csp::nonce()`, a task-local while the handler renders) or when a script with it loads it (`'strict-dynamic'`). A new `<script>` in a page must carry `nonce=(nonce)`; no inline handlers, no `eval`, no `hx-on`; htmx runs no swapped-in scripts.
- Page scripts reach records only through `/_nx/w/{ws}/a/{app}/t/{table}/records…`, which are the REST handlers of `no50kyear-api` (`browser_router`) with the session as caller (`session::browser_caller` puts a `BrowserCaller` in, behind the CSRF check). Anything a script can do must be something the visitor could do through the pages; a new `nx` function needs a server path with the same rules, never a shortcut. A published script is `/_nx/…/scripts/{name}.js`; drafts are for administrators only (row-level security on `meta.js_draft`). `nx.http` is `POST /_nx/w/{ws}/a/{app}/http`, made by `no50kyear_script::http::Outbound` only to the addresses of `scripts.http_allow` (compared as parsed URLs, never as text), without redirects or cookies; it must not hold a database connection while it waits. Scripts are in the catalog cache (`catalog::Script`): whatever changes a module's name or published version calls `meta.announce_definitions`.
- The editor's libraries (`assets/vendor/codemirror.js`, `typescript.js`, `typescript-lib.txt`) are made by `scripts/vendor-editor.sh` from pinned npm versions, never edited by hand; a change of version changes `THIRD-PARTY.md` too.
- Pages of an app (plan 5.4, `no50kyear-records::pages`, `no50kyear-web::pages`, migration 19): a page and its components are definitions (members read, administrators write); pages are in the catalog cache, components are read per request. Settings (`no50kyear_core::page::ComponentDef`) name tables, views, fields, scripts and parameters by internal name and are checked when saved (`pages::check`), but must be read with care when shown: whatever they name can be gone. A component that reads records is a fragment of its own (`…/pages/{page}/c/{id}`) that goes through `view::on_page` / `metric_on_page` / `offered_on_page`, i.e. `Grid::open` and `Records` as the visitor — never another way to records. Page parameters are the query string; a filter by one is built by the same `leaf` as the filter form. The page has one stream for all its tables (`events?tables=a,b`, events then name their table). The canvas (`assets/js/pages.js`) sends every drop and resize at once and swaps in the canvas the server answers.
- Comments (plan 5.6) are rows of `ws_<n>.comment`, made with the workspace's schemas (`structure::schema_statements`) and read under three policies per table that the engine makes and drops with the history policy (`engine::comment_policies`): whatever makes, trashes, restores or purges a table must keep them in step, and migration 20 writes the same SQL for older tables. They are read and written only through `Records::comments` / `add_comment` / `remove_comment`. Notifications (`meta.notification`) carry ids only; their text is read again as the person told (`comments::readable_body`). A mail about a record never carries its content. Bookmarks are paths inside their workspace (`bookmarks::inside`), never a URL.
- Typst markup (`no50kyear-pdf`) is made from the structure of a layout only: no text of a user or a builder is ever written into it — every label, value and text goes into `/data.json` and is printed as a string. A new block type keeps to that. Its world reads only fixed paths (Typst interns file ids for the life of the process), and `render` empties Typst's cache after each document; it is synchronous, so callers use `spawn_blocking`.
- Job handlers must tolerate running twice (a worker can die after the work and before the bookkeeping). The time limit of an attempt must stay shorter than the lease.
- Tests that start the binary wrap the child in the `Running` guard of `no50kyear-cli/tests/binary.rs`; an orphaned server keeps the test run's output pipe open and the run never ends.
- Work that makes many structure changes and then loads rows (a restore) makes them in one `engine::Batch` — one transaction, committed at the end: nobody sees it half done and no follow-up (an index build) runs before the rows are in. Changes applied one by one with a worker running deadlocked with the load.
- The sample bundle `assets/samples/inventory.zip` is a backup made by the ignored test `make_the_inventory_bundle` (`no50kyear-web/tests/sample.rs`); when the backup format or what a workspace is made of changes, make it anew and commit it.
- A backup is the catalog rows as they are (`no50kyear-ddl::backup`), and a restore reads them (`restore`): a new column or table of `meta` that describes a workspace must be added to both, or it is silently not backed up. `migrate` backs up with the new program a database that is still old: what a later migration made is read only where `meta.schema_migration` says it ran (as `prints` and `pos` are), and the upgrade test (`no50kyear-web/tests/upgrade.rs`) takes it away before it backs up.
- The nightly cleanup removes every document that no file column holds (`no50kyear-ddl::documents::mark_unheld`). A new place where a document id can be kept must be added there, or its files are swept away.
- Document ids are consecutive, so an id is never a permission: a document goes into a record only through `Records` (`may_attach`: the uploader or an administrator), and comes out only through `Files::find`, whose answer `Found::IfHeld` must be settled by `no50kyear_records::files::held` (a record the caller reads holds it, in a field and an app open to them).
- A file reaches a browser only through `Files::find` (never by reading `meta.document` and the store directly), and only with the headers of `no50kyear-web::files::download`: sandboxed, not sniffed, and shown in place only if it is a picture or a PDF.
- Names that reach SQL come from the catalog (`Table::physical_name`, `Field::physical_column`), which validates them when it is built.

CI (`.github/workflows/ci.yml`, on github.com/Bleiglanz/no50kyear; first run green on 2026-11-21): `cargo fmt`, the licence-header check (`scripts/check-spdx.sh`), `cargo clippy`, tests against PostgreSQL 18, a dependency licence check (`deny.toml`), and a build matrix for Linux x86_64 / aarch64 (static musl), Windows and macOS. The toolchain is pinned in `rust-toolchain.toml`.

## Documents and their precedence

- `docs/plan/FINAL-project.md` — concept: constraints, architecture, PostgreSQL design, scripting, frontend, security baseline, and the answered decision questionnaire (§14).
- `docs/plan/implementation-plan-step0.md` … `step8.md` — the work plan, one file per step / release (0 spikes → 1 foundation → 2 = 0.1 → 3 = 0.2 → 4 = 0.3 generic Low Code Database importer → 5 = 0.4 → 6 = 0.5 → 7 → 8 = 1.0).

**The "Decision log" in `docs/plan/implementation-plan-step0.md` is binding and overrides `FINAL-project.md` where they differ.** The body of `FINAL-project.md` was written with the ★ defaults; several answers departed from them. Known differences:

- Reference app is **Inventory** (items, categories, storage locations, stock movements, suppliers, purchase orders, order lines), not the invoice example in §11.2.
- PostgreSQL **18** is the minimum; `doctor` refuses older servers.
- The phase list in §12 is superseded by the step files (MVP split into 0.1 / 0.2; print layouts / PDF, SSE, kanban, calendar, rich text, location in 0.2; generic Low Code Database importer right after; AI and read-only public view links in step 5).
- Windows and macOS are fully supported server platforms, not just dev targets.
- Dropped: stored JS logic fields, email inbox, public forms, soft delete, generic Low Code Database 3 extras, quotas.
- Grid depth (click-to-edit vs. full spreadsheet behaviour) is undecided until spike S3.

Step 0 deliverables go to `spikes/s1…s7` (throwaway code plus a result note with numbers) and `docs/adr/` (ADRs 1–10). **Both step-0 schemas are frozen** (2026-11-21). Expression AST v1: ADR 3, schema and vectors in `docs/spec/`; adding nodes is allowed, changing existing ones needs a new version. `meta` catalog v1: ADR 6, `migrations/0001_meta_v1.sql`; later migrations add tables and columns, they do not rename or redefine existing ones. The user table is `meta.usr`.

## Fixed constraints

- PostgreSQL is the only durable store. Sessions, jobs and caches are tables; `LISTEN/NOTIFY` is the only bus (payloads carry ids only).
- Rust, one binary `no50kyear` with subcommands `serve`, `worker`, `init`, `doctor`, `migrate`, `backup`, `restore`, `admin`.
- Server-rendered HTML (maud) with htmx. No SPA, no client router, no client-side data store, **no frontend build step** — plain ES modules and handwritten CSS, embedded in the binary via `rust-embed`. Third-party browser libraries only if small and vendored; nothing fetched at runtime (air-gapped installs must work).
- JavaScript is the only language builders write. There is no proprietary script language and **no text formula syntax and no parser** — expressions are a JSON AST built point-and-click.
- UI in German and English from step 1; every message key must exist in both.
- Licence: dual MIT / Apache-2.0.

## Architecture

```
browser ── HTML + htmx ──► axum ──► services ──► PostgreSQL
   ▲   SSE (fragments)      │          ├─► job workers (tokio, same binary)
   └────────────────────────┘          ├─► JS runtime pool (optional QuickJS, cargo feature)
                                       └─► blob store (filesystem / S3)
```

Planned crates under `crates/`: `no50kyear-core` (domain types, expression AST, no I/O), `-catalog`, `-ddl`, `-query`, `-records`, `-auth`, `-jobs`, `-files`, `-script`, `-pdf`, `-web`, `-api`, `-cli`. See `FINAL-project.md` §4.1.

Layering rules:

- `no50kyear-web` and `no50kyear-api` contain no business logic; services never return HTML.
- HTML routes, htmx fragments and REST call the same services and the same authorization path. The same handler serves the full page and the fragment (`HX-Request`).
- Only `no50kyear-ddl` and `no50kyear-query` build SQL for user tables, and only from catalog lookups — **no identifier ever comes from request input**. sqlx for static catalog queries, sea-query for dynamic SQL.

### Data model

- One PG schema per workspace (`ws_<id>`); catalog in schema `meta`.
- One real table per user table, one real column per field, with opaque immutable physical names (`t_17`, `f_203`). Renames are metadata-only. Readable views (`ws_<id>_v.<internal_name>`) are regenerated on structure change for psql / BI use.
- System columns on every table: `id bigint identity`, `created_at/by`, `updated_at/by`, `rev`, `search tsvector`.
- View / form / page / component / print-layout definitions are JSONB deserialised into versioned serde types.
- Structure changes go through the DDL engine: plan → classify (instant / rewrite / destructive) → confirm → catalog rows + DDL in one transaction with `lock_timeout` → `structure_migration` log → cache invalidation. Dropped columns are renamed to `_trash_f_n` and purged later. Index builds run afterwards with `CREATE INDEX CONCURRENTLY`.

### Authorization

RLS is the primary mechanism; service checks are additional.

- `no50kyear_owner` owns schemas and runs DDL / migrations only. All request traffic uses `no50kyear_app`, which is not an owner and is therefore subject to RLS. Tables are created with `ENABLE` + `FORCE ROW LEVEL SECURITY`.
- Each request transaction sets only `set_config('no50kyear.session', <token>, true)`. Policies take user, roles and date from `SECURITY DEFINER` functions in `meta` that validate the token; they never trust settings the app role can write (ADR 2 §1, overrides `FINAL-project.md` §5.2).
- A third login role `no50kyear_auth` writes sessions, memberships and role assignments (login, logout, invitations, role changes). `no50kyear_app` has no privilege on those tables.
- No rule of a table may lead back to that table (ADR 2 §10); the engine refuses such rules (`engine::rules::check`).
- The policies of a user table are made from its rows in `meta.permission_rule` by `engine::rules` and nowhere else. Whatever adds, renames away or removes a column that a write policy looks at (a link) must call `rules::refresh`; a field that a rule names cannot be renamed, retyped or trashed.
- Permission conditions are expression ASTs compiled to SQL policies — never JS.
- Role lists of a field (`readable_roles`, `writable_roles`) and of an app (`access_roles`): no list is no limit, an empty list is administrators only. They are written only through `structure::checked_roles`. A page reaches an app through `Inside::app`, which answers 404 to who may not see it.
- Field permissions: the query builder omits unreadable columns; the record service rejects writes to non-writable columns.
- Tenant and user context is derived on the server only, never from a client-supplied id.

### Expression AST

Used for filters, visibility, conditional formatting, permission conditions and simple formulas. Three evaluators — SQL compiler, Rust evaluator, small JS evaluator (form show/hide; server re-checks on save) — share **one conformance test-vector suite**. No evaluator-specific functions.

### Frontend conventions

- Every screen is a URL; every dynamic part is a fragment with its own URL. State lives in PostgreSQL or the URL, never in browser memory.
- Every write carries the CSRF token and the record `rev`; a stale `rev` returns a 409 conflict fragment.
- Validation errors return the form fragment with field messages and preserved input.
- JS islands (grid controller, canvases, editors, map) persist per interaction and hold no authoritative state.
- Builder mode is the same routes with a session flag — no separate admin app.

## Testing and definition of done

- Integration tests run against real PostgreSQL (fresh database per test from a template database), not mocks.
- A feature is done only when it works through HTML, fragment and REST where applicable, **permission and tenant-isolation tests pass through every access path** (HTML, fragment, REST, export, file URL), it is covered by backup / restore, documented, and the parity register (`parity.csv`) is updated.
- The reference app (Inventory) is rebuilt in every step as the standing acceptance test.
- Plan sizes are relative (S < M < L < XL); the plans deliberately contain no calendar estimates.

## Sources of truth
- docs/plan/FINAL-project.md — concept; the decision log in
  docs/plan/implementation-plan-step0.md overrides it where they differ.
- docs/plan/implementation-plan-stepN.md — work packages, tasks, exit criteria.
- docs/adr/ — decision records. Never contradict an ADR; propose a new one instead.
- docs/guide/ — the operator guide and the user guide (English, German). A feature that changes what people or operators do changes them too, and its row in parity.csv (column `doc` points into the guides).
- docs/PROGRESS.md — current state. Read it first, update it last, every session.
  Its "Plan amendments" section overrides the order of packages in the step files.

## Hard constraints
- PostgreSQL is the only store. No SPA, no client router, no frontend build step.
- htmx for dynamic content; vanilla JS islands only, vendored into assets/.
- No user-facing text formula language. Conditions are the JSON expression AST.
- SQL for user tables is built only in no50kyear-ddl and no50kyear-query, only from
  catalog lookups. No identifier from request input.
- Request traffic uses role no50kyear_app; RLS is enabled and forced on every user table.
- Web and REST handlers contain no business logic; services never return HTML.
- UI strings go through i18n (de, en). No hard-coded user-facing text.
  CLI output, configuration errors and log lines are English only and not translated.

## Working rules
- One work package per session. Do not start the next one unasked.
- Tests run against real PostgreSQL, never mocks. A package is done only when
  its tests, cargo fmt, cargo clippy -D warnings and the isolation suite pass.
- Every feature gets permission tests through each access path it has.
- Do not add dependencies outside the list in FINAL-project.md §4.2 without asking.
- Do not change docs/plan/. If the plan is wrong, say so and stop.
- Commit per completed task with a message naming the package id (e.g. "1.6: ...").
- If blocked or a decision is needed, write it to docs/PROGRESS.md under
  "Open questions" and stop. Do not guess.

## Commands
- Container and TLS checks (podman, about a minute each): deploy/test.sh and deploy/test-tls.sh
- Upgrade from 0.1.0 with the real old binary (the 0.1.0 program in ~/.cache/no50kyear/no50kyear-0.1.0 or NO50KYEAR_OLD_BINARY; needs the dev database): deploy/test-upgrade.sh
- Release files (static Linux x86_64 archive, .deb, checksums, into dist/; needs cargo-deb): deploy/release.sh
- Browser tests (Playwright, Chromium and Firefox; needs the dev database): cd e2e && npx playwright test   (see e2e/README.md; pictures and the server log land in e2e/.state)
- Dev database: podman start no50kyear-pg18, then
  DATABASE_URL=postgres://postgres:no50kyear@127.0.0.1:5440/postgres (see docs/PROGRESS.md Q1)
- Test: cargo test --workspace   (needs DATABASE_URL to a PG 18 superuser; each test gets its own database
  from `no50kyear_catalog::testing::TestDb`, cloned from a template with the migrations applied)
- Single test: cargo test -p <crate> <test_name>
- S3 test (needs `--features s3` on `no50kyear-files`; skipped without a server): see docs/PROGRESS.md Q100 for the container and the NO50KYEAR_TEST_S3_* variables
- Lint: cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && scripts/check-spdx.sh
- Run: cargo run -p no50kyear-cli -- serve   (configuration from NO50KYEAR_* variables or --config FILE; `doctor` prints it)
- Every source file starts with `SPDX-License-Identifier: MIT OR Apache-2.0` (ADR 10).
