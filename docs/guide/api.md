# REST API reference

For programs that read and change the records of a workspace, and for
keys that build its structure. What people do in the pages is in the
user guide (`user.en.md`, `user.de.md`); how to run the server is in the
operator guide (`operator.md`).

## Overview

- Every address of a workspace begins with `/api/v1/workspace/{ws}`,
  where `{ws}` is the number of the workspace (the one in the address of
  its pages, `/w/{ws}`). Modules (apps), tables and fields are named by
  their internal names: `/api/v1/workspace/4/modules/inventory/tables/items/records`.
- Requests and answers are JSON, except the CSV import, whose body is the
  file.
- The API description of a key is at
  `GET /api/v1/workspace/{ws}/openapi.json` (OpenAPI 3.0.3). It is made
  for the key that asks: it lists only the tables the key can open and,
  for each, only the fields the key may read; fields it may not write are
  marked `readOnly`. The structure endpoints are in it only for a key with
  the scope `structure`.

### Keys

A caller is an API key, sent in every request as

    Authorization: Bearer <key>

Cookies are not looked at: a browser session is no caller of the API
(it gets `401`), and so no request needs a CSRF token. A key is no session
for the pages either.

A key is made on the page **API keys** of the workspace's settings
(`/w/{ws}/settings/api-keys`), by those who manage the workspace. It has
a name (at most 100 characters), a base role — viewer, editor or
administrator — and, for a key with the role administrator only, the
scope `structure`; any key may have the scope `mcp` (see “MCP server”). The key is shown once, in the answer that makes it; only
its hash is stored. The page lists the keys with their role and when each
was last used, and **End** revokes one: from then on it gets `401`.

A key is a principal of its own: a member of the one workspace it was
made for, with its base role. Every request runs as that principal under
the same rules as the pages — the permission rules of each table, the
read and write roles of each field, the roles an app is open to. A record
the key may not read does not exist for it (`404`); a field it may not
read is not in any answer, cannot be filtered or sorted by and finds
nothing in a search. What a key changes is in the history under the
key's name, and writes through the API run the automations of the table.

A key is valid in its own workspace only: any other workspace number in
the address answers `404`. A key's account is made with the language
English and the time zone UTC; error messages are in English, and a date
and time without an offset in a CSV import is read as UTC.

## Workspace, modules, tables

### `GET /api/v1/workspace/{ws}`

The workspace and the role tokens of the key in it.

```json
{ "id": 4, "name": "Inventory", "roles": ["editor"] }
```

### `GET /api/v1/workspace/{ws}/modules`

The modules (apps) open to the key.

```json
{ "modules": [{ "name": "inventory", "label": "Inventory" }] }
```

### `GET /api/v1/workspace/{ws}/modules/{app}/tables`

The tables of a module. `404` (`app.not_found`) for a module that is not
there or not open to the key.

```json
{ "tables": [{ "name": "items", "label": "Items" }] }
```

### `GET /api/v1/workspace/{ws}/modules/{app}/tables/{table}`

The schema of a table: the fields the key may read.

```json
{
  "name": "items",
  "label": "Items",
  "fields": [
    { "name": "name", "label": "Name", "type": "text",
      "required": true, "unique": false, "writable": true },
    { "name": "state", "label": "State", "type": "choice",
      "required": false, "unique": false, "writable": true,
      "options": [{ "id": 3, "label": "open", "archived": false }] },
    { "name": "category", "label": "Category", "type": "link_one",
      "required": false, "unique": false, "writable": true,
      "links_to": "categories" }
  ]
}
```

| Key | Meaning |
|---|---|
| `name` | The internal name; the name of the field in every request and answer. |
| `label` | The name people see. |
| `type` | The field type (see "Values"). |
| `required`, `unique` | As set in the builder. |
| `writable` | Whether this key may write the field. Calculated fields and rollups are never writable; neither are the fields a synced table fills. |
| `options` | For `choice` and `multi_choice`: the options with their ids. |
| `links_to` | For a link: the internal name of the table it leads to. |

A side of a link that has no column of its own (the "many" side of a link
to one record, and both sides of a many-to-many link) is not in the API.

## Records

All addresses in this section begin with
`/api/v1/workspace/{ws}/modules/{app}/tables/{table}/records`, written
`…/records` below.

A record is answered as:

```json
{
  "id": 1,
  "rev": 1,
  "created_at": "2026-12-01T09:30:00.123456Z",
  "updated_at": "2026-12-01T09:30:00.123456Z",
  "fields": { "name": "Bolt", "code": "B-1", "stock": "12.50" }
}
```

`fields` has every field the key may read, `null` for an empty one. `rev`
is the revision: it goes up with every change and is what a change is made
against.

### `GET …/records` — list

| Query | Meaning |
|---|---|
| `limit` | Records on the page, 1 to 500; default 50. |
| `after` | The `next` of the page before. |
| `offset` | Since 1.3: records left out before the page, 0 to 10 000; not together with `after`. |
| `sort` | Internal names, separated by commas; `-` in front for descending: `sort=-stock,name`. |
| `filter` | A condition: an expression of the expression AST v1 (`docs/spec/expression-ast-v1.schema.json`), as JSON or as base64url of the JSON (without padding). |
| `where` | Fields equal to values: a JSON object of internal names and values in their JSON form; `null` means empty. All must hold. Together with `filter`, both must hold. |
| `q` | Words to search for in the searchable fields. |
| `fields` | Internal names, separated by commas: only these fields are in the answer. All readable fields without it. |

```json
{ "records": [ { "id": 3, "rev": 1, "…": "…" } ], "next": "…" }
```

`next` is `null` on the last page. Continue a list with `after` (keyset
paging): a page stays right when records are added or removed meanwhile.
Since 1.3 a page can also be asked for by its place, `offset=200&limit=50`:
the records before it are read in the same order and left out, so an
offset costs as much as reading them, and is at most 10 000. `offset`
with `after` is `400` (`api.offset_not_valid`); an offset past the end
gives an empty page.

A filter that names a field the key may not read, or that is not a valid
expression, is `400`. An example filter, "stock greater than 8":

```json
{ "op": "gt",
  "left":  { "op": "field", "name": "stock" },
  "right": { "op": "lit", "type": "number", "value": "8" } }
```

`where` takes the fields of these types: `text`, `multiline`, `email`,
`phone`, `url`, `color`, `icon`, `number`, `bool`, `date`, `time`,
`datetime`, `choice`, `user`, `link_one`; `null` (empty) also for
`multi_choice`. Another field there is `422` (`api.where_not_supported`),
a name the key cannot read `422` (`api.field_unknown`).

These types cannot be sorted by: `multi_choice`, `file`, `files`,
`rich_text`, `location`, `dynamic_choice`, `dynamic_multi_choice`.

### `GET …/records/{record}` — one record

The record, or `404` (`record.not_found`) if it is not there or the key may
not read it.

### `POST …/records` — create

One record:

```json
{ "fields": { "name": "Bolt", "code": "B-1", "stock": "12.50" } }
```

or several, all of them or none (1 to 500):

```json
{ "records": [
    { "fields": { "name": "Nut", "code": "N-1", "stock": "7" } },
    { "fields": { "name": "Washer", "code": "W-1" } }
] }
```

The answer is `201` with the record, or with `{"records": [...]}` for
several. A value the field does not take, a required field left empty or a
unique value that is taken is `422` with the fields named (see "Errors");
a record the table's rules do not let the key make is `403`.

### `PATCH …/records/{record}` — change

Names only the fields that change, and the revision the change is made
against:

```json
{ "fields": { "stock": "8" }, "_expected": { "rev": 1 } }
```

If the record has changed since that revision, the answer is `409`
(`record.conflict`) and nothing is written: read it again and decide.
Instead of `_expected`, `"override": true` in the body (or
`?override=true` in the address) makes the change against whatever the
record is now — the last writer wins. Without either the answer is `400`
(`api.rev_needed`). The answer is the changed record.

### `PATCH …/records` — change several

```json
{ "records": [
    { "id": 1, "fields": { "stock": "9" }, "_expected": { "rev": 2 } },
    { "id": 2, "fields": { "stock": "0" }, "override": true }
  ],
  "override": false }
```

All of them or none (1 to 500). Each needs `id` (`400`, `api.id_needed`)
and `_expected.rev` or `override`; `"override": true` at the top applies
to every record. One stale revision is `409` for all. The answer is
`{"records": [...]}`.

### `DELETE …/records/{record}` — delete

`?rev=N` (the revision it is deleted at) or `?override=true`; without
either `400` (`api.rev_needed`), with a stale revision `409`. The answer is
`204`. A record that other records link to by a cascading link takes them
along, if the key may delete all of them; otherwise nothing is deleted.

### `POST …/records/{record}/restore` — bring a deleted record back (since 1.2)

No body. Makes a new record from the values the deletion of `{record}`
kept in the history, for the fields the key may write that are still
there; a link to a record that is gone is left out, lists of links are
not kept. The key must see that history (administrators do) and may
create records; the table's rules and automations decide as for any new
record. `201` with the new record; `404` if the key does not see the
history, `409` (`history.not_deleted`) if the record is there. Every call
makes a record.

### `POST …/records/upsert` — create or change by a key field

```json
{ "key": "code",
  "records": [
    { "fields": { "code": "W-1", "name": "Washer M8", "stock": "40" } },
    { "fields": { "code": "S-1", "name": "Spring" } }
  ] }
```

`key` is a unique text or number field the key may read; it must be among
the fields of the records. A record whose key value is there changes that
record, another is made. 1 to 500 records, all of them or none. `400`
without `key` (`api.key_field_needed`).

Upsert goes the way of an import: each value is read like a cell of a CSV
file in English style (see "CSV import"). Values are written as in
"Values" — a choice as its option id, several as an array of ids, a link
as a record id, a person as their id. A string is read as a cell would
be, so a choice may also be named by its option label (several by labels
separated by `; `) and a link by the label of the linked record.

The answer:

```json
{ "applied": true, "created": 1, "changed": 1, "unchanged": 0, "rejected": [] }
```

If a record is refused, nothing is written and the answer is `422` with
`"applied": false` and the refused rows (at most 100 are listed). `row`
is the place of the record in `records`, counted from 1.

```json
{ "applied": false, "created": 0, "changed": 0, "unchanged": 0,
  "rejected": [
    { "row": 2, "code": "record.not_valid", "message": "…",
      "fields": [{ "field": "stock", "code": "field.not_a_number", "message": "…" }] }
  ] }
```

### `GET …/records/changes` — what happened

The history of the table's records, newest first.

| Query | Meaning |
|---|---|
| `since` | A moment (RFC 3339, e.g. `2026-12-01T00:00:00Z`): only what happened from then on. |
| `limit` | Entries on the page, 1 to 200; default 100. |
| `after` | The `next` of the page before. |

```json
{ "changes": [
    { "seq": 17, "at": "2026-12-01T10:02:11.000000Z",
      "by": "6f1c…", "op": "changed", "id": 1,
      "fields": { "name": ["Bolt", "Bolt long"] } }
  ],
  "next": "…" }
```

`op` is `created` (`fields` has the new values), `changed` (each field as
`[before, after]`) or `deleted` (the values before). `by` is the id of
the principal who did it. Only fields the key may read are in an entry; a
change of only other fields is left out. Deletions are listed for a key
with the role administrator only.

### `POST …/records/import/csv` — CSV import

The body is the file (`Content-Type: text/csv`). Its first row names the
columns; the separator may be a comma, a semicolon or a tab. A column
goes into the field whose name or internal name it has (upper and lower
case are the same); a column `id` is the record number; other columns are
left out. Only fields the key may write are filled; file fields are not.

| Query | Meaning |
|---|---|
| `mode` | `append` (default: every row is a new record), `update` (every row changes the record its key names), `upsert` (changes it, or makes a new one). |
| `key` | For `update` and `upsert`: `id`, or a unique text or number field; that column must be in the file. |
| `style` | `en` (default) or `de`: how numbers and dates in the file are written. |
| `dry_run` | `1` or `true`: nothing is written; the answer says what would happen. |
| `skip_rejected` | `1` or `true`: the rows that can be imported are, the others are reported. |

How a cell is read: a date as `YYYY-MM-DD` first, else in the style; a
date and time in RFC 3339, or without an offset (`2026-12-01T09:30:00`,
`2026-12-01 09:30:00`) in UTC; a yes/no field as `true`, `yes`, `ja`,
`1`, `x` or `false`, `no`, `nein`, `0`; a choice by its option label, a
multiple choice by labels separated by `; `; a link by the label of the
linked record or `#` and its id; an empty cell is empty.

The answer has the shape of the upsert answer. Status:

- `200` when it was applied; with `skip_rejected` the refused rows are in
  `rejected`.
- `200` for a dry run with nothing refused (`"applied": false`, the
  numbers say what would happen).
- `422` when a row was refused and nothing was written (also for a dry
  run that found refused rows). `row` counts the header as row 1.
- `413` (`import.too_many_rows`) for more than 20 000 rows; larger files
  are imported in the pages, by a job.

## Views, printing and files (since 1.2)

### `GET …/tables/{table}/views` — the saved views

`{"views": [{"name", "label", "kind", "default"}]}` in their order.

### `GET …/tables/{table}/views/{view}/records` — what a view shows

The records the view's filter lets through, in its order, with its
columns (of those the key may read), in pages like the list:
`?limit=` (at most 500, 50 if not given) and `?after=` with `next` of the
page before. The table's rules decide as for `GET …/records`; a filter or
order of the address is not taken (that is what the list is for).

### `GET …/records/{record}/print/{layout}` — a record as a PDF

The record through one of the table's print layouts the key may use, as
`application/pdf`; `?attach=true` puts the PDFs the record holds after
it. The same document the pages print.

### `GET …/views/{view}/print/{layout}` — a report (since 1.3)

The records the view shows, in its order and with its filter, each
through the print layout, one after the other as one `application/pdf`
(`?attach=true` as for one record). At most 200 records: more is `422`
(`print.too_many_records`) — the view's filter narrows it, or the pages
print more as a job. A view that shows no record is `404`
(`print.no_records`).

### `POST /api/v1/workspace/{ws}/files?name=…` — upload a file

The content is the body (any type; what it is is found out from the
content, not taken from the request). `201` with
`{"id", "name", "type", "size", "created_at"}` and the address in
`Location`. The number goes into a file field of a record like any value
(`"papers": [17]`) — by the key that uploaded it or a key of an
administrator; a file nothing holds is removed by the nightly cleanup.

### `GET /api/v1/workspace/{ws}/files/{file}` — download a file

The content, as an attachment, for a key that uploaded it, administers
the workspace, or reads a record that holds it (or a folder of the
documents area it is in); `404` (`file.not_found`) for everyone else,
whether it exists or not.

## Scripts and pages (since 1.3)

### `GET …/modules/{app}/scripts` — the published scripts

`{"scripts": [{"name", "label", "kind", "version"}]}`: every script of
the module with a published version — global functions (`globals`),
page scripts, buttons, server scripts and components. Drafts are never
listed.

### `GET …/modules/{app}/scripts/{script}` — one with its source

The same and `"source"`: the text of the published version — the module
alone; the global functions are the script `globals`, read the same way.

### `POST …/modules/{app}/scripts/{script}/run` — run a server script

Only a published script of the kind `server`, and only where the
operator has switched server scripts on (`script.server_off` otherwise).
The body (JSON, up to 256 KB; empty is `null`) is the script's input;
the answer is `{"result": …}`, what the script returns. It runs as the
key, in one transaction: its `nx` reads and writes what the key may, its
writes set automations going, and what it throws undoes them all (`422`,
`script.server_failed` with its message; `script.server_limit` when it
runs too long). Another script, or none, is `404`.

### `GET …/modules/{app}/pages` and `…/pages/{page}` — pages

The pages of the module the key may open (`name`, `label`, `hidden`),
and one of them with its components (`id`, `parent`, `slot`,
`position`, `width`, `kind`, `settings` as stored — internal names of
the tables, views and fields they show). The records a component shows
are read through the records and views above. A page the key may not
open is `404`.

## Values

Values travel in one JSON form per field type, the same in requests and
answers. `null` is empty, in every type; to empty a field, send `null`.

| Type | JSON | Example |
|---|---|---|
| `text`, `multiline` | string | `"Bolt"` |
| `rich_text` | string of HTML; what is not on the allow-list is taken out when it is written | `"<p>Hello</p>"` |
| `number` | string with an exact decimal: digits, an optional `-` and `.` with digits after it; no exponent, no `+`, no grouping. A JSON number is refused. | `"12.50"` |
| `bool` | `true` or `false` | `true` |
| `date` | string `YYYY-MM-DD` | `"2026-12-01"` |
| `time` | string `HH:MM:SS` (`HH:MM` is taken too) | `"14:30:00"` |
| `datetime` | string in RFC 3339 with an offset; answered in UTC | `"2026-12-01T13:30:00Z"` |
| `email`, `phone`, `url` | string in the field's form; a web address must be given exactly as it is stored | `"orders@example.org"` |
| `color` | string `#` and six lower-case hex digits | `"#3a7bd5"` |
| `icon` | string, the name of an icon of the built-in set (listed in the OpenAPI document) | |
| `choice` | integer: the id of an option (from the schema) | `3` |
| `multi_choice` | array of option ids; answered in ascending order, without repeats | `[3, 5]` |
| `user` | string: the id (UUID) of a member | `"6f1c…"` |
| `link_one` | integer: the id of the linked record | `12` |
| `dynamic_choice` | integer: the id of a record of the field's source table that the field offers | `7` |
| `dynamic_multi_choice` | array of such ids | `[7, 9]` |
| `file`, `signature` | integer: the id of a stored document | `41` |
| `files` | array of document ids, in their order | `[41, 42]` |
| `duration` | integer: whole seconds, negative for back in time; at most 3 600 000 000 either way | `5400` |
| `appointment` | object with `start` and `end`, both RFC 3339; the end is later than the start | `{"start": "2026-07-15T12:00:00Z", "end": "2026-07-15T13:30:00Z"}` |
| `location` | object with `address` (string), `lat` and `lon` (numbers, WGS 84 degrees); either may be `null`, but `lat` and `lon` come together | `{"address": "Main St 1", "lat": 48.1, "lon": 11.5}` |

Calculated fields and rollups are read like a field of their result's type
and are never written. The API has no file upload: a file field can be set
only to a document that the key's principal uploaded, or by a key with the
role administrator.

A field name in `fields` that the table does not have is refused like a
field the key may not write.

## Structure

Only for a key with the scope `structure` (which only a key with the role
administrator can have). Without the scope the answer is `403`
(`api.scope_needed`). These requests go through the same structure
services and DDL engine as the builder pages.

Every change of a table or field answers with its plan:

```json
{ "plan": { "class": "instant", "statements": 2, "unconvertible": 0 },
  "table": "orders",
  "field": "total" }
```

`class` is `instant`, `scan`, `rewrite` or `destructive`;
`unconvertible` counts the values a change of type would lose. A
**destructive** change (a field or table to the trash, a change of type
that loses values) is made only with `"confirm": true` in the body, or
`?confirm=true` for a deletion. Without it the answer is `409`, nothing is
changed, and the plan is in the answer:

```json
{ "error": { "code": "structure.confirmation_needed", "message": "…" },
  "plan": { "class": "destructive", "statements": 1, "unconvertible": 0 } }
```

| Method and path | What it does | Answer |
|---|---|---|
| `PATCH /api/v1/workspace/{ws}` | Renames the workspace: `name`, `internal_name`. | `200` `{"name", "internal_name"}` |
| `POST …/modules` | Makes a module: `name`, optional `internal_name`. | `201` `{"module": "<internal name>"}` |
| `PATCH …/modules/{app}` | Renames a module: `name`, `internal_name`. | `200` `{"module": "<internal name>"}` |
| `DELETE …/modules/{app}` | Deletes a module that has no tables. | `204` |
| `POST …/modules/{app}/tables` | Makes a table: `name`, optional `internal_name`. | `201` with the plan |
| `PATCH …/tables/{table}` | Renames a table: `name`, `internal_name`. | `200` with the plan |
| `DELETE …/tables/{table}` | Puts the table in the trash (destructive). | `200` with the plan, or `409` |
| `POST …/tables/{table}/fields` | Adds a field (below). | `201` with the plan |
| `PATCH …/tables/{table}/fields/{field}` | Changes a field; names only what changes. | `200` with the plan, or `409` |
| `DELETE …/tables/{table}/fields/{field}` | Puts the field in the trash (destructive). | `200` with the plan, or `409` |

(`…` is `/api/v1/workspace/{ws}`, and `…/tables/{table}` is
`/api/v1/workspace/{ws}/modules/{app}/tables/{table}`.) A table is found
only under its own module; a key without the scope `structure` gets `403`
before anything is looked up.

A field is described by:

| Key | Meaning |
|---|---|
| `name` | The name people see. |
| `internal_name` | Optional; made from the name if left out. |
| `type` | One of the types of "Values", or `link_many`; required when a field is added. An unknown type is `422`. |
| `required`, `unique`, `indexed`, `searchable` | `true` or `false`. |
| `default` | The default value; `null` removes it. |
| `options` | For a choice: the labels of its options, as an array of strings. |
| `link` | For a link: `table` (internal name of the table it leads to), `many_to_many` (`true` / `false`), `reverse_name` (the name of the field on the other side), `on_delete` (`restrict`, the default, `set_null` or `cascade`). The table a link leads to cannot be changed. |
| `confirm` | `true` to make a destructive change. |

A part of the body that has the wrong JSON type is `400`
(`api.structure_not_valid`), naming the part. The engine's own refusals
come with their own codes: a name that is taken, a table that other
tables still link to (`409`, `table.has_links`), a field that a rule, an
automation or a sync names.

```json
{ "name": "Item", "type": "link_one",
  "link": { "table": "items", "reverse_name": "Orders" } }
```

## Inbound webhooks

### `POST /hooks/{ws}/{app}/{name}`

An address another system calls with JSON. It is made by an administrator
on the fields page of a table ("Inbound webhooks of this table"), which
also shows its secret once and lists its latest calls. `{name}` is the
hook's internal name. No API key is used here.

A call carries the hook's secret in one of two ways:

- `Authorization: Bearer <secret>`, or
- a signature of the body: `X-No50kyear-Timestamp: <Unix seconds>` and
  `X-No50kyear-Signature: sha256=<hex>`, where the hex is HMAC-SHA256
  with the secret as key over `<timestamp>.<body>`. The timestamp may be
  at most five minutes away from the server's time.

What a hook does is set on its page:

- **create**: each call makes a record;
- **upsert**: a call changes the record whose key field has the value it
  brings, or makes one;
- **script**: a published server script of the app gets the call.

For create and upsert each field is taken from a place in the JSON (a
JSON Pointer such as `/customer/name`), and the values are read like the
cells of an upsert. The call acts as the automation of the workspace, with
the role the workspace gave it; it runs the table's automations.

The answer is `200` with what became of the call:

```json
{ "outcome": "created" }
```

`outcome` is `created`, `changed`, `unchanged`, or `ran` for a script.

| Status | Code | When |
|---|---|---|
| `404` | `inbound.not_found` | No such hook, the hook is switched off, or the call does not carry the secret (all the same answer). |
| `400` | `inbound.body_not_json` | The body is not JSON. |
| `413` | `inbound.too_large` | The body is larger than 1 MB. |
| `429` | `inbound.too_many_calls` | More than 60 calls a minute (20 at once) for this hook. |
| `422` and others | the refusal | The record was refused; the call is logged with the reason. |

## MCP server

`POST /api/v1/workspace/{ws}/mcp` (since 1.1) speaks the Model Context
Protocol over its streamable HTTP transport, so that an AI assistant
(Claude, ChatGPT, an editor's agent, …) can work with the workspace: one
JSON-RPC 2.0 request per POST, answered as JSON; a notification answers
`202`; `GET` answers `405` (the server offers no stream). The protocol
versions `2025-06-18`, `2025-03-26` and `2024-11-05` are spoken. The
caller is an API key with the scope `mcp` — without it, `403`
`api.scope_needed` — and acts as that key's member: what its role may not
read or do, the tools do not either.

| Tool | Arguments | What it does |
|---|---|---|
| `list_tables` | — | The apps and the tables the key reads, with whether it may create, edit, delete |
| `describe_table` | `app`, `table` | The fields it reads, as `GET …/tables/{table}` describes them |
| `search_records` | `app`, `table`, `q`, `where`, `filter`, `sort`, `limit` (≤ 200), `after` | As `GET …/records` |
| `get_record` | `app`, `table`, `id` | As `GET …/records/{record}` |
| `create_record` | `app`, `table`, `fields` | As `POST …/records` |
| `update_record` | `app`, `table`, `id`, `fields`, `rev` | As `PATCH …/records/{record}`; without `rev` the last writer wins |
| `delete_record` | `app`, `table`, `id`, `confirm`, `rev` | As `DELETE …/records/{record}`, only with `"confirm": true` |

A refusal is a tool result with `isError: true` and the message (in
English, with its code) as text; a JSON-RPC error is only for a request
that is not one (`-32600`), an unknown method (`-32601`) or tool
(`-32602`). Every tool call, done or refused, is in the security event log
(`mcp.call`, with the tool, the table and the record — never values).
Requests count against the key's rate limit like any other.

An assistant is configured with the address and the key as a header, for
example:

```json
{ "mcpServers": { "inventory": {
    "type": "http",
    "url": "https://data.example.org/api/v1/workspace/4/mcp",
    "headers": { "Authorization": "Bearer nx_…" } } } }
```

## Errors

An error is answered with the status of its kind and a JSON body:

```json
{ "error": {
    "message": "Some entries are not valid. Nothing was saved.",
    "code": "record.not_valid",
    "fields": [
      { "field": "stock", "record": null, "code": "field.not_a_number", "message": "…" }
    ],
    "request_id": "…"
} }
```

`code` is stable and meant for programs; `message` is for people.
`fields` is there only when fields were refused. `request_id` is the
number of the request in the server log (sent when the server gave the
request one); for `500` the message names it and the cause is in the log.

| Status | Meaning |
|---|---|
| `400` | The request cannot be read: a missing `rev`, a bad filter, a bad `offset`, a batch of the wrong size. |
| `401` | No key, a wrong or revoked key (`api.key_needed`); the answer has `WWW-Authenticate: Bearer`. |
| `403` | The rules, the field roles or the scope do not allow it. |
| `404` | The workspace, module, table or record is not there, or not for this key. |
| `409` | The record changed since the revision given (`record.conflict`), or a destructive structure change without `confirm`. |
| `413` | Too large (an import of more than 20 000 rows, an inbound body over 1 MB). |
| `422` | Values that are not valid (`fields` names them), refused import rows. |
| `429` | Too many requests; `Retry-After` says after how many seconds to try again. |
| `500` | An internal error. |
| `503` | The server is busy. |

A request body that is not JSON, or JSON sent without
`Content-Type: application/json`, is refused before it reaches the API,
with a plain-text answer.

## Limits

| What | Limit |
|---|---|
| Requests per key | 600 a minute, up to 100 at once; then `429` (`api.too_many_requests`). |
| Wrong keys | Counted per client address like failed sign-ins; after too many, `429` for a while. |
| Records on a page | 1 to 500, default 50. |
| `offset` | 0 to 10 000. |
| Records in a report | 200. |
| Input of a script run | 256 KB. |
| Records in one create, change or upsert | 1 to 500 (`api.batch_size`). |
| History entries on a page | 1 to 200, default 100. |
| CSV import | 20 000 rows and 200 columns in one request. |
| Request body | 2 MB (the web framework's default; the API sets no other). |
| Inbound webhook body | 1 MB. |
| Inbound webhook calls | 60 a minute, up to 20 at once, per hook. |
| Refused rows listed in an import answer | 100. |

## Scripts of pages

Scripts in the pages of an app (`nx`) reach records through some of the
same handlers under `/_nx/w/{ws}/a/{app}/t/{table}` (the schema),
`…/records` (list and create) and `…/records/{record}` (read, change,
delete), with the same parameters and answers. There the caller is the
visitor's browser session, not a key, and every change needs the CSRF
token (header `X-CSRF-Token`) like any form of the pages. These addresses
are for page scripts only; other programs use the API with a key.

## Examples

The key in a variable, and the address of a table:

    KEY='…'
    T=https://no50kyear.example.org/api/v1/workspace/4/modules/inventory/tables/items

The schema:

    curl -H "Authorization: Bearer $KEY" "$T"

The first page, newest name first, two fields only, then the next page:

    curl -H "Authorization: Bearer $KEY" "$T/records?sort=-name&limit=100&fields=name,stock"
    curl -H "Authorization: Bearer $KEY" "$T/records?sort=-name&limit=100&after=<next>"

Records whose code is `B-1`:

    curl -G -H "Authorization: Bearer $KEY" "$T/records" \
      --data-urlencode 'where={"code": "B-1"}'

Make a record, then change it against its revision:

    curl -H "Authorization: Bearer $KEY" -H 'Content-Type: application/json' \
      -d '{"fields": {"name": "Bolt", "code": "B-1", "stock": "12.50"}}' "$T/records"
    curl -X PATCH -H "Authorization: Bearer $KEY" -H 'Content-Type: application/json' \
      -d '{"fields": {"stock": "8"}, "_expected": {"rev": 1}}' "$T/records/1"

Delete it:

    curl -X DELETE -H "Authorization: Bearer $KEY" "$T/records/1?rev=2"

Create or change by code:

    curl -H "Authorization: Bearer $KEY" -H 'Content-Type: application/json' \
      -d '{"key": "code", "records": [{"fields": {"code": "W-1", "stock": "40"}}]}' \
      "$T/records/upsert"

A CSV file, first as a dry run:

    curl -H "Authorization: Bearer $KEY" -H 'Content-Type: text/csv' \
      --data-binary @items.csv "$T/records/import/csv?mode=upsert&key=code&dry_run=1"

What changed since the first of December:

    curl -H "Authorization: Bearer $KEY" "$T/records/changes?since=2026-12-01T00:00:00Z"

A field added by a key with the scope `structure`, then put in the trash:

    curl -H "Authorization: Bearer $KEY" -H 'Content-Type: application/json' \
      -d '{"name": "Weight", "type": "number"}' "$T/fields"
    curl -X DELETE -H "Authorization: Bearer $KEY" "$T/fields/weight?confirm=true"

A signed call of an inbound webhook:

    BODY='{"item": {"name": "Bolt"}}'
    TS=$(date +%s)
    SIG=$(printf '%s.%s' "$TS" "$BODY" | openssl dgst -sha256 -hmac "$SECRET" -hex | sed 's/.* //')
    curl -H 'Content-Type: application/json' \
      -H "X-No50kyear-Timestamp: $TS" -H "X-No50kyear-Signature: sha256=$SIG" \
      -d "$BODY" https://no50kyear.example.org/hooks/4/inventory/new_item

## Compatibility

What stays stable in this API from one release to the next is in
[`docs/versioning.md`](../versioning.md).
