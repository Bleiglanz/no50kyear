// SPDX-License-Identifier: MIT OR Apache-2.0

// The frame's side of a sandboxed custom component (plan 7.3): this
// document has an origin of its own and no network (its policy says so;
// crates/no50kyear-web/src/components.rs). It asks the page that holds it
// for the context, gives the component a reduced `nx` whose calls are
// messages to that page (assets/js/components.js answers them as the
// visitor), runs the component's module and tells the page its height.

// The module and the text of a failure; read when the body is there.
let code = '';
let failedText = '';

let next = 0;
const waiting = new Map();

function ask(op, args) {
  return new Promise((done, failed) => {
    next += 1;
    waiting.set(next, { done, failed });
    window.parent.postMessage({ nx: 'call', id: next, op, args }, '*');
  });
}

class Failure extends Error {
  constructor(error) {
    super(error?.message || 'failed');
    this.name = 'nx.Failure';
    this.code = error?.code || '';
    this.status = error?.status || 0;
  }
}

// A record: data only — a sandboxed component reads, it does not write.
function record(json) {
  if (!json) return null;
  return Object.freeze({ ...json, fields: Object.freeze({ ...json.fields }) });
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
    return this.with({ limit: Number(count) });
  }

  async all() {
    return (await ask('all', { table: this.table, parts: this.parts })).map(record);
  }

  async first() {
    return record(await ask('first', { table: this.table, parts: this.parts }));
  }

  async get(id) {
    return record(await ask('get', { table: this.table, id: Number(id) }));
  }
}

const nx = Object.freeze({
  table: (name) => new Query(String(name)),
  record: (table, id) => new Query(String(table)).get(id),
  ui: Object.freeze({
    toast: (text) => ask('toast', { text: String(text) }).then(() => undefined),
    openRecord: (table, id) => ask('openRecord', { table: String(table), id: Number(id) }).then(() => undefined),
  }),
  log: (...values) => console.info('[nx]', ...values),
  Failure,
});
globalThis.nx = nx;

function failure(error) {
  console.error('[nx component]', error);
  const p = document.createElement('p');
  p.setAttribute('role', 'alert');
  p.textContent = `${failedText} ${error?.message || error || ''}`.trim();
  p.style.color = '#b91c1c';
  document.body.replaceChildren(p);
}

async function start(context) {
  const url = URL.createObjectURL(new Blob([code], { type: 'text/javascript' }));
  try {
    const module = await import(url);
    if (typeof module.default === 'function') {
      await module.default(
        Object.freeze({
          ...context,
          props: Object.freeze({ ...(context.props || {}) }),
          params: Object.freeze({ ...(context.params || {}) }),
          record: record(context.record),
          root: document.body,
          nx,
        }),
      );
    }
  } finally {
    URL.revokeObjectURL(url);
  }
}

let started = false;
window.addEventListener('message', (event) => {
  if (event.source !== window.parent) return;
  const message = event.data;
  if (!message || typeof message !== 'object') return;
  if (message.nx === 'context' && !started) {
    started = true;
    start(message.context || {}).catch(failure);
  } else if (message.nx === 'answer' && waiting.has(message.id)) {
    const { done, failed } = waiting.get(message.id);
    waiting.delete(message.id);
    if (message.ok) done(message.value);
    else failed(new Failure(message.error));
  }
});

// The page sets the frame's height to what the document needs.
const tell = () => window.parent.postMessage({ nx: 'resize', height: document.documentElement.scrollHeight }, '*');
new ResizeObserver(tell).observe(document.documentElement);

// Asked again until the page answers: its script may come after this frame.
window.addEventListener('DOMContentLoaded', () => {
  const source = document.getElementById('nx-source');
  code = source?.dataset.source || '';
  failedText = source?.dataset.failed || '';
  source?.remove();
  tell();
  let tries = 0;
  const ready = () => {
    if (started || tries > 50) return;
    tries += 1;
    window.parent.postMessage({ nx: 'ready' }, '*');
    setTimeout(ready, 200);
  };
  ready();
});
