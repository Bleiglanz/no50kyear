// SPDX-License-Identifier: MIT OR Apache-2.0

// The browser API of app scripts (plan 5.5, FINAL-project §6.4): `nx`, a
// thin client over the JSON endpoints under /_nx/w/{ws}/…, which are the
// handlers of the REST API with this browser's session as the caller — the
// same services, rules and permissions as the pages (and `nx.http`, which
// this server makes to the addresses its operator allows). Nothing is kept here:
// every call asks the server, every answer is the server's.
//
// It also runs the scripts of the app: a button with `data-nx-script` (the
// address of its published module) imports the module when pressed and
// calls its default export with where it was pressed; the body's
// `data-nx-on-open` is the "on open" script of the app, run once per page.
// Texts for people come from the server (ADR 8 §5): the body carries the
// few the dialogs need, errors carry their message.

const body = document.body;
const ws = body.dataset.nxWs;
const app = body.dataset.nxApp;

function csrf() {
  try {
    return JSON.parse(body.getAttribute('hx-headers') || '{}')['x-csrf-token'] || '';
  } catch {
    return '';
  }
}

function base(table) {
  if (!ws || !app) throw new Error('nx: this page is not inside an app');
  return `/_nx/w/${ws}/a/${app}/t/${encodeURIComponent(table)}`;
}

// What a refused request throws: the server's message and code.
class Failure extends Error {
  constructor(status, error) {
    super(error?.message || `HTTP ${status}`);
    this.name = 'nx.Failure';
    this.status = status;
    this.code = error?.code || '';
    this.fields = error?.fields || [];
  }
}

async function call(method, path, payload) {
  const headers = { Accept: 'application/json' };
  if (method !== 'GET') headers['X-CSRF-Token'] = csrf();
  if (payload !== undefined) headers['Content-Type'] = 'application/json';
  const response = await fetch(path, {
    method,
    headers,
    credentials: 'same-origin',
    body: payload === undefined ? undefined : JSON.stringify(payload),
  });
  if (response.status === 204) return null;
  let answer = null;
  try {
    answer = await response.json();
  } catch {
    answer = null;
  }
  if (!response.ok) throw new Failure(response.status, answer?.error);
  return answer;
}

class NxRecord {
  constructor(table, json) {
    this.table = table;
    this.id = json.id;
    this.rev = json.rev;
    this.created_at = json.created_at;
    this.updated_at = json.updated_at;
    this.fields = Object.freeze({ ...json.fields });
    Object.freeze(this);
  }

  async update(changes) {
    const json = await call('PATCH', `${base(this.table)}/records/${this.id}`, {
      fields: changes,
      _expected: { rev: this.rev },
    });
    return new NxRecord(this.table, json);
  }

  async delete() {
    await call('DELETE', `${base(this.table)}/records/${this.id}?rev=${this.rev}`);
  }

  async reload() {
    return new NxRecord(this.table, await call('GET', `${base(this.table)}/records/${this.id}`));
  }
}

// A query is a value: every step answers a new one.
class Query {
  constructor(table, parts = {}) {
    this.table = table;
    this.parts = Object.freeze(parts);
  }

  with(part) {
    return new Query(this.table, { ...this.parts, ...part });
  }

  where(equal) {
    return this.with({ where: { ...(this.parts.where || {}), ...equal } });
  }

  filter(expression) {
    return this.with({ filter: expression });
  }

  search(words) {
    return this.with({ q: String(words) });
  }

  orderBy(...keys) {
    return this.with({ sort: keys.join(',') });
  }

  limit(count) {
    return this.with({ limit: count });
  }

  address(limit) {
    const q = new URLSearchParams();
    const p = this.parts;
    if (p.where && Object.keys(p.where).length) q.set('where', JSON.stringify(p.where));
    if (p.filter) q.set('filter', JSON.stringify(p.filter));
    if (p.q) q.set('q', p.q);
    if (p.sort) q.set('sort', p.sort);
    const most = limit ?? p.limit;
    if (most !== undefined) q.set('limit', String(most));
    return `${base(this.table)}/records?${q}`;
  }

  async all() {
    const page = await call('GET', this.address());
    return page.records.map((r) => new NxRecord(this.table, r));
  }

  async first() {
    const page = await call('GET', this.address(1));
    return page.records.length ? new NxRecord(this.table, page.records[0]) : null;
  }

  async get(id) {
    return new NxRecord(this.table, await call('GET', `${base(this.table)}/records/${Number(id)}`));
  }

  async create(fields) {
    return new NxRecord(this.table, await call('POST', `${base(this.table)}/records`, { fields }));
  }
}

// A dialog of the page, with the buttons the server named.
function dialog(text, cancel) {
  return new Promise((done) => {
    const box = document.createElement('dialog');
    box.className = 'nx-dialog';
    const p = document.createElement('p');
    p.textContent = String(text);
    const row = document.createElement('div');
    row.className = 'nx-row';
    const ok = document.createElement('button');
    ok.type = 'button';
    ok.textContent = body.dataset.nxOk || 'OK';
    row.append(ok);
    let no = null;
    if (cancel) {
      no = document.createElement('button');
      no.type = 'button';
      no.textContent = body.dataset.nxCancel || 'Cancel';
      row.append(no);
    }
    box.append(p, row);
    const close = (answer) => {
      box.close();
      box.remove();
      done(answer);
    };
    ok.addEventListener('click', () => close(true));
    no?.addEventListener('click', () => close(false));
    box.addEventListener('cancel', (e) => {
      e.preventDefault();
      close(false);
    });
    document.body.append(box);
    box.showModal();
    ok.focus();
  });
}

function toast(text, kind = 'ok') {
  const messages = document.getElementById('nx-messages');
  if (!messages) return;
  const p = document.createElement('p');
  p.className = `nx-message-${kind}`;
  p.setAttribute('role', kind === 'error' ? 'alert' : 'status');
  p.textContent = String(text);
  messages.append(p);
  setTimeout(() => p.remove(), kind === 'error' ? 10000 : 4000);
}

function page(path) {
  if (!ws || !app) throw new Error('nx: this page is not inside an app');
  return `/w/${ws}/a/${app}${path}`;
}

function user() {
  try {
    return JSON.parse(body.dataset.nxUser || 'null');
  } catch {
    return null;
  }
}

const me = user() || { id: '', name: '', email: '', roles: [] };

// `nx.http`: this server makes the request, to an address the operator
// allows; the answer is the other server's, whatever its status.
async function http(url, options = {}) {
  if (!ws || !app) throw new Error('nx: this page is not inside an app');
  const headers = { ...(options.headers || {}) };
  let body = options.body;
  if (body !== undefined && body !== null && typeof body !== 'string') {
    body = JSON.stringify(body);
    if (!Object.keys(headers).some((h) => h.toLowerCase() === 'content-type')) {
      headers['Content-Type'] = 'application/json';
    }
  }
  const answer = await call('POST', `/_nx/w/${ws}/a/${app}/http`, {
    method: options.method || 'GET',
    url: String(url),
    headers,
    body: body ?? null,
  });
  const text = answer.body;
  return Object.freeze({
    status: answer.status,
    ok: answer.status >= 200 && answer.status < 300,
    headers: Object.freeze({ ...answer.headers }),
    body: text,
    json: () => JSON.parse(text),
  });
}

// `nx.connection(name).invoke(action, input)`: an action of a connection of
// the workspace (plan 8.1), called by this server with the connection's
// credentials, which the page never sees; the answer is the other system's,
// whatever its status.
function connection(name) {
  if (!ws || !app) throw new Error('nx: this page is not inside an app');
  const base = `/_nx/w/${ws}/a/${app}/connections/${encodeURIComponent(String(name))}`;
  return Object.freeze({
    invoke: async (action, input = {}) => {
      const answer = await call('POST', `${base}/${encodeURIComponent(String(action))}`, input ?? {});
      return Object.freeze({
        status: answer.status,
        ok: answer.status >= 200 && answer.status < 300,
        body: answer.body,
      });
    },
  });
}

// `nx.ai`: the language model of the installation, asked through this
// server where the workspace has switched the AI functions on (plan 5.9).
const ai = Object.freeze({
  text: async (prompt, options = {}) => {
    if (!ws || !app) throw new Error('nx: this page is not inside an app');
    const answer = await call('POST', `/_nx/w/${ws}/a/${app}/ai`, {
      prompt: String(prompt),
      system: options.system == null ? null : String(options.system),
    });
    return answer.text;
  },
  object: async (prompt, schema, options = {}) => {
    if (!ws || !app) throw new Error('nx: this page is not inside an app');
    const answer = await call('POST', `/_nx/w/${ws}/a/${app}/ai`, {
      prompt: String(prompt),
      system: options.system == null ? null : String(options.system),
      schema: schema ?? { type: 'object' },
    });
    return answer.value;
  },
});

const nx = {
  table: (name) => new Query(name),
  record: (table, id) => new Query(table).get(id),
  http,
  connection,
  ai,
  ui: {
    alert: (text) => dialog(text, false).then(() => undefined),
    confirm: (text) => dialog(text, true),
    toast: (text) => toast(text),
    openRecord: (table, id) => location.assign(page(`/t/${encodeURIComponent(table)}/r/${Number(id)}`)),
    openTable: (table, view) =>
      location.assign(page(`/t/${encodeURIComponent(table)}${view ? `/v/${encodeURIComponent(view)}` : ''}`)),
    refresh: () => location.reload(),
  },
  files: {
    url: (id) => `/w/${ws}/files/${Number(id)}/file`,
    // A link that gives the file to anyone who has it, for `days` (1 to 90;
    // 7 if not said), made by whoever may have the file (plan 7.4).
    share: async (id, options = {}) => {
      if (!ws) throw new Error('nx: this page is not inside a workspace');
      const answer = await call('POST', `/_nx/w/${ws}/files/${Number(id)}/shares`, {
        days: options.days === undefined ? 7 : Number(options.days),
      });
      return Object.freeze({ url: new URL(answer.url, location.origin).href, expires: answer.expires });
    },
    // Ends the links to the file you may end: yours, all for an administrator.
    unshare: async (id) => {
      if (!ws) throw new Error('nx: this page is not inside a workspace');
      return (await call('DELETE', `/_nx/w/${ws}/files/${Number(id)}/shares`)).ended;
    },
  },
  share: {
    // A read-only public link to a saved view (plan 5.7): administrators
    // only, the same as the form under the view's settings. The answer's
    // address is shown this once.
    view: async (table, view, options = {}) => {
      const answer = await call('POST', `${base(table)}/v/${encodeURIComponent(view)}/links`, {
        label: String(options.label ?? ''),
        expires: String(options.expires ?? ''),
        files: Boolean(options.files),
        data: Boolean(options.data),
      });
      return Object.freeze({ url: new URL(answer.url, location.origin).href });
    },
  },
  export: Object.fromEntries(
    ['csv', 'xlsx', 'json'].map((format) => [
      format,
      (table, view = 'all') =>
        location.assign(page(`/t/${encodeURIComponent(table)}/v/${encodeURIComponent(view)}/export?format=${format}`)),
    ]),
  ),
  print: {
    record: (table, id, layout) =>
      window.open(page(`/t/${encodeURIComponent(table)}/r/${Number(id)}/print/${encodeURIComponent(layout)}`), '_blank'),
  },
  user: Object.freeze({
    id: me.id,
    name: me.name,
    email: me.email,
    roles: Object.freeze([...(me.roles || [])]),
    hasRole: (role) => (me.roles || []).includes(role),
  }),
  log: (...values) => console.info('[nx]', ...values),
  Failure,
};

globalThis.nx = Object.freeze(nx);

// What went wrong in a script, for the person who pressed the button.
function failed(error) {
  console.error('[nx]', error);
  const text = error instanceof Failure ? error.message : `${body.dataset.nxFailed || ''} ${error?.message || error}`;
  toast(text.trim(), 'error');
}

async function run(url, context) {
  const module = await import(url);
  if (typeof module.default === 'function') await module.default(context);
}

document.addEventListener('click', async (event) => {
  const button = event.target.closest('[data-nx-script]');
  if (!button || button.disabled) return;
  event.preventDefault();
  const record = button.dataset.nxRecord || button.closest('[data-id]')?.dataset.id;
  const context = Object.freeze({
    app,
    table: button.dataset.nxTable || null,
    record: record ? Number(record) : null,
    view: button.dataset.nxView || null,
    button,
  });
  button.disabled = true;
  button.setAttribute('aria-busy', 'true');
  try {
    await run(button.dataset.nxScript, context);
  } catch (error) {
    failed(error);
  } finally {
    button.disabled = false;
    button.removeAttribute('aria-busy');
  }
});

if (body.dataset.nxOnOpen) {
  run(body.dataset.nxOnOpen, Object.freeze({ app, path: location.pathname })).catch(failed);
}
