// SPDX-License-Identifier: MIT OR Apache-2.0

// The board of a view (kanban, plan 3.2). A card that is dragged is one
// request that says which card went into which column behind which card;
// the answer is the board as it is then and replaces the one on the page.
// A move the server refuses leaves the board as it was: it is fetched
// again, with the server's message above it. This script holds no data.

const board = () => document.getElementById('nx-board');
let dragging = false;

function csrf() {
  try { return JSON.parse(document.body.getAttribute('hx-headers') || '{}')['x-csrf-token'] || ''; }
  catch { return ''; }
}

function put(html) {
  const t = document.createElement('template');
  t.innerHTML = html;
  const now = t.content.getElementById('nx-board');
  const old = board();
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

// The board as the server has it now.
async function reload() {
  const b = board();
  if (!b || dragging) return;
  try {
    const res = await fetch(b.dataset.board, { headers: { 'HX-Request': 'true' } });
    if (res.ok) put(await res.text());
  } catch { /* stays as it is */ }
}

async function moved(event) {
  dragging = false;
  const b = board();
  const card = event.item;
  const lane = event.to.closest('.nx-lane');
  if (event.from === event.to && event.oldIndex === event.newIndex) return;
  const body = new URLSearchParams({
    record: card.dataset.id,
    rev: card.dataset.rev,
    to: lane.dataset.key,
    after: card.previousElementSibling?.dataset.id ?? '',
  });
  let status = 0, html = '';
  try {
    const res = await fetch(b.dataset.move, {
      method: 'PATCH',
      headers: { 'X-CSRF-Token': csrf(), 'HX-Request': 'true' },
      body,
    });
    status = res.status;
    html = await res.text();
  } catch { /* network error: status stays 0 */ }
  if (status === 200) { say(''); put(html); return; }
  // Refused: what the server says, and the board as it was.
  const t = document.createElement('template');
  t.innerHTML = html;
  const text = t.content.textContent.trim() || b.dataset.msgFailed || '';
  await reload();
  say(text);
}

function arm() {
  const b = board();
  if (!b || !('movable' in b.dataset) || !window.Sortable) return;
  for (const list of b.querySelectorAll('.nx-lane-cards')) {
    if (list.dataset.armed) continue;
    list.dataset.armed = '1';
    window.Sortable.create(list, {
      group: 'nx-board',
      animation: 120,
      // The same dragging in every browser and by touch, not the browser's own.
      forceFallback: true,
      draggable: '.nx-kcard',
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
  clearTimeout(stale);
  stale = setTimeout(reload, 300);
});
document.body.addEventListener('htmx:afterSettle', arm);
window.addEventListener('load', arm);
arm();
