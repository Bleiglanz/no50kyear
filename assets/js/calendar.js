// SPDX-License-Identifier: MIT OR Apache-2.0

// The calendar of a view (plan 3.3). An entry that is dragged to another
// day is one request that says which record went from which day to which;
// the answer is the calendar as it is then and replaces the one on the
// page. The handle at the end of an entry is dragged to the day the entry
// is to end on: one request too. A move the server refuses leaves the
// calendar as it was: it is fetched again, with the server's message above
// it. This script holds no data.

const calendar = () => document.getElementById('nx-calendar');
let dragging = false;

function csrf() {
  try { return JSON.parse(document.body.getAttribute('hx-headers') || '{}')['x-csrf-token'] || ''; }
  catch { return ''; }
}

function put(html) {
  const t = document.createElement('template');
  t.innerHTML = html;
  const now = t.content.getElementById('nx-calendar');
  const old = calendar();
  if (!now || !old) return;
  old.replaceWith(now);
  window.htmx?.process(now);
  arm();
}

function say(text) {
  const msg = document.getElementById('nx-grid-msg');
  if (!msg) return;
  msg.className = text ? 'nx-message-error' : '';
  msg.textContent = text;
}

// The calendar as the server has it now.
async function reload() {
  const c = calendar();
  if (!c || dragging) return;
  try {
    const res = await fetch(c.dataset.calendar, { headers: { 'HX-Request': 'true' } });
    if (res.ok) put(await res.text());
  } catch { /* stays as it is */ }
}

async function moved(event) {
  dragging = false;
  const c = calendar();
  const from = event.from.closest('.nx-cal-day')?.dataset.day;
  const to = event.to.closest('.nx-cal-day')?.dataset.day;
  if (!from || !to || from === to) return;
  const entry = event.item;
  const body = new URLSearchParams({ record: entry.dataset.id, rev: entry.dataset.rev, from, to });
  let status = 0, html = '';
  try {
    const res = await fetch(c.dataset.day, {
      method: 'PATCH',
      headers: { 'X-CSRF-Token': csrf(), 'HX-Request': 'true' },
      body,
    });
    status = res.status;
    html = await res.text();
  } catch { /* network error: status stays 0 */ }
  if (status === 200) { say(''); put(html); return; }
  // Refused: what the server says, and the calendar as it was.
  const t = document.createElement('template');
  t.innerHTML = html;
  const text = t.content.textContent.trim() || c.dataset.msgFailed || '';
  await reload();
  say(text);
}

// The handle at the end of an entry, dragged to the day it is to end on.
// Pointer events of its own: the drag of the entry leaves it alone.
async function stretched(entry, to) {
  const c = calendar();
  const body = new URLSearchParams({ record: entry.dataset.id, rev: entry.dataset.rev, to });
  let status = 0, html = '';
  try {
    const res = await fetch(c.dataset.end, {
      method: 'PATCH',
      headers: { 'X-CSRF-Token': csrf(), 'HX-Request': 'true' },
      body,
    });
    status = res.status;
    html = await res.text();
  } catch { /* network error: status stays 0 */ }
  if (status === 200) { say(''); put(html); return; }
  const t = document.createElement('template');
  t.innerHTML = html;
  const text = t.content.textContent.trim() || c.dataset.msgFailed || '';
  await reload();
  say(text);
}

document.addEventListener('pointerdown', (event) => {
  // Only the handle of a calendar entry: other views have handles of their own.
  const handle = event.target instanceof Element ? event.target.closest('.nx-centry [data-end-handle]') : null;
  if (!handle) return;
  event.preventDefault();
  event.stopPropagation();
  const entry = handle.closest('.nx-centry');
  const from = handle.closest('.nx-cal-day')?.dataset.day;
  dragging = true;
  document.body.classList.add('nx-stretching');
  const up = (done) => {
    document.removeEventListener('pointerup', up, true);
    document.body.classList.remove('nx-stretching');
    dragging = false;
    const under = document.elementFromPoint(done.clientX, done.clientY);
    const to = under?.closest('.nx-cal-day')?.dataset.day;
    if (entry && to && to !== from) stretched(entry, to);
  };
  document.addEventListener('pointerup', up, true);
}, true);

function arm() {
  const c = calendar();
  if (!c || !('movable' in c.dataset) || !window.Sortable) return;
  for (const list of c.querySelectorAll('.nx-cal-entries')) {
    if (list.dataset.armed) continue;
    list.dataset.armed = '1';
    window.Sortable.create(list, {
      group: 'nx-calendar',
      // The order within a day is the order of the start: nothing to keep.
      sort: false,
      animation: 120,
      // The same dragging in every browser and by touch; a click stays a click.
      forceFallback: true,
      fallbackTolerance: 4,
      draggable: '.nx-centry[data-movable]',
      // The handle at the end makes an entry longer, it does not move it.
      filter: '[data-end-handle]',
      preventOnFilter: false,
      ghostClass: 'nx-kcard-ghost',
      onStart: () => { dragging = true; },
      onEnd: moved,
    });
  }
}

// Told by the live updates (assets/js/live.js) that records of the table
// changed: once for a burst of them.
let stale = null;
document.addEventListener('nx:board-stale', () => {
  if (!calendar()) return;
  clearTimeout(stale);
  stale = setTimeout(reload, 300);
});
document.body.addEventListener('htmx:afterSettle', arm);
window.addEventListener('load', arm);
arm();
