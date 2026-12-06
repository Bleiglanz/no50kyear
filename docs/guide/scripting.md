# Scripting reference

For administrators who write the scripts of an app. How to open the
editor, place buttons and show components is in the user guide
(`user.en.md`, “Scripts”, “Custom components”, “Automations”); what the
operator switches on is in the operator guide (`operator.md`, “Server
scripts”, “Requests to other servers”).

Scripts are JavaScript, as ES modules. There is no other language and no
formula syntax: conditions are expressions of the AST that the filter
builder makes, and a script can pass one on (`filter`, below).

## Kinds of scripts

An app has these kinds of scripts, all written by administrators of the
workspace under **Scripts** on the page of the app:

| Kind | Runs | When | How many per app |
|---|---|---|---|
| Global functions (`globals`) | wherever it is imported | when another script imports `./globals.js` | one |
| On open (`on_open`) | in the browser, as the visitor | each time a page of the app is opened | one |
| Button | in the browser, as the visitor | when a button that names it is pressed | any |
| Server | on the server, in QuickJS | an automation action, an inbound webhook | any |
| Custom component | in the browser, as the visitor | where a page or a form layout shows it | any |

An app has at most 100 scripts; a source has at most 256 KB.

Every script is an ES module. Except for the global functions, its
default export is called once with a context:

```js
/** @param {nx.ButtonContext} ctx */
export default async function (ctx) {
  nx.ui.toast(`${ctx.table} ${ctx.record}`);
}
```

The global functions are a module of named exports. The other scripts
import them, and nothing else:

```js
// globals
export const missing = (item) =>
  Math.max(0, Number(item.fields.minimum_stock ?? 0) - Number(item.fields.stock ?? 0));
```

```js
// a button script
import { missing } from './globals.js';
```

Server scripts import the published global functions the same way.

### Drafts and published versions

“Save” keeps the draft, which only administrators of the workspace see.
“Save and publish” makes the draft the next version, numbered from 1; a
version is never changed afterwards, and the newest one is what runs.
“Published versions” lists them; an older one can be made the draft
again. A script with no published version does nothing: its buttons do
nothing, its component's place says so, an automation that names it
cannot be saved.

### The editor

The editor checks the script as you type, with TypeScript's checker over
JavaScript. It knows `nx` (the declarations below) and the tables and
fields of the app that **you** may read and write, with their types; a
table or field that does not exist, a value of the wrong kind or a
mistyped function is underlined, and pointing at it tells why.
Ctrl+Space offers tables, fields and functions. A choice field's
declaration lists the ids of its options with their labels. The global
functions are checked as their draft is.

The declarations are served at `/_nx/w/{workspace}/a/{app}/nx.d.ts`.
They describe the `nx` of page scripts; the editor of a server script
asks for `nx.d.ts?kind=server`, the same file with `nx` as the server
offers it (see “Server scripts” below).

With the AI functions on (since 1.1), “Write with AI” under the editor
sends the saved draft, your request and these declarations to the
language model; the script it answers becomes the draft — never a
published version. Save what you typed first: the draft is replaced (a
draft saved elsewhere meanwhile is not, the request is then refused).

## Values

Records are read and written in the form the REST API has, by the
internal names of the fields:

| Field type | Value |
|---|---|
| text, multi-line, e-mail, phone, web address, colour, icon | string |
| rich text | string of HTML |
| exact number | decimal text, `"12.50"` — never a JavaScript number |
| date | `"2026-11-28"` |
| time | `"14:30:00"` |
| date and time | instant in UTC, `"2026-11-28T13:30:00Z"` |
| yes / no | boolean |
| choice, choice from a table | number: the id of the option or record |
| multiple choice | `number[]` of option ids |
| link to one record | number: the id of the record |
| link to many records | `number[]` of record ids |
| user | string: the id of the user |
| file, signature | number: the id of the file |
| several files | `number[]` of file ids |
| duration | number of seconds |
| appointment | `{ start, end }`, instants in UTC |
| location | `{ address, lat, lon }`, each may be `null` |

An empty value is `null`. Option ids differ from one installation to the
next; the editor's completion shows the ones of yours.

## Errors

A refused request throws an `nx.Failure`, with the server's message in
the visitor's language:

```ts
interface Failure extends Error {
  readonly status: number;  // the HTTP status: 404, 409, 422, 429 …; 0 on the server
  readonly code: string;    // a stable code, such as "record.conflict"
  readonly fields: { field: string; code: string; message: string }[];
}
```

`fields` names the fields that were not accepted. Codes are stable;
messages are for people. A record changed by someone else since it was
read is refused with status 409.

When a button or the on-open script throws, the page shows the message
of the error. Catch it to do something else:

```js
try {
  await item.update({ stock: '0' });
} catch (e) {
  if (e.status === 409) nx.ui.toast('Changed meanwhile; try again.');
  else throw e;
}
```

## Where `nx` is available

| | Page scripts (button, on open, trusted component) | Sandboxed component | Server script |
|---|---|---|---|
| `nx.table`, `nx.record` (read) | yes | yes | yes |
| `create`, `update`, `delete`, `reload` | yes | no | yes |
| `nx.ui.toast`, `nx.ui.openRecord` | yes | yes | no |
| rest of `nx.ui` | yes | no | no |
| `nx.files`, `nx.share`, `nx.export`, `nx.print` | yes | no | no |
| `nx.user` | yes | no | no |
| `nx.http` | yes | no | queued (since 1.3) |
| `nx.connection` | yes | no | queued (since 1.2) |
| `nx.ai` (since 1.1) | yes | no | no |
| `nx.mail.send` | no | no | yes |
| `nx.log` | yes | yes | yes |
| `nx.Failure` | yes | yes | yes |

Everything a script does is something the person it runs for could do
through the pages. Page scripts and components call the same handlers as
the REST API with the visitor's session; the rules of the tables, the
roles of fields and apps, and row-level security in the database decide.
A script cannot widen them, and anything a page script checks can be got
round by whoever uses the app: protect data with the rules of the table,
not with a script.

## Records

### `nx.table(name)` and queries

```ts
nx.table<K>(name: K): Query<K>
nx.record<K>(table: K, id: number): Promise<Record<K>>

interface Query<K> {
  where(equal: Partial<Read<K>>): Query<K>;
  filter(expression: object): Query<K>;
  search(words: string): Query<K>;
  orderBy(...keys: Order<K>[]): Query<K>;
  limit(count: number): Query<K>;
  all(): Promise<Record<K>[]>;
  first(): Promise<Record<K> | null>;
  get(id: number): Promise<Record<K>>;
  create(fields: Partial<Write<K>>): Promise<Record<K>>;
}
```

A query is a value: each step answers a new query and leaves the old one
as it was. Nothing is asked until `all()`, `first()`, `get()` or
`create()`.

- `where({ field: value, … })` — records whose fields equal these values,
  all of them; `null` means “is empty”. Calling it again adds fields;
  `where({})` adds nothing.
- `filter(expression)` — a condition as an expression of the AST, the
  form the filter builder makes. Together with `where`, both must hold.
- `search(words)` — records with these words, as the search of a view
  finds them (only by fields you may read).
- `orderBy(...keys)` — up to three internal names; a `-` in front sorts
  descending.
- `limit(count)` — at most this many, 1 to 500; 50 if not said.
- `all()` — the records, as an array.
- `first()` — the first record, or `null`.
- `get(id)` — one record; throws (status 404) if it does not exist or
  you may not see it. `nx.record(table, id)` is the same.
- `create(fields)` — makes a record and answers it as it is then. Fields
  not given get their default.

There is no paging: a script reads at most 500 records per query.

```js
// The five items that are furthest below their minimum.
const low = await nx.table('items')
  .filter({ op: 'lt', left: { op: 'field', name: 'stock' }, right: { op: 'field', name: 'minimum_stock' } })
  .where({ active: true })
  .orderBy('stock')
  .limit(5)
  .all();
```

### A record

```ts
interface Record<K> {
  readonly table: K;
  readonly id: number;
  readonly rev: number;
  readonly created_at: string;
  readonly updated_at: string;
  readonly fields: Read<K>;
  update(changes: Partial<Write<K>>): Promise<Record<K>>;
  delete(): Promise<void>;
  reload(): Promise<Record<K>>;
}
```

`fields` has the fields you may read, frozen. A record object never
changes: `update` and `reload` answer a new one.

- `update(changes)` — changes the fields given, against the revision the
  record was read with. If someone changed it since, it is refused
  (status 409). Answers the record as it is afterwards.
- `delete()` — deletes the record, also against its revision. Records
  that link to it by a cascading relation go with it if you may delete
  them; otherwise nothing is deleted.
- `reload()` — the record as it is now.

Every write runs the table's automations, as a change in a form does,
and an automation that refuses refuses the script's write too.

### Example: a button that books a stock movement

The sample app's button “Take one out”, on the rows of the items view.
The automation “Stock follows movements” lowers the item's stock when the
movement is made:

```js
/**
 * Takes one piece of the item out of stock: a stock movement of -1.
 * @param {nx.ButtonContext} ctx
 */
export default async function (ctx) {
  const item = await nx.record('items', ctx.record);
  const stock = Number(item.fields.stock ?? 0);
  if (!(await nx.ui.confirm(`Take one "${item.fields.name}" out of stock (${stock} now)?`))) return;
  await nx.table('stock_movements').create({
    item: item.id,
    moved_at: new Date().toISOString(),
    quantity: '-1',
    note: `Taken out by ${nx.user.name}`,
  });
  const now = await item.reload();
  nx.ui.toast(`${now.fields.name}: ${now.fields.stock} in stock.`);
  nx.ui.refresh();
}
```

## Page scripts

### Button scripts

A button is placed in a form layout (“Button: …”) or on the rows of a
view (“Buttons on the rows”, up to three). While its script runs the
button is disabled. The context:

```ts
interface ButtonContext {
  readonly app: string;            // internal name of the app
  readonly table: Name | null;     // the table of the form or view
  readonly record: number | null;  // the record of the form, or of the row
  readonly view: string | null;    // the view, for a button on a row
  readonly button: HTMLElement;    // the button pressed
}
```

### The on-open script

Runs once each time a page of the app is opened (a full page load, not a
fragment). The context:

```ts
interface OpenContext {
  readonly app: string;
  readonly path: string;  // the path of the page, location.pathname
}
```

```js
/** @param {nx.OpenContext} ctx */
export default async function (ctx) {
  if (!nx.user.hasRole('editor') || !ctx.path.endsWith('/t/items')) return;
  const empty = await nx.table('items').where({ stock: '0', active: true }).limit(100).all();
  if (empty.length) nx.ui.toast(`${empty.length} active items are out of stock.`);
}
```

### `nx.ui`

```ts
nx.ui.alert(text: string): Promise<void>
nx.ui.confirm(text: string): Promise<boolean>
nx.ui.toast(text: string): void
nx.ui.openRecord(table: Name, id: number): void
nx.ui.openTable(table: Name, view?: string): void
nx.ui.refresh(): void
```

- `alert` — a dialog with the text and an OK button; settles when it is
  closed.
- `confirm` — a dialog with OK and Cancel; answers `true` for OK, `false`
  for Cancel or Escape.
- `toast` — a short message in the message area of the page, which goes
  after a few seconds.
- `openRecord` — goes to the record's page.
- `openTable` — goes to the table, to the view of this internal name if
  given.
- `refresh` — loads the page again with what is in the database now.

Texts are shown as text, never as HTML. The buttons of the dialogs are
labelled in the visitor's language.

### `nx.user`

```ts
nx.user: {
  readonly id: string;
  readonly name: string;
  readonly email: string;
  readonly roles: readonly string[];
  hasRole(role: string): boolean;
}
```

The visitor. `roles` are the role tokens in this workspace: the base role
(`admin`, `editor` or `viewer`) and `r<id>` for each role of the
organization they have. `hasRole('admin')` asks for the base role. This
is for what the page shows; it is not a permission check (see above).

### `nx.files`

```ts
nx.files.url(id: number): string
nx.files.share(id: number, options?: { days?: number }): Promise<{ url: string; expires: string }>
nx.files.unshare(id: number): Promise<number>
```

- `url(id)` — the address of a file, the value of a file field. Opening
  it is checked like any download: the visitor must read a record that
  holds the file.
- `share(id, { days })` — a link that gives the file to anyone who has
  it, for 1 to 90 days (7 if not said), made by whoever may have the
  file. Answers the full address, shown this once, and when it ends.
- `unshare(id)` — ends the links to the file that you may end (your own;
  all of them for an administrator). Answers how many.

```js
/** @param {nx.ButtonContext} ctx */
export default async function (ctx) {
  const item = await nx.record('items', ctx.record);
  const [first] = item.fields.attachments ?? [];
  if (!first) return nx.ui.alert('This item has no attachment.');
  const link = await nx.files.share(first, { days: 3 });
  await nx.ui.alert(`Link until ${link.expires}: ${link.url}`);
}
```

### `nx.share.view`

```ts
nx.share.view(table: Name, view: string,
  options?: { label?: string; expires?: string; files?: boolean; data?: boolean }): Promise<{ url: string }>
```

Makes a read-only public link to a saved view, as the form in the view's
settings does: anyone with the address sees the view's records and
fields without a login. For administrators of the workspace only.
`expires` is the last day it works (`YYYY-MM-DD`); `files: true` shows
the file fields with their files; `data: true` (since 1.2) lets the link
give its records as CSV, JSON and (since 1.3) Excel too
(`url + '/data/records.csv'`, `'/data/records.json'`,
`'/data/records.xlsx'`). The address is answered this once.

### `nx.export` and `nx.print`

```ts
nx.export.csv(table: Name, view?: string): void
nx.export.xlsx(table: Name, view?: string): void
nx.export.json(table: Name, view?: string): void
nx.print.record(table: Name, id: number, layout: string): void
```

- `nx.export.*` — goes to the export of a view (the view `all` if none
  is named), as the export menu of the view does; the browser downloads
  the file.
- `nx.print.record` — opens the PDF of a record through a print layout,
  by its internal name, in a new tab.

```js
// A button on the form of a purchase order.
/** @param {nx.ButtonContext} ctx */
export default async function (ctx) {
  nx.print.record('purchase_orders', ctx.record, 'purchase_order');
}
```

### `nx.http`

```ts
nx.http(url: string, options?: {
  method?: 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE' | 'HEAD';  // GET if not said
  headers?: { [name: string]: string };
  body?: unknown;  // a string as it is; anything else as JSON
}): Promise<{
  readonly status: number;
  readonly ok: boolean;  // the status is 2xx
  readonly headers: { readonly [name: string]: string };  // lower-case names, no cookies
  readonly body: string;
  json(): any;
}>
```

The server makes the request for the script; the browser never talks to
the other server. A body that is not a string is sent as JSON with
`Content-Type: application/json` unless the script set that header. The
answer is the other server's, whatever its status: a 404 or 500 there is
not an exception here. It throws only when the request cannot be made:

- the address is not allowed (`script.http_not_allowed`) — by default no
  address is;
- a host name leads to a private address and the operator does not
  allow that (`script.http_private`);
- the request is not one it can make (`script.http_not_valid`): not
  http(s), another method, or a header it may not set (`Host`, `Cookie`,
  `Connection`, `Content-Length`, `Transfer-Encoding`, `Forwarded`,
  `X-Forwarded-*`, `X-Real-IP` and the like; at most 30 headers);
- the request or the answer is larger than 2 MB (`script.http_too_large`);
- the other server does not answer within 15 seconds
  (`script.http_failed`).

Redirects are not followed (the answer is the redirect), cookies are
neither sent nor kept, and nothing of the visitor's request goes along.
Whatever a script sends, everyone who uses the app can read and send
too: a key written into a script is not a secret. For credentials, use a
connection.

```js
// Allowed by the operator: https://api.example.org/v2
const answer = await nx.http('https://api.example.org/v2/prices?number=' + encodeURIComponent(item.fields.number));
if (answer.ok) nx.ui.toast(`List price: ${answer.json().price}`);
```

### `nx.connection`

```ts
nx.connection(name: string): {
  invoke(action: string, input?: { [name: string]: unknown }): Promise<{
    readonly status: number;
    readonly ok: boolean;  // the status is 2xx
    readonly body: any;    // read as JSON where it is JSON, text otherwise
  }>;
}
```

Calls an action of a connection of the workspace, by the internal names
of both. The server adds the connection's credentials; they never reach
the browser. A `{name}` in the action's path takes that value of the
input; the rest goes as the query of GET and DELETE and as the JSON body
of POST, PUT and PATCH. The visitor must be allowed by the connection's
setting “Who may call it from page scripts” (administrators always);
otherwise it throws `connection.forbidden`. A missing value of the path
throws `connection.input_missing`. As with `nx.http`, the answer is the
other system's whatever its status, and the call is in the connection's
log.

```js
// A connection "suppliers_api" with an action "availability", GET /articles/{number}.
/** @param {nx.ButtonContext} ctx */
export default async function (ctx) {
  const item = await nx.record('items', ctx.record);
  const answer = await nx.connection('suppliers_api').invoke('availability', { number: item.fields.number });
  if (!answer.ok) return nx.ui.alert(`The supplier answered ${answer.status}.`);
  await nx.ui.alert(`Available at the supplier: ${answer.body.available}`);
}
```

### `nx.ai`

The language model of the installation, where the workspace has switched
the AI functions on (operator guide, “AI”; user guide, “AI”). Every
request counts against the workspace's hourly limit and is in its log
under the name of the person the script runs for.

```js
// Text.
const summary = await nx.ai.text(`Summarise in one sentence: ${note}`, {
  system: 'You write short, plain English.',
});

// An object that fits a JSON schema.
const order = await nx.ai.object(`Read this order: ${mail}`, {
  type: 'object',
  required: ['item', 'quantity'],
  properties: { item: { type: 'string' }, quantity: { type: 'integer' } },
});
await nx.table('stock_movements').create({ item: order.item, quantity: order.quantity });
```

- What the script sends goes to the model — records too, if the script
  puts them in the prompt. Prompt and system message together at most
  32 000 characters.
- `object` checks the answer against the schema's `required` names and
  the `type` of each of its `properties` (one level, no more of JSON
  Schema); an answer that does not fit, or no usable answer at all, is an
  `nx.Failure` with status 503 (`ai.object_not_fitting`, `ai.failed`).
  The AI functions switched off: 403 (`ai.off`); the hour used up: 429.
- What the model answers is data like any other: written into a record
  it goes through `create` / `update`, with the rules and checks of the
  table.
- Not in server scripts: they run inside a write, which must not wait for
  a model.

### `nx.log`

```ts
nx.log(...values: unknown[]): void
```

Writes to the browser's console, marked `[nx]`. In a server script it
writes one line to the server's log (at most 2 000 characters, with the
workspace's number), which the operator reads.

### Limits of page scripts

A page script runs in the visitor's browser, so it takes the browser's
time. Its requests count against the visitor's request limit (600 a
minute, 100 at once, the same as an API key); beyond that it gets status
429. Each call of `all`, `first`, `get`, `create`, `update`, `delete`,
`reload`, `nx.http` and `invoke` is one request.

## Custom components

A custom component is a script of the kind “Custom component” with three
more parts: an HTML template, CSS, and the names of the props it takes
(one per line, small letters, digits and `_`, at most 20). Draft and
versions carry all four. Its default export is called once where it is
shown:

```ts
interface ComponentContext {
  readonly app: string;
  readonly root: ShadowRoot | HTMLElement;   // holds the template
  readonly props: { readonly [prop: string]: string };
  readonly params: { readonly [param: string]: string };  // the page's query string
  readonly table: Name | null;               // the table of the form; null on a page
  readonly record: Record<Name> | null;      // null on a page or for a new record
  readonly nx: Api;
}
```

The values of the props are text, given in the component's settings on
a page. In a form layout the component gets the record of the form as
the visitor reads it.

**Trusted (the default):** the template goes into a shadow root of its
own, where only its CSS applies. `ctx.nx` is the whole `nx` of page
scripts, as the visitor.

**Sandboxed:** the component runs in a frame of its own origin that
cannot reach the page, the session, cookies or the network. `ctx.root`
is the frame's body. Its `nx` only reads records (`nx.table(…)` with
`where`, `filter`, `search`, `orderBy`, `limit`, then `all`, `first`,
`get`; `nx.record`), shows a message (`nx.ui.toast`) and opens a record
(`nx.ui.openRecord`); the page answers these as the visitor. Records
there are plain data, without `update`, `delete` or `reload`. The frame
takes the height of what it shows. What it has read it can still show or
carry away by leaving its frame: give it no data its viewers should not
see anyway.

When a component throws, its place shows the error; the rest of the page
goes on.

### Example: items running low

From the sample app, a component on its start page with the prop `count`.

Template:

```html
<ul class="low"></ul>
```

CSS:

```css
.low { list-style: none; margin: 0; padding: 0; }
.low li { display: flex; justify-content: space-between; gap: 0.5rem; padding: 0.2rem 0; }
meter { width: 8rem; }
```

Module:

```js
/** @param {nx.ComponentContext} ctx */
export default async function (ctx) {
  const count = Number(ctx.props.count || 5);
  const items = await ctx.nx.table('items').orderBy('stock').limit(count).all();
  const list = ctx.root.querySelector('ul');
  for (const item of items) {
    const stock = Number(item.fields.stock ?? 0);
    const minimum = Number(item.fields.minimum_stock ?? 0);
    const row = document.createElement('li');
    const name = document.createElement('span');
    name.textContent = `${item.fields.name}: ${stock} / ${minimum}`;
    const bar = document.createElement('meter');
    bar.min = 0;
    bar.max = Math.max(minimum * 2, stock, 1);
    bar.low = minimum;
    bar.value = stock;
    row.append(name, bar);
    list.append(row);
  }
}
```

The same module works sandboxed: it only reads records. Set values with
`textContent`, not `innerHTML`, so that what a record holds is never read
as markup.

## Server scripts

A server script runs on the server, in QuickJS built into the program,
and only where the operator has switched server scripts on
(`scripts.server`). Without that, whatever would run one refuses with
`script.server_off`.

It is set going by:

- an automation's action “Run a script on the server”, for a change of a
  record or on a schedule. The input:

  ```ts
  { event: 'create' | 'update' | 'delete' | 'schedule',
    table: string,       // internal name
    automation: string,  // internal name
    record: { id, rev, created_at, updated_at, fields } }  // as the automation's actor reads it
  ```

- an inbound webhook in the mode “script”. The input:

  ```ts
  { hook: string,  // internal name of the webhook
    body: any }    // the JSON the other system sent
  ```

It runs in the transaction of whatever set it going and as its actor:
the person who made the change, the automation of the workspace (for
automations that act as automation, schedules and inbound webhooks). Its
`nx` sees and changes what that actor may. What it returns is ignored.
What it throws refuses the change: nothing of the write is kept, and the
message says `The script “…” stopped:` followed by the error, in the
language of whoever made the change.

The runtime has no file system, no processes, no network, no timers and
no `console`. Its `nx`:

```ts
nx.table(name).where(…).filter(…).search(…).orderBy(…).limit(…).all() / first() / get(id) / create(fields)
nx.record(table, id)
record.update(changes), record.delete(), record.reload()
nx.mail.send({ to: string, subject: string, text: string, html?: string }): Promise<void>
nx.connection(name).invoke(action, input, { then }): Promise<{ call: number }>
nx.http(url, { method, headers, body, then }): Promise<{ queued: number }>
nx.log(...values)
nx.Failure
```

Records work as in page scripts, with these differences:

- A write inside an automation counts against the same chain as the
  automation's own actions (at most 3 deep, 200 changes) and sets the
  automations of the record it writes going.
- A refusal throws an `nx.Failure` with `code` and the message; a
  refused field's message starts with its internal name (`stock: …`).
  Its `status` is 0 and `fields` is empty.
- `nx.mail.send` puts a mail to one address in the queue, sent after the
  transaction is saved — not at all if the change is refused. `html` is
  cleaned like rich text. It counts against the workspace's mails an
  hour.

There is no `nx.ui`, `nx.user`, `nx.files`, `nx.export` or `nx.print`
on the server. A request to another server must not hold the
transaction while it waits, so a connection (since 1.2) and `nx.http`
(since 1.3) go through the queue:

```js
const { call } = await nx.connection('suppliers_api')
  .invoke('availability', { number: item.fields.number }, { then: 'availability_answered' });
```

The call is made after the change is saved — not at all if it is
refused — with the same check of who may call the connection as in page
scripts. Its answer goes to the server script named by `then` (of the
same app), which runs in a job of its own as the person whose change
queued the call, with `{call, connection, action, ok, status, body}`
(`error` instead of a status when the other system did not answer at
all; a body over 256 KB is `null` with `truncated`). Without `then` the
answer is only in the connection's log.

```js
const { queued } = await nx.http('https://rates.example.org/today', {
  headers: { Accept: 'application/json' }, then: 'rates_answered' });
```

`nx.http(url, {method, headers, body, then})` takes what it takes in
page scripts (a body that is not text is sent as JSON) and gives the
number of the queued request. The request is made once after the change
is saved — never again, even if the program stops meanwhile — only to
the addresses of `scripts.http_allow`, like a page script's. The script
`then` gets `{url, ok, status, headers, body}` with the body as text
(`error` instead of a status when no answer came or the address is not
allowed; over 256 KB the body is `null` with `truncated`). The body
sent is at most 256 KB. The automation actions “Call a webhook” and
“Call a connection” remain for calls that need no script.

The editor checks a server script against these: it underlines
`nx.ui` and the others the server does not have.

### Limits of server scripts

Set by the operator (`[scripts]`); the defaults:

| Limit | Default | Setting |
|---|---|---|
| Time spent running JavaScript | 1 second | `scripts.cpu_ms` |
| Time of the whole run, waiting for the database included | 5 seconds | `scripts.wall_ms` |
| Memory | 32 MB | `scripts.memory_mb` |
| Stack | 512 KB | `scripts.stack_kb` |
| Scripts running at once in one process | 2 | `scripts.pool` |

Each database statement of the script is also cut off at the wall time.
A script over a limit is stopped and refuses with `script.server_limit`;
nothing it did is kept. Each run starts in a fresh context: nothing
carries over from one run to the next. Calls a script started without
awaiting them are still finished before the run ends.

### Example: refuse a movement that would make the stock negative

An automation on `stock_movements`, on create, with the action “Run a
script on the server”, script `check_stock`:

```js
export default async function (input) {
  const move = input.record.fields;
  if (!move.item) return;
  const item = await nx.record('items', move.item);
  const after = Number(item.fields.stock ?? 0) + Number(move.quantity ?? 0);
  if (after < 0) throw new Error(`Only ${item.fields.stock} of ${item.fields.name} in stock.`);
}
```

### Example: nightly order proposals

From the sample app: a scheduled automation on `items` (“0 2 * * *”,
condition: stock is less than minimum stock) runs it for each such item,
as the automation of the workspace:

```js
export default async function (input) {
  const item = input.record;
  const today = new Date().toISOString().slice(0, 10);
  const number = `PROP-${today}`;
  let order = await nx.table('purchase_orders').where({ number }).first();
  if (!order) {
    order = await nx.table('purchase_orders').create({ number, ordered_on: today });
  }
  const lines = await nx.table('order_lines').where({ order: order.id, item: item.id }).all();
  if (lines.length) return;
  const missing = Number(item.fields.minimum_stock ?? 0) * 2 - Number(item.fields.stock ?? 0);
  await nx.table('order_lines').create({ order: order.id, item: item.id, quantity: String(missing) });
}
```

### Example: an inbound webhook that books deliveries

An inbound webhook of `stock_movements` in the mode “script”; the other
system sends `{ "number": "A-100", "quantity": 12 }`:

```js
export default async function (input) {
  const { number, quantity } = input.body;
  const item = await nx.table('items').where({ number }).first();
  if (!item) throw new Error(`No item ${number}.`);
  await nx.table('stock_movements').create({
    item: item.id,
    moved_at: new Date().toISOString(),
    quantity: String(quantity),
    note: 'Delivery',
  });
  await nx.mail.send({ to: 'store@example.org', subject: `Delivery of ${item.fields.name}`, text: `${quantity} received.` });
}
```

## Compatibility

What stays the same of `nx` from one release to the next is in
[`docs/versioning.md`](../versioning.md).
