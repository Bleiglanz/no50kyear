// SPDX-License-Identifier: MIT OR Apache-2.0

// The grid controller of the table view (ADR 4): moving between cells with
// the keyboard, editing one cell, marking a range, copying it as TSV,
// pasting into it as one batch, filling down, emptying it, and taking back
// the last batch; columns that stay in place when the grid is scrolled
// sideways.
//
// It holds no data. Values and revisions are read from the table when a
// batch is sent; every answer of the server is a set of <tr> that replace
// the rows. Its state: the corners of the range as record id + field, the
// open editor, the batches sent but not yet answered, and the last batch
// with the texts its cells had before (for undo).
//
// No text for people is written here: messages come from the server, in
// attributes of the table (ADR 8 §5).

let focus = null;                  // { id, f } — the active cell, one corner of the range
let head = null;                   // { id, f } — the other corner; null: the range is the active cell
let editor = null;                 // { box, control, id, f }
let queue = Promise.resolve();     // batches are sent one at a time
const waiting = [];                // batches sent or queued, for repainting
let last = null;                   // the batch that takes back the last one, with the revisions it expects
let dragging = false;              // a range is being marked with the mouse
let lastPick = null;               // the row tick clicked last, for Shift

// Field kinds the overlay input edits itself; others get their editor from the server.
const INLINE = new Set(['text', 'number', 'date', 'time', 'datetime']);

const grid = () => document.getElementById('nx-grid');
// The records of the grid in the order they stand: a grouped view has a body
// for each group, whose head is no record.
const records = () => [...(grid()?.querySelectorAll('tbody > tr[data-id]') ?? [])];
// The fields of the columns, left to right.
const fields = () => [...(grid()?.querySelectorAll('thead th[data-f]') ?? [])].map((th) => th.dataset.f);
const isCell = (td) => !!(td && td.dataset.f && td.parentElement.dataset.id);
const posOf = (td) => ({ id: td.parentElement.dataset.id, f: td.dataset.f });
const cellOf = (p) => p && document.querySelector(`#r${CSS.escape(p.id)} > td[data-f="${CSS.escape(p.f)}"]`);
const writable = (td) => isCell(td) && !('ro' in td.dataset);
// What would be typed for the value of a cell (ADR 4 §4).
const textOf = (td) => td.dataset.raw ?? td.textContent;

// The range as rows and fields, top left first; null without an active cell
// on the page.
function range() {
  const recs = records(), fs = fields();
  const a = cellOf(focus);
  if (!a) return null;
  const b = cellOf(head) || a;
  const [r1, r2] = [recs.indexOf(a.parentElement), recs.indexOf(b.parentElement)];
  const [c1, c2] = [fs.indexOf(a.dataset.f), fs.indexOf(b.dataset.f)];
  if (r1 < 0 || r2 < 0 || c1 < 0 || c2 < 0) return null;
  return {
    rows: recs.slice(Math.min(r1, r2), Math.max(r1, r2) + 1),
    fields: fs.slice(Math.min(c1, c2), Math.max(c1, c2) + 1),
    recs, fs,
    top: Math.min(r1, r2), left: Math.min(c1, c2),
  };
}

// Every cell of the range, row by row.
function rangeCells() {
  const r = range();
  if (!r) return [];
  return r.rows.map((tr) => r.fields.map((f) => tr.querySelector(`:scope > td[data-f="${CSS.escape(f)}"]`)));
}

function paint() {
  for (const td of document.querySelectorAll('#nx-grid td.nx-act, #nx-grid td.nx-sel')) td.classList.remove('nx-act', 'nx-sel');
  if (head) for (const row of rangeCells()) for (const td of row) td?.classList.add('nx-sel');
  cellOf(focus)?.classList.add('nx-act');
}

function select(td, extend) {
  if (!isCell(td)) return;
  if (extend && cellOf(focus)) head = posOf(td);
  else { focus = posOf(td); head = null; }
  paint();
  td.scrollIntoView({ block: 'nearest', inline: 'nearest' });
}

function firstCell() {
  for (const tr of records()) for (const td of tr.cells) if (isCell(td)) return td;
  return null;
}

// Moves the active cell, or with `extend` the other corner of the range.
function move(dr, dc, extend) {
  const cur = cellOf(extend ? (head || focus) : focus);
  if (!cur) { const td = firstCell(); if (td) select(td); return; }
  const recs = records(), fs = fields();
  const from = recs.indexOf(cur.parentElement);
  const r = from + dr;
  const c = Math.max(0, Math.min(fs.length - 1, fs.indexOf(cur.dataset.f) + dc));
  if (r >= recs.length) {
    // Past the last row: reveal the row that loads more, more rows come.
    grid().querySelector('tr.nx-more')?.scrollIntoView({ block: 'nearest' });
  }
  const tr = recs[Math.max(0, Math.min(recs.length - 1, r))];
  const td = tr?.querySelector(`:scope > td[data-f="${CSS.escape(fs[c])}"]`);
  if (isCell(td)) select(td, extend);
}

// ---- editing

function place(box, td) {
  const scroller = grid().parentElement;
  const s = scroller.getBoundingClientRect(), c = td.getBoundingClientRect();
  box.style.left = c.left - s.left + scroller.scrollLeft + 'px';
  box.style.top = c.top - s.top + scroller.scrollTop + 'px';
  box.style.minWidth = td.offsetWidth + 'px';
}

// Opens the editor of a cell. `typed` is the key that started it, which
// replaces the old text; without it the old text is selected.
async function edit(td, typed) {
  if (!writable(td) || editor) return;
  const pos = posOf(td);
  head = null;
  paint();
  const box = document.createElement('div');
  box.className = 'nx-grid-editor';
  let control;
  if (INLINE.has(td.dataset.kind)) {
    control = document.createElement('input');
    control.type = 'text';
    control.value = typed ?? td.textContent;
  } else {
    // Mark the cell so that keys typed while the editor loads are not lost on the grid.
    editor = { box, control: null, ...pos };
    const url = grid().dataset.editor.replace('{id}', encodeURIComponent(pos.id)).replace('{f}', encodeURIComponent(pos.f));
    let html = '';
    try {
      const res = await fetch(url, { headers: { 'HX-Request': 'true' } });
      if (res.ok) html = await res.text();
    } catch { /* no editor: the cell stays as it is */ }
    box.innerHTML = html;
    control = box.querySelector('[name="value"]');
    if (!control) { editor = null; return; }
    box.replaceChildren(control);
    if (typed != null && control.tagName === 'TEXTAREA') control.value = typed;
  }
  if (control.parentElement !== box) box.append(control);
  editor = { box, control, ...pos };
  place(box, td);
  const multiline = control.tagName === 'TEXTAREA';
  control.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') close(false);
    else if (e.key === 'Enter' && (!multiline || e.ctrlKey || e.metaKey)) { e.preventDefault(); close(true); move(e.shiftKey ? -1 : 1, 0); }
    else if (e.key === 'Tab') { e.preventDefault(); close(true); move(0, e.shiftKey ? -1 : 1); }
    else return;
    e.stopPropagation();
  });
  // A list of several options is closed with Enter or by leaving it, not by the first click.
  if (control.tagName === 'SELECT' && !control.multiple) control.addEventListener('change', () => close(true));
  control.addEventListener('blur', () => close(true));
  grid().parentElement.append(box);
  control.focus();
  if (typed == null && control.select) control.select();
}

function close(save) {
  if (!editor || !editor.control) return;
  const { box, control, id, f } = editor;
  editor = null;
  const td = cellOf({ id, f });
  // Several chosen options are one text, joined by the sign the server names.
  const value = control.multiple
    ? [...control.selectedOptions].map((o) => o.value).join(control.dataset.sep ?? '; ')
    : control.value;
  box.remove();
  grid().focus({ preventScroll: true });
  if (save && td && value !== textOf(td)) apply([{ id, f, value }]);
}

// ---- ranges: copy, paste, fill down, empty

// A cell as TSV: quoted when it holds a tab, a line break or a quote.
const quote = (t) => (/[\t\n\r"]/.test(t) ? '"' + t.replace(/"/g, '""') + '"' : t);

function copyText() {
  return rangeCells().map((row) => row.map((td) => quote(td ? textOf(td) : '')).join('\t')).join('\r\n');
}

// TSV as spreadsheets write it: quoted cells may hold tabs, line breaks and
// doubled quotes; one line break at the end is no row.
function parseTsv(text) {
  const out = [];
  let row = [], cell = '', i = 0, quoted = false, start = true;
  while (i < text.length) {
    const ch = text[i];
    if (quoted) {
      if (ch === '"' && text[i + 1] === '"') { cell += '"'; i += 2; continue; }
      if (ch === '"') { quoted = false; i++; continue; }
      cell += ch; i++; continue;
    }
    if (start && ch === '"') { quoted = true; start = false; i++; continue; }
    start = false;
    if (ch === '\t') { row.push(cell); cell = ''; start = true; i++; continue; }
    if (ch === '\r' || ch === '\n') {
      row.push(cell); out.push(row); row = []; cell = ''; start = true;
      i += ch === '\r' && text[i + 1] === '\n' ? 2 : 1;
      continue;
    }
    cell += ch; i++;
  }
  if (cell !== '' || row.length) { row.push(cell); out.push(row); }
  return out;
}

function note(key) {
  const msg = document.getElementById('nx-grid-msg');
  if (msg) { msg.className = 'nx-message-error'; msg.textContent = grid().dataset[key] || ''; }
}

function paste(text) {
  const r = range();
  if (!r) return;
  const block = parseTsv(text);
  if (!block.length) return;
  const cells = [];
  let skipped = false, clipped = false;
  const put = (tr, f, value) => {
    const td = tr.querySelector(`:scope > td[data-f="${CSS.escape(f)}"]`);
    if (!writable(td)) { skipped = true; return; }
    cells.push({ ...posOf(td), value });
  };
  let bottom = r.top, right = r.left;
  if (block.length === 1 && block[0].length === 1 && (r.rows.length > 1 || r.fields.length > 1)) {
    // One value into a range: into every cell of it.
    for (const tr of r.rows) for (const f of r.fields) put(tr, f, block[0][0]);
    bottom = r.top + r.rows.length - 1; right = r.left + r.fields.length - 1;
  } else {
    block.forEach((line, i) => line.forEach((value, j) => {
      const tr = r.recs[r.top + i], f = r.fs[r.left + j];
      if (!tr || !f) { clipped = true; return; }
      put(tr, f, value);
      bottom = Math.max(bottom, r.top + i); right = Math.max(right, r.left + j);
    }));
  }
  // The range is what was pasted over.
  const corner = r.recs[bottom]?.querySelector(`:scope > td[data-f="${CSS.escape(r.fs[right])}"]`);
  focus = posOf(r.recs[r.top].querySelector(`:scope > td[data-f="${CSS.escape(r.fs[r.left])}"]`));
  head = corner && (bottom !== r.top || right !== r.left) ? posOf(corner) : null;
  paint();
  apply(cells, { note: clipped ? 'msgClipped' : skipped ? 'msgSkipped' : null });
}

function fillDown() {
  const all = rangeCells();
  if (all.length < 2) return;
  const cells = [];
  let skipped = false;
  all[0].forEach((src, j) => {
    const value = src ? textOf(src) : '';
    for (const row of all.slice(1)) {
      const td = row[j];
      if (!writable(td)) { skipped = true; continue; }
      cells.push({ ...posOf(td), value });
    }
  });
  apply(cells, { note: skipped ? 'msgSkipped' : null });
}

function empty() {
  const cells = [];
  let skipped = false;
  for (const row of rangeCells()) for (const td of row) {
    if (!td || textOf(td) === '') continue;
    if (!writable(td)) { skipped = true; continue; }
    cells.push({ ...posOf(td), value: '' });
  }
  apply(cells, { note: skipped ? 'msgSkipped' : null });
}

function undo() {
  if (!last) { note('msgNoUndo'); return; }
  const cells = last;
  last = null;
  apply(cells, { undo: true });
}

// ---- writing

// Sends cells as one batch. Cells whose text would not change are left out.
function apply(cells, opts = {}) {
  const changed = [];
  for (const c of cells) {
    const td = cellOf(c);
    c.old = td ? textOf(td) : '';
    if (c.value !== c.old) changed.push(c);
  }
  if (!changed.length) { if (opts.note) note(opts.note); return; }
  changed.undo = !!opts.undo;
  changed.note = opts.note;
  waiting.push(changed);
  repaintWaiting();
  queue = queue.then(() => send(changed)).catch(() => {});
}

// What was typed is shown at once, marked as not yet saved.
function repaintWaiting() {
  for (const cells of waiting)
    for (const c of cells) {
      const td = cellOf(c);
      if (td) { td.textContent = c.value; delete td.dataset.raw; td.classList.add('nx-pending'); }
    }
}

function csrf() {
  try { return JSON.parse(document.body.getAttribute('hx-headers') || '{}')['x-csrf-token'] || ''; }
  catch { return ''; }
}

async function send(cells) {
  const rows = new Map();
  for (const c of cells) {
    const tr = document.getElementById('r' + c.id);
    if (!tr) continue;
    // Undo names the revision its rows had after the batch it takes back:
    // whatever changed them since is not overwritten unseen.
    if (!rows.has(c.id)) rows.set(c.id, { id: +c.id, rev: +(c.rev ?? tr.dataset.rev), set: {} });
    rows.get(c.id).set[c.f] = c.value;
  }
  let status = 0, html = '', redirect = null;
  try {
    const res = await fetch(grid().dataset.patch, {
      method: 'PATCH',
      headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf(), 'HX-Request': 'true' },
      body: JSON.stringify({ rows: [...rows.values()] }),
    });
    status = res.status;
    redirect = res.headers.get('HX-Redirect');
    html = await res.text();
  } catch { /* network error: status stays 0 */ }
  waiting.splice(waiting.indexOf(cells), 1);
  if (redirect) { location.href = redirect; return; }
  const t = document.createElement('template');
  t.innerHTML = html;
  if (status === 200 || status === 409 || status === 422) {
    // Rows and the message area, each replacing the element with its id.
    for (const el of [...t.content.children]) if (el.id) document.getElementById(el.id)?.replaceWith(el);
  } else {
    // Nothing was saved: the old text again, and the server's message or a general one.
    for (const c of cells) { const td = cellOf(c); if (td) { td.textContent = c.old; td.classList.remove('nx-pending'); } }
    const msg = document.getElementById('nx-grid-msg');
    if (msg) {
      msg.className = 'nx-message-error';
      msg.textContent = t.content.textContent.trim() || grid().dataset.msgFailed || '';
    }
  }
  if (status === 200) {
    // What takes this batch back: the old texts, with the revisions the rows have now.
    last = cells.undo ? null : cells.map((c) => ({ id: c.id, f: c.f, value: c.old, rev: document.getElementById('r' + c.id)?.dataset.rev }));
    if (cells.note) note(cells.note);
  }
  repaintWaiting();
  paint();
  grid().dispatchEvent(new CustomEvent('nx:grid-saved', { bubbles: true, detail: { status, cells: cells.length } }));
}

// ---- columns that stay in place

// The tools column and the first `data-freeze` fields stick to the left. Where
// each begins is measured, so a rule per column is made here; the style sheet
// is one of the document's own (CSSOM), not a style attribute.
const frozen = new CSSStyleSheet();
document.adoptedStyleSheets = [...document.adoptedStyleSheets, frozen];

function freeze() {
  const t = grid();
  const n = t ? +t.dataset.freeze || 0 : 0;
  const ths = t ? [...t.querySelectorAll('thead tr:first-child > th')] : [];
  const rules = [];
  ths.slice(0, n + 1).forEach((th, i) => {
    const sel = `:is(thead tr, tr[data-id], tfoot tr) > :nth-child(${i + 1})`;
    rules.push(`#nx-grid ${sel} { position: sticky; left: ${th.offsetLeft}px; z-index: 1; }`);
    rules.push(`#nx-grid thead tr > :nth-child(${i + 1}) { z-index: 3; }`);
    if (i === n) rules.push(`#nx-grid ${sel} { border-right-width: 2px; }`);
  });
  frozen.replaceSync(rules.join('\n'));
}

// ---- events (delegated: rows are replaced and added)

const inGrid = () => !editor && grid() && document.activeElement === grid();

document.addEventListener('mousedown', (e) => {
  const td = e.target.closest?.('#nx-grid tbody td');
  if (!isCell(td) || e.button !== 0) return;
  close(true);
  select(td, e.shiftKey);
  dragging = true;
});
document.addEventListener('mouseover', (e) => {
  if (!dragging) return;
  if (!(e.buttons & 1)) { dragging = false; return; }
  const td = e.target.closest?.('#nx-grid tbody td');
  if (isCell(td) && cellOf(focus)) { head = posOf(td); paint(); }
});
document.addEventListener('mouseup', () => { dragging = false; });
document.addEventListener('dblclick', (e) => {
  const td = e.target.closest?.('#nx-grid tbody td');
  if (isCell(td)) edit(td);
});
// A tick with Shift ticks (or clears) every row between it and the last one clicked.
document.addEventListener('click', (e) => {
  const pick = e.target.closest?.('#nx-grid input.nx-row-pick');
  if (!pick) return;
  if (e.shiftKey && lastPick && lastPick !== pick && lastPick.isConnected) {
    const all = [...grid().querySelectorAll('input.nx-row-pick')];
    const [a, b] = [all.indexOf(lastPick), all.indexOf(pick)].sort((x, y) => x - y);
    for (const box of all.slice(a, b + 1)) box.checked = pick.checked;
  }
  lastPick = pick;
});
document.addEventListener('keydown', (e) => {
  if (!inGrid()) return;
  const mod = e.ctrlKey || e.metaKey, k = e.key;
  const arrows = { ArrowUp: [-1, 0], ArrowDown: [1, 0], ArrowLeft: [0, -1], ArrowRight: [0, 1],
                   PageUp: [-20, 0], PageDown: [20, 0] };
  if (arrows[k] && !e.altKey) move(...arrows[k], e.shiftKey);
  else if (k === 'Tab') {
    // At the edge of the grid Tab leaves it, as it leaves any other control.
    const cur = cellOf(focus);
    const edge = !cur || (e.shiftKey ? !isCell(cur.previousElementSibling) : !isCell(cur.nextElementSibling));
    if (edge) return;
    move(0, e.shiftKey ? -1 : 1);
  }
  else if (k === 'Escape' && head) { head = null; paint(); }
  else if (mod && !e.altKey && k.toLowerCase() === 'a') {
    const recs = records(), fs = fields();
    if (!recs.length || !fs.length) return;
    focus = { id: recs[0].dataset.id, f: fs[0] };
    head = { id: recs[recs.length - 1].dataset.id, f: fs[fs.length - 1] };
    paint();
  }
  else if (mod && !e.altKey && k.toLowerCase() === 'd') fillDown();
  else if (mod && !e.altKey && !e.shiftKey && k.toLowerCase() === 'z') undo();
  else if (mod) return; // copy, cut and paste come as their own events
  else if (k === 'Enter' || k === 'F2') { const td = cellOf(focus); if (td) edit(td); }
  else if (k === 'Delete' || k === 'Backspace') empty();
  else if (!e.altKey && k.length === 1) {
    const td = cellOf(focus);
    if (writable(td)) { e.preventDefault(); edit(td, k); }
    return;
  } else return;
  e.preventDefault();
});
document.addEventListener('copy', (e) => {
  if (!inGrid() || !cellOf(focus)) return;
  e.clipboardData.setData('text/plain', copyText());
  e.preventDefault();
});
document.addEventListener('cut', (e) => {
  if (!inGrid() || !cellOf(focus)) return;
  e.clipboardData.setData('text/plain', copyText());
  e.preventDefault();
  empty();
});
document.addEventListener('paste', (e) => {
  if (!inGrid() || !cellOf(focus)) return;
  e.preventDefault();
  paste(e.clipboardData.getData('text/plain'));
});

// After a swap of the page's content, the grid keeps the keyboard if it had it.
let hadKeys = false;
document.addEventListener('htmx:beforeSwap', () => { hadKeys = !!grid() && document.activeElement === grid(); });
// Rows loaded or replaced by htmx: the range is painted again, the columns measured.
document.addEventListener('htmx:afterSettle', () => {
  paint();
  freeze();
  if (hadKeys && grid() && (document.activeElement === document.body || !document.activeElement)) grid().focus({ preventScroll: true });
  hadKeys = false;
});
// A row replaced by live updates (live.js).
document.addEventListener('nx:row-replaced', paint);
freeze();
window.addEventListener('resize', freeze);
