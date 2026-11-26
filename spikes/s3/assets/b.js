// Variant B: grid controller. Keyboard navigation, range selection, copy as
// TSV, paste / fill down / clear as one batch PATCH, undo of the last batch.
// Holds no data: values and revs are read from the table, every answer of the
// server is a set of <tr> that replace the rows.
let anchor = null, focus = null;   // { id, f } — survive row replacement
let editor = null;                 // { input, id, f }
let undo = null;                   // cells of the last batch with their old text
let painted = [];
let queue = Promise.resolve();
const waiting = [];                // batches sent or queued, for repainting

const grid = () => document.getElementById('grid');
const body = () => grid().tBodies[0];
const cellOf = (p) => p && document.querySelector(`#r${p.id} > td[data-f="${p.f}"]`);
const posOf = (td) => ({ id: td.parentElement.dataset.id, f: td.dataset.f });
const isCell = (td) => td && td.dataset.f && td.parentElement.dataset.id;

function range() {
  const a = cellOf(anchor), b = cellOf(focus);
  if (!a || !b) return null;
  const ar = a.parentElement.sectionRowIndex, br = b.parentElement.sectionRowIndex;
  return { r0: Math.min(ar, br), r1: Math.max(ar, br),
           c0: Math.min(a.cellIndex, b.cellIndex), c1: Math.max(a.cellIndex, b.cellIndex) };
}

function eachCell(g, fn) {
  const rows = body().rows;
  for (let r = g.r0; r <= g.r1; r++)
    for (let c = g.c0; c <= g.c1; c++) {
      const td = rows[r]?.cells[c];
      if (isCell(td)) fn(td, r - g.r0, c - g.c0);
    }
}

function paint() {
  for (const td of painted) td.classList.remove('sel', 'act');
  painted = [];
  const g = range();
  if (!g) return;
  eachCell(g, (td) => { td.classList.add('sel'); painted.push(td); });
  cellOf(focus).classList.add('act');
}

function select(td, extend) {
  if (!isCell(td)) return;
  focus = posOf(td);
  if (!extend || !cellOf(anchor)) anchor = focus;
  paint();
  td.scrollIntoView({ block: 'nearest', inline: 'nearest' });
}

function move(dr, dc, extend) {
  const cur = cellOf(focus) || body().rows[0]?.cells[0];
  if (!isCell(cur)) return;
  const rows = body().rows;
  const r = Math.max(0, Math.min(rows.length - 1, cur.parentElement.sectionRowIndex + dr));
  const c = Math.max(0, Math.min(cur.parentElement.cells.length - 1, cur.cellIndex + dc));
  const td = rows[r].cells[c];
  if (isCell(td)) select(td, extend);
  else rows[r].scrollIntoView({ block: 'nearest' }); // the sentinel: reveal it, more rows load
}

// ---- editing

function edit(td, text) {
  const sc = grid().parentElement, t = grid();
  const input = document.createElement('input');
  input.className = 'grid-ed';
  if (td.classList.contains('k-choice')) input.setAttribute('list', 'choices');
  input.value = text ?? td.textContent;
  input.style.left = t.offsetLeft + td.offsetLeft + 'px';
  input.style.top = t.offsetTop + td.offsetTop + 'px';
  input.style.width = td.offsetWidth + 'px';
  editor = { input, ...posOf(td) };
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') close(false);
    else if (e.key === 'Enter') { e.preventDefault(); close(true); move(e.shiftKey ? -1 : 1, 0); }
    else if (e.key === 'Tab') { e.preventDefault(); close(true); move(0, e.shiftKey ? -1 : 1); }
    else return;
    e.stopPropagation();
  });
  input.addEventListener('blur', () => close(true));
  sc.append(input);
  input.focus();
  if (text == null) input.select();
}

function close(save) {
  if (!editor) return;
  const { input, id, f } = editor;
  editor = null;
  const td = cellOf({ id, f });
  input.remove();
  grid().focus({ preventScroll: true });
  if (save && td && input.value !== td.textContent) apply([{ id, f, value: input.value }]);
}

// ---- writing

function apply(cells) {
  if (!cells.length) return;
  undo = cells.map((c) => ({ id: c.id, f: c.f, value: cellOf(c).textContent }));
  waiting.push(cells);
  repaintWaiting();
  queue = queue.then(() => send(cells)).catch(() => {});
}

function repaintWaiting() {
  for (const cells of waiting)
    for (const c of cells) {
      const td = cellOf(c);
      if (td) { td.textContent = c.value; td.classList.add('pending'); }
    }
}

async function send(cells) {
  const t0 = performance.now();
  const rows = new Map();
  for (const c of cells) {
    const tr = document.getElementById('r' + c.id);
    if (!rows.has(c.id)) rows.set(c.id, { id: +c.id, rev: +tr.dataset.rev, set: {} });
    rows.get(c.id).set[c.f] = c.value;
  }
  let status = 0, html = '';
  try {
    const res = await fetch(grid().dataset.patch, {
      method: 'PATCH',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ rows: [...rows.values()], locale: document.documentElement.lang }),
    });
    status = res.status;
    html = await res.text();
  } catch { /* network error: status stays 0 */ }
  waiting.splice(waiting.indexOf(cells), 1);
  if (status === 200 || status === 409 || status === 422) {
    const t = document.createElement('template');
    t.innerHTML = html;
    for (const el of [...t.content.children]) document.getElementById(el.id)?.replaceWith(el);
  } else {
    // Nothing known about the outcome: show the old text again.
    for (const u of undo || []) { const td = cellOf(u); if (td) { td.textContent = u.value; td.classList.remove('pending'); } }
    document.getElementById('grid-msg').textContent = '⚠';
  }
  if (status !== 200) undo = null;
  repaintWaiting();
  paint();
  grid().dispatchEvent(new CustomEvent('grid:saved', { bubbles: true,
    detail: { status, cells: cells.length, ms: performance.now() - t0 } }));
}

function fillDown() {
  const g = range();
  if (!g || g.r0 === g.r1) return;
  const top = body().rows[g.r0], cells = [];
  eachCell({ ...g, r0: g.r0 + 1 }, (td, _r, c) => cells.push({ ...posOf(td), value: top.cells[g.c0 + c].textContent }));
  apply(cells);
}

function clear() {
  const cells = [];
  eachCell(range(), (td) => cells.push({ ...posOf(td), value: '' }));
  apply(cells);
}

// ---- clipboard

function toTsv() {
  const g = range(), lines = [];
  eachCell(g, (td, r, c) => {
    const s = td.textContent;
    (lines[r] ||= [])[c] = /[\t\n"]/.test(s) ? '"' + s.replaceAll('"', '""') + '"' : s;
  });
  return lines.map((l) => l.join('\t')).join('\n');
}

// TSV as spreadsheets put it on the clipboard: cells with line breaks or tabs
// are quoted, quotes doubled, rows end with LF or CRLF, one trailing row end.
function fromTsv(text) {
  const rows = [[]];
  let cell = '', i = 0, quoted = false;
  const push = () => { rows[rows.length - 1].push(cell); cell = ''; };
  while (i < text.length) {
    const ch = text[i++];
    if (quoted) {
      if (ch === '"' && text[i] === '"') { cell += '"'; i++; }
      else if (ch === '"') quoted = false;
      else cell += ch;
    } else if (ch === '"' && cell === '') quoted = true;
    else if (ch === '\t') push();
    else if (ch === '\n' || ch === '\r') {
      if (ch === '\r' && text[i] === '\n') i++;
      push();
      rows.push([]);
    } else cell += ch;
  }
  if (cell !== '' || rows[rows.length - 1].length) push();
  if (!rows[rows.length - 1].length) rows.pop();
  return rows;
}

function paste(text) {
  const m = fromTsv(text), g = range();
  if (!m.length || !g) return;
  const cells = [];
  let cut = false;
  if (m.length === 1 && m[0].length === 1) {
    eachCell(g, (td) => cells.push({ ...posOf(td), value: m[0][0] }));
  } else {
    const rows = body().rows;
    m.forEach((line, r) => line.forEach((value, c) => {
      const td = rows[g.r0 + r]?.cells[g.c0 + c];
      if (isCell(td)) cells.push({ ...posOf(td), value });
      else cut = true;
    }));
  }
  apply(cells);
  if (cut) document.getElementById('grid-msg').textContent = grid().dataset.msgTruncated;
}

// ---- events (delegated: the table is replaced on sort and filter)

const inGrid = (e) => !editor && document.activeElement === grid();

document.addEventListener('mousedown', (e) => {
  const td = e.target.closest?.('#grid tbody td');
  if (!isCell(td)) return;
  close(true);
  select(td, e.shiftKey);
});
document.addEventListener('mouseover', (e) => {
  const td = e.target.closest?.('#grid tbody td');
  if (e.buttons === 1 && isCell(td) && !editor) select(td, true);
});
document.addEventListener('dblclick', (e) => {
  const td = e.target.closest?.('#grid tbody td');
  if (isCell(td)) edit(td);
});
document.addEventListener('copy', (e) => {
  if (!inGrid() || !range()) return;
  e.clipboardData.setData('text/plain', toTsv());
  e.preventDefault();
});
document.addEventListener('paste', (e) => {
  if (!inGrid()) return;
  e.preventDefault();
  paste(e.clipboardData.getData('text/plain'));
});
document.addEventListener('keydown', (e) => {
  if (!inGrid()) return;
  const mod = e.ctrlKey || e.metaKey, k = e.key;
  const arrows = { ArrowUp: [-1, 0], ArrowDown: [1, 0], ArrowLeft: [0, -1], ArrowRight: [0, 1],
                   PageUp: [-20, 0], PageDown: [20, 0] };
  if (arrows[k]) move(...arrows[k], e.shiftKey);
  else if (k === 'Tab') move(0, e.shiftKey ? -1 : 1);
  else if (k === 'Enter' || k === 'F2') { const td = cellOf(focus); if (td) edit(td); }
  else if (k === 'Delete' || k === 'Backspace') clear();
  else if (mod && k.toLowerCase() === 'd') fillDown();
  else if (mod && k.toLowerCase() === 'z') { if (undo) apply(undo); }
  else if (!mod && !e.altKey && k.length === 1) {
    const td = cellOf(focus);
    if (td) edit(td, '');  // the key itself lands in the editor
    return;
  } else return;
  e.preventDefault();
});
document.addEventListener('htmx:afterSwap', paint);
