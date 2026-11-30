// SPDX-License-Identifier: MIT OR Apache-2.0

// Custom components (plan 7.3): the page's side of both ways a component
// runs (see crates/no50kyear-web/src/components.rs).
//
// Trusted: `<nx-component data-src=…>` fetches the template, the CSS and the
// address of the module of the version that runs, puts the first two into
// a shadow root of its own and calls the module's default export with the
// root, the props, the page's parameters, the record of the form and `nx`
// (assets/js/nx.js). It runs as the visitor, like a button script.
//
// Sandboxed: `<iframe class="nx-custom-frame" sandbox="allow-scripts">`
// holds a document of an origin of its own (assets/js/sandbox.js is its
// side). It asks the page by messages; the page answers only these, through
// `nx` as the visitor: read records of a table of the app (a query, one
// record), a short message, open a record, and its height. Nothing else of
// the page reaches it.
//
// A component that fails shows that in its place; the page goes on.

const body = document.body;

function params() {
  return Object.freeze(Object.fromEntries(new URLSearchParams(location.search)));
}

function props(el) {
  try {
    return Object.freeze(JSON.parse(el.dataset.props || '{}'));
  } catch {
    return Object.freeze({});
  }
}

// The record of the form as the visitor reads it, or null.
async function record(el) {
  const id = Number(el.dataset.record);
  if (!el.dataset.table || !id) return null;
  return globalThis.nx.record(el.dataset.table, id);
}

function failure(root, text, error) {
  console.error('[nx component]', error);
  const p = document.createElement('p');
  p.className = 'nx-message-error';
  p.setAttribute('role', 'alert');
  p.textContent = `${text} ${error?.message || error || ''}`.trim();
  // The page's CSS does not reach a shadow root; its colours do.
  p.style.color = 'var(--nx-danger)';
  // What the component had made of itself goes: only the message stays.
  root.replaceChildren(p);
}

class NxComponent extends HTMLElement {
  connectedCallback() {
    if (this.shadowRoot) return;
    const root = this.attachShadow({ mode: 'open' });
    this.start(root).catch((error) => failure(root, this.dataset.failed || '', error));
  }

  async start(root) {
    const answer = await fetch(this.dataset.src, {
      credentials: 'same-origin',
      headers: { Accept: 'application/json' },
    });
    if (!answer.ok) throw new Error(`HTTP ${answer.status}`);
    const parts = await answer.json();
    // Markup set this way runs no script; the CSS is the root's alone.
    root.innerHTML = parts.template;
    const style = document.createElement('style');
    style.textContent = parts.style;
    root.prepend(style);
    const module = await import(parts.module);
    if (typeof module.default !== 'function') return;
    await module.default(
      Object.freeze({
        app: body.dataset.nxApp || '',
        root,
        props: props(this),
        params: params(),
        table: this.dataset.table || null,
        record: await record(this),
        nx: globalThis.nx,
      }),
    );
  }
}

if (!customElements.get('nx-component')) customElements.define('nx-component', NxComponent);

// ---------------------------------------------------------------- sandboxed

// A record as a frame gets it: data only.
function plain(r) {
  return r && { table: r.table, id: r.id, rev: r.rev, created_at: r.created_at, updated_at: r.updated_at, fields: r.fields };
}

// The parts of a query a frame may send, as strings and numbers only.
function query(table, parts) {
  let q = globalThis.nx.table(String(table));
  const p = parts && typeof parts === 'object' ? parts : {};
  if (p.where && typeof p.where === 'object') q = q.where(p.where);
  if (p.filter && typeof p.filter === 'object') q = q.filter(p.filter);
  if (typeof p.q === 'string') q = q.search(p.q);
  if (typeof p.sort === 'string') q = q.orderBy(...p.sort.split(',').slice(0, 3));
  if (Number.isInteger(p.limit)) q = q.limit(p.limit);
  return q;
}

const calls = {
  all: async ({ table, parts }) => (await query(table, parts).all()).map(plain),
  first: async ({ table, parts }) => plain(await query(table, parts).first()),
  get: async ({ table, id }) => plain(await globalThis.nx.record(String(table), Number(id))),
  toast: async ({ text }) => globalThis.nx.ui.toast(String(text)),
  openRecord: async ({ table, id }) => globalThis.nx.ui.openRecord(String(table), Number(id)),
};

function frameOf(source) {
  if (!source) return null;
  for (const frame of document.querySelectorAll('iframe.nx-custom-frame')) {
    if (frame.contentWindow === source) return frame;
  }
  return null;
}

window.addEventListener('message', async (event) => {
  const frame = frameOf(event.source);
  const message = event.data;
  if (!frame || !message || typeof message !== 'object') return;
  const reply = (answer) => event.source.postMessage(answer, '*');
  if (message.nx === 'ready') {
    let r = null;
    try {
      r = plain(await record(frame));
    } catch (error) {
      console.error('[nx component]', error);
    }
    reply({
      nx: 'context',
      context: {
        app: body.dataset.nxApp || '',
        props: props(frame),
        params: params(),
        table: frame.dataset.table || null,
        record: r,
      },
    });
  } else if (message.nx === 'resize') {
    const height = Math.min(Math.max(Number(message.height) || 0, 24), 4000);
    frame.style.height = `${Math.ceil(height)}px`;
  } else if (message.nx === 'call' && Object.hasOwn(calls, message.op)) {
    try {
      reply({ nx: 'answer', id: message.id, ok: true, value: await calls[message.op](message.args || {}) });
    } catch (error) {
      reply({
        nx: 'answer',
        id: message.id,
        ok: false,
        error: { message: String(error?.message || error), code: error?.code || '', status: error?.status || 0 },
      });
    }
  }
});
