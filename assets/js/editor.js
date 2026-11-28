// SPDX-License-Identifier: MIT OR Apache-2.0

// The script editor (plan 5.5): turns the source text area of a script
// (`textarea[data-nx-editor]`) into CodeMirror with JavaScript highlighting,
// and asks the checker worker (ts-worker.js, TypeScript) for problems,
// completions and what a name is. The text area stays in the form and gets
// every change, so what is saved is what the form sends — this island holds
// nothing of its own. Without it the text area is a plain editor.
//
// The addresses of CodeMirror, the worker and what it reads come from the
// text area's data attributes (scripts are served under hashed addresses
// and cannot import each other), as do the two texts it shows.

function rpc(worker) {
  let next = 0;
  const waiting = new Map();
  worker.onmessage = (event) => {
    const { id, result, error } = event.data;
    const done = waiting.get(id);
    if (!done) return;
    waiting.delete(id);
    if (error !== undefined) done.failed(new Error(error));
    else done.ok(result);
  };
  return (type, payload = {}) =>
    new Promise((ok, failed) => {
      next += 1;
      waiting.set(next, { ok, failed });
      worker.postMessage({ id: next, type, ...payload });
    });
}

// TypeScript's kinds of completion as CodeMirror's.
const KINDS = {
  method: 'method',
  function: 'function',
  property: 'property',
  getter: 'property',
  var: 'variable',
  let: 'variable',
  const: 'constant',
  'local var': 'variable',
  class: 'class',
  interface: 'interface',
  type: 'type',
  keyword: 'keyword',
  string: 'text',
  module: 'namespace',
  enum: 'enum',
  parameter: 'variable',
};

async function start(area) {
  if (area.dataset.nxEditing) return;
  area.dataset.nxEditing = '1';
  const cm = await import(area.dataset.codemirror);
  const worker = new Worker(area.dataset.worker);
  const ask = rpc(worker);
  const status = area.form?.querySelector('#nx-editor-status');
  const ready = ask('init', {
    typescript: area.dataset.typescript,
    lib: area.dataset.lib,
    types: area.dataset.types,
    globals: area.dataset.globals || null,
  });

  const check = cm.linter(
    async (view) => {
      await ready;
      const found = await ask('check', { source: view.state.doc.toString() });
      if (status) {
        status.textContent = found.length
          ? area.dataset.problems.replace('{count}', String(found.length))
          : area.dataset.noProblems;
        status.dataset.count = String(found.length);
      }
      const length = view.state.doc.length;
      return found.map((d) => ({
        from: Math.min(d.from, length),
        to: Math.min(Math.max(d.to, d.from), length),
        severity: d.severity,
        message: d.message,
      }));
    },
    { delay: 400 },
  );

  const complete = async (context) => {
    const word = context.matchBefore(/[\w$]*/);
    const before = context.state.sliceDoc(Math.max(0, context.pos - 1), context.pos);
    if (!context.explicit && word.from === word.to && !/[.'"`]/.test(before)) return null;
    await ready;
    const entries = await ask('complete', { source: context.state.doc.toString(), pos: context.pos });
    if (!entries.length) return null;
    return {
      from: word.from,
      options: entries.map((e) => ({ label: e.label, type: KINDS[e.kind] || 'text', apply: e.insert })),
      validFor: /^[\w$]*$/,
    };
  };

  const hover = cm.hoverTooltip(async (view, pos) => {
    await ready;
    const found = await ask('info', { source: view.state.doc.toString(), pos });
    if (!found) return null;
    return {
      pos: found.from,
      end: found.to,
      above: true,
      create() {
        const dom = document.createElement('div');
        dom.className = 'nx-editor-info';
        const code = document.createElement('code');
        code.textContent = found.text;
        dom.append(code);
        if (found.doc) {
          const p = document.createElement('p');
          p.textContent = found.doc;
          dom.append(p);
        }
        return { dom };
      },
    };
  });

  const place = document.createElement('div');
  place.className = 'nx-editor';
  area.after(place);
  area.hidden = true;
  const view = new cm.EditorView({
    parent: place,
    state: cm.EditorState.create({
      doc: area.value,
      extensions: [
        cm.basicSetup,
        cm.keymap.of([cm.indentWithTab]),
        cm.javascript(),
        check,
        cm.lintGutter(),
        cm.autocompletion({ override: [complete] }),
        hover,
        cm.EditorView.contentAttributes.of({ 'aria-label': area.closest('label')?.querySelector('.nx-field-label')?.textContent || '' }),
        cm.EditorView.updateListener.of((update) => {
          if (update.docChanged) area.value = update.state.doc.toString();
        }),
      ],
    }),
  });
  place.nxView = view;
  // The editor goes when htmx takes the form away.
  const gone = new MutationObserver(() => {
    if (!place.isConnected) {
      worker.terminate();
      gone.disconnect();
    }
  });
  gone.observe(document.body, { childList: true, subtree: true });
}

function scan(root) {
  for (const area of root.querySelectorAll('textarea[data-nx-editor]')) {
    start(area).catch((error) => console.error('[nx editor]', error));
  }
}

scan(document);
document.addEventListener('htmx:load', (event) => scan(event.target));
