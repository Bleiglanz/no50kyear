// SPDX-License-Identifier: MIT OR Apache-2.0
// `nx` of server scripts (plan 6.3b): the shape of the browser's
// (assets/js/nx.js) for records, served by the host in the transaction
// of whatever set the script going. No `ui`; a connection and `http` are
// called through the queue.
// What a refused call throws, of the same shape as in the browser
// (assets/js/nx.js); there is no HTTP status on the server (0).
class Failure extends Error {
  constructor(code, message, fields) {
    super(message);
    this.name = 'nx.Failure';
    this.status = 0;
    this.code = code || '';
    this.fields = fields || [];
  }
}

const call = async (op, argument) => {
  let answer;
  try {
    answer = await __host(op, JSON.stringify(argument ?? null));
  } catch (refused) {
    if (refused && typeof refused.code === 'string') throw new Failure(refused.code, refused.message);
    throw refused;
  }
  return JSON.parse(answer);
};

const shown = (value) => {
  if (typeof value === 'string') return value;
  try {
    return JSON.stringify(value);
  } catch {
    return String(value);
  }
};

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
    return new NxRecord(this.table, await call('records.update', { table: this.table, id: this.id, rev: this.rev, fields: changes }));
  }

  async delete() {
    await call('records.delete', { table: this.table, id: this.id, rev: this.rev });
  }

  async reload() {
    return new NxRecord(this.table, await call('records.get', { table: this.table, id: this.id }));
  }
}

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

  async all() {
    const found = await call('records.list', { table: this.table, ...this.parts });
    return found.map((r) => new NxRecord(this.table, r));
  }

  async first() {
    const found = await call('records.list', { table: this.table, ...this.parts, limit: 1 });
    return found.length ? new NxRecord(this.table, found[0]) : null;
  }

  async get(id) {
    return new NxRecord(this.table, await call('records.get', { table: this.table, id: Number(id) }));
  }

  async create(fields) {
    return new NxRecord(this.table, await call('records.create', { table: this.table, fields }));
  }
}

globalThis.nx = Object.freeze({
  table: (name) => new Query(name),
  record: (table, id) => new Query(table).get(id),
  mail: Object.freeze({ send: (mail) => call('mail.send', mail) }),
  // Put in the queue, made after the change is saved; the answer goes to
  // the server script `then` (release 1.2).
  connection: (name) =>
    Object.freeze({
      invoke: (action, input, options) =>
        call('connection.queue', { connection: name, action, input: input ?? {}, then: options?.then ?? null }),
    }),
  // Put in the queue, made after the change is saved, never while it is
  // being made; the answer goes to the server script `then` (release 1.3).
  http: (url, options) => {
    const o = options ?? {};
    const headers = { ...(o.headers ?? {}) };
    let body = o.body;
    if (body !== undefined && body !== null && typeof body !== 'string') {
      body = JSON.stringify(body);
      if (!Object.keys(headers).some((h) => h.toLowerCase() === 'content-type')) {
        headers['Content-Type'] = 'application/json';
      }
    }
    return call('http.queue', {
      request: { method: o.method ?? 'GET', url: String(url), headers, body: body ?? null },
      then: o.then ?? null,
    });
  },
  // Into the server's log, as `console.info` is the browser's.
  log: (...values) => call('log', values.map(shown).join(' ')),
  Failure,
});
