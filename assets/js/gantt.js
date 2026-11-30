// SPDX-License-Identifier: MIT OR Apache-2.0

// The Gantt chart of a view (plan 7.1). A bar dragged sideways is one
// request that says which record moved by how many days; its right edge
// dragged, one that says by how many days its end moved; the dot behind a
// bar dragged onto another bar, one that says which record is to wait for
// which; an arrow clicked, one that takes that dependency away. Every
// answer is the chart as it is then and replaces the one on the page. A
// change the server refuses leaves the chart as it was: it is fetched
// again, with the server's message above it. This script holds no data.

const chart = () => document.getElementById('nx-gantt');
let busy = false;
// Counts the changes sent: a reload that was asked for before the latest
// one answers with an older chart, which must not replace the newer.
let sent = 0;

function csrf() {
  try { return JSON.parse(document.body.getAttribute('hx-headers') || '{}')['x-csrf-token'] || ''; }
  catch { return ''; }
}

function put(html) {
  const t = document.createElement('template');
  t.innerHTML = html;
  const now = t.content.getElementById('nx-gantt');
  const old = chart();
  if (!now || !old) return;
  old.replaceWith(now);
  window.htmx?.process(now);
}

function say(text) {
  const msg = document.getElementById('nx-grid-msg');
  if (!msg) return;
  msg.className = text ? 'nx-message-error' : '';
  msg.textContent = text;
}

// The chart as the server has it now.
async function reload() {
  const c = chart();
  if (!c || busy) return;
  const asked = sent;
  try {
    const res = await fetch(c.dataset.gantt, { headers: { 'HX-Request': 'true' } });
    const html = await res.text();
    if (res.ok && asked === sent) put(html);
  } catch { /* stays as it is */ }
}

async function send(url, fields) {
  sent += 1;
  const c = chart();
  let status = 0, html = '';
  try {
    const res = await fetch(url, {
      method: 'PATCH',
      headers: { 'X-CSRF-Token': csrf(), 'HX-Request': 'true' },
      body: new URLSearchParams(fields),
    });
    status = res.status;
    html = await res.text();
  } catch { /* network error: status stays 0 */ }
  if (status === 200) { say(''); put(html); return; }
  const t = document.createElement('template');
  t.innerHTML = html;
  const text = t.content.textContent.trim() || c?.dataset.msgFailed || '';
  await reload();
  say(text);
}

// A point of the pointer in the chart's own units.
function inChart(svg, event) {
  const point = svg.createSVGPoint();
  point.x = event.clientX;
  point.y = event.clientY;
  return point.matrixTransform(svg.getScreenCTM().inverse());
}

function open(bar) {
  document.querySelector(`.nx-gantt-label[data-id="${bar.dataset.id}"]`)?.click();
}

// Follows the pointer until it is let go; `move` sees the distance since
// it went down, `done` the last one and where it was let go.
function follow(event, move, done) {
  busy = true;
  const x = event.clientX;
  const moved = (e) => move(e.clientX - x, e);
  const up = (e) => {
    document.removeEventListener('pointermove', moved, true);
    document.removeEventListener('pointerup', up, true);
    busy = false;
    done(e.clientX - x, e);
  };
  document.addEventListener('pointermove', moved, true);
  document.addEventListener('pointerup', up, true);
}

document.addEventListener('pointerdown', (event) => {
  const target = event.target instanceof Element ? event.target : null;
  const c = chart();
  if (!target || !c || !c.contains(target) || event.button !== 0) return;
  const bar = target.closest('.nx-gbar');
  if (!bar) return;
  const px = Number(c.dataset.px) || 1;
  const days = (dx) => Math.round(dx / px);
  event.preventDefault();

  // The dot behind a bar: a line to the bar that is to wait for it.
  if (target.closest('[data-link-handle]')) {
    const svg = bar.ownerSVGElement;
    const from = inChart(svg, event);
    const line = document.createElementNS('http://www.w3.org/2000/svg', 'line');
    line.setAttribute('class', 'nx-gantt-drawing');
    line.setAttribute('x1', from.x);
    line.setAttribute('y1', from.y);
    line.setAttribute('x2', from.x);
    line.setAttribute('y2', from.y);
    svg.appendChild(line);
    follow(event, (_, e) => {
      const to = inChart(svg, e);
      line.setAttribute('x2', to.x);
      line.setAttribute('y2', to.y);
    }, (_, e) => {
      line.remove();
      const other = document.elementFromPoint(e.clientX, e.clientY)?.closest('.nx-gbar');
      if (other && other !== bar && c.contains(other)) {
        send(c.dataset.link, { record: other.dataset.id, rev: other.dataset.rev, after: bar.dataset.id });
      }
    });
    return;
  }

  // The right edge: the end moves.
  if (target.closest('[data-stretch]')) {
    const box = bar.querySelector('.nx-gbar-box');
    const width = Number(box.getAttribute('width'));
    follow(event, (dx) => {
      box.setAttribute('width', Math.max(4, width + dx));
    }, (dx) => {
      if (days(dx) === 0) { box.setAttribute('width', width); return; }
      send(c.dataset.end, { record: bar.dataset.id, rev: bar.dataset.rev, days: days(dx) });
    });
    return;
  }

  // The bar: moved, or opened if it hardly moved.
  const movable = 'movable' in c.dataset && 'movable' in bar.dataset;
  follow(event, (dx) => {
    if (movable) bar.setAttribute('transform', `translate(${dx} 0)`);
  }, (dx) => {
    if (Math.abs(dx) < 4 || !movable) { bar.removeAttribute('transform'); open(bar); return; }
    if (days(dx) === 0) { bar.removeAttribute('transform'); return; }
    send(c.dataset.move, { record: bar.dataset.id, rev: bar.dataset.rev, days: days(dx) });
  });
});

// An arrow clicked: the dependency goes, once asked.
document.addEventListener('click', (event) => {
  const arrow = event.target instanceof Element ? event.target.closest('.nx-gantt-hit') : null;
  const c = chart();
  if (!arrow || !c || !c.contains(arrow)) return;
  if (!window.confirm(c.dataset.msgUnlink || '')) return;
  const bar = c.querySelector(`.nx-gbar[data-id="${arrow.dataset.record}"]`);
  send(c.dataset.link, {
    record: arrow.dataset.record,
    rev: bar?.dataset.rev || '0',
    after: arrow.dataset.after,
    remove: '1',
  });
});

// Told by the live updates (assets/js/live.js) that records of the table
// changed: once for a burst of them.
let stale = null;
document.addEventListener('nx:board-stale', () => {
  if (!chart()) return;
  clearTimeout(stale);
  stale = setTimeout(reload, 300);
});
