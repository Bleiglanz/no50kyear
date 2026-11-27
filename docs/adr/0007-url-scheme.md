# ADR 7 — URL scheme for pages, fragments, `/_nx/*` and REST

Status: **accepted by the maintainer on 2026-11-21**, 2026-11-21. The route table below is registered in an axum router in `spikes/adr7/` (56 routes, no overlap; 22 sample URLs reach the intended route).

## Context

Every screen is a URL and every dynamic part is a fragment with its own URL (`FINAL-project.md` §7). HTML pages, htmx fragments and REST call the same services. Step 1.8 names `/a/{app}/t/{table}/v/{view}`; REST mirrors the generic Low Code Database 4 shape; `/_nx/*` serves browser scripts from step 5.

## Decisions

### 1. Segments

- **Workspace: numeric id**, `/w/{ws}`. The catalog has no instance-wide unique workspace name (internal names are unique per organization), and the id survives renames.
- **App, table, view, field: `internal_name`.** URLs are readable and stable; renaming the display name changes nothing. Changing an internal name is a structure change and breaks bookmarks; the server answers the old URL with 404.
- **Record, job, document, migration: numeric id.**
- Lower-case, no trailing slash, no file extensions. A trailing slash is 404, not a redirect.
- Fixed segments are single letters or words that sit **between** variable segments (`/a/{app}/t/{table}/v/{view}/r/{record}`), so a table called `records` or a view called `rows` cannot clash with a route.

### 2. One handler for page and fragment

- A URL answers with the full page for a plain request and with its fragment for an htmx request (`HX-Request`). Responses carry `Vary: HX-Request`.
- Parts that load on their own have their own URL below the resource (`…/v/{view}/rows`, `…/footer`, `…/r/{record}/history`).
- State that should survive reload and sharing is in the URL: unsaved sort and filter of a view in the query string, the open record as `…/v/{view}/r/{record}`.

### 3. Methods

`GET` reads and is safe. `POST` creates or starts something. `PATCH` changes part of a resource and carries `rev` where the resource has one. `PUT` replaces a whole definition (view, form layout, rules). `DELETE` deletes. No method override; htmx sends all of them. Every unsafe method carries the CSRF token (header `X-CSRF-Token`).

### 4. Query parameters of a view

| Parameter | Meaning |
|---|---|
| `sort` | comma-separated internal names, `-` prefix for descending |
| `filter` | the filter expression (AST v1), JSON, base64url |
| `group` | comma-separated internal names |
| `q` | search text |
| `after` | opaque keyset cursor |

Unknown parameters are ignored. A parameter that cannot be read is 400.

### 5. Reserved top-level names

`/assets`, `/api`, `/_nx`, `/w`, `/o`, `/p`, `/admin`, `/login`, `/logout`, `/invite`, `/account`, `/healthz`. Nothing user-defined ever sits at the top level.

- `/assets/{hash}/…`: embedded files under a content hash, cached for a year, immutable.
- `/api/v1/…`: REST with API keys (`Authorization: Bearer`), JSON only. The version is in the path; a v2 would live beside v1.
- `/_nx/w/{ws}/…`: JSON for page scripts, browser session and CSRF token, same services. Laid out in step 5.
- `/p/{token}`: public view links (step 5); the token is the session.

### 6. Tenant and user never come from the URL alone

The workspace id in the path selects what is asked for. Whether the session may see it is decided by the session functions and policies (ADR 2). A workspace the session cannot see answers 404, like one that does not exist.

### 7. Route table

| Path | Methods | Purpose |
|---|---|---|
| `/` | GET | home: the user's workspaces |
| `/login` | GET, POST | login form |
| `/login/code` | GET, POST | second step of a login: the code of an authenticator app or a recovery code (plan 5.8) |
| `/logout` | POST | logout |
| `/invite/{token}` | GET, POST | accept an invitation |
| `/account` | GET, PATCH | own profile: name, language, time zone, password |
| `/account/second-factor` | POST, PUT, DELETE | the second step of signing in: set up (a new secret), confirm with a first code, drop a set-up that was not confirmed |
| `/account/second-factor/off` | POST | turn the second step off, with the password (POST: a password never goes into an address) |
| `/account/second-factor/recovery-codes` | POST | new recovery codes, for a current code |
| `/account/sessions` | DELETE | sign out every other browser |
| `/account/sessions/{id}` | DELETE | sign out one browser (the id is derived from the session, not its token) |
| `/healthz` | GET | liveness, no session |
| `/assets/{hash}/{*path}` | GET | embedded assets, content-hashed, cached forever |
| `/admin` | GET | instance administration |
| `/admin/{*rest}` | GET, POST, PATCH, DELETE | instance administration pages |
| `/o/{org}` | GET, PATCH | organization: workspaces, members, roles |
| `/o/{org}/{*rest}` | GET, POST, PATCH, DELETE | organization pages |
| `/p/{token}` | GET | public view link (step 5) |
| `/p/{token}/{*rest}` | GET | fragments of a public view |
| `/w/{ws}` | GET | workspace home: its apps |
| `/w/{ws}/events` | GET | SSE stream of the tab (0.2, built with 3.1): `?app=&table=` name the table the tab shows, `last=` (or the header `Last-Event-ID`) where its last stream stood. Events: `open`, `record` (data `record:op:rev`), `refresh` (the tab cannot know what it missed) |
| `/w/{ws}/search` | GET | workspace-wide search |
| `/w/{ws}/history` | GET | workspace history |
| `/w/{ws}/jobs` | GET | job list |
| `/w/{ws}/jobs/{job}` | GET, POST | one job; POST retries |
| `/w/{ws}/files` | POST | upload |
| `/w/{ws}/files/{doc}/{name}` | GET | download, permission-checked |
| `/w/{ws}/settings` | GET, PATCH | workspace settings |
| `/w/{ws}/settings/{*rest}` | GET, POST, PATCH, DELETE | members, roles, API keys, backup |
| `/w/{ws}/settings/members` | GET, POST | under the wildcard above (2.5): the members of the workspace with their roles, the open invitations; POST makes an invitation and answers with the page showing its link once |
| `/w/{ws}/settings/members/{user}` | PATCH, DELETE | base role and custom roles of a member; DELETE removes them from the workspace |
| `/w/{ws}/settings/invitations/{invitation}` | DELETE | takes an invitation back |
| `/w/{ws}/settings/database` | GET, POST, DELETE | under the wildcard above (added 2026-11-23): the read-only login to the database of the workspace; POST makes it or gives it a new password, DELETE removes it |
| `/o/{org}/roles`, `/o/{org}/roles/{role}` | GET, POST / PATCH, DELETE | under the wildcard of the organization (2.5): its custom roles |
| `/w/{ws}/apps` | POST | new app (added with package 1.5) |
| `/w/{ws}/structure` | GET, POST | structure changes: the log; POST a plan (dry run or apply) is not built: until a caller needs it, changes go through the routes of the table and its fields, which answer a destructive change with its plan and apply it when it comes again with `confirm=1` (1.6) |
| `/w/{ws}/structure/{migration}` | GET | one structure change and its follow-ups |
| `/w/{ws}/structure/followups` | POST | try the failed follow-ups again (added with package 1.6) |
| `/w/{ws}/a/{app}` | GET, PATCH, DELETE | app home |
| `/w/{ws}/a/{app}/settings` | GET | the app with its settings in the right-hand panel; the panel alone for an htmx request that targets it (added with package 1.5) |
| `/w/{ws}/a/{app}/tables` | POST | new table (added with package 1.6) |
| `/w/{ws}/a/{app}/t/{table}` | GET, PATCH, DELETE | table: redirects to its default view |
| `/w/{ws}/a/{app}/t/{table}/fields` | GET, POST | field list (builder); POST adds a field |
| `/w/{ws}/a/{app}/t/{table}/fields/{field}` | GET, PATCH, DELETE | field settings panel |
| `/w/{ws}/a/{app}/t/{table}/rules` | GET, PUT | permission rules of the table |
| `/w/{ws}/a/{app}/t/{table}/import` | GET, POST | import wizard |
| `/w/{ws}/a/{app}/t/{table}/views` | POST | new saved view: what the view named in `from` shows, with the order, groups and filter that are sent (built with 2.4) |
| `/w/{ws}/a/{app}/t/{table}/forms/{form}` | GET, PUT | form layout (builder) |
| `/w/{ws}/a/{app}/t/{table}/v/{view}` | GET, PUT, DELETE | the view; the query string holds what is not saved: `sort` (keys with commas, `-` for descending), `group`, `filter`; one that is there and empty says "none" where the view has saved one. `?settings=1` opens the settings in the panel. PUT saves the settings, DELETE deletes the view (2.4) |
| `/w/{ws}/a/{app}/t/{table}/v/{view}/rows` | GET | next rows (keyset cursor in ?after=); with `?in=` one group of a grouped view, opened, or closed with `&fold=1` (2.4) |
| `/w/{ws}/a/{app}/t/{table}/v/{view}/row/{record}` | GET | added with 3.1: one row of the grid as it is now, for a tab that was told that the record changed; empty if the record is gone or not readable |
| `/w/{ws}/a/{app}/t/{table}/v/{view}/board` | GET | added with 3.2: the board of a view that is one (kanban), alone; 404 for a view that is a grid |
| `/w/{ws}/a/{app}/t/{table}/v/{view}/move` | PATCH | added with 3.2: a card goes to a column and a place in it (`record`, `rev`, `to` — the column as the board names it —, `after` — the card it stands behind); answers the board |
| `/w/{ws}/a/{app}/t/{table}/v/{view}/calendar` | GET | added with 3.3: the calendar of a view that is one, alone; 404 for a view that is not. `at` (a day, `YYYY-MM-DD`) and `span` (`week`, else a month) say where it stands — also on the view's own address |
| `/w/{ws}/a/{app}/t/{table}/v/{view}/day` | PATCH | added with 3.3: an entry goes from one day to another (`record`, `rev`, `from`, `to`): start and end move by as many days; answers the calendar |
| `/w/{ws}/a/{app}/t/{table}/v/{view}/footer` | GET | aggregates |
| `/w/{ws}/a/{app}/t/{table}/v/{view}/filter` | GET | the filter of the view. With `field`, `test`, `value` (the quick filter, 1.8): turns them into the `filter` parameter and redirects to the view. Without them: the filter builder in the panel (2.4) — its controls and the button that was pressed come back as the query string, and it answers with the form as it is then, or for "apply" leads to the view |
| `/w/{ws}/a/{app}/t/{table}/v/{view}/export` | GET, POST | export of the view |
| `/w/{ws}/a/{app}/t/{table}/v/{view}/bulk` | GET, POST, DELETE | added with 2.11: one change for every record the view shows; GET is the form in the panel; DELETE (added 2026-11-23) deletes them all, with `?count=` the number that was confirmed |
| `/w/{ws}/a/{app}/t/{table}/r/{record}/list/{field}` | GET | added 2026-11-23: the records that link to a record, as a small grid — a fragment of the record form |
| `/w/{ws}/a/{app}/t/{table}/import/run/{job}` | GET | added 2026-11-23: the page of an import that a job does |
| `/w/{ws}/a/{app}/t/{table}/v/{view}/export/run/{job}` | GET | added 2026-11-23: the page of an export that a job writes; POST on `…/export` starts it |
| `/w/{ws}/a/{app}/t/{table}/r/{record}/duplicate` | POST | added with 2.11: a copy of the record |
| `/w/{ws}/a/{app}/t/{table}/prints` | GET, POST | added with 3.7: the print layouts of a table (builder), and a new one |
| `/w/{ws}/a/{app}/t/{table}/prints/{print}` | GET, PUT, DELETE | added with 3.7: the designer of a print layout (builder); GET with the controls and `do` gives it back changed |
| `/w/{ws}/a/{app}/t/{table}/prints/{print}/preview` | GET, POST | added with 3.7: the PDF of one record (`record`, else the first) through the saved layout (GET) or through what the designer's controls say (POST) |
| `/w/{ws}/a/{app}/t/{table}/r/{record}/print/{print}` | GET, POST | added with 3.7: the PDF of the record through a layout (`attach=1`: its PDFs after it); POST keeps it in a file field (`field`) |
| `/w/{ws}/a/{app}/t/{table}/v/{view}/print/{print}` | POST | added with 3.7: starts the job that prints every record the view shows |
| `/w/{ws}/a/{app}/t/{table}/v/{view}/print/run/{job}` | GET | added with 3.7: the page of that job; the file when it is done |
| `/w/{ws}/a/{app}/t/{table}/v/{view}/r/{record}` | GET | the view with this record open in the panel |
| `/w/{ws}/a/{app}/t/{table}/records` | POST, PATCH, DELETE | create; batch PATCH (ADR 4); multi-delete |
| `/w/{ws}/a/{app}/t/{table}/r/{record}` | GET, PATCH, DELETE | record panel / form |
| `/w/{ws}/a/{app}/t/{table}/r/{record}/f/{field}` | GET | editor fragment of one cell |
| `/w/{ws}/a/{app}/t/{table}/r/{record}/history` | GET, POST | history tab; POST puts back the value a field had before one entry (1.10) |
| `/w/{ws}/a/{app}/t/{table}/r/{record}/links/{field}` | GET | embedded grid of a link-many field |
| `/w/{ws}/a/{app}/t/{table}/pick/{field}` | GET | record picker for a link field: the records it offers whose label contains `?q=`, as the options of its select (built with 2.3) |
| `/_nx/w/{ws}/{*rest}` | GET, POST, PATCH, DELETE | JSON endpoints for page scripts |
| `/api/v1/workspace/{ws}` | GET | workspace info |
| `/api/v1/workspace/{ws}/openapi.json` | GET | OpenAPI document of the workspace |
| `/api/v1/workspace/{ws}/modules` | GET | apps |
| `/api/v1/workspace/{ws}/modules/{app}/tables` | GET | tables |
| `/api/v1/workspace/{ws}/modules/{app}/tables/{table}` | GET | table schema |
| `/api/v1/workspace/{ws}/modules/{app}/tables/{table}/records` | GET, POST, PATCH | list, create, batch update |
| `/api/v1/workspace/{ws}/modules/{app}/tables/{table}/records/upsert` | POST | upsert on a unique field |
| `/api/v1/workspace/{ws}/modules/{app}/tables/{table}/records/changes` | GET | changes since |
| `/api/v1/workspace/{ws}/modules/{app}/tables/{table}/records/import/csv` | POST | CSV import |
| `/api/v1/workspace/{ws}/modules/{app}/tables/{table}/records/{record}` | GET, PATCH, DELETE | one record |
| `/api/v1/workspace/{ws}/modules/{app}/tables/{table}/records/{record}/files/{field}` | GET, POST | files of a record |

Builder mode uses the same URLs; the builder-only routes (`…/fields`, `…/rules`, `…/forms/{form}`, `…/prints`, `/w/{ws}/structure`) answer 403 without the admin role.

## Consequences

- Links stay valid when labels change, and break when an internal name or a workspace id changes. Workspace restore-as-new gives new URLs.
- The REST paths keep generic Low Code Database's words (`modules`, `tables`, `records`) with No50kyear identifiers in them; a generic Low Code Database client needs its ids replaced, nothing else in the path.
- The filter in the query string can get long; views with large filters should be saved. Limit: URLs up to 8 kB are accepted.

## Open

- The `/_nx` endpoints in detail (step 5).
- Whether organizations get a readable name in the URL (the catalog has only `organization.name`).
- Under the wildcards of §7, package 1.5 uses `POST /admin/organizations`, `DELETE /admin/organizations/{org}`, `POST /o/{org}/workspaces`, `PATCH /o/{org}/workspaces/{ws}` (archive, restore), `DELETE /o/{org}/workspaces/{ws}` and `POST /o/{org}/workspaces/{ws}/join`.
- Routes of later features (pages, print layouts, automations, dashboards) are added under `/w/{ws}/…` when their packages are planned.
