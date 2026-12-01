// SPDX-License-Identifier: MIT OR Apache-2.0

// The data-model graph of an app (plan 7.6). A table of the app is dragged
// to another place, which is sent when it is let go; the answer is the
// graph as the server has it now. Dragging from the dot of a table onto
// another table fills the form for a new link with the two and puts the
// cursor in its name. A click on a table's name without moving it opens
// its fields. This script holds nothing and has no text for people.

const MOVED = 4;

function point(svg, e) {
  const p = svg.createSVGPoint();
  p.x = e.clientX;
  p.y = e.clientY;
  return p.matrixTransform(svg.getScreenCTM().inverse());
}

function at(node) {
  const m = /translate\(([-\d.]+)[ ,]+([-\d.]+)\)/.exec(node.getAttribute('transform') || '');
  return m ? { x: Number(m[1]), y: Number(m[2]) } : { x: 0, y: 0 };
}

function tableUnder(e) {
  const found = document.elementFromPoint(e.clientX, e.clientY);
  return found?.closest?.('#nx-model .nx-model-table:not(.nx-model-other)') ?? null;
}

function move(e, svg, node) {
  const start = point(svg, e);
  const from = at(node);
  let moved = false;
  let to = from;
  const follow = (m) => {
    const p = point(svg, m);
    const dx = p.x - start.x;
    const dy = p.y - start.y;
    if (!moved && Math.hypot(dx, dy) < MOVED) return;
    if (!moved) {
      // Held only once it moves: a click on the name must still reach the link.
      node.setPointerCapture(m.pointerId);
      moved = true;
    }
    node.classList.add('nx-model-moving');
    to = { x: Math.max(0, Math.round(from.x + dx)), y: Math.max(0, Math.round(from.y + dy)) };
    node.setAttribute('transform', `translate(${to.x} ${to.y})`);
  };
  const up = () => {
    node.removeEventListener('pointermove', follow);
    node.removeEventListener('pointerup', up);
    node.removeEventListener('pointercancel', up);
    if (!moved) return;
    // The click that follows must not open the table.
    node.addEventListener('click', (c) => c.preventDefault(), { once: true, capture: true });
    const canvas = document.getElementById('nx-model');
    window.htmx.ajax('PUT', canvas.dataset.place, {
      source: canvas,
      target: '#nx-model',
      swap: 'outerHTML',
      values: { table: node.dataset.table, x: String(to.x), y: String(to.y) },
    });
  };
  node.addEventListener('pointermove', follow);
  node.addEventListener('pointerup', up);
  node.addEventListener('pointercancel', up);
}

function link(e, svg, handle) {
  const node = handle.closest('.nx-model-table');
  const start = point(svg, e);
  const line = document.createElementNS('http://www.w3.org/2000/svg', 'line');
  line.setAttribute('class', 'nx-model-drawing');
  line.setAttribute('x1', String(start.x));
  line.setAttribute('y1', String(start.y));
  line.setAttribute('x2', String(start.x));
  line.setAttribute('y2', String(start.y));
  svg.appendChild(line);
  handle.setPointerCapture(e.pointerId);
  let over = null;
  const follow = (m) => {
    const p = point(svg, m);
    line.setAttribute('x2', String(p.x));
    line.setAttribute('y2', String(p.y));
    const target = tableUnder(m);
    if (target !== over) {
      over?.classList.remove('nx-model-target');
      over = target;
      over?.classList.add('nx-model-target');
    }
  };
  const up = (u) => {
    handle.removeEventListener('pointermove', follow);
    handle.removeEventListener('pointerup', up);
    handle.removeEventListener('pointercancel', up);
    line.remove();
    // The table under the pointer when let go, or the last one it was over.
    const target = u.type === 'pointerup' ? (tableUnder(u) ?? over) : null;
    over?.classList.remove('nx-model-target');
    if (!target) return;
    const form = document.querySelector('form.nx-model-new-relation');
    if (!form) return;
    form.querySelector('select[name="from"]').value = node.dataset.table;
    form.querySelector('select[name="to"]').value = target.dataset.table;
    form.scrollIntoView({ block: 'nearest' });
    form.querySelector('input[name="name"]').focus();
  };
  handle.addEventListener('pointermove', follow);
  handle.addEventListener('pointerup', up);
  handle.addEventListener('pointercancel', up);
}

// Listened for on the document, so that a graph swapped in needs nothing.
document.addEventListener('pointerdown', (e) => {
  if (e.button !== 0) return;
  const svg = e.target.closest?.('#nx-model svg');
  if (!svg) return;
  const handle = e.target.closest('.nx-model-handle');
  if (handle) {
    e.preventDefault();
    link(e, svg, handle);
    return;
  }
  const node = e.target.closest('.nx-model-table:not(.nx-model-other)');
  if (!node) return;
  e.preventDefault();
  move(e, svg, node);
});
