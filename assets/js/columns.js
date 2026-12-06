// SPDX-License-Identifier: MIT OR Apache-2.0
// Dragging in the head of a grid (release 1.3), for administrators: the
// edge of a head makes its column narrower or wider, a head dropped on
// another moves its column there. Either sends every column, in its order
// and with its width, through the hidden form #nx-columns; the server saves
// them in the view and answers with it. Nothing is kept here.

const MIN = 40;
const MAX = 2000;

const heads = () => [...document.querySelectorAll('#nx-grid thead th[data-f]')];

// The columns as they stand: [name, width or null].
const current = () => heads().map((th) => [th.dataset.f, th.dataset.w ? Number(th.dataset.w) : null]);

function send(columns) {
  const form = document.getElementById('nx-columns');
  if (!form) return;
  form.querySelectorAll('input[name="c"]').forEach((i) => i.remove());
  for (const [name, width] of columns) {
    const input = document.createElement('input');
    input.type = 'hidden';
    input.name = 'c';
    input.value = width ? `${name}:${width}` : name;
    form.append(input);
  }
  form.requestSubmit();
}

// The <col> of a head: the same place in the colgroup as in the row.
function colOf(th) {
  const at = [...th.parentElement.children].indexOf(th);
  return th.closest('table')?.querySelector('colgroup')?.children[at] ?? null;
}

// ---- the edge
let resizing = null;

document.addEventListener('pointerdown', (event) => {
  const edge = event.target.closest?.('#nx-grid th .nx-col-resize');
  if (!edge) return;
  event.preventDefault();
  event.stopPropagation();
  const th = edge.closest('th');
  resizing = { th, col: colOf(th), x: event.clientX, from: th.getBoundingClientRect().width };
  edge.setPointerCapture?.(event.pointerId);
}, true);

document.addEventListener('pointermove', (event) => {
  if (!resizing) return;
  const width = Math.round(Math.min(MAX, Math.max(MIN, resizing.from + event.clientX - resizing.x)));
  resizing.width = width;
  if (resizing.col) resizing.col.setAttribute('width', String(width));
});

document.addEventListener('pointerup', () => {
  if (!resizing) return;
  const { th, width } = resizing;
  resizing = null;
  if (!width) return;
  send(current().map(([name, w]) => [name, name === th.dataset.f ? width : w]));
});

// A click right after a resize is not a click on the head's link.
document.addEventListener('click', (event) => {
  if (event.target.closest?.('#nx-grid th .nx-col-resize')) event.preventDefault();
}, true);

// ---- moving a column
let moving = null;

const clear = () => heads().forEach((th) => th.classList.remove('nx-col-target', 'nx-col-target-after'));

document.addEventListener('dragstart', (event) => {
  const th = event.target.closest?.('#nx-grid th[data-f][draggable="true"]');
  if (!th) return;
  moving = th.dataset.f;
  event.dataTransfer.effectAllowed = 'move';
  event.dataTransfer.setData('text/plain', moving);
});

// Before the head it is dropped on, or after it when it comes from the left.
function placing(event) {
  const th = event.target.closest?.('#nx-grid th[data-f]');
  if (!moving || !th || th.dataset.f === moving) return null;
  const names = heads().map((h) => h.dataset.f);
  return { th, after: names.indexOf(moving) < names.indexOf(th.dataset.f) };
}

document.addEventListener('dragover', (event) => {
  const place = placing(event);
  if (!place) return;
  event.preventDefault();
  clear();
  place.th.classList.add(place.after ? 'nx-col-target-after' : 'nx-col-target');
});

document.addEventListener('drop', (event) => {
  const place = placing(event);
  clear();
  if (!place) return;
  event.preventDefault();
  const columns = current();
  const from = columns.findIndex(([name]) => name === moving);
  const [taken] = columns.splice(from, 1);
  const to = columns.findIndex(([name]) => name === place.th.dataset.f);
  columns.splice(place.after ? to + 1 : to, 0, taken);
  moving = null;
  send(columns);
});

document.addEventListener('dragend', () => {
  moving = null;
  clear();
});
