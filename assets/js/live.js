// SPDX-License-Identifier: MIT OR Apache-2.0

// Live updates (plan 3.1). A page that shows a grid keeps a stream open
// (`data-live` of the grid) and is told which records of the table changed:
// their ids, nothing else. A row that is on the page is fetched again — as
// this visitor, so the server decides what they see; a record that is not
// on the page, or a stream that lost something, shows the note that the
// table has changed. This script holds no data and no text for people.

let source = null;   // the open stream
let address = null;  // what it was opened for
let last = null;     // the id of the last event, to come back with

const grid = () => document.getElementById('nx-grid');
// A page of components (plan 5.4): its stream watches every table they read.
const page = () => document.getElementById('nx-page');
// A board, a calendar, a Gantt chart or a map: shown again as a whole when records change.
const board = () => document.getElementById('nx-board') ?? document.getElementById('nx-calendar')
  ?? document.getElementById('nx-gantt') ?? document.querySelector('.nx-mapview');

// A board's counts and sums change with every card, a calendar's entries
// with every date. Their own scripts do that (assets/js/board.js,
// assets/js/calendar.js); scripts are served under addresses of their own
// and cannot import each other.
const boardChanged = () => document.dispatchEvent(new CustomEvent('nx:board-stale'));
const show = (id) => { const el = document.getElementById(id); if (el) el.hidden = false; };

// A row is left alone while something in it is being typed into: the
// save carries the revision and the server answers if it is too old.
const busy = (tr) => {
  const at = document.activeElement;
  return !!at && tr.contains(at) && /^(INPUT|SELECT|TEXTAREA)$/.test(at.tagName);
};

async function fetchRow(tr) {
  const url = grid().dataset.row.replace('{id}', tr.dataset.id);
  // A request cut off (the page reloads, the network goes) changes nothing.
  let html;
  try {
    const res = await fetch(url, { headers: { 'HX-Request': 'true' } });
    if (!res.ok) return;
    html = await res.text();
  } catch { return; }
  const t = document.createElement('template');
  t.innerHTML = html;
  const now = document.getElementById(tr.id);
  if (!now || busy(now)) return;
  const row = t.content.firstElementChild;
  if (!row) { now.remove(); return; }
  // Never an older row over a newer one (answers can overtake each other).
  if (Number(row.dataset.rev) < Number(now.dataset.rev)) return;
  now.replaceWith(row);
  window.htmx?.process(row);
  // The grid marks its range on the new row (grid.js).
  document.dispatchEvent(new CustomEvent('nx:row-replaced'));
}

// The components of a page that read a table (all of them: every table)
// fetch themselves again, once for changes that come together.
let staleSoon = null;
const staleTables = new Set();
function pageChanged(table) {
  staleTables.add(table ?? '*');
  if (staleSoon) return;
  staleSoon = setTimeout(() => {
    staleSoon = null;
    const p = page();
    if (p) {
      for (const c of p.querySelectorAll('.nx-component[data-tables]')) {
        if (staleTables.has('*') || staleTables.has(c.dataset.tables)) window.htmx?.trigger(c, 'nx:stale');
      }
    }
    staleTables.clear();
  }, 300);
}

function changed(data) {
  const [id, op, rev, table] = data.split(':');
  if (!/^\d+$/.test(id)) return;
  if (page()) { pageChanged(table); return; }
  // The form of this record in the panel is older than the record now.
  const note = document.getElementById('nx-live-record');
  if (note && note.dataset.record === id) {
    const form = note.closest('#nx-record')?.querySelector('input[name="rev"]');
    const has = Number(form ? form.value : note.dataset.rev);
    if (op === 'delete' || Number(rev) > has) note.hidden = false;
  }
  const b = board();
  if (b) {
    // What this page did itself is already there.
    const card = b.querySelector(`[data-id="${id}"][data-rev]`);
    if (!card || op === 'delete' || Number(card.dataset.rev) < Number(rev)) boardChanged();
    return;
  }
  const tr = grid()?.querySelector(`tr[data-id="${id}"]`);
  if (!tr) {
    if (op === 'insert') show('nx-live-stale');
    return;
  }
  // What this page did itself is already there.
  if (op !== 'delete' && Number(tr.dataset.rev) >= Number(rev)) return;
  if (busy(tr)) return;
  fetchRow(tr);
}

function open() {
  const g = page() ?? grid() ?? board();
  const want = g && g.dataset.live && !document.hidden ? g.dataset.live : null;
  if (want === address && (source || !want)) return;
  if (source) { source.close(); source = null; }
  if (want !== address && address && want) last = null;
  if (want) {
    address = want;
    // The address says where the changes stood when the page was made; a
    // stream that comes back says where it stood itself.
    const from = last ? want.replace(/&last=[^&]*/, '') + `&last=${encodeURIComponent(last)}` : want;
    source = new EventSource(from);
    const seen = (e) => { if (e.lastEventId) last = e.lastEventId; };
    source.addEventListener('open', seen);
    source.addEventListener('record', (e) => { seen(e); changed(e.data); });
    source.addEventListener('refresh', (e) => { seen(e); if (page()) pageChanged(null); else if (board()) boardChanged(); else show('nx-live-stale'); });
  } else if (!g) {
    address = null;
  }
}

// A hidden tab keeps no stream (a browser allows few connections to one
// server); when it is looked at again it comes back with where it stood.
document.addEventListener('visibilitychange', () => {
  if (document.hidden && source) { source.close(); source = null; } else open();
});
document.body.addEventListener('htmx:afterSettle', open);
open();
