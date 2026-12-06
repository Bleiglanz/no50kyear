// SPDX-License-Identifier: MIT OR Apache-2.0

// Dragging in the form designer (release 1.2). An item or a section is
// taken by its handle and dropped on another of its kind — an item also on
// a section, to its end. The designer's form is then asked for again with
// `do=move:<from>><to>`, and the server answers the editor as it is now.
// Holds nothing: the layout is in the form's controls, as for the buttons.

const SELECTOR = '#nx-form-layout [data-drag]';
let dragged = null;

function depth(path) {
  return path.split('.').length;
}

function target(event) {
  if (!dragged || !(event.target instanceof Element)) return null;
  const wanted = depth(dragged);
  let el = event.target.closest(SELECTOR);
  while (el) {
    const path = el.dataset.drag;
    if (depth(path) === wanted) return path;
    // An item over a section: to the end of it.
    if (wanted === 3 && depth(path) === 2) {
      return `${path}.${el.querySelectorAll(':scope > [data-drag]').length}`;
    }
    el = el.parentElement ? el.parentElement.closest(SELECTOR) : null;
  }
  return null;
}

document.addEventListener('dragstart', (event) => {
  const handle = event.target instanceof Element ? event.target.closest('.nx-drag-handle') : null;
  const part = handle ? handle.closest(SELECTOR) : null;
  if (!part) return;
  dragged = part.dataset.drag;
  event.dataTransfer.effectAllowed = 'move';
  event.dataTransfer.setData('text/plain', dragged);
  event.dataTransfer.setDragImage(part, 10, 10);
});

document.addEventListener('dragover', (event) => {
  if (target(event)) event.preventDefault();
});

document.addEventListener('drop', (event) => {
  const to = target(event);
  if (!to) return;
  event.preventDefault();
  const from = dragged;
  dragged = null;
  if (from === to) return;
  const form = document.getElementById('nx-form-layout');
  if (!form) return;
  const move = document.createElement('input');
  move.type = 'hidden';
  move.name = 'do';
  move.value = `move:${from}>${to}`;
  form.append(move);
  form.requestSubmit();
});

document.addEventListener('dragend', () => {
  dragged = null;
});

function mark() {
  for (const handle of document.querySelectorAll('#nx-form-layout .nx-drag-handle')) {
    handle.draggable = true;
  }
}

document.body.addEventListener('htmx:afterSettle', mark);
mark();
